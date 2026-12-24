//! Bank cards for the MTT bank + wallet system
//! (`game/src/gameplay/bank_wallet_system/bank_wallet_cards.rs`).
//!
//! A player can hold **many cards across many banks** (the archived Python
//! system already worked this way). Two kinds:
//!
//! - `Debit` — prefunded: holds a `balance` of real cash moved onto it.
//!   Spending checks the per-transaction `debit_limit` AND the balance.
//! - `Credit` — a credit line: spending raises `debt` toward `credit_limit`.
//!   Paying down debt restores availability.
//!
//! Cards are plain data — all business rules live in
//! [`super::bank_wallet_system::BankWalletSystem`].

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// CardKind
// ---------------------------------------------------------------------------

/// Debit (prefunded cash) or credit (borrowed line) card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CardKind {
    /// Prefunded: spends from `balance`, capped per-transaction by `debit_limit`.
    #[default]
    Debit,
    /// Credit line: spends raise `debt` toward `credit_limit`.
    Credit,
}

impl CardKind {
    /// Parse from save/XML text. Unknown values fall back to `Debit`
    /// (lenient — one bad row must never kill a whole save).
    pub fn parse_lenient(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "credit" | "cred" | "c" => Self::Credit,
            _ => Self::Debit,
        }
    }

    /// Canonical label for saves and bus payloads.
    pub fn label(self) -> &'static str {
        match self {
            Self::Debit => "debit",
            Self::Credit => "credit",
        }
    }
}

impl std::fmt::Display for CardKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

// ---------------------------------------------------------------------------
// BankCard
// ---------------------------------------------------------------------------

/// One bank card owned by one finance owner (see `owner` docs in the system).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BankCard {
    /// Unique id, e.g. `card_profile_1_player_1_westbank_debit_a1b2c3`.
    pub card_id: String,
    /// Canonical bank id (matches a [`super::bank_wallet_defs::BankDef::id`]).
    pub bank_id: String,
    /// Debit or credit.
    pub kind: CardKind,
    /// Masked display number (never a real PAN — flavour only).
    pub number: String,
    /// Expiry display `MM/YY` (flavour only, never enforced).
    pub expiry: String,
    /// Snapshot of the bank's per-transaction debit cap at issue time.
    pub debit_limit: f64,
    /// Snapshot of the bank's credit line at issue time.
    pub credit_limit: f64,
    /// Credit cards: outstanding debt. Debit cards: always 0.
    pub debt: f64,
    /// Debit cards: cash loaded onto the card. Credit cards: always 0.
    pub balance: f64,
    /// Closed cards are kept for history but hidden from listings.
    pub active: bool,
    /// In-game total-days stamp at issue (for statements / debugging).
    pub created_day: u64,
}

impl BankCard {
    /// Money available to spend right now.
    ///
    /// - Debit: the loaded `balance`.
    /// - Credit: `credit_limit - debt` (floored at 0).
    pub fn available(&self) -> f64 {
        match self.kind {
            CardKind::Debit => self.balance.max(0.0),
            CardKind::Credit => (self.credit_limit - self.debt).max(0.0),
        }
    }

    /// Serialise for saves (flat JSON object, save-codec compatible).
    pub fn to_save_state(&self) -> serde_json::Value {
        serde_json::json!({
            "card_id": self.card_id,
            "bank": self.bank_id,
            "bank_id": self.bank_id,
            "type": self.kind.label(),
            "number": self.number,
            "expiry": self.expiry,
            "debit_limit": self.debit_limit,
            "credit_limit": self.credit_limit,
            "debt": self.debt,
            "balance": self.balance,
            "active": self.active,
            "created_day": self.created_day,
        })
    }

    /// Restore from a save entry. Lenient: accepts both the new shape and
    /// the archived Python shape (`bank` key, `type` string). Garbage
    /// numbers fall back to 0, unknown kinds fall back to debit, non-dict
    /// input errors (so the caller can warn + skip that one card).
    pub fn from_save_state(v: &serde_json::Value) -> Result<Self, String> {
        if !v.is_object() {
            return Err(format!(
                "card entry must be an object, got {}",
                v.as_str().unwrap_or("non-object")
            ));
        }
        let str_field = |keys: &[&str], default: &str| -> String {
            keys.iter()
                .filter_map(|k| v.get(*k).and_then(|x| x.as_str()))
                .next()
                .unwrap_or(default)
                .to_string()
        };
        let num_field = |keys: &[&str], default: f64| -> f64 {
            keys.iter()
                .filter_map(|k| v.get(*k).and_then(|x| x.as_f64()))
                .next()
                .filter(|x| x.is_finite())
                .unwrap_or(default)
                .max(0.0)
        };
        let card_id = str_field(&["card_id", "id"], "");
        if card_id.trim().is_empty() {
            return Err("card entry missing card_id".to_string());
        }
        let kind_raw = str_field(&["type", "kind"], "debit");
        Ok(BankCard {
            card_id,
            bank_id: str_field(&["bank_id", "bank"], "Westbank"),
            kind: CardKind::parse_lenient(&kind_raw),
            number: str_field(&["number"], "••••"),
            expiry: str_field(&["expiry"], "12/29"),
            debit_limit: num_field(&["debit_limit"], 0.0),
            credit_limit: num_field(&["credit_limit"], 0.0),
            debt: num_field(&["debt"], 0.0),
            balance: num_field(&["balance"], 0.0),
            active: v.get("active").and_then(|x| x.as_bool()).unwrap_or(true),
            created_day: v.get("created_day").and_then(|x| x.as_u64()).unwrap_or(0),
        })
    }
}

// ---------------------------------------------------------------------------
// Display-number helpers (flavour only — never real PANs)
// ---------------------------------------------------------------------------

/// Deterministic masked number from a counter (no RNG needed — keeps tests
/// stable and avoids pulling `rand` into the game crate).
/// Format: `5312 ••XXXX ••YYYY`.
pub fn masked_number(counter: u64) -> String {
    // Cheap LCG for flavour digits (not cryptographic, never a real PAN).
    let mut s = counter
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let mut digits = String::new();
    for _ in 0..8 {
        s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        digits.push(char::from(b'0' + ((s >> 33) % 10) as u8));
    }
    format!("5312 ••{} ••{}", &digits[0..4], &digits[4..8])
}

/// Deterministic expiry `MM/YY` from a counter (2–4 game-years out).
pub fn expiry_for(counter: u64) -> String {
    const MON: [&str; 4] = ["03", "06", "09", "12"];
    let mon = MON[(counter as usize) % 4];
    let year = 28 + (counter % 4);
    format!("{mon}/{year:02}")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debit_available_is_balance() {
        let c = BankCard {
            card_id: "a".into(),
            bank_id: "Westbank".into(),
            kind: CardKind::Debit,
            number: "n".into(),
            expiry: "e".into(),
            debit_limit: 100.0,
            credit_limit: 0.0,
            debt: 0.0,
            balance: 42.5,
            active: true,
            created_day: 0,
        };
        assert!((c.available() - 42.5).abs() < 1e-9);
    }

    #[test]
    fn credit_available_is_limit_minus_debt() {
        let c = BankCard {
            card_id: "a".into(),
            bank_id: "Westbank".into(),
            kind: CardKind::Credit,
            number: "n".into(),
            expiry: "e".into(),
            debit_limit: 0.0,
            credit_limit: 1000.0,
            debt: 250.0,
            balance: 0.0,
            active: true,
            created_day: 0,
        };
        assert!((c.available() - 750.0).abs() < 1e-9);
    }

    #[test]
    fn save_round_trip() {
        let c = BankCard {
            card_id: "card_x".into(),
            bank_id: "Luxe Private".into(),
            kind: CardKind::Credit,
            number: "5312 ••11 ••22".into(),
            expiry: "12/30".into(),
            debit_limit: 100.0,
            credit_limit: 5000.0,
            debt: 123.0,
            balance: 0.0,
            active: true,
            created_day: 77,
        };
        let back = BankCard::from_save_state(&c.to_save_state()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn legacy_python_shape_loads() {
        // Archived Python used {"bank": ..., "type": ...} — must still load.
        let v = serde_json::json!({
            "card_id": "card_1", "bank": "Westbank", "type": "debit",
            "number": "x", "expiry": "12/29",
            "debit_limit": 15000, "credit_limit": 35000,
            "debt": 0.0, "balance": 10.0, "active": true
        });
        let c = BankCard::from_save_state(&v).unwrap();
        assert_eq!(c.bank_id, "Westbank");
        assert_eq!(c.kind, CardKind::Debit);
        assert!((c.balance - 10.0).abs() < 1e-9);
    }

    #[test]
    fn corrupt_numbers_default_to_zero_not_crash() {
        let v = serde_json::json!({
            "card_id": "c1", "bank": "X", "type": "weird-kind",
            "debit_limit": "banana", "debt": f64::INFINITY
        });
        let c = BankCard::from_save_state(&v).unwrap();
        assert_eq!(c.kind, CardKind::Debit);
        assert_eq!(c.debt, 0.0);
    }

    #[test]
    fn masked_numbers_are_stable_and_unique() {
        assert_eq!(masked_number(1), masked_number(1));
        assert_ne!(masked_number(1), masked_number(2));
    }
}
