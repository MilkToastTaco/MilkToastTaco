//! Bank definitions for the MTT bank + wallet system
//! (`game/src/gameplay/bank_wallet_system/bank_wallet_defs.rs`).
//!
//! Loads the same `data/banks.xml` the archived Python bank system used, so
//! no data migration is needed. New optional loan/savings fields degrade
//! gracefully: a bank missing them gets sensible defaults and still loads.
//!
//! ```rust,no_run
//! use mtt_game::gameplay::bank_wallet_system::bank_wallet_defs::BankDefs;
//! let defs = BankDefs::load_default(); // auto-discovers data/banks.xml
//! let wb = defs.get("westbank").expect("Westbank exists");
//! assert!(wb.loan_limit > 0.0);
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Warning sink. Bank loading never panics the game — one bad `<bank>` row
/// warns and is skipped, a missing file warns and keeps previous defs.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// Interest accrual cadence for loans (and savings on debit balances).
///
/// - `Daily` — interest compounds once per in-game day.
/// - `Monthly` — interest compounds on each month boundary.
/// - `Annually` — interest compounds on each year boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum InterestSchedule {
    /// Accrue once per in-game day.
    Daily,
    /// Accrue on every month boundary (default — matches subscription fees).
    #[default]
    Monthly,
    /// Accrue on every year boundary.
    Annually,
}

impl InterestSchedule {
    /// Parse from XML text. Unknown/empty values fall back to `Monthly`
    /// (warned about by the caller, never fatal).
    pub fn parse(raw: &str) -> (Self, bool) {
        match raw.trim().to_lowercase().as_str() {
            "daily" | "day" | "d" => (Self::Daily, true),
            "monthly" | "month" | "m" | "" => (Self::Monthly, raw.trim().is_empty()),
            "annually" | "annual" | "yearly" | "y" => (Self::Annually, true),
            _ => (Self::Monthly, false),
        }
    }

    /// Canonical lowercase label used in saves and bus payloads.
    pub fn label(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::Monthly => "monthly",
            Self::Annually => "annually",
        }
    }
}

impl std::str::FromStr for InterestSchedule {
    type Err = String;
    /// Strict parse for saves/commands. Empty or unknown strings error.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "daily" => Ok(Self::Daily),
            "monthly" => Ok(Self::Monthly),
            "annually" | "annual" | "yearly" => Ok(Self::Annually),
            other => Err(format!(
                "unknown interest schedule '{other}' (expected daily|monthly|annually)"
            )),
        }
    }
}

impl std::fmt::Display for InterestSchedule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// One joinable bank from `data/banks.xml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BankDef {
    /// Canonical id from the `id` attribute (e.g. `"Westbank"`).
    pub id: String,
    /// Display name for UI.
    pub display: String,
    /// Max per-transaction amount for debit cards.
    pub debit_limit: f64,
    /// Max credit line for credit cards.
    pub credit_limit: f64,
    /// Annual % charged on credit-card debt.
    pub apr: f64,
    /// Monthly membership fee (0 = free).
    pub subscription_fee: f64,
    /// Brand color for cards/UI.
    pub color: String,
    /// Icon name for UI.
    pub icon: String,
    /// `starter` | `standard` | `premium` (informational).
    pub tier: String,
    /// Long description for UI.
    pub description: String,
    // --- New in bank_wallet v1 (optional in XML, defaulted when missing) ---
    /// Annual % paid on debit-card balances.
    pub savings_apr: f64,
    /// Annual % charged on term loans.
    pub loan_apr: f64,
    /// Max principal per single term loan.
    pub loan_limit: f64,
    /// Default term in months for new loans.
    pub loan_term_months: u32,
    /// How loan + savings interest accrues.
    pub interest_schedule: InterestSchedule,
    /// Flat fee added to a loan on a missed monthly payment.
    pub late_fee: f64,
    /// Minimum monthly payment as % of remaining loan balance.
    pub min_payment_pct: f64,
}

impl BankDef {
    /// Fallback used when XML is missing a numeric field.
    pub fn fallback(id: &str) -> Self {
        BankDef {
            id: id.to_string(),
            display: id.to_string(),
            debit_limit: 10_000.0,
            credit_limit: 20_000.0,
            apr: 7.0,
            subscription_fee: 0.0,
            color: "#334155".to_string(),
            icon: "building-columns".to_string(),
            tier: "starter".to_string(),
            description: String::new(),
            savings_apr: 1.0,
            loan_apr: 8.0,
            loan_limit: 25_000.0,
            loan_term_months: 24,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 25.0,
            min_payment_pct: 2.0,
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// All known banks, keyed by canonical id. Lookups are case-insensitive.
#[derive(Debug, Clone, Default)]
pub struct BankDefs {
    /// Canonical id -> def. Insertion order is preserved separately.
    banks: HashMap<String, BankDef>,
    /// Canonical ids in load order (stable UI listing).
    order: Vec<String>,
    /// Lowercase id -> canonical id (case-insensitive lookup).
    lower: HashMap<String, String>,
    /// Warnings collected during the last load (tests / validator).
    pub last_warnings: Vec<String>,
}

impl BankDefs {
    /// Empty registry (no banks — lookups fail until `load_*` is called).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Load from the canonical `data/banks.xml` discovered from the
    /// current working directory (walks up like the other loaders).
    /// Falls back to built-in banks when the file is missing.
    pub fn load_default() -> Self {
        let mut defs = Self::empty();
        match discover_banks_xml() {
            Some(path) => {
                defs.load_file(&path);
                if defs.is_empty() {
                    defs.load_fallback();
                }
            }
            None => defs.load_fallback(),
        }
        defs
    }

    /// Load from an explicit file. Missing/unparseable files warn and keep
    /// previous defs (mirrors the radio loader contract).
    pub fn load_file(&mut self, path: &Path) {
        let warn: WarnSink = Arc::new(|_| {});
        self.load_file_with_warn(path, &warn);
    }

    /// Load from an explicit file with a warning sink.
    pub fn load_file_with_warn(&mut self, path: &Path, warn: &WarnSink) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("banks.xml: cannot read {}: {e}", path.display());
                self.last_warnings.push(msg.clone());
                safe_warn(warn, msg);
                return;
            }
        };
        self.load_str(&text, warn);
    }

    /// Parse XML text directly (tests + validator use this).
    pub fn load_str(&mut self, xml: &str, warn: &WarnSink) {
        let doc = match roxmltree::Document::parse(xml) {
            Ok(d) => d,
            Err(e) => {
                let msg = format!("banks.xml: XML parse error: {e}");
                self.last_warnings.push(msg.clone());
                safe_warn(warn, msg);
                return;
            }
        };
        let root = doc.root_element();
        if root.tag_name().name() != "banks" {
            let msg = format!(
                "banks.xml: expected <banks> root, found <{}>",
                root.tag_name().name()
            );
            self.last_warnings.push(msg.clone());
            safe_warn(warn, msg);
            return;
        }
        for node in root.children().filter(|n| n.is_element()) {
            if node.tag_name().name() != "bank" {
                continue;
            }
            match parse_bank_node(&node) {
                Ok(def) => {
                    // Duplicate ids: last wins (warn, mirrors save registry).
                    if self.banks.contains_key(&def.id) {
                        let msg = format!("banks.xml: duplicate bank id '{}', overwriting", def.id);
                        self.last_warnings.push(msg.clone());
                        safe_warn(warn, msg);
                    } else {
                        self.order.push(def.id.clone());
                    }
                    self.lower.insert(def.id.to_lowercase(), def.id.clone());
                    self.banks.insert(def.id.clone(), def);
                }
                Err(e) => {
                    let msg = format!("banks.xml: skipping <bank> row: {e}");
                    self.last_warnings.push(msg.clone());
                    safe_warn(warn, msg);
                }
            }
        }
    }

    /// Install the six shipped banks (used when `data/banks.xml` is absent,
    /// e.g. standalone tests). Matches the XML values 1:1.
    pub fn load_fallback(&mut self) {
        for def in fallback_banks() {
            self.lower.insert(def.id.to_lowercase(), def.id.clone());
            self.order.push(def.id.clone());
            self.banks.insert(def.id.clone(), def);
        }
    }

    /// Number of banks loaded.
    pub fn len(&self) -> usize {
        self.banks.len()
    }

    /// True when no banks are loaded.
    pub fn is_empty(&self) -> bool {
        self.banks.is_empty()
    }

    /// Canonical ids in load order.
    pub fn ids(&self) -> &[String] {
        &self.order
    }

    /// Case-insensitive lookup. Returns None for empty/unknown ids.
    pub fn get(&self, bank_id: &str) -> Option<&BankDef> {
        let key = bank_id.trim();
        if key.is_empty() {
            return None;
        }
        if let Some(def) = self.banks.get(key) {
            return Some(def);
        }
        self.lower
            .get(&key.to_lowercase())
            .and_then(|canon| self.banks.get(canon))
    }

    /// Canonical id for a bank (case-insensitive). None when unknown.
    pub fn canonical_id(&self, bank_id: &str) -> Option<String> {
        self.get(bank_id).map(|d| d.id.clone())
    }

    /// Iterate defs in load order.
    pub fn iter(&self) -> impl Iterator<Item = &BankDef> {
        self.order.iter().filter_map(|id| self.banks.get(id))
    }
}

// ---------------------------------------------------------------------------
// XML parsing
// ---------------------------------------------------------------------------

/// Read `<tag>` child text, trimmed. None when the tag is absent/empty.
fn child_text<'a, 'input>(node: &roxmltree::Node<'a, 'input>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Coerce float with a default (garbage -> default, mirrors radio loader).
fn parse_f(raw: Option<String>, default: f64) -> f64 {
    match raw {
        None => default,
        Some(s) => s
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(default),
    }
}

/// Coerce u32 with a default.
fn parse_u(raw: Option<String>, default: u32) -> u32 {
    match raw {
        None => default,
        Some(s) => s.parse::<f64>().ok().map(|v| v as u32).unwrap_or(default),
    }
}

/// Parse one `<bank>` node. Errors only when the row is unusable (no id).
fn parse_bank_node(node: &roxmltree::Node) -> Result<BankDef, String> {
    // id may be an attribute or a child tag (Python accepted both).
    let attr_id = node.attribute("id").map(|s| s.trim().to_string());
    let mut def = BankDef::fallback("");
    let id = attr_id
        .filter(|s| !s.is_empty())
        .or_else(|| child_text(node, "id"))
        .ok_or_else(|| "missing bank id (need id=\"...\" or <id>)".to_string())?;
    def.id = id;
    def.display = node
        .attribute("display")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| child_text(node, "display"))
        .unwrap_or_else(|| def.id.clone());
    def.debit_limit = parse_f(child_text(node, "debit_limit"), 10_000.0).max(0.0);
    def.credit_limit = parse_f(child_text(node, "credit_limit"), 20_000.0).max(0.0);
    def.apr = parse_f(child_text(node, "apr"), 7.0).clamp(0.0, 100.0);
    def.subscription_fee = parse_f(child_text(node, "subscription_fee"), 0.0).max(0.0);
    def.color = child_text(node, "color").unwrap_or_else(|| "#334155".to_string());
    def.icon = child_text(node, "icon").unwrap_or_else(|| "building-columns".to_string());
    def.tier = child_text(node, "tier").unwrap_or_else(|| "standard".to_string());
    def.description = child_text(node, "description").unwrap_or_default();
    // --- Loan / savings fields (new, optional) ---
    def.savings_apr = parse_f(child_text(node, "savings_apr"), 1.0).clamp(0.0, 100.0);
    def.loan_apr = parse_f(child_text(node, "loan_apr"), 8.0).clamp(0.0, 100.0);
    def.loan_limit = parse_f(child_text(node, "loan_limit"), 25_000.0).max(0.0);
    def.loan_term_months = parse_u(child_text(node, "loan_term_months"), 24).clamp(1, 360);
    let (sched, _known) =
        InterestSchedule::parse(&child_text(node, "interest_schedule").unwrap_or_default());
    // Unknown schedule strings fall back to monthly (validator flags them).
    def.interest_schedule = sched;
    def.late_fee = parse_f(child_text(node, "late_fee"), 25.0).max(0.0);
    def.min_payment_pct = parse_f(child_text(node, "min_payment_pct"), 2.0).clamp(0.0, 100.0);
    Ok(def)
}

/// Never let a warning sink break loading logic.
fn safe_warn(warn: &WarnSink, msg: String) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| warn(msg)));
}

/// Walk up from CWD looking for `data/banks.xml` (same discovery pattern
/// as the radio/game-time loaders so tests + game + tools all agree).
fn discover_banks_xml() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let candidate = dir.join("data").join("banks.xml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Built-in fallback banks (mirror `data/banks.xml` values).
fn fallback_banks() -> Vec<BankDef> {
    vec![
        BankDef {
            id: "Westbank".to_string(),
            display: "Westbank".to_string(),
            debit_limit: 15_000.0,
            credit_limit: 35_000.0,
            apr: 6.2,
            subscription_fee: 0.0,
            color: "#1e3a8a".to_string(),
            icon: "building-columns".to_string(),
            tier: "starter".to_string(),
            description: "Your friendly neighborhood bank.".to_string(),
            savings_apr: 1.5,
            loan_apr: 8.0,
            loan_limit: 50_000.0,
            loan_term_months: 24,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 25.0,
            min_payment_pct: 2.0,
        },
        BankDef {
            id: "Coastal Credit".to_string(),
            display: "Coastal Credit".to_string(),
            debit_limit: 8_000.0,
            credit_limit: 50_000.0,
            apr: 9.5,
            subscription_fee: 25.0,
            color: "#0e7490".to_string(),
            icon: "water".to_string(),
            tier: "standard".to_string(),
            description: "Coastal specialists.".to_string(),
            savings_apr: 1.0,
            loan_apr: 10.5,
            loan_limit: 80_000.0,
            loan_term_months: 36,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 35.0,
            min_payment_pct: 2.5,
        },
        BankDef {
            id: "Outback Trust".to_string(),
            display: "Outback Trust".to_string(),
            debit_limit: 25_000.0,
            credit_limit: 20_000.0,
            apr: 5.0,
            subscription_fee: 15.0,
            color: "#92400e".to_string(),
            icon: "tractor".to_string(),
            tier: "standard".to_string(),
            description: "Rural & farm focused.".to_string(),
            savings_apr: 2.0,
            loan_apr: 7.0,
            loan_limit: 60_000.0,
            loan_term_months: 24,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 20.0,
            min_payment_pct: 2.0,
        },
        BankDef {
            id: "Luxe Private".to_string(),
            display: "Luxe Private".to_string(),
            debit_limit: 40_000.0,
            credit_limit: 100_000.0,
            apr: 4.2,
            subscription_fee: 75.0,
            color: "#6b21a8".to_string(),
            icon: "crown".to_string(),
            tier: "premium".to_string(),
            description: "Private banking.".to_string(),
            savings_apr: 3.0,
            loan_apr: 5.5,
            loan_limit: 250_000.0,
            loan_term_months: 60,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 50.0,
            min_payment_pct: 1.5,
        },
        BankDef {
            id: "Budget Direct".to_string(),
            display: "Budget Direct".to_string(),
            debit_limit: 5_000.0,
            credit_limit: 10_000.0,
            apr: 11.0,
            subscription_fee: 0.0,
            color: "#334155".to_string(),
            icon: "piggy-bank".to_string(),
            tier: "starter".to_string(),
            description: "No-frills, no fees.".to_string(),
            savings_apr: 0.5,
            loan_apr: 13.0,
            loan_limit: 15_000.0,
            loan_term_months: 12,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 15.0,
            min_payment_pct: 3.0,
        },
        BankDef {
            id: "City Central Bank".to_string(),
            display: "City Central Bank".to_string(),
            debit_limit: 20_000.0,
            credit_limit: 40_000.0,
            apr: 7.5,
            subscription_fee: 10.0,
            color: "#0f766e".to_string(),
            icon: "city".to_string(),
            tier: "standard".to_string(),
            description: "Downtown's go-to.".to_string(),
            savings_apr: 1.8,
            loan_apr: 8.5,
            loan_limit: 70_000.0,
            loan_term_months: 36,
            interest_schedule: InterestSchedule::Monthly,
            late_fee: 30.0,
            min_payment_pct: 2.0,
        },
    ]
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn quiet() -> WarnSink {
        Arc::new(|_| {})
    }

    #[test]
    fn fallback_loads_six_banks() {
        let mut defs = BankDefs::empty();
        defs.load_fallback();
        assert_eq!(defs.len(), 6);
        assert!(defs.get("Westbank").is_some());
    }

    #[test]
    fn lookup_is_case_insensitive() {
        let mut defs = BankDefs::empty();
        defs.load_fallback();
        assert!(defs.get("westbank").is_some());
        assert!(defs.get("WESTBANK").is_some());
        assert!(defs.get("  Westbank  ").is_some());
        assert_eq!(
            defs.canonical_id("coastal credit"),
            Some("Coastal Credit".to_string())
        );
    }

    #[test]
    fn missing_optional_loan_fields_default_gracefully() {
        let mut defs = BankDefs::empty();
        defs.load_str(
            r#"<banks><bank id="Tiny"><debit_limit>100</debit_limit></bank></banks>"#,
            &quiet(),
        );
        let tiny = defs.get("Tiny").expect("Tiny loads");
        assert_eq!(tiny.loan_term_months, 24);
        assert_eq!(tiny.interest_schedule, InterestSchedule::Monthly);
        assert!(tiny.loan_limit > 0.0);
    }

    #[test]
    fn corrupt_row_skipped_rest_load() {
        let mut defs = BankDefs::empty();
        defs.load_str(
            r#"<banks>
                <bank id="Good"><debit_limit>100</debit_limit></bank>
                <bank><debit_limit>50</debit_limit></bank>
                <bank id="AlsoGood"><debit_limit>200</debit_limit></bank>
            </banks>"#,
            &quiet(),
        );
        assert_eq!(defs.len(), 2);
        assert!(defs.get("Good").is_some());
        assert!(defs.get("AlsoGood").is_some());
    }

    #[test]
    fn new_loan_fields_parse() {
        let mut defs = BankDefs::empty();
        defs.load_str(
            r#"<banks><bank id="X">
                <savings_apr>2.5</savings_apr><loan_apr>9.0</loan_apr>
                <loan_limit>12345</loan_limit><loan_term_months>18</loan_term_months>
                <interest_schedule>daily</interest_schedule>
                <late_fee>11</late_fee><min_payment_pct>4.0</min_payment_pct>
            </bank></banks>"#,
            &quiet(),
        );
        let x = defs.get("X").expect("X loads");
        assert!((x.savings_apr - 2.5).abs() < 1e-9);
        assert!((x.loan_apr - 9.0).abs() < 1e-9);
        assert!((x.loan_limit - 12345.0).abs() < 1e-9);
        assert_eq!(x.loan_term_months, 18);
        assert_eq!(x.interest_schedule, InterestSchedule::Daily);
        assert!((x.late_fee - 11.0).abs() < 1e-9);
        assert!((x.min_payment_pct - 4.0).abs() < 1e-9);
    }

    #[test]
    fn unknown_schedule_falls_back_to_monthly() {
        let mut defs = BankDefs::empty();
        defs.load_str(
            r#"<banks><bank id="Y"><interest_schedule>fortnightly</interest_schedule></bank></banks>"#,
            &quiet(),
        );
        assert_eq!(
            defs.get("Y").unwrap().interest_schedule,
            InterestSchedule::Monthly
        );
    }

    #[test]
    fn garbage_numbers_fall_back() {
        let mut defs = BankDefs::empty();
        defs.load_str(
            r#"<banks><bank id="Z"><apr>banana</apr><loan_limit>zzz</loan_limit></bank></banks>"#,
            &quiet(),
        );
        let z = defs.get("Z").unwrap();
        assert!((z.apr - 7.0).abs() < 1e-9);
        assert!((z.loan_limit - 25_000.0).abs() < 1e-9);
    }
}
