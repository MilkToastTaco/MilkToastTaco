# Bank + Wallet System

> **Status:** v1 — 2026-09-26
> **Location:** `game/src/gameplay/bank_wallet_system/`
> **Bus topics:** `bank.*` (11 topics) + legacy `economy.balance_changed`
> **Catalog:** `data/banks.xml`

---

## Overview

The single owner of everything about player finances: **wallet cash**,
**bank cards** (debit + credit, many banks per player), **term loans** with
scheduled interest, and **monthly membership fees** — all driven by game
time through the event bus.

```
BankWalletSystem (one instance per loaded save)
  ├─ wallet cash per owner .......... add_cash / deduct_cash / set_cash
  ├─ cards per owner ................ join_bank / pay_with_card / fund_card /
  │                                    withdraw_card / pay_credit / transfer_between_cards
  ├─ term loans per owner ........... take_loan / repay_loan (interest auto-accrues)
  ├─ fees .......................... monthly subscription + late fees + arrears
  ├─ time hook ...................... handle_bus_event("game.time_tick" | "game.time_skipped")
  ├─ statements ..................... statement(owner) -> JSON snapshot
  └─ save/load ...................... save_state() / load_state() under key "bank"
```

Design rules (same as the other Rust systems):

- **No global state.** One `BankWalletSystem` per loaded save.
- **Injectable sinks.** The bus is a closure (`set_event_sink`); panics in
  it are caught and dropped. Finance logic never breaks because of the bus.
- **Lenient loading.** One corrupt card/loan warns + skips; the rest load.
  Old Python saves (`cards: {pid: [...]}`) map onto `profile_1:player_<pid>`.
- **Validated money.** NaN/inf/negatives rejected; $10¹⁵ cap.

---

## Identity: profiles, saves, multiplayer

Every money holder is an opaque `owner: String`:

| Holder | Owner id | Notes |
|---|---|---|
| Local player | `profile_<p>:player_<n>` | `p` = 1–20 (launcher profile folders), `n` = the couch-player slot inside that profile's save. Build with `local_owner(p, n)`. |
| Future multiplayer peer | `mp:<peer>:<name>` (any unique string) | No code changes needed — owners are just keys. |

- **Multiple profiles:** each launcher profile (`saves/profile_<id>/`) has its
  own one save, and each save gets its own `BankWalletSystem` — balances can
  never leak between profiles (or between the couch players inside one).
- **Multiple players per save:** local co-op / split-screen players are just
  more owners (`player_1`, `player_2`, …) in the same instance.
- **Multiplayer-ready:** remote holders use `mp:…` ids. Per-owner isolation
  is total (cash, cards, loans, arrears are all keyed by owner), so the only
  future work is deciding who may *authorize* operations for a remote owner —
  the storage layer already handles it.

`parse_local_owner()` extracts `(profile, player)` for local ids (used to
emit the legacy numeric `economy.balance_changed` for old dashboards).
Remote ids return `None` and only ever get the string-owner `bank.*` events.

---

## Wallet cash

Cash on hand per owner. `add_cash` (paychecks, sales, loan disbursement),
`deduct_cash` (returns `false` when short — never goes negative via this
path), `set_cash` (admin), `can_afford` (check).

---

## Cards

`open_account(owner, bank, kind)` issues a **single debit or credit** account
and is idempotent for that owner, bank and kind. `join_bank(owner, bank)`
retains the existing convenience behavior of issuing a **debit + credit**
pair. Card limits snapshot the bank catalog at issue time, so catalog
rebalancing never rewrites live cards.

- **Debit** — prefunded. `fund_card` moves wallet cash onto it,
  `withdraw_card` moves it back. `pay_with_card` checks the per-transaction
  `debit_limit` AND the loaded balance.
- **Credit** — a credit line. `pay_with_card` raises `debt` toward
  `credit_limit`. `pay_credit` pays debt down from the wallet or a debit
  card. Debt accrues the bank's `apr / 12` every month boundary.
- `transfer_between_cards` moves debit cash ↔ credit debt (credit
  destinations cap at the debt — no overpay).
- `leave_bank` needs zero credit debt and zero fee arrears; any debit
  balance is auto-refunded to the wallet.

Card lookup accepts exact ids, case-insensitive ids, and `Bank_kind`
shorthand (`Westbank_debit`) like the archived Python system did.

---

## Loans + interest

`take_loan(owner, bank, principal, term_override, schedule_override)` —
must be a member of the bank, principal within the bank's `loan_limit`.
Disburses to **wallet cash**. `repay_loan` from wallet or debit card caps
at the balance (excess stays in the source) and closes the loan at zero.

Interest accrues automatically via the time hook on the loan's schedule:

| Schedule | Accrues | Rate per step |
|---|---|---|
| `daily` | each in-game day | `apr / 365` |
| `monthly` | each month boundary | `apr / 12` |
| `annually` | each year boundary | `apr` |

Rounded to cents per step. Savings work the same way in reverse: debit
balances earn the bank's `savings_apr` on the bank's schedule.

**Missed payments:** each month boundary with no payment on an open loan
adds the bank's `late_fee` and a strike; 3 consecutive strikes flip the
loan to `defaulted` (any payment clears it). The first boundary after a
loan is created (or a save is loaded) is a grace month — never a strike.
Strike snapshots persist in saves, so reloading can't dodge a default.

`min_payment_due()` = max(`min_payment_pct`% of balance,
`balance / remaining_months`) so loans always amortise inside their term.

---

## Membership fees

On each month boundary, every membership's `subscription_fee` is taken
from wallet cash. Shortfall becomes **fee arrears** (per owner per bank,
no interest) which block `leave_bank` until repaid via `pay_fee_arrears`.

---

## Time hook (event bus)

The system never imports the time system. Subscribe two topics at startup:

```rust
for topic in ["game.time_tick", "game.time_skipped"] {
    let b = Arc::clone(&bank);
    bus.subscribe(topic, move |e| {
        b.lock().unwrap().handle_bus_event(&e.topic, &e.payload);
    }, 0, false).unwrap();
}
```

`handle_time_payload` reads `total_days` + `year`/`month`, diffs against
its watermark, and runs daily/monthly/annual accrual (with 40yr/100yr/200yr
per-call caps so a huge skip can't hang a frame). First sighting only
seeds the watermark — a fresh instance never back-charges. A backwards
clock (older save loaded) reseeds without accruing.

The game-time update that ships with this system: `game.time_tick` and
`game.time_skipped` now also carry `prev_total_days`, `days_elapsed`,
`day_changed`, `month_changed`, `year_changed` (purely additive — old
listeners are unaffected). See `docs/game_time.md`.

---

## Bus events

All shapes in `data/bus_events.xml`. Summary:

| Topic | When |
|---|---|
| `bank.balance_changed` | any cash/debt change (`owner`, `wallet_cash`, `card_debt`, `loan_debt`, `total_debt`) |
| `economy.balance_changed` | same, legacy numeric shape for local owners only |
| `bank.card_issued` / `bank.card_closed` | cards created / closed |
| `bank.payment` | card spend or credit repayment |
| `bank.transfer` | wallet ↔ card or card ↔ card movement |
| `bank.loan_created` | loan taken (principal, APR, schedule, term) |
| `bank.interest_accrued` | interest step (`kind`: `loan` \| `credit` \| `savings`) |
| `bank.loan_payment` / `bank.loan_closed` | repayment applied / loan paid off |
| `bank.fee_charged` | subscription, late fee, or arrears adjustment (`reason`) |
| `bank.membership_changed` | joined / left a bank |

---

## Saves

Stored under key **`"bank"`** (matches the archived Python section, so the
same save files keep working). Registry aliases `bank_cards`, `wallet`,
`economy`, `bank_wallet` → `bank`. Game modes: `["all"]` (career,
multiplayer, military all include finances).

```rust
registry.register_fns("bank",
    move || Ok(b.lock().unwrap().save_state()),
    move |v| { b.lock().unwrap().load_state(v); Ok(()) },
    vec![]).unwrap();
```

`statement(owner)` returns a full JSON snapshot (cash, card cash/debt,
loan debt, net worth, memberships, arrears, cards, loans) for UI.

---

## Game3D integration

The 3D game uses this same finance engine through its Bevy `Wallet` resource.
Its `open_account`, `accounts`, `credit`, `debit` and `can_afford` methods
provide a small entry point for future gameplay systems, while
`system()` / `system_mut()` expose the full API for payments, transfers,
statements and save snapshots. Player owners are independent string ids such
as `game3d:player_1`.

The 3D renderer does not yet have profile-save integration, so its wallet is
session-only. Bank definitions still come from the shared `data/banks.xml`.

---

## `data/banks.xml` reference

Old fields (`debit_limit`, `credit_limit`, `apr`, `subscription_fee`,
`color`, `icon`, `tier`, `description`) are unchanged. New optional fields
(missing = default, old files still load — enforced by
`bank_wallet_validate` tests):

| Field | Default | Meaning |
|---|---|---|
| `savings_apr` | 1.0 | annual % paid on debit balances |
| `loan_apr` | 8.0 | annual % charged on term loans |
| `loan_limit` | 25000 | max principal per single loan |
| `loan_term_months` | 24 | default term (1–360) |
| `interest_schedule` | monthly | `daily` \| `monthly` \| `annually` |
| `late_fee` | 25 | added per missed monthly payment |
| `min_payment_pct` | 2.0 | minimum monthly payment, % of balance |

---

## Files

| File | Purpose |
|---|---|
| `bank_wallet_defs.rs` | `BankDef` + `BankDefs` XML catalog loader |
| `bank_wallet_cards.rs` | `BankCard` + `CardKind` data |
| `bank_wallet_loans.rs` | `Loan` + pure interest math |
| `bank_wallet_system.rs` | `BankWalletSystem` (API, time hook, saves) |
| `bank_wallet_validate.rs` | strict authoring checks for `banks.xml` |
