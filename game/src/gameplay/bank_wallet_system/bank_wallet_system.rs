//! Bank + wallet system — player finances
//! (`game/src/gameplay/bank_wallet_system/bank_wallet_system.rs`).
//!
//! The single owner of everything about money: wallet cash, bank cards
//! (debit + credit, many banks per player), term loans with interest, and
//! monthly membership fees. Time-driven interest hooks into the game clock
//! through the event bus (`game.time_tick` / `game.time_skipped`) — this
//! module never imports the time system, it just consumes its payloads.
//!
//! ## Identity (profiles, saves, multiplayer)
//!
//! Every money holder is an opaque `owner: String`:
//!
//! - Local players: [`BankWalletSystem::local_owner`] builds
//!   `"profile_<p>:player_<n>"`. Profile `<p>` (1–20) matches the
//!   launcher/save-manager profile folders; `<n>` is the in-save player slot.
//! - One loaded save = one `BankWalletSystem` instance, so different game
//!   saves never share state (the save manager scopes the whole snapshot by
//!   `profile_<id>/save.xml` — one profile, one save).
//! - Future multiplayer: remote holders use any unique string such as
//!   `"mp:<peer_id>:<name>"`. No code changes needed — owners are just keys,
//!   and per-owner isolation is total. Balances never mix between owners.
//!
//! Legacy `economy.balance_changed` (numeric `player_id`) is still emitted
//! for local owners so old dashboards keep working; the new
//! `bank.balance_changed` (string `owner`) is always emitted.
//!
//! ## Quick start
//!
//! ```rust,no_run
//! use mtt_game::gameplay::bank_wallet_system::bank_wallet_system::BankWalletSystem;
//! let mut bank = BankWalletSystem::new();
//! let owner = BankWalletSystem::local_owner(1, 1);
//! bank.add_cash(&owner, 5000.0).unwrap();
//! bank.join_bank(&owner, "Westbank").unwrap();
//! let loan = bank.take_loan(&owner, "Westbank", 10000.0, None, None).unwrap();
//! assert!(bank.loan_info(&loan.loan_id).is_some());
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use super::bank_wallet_cards::{expiry_for, masked_number, BankCard, CardKind};
use super::bank_wallet_defs::{BankDefs, InterestSchedule};
use super::bank_wallet_loans::{Loan, LoanStatus};

// ---------------------------------------------------------------------------
// Constants + sinks
// ---------------------------------------------------------------------------

/// Save provider key. Canonical `"bank"` matches the archived Python system;
/// the save registry aliases `bank_cards` / `wallet` / `economy` /
/// `bank_wallet` onto it so old saves still load.
pub const BANK_SAVE_KEY: &str = "bank";

/// Save format version for the `bank` section.
pub const BANK_SAVE_VERSION: u32 = 1;

/// Event sink: `(topic, payload)`. Panics inside are caught and dropped.
pub type EventSink = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;
/// Warning sink. Never allowed to break finance logic.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// Where loan/cash for a repayment comes from.
#[derive(Debug, Clone)]
pub enum PaySource {
    /// Wallet cash.
    Wallet,
    /// A debit card (must hold enough balance).
    DebitCard(String),
}

/// Outcome summary for one time-advance run (interest + fees applied).
#[derive(Debug, Clone, Default)]
pub struct TimeReport {
    /// Interest added to loans (total across loans).
    pub loan_interest: f64,
    /// Interest added to credit-card debt.
    pub credit_interest: f64,
    /// Savings paid onto debit cards.
    pub savings_paid: f64,
    /// Membership fees charged (cash + arrears combined).
    pub fees_charged: f64,
    /// Late fees added to loans.
    pub late_fees: f64,
    /// Loans newly marked defaulted.
    pub newly_defaulted: usize,
    /// Month boundaries crossed.
    pub months: u64,
    /// Day boundaries crossed.
    pub days: u64,
    /// Year boundaries crossed.
    pub years: u64,
}

// ---------------------------------------------------------------------------
// BankWalletSystem
// ---------------------------------------------------------------------------

/// Central finance state. One instance per loaded save (never a global).
pub struct BankWalletSystem {
    /// Bank catalog (XML-backed, hot-reloadable).
    defs: BankDefs,
    /// Wallet cash per owner.
    cash: HashMap<String, f64>,
    /// Cards per owner.
    cards: HashMap<String, Vec<BankCard>>,
    /// Term loans by loan id (each loan knows its owner).
    loans: HashMap<String, Loan>,
    /// Unpaid membership fees: owner -> bank -> amount.
    fee_arrears: HashMap<String, HashMap<String, f64>>,
    /// Missed-payment tracking: loan id -> (period, payments_made at period).
    month_snap: HashMap<String, ((i32, u32), u32)>,
    /// Monotonic id counters (persisted in saves).
    card_seq: u64,
    loan_seq: u64,
    /// Last game-time seen (boundaries derive from the diff).
    last_day: Option<u64>,
    last_ym: Option<(i32, u32)>,
    /// Bus event sink (default: drop).
    events: EventSink,
    /// Warning sink (default: eprintln).
    warn: WarnSink,
}

impl Default for BankWalletSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl BankWalletSystem {
    /// Fresh system with built-in bank defs and no owners.
    pub fn new() -> Self {
        let mut defs = BankDefs::empty();
        defs.load_fallback();
        Self::with_defs(defs)
    }

    /// Fresh system over an explicit catalog (tests / hot-reload).
    pub fn with_defs(defs: BankDefs) -> Self {
        BankWalletSystem {
            defs,
            cash: HashMap::new(),
            cards: HashMap::new(),
            loans: HashMap::new(),
            fee_arrears: HashMap::new(),
            month_snap: HashMap::new(),
            card_seq: 0,
            loan_seq: 0,
            last_day: None,
            last_ym: None,
            events: Arc::new(|_, _| {}),
            warn: Arc::new(|msg| eprintln!("WARNING: {msg}")),
        }
    }

    /// Replace the event sink (wire to the real bus once at startup).
    pub fn set_event_sink(&mut self, sink: EventSink) {
        self.events = sink;
    }

    /// Replace the warning sink (tests inject a collector).
    pub fn set_warn_sink(&mut self, warn: WarnSink) {
        self.warn = warn;
    }

    /// Read-only access to the bank catalog.
    pub fn defs(&self) -> &BankDefs {
        &self.defs
    }

    /// Hot-reload the catalog (keeps all balances/cards/loans; snapshots
    /// on existing cards stay as issued — only new cards use new limits).
    pub fn reload_defs(&mut self, defs: BankDefs) {
        self.defs = defs;
    }

    // ------------------------------------------------------------------
    // Owner identity
    // ------------------------------------------------------------------

    /// Local owner id: `"profile_<p>:player_<n>"` (profile 1–20, player ≥ 1).
    /// Multiplayer peers should use `"mp:<peer>:<name>"` (any unique string).
    pub fn local_owner(profile: u8, player: u32) -> String {
        format!("profile_{}:player_{}", profile.max(1), player.max(1))
    }

    /// Parse a local owner back into `(profile, player)`. None for remote /
    /// legacy / malformed ids (callers fall back to string-only handling).
    pub fn parse_local_owner(owner: &str) -> Option<(u8, u32)> {
        let (p, n) = owner.split_once(':')?;
        let profile: u8 = p.strip_prefix("profile_")?.parse().ok()?;
        let player: u32 = n.strip_prefix("player_")?.parse().ok()?;
        if profile == 0 || profile > 20 || player == 0 {
            return None;
        }
        Some((profile, player))
    }

    /// Ensure an owner row exists (idempotent — safe to call on every op).
    fn ensure_owner(&mut self, owner: &str) {
        self.cash.entry(owner.to_string()).or_insert(0.0);
        self.cards.entry(owner.to_string()).or_default();
    }

    // ------------------------------------------------------------------
    // Wallet cash
    // ------------------------------------------------------------------

    /// Wallet cash for an owner (0 for unknown owners — never errors).
    pub fn get_cash(&self, owner: &str) -> f64 {
        self.cash.get(owner).copied().unwrap_or(0.0)
    }

    /// Overwrite cash (dev / admin). Rejects non-finite and negative values.
    pub fn set_cash(&mut self, owner: &str, amount: f64) -> Result<f64, String> {
        check_amount(amount, true)?;
        self.ensure_owner(owner);
        self.cash.insert(owner.to_string(), amount);
        self.emit_balance(owner);
        Ok(amount)
    }

    /// Add cash (paychecks, sale proceeds, loan disbursement…).
    pub fn add_cash(&mut self, owner: &str, amount: f64) -> Result<f64, String> {
        check_amount(amount, false)?;
        self.ensure_owner(owner);
        let bal = self.get_cash(owner) + amount;
        self.cash.insert(owner.to_string(), bal);
        self.emit_balance(owner);
        Ok(bal)
    }

    /// Remove cash when affordable. Returns false (no change) when short.
    pub fn deduct_cash(&mut self, owner: &str, amount: f64) -> Result<bool, String> {
        check_amount(amount, false)?;
        self.ensure_owner(owner);
        if self.get_cash(owner) + 1e-9 < amount {
            return Ok(false);
        }
        self.cash
            .insert(owner.to_string(), self.get_cash(owner) - amount);
        self.emit_balance(owner);
        Ok(true)
    }

    /// True when the owner can cover `amount` from wallet cash.
    pub fn can_afford(&self, owner: &str, amount: f64) -> bool {
        amount.is_finite() && amount > 0.0 && self.get_cash(owner) + 1e-9 >= amount
    }

    // ------------------------------------------------------------------
    // Memberships + cards
    // ------------------------------------------------------------------

    /// Banks where the owner holds at least one active card.
    pub fn memberships(&self, owner: &str) -> Vec<String> {
        let mut seen = Vec::new();
        if let Some(list) = self.cards.get(owner) {
            for c in list.iter().filter(|c| c.active) {
                if !seen.contains(&c.bank_id) {
                    seen.push(c.bank_id.clone());
                }
            }
        }
        seen
    }

    /// Join a bank: issues a debit + credit card (idempotent — already a
    /// member returns the existing cards, mirroring the Python system).
    pub fn join_bank(&mut self, owner: &str, bank_id: &str) -> Result<Vec<BankCard>, String> {
        let canon = self
            .defs
            .canonical_id(bank_id)
            .ok_or_else(|| format!("unknown bank '{bank_id}'"))?;
        let def = self.defs.get(&canon).expect("canonical id exists").clone();
        self.ensure_owner(owner);
        {
            let list = self.cards.get(owner).expect("owner ensured");
            if list.iter().any(|c| c.bank_id == canon && c.active) {
                return Ok(list
                    .iter()
                    .filter(|c| c.bank_id == canon && c.active)
                    .cloned()
                    .collect());
            }
        }
        let day = self.last_day.unwrap_or(0);
        let mut made = Vec::new();
        for kind in [CardKind::Debit, CardKind::Credit] {
            self.card_seq += 1;
            let seq = self.card_seq;
            let card = BankCard {
                card_id: format!(
                    "card_{}_{}_{}_{:06}",
                    owner.replace(':', "_"),
                    canon.to_lowercase().replace(' ', "_"),
                    kind.label(),
                    seq
                ),
                bank_id: canon.clone(),
                kind,
                number: masked_number(seq),
                expiry: expiry_for(seq),
                debit_limit: def.debit_limit,
                credit_limit: def.credit_limit,
                debt: 0.0,
                balance: 0.0,
                active: true,
                created_day: day,
            };
            self.emit(
                "bank.card_issued",
                json!({"owner": owner, "card_id": card.card_id,
                       "bank": canon, "kind": kind.label()}),
            );
            made.push(card);
        }
        self.cards
            .get_mut(owner)
            .expect("owner ensured")
            .extend(made.iter().cloned());
        self.emit(
            "bank.membership_changed",
            json!({"owner": owner, "bank": canon, "is_member": true}),
        );
        self.emit_balance(owner);
        Ok(made)
    }

    /// Open one debit or credit account at a bank. Repeating the request for
    /// an active account returns that account without issuing a duplicate.
    pub fn open_account(
        &mut self,
        owner: &str,
        bank_id: &str,
        kind: CardKind,
    ) -> Result<BankCard, String> {
        let canon = self
            .defs
            .canonical_id(bank_id)
            .ok_or_else(|| format!("unknown bank '{bank_id}'"))?;
        let def = self.defs.get(&canon).expect("canonical id exists").clone();
        self.ensure_owner(owner);

        let accounts = self.cards.get(owner).expect("owner ensured");
        if let Some(account) = accounts
            .iter()
            .find(|card| card.bank_id == canon && card.kind == kind && card.active)
        {
            return Ok(account.clone());
        }
        let already_member = accounts
            .iter()
            .any(|card| card.bank_id == canon && card.active);

        self.card_seq += 1;
        let seq = self.card_seq;
        let account = BankCard {
            card_id: format!(
                "card_{}_{}_{}_{:06}",
                owner.replace(':', "_"),
                canon.to_lowercase().replace(' ', "_"),
                kind.label(),
                seq
            ),
            bank_id: canon.clone(),
            kind,
            number: masked_number(seq),
            expiry: expiry_for(seq),
            debit_limit: def.debit_limit,
            credit_limit: def.credit_limit,
            debt: 0.0,
            balance: 0.0,
            active: true,
            created_day: self.last_day.unwrap_or(0),
        };
        self.cards
            .get_mut(owner)
            .expect("owner ensured")
            .push(account.clone());
        self.emit(
            "bank.card_issued",
            json!({"owner": owner, "card_id": account.card_id,
                   "bank": canon, "kind": kind.label()}),
        );
        if !already_member {
            self.emit(
                "bank.membership_changed",
                json!({"owner": owner, "bank": canon, "is_member": true}),
            );
        }
        self.emit_balance(owner);
        Ok(account)
    }

    /// Leave a bank. Credit debt must be zero first; any debit balance is
    /// refunded to the wallet automatically. Unpaid fee arrears block leaving.
    pub fn leave_bank(&mut self, owner: &str, bank_id: &str) -> Result<f64, String> {
        let canon = self
            .defs
            .canonical_id(bank_id)
            .ok_or_else(|| format!("unknown bank '{bank_id}'"))?;
        let debt: f64 = self
            .cards
            .get(owner)
            .map(|l| {
                l.iter()
                    .filter(|c| c.bank_id == canon && c.active && c.kind == CardKind::Credit)
                    .map(|c| c.debt)
                    .sum()
            })
            .unwrap_or(0.0);
        if debt > 1e-9 {
            return Err(format!(
                "cannot leave {canon}: pay off credit debt ${debt:.0} first"
            ));
        }
        let arrears = self
            .fee_arrears
            .get(owner)
            .and_then(|m| m.get(&canon))
            .copied()
            .unwrap_or(0.0);
        if arrears > 1e-9 {
            return Err(format!(
                "cannot leave {canon}: pay ${arrears:.0} in fee arrears first"
            ));
        }
        // Collect first so bus emits don't fight the mutable borrow.
        let targets: Vec<(String, CardKind, f64)> = self
            .cards
            .get(owner)
            .map(|l| {
                l.iter()
                    .filter(|c| c.bank_id == canon && c.active)
                    .map(|c| (c.card_id.clone(), c.kind, c.balance))
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            return Err(format!("not a member of {canon}"));
        }
        let mut refund = 0.0;
        if let Some(list) = self.cards.get_mut(owner) {
            for c in list.iter_mut().filter(|c| c.bank_id == canon && c.active) {
                c.active = false;
                if c.kind == CardKind::Debit {
                    refund += c.balance;
                    c.balance = 0.0;
                }
            }
        }
        for (id, kind, _) in targets {
            self.emit(
                "bank.card_closed",
                json!({"owner": owner, "card_id": id,
                       "bank": canon, "kind": kind.label()}),
            );
        }
        if refund > 0.0 {
            self.cash
                .insert(owner.to_string(), self.get_cash(owner) + refund);
        }
        self.emit(
            "bank.membership_changed",
            json!({"owner": owner, "bank": canon,
                   "is_member": false, "refunded": refund}),
        );
        self.emit_balance(owner);
        Ok(refund)
    }

    /// Active cards for an owner (cloned — mutate via the typed methods).
    pub fn list_cards(&self, owner: &str) -> Vec<BankCard> {
        self.cards
            .get(owner)
            .map(|l| l.iter().filter(|c| c.active).cloned().collect())
            .unwrap_or_default()
    }

    /// Find a card: exact id, case-insensitive id, or `Bank_kind` shorthand
    /// (e.g. `Westbank_debit`) like the Python system accepted.
    pub fn find_card(&self, owner: &str, card_ref: &str) -> Option<BankCard> {
        let list = self.cards.get(owner)?;
        let want = card_ref.trim();
        if let Some(c) = list.iter().find(|c| c.card_id == want && c.active) {
            return Some(c.clone());
        }
        if let Some(c) = list
            .iter()
            .find(|c| c.card_id.eq_ignore_ascii_case(want) && c.active)
        {
            return Some(c.clone());
        }
        let low = want.to_lowercase();
        list.iter()
            .find(|c| {
                c.active
                    && (format!("{}_{}", c.bank_id.to_lowercase(), c.kind.label()) == low
                        || (c.bank_id.to_lowercase() == low && c.kind == CardKind::Debit))
            })
            .cloned()
    }

    /// Mutable card access (internal — public methods validate first).
    fn card_mut(&mut self, owner: &str, card_ref: &str) -> Result<*mut BankCard, String> {
        let want = card_ref.trim().to_lowercase();
        let list = self
            .cards
            .get_mut(owner)
            .ok_or_else(|| format!("unknown owner '{owner}'"))?;
        list.iter_mut()
            .find(|c| {
                c.active
                    && (c.card_id == card_ref
                        || c.card_id.to_lowercase() == want
                        || format!("{}_{}", c.bank_id.to_lowercase(), c.kind.label()) == want)
            })
            .map(|c| c as *mut BankCard)
            // SAFETY: pointer is used immediately by the caller while `self`
            // is still borrowed; never stored. Avoids double-borrow of cards.
            .ok_or_else(|| format!("card '{card_ref}' not found"))
    }

    // ------------------------------------------------------------------
    // Spending + transfers
    // ------------------------------------------------------------------

    /// Pay with a card. Debit spends loaded balance (checks per-transaction
    /// limit); credit raises debt toward the limit.
    pub fn pay_with_card(
        &mut self,
        owner: &str,
        card_ref: &str,
        amount: f64,
        desc: &str,
    ) -> Result<Value, String> {
        check_amount(amount, false)?;
        let ptr = self.card_mut(owner, card_ref)?;
        // SAFETY: short-lived pointer, used once below (see card_mut).
        let card = unsafe { &mut *ptr };
        if card.kind == CardKind::Debit {
            if amount - 1e-9 > card.debit_limit {
                return Err(format!(
                    "transaction failed: {} debit limit is ${:.0} per transaction",
                    card.bank_id, card.debit_limit
                ));
            }
            if card.balance + 1e-9 < amount {
                return Err(format!(
                    "transaction failed: insufficient card balance ${:.0} < ${:.0} — fund the card first",
                    card.balance, amount
                ));
            }
            card.balance -= amount;
            let left = card.balance;
            let info = card.clone();
            self.emit(
                "bank.payment",
                json!({"owner": owner, "card_id": info.card_id, "bank": info.bank_id,
                       "kind": "debit", "amount": amount, "desc": desc, "balance": left}),
            );
            self.emit_balance(owner);
            return Ok(json!({"status": "success", "kind": "debit",
                             "amount": amount, "balance": left}));
        }
        let avail = card.credit_limit - card.debt;
        if amount - 1e-9 > avail {
            return Err(format!(
                "transaction failed: {} credit available ${:.0} < ${:.0}",
                card.bank_id, avail, amount
            ));
        }
        card.debt += amount;
        let (debt, limit, id, bank) = (
            card.debt,
            card.credit_limit,
            card.card_id.clone(),
            card.bank_id.clone(),
        );
        self.emit(
            "bank.payment",
            json!({"owner": owner, "card_id": id, "bank": bank,
                   "kind": "credit", "amount": amount, "desc": desc,
                   "debt": debt, "available": limit - debt}),
        );
        self.emit_balance(owner);
        Ok(json!({"status": "success", "kind": "credit",
                  "amount": amount, "debt": debt}))
    }

    /// Move wallet cash onto a debit card.
    pub fn fund_card(&mut self, owner: &str, card_ref: &str, amount: f64) -> Result<f64, String> {
        check_amount(amount, false)?;
        if !self.can_afford(owner, amount) {
            return Err(format!(
                "insufficient wallet cash ${:.0} < ${:.0}",
                self.get_cash(owner),
                amount
            ));
        }
        let ptr = self.card_mut(owner, card_ref)?;
        let card = unsafe { &mut *ptr };
        if card.kind != CardKind::Debit {
            return Err("only debit cards can be funded".to_string());
        }
        card.balance += amount;
        let bal = card.balance;
        let id = card.card_id.clone();
        self.cash
            .insert(owner.to_string(), self.get_cash(owner) - amount);
        self.emit(
            "bank.transfer",
            json!({"owner": owner, "from": "wallet", "to": id, "amount": amount}),
        );
        self.emit_balance(owner);
        Ok(bal)
    }

    /// Move debit-card cash back to the wallet.
    pub fn withdraw_card(
        &mut self,
        owner: &str,
        card_ref: &str,
        amount: f64,
    ) -> Result<f64, String> {
        check_amount(amount, false)?;
        let ptr = self.card_mut(owner, card_ref)?;
        let card = unsafe { &mut *ptr };
        if card.kind != CardKind::Debit {
            return Err("only debit cards hold withdrawable cash".to_string());
        }
        if card.balance + 1e-9 < amount {
            return Err(format!(
                "insufficient card balance ${:.0} < ${:.0}",
                card.balance, amount
            ));
        }
        card.balance -= amount;
        let id = card.card_id.clone();
        self.cash
            .insert(owner.to_string(), self.get_cash(owner) + amount);
        self.emit(
            "bank.transfer",
            json!({"owner": owner, "from": id, "to": "wallet", "amount": amount}),
        );
        self.emit_balance(owner);
        Ok(self.get_cash(owner))
    }

    /// Pay down credit-card debt from the wallet or a debit card.
    pub fn pay_credit(
        &mut self,
        owner: &str,
        card_ref: &str,
        amount: f64,
        source: PaySource,
    ) -> Result<f64, String> {
        check_amount(amount, false)?;
        // Take funds from the source first (fails cleanly before touching debt).
        match &source {
            PaySource::Wallet => {
                if !self.deduct_cash(owner, amount)? {
                    return Err(format!(
                        "insufficient wallet cash ${:.0} < ${:.0}",
                        self.get_cash(owner),
                        amount
                    ));
                }
            }
            PaySource::DebitCard(src) => {
                let ptr = self.card_mut(owner, src)?;
                let card = unsafe { &mut *ptr };
                if card.kind != CardKind::Debit || card.balance + 1e-9 < amount {
                    return Err("source debit card cannot cover the payment".to_string());
                }
                card.balance -= amount;
            }
        }
        let ptr = self.card_mut(owner, card_ref)?;
        let card = unsafe { &mut *ptr };
        if card.kind != CardKind::Credit {
            return Err("only credit cards carry debt".to_string());
        }
        let applied = amount.min(card.debt);
        card.debt -= applied;
        if card.debt < 0.005 {
            card.debt = 0.0;
        }
        let (debt, id) = (card.debt, card.card_id.clone());
        self.emit(
            "bank.payment",
            json!({"owner": owner, "card_id": id, "kind": "credit_repay",
                   "amount": applied, "debt": debt}),
        );
        self.emit_balance(owner);
        Ok(debt)
    }

    /// Move money between two of the owner's cards (debit cash <-> credit debt).
    pub fn transfer_between_cards(
        &mut self,
        owner: &str,
        from_ref: &str,
        to_ref: &str,
        amount: f64,
    ) -> Result<Value, String> {
        check_amount(amount, false)?;
        if from_ref.trim().eq_ignore_ascii_case(to_ref.trim()) {
            return Err("cannot transfer to the same card".to_string());
        }
        // Snapshot endpoints (validates both exist before moving anything).
        let from = self
            .find_card(owner, from_ref)
            .ok_or_else(|| format!("source card '{from_ref}' not found"))?;
        let to = self
            .find_card(owner, to_ref)
            .ok_or_else(|| format!("destination card '{to_ref}' not found"))?;
        // Validate source can provide.
        match from.kind {
            CardKind::Debit => {
                if from.balance + 1e-9 < amount {
                    return Err(format!(
                        "insufficient debit balance ${:.0} < ${:.0}",
                        from.balance, amount
                    ));
                }
                if amount - 1e-9 > from.debit_limit {
                    return Err(format!(
                        "amount ${:.0} exceeds {} debit per-transaction limit ${:.0}",
                        amount, from.bank_id, from.debit_limit
                    ));
                }
            }
            CardKind::Credit => {
                if from.credit_limit - from.debt + 1e-9 < amount {
                    return Err(format!("insufficient credit available on {}", from.bank_id));
                }
            }
        }
        // Destination capacity (credit skims to debt — no overpay).
        let mut amt = amount;
        if to.kind == CardKind::Credit {
            if to.debt <= 1e-9 {
                return Err(format!("{} credit has no debt to pay", to.bank_id));
            }
            amt = amt.min(to.debt);
        }
        // Apply (both cards are known to exist — second lookup cannot fail).
        let from_ptr = self.card_mut(owner, from_ref)?;
        unsafe {
            match (&mut *from_ptr).kind {
                CardKind::Debit => (&mut *from_ptr).balance -= amt,
                CardKind::Credit => (&mut *from_ptr).debt += amt,
            }
        }
        let to_ptr = self.card_mut(owner, to_ref)?;
        unsafe {
            match (&mut *to_ptr).kind {
                CardKind::Debit => (&mut *to_ptr).balance += amt,
                CardKind::Credit => {
                    (&mut *to_ptr).debt = ((&mut *to_ptr).debt - amt).max(0.0);
                }
            }
        }
        self.emit(
            "bank.transfer",
            json!({"owner": owner, "from": from.card_id, "to": to.card_id, "amount": amt}),
        );
        self.emit_balance(owner);
        Ok(json!({"status": "success", "amount": amt}))
    }

    // ------------------------------------------------------------------
    // Term loans
    // ------------------------------------------------------------------

    /// Borrow a term loan. Disburses to wallet cash. `term_months` /
    /// `schedule` default to the bank's catalog values when None.
    pub fn take_loan(
        &mut self,
        owner: &str,
        bank_id: &str,
        principal: f64,
        term_months: Option<u32>,
        schedule: Option<InterestSchedule>,
    ) -> Result<Loan, String> {
        check_amount(principal, false)?;
        let canon = self
            .defs
            .canonical_id(bank_id)
            .ok_or_else(|| format!("unknown bank '{bank_id}'"))?;
        let def = self.defs.get(&canon).expect("canonical id exists").clone();
        if principal - 1e-9 > def.loan_limit {
            return Err(format!(
                "{canon} loans cap at ${:.0} per loan (asked ${:.0})",
                def.loan_limit, principal
            ));
        }
        if !self.memberships(owner).contains(&canon) {
            return Err(format!("join {canon} first (no cards for this bank)"));
        }
        self.ensure_owner(owner);
        self.loan_seq += 1;
        let loan = Loan {
            loan_id: format!("loan_{}_{:06}", owner.replace(':', "_"), self.loan_seq),
            owner: owner.to_string(),
            bank_id: canon.clone(),
            principal,
            balance: principal,
            annual_apr: def.loan_apr,
            schedule: schedule.unwrap_or(def.interest_schedule),
            term_months: term_months.unwrap_or(def.loan_term_months).clamp(1, 360),
            start_day: self.last_day.unwrap_or(0),
            last_period: self.last_ym,
            last_daily_day: self.last_day.unwrap_or(0),
            payments_made: 0,
            total_paid: 0.0,
            total_interest: 0.0,
            missed_payments: 0,
            status: LoanStatus::Active,
            min_payment_pct: def.min_payment_pct,
            late_fee: def.late_fee,
        };
        self.cash
            .insert(owner.to_string(), self.get_cash(owner) + principal);
        self.loans.insert(loan.loan_id.clone(), loan.clone());
        self.emit(
            "bank.loan_created",
            json!({"owner": owner, "loan_id": loan.loan_id, "bank": canon,
                   "principal": principal, "annual_apr": loan.annual_apr,
                   "schedule": loan.schedule.label(), "term_months": loan.term_months}),
        );
        self.emit_balance(owner);
        Ok(loan)
    }

    /// Repay a term loan from the wallet or a debit card. Overpay is capped
    /// (excess stays in the source). Returns the amount actually applied.
    pub fn repay_loan(
        &mut self,
        owner: &str,
        loan_id: &str,
        amount: f64,
        source: PaySource,
    ) -> Result<f64, String> {
        check_amount(amount, false)?;
        let loan = self
            .loans
            .get(loan_id)
            .ok_or_else(|| format!("unknown loan '{loan_id}'"))?;
        if loan.owner != owner {
            return Err("loan belongs to a different owner".to_string());
        }
        if !loan.is_open() {
            return Err("loan is already closed".to_string());
        }
        let owed = loan.balance;
        let want = amount.min(owed);
        match &source {
            PaySource::Wallet => {
                if !self.deduct_cash(owner, want)? {
                    return Err(format!(
                        "insufficient wallet cash ${:.0} < ${:.0}",
                        self.get_cash(owner),
                        want
                    ));
                }
            }
            PaySource::DebitCard(src) => {
                let ptr = self.card_mut(owner, src)?;
                let card = unsafe { &mut *ptr };
                if card.kind != CardKind::Debit || card.balance + 1e-9 < want {
                    return Err("source debit card cannot cover the repayment".to_string());
                }
                card.balance -= want;
            }
        }
        let loan = self.loans.get_mut(loan_id).expect("loan exists");
        let applied = loan.apply_payment(want);
        let (balance, status) = (loan.balance, loan.status);
        self.emit(
            "bank.loan_payment",
            json!({"owner": owner, "loan_id": loan_id, "amount": applied,
                   "balance": balance, "status": status.label()}),
        );
        if status == LoanStatus::Paid {
            self.emit(
                "bank.loan_closed",
                json!({"owner": owner, "loan_id": loan_id}),
            );
        }
        self.emit_balance(owner);
        Ok(applied)
    }

    /// All loans for an owner (open + closed, for statements).
    pub fn owner_loans(&self, owner: &str) -> Vec<Loan> {
        let mut out: Vec<Loan> = self
            .loans
            .values()
            .filter(|l| l.owner == owner)
            .cloned()
            .collect();
        out.sort_by(|a, b| a.loan_id.cmp(&b.loan_id));
        out
    }

    /// One loan by id (any owner — callers check ownership where it matters).
    pub fn loan_info(&self, loan_id: &str) -> Option<Loan> {
        self.loans.get(loan_id).cloned()
    }

    /// Unpaid fee arrears for an owner: bank -> amount.
    pub fn fee_arrears(&self, owner: &str) -> HashMap<String, f64> {
        self.fee_arrears.get(owner).cloned().unwrap_or_default()
    }

    /// Pay down fee arrears from wallet cash.
    pub fn pay_fee_arrears(
        &mut self,
        owner: &str,
        bank_id: &str,
        amount: f64,
    ) -> Result<f64, String> {
        check_amount(amount, false)?;
        let canon = self
            .defs
            .canonical_id(bank_id)
            .ok_or_else(|| format!("unknown bank '{bank_id}'"))?;
        let owed = self
            .fee_arrears
            .get(owner)
            .and_then(|m| m.get(&canon))
            .copied()
            .unwrap_or(0.0);
        if owed <= 1e-9 {
            return Err(format!("no fee arrears owed to {canon}"));
        }
        let want = amount.min(owed);
        if !self.deduct_cash(owner, want)? {
            return Err("insufficient wallet cash".to_string());
        }
        let entry = self.fee_arrears.get_mut(owner).expect("arrears exist");
        let left = (owed - want).max(0.0);
        if left <= 1e-9 {
            entry.remove(&canon);
        } else {
            entry.insert(canon.clone(), left);
        }
        self.emit(
            "bank.fee_charged",
            json!({"owner": owner, "bank": canon, "amount": -want,
                   "reason": "arrears_repaid", "arrears_left": left}),
        );
        self.emit_balance(owner);
        Ok(left)
    }

    // ------------------------------------------------------------------
    // Time hook (event-bus driven interest + fees)
    // ------------------------------------------------------------------

    /// Dispatch one bus event. Handles `game.time_tick` and
    /// `game.time_skipped`; all other topics are ignored (returns a default
    /// report). Wire it up with two subscriptions — no time import needed:
    ///
    /// ```ignore
    /// bus.subscribe("game.time_tick", move |e| {
    ///     bank.lock().unwrap().handle_bus_event(&e.topic, &e.payload);
    /// }, 0, false).unwrap();
    /// ```
    pub fn handle_bus_event(&mut self, topic: &str, payload: &Value) -> TimeReport {
        match topic {
            "game.time_tick" | "game.time_skipped" => self.handle_time_payload(payload),
            _ => TimeReport::default(),
        }
    }

    /// Consume one time payload directly (same path as the bus handler —
    /// tests call this without a bus).
    ///
    /// Reads `total_days` + `year`/`month` (all present in `game.time_tick`
    /// since the boundary-flags update). First sighting only seeds the
    /// watermark — no interest without a measured elapsed span.
    pub fn handle_time_payload(&mut self, payload: &Value) -> TimeReport {
        let mut rep = TimeReport::default();
        let new_day = match payload.get("total_days").and_then(|v| v.as_u64()) {
            Some(d) => d,
            None => {
                self.warn_msg("bank: time payload missing total_days, skipping".to_string());
                return rep;
            }
        };
        let new_ym: Option<(i32, u32)> = match (
            payload.get("year").and_then(|v| v.as_i64()),
            payload.get("month").and_then(|v| v.as_u64()),
        ) {
            (Some(y), Some(m)) => Some((y as i32, (m as u32).clamp(1, 12))),
            _ => None,
        };
        // First sighting (or clock ran backwards after a load): reseed.
        let last_day = match self.last_day {
            None => {
                self.last_day = Some(new_day);
                self.last_ym = new_ym;
                self.seed_loan_watermarks(new_day, new_ym);
                return rep;
            }
            Some(d) => d,
        };
        if new_day < last_day {
            self.last_day = Some(new_day);
            self.last_ym = new_ym;
            self.seed_loan_watermarks(new_day, new_ym);
            return rep;
        }
        let days_elapsed = new_day - last_day;
        rep.days = days_elapsed;
        // Month / year spans (0 when the payload lacks a calendar).
        let (months_elapsed, years_elapsed) = match (self.last_ym, new_ym) {
            (Some((y1, m1)), Some((y2, m2))) => {
                let months =
                    ((y2 as i64 * 12 + m2 as i64) - (y1 as i64 * 12 + m1 as i64)).max(0) as u64;
                (months, if y2 > y1 { (y2 - y1) as u64 } else { 0 })
            }
            _ => (0, 0),
        };
        rep.months = months_elapsed;
        rep.years = years_elapsed;

        if days_elapsed > 0 {
            self.accrue_daily(days_elapsed, &mut rep);
        }
        if months_elapsed > 0 {
            self.accrue_monthly(months_elapsed, &mut rep);
        }
        if years_elapsed > 0 {
            self.accrue_yearly(years_elapsed, &mut rep);
        }
        self.last_day = Some(new_day);
        if new_ym.is_some() {
            self.last_ym = new_ym;
        }
        // Refresh per-loan watermarks so a reload mid-span never double-counts.
        for loan in self.loans.values_mut() {
            if loan.schedule == InterestSchedule::Daily {
                loan.last_daily_day = new_day;
            }
            if new_ym.is_some() {
                loan.last_period = new_ym;
            }
        }
        rep
    }

    /// Seed per-loan watermarks at the first sighting (prevents a fresh
    /// instance from back-charging interest for pre-load time).
    fn seed_loan_watermarks(&mut self, day: u64, ym: Option<(i32, u32)>) {
        for loan in self.loans.values_mut() {
            loan.last_daily_day = day;
            if loan.last_period.is_none() {
                loan.last_period = ym;
            }
        }
    }

    /// Daily cadence: daily-schedule loans + daily-schedule savings.
    /// Capped at 40 years per call so a huge skip can't hang the frame
    /// (remainder is simply dropped with a warning — saves stay loadable).
    fn accrue_daily(&mut self, mut days: u64, rep: &mut TimeReport) {
        if days > 14_600 {
            self.warn_msg(format!("bank: clamping daily accrual {days} -> 14600 days"));
            days = 14_600;
        }
        for _ in 0..days {
            // Loans.
            let ids: Vec<String> = self
                .loans
                .iter()
                .filter(|(_, l)| l.is_open() && l.schedule == InterestSchedule::Daily)
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let (interest, owner, bank) = match self.loans.get_mut(&id) {
                    Some(l) => {
                        let i = l.accrue_once();
                        (i, l.owner.clone(), l.bank_id.clone())
                    }
                    None => continue,
                };
                if interest > 0.0 {
                    rep.loan_interest += interest;
                    self.emit(
                        "bank.interest_accrued",
                        json!({"owner": owner, "loan_id": id, "bank": bank,
                               "kind": "loan", "schedule": "daily", "amount": interest}),
                    );
                }
            }
            // Savings on debit cards whose bank accrues daily.
            self.accrue_savings(InterestSchedule::Daily, rep);
        }
    }

    /// Monthly cadence: monthly loans, credit-card APR, monthly savings,
    /// membership fees, missed-payment tracking.
    fn accrue_monthly(&mut self, months: u64, rep: &mut TimeReport) {
        let months = months.min(1200); // 100-year cap, same rationale as daily.
        for _ in 0..months {
            // Term loans.
            let ids: Vec<String> = self
                .loans
                .iter()
                .filter(|(_, l)| l.is_open() && l.schedule == InterestSchedule::Monthly)
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let (interest, owner, bank) = match self.loans.get_mut(&id) {
                    Some(l) => {
                        let i = l.accrue_once();
                        (i, l.owner.clone(), l.bank_id.clone())
                    }
                    None => continue,
                };
                if interest > 0.0 {
                    rep.loan_interest += interest;
                    self.emit(
                        "bank.interest_accrued",
                        json!({"owner": owner, "loan_id": id, "bank": bank,
                               "kind": "loan", "schedule": "monthly", "amount": interest}),
                    );
                }
            }
            // Credit-card debt accrues at its bank's APR / 12.
            self.accrue_credit_apr(rep);
            // Savings.
            self.accrue_savings(InterestSchedule::Monthly, rep);
            // Membership fees + missed payments.
            self.charge_fees(rep);
            self.track_missed_payments(rep);
        }
    }

    /// Annual cadence: annual loans + annual savings.
    fn accrue_yearly(&mut self, years: u64, rep: &mut TimeReport) {
        let years = years.min(200);
        for _ in 0..years {
            let ids: Vec<String> = self
                .loans
                .iter()
                .filter(|(_, l)| l.is_open() && l.schedule == InterestSchedule::Annually)
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                let (interest, owner, bank) = match self.loans.get_mut(&id) {
                    Some(l) => {
                        let i = l.accrue_once();
                        (i, l.owner.clone(), l.bank_id.clone())
                    }
                    None => continue,
                };
                if interest > 0.0 {
                    rep.loan_interest += interest;
                    self.emit(
                        "bank.interest_accrued",
                        json!({"owner": owner, "loan_id": id, "bank": bank,
                               "kind": "loan", "schedule": "annually", "amount": interest}),
                    );
                }
            }
            self.accrue_savings(InterestSchedule::Annually, rep);
        }
    }

    /// Credit-card monthly APR accrual (rounded to cents per card).
    fn accrue_credit_apr(&mut self, rep: &mut TimeReport) {
        let owners: Vec<String> = self.cards.keys().cloned().collect();
        for owner in owners {
            // Collect first (bank lookup per card) to keep borrows short.
            let mut jobs: Vec<(usize, f64)> = Vec::new();
            if let Some(list) = self.cards.get(&owner) {
                for (i, c) in list.iter().enumerate() {
                    if c.active && c.kind == CardKind::Credit && c.debt > 1e-9 {
                        let apr = self.defs.get(&c.bank_id).map(|d| d.apr).unwrap_or(7.0);
                        jobs.push((i, apr));
                    }
                }
            }
            for (i, apr) in jobs {
                let (interest, id, bank) = {
                    let list = self.cards.get_mut(&owner).expect("owner exists");
                    let c = &mut list[i];
                    let interest = ((c.debt * (apr / 100.0 / 12.0)) * 100.0).round() / 100.0;
                    if interest > 0.0 {
                        c.debt += interest;
                    }
                    (interest, c.card_id.clone(), c.bank_id.clone())
                };
                if interest > 0.0 {
                    rep.credit_interest += interest;
                    self.emit(
                        "bank.interest_accrued",
                        json!({"owner": owner, "card_id": id, "bank": bank,
                               "kind": "credit", "schedule": "monthly", "amount": interest}),
                    );
                }
            }
        }
    }

    /// Savings interest onto debit balances for banks on `schedule`.
    fn accrue_savings(&mut self, schedule: InterestSchedule, rep: &mut TimeReport) {
        let owners: Vec<String> = self.cards.keys().cloned().collect();
        for owner in owners {
            let mut jobs: Vec<(usize, f64)> = Vec::new();
            if let Some(list) = self.cards.get(&owner) {
                for (i, c) in list.iter().enumerate() {
                    if c.active && c.kind == CardKind::Debit && c.balance > 1e-9 {
                        if let Some(def) = self.defs.get(&c.bank_id) {
                            if def.interest_schedule == schedule && def.savings_apr > 0.0 {
                                jobs.push((
                                    i,
                                    super::bank_wallet_loans::period_rate(
                                        def.savings_apr,
                                        schedule,
                                    ),
                                ));
                            }
                        }
                    }
                }
            }
            for (i, rate) in jobs {
                let (paid, id, bank) = {
                    let list = self.cards.get_mut(&owner).expect("owner exists");
                    let c = &mut list[i];
                    let paid = ((c.balance * rate) * 100.0).round() / 100.0;
                    if paid > 0.0 {
                        c.balance += paid;
                    }
                    (paid, c.card_id.clone(), c.bank_id.clone())
                };
                if paid > 0.0 {
                    rep.savings_paid += paid;
                    self.emit(
                        "bank.interest_accrued",
                        json!({"owner": owner, "card_id": id, "bank": bank,
                               "kind": "savings", "schedule": schedule.label(),
                               "amount": paid}),
                    );
                }
            }
        }
    }

    /// Monthly membership fees. Cash covers what it can; the remainder
    /// becomes fee arrears (blocks leaving the bank until repaid).
    fn charge_fees(&mut self, rep: &mut TimeReport) {
        let owners: Vec<String> = self.cards.keys().cloned().collect();
        for owner in owners {
            for bank in self.memberships(&owner) {
                let fee = self
                    .defs
                    .get(&bank)
                    .map(|d| d.subscription_fee)
                    .unwrap_or(0.0);
                if fee <= 0.0 {
                    continue;
                }
                let cash = self.get_cash(&owner);
                let from_cash = cash.min(fee);
                if from_cash > 0.0 {
                    self.cash.insert(owner.clone(), cash - from_cash);
                }
                let short = fee - from_cash;
                if short > 1e-9 {
                    *self
                        .fee_arrears
                        .entry(owner.clone())
                        .or_default()
                        .entry(bank.clone())
                        .or_insert(0.0) += short;
                }
                rep.fees_charged += fee;
                self.emit(
                    "bank.fee_charged",
                    json!({"owner": owner, "bank": bank, "amount": fee,
                           "reason": "subscription", "from_cash": from_cash,
                           "arrears_added": short}),
                );
            }
        }
    }

    /// Missed-payment tracking on month boundaries: a loan that saw no
    /// payment since the last boundary gains a strike + late fee; three
    /// consecutive strikes flip it to `Defaulted` (any payment clears).
    fn track_missed_payments(&mut self, rep: &mut TimeReport) {
        let period = self.last_ym.unwrap_or((1, 1));
        let ids: Vec<String> = self
            .loans
            .iter()
            .filter(|(_, l)| l.is_open())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let paid = self.loans.get(&id).map(|l| l.payments_made).unwrap_or(0);
            match self.month_snap.get(&id).cloned() {
                None => {
                    // First boundary after load/creation — seed, never punish.
                    self.month_snap.insert(id, (period, paid));
                }
                Some((_, at)) if paid != at => {
                    self.month_snap.insert(id.clone(), (period, paid));
                }
                Some(_) => {
                    let (missed, fee, owner, bank) = {
                        let l = self.loans.get_mut(&id).expect("loan exists");
                        // Skip dust balances (a cent left shouldn't default anyone).
                        if l.balance < 1.0 {
                            self.month_snap.insert(id.clone(), (period, paid));
                            continue;
                        }
                        l.missed_payments += 1;
                        l.balance += l.late_fee;
                        rep.late_fees += l.late_fee;
                        if l.missed_payments >= 3 && l.status == LoanStatus::Active {
                            l.status = LoanStatus::Defaulted;
                            rep.newly_defaulted += 1;
                        }
                        (
                            l.missed_payments,
                            l.late_fee,
                            l.owner.clone(),
                            l.bank_id.clone(),
                        )
                    };
                    self.month_snap.insert(id.clone(), (period, paid));
                    self.emit(
                        "bank.fee_charged",
                        json!({"owner": owner, "bank": bank, "loan_id": id,
                               "amount": fee, "reason": "late_fee",
                               "missed_payments": missed}),
                    );
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------

    /// Full finance snapshot for one owner (UI / statements / debugging).
    pub fn statement(&self, owner: &str) -> Value {
        let cards = self.list_cards(owner);
        let loans = self.owner_loans(owner);
        let card_debt: f64 = cards
            .iter()
            .filter(|c| c.kind == CardKind::Credit)
            .map(|c| c.debt)
            .sum();
        let card_cash: f64 = cards
            .iter()
            .filter(|c| c.kind == CardKind::Debit)
            .map(|c| c.balance)
            .sum();
        let loan_debt: f64 = loans
            .iter()
            .filter(|l| l.is_open())
            .map(|l| l.balance)
            .sum();
        json!({
            "owner": owner,
            "wallet_cash": self.get_cash(owner),
            "card_cash": card_cash,
            "card_debt": card_debt,
            "loan_debt": loan_debt,
            "total_debt": card_debt + loan_debt,
            "net_worth": self.get_cash(owner) + card_cash - card_debt - loan_debt,
            "memberships": self.memberships(owner),
            "fee_arrears": self.fee_arrears(owner),
            "cards": cards.iter().map(|c| c.to_save_state()).collect::<Vec<_>>(),
            "loans": loans.iter().map(|l| l.to_save_state()).collect::<Vec<_>>(),
        })
    }

    // ------------------------------------------------------------------
    // Save / load
    // ------------------------------------------------------------------

    /// Snapshot for the save system (store under [`BANK_SAVE_KEY`]).
    pub fn save_state(&self) -> Value {
        let mut cash_map = serde_json::Map::new();
        for (o, v) in &self.cash {
            cash_map.insert(o.clone(), json!(*v));
        }
        let mut cards_map = serde_json::Map::new();
        for (o, list) in &self.cards {
            cards_map.insert(
                o.clone(),
                Value::Array(list.iter().map(|c| c.to_save_state()).collect()),
            );
        }
        // month_snap is persisted too — otherwise reloading would wipe
        // missed-payment strikes (a save/load exploit to dodge default).
        let mut snap_map = serde_json::Map::new();
        for (id, ((y, m), paid)) in &self.month_snap {
            snap_map.insert(id.clone(), json!([y, m, paid]));
        }
        json!({
            "version": BANK_SAVE_VERSION,
            "cash": cash_map,
            "cards": cards_map,
            "loans": self.loans.values().map(|l| l.to_save_state()).collect::<Vec<_>>(),
            "fee_arrears": self.fee_arrears,
            "month_snap": snap_map,
            "card_seq": self.card_seq,
            "loan_seq": self.loan_seq,
            "last_day": self.last_day,
            "last_ym": self.last_ym.map(|(y, m)| json!([y, m])),
        })
    }

    /// Restore from a save entry. Lenient on three shapes:
    /// - v1 (`cash`/`cards`/`loans` maps) — the canonical Rust format;
    /// - archived Python (`cards: {pid: [...]}` with numeric pids — mapped
    ///   to `profile_1:player_<pid>` with a warning);
    /// - legacy wallet/economy (`balances: {...}` — cash only).
    ///
    ///   One corrupt card/loan warns + skips; the rest still load.
    pub fn load_state(&mut self, state: &Value) {
        self.cash.clear();
        self.cards.clear();
        self.loans.clear();
        self.fee_arrears.clear();
        self.month_snap.clear();
        // --- cash: new map shape or legacy balances shape ---
        if let Some(map) = state.get("cash").and_then(|v| v.as_object()) {
            for (o, v) in map {
                if let Some(amt) = v.as_f64().filter(|x| x.is_finite()) {
                    self.cash.insert(o.clone(), amt.max(0.0));
                    self.cards.entry(o.clone()).or_default();
                }
            }
        }
        if let Some(map) = state.get("balances").and_then(|v| v.as_object()) {
            for (o, v) in map {
                if let Some(amt) = v.as_f64().filter(|x| x.is_finite()) {
                    // Numeric keys are legacy player ids -> profile_1 scope.
                    let owner = if o.parse::<u32>().is_ok() {
                        Self::local_owner(1, o.parse().unwrap_or(1))
                    } else {
                        o.clone()
                    };
                    self.cash.insert(owner.clone(), amt.max(0.0));
                    self.cards.entry(owner).or_default();
                }
            }
        }
        // --- cards: {owner: [...]} (numeric keys = legacy python pids) ---
        if let Some(map) = state.get("cards").and_then(|v| v.as_object()) {
            for (key, list) in map {
                let owner = if key.parse::<u32>().is_ok() {
                    let pid: u32 = key.parse().unwrap_or(1);
                    self.warn_msg(format!(
                        "bank: legacy numeric card owner '{key}', mapping to profile_1:player_{pid}"
                    ));
                    Self::local_owner(1, pid)
                } else {
                    key.clone()
                };
                self.cards.entry(owner.clone()).or_default();
                if let Some(arr) = list.as_array() {
                    for entry in arr {
                        match BankCard::from_save_state(entry) {
                            Ok(c) => {
                                // Canonicalise the bank id when the catalog knows it.
                                let mut c = c;
                                if let Some(canon) = self.defs.canonical_id(&c.bank_id) {
                                    c.bank_id = canon;
                                }
                                self.cards.get_mut(&owner).expect("owner row").push(c);
                            }
                            Err(e) => self.warn_msg(format!(
                                "bank: skipping corrupt card for '{owner}': {e}"
                            )),
                        }
                    }
                }
            }
        }
        // --- loans ---
        if let Some(arr) = state.get("loans").and_then(|v| v.as_array()) {
            for entry in arr {
                match Loan::from_save_state(entry) {
                    Ok(mut l) => {
                        if let Some(canon) = self.defs.canonical_id(&l.bank_id) {
                            l.bank_id = canon;
                        }
                        self.cards.entry(l.owner.clone()).or_default();
                        self.cash.entry(l.owner.clone()).or_insert(0.0);
                        self.loans.insert(l.loan_id.clone(), l);
                    }
                    Err(e) => self.warn_msg(format!("bank: skipping corrupt loan: {e}")),
                }
            }
        }
        // --- fee arrears ---
        if let Some(map) = state.get("fee_arrears").and_then(|v| v.as_object()) {
            for (o, banks) in map {
                if let Some(bm) = banks.as_object() {
                    for (b, amt) in bm {
                        if let Some(a) = amt.as_f64().filter(|x| x.is_finite() && *x > 0.0) {
                            self.fee_arrears
                                .entry(o.clone())
                                .or_default()
                                .insert(b.clone(), a);
                        }
                    }
                }
            }
        }
        // Missed-payment snapshots (absent in pre-v1 saves — lazily reseeds,
        // so the first month after loading an old save is never a strike).
        if let Some(map) = state.get("month_snap").and_then(|v| v.as_object()) {
            for (id, v) in map {
                if let Some(arr) = v.as_array() {
                    if arr.len() == 3 {
                        if let (Some(y), Some(m), Some(paid)) =
                            (arr[0].as_i64(), arr[1].as_u64(), arr[2].as_u64())
                        {
                            self.month_snap
                                .insert(id.clone(), ((y as i32, m as u32), paid as u32));
                        }
                    }
                }
            }
        }
        self.card_seq = state.get("card_seq").and_then(|v| v.as_u64()).unwrap_or(0);
        self.loan_seq = state.get("loan_seq").and_then(|v| v.as_u64()).unwrap_or(0);
        self.last_day = state.get("last_day").and_then(|v| v.as_u64());
        self.last_ym = state.get("last_ym").and_then(|v| {
            let a = v.as_array()?;
            if a.len() != 2 {
                return None;
            }
            Some((a[0].as_i64()? as i32, a[1].as_u64()? as u32))
        });
    }

    // ------------------------------------------------------------------
    // Internal helpers
    // ------------------------------------------------------------------

    /// Emit one bus event (panicking sinks are caught — finance logic first).
    fn emit(&self, topic: &str, payload: Value) {
        let sink = &self.events;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sink(topic, payload);
        }));
    }

    /// Balance snapshot: always `bank.balance_changed`, plus the legacy
    /// numeric `economy.balance_changed` for local owners.
    fn emit_balance(&self, owner: &str) {
        let cards = self.cards.get(owner);
        let card_debt: f64 = cards
            .map(|l| {
                l.iter()
                    .filter(|c| c.active && c.kind == CardKind::Credit)
                    .map(|c| c.debt)
                    .sum()
            })
            .unwrap_or(0.0);
        let loan_debt: f64 = self
            .loans
            .values()
            .filter(|l| l.owner == owner && l.is_open())
            .map(|l| l.balance)
            .sum();
        let cash = self.get_cash(owner);
        self.emit(
            "bank.balance_changed",
            json!({"owner": owner, "wallet_cash": cash,
                   "card_debt": card_debt, "loan_debt": loan_debt,
                   "total_debt": card_debt + loan_debt}),
        );
        if let Some((_, player)) = Self::parse_local_owner(owner) {
            self.emit(
                "economy.balance_changed",
                json!({"player_id": player, "balance": cash}),
            );
        }
    }

    /// Warning sink that can never break finance logic.
    fn warn_msg(&self, msg: String) {
        let sink = &self.warn;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            sink(msg);
        }));
    }
}

/// Validate a money amount. `allow_zero` covers admin `set_cash(0)`;
/// every other entry point needs strictly positive money.
fn check_amount(amount: f64, allow_zero: bool) -> Result<(), String> {
    if !amount.is_finite() {
        return Err("amount must be a finite number".to_string());
    }
    if allow_zero {
        if amount < 0.0 {
            return Err("amount cannot be negative".to_string());
        }
    } else if amount <= 0.0 {
        return Err("amount must be > 0".to_string());
    }
    if amount > 1e15 {
        return Err("amount exceeds the $1,000,000,000,000,000 cap".to_string());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn sys() -> BankWalletSystem {
        BankWalletSystem::new()
    }

    fn owner() -> String {
        BankWalletSystem::local_owner(1, 1)
    }

    /// System wired to a capture buffer for bus assertions.
    fn sys_capture() -> (BankWalletSystem, Arc<Mutex<Vec<(String, Value)>>>) {
        let captured: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = Arc::clone(&captured);
        let mut s = BankWalletSystem::new();
        s.set_event_sink(Arc::new(move |topic, payload| {
            cap.lock().unwrap().push((topic.to_string(), payload));
        }));
        (s, captured)
    }

    /// Drive time: seed at (day, y, m) then advance to (day, y, m).
    fn advance(s: &mut BankWalletSystem, from: (u64, i32, u32), to: (u64, i32, u32)) -> TimeReport {
        s.handle_time_payload(&json!({"total_days": from.0, "year": from.1, "month": from.2}));
        s.handle_time_payload(&json!({"total_days": to.0, "year": to.1, "month": to.2}))
    }

    #[test]
    fn local_owner_format_and_parse() {
        assert_eq!(BankWalletSystem::local_owner(1, 1), "profile_1:player_1");
        assert_eq!(
            BankWalletSystem::parse_local_owner("profile_3:player_2"),
            Some((3, 2))
        );
        assert_eq!(BankWalletSystem::parse_local_owner("mp:peer:x"), None);
        assert_eq!(BankWalletSystem::parse_local_owner("garbage"), None);
    }

    #[test]
    fn wallet_validation_rejects_garbage() {
        let mut s = sys();
        let o = owner();
        assert!(s.add_cash(&o, f64::NAN).is_err());
        assert!(s.add_cash(&o, f64::INFINITY).is_err());
        assert!(s.add_cash(&o, -5.0).is_err());
        assert!(s.add_cash(&o, 0.0).is_err());
        assert!(s.set_cash(&o, -1.0).is_err());
        assert_eq!(s.get_cash(&o), 0.0);
    }

    #[test]
    fn wallet_add_deduct_round_trip() {
        let mut s = sys();
        let o = owner();
        assert_eq!(s.add_cash(&o, 100.0).unwrap(), 100.0);
        assert!(s.deduct_cash(&o, 40.0).unwrap());
        assert!((s.get_cash(&o) - 60.0).abs() < 1e-9);
        assert!(!s.deduct_cash(&o, 61.0).unwrap()); // short: no change
        assert!((s.get_cash(&o) - 60.0).abs() < 1e-9);
    }

    #[test]
    fn join_pay_fund_flow() {
        let mut s = sys();
        let o = owner();
        s.add_cash(&o, 20_000.0).unwrap();
        let cards = s.join_bank(&o, "westbank").unwrap(); // case-insensitive
        assert_eq!(cards.len(), 2);
        // Joining again is idempotent (no duplicate cards).
        assert_eq!(s.join_bank(&o, "Westbank").unwrap().len(), 2);
        assert_eq!(s.list_cards(&o).len(), 2);
        assert!(s.join_bank(&o, "No Such Bank").is_err());

        // Debit starts empty — pay fails until funded.
        assert!(s.pay_with_card(&o, "Westbank_debit", 100.0, "").is_err());
        let debit_id = cards
            .iter()
            .find(|c| c.kind == CardKind::Debit)
            .unwrap()
            .card_id
            .clone();
        s.fund_card(&o, &debit_id, 5_000.0).unwrap();
        assert!((s.get_cash(&o) - 15_000.0).abs() < 1e-9);
        s.pay_with_card(&o, &debit_id, 1_000.0, "groceries")
            .unwrap();
        assert!((s.find_card(&o, &debit_id).unwrap().balance - 4_000.0).abs() < 1e-9);

        // Credit raises debt.
        let credit_id = cards
            .iter()
            .find(|c| c.kind == CardKind::Credit)
            .unwrap()
            .card_id
            .clone();
        s.pay_with_card(&o, &credit_id, 2_000.0, "engine").unwrap();
        assert!((s.find_card(&o, &credit_id).unwrap().debt - 2_000.0).abs() < 1e-9);
        s.pay_credit(&o, &credit_id, 500.0, PaySource::Wallet)
            .unwrap();
        assert!((s.find_card(&o, &credit_id).unwrap().debt - 1_500.0).abs() < 1e-9);
    }

    #[test]
    fn individual_debit_and_credit_accounts_are_idempotent() {
        let mut s = sys();
        let o = owner();
        let credit = s.open_account(&o, "Westbank", CardKind::Credit).unwrap();
        let repeated = s.open_account(&o, "westbank", CardKind::Credit).unwrap();

        assert_eq!(credit, repeated);
        assert_eq!(credit.kind, CardKind::Credit);
        assert_eq!(credit.credit_limit, 35_000.0);
        assert_eq!(s.list_cards(&o), vec![credit]);

        let debit = s.open_account(&o, "Westbank", CardKind::Debit).unwrap();
        assert_eq!(debit.kind, CardKind::Debit);
        assert_eq!(debit.debit_limit, 15_000.0);
        assert_eq!(s.list_cards(&o).len(), 2);
    }

    #[test]
    fn leave_bank_requires_clear_debt_and_refunds_debit() {
        let mut s = sys();
        let o = owner();
        s.add_cash(&o, 10_000.0).unwrap();
        s.join_bank(&o, "Budget Direct").unwrap();
        let cards = s.list_cards(&o);
        let credit = cards
            .iter()
            .find(|c| c.kind == CardKind::Credit)
            .unwrap()
            .card_id
            .clone();
        let debit = cards
            .iter()
            .find(|c| c.kind == CardKind::Debit)
            .unwrap()
            .card_id
            .clone();
        s.pay_with_card(&o, &credit, 500.0, "").unwrap();
        assert!(s.leave_bank(&o, "Budget Direct").is_err()); // debt blocks
        s.pay_credit(&o, &credit, 500.0, PaySource::Wallet).unwrap();
        s.fund_card(&o, &debit, 300.0).unwrap();
        let refunded = s.leave_bank(&o, "Budget Direct").unwrap();
        assert!((refunded - 300.0).abs() < 1e-9); // debit refunded to wallet
        assert!(s.list_cards(&o).is_empty());
    }

    #[test]
    fn loan_take_repay_and_cap() {
        let mut s = sys();
        let o = owner();
        s.join_bank(&o, "Westbank").unwrap();
        // Must be a member; unknown banks and over-limit principals refuse.
        assert!(s.take_loan(&o, "Nope", 100.0, None, None).is_err());
        assert!(s
            .take_loan(&o, "Westbank", 1_000_000.0, None, None)
            .is_err());
        let before = s.get_cash(&o);
        let loan = s
            .take_loan(&o, "Westbank", 10_000.0, Some(12), None)
            .unwrap();
        assert_eq!(loan.term_months, 12);
        assert!((s.get_cash(&o) - before - 10_000.0).abs() < 1e-9); // disbursed
        let applied = s
            .repay_loan(&o, &loan.loan_id, 3_000.0, PaySource::Wallet)
            .unwrap();
        assert!((applied - 3_000.0).abs() < 1e-9);
        // Overpay caps at the balance and closes the loan.
        let applied2 = s
            .repay_loan(&o, &loan.loan_id, 99_000.0, PaySource::Wallet)
            .unwrap();
        assert!((applied2 - 7_000.0).abs() < 1e-6);
        assert_eq!(s.loan_info(&loan.loan_id).unwrap().status, LoanStatus::Paid);
    }

    #[test]
    fn monthly_loan_interest_accrues_on_month_boundary() {
        let mut s = sys();
        let o = owner();
        s.join_bank(&o, "Westbank").unwrap(); // 8% loan APR, monthly
        let loan = s
            .take_loan(&o, "Westbank", 12_000.0, Some(12), None)
            .unwrap();
        let rep = advance(&mut s, (0, 1, 1), (31, 1, 2)); // Jan -> Feb
        assert_eq!(rep.months, 1);
        // 12000 * 8% / 12 = 80.00
        assert!((rep.loan_interest - 80.0).abs() < 0.01, "{rep:?}");
        assert!((s.loan_info(&loan.loan_id).unwrap().balance - 12_080.0).abs() < 0.01);
    }

    #[test]
    fn daily_and_annual_schedules_accrue_on_their_cadence() {
        let mut s = sys();
        let o = owner();
        s.join_bank(&o, "Westbank").unwrap();
        let d = s
            .take_loan(
                &o,
                "Westbank",
                36_500.0,
                Some(12),
                Some(InterestSchedule::Daily),
            )
            .unwrap();
        // Same month, +10 days: only the daily loan moves (Westbank fee is 0).
        let rep = advance(&mut s, (0, 1, 1), (10, 1, 1));
        assert_eq!(rep.days, 10);
        assert!(rep.loan_interest > 0.0);
        assert!(s.loan_info(&d.loan_id).unwrap().balance > 36_500.0);

        let mut s2 = sys();
        let o2 = owner();
        s2.join_bank(&o2, "Westbank").unwrap();
        let a = s2
            .take_loan(
                &o2,
                "Westbank",
                10_000.0,
                Some(12),
                Some(InterestSchedule::Annually),
            )
            .unwrap();
        // +1 day only: annual loan untouched.
        let rep2 = advance(&mut s2, (0, 1, 1), (1, 1, 1));
        assert!((s2.loan_info(&a.loan_id).unwrap().balance - 10_000.0).abs() < 1e-9);
        assert_eq!(rep2.loan_interest, 0.0);
        // Year boundary: full APR applies (~8% of balance). The balance also
        // carries monthly late fees (no payments were made), so assert ranges
        // rather than an exact figure — interest is what this test proves.
        let rep3 = advance(&mut s2, (1, 1, 1), (366, 2, 1));
        assert!(rep3.years >= 1);
        let info = s2.loan_info(&a.loan_id).unwrap();
        assert!(info.total_interest > 799.0, "interest missing: {info:?}");
        assert!(info.balance > 10_800.0, "no annual accrual: {info:?}");
    }

    #[test]
    fn subscription_fees_charge_cash_then_arrears() {
        let mut s = sys();
        let o = owner();
        s.add_cash(&o, 100.0).unwrap();
        s.join_bank(&o, "Coastal Credit").unwrap(); // $25/mo
        let rep = advance(&mut s, (0, 1, 1), (31, 1, 2));
        assert!((rep.fees_charged - 25.0).abs() < 1e-9);
        assert!((s.get_cash(&o) - 75.0).abs() < 1e-9);
        // Drain cash: next month becomes arrears, and leaving is blocked.
        s.deduct_cash(&o, 75.0).unwrap();
        advance(&mut s, (31, 1, 2), (62, 1, 3));
        assert!((s.fee_arrears(&o)["Coastal Credit"] - 25.0).abs() < 1e-9);
        assert!(s.leave_bank(&o, "Coastal Credit").is_err());
        s.add_cash(&o, 25.0).unwrap();
        s.pay_fee_arrears(&o, "Coastal Credit", 25.0).unwrap();
        assert!(s.leave_bank(&o, "Coastal Credit").is_ok());
    }

    #[test]
    fn missed_payments_default_after_three_months() {
        let mut s = sys();
        let o = owner();
        s.join_bank(&o, "Westbank").unwrap();
        s.add_cash(&o, 50_000.0).unwrap();
        let loan = s
            .take_loan(&o, "Westbank", 12_000.0, Some(36), None)
            .unwrap();
        // Month boundaries with no payment strike the loan. The first
        // boundary after creation only seeds the tracker (grace month), so
        // three strikes need four advances: seed, strike 1, strike 2, strike 3.
        advance(&mut s, (0, 1, 1), (31, 1, 2));
        advance(&mut s, (31, 1, 2), (59, 1, 3));
        assert_eq!(
            s.loan_info(&loan.loan_id).unwrap().status,
            LoanStatus::Active
        );
        advance(&mut s, (59, 1, 3), (90, 1, 4));
        assert_eq!(
            s.loan_info(&loan.loan_id).unwrap().status,
            LoanStatus::Active
        );
        advance(&mut s, (90, 1, 4), (120, 1, 5));
        assert_eq!(
            s.loan_info(&loan.loan_id).unwrap().status,
            LoanStatus::Defaulted
        );
        // Any payment clears the default.
        s.repay_loan(&o, &loan.loan_id, 100.0, PaySource::Wallet)
            .unwrap();
        assert_eq!(
            s.loan_info(&loan.loan_id).unwrap().status,
            LoanStatus::Active
        );
    }

    #[test]
    fn owners_are_fully_isolated() {
        let mut s = sys();
        let a = BankWalletSystem::local_owner(1, 1);
        let b = BankWalletSystem::local_owner(1, 2);
        let mp = "mp:peer7:Toaster".to_string(); // future multiplayer shape
        s.add_cash(&a, 1000.0).unwrap();
        s.add_cash(&mp, 500.0).unwrap();
        s.join_bank(&a, "Westbank").unwrap();
        assert!((s.get_cash(&b) - 0.0).abs() < 1e-9);
        assert!(s.list_cards(&b).is_empty());
        assert!(s.list_cards(&mp).is_empty());
        // A loan for one owner never appears in another's statement.
        s.take_loan(&a, "Westbank", 1000.0, None, None).unwrap();
        assert!(s.owner_loans(&b).is_empty());
        assert_eq!(s.owner_loans(&a).len(), 1);
    }

    #[test]
    fn bus_emits_balance_and_legacy_economy_event() {
        let (mut s, cap) = sys_capture();
        let o = owner();
        s.add_cash(&o, 50.0).unwrap();
        let topics: Vec<String> = cap.lock().unwrap().iter().map(|(t, _)| t.clone()).collect();
        assert!(topics.contains(&"bank.balance_changed".to_string()));
        // Local owners also get the legacy numeric event for old dashboards.
        assert!(topics.contains(&"economy.balance_changed".to_string()));
        // Remote (multiplayer) owners only get the string-owner event.
        cap.lock().unwrap().clear();
        s.add_cash("mp:peer:x", 10.0).unwrap();
        let topics2: Vec<String> = cap.lock().unwrap().iter().map(|(t, _)| t.clone()).collect();
        assert!(topics2.contains(&"bank.balance_changed".to_string()));
        assert!(!topics2.contains(&"economy.balance_changed".to_string()));
    }

    #[test]
    fn save_round_trip_preserves_everything() {
        let mut s = sys();
        let o = owner();
        s.add_cash(&o, 1234.0).unwrap();
        s.join_bank(&o, "Westbank").unwrap();
        let cards = s.list_cards(&o);
        s.fund_card(&o, &cards[0].card_id, 200.0).unwrap();
        let loan = s.take_loan(&o, "Westbank", 5000.0, None, None).unwrap();
        advance(&mut s, (0, 1, 1), (31, 1, 2)); // accrue interest + watermark
        let state = s.save_state();

        let mut s2 = sys();
        s2.load_state(&state);
        assert!((s2.get_cash(&o) - s.get_cash(&o)).abs() < 1e-9);
        assert_eq!(s2.list_cards(&o).len(), 2);
        assert!(
            (s2.loan_info(&loan.loan_id).unwrap().balance
                - s.loan_info(&loan.loan_id).unwrap().balance)
                .abs()
                < 1e-9
        );
        // Continuing time after a reload accrues exactly once (no double-count).
        let b1 = s.loan_info(&loan.loan_id).unwrap().balance;
        advance(&mut s, (31, 1, 2), (59, 1, 3));
        advance(&mut s2, (31, 1, 2), (59, 1, 3));
        assert!(
            (s.loan_info(&loan.loan_id).unwrap().balance
                - s2.loan_info(&loan.loan_id).unwrap().balance)
                .abs()
                < 0.02
        );
        assert!(s2.loan_info(&loan.loan_id).unwrap().balance > b1);
    }

    #[test]
    fn legacy_python_save_shape_loads() {
        let mut s = sys();
        // Archived Python wrote {"cards": {pid: [...]}} with numeric pids.
        let state = json!({
            "cards": {
                "1": [{
                    "card_id": "card_1", "bank": "Westbank", "type": "debit",
                    "number": "x", "expiry": "12/29",
                    "debit_limit": 15000, "credit_limit": 35000,
                    "debt": 0.0, "balance": 77.0, "active": true
                },
                {"card_id": 42} // corrupt: warns + skips, rest still loads
                ]
            },
            "balances": {"1": 500.0}
        });
        s.load_state(&state);
        let o = BankWalletSystem::local_owner(1, 1);
        assert_eq!(s.list_cards(&o).len(), 1);
        assert!((s.get_cash(&o) - 500.0).abs() < 1e-9);
    }
}
