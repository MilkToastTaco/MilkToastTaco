//! Authoring-time validator for `data/banks.xml`
//! (`game/src/gameplay/bank_wallet_system/bank_wallet_validate.rs`).
//!
//! Strict where the loader is lenient: unknown schedules, out-of-range
//! APRs, zero loan limits, and duplicate ids are all reported as issues
//! here (the loader itself warns + loads anyway so the game never breaks).
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::bank_wallet_system::bank_wallet_validate::validate_banks_str;
//! let issues = validate_banks_str(include_str!("../../../../data/banks.xml"));
//! assert!(issues.is_empty(), "{issues:?}");
//! ```

use std::collections::HashSet;

// ---------------------------------------------------------------------------
// Issue
// ---------------------------------------------------------------------------

/// One authoring problem found in `banks.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankIssue {
    /// Bank id (or `"<row>"` when the row has no usable id).
    pub bank: String,
    /// Machine-readable code (`duplicate_id`, `bad_schedule`, …).
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

impl BankIssue {
    fn new(bank: &str, code: &str, message: String) -> Self {
        BankIssue {
            bank: bank.to_string(),
            code: code.to_string(),
            message,
        }
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Validate XML text. Returns every issue found (empty = clean).
pub fn validate_banks_str(xml: &str) -> Vec<BankIssue> {
    let mut issues = Vec::new();
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(e) => {
            return vec![BankIssue::new(
                "<file>",
                "xml_parse",
                format!("XML parse error: {e}"),
            )]
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "banks" {
        return vec![BankIssue::new(
            "<file>",
            "bad_root",
            format!("expected <banks> root, found <{}>", root.tag_name().name()),
        )];
    }
    let mut seen: HashSet<String> = HashSet::new();
    for node in root.children().filter(|n| n.is_element()) {
        if node.tag_name().name() != "bank" {
            issues.push(BankIssue::new(
                "<file>",
                "unexpected_tag",
                format!("unexpected <{}> (expected <bank>)", node.tag_name().name()),
            ));
            continue;
        }
        validate_bank_node(&node, &mut seen, &mut issues);
    }
    if seen.is_empty() {
        issues.push(BankIssue::new(
            "<file>",
            "no_banks",
            "no <bank> rows found".to_string(),
        ));
    }
    issues
}

/// Validate the file at `path` (reads from disk).
pub fn validate_banks_file(path: &std::path::Path) -> Vec<BankIssue> {
    match std::fs::read_to_string(path) {
        Ok(text) => validate_banks_str(&text),
        Err(e) => vec![BankIssue::new(
            "<file>",
            "unreadable",
            format!("cannot read {}: {e}", path.display()),
        )],
    }
}

fn text_of(node: &roxmltree::Node, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn validate_bank_node(
    node: &roxmltree::Node,
    seen: &mut HashSet<String>,
    issues: &mut Vec<BankIssue>,
) {
    let id = node
        .attribute("id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| text_of(node, "id"));
    let Some(id) = id else {
        issues.push(BankIssue::new(
            "<row>",
            "missing_id",
            "bank row has no id".to_string(),
        ));
        return;
    };
    if !seen.insert(id.clone()) {
        issues.push(BankIssue::new(
            &id,
            "duplicate_id",
            "duplicate bank id (last wins at load)".to_string(),
        ));
    }
    // Numeric sanity (loader clamps — validator reports so authors notice).
    let check_f = |tag: &str, lo: f64, hi: f64, code: &str| {
        if let Some(raw) = text_of(node, tag) {
            match raw.parse::<f64>() {
                Ok(v) if v.is_finite() && v >= lo && v <= hi => None,
                _ => Some(format!("<{tag}> '{raw}' outside [{lo}, {hi}]")),
            }
            .map(|m| BankIssue::new(&id, code, m))
        } else {
            None
        }
    };
    for (tag, lo, hi, code) in [
        ("debit_limit", 0.0, 1e12, "bad_limit"),
        ("credit_limit", 0.0, 1e12, "bad_limit"),
        ("apr", 0.0, 100.0, "bad_apr"),
        ("subscription_fee", 0.0, 1e9, "bad_fee"),
        ("savings_apr", 0.0, 100.0, "bad_apr"),
        ("loan_apr", 0.0, 100.0, "bad_apr"),
        ("loan_limit", 0.0, 1e12, "bad_limit"),
        ("late_fee", 0.0, 1e9, "bad_fee"),
        ("min_payment_pct", 0.0, 100.0, "bad_pct"),
    ] {
        if let Some(issue) = check_f(tag, lo, hi, code) {
            issues.push(issue);
        }
    }
    if let Some(raw) = text_of(node, "loan_limit") {
        if let Ok(v) = raw.parse::<f64>() {
            if v <= 0.0 {
                issues.push(BankIssue::new(
                    &id,
                    "zero_loan_limit",
                    "loan_limit is 0 — take_loan() will always refuse".to_string(),
                ));
            }
        }
    }
    if let Some(raw) = text_of(node, "loan_term_months") {
        match raw.parse::<f64>() {
            Ok(v) if (1.0..=360.0).contains(&v) => {}
            _ => issues.push(BankIssue::new(
                &id,
                "bad_term",
                format!("<loan_term_months> '{raw}' outside [1, 360]"),
            )),
        }
    }
    if let Some(raw) = text_of(node, "interest_schedule") {
        match raw.trim().to_lowercase().as_str() {
            "daily" | "monthly" | "annually" | "annual" | "yearly" => {}
            _ => issues.push(BankIssue::new(
                &id,
                "bad_schedule",
                format!("<interest_schedule> '{raw}' unknown (daily|monthly|annually)"),
            )),
        }
    }
    if let Some(tier) = text_of(node, "tier") {
        match tier.trim().to_lowercase().as_str() {
            "starter" | "standard" | "premium" => {}
            _ => issues.push(BankIssue::new(
                &id,
                "bad_tier",
                format!("<tier> '{tier}' unknown (starter|standard|premium)"),
            )),
        }
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_banks_xml_is_clean() {
        // Walk up from CWD to find data/banks.xml (same discovery as the
        // loader). Skip when run from an unrelated directory.
        let mut dir = std::env::current_dir().expect("cwd");
        let found = loop {
            let c = dir.join("data").join("banks.xml");
            if c.is_file() {
                break Some(c);
            }
            if !dir.pop() {
                break None;
            }
        };
        let Some(path) = found else { return };
        let issues = validate_banks_file(&path);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn bad_rows_are_flagged() {
        let issues = validate_banks_str(
            r#"<banks>
                <bank id="A"><apr>999</apr><interest_schedule>weekly</interest_schedule>
                <loan_limit>0</loan_limit><tier>gold</tier></bank>
                <bank id="A"><debit_limit>10</debit_limit></bank>
                <bank></bank>
            </banks>"#,
        );
        let codes: Vec<&str> = issues.iter().map(|i| i.code.as_str()).collect();
        for want in [
            "bad_apr",
            "bad_schedule",
            "zero_loan_limit",
            "bad_tier",
            "duplicate_id",
            "missing_id",
        ] {
            assert!(codes.contains(&want), "missing {want} in {codes:?}");
        }
    }

    #[test]
    fn empty_file_reports_no_banks() {
        let issues = validate_banks_str(r#"<banks></banks>"#);
        assert!(issues.iter().any(|i| i.code == "no_banks"));
    }
}
