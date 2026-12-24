//! Term loans for the MTT bank + wallet system
//! (`game/src/gameplay/bank_wallet_system/bank_wallet_loans.rs`).
//!
//! Term loans are separate from credit-card debt: a fixed `principal`
//! borrowed from one bank, repaid over `term_months`, with interest that
//! accrues on the bank's [`InterestSchedule`][super::bank_wallet_defs::InterestSchedule]
//! cadence (driven by `game.time_tick` / `game.time_skipped` — see the
//! system module). All math here is pure (no bus, no saves) for easy testing.

use serde::{Deserialize, Serialize};

use super::bank_wallet_defs::InterestSchedule;

// ---------------------------------------------------------------------------
// LoanStatus
// ---------------------------------------------------------------------------

/// Lifecycle state of a term loan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LoanStatus {
    /// Still owed — interest accrues, payments accepted.
    #[default]
    Active,
    /// Balance hit zero — kept for statements, accrues nothing.
    Paid,
    /// Too many missed payments (set by the system, cleared on payment).
    Defaulted,
}

impl LoanStatus {
    /// Canonical label for saves and bus payloads.
    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Paid => "paid",
            Self::Defaulted => "defaulted",
        }
    }

    /// Lenient parse (unknown -> Active, never fatal on load).
    pub fn parse_lenient(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "paid" | "closed" | "done" => Self::Paid,
            "defaulted" | "default" => Self::Defaulted,
            _ => Self::Active,
        }
    }
}

// ---------------------------------------------------------------------------
// Loan
// ---------------------------------------------------------------------------

/// One term loan owed by one finance owner to one bank.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loan {
    /// Unique id, e.g. `loan_profile_1_player_1_westbank_0007`.
    pub loan_id: String,
    /// Finance owner (opaque string — see system docs for the format).
    pub owner: String,
    /// Canonical bank id the loan is owed to.
    pub bank_id: String,
    /// Original amount borrowed (for statements — never changes).
    pub principal: f64,
    /// Amount still owed (principal + accrued interest − payments).
    pub balance: f64,
    /// Nominal annual % (snapshot from the bank at borrow time).
    pub annual_apr: f64,
    /// Accrual cadence (snapshot from the bank, overridable at borrow time).
    pub schedule: InterestSchedule,
    /// Term in months (for minimum-payment math).
    pub term_months: u32,
    /// In-game total-days stamp at borrow time.
    pub start_day: u64,
    /// `(year, month)` of the last monthly/annual accrual + fee run.
    /// `None` until the first boundary run seeds it.
    pub last_period: Option<(i32, u32)>,
    /// Last total-days a daily accrual ran for (prevents double-counting).
    pub last_daily_day: u64,
    /// Payments made so far (count, for statements).
    pub payments_made: u32,
    /// Total cash paid toward this loan (for statements).
    pub total_paid: f64,
    /// Total interest ever added (for statements).
    pub total_interest: f64,
    /// Consecutive missed monthly minimums (late fees + default tracking).
    pub missed_payments: u32,
    /// Lifecycle state.
    pub status: LoanStatus,
    /// Minimum monthly payment as % of balance (snapshot from the bank).
    pub min_payment_pct: f64,
    /// Flat late fee (snapshot from the bank).
    pub late_fee: f64,
}

impl Loan {
    /// True when the loan still accrues interest and accepts payments.
    pub fn is_open(&self) -> bool {
        matches!(self.status, LoanStatus::Active | LoanStatus::Defaulted)
    }

    /// Minimum payment due this month: the greater of
    /// `balance * min_payment_pct%` and `balance / remaining_months`,
    /// so the loan always amortises inside its term even at 0% APR.
    /// Returns 0 for closed loans.
    pub fn min_payment_due(&self) -> f64 {
        if !self.is_open() || self.balance <= 1e-9 {
            return 0.0;
        }
        let pct_part = self.balance * (self.min_payment_pct / 100.0);
        // Months elapsed since start (approx 30.44d) → remaining in term.
        let elapsed_months = self.payments_made; // one expected payment / month
        let remaining = (self.term_months.saturating_sub(elapsed_months)).max(1);
        let amort_part = self.balance / (remaining as f64);
        pct_part.max(amort_part).min(self.balance)
    }

    /// Apply one interest accrual for this loan's schedule.
    ///
    /// Returns the interest added (0 when closed or zero balance).
    /// Pure math — the caller decides *when* to call based on elapsed
    /// days / month / year boundaries.
    pub fn accrue_once(&mut self) -> f64 {
        if !self.is_open() || self.balance <= 1e-9 {
            return 0.0;
        }
        let rate = match self.schedule {
            InterestSchedule::Daily => self.annual_apr / 100.0 / 365.0,
            InterestSchedule::Monthly => self.annual_apr / 100.0 / 12.0,
            InterestSchedule::Annually => self.annual_apr / 100.0,
        };
        if rate <= 0.0 {
            return 0.0;
        }
        // Round to cents — keeps statements tidy and matches player math.
        let interest = (self.balance * rate * 100.0).round() / 100.0;
        if interest > 0.0 {
            self.balance += interest;
            self.total_interest += interest;
        }
        interest
    }

    /// Apply a payment. Returns the amount actually applied (capped at the
    /// balance — no overpay). Pays the loan off (`Paid`) at zero.
    /// Resets `missed_payments` and clears `Defaulted` on any payment.
    pub fn apply_payment(&mut self, amount: f64) -> f64 {
        if !self.is_open() || amount <= 0.0 || !amount.is_finite() {
            return 0.0;
        }
        let applied = amount.min(self.balance);
        self.balance -= applied;
        // Scrub float dust so `balance <= 0` loans close cleanly.
        if self.balance < 0.005 {
            self.balance = 0.0;
        }
        self.total_paid += applied;
        self.payments_made += 1;
        self.missed_payments = 0;
        if self.balance <= 0.0 {
            self.status = LoanStatus::Paid;
        } else if self.status == LoanStatus::Defaulted {
            self.status = LoanStatus::Active;
        }
        applied
    }

    /// Serialise for saves (flat JSON object).
    pub fn to_save_state(&self) -> serde_json::Value {
        serde_json::json!({
            "loan_id": self.loan_id,
            "owner": self.owner,
            "bank": self.bank_id,
            "bank_id": self.bank_id,
            "principal": self.principal,
            "balance": self.balance,
            "annual_apr": self.annual_apr,
            "schedule": self.schedule.label(),
            "term_months": self.term_months,
            "start_day": self.start_day,
            "last_period": self.last_period.map(|(y, m)| serde_json::json!([y, m])).unwrap_or(serde_json::Value::Null),
            "last_daily_day": self.last_daily_day,
            "payments_made": self.payments_made,
            "total_paid": self.total_paid,
            "total_interest": self.total_interest,
            "missed_payments": self.missed_payments,
            "status": self.status.label(),
            "min_payment_pct": self.min_payment_pct,
            "late_fee": self.late_fee,
        })
    }

    /// Restore from a save entry. Lenient (missing fields default, unknown
    /// schedule/status fall back). Errors only when `loan_id` is missing.
    pub fn from_save_state(v: &serde_json::Value) -> Result<Self, String> {
        if !v.is_object() {
            return Err("loan entry must be an object".to_string());
        }
        let loan_id = v
            .get("loan_id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if loan_id.trim().is_empty() {
            return Err("loan entry missing loan_id".to_string());
        }
        let num = |key: &str, default: f64| -> f64 {
            v.get(key)
                .and_then(|x| x.as_f64())
                .filter(|x| x.is_finite())
                .unwrap_or(default)
                .max(0.0)
        };
        let uint = |key: &str, default: u32| -> u32 {
            v.get(key)
                .and_then(|x| x.as_u64())
                .unwrap_or(default as u64) as u32
        };
        let bank_id = v
            .get("bank_id")
            .and_then(|x| x.as_str())
            .or_else(|| v.get("bank").and_then(|x| x.as_str()))
            .unwrap_or("Westbank")
            .to_string();
        let schedule = v
            .get("schedule")
            .and_then(|x| x.as_str())
            .and_then(|s| s.parse::<InterestSchedule>().ok())
            .unwrap_or(InterestSchedule::Monthly);
        let status = v
            .get("status")
            .and_then(|x| x.as_str())
            .map(LoanStatus::parse_lenient)
            .unwrap_or(LoanStatus::Active);
        let last_period: Option<(i32, u32)> = v.get("last_period").and_then(|x| {
            let arr = x.as_array()?;
            if arr.len() != 2 {
                return None;
            }
            Some((arr[0].as_i64()? as i32, arr[1].as_u64()? as u32))
        });
        Ok(Loan {
            loan_id,
            owner: v
                .get("owner")
                .and_then(|x| x.as_str())
                .unwrap_or("profile_1:player_1")
                .to_string(),
            bank_id,
            principal: num("principal", 0.0),
            balance: num("balance", 0.0),
            annual_apr: num("annual_apr", 8.0),
            schedule,
            term_months: uint("term_months", 24).clamp(1, 360),
            start_day: v.get("start_day").and_then(|x| x.as_u64()).unwrap_or(0),
            last_period,
            last_daily_day: v
                .get("last_daily_day")
                .and_then(|x| x.as_u64())
                .unwrap_or(0),
            payments_made: uint("payments_made", 0),
            total_paid: num("total_paid", 0.0),
            total_interest: num("total_interest", 0.0),
            missed_payments: uint("missed_payments", 0),
            status,
            min_payment_pct: num("min_payment_pct", 2.0),
            late_fee: num("late_fee", 25.0),
        })
    }
}

// ---------------------------------------------------------------------------
// Pure interest helpers (used by the system + tests)
// ---------------------------------------------------------------------------

/// Nominal APR -> per-period rate for one accrual step.
pub fn period_rate(annual_apr: f64, schedule: InterestSchedule) -> f64 {
    match schedule {
        InterestSchedule::Daily => annual_apr / 100.0 / 365.0,
        InterestSchedule::Monthly => annual_apr / 100.0 / 12.0,
        InterestSchedule::Annually => annual_apr / 100.0,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn loan(apr: f64, sched: InterestSchedule) -> Loan {
        Loan {
            loan_id: "l1".into(),
            owner: "o".into(),
            bank_id: "Westbank".into(),
            principal: 12_000.0,
            balance: 12_000.0,
            annual_apr: apr,
            schedule: sched,
            term_months: 12,
            start_day: 0,
            last_period: None,
            last_daily_day: 0,
            payments_made: 0,
            total_paid: 0.0,
            total_interest: 0.0,
            missed_payments: 0,
            status: LoanStatus::Active,
            min_payment_pct: 2.0,
            late_fee: 25.0,
        }
    }

    #[test]
    fn monthly_accrual_12_percent_is_1_percent() {
        let mut l = loan(12.0, InterestSchedule::Monthly);
        let i = l.accrue_once();
        assert!((i - 120.0).abs() < 1e-9, "got {i}");
        assert!((l.balance - 12_120.0).abs() < 1e-9);
    }

    #[test]
    fn daily_accrual_uses_365() {
        let mut l = loan(36.5, InterestSchedule::Daily);
        let i = l.accrue_once();
        // 12000 * 0.365 / 365 = 12.00
        assert!((i - 12.0).abs() < 0.01, "got {i}");
    }

    #[test]
    fn annual_accrual_applies_full_apr() {
        let mut l = loan(10.0, InterestSchedule::Annually);
        let i = l.accrue_once();
        assert!((i - 1_200.0).abs() < 1e-9, "got {i}");
    }

    #[test]
    fn payment_caps_at_balance_and_closes() {
        let mut l = loan(0.0, InterestSchedule::Monthly);
        l.balance = 100.0;
        assert!((l.apply_payment(500.0) - 100.0).abs() < 1e-9);
        assert_eq!(l.status, LoanStatus::Paid);
        assert_eq!(l.balance, 0.0);
        // Closed loans accrue nothing.
        assert_eq!(l.accrue_once(), 0.0);
    }

    #[test]
    fn min_payment_amortises_within_term() {
        let mut l = loan(0.0, InterestSchedule::Monthly);
        l.balance = 1_200.0;
        l.term_months = 12;
        // 2% of 1200 = 24, but 1200/12 = 100 wins so the term holds.
        assert!((l.min_payment_due() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn save_round_trip() {
        let mut l = loan(8.0, InterestSchedule::Daily);
        l.accrue_once();
        l.apply_payment(50.0);
        let back = Loan::from_save_state(&l.to_save_state()).unwrap();
        assert_eq!(back, l);
    }
}
