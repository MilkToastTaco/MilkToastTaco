//! Authoring-time validator for `data/items.xml`
//! (`game/src/gameplay/inventory_system/inventory_validate.rs`).
//!
//! Strict where the loader is lenient: duplicate ids, missing names, bad
//! weights/values, perishable rows without `spoil_time_hours`, and empty
//! registries are all reported as issues here (the loader itself warns +
//! loads anyway so the game never breaks).
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::inventory_system::inventory_validate::validate_items_str;
//! let issues = validate_items_str("<items></items>");
//! assert!(issues.iter().any(|i| i.code == "empty"));
//! ```

use std::collections::HashSet;

// ---------------------------------------------------------------------------
// Issue
// ---------------------------------------------------------------------------

/// One authoring problem found in `items.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemIssue {
    /// Item id (or `"<row>"` when the row has no usable id).
    pub item: String,
    /// Machine-readable code (`duplicate_id`, `bad_weight`, …).
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

impl ItemIssue {
    fn new(item: &str, code: &str, message: String) -> Self {
        ItemIssue {
            item: item.to_string(),
            code: code.to_string(),
            message,
        }
    }
}

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

/// Validate XML text. Returns every issue found (empty = clean).
pub fn validate_items_str(xml: &str) -> Vec<ItemIssue> {
    let mut issues = Vec::new();
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(e) => {
            return vec![ItemIssue::new(
                "<file>",
                "xml_parse",
                format!("XML parse error: {e}"),
            )]
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "items" {
        return vec![ItemIssue::new(
            "<file>",
            "bad_root",
            format!("expected <items> root, found <{}>", root.tag_name().name()),
        )];
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut rows = 0;
    for node in root.children().filter(|n| n.is_element()) {
        if node.tag_name().name() != "item" {
            issues.push(ItemIssue::new(
                "<file>",
                "unexpected_tag",
                format!("unexpected <{}> (expected <item>)", node.tag_name().name()),
            ));
            continue;
        }
        rows += 1;
        validate_item_node(&node, &mut seen, &mut issues);
    }
    if rows == 0 {
        issues.push(ItemIssue::new(
            "<file>",
            "empty",
            "no <item> rows found".to_string(),
        ));
    }
    issues
}

fn child<'a, 'input>(node: &roxmltree::Node<'a, 'input>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn validate_item_node(
    node: &roxmltree::Node,
    seen: &mut HashSet<String>,
    issues: &mut Vec<ItemIssue>,
) {
    let name = child(node, "item_name").unwrap_or_default();
    let id_raw = child(node, "item_id").unwrap_or_default();
    let label = if id_raw.is_empty() {
        "<row>".to_string()
    } else {
        id_raw.clone()
    };
    if name.is_empty() {
        issues.push(ItemIssue::new(
            &label,
            "missing_name",
            "missing <item_name>".to_string(),
        ));
    }
    if id_raw.is_empty() {
        issues.push(ItemIssue::new(
            &label,
            "missing_id",
            "missing <item_id>".to_string(),
        ));
        return;
    }
    if id_raw.parse::<i32>().is_err() {
        issues.push(ItemIssue::new(
            &label,
            "bad_id",
            format!("invalid <item_id> '{id_raw}' (expected integer)"),
        ));
        return;
    }
    if !seen.insert(id_raw.clone()) {
        issues.push(ItemIssue::new(
            &label,
            "duplicate_id",
            format!("duplicate <item_id> {id_raw}"),
        ));
    }
    if let Some(v) = child(node, "value") {
        if v.parse::<i32>().is_err() {
            issues.push(ItemIssue::new(
                &label,
                "bad_value",
                format!("invalid <value> '{v}'"),
            ));
        }
    }
    match child(node, "weight") {
        None => issues.push(ItemIssue::new(
            &label,
            "missing_weight",
            "missing <weight> (assumed 0)".to_string(),
        )),
        Some(w) => match w.parse::<f64>() {
            Ok(v) if v.is_finite() && v >= 0.0 => {}
            _ => issues.push(ItemIssue::new(
                &label,
                "bad_weight",
                format!("invalid <weight> '{w}'"),
            )),
        },
    }
    let perishable = child(node, "perishable")
        .map(|s| matches!(s.trim().to_lowercase().as_str(), "true" | "1" | "yes"))
        .unwrap_or(false);
    if perishable {
        match child(node, "spoil_time_hours") {
            Some(h) if h.parse::<u32>().is_ok_and(|v| v > 0) => {}
            _ => issues.push(ItemIssue::new(
                &label,
                "missing_spoil",
                "perishable item without a positive <spoil_time_hours>".to_string(),
            )),
        }
    }
    if child(node, "category").is_none() {
        issues.push(ItemIssue::new(
            &label,
            "missing_category",
            "missing <category> (assumed misc)".to_string(),
        ));
    }
}

#[cfg(test)]
mod inventory_validate_tests {
    use super::*;

    fn real_xml() -> String {
        std::fs::read_to_string(
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("data")
                .join("items.xml"),
        )
        .expect("data/items.xml exists")
    }

    #[test]
    fn real_items_xml_is_clean() {
        let issues = validate_items_str(&real_xml());
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn flags_duplicates_and_bad_weights() {
        let issues = validate_items_str(
            "<items>\
               <item><item_name>a</item_name><item_id>1</item_id><weight>0.5</weight><category>food</category></item>\
               <item><item_name>b</item_name><item_id>1</item_id><weight>nope</weight><category>food</category></item>\
             </items>",
        );
        assert!(
            issues.iter().any(|i| i.code == "duplicate_id"),
            "{issues:?}"
        );
        assert!(issues.iter().any(|i| i.code == "bad_weight"), "{issues:?}");
    }

    #[test]
    fn perishable_without_spoil_time_is_flagged() {
        let issues = validate_items_str(
            "<items><item><item_name>milk</item_name><item_id>9</item_id><weight>1.0</weight><category>food</category><perishable>true</perishable></item></items>",
        );
        assert!(
            issues.iter().any(|i| i.code == "missing_spoil"),
            "{issues:?}"
        );
    }
}
