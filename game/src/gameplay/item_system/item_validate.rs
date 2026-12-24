//! Authoring-time validator for `data/usable_items.xml`
//! (`game/src/gameplay/item_system/item_validate.rs`).
//!
//! Strict where the loader is lenient: duplicate ids, missing ids/names,
//! unknown kinds, gun rows with unusable ballistics, and empty registries
//! are all reported here (the loader itself warns + loads anyway so the
//! game never breaks).
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::item_system::item_validate::validate_usable_items_str;
//! let issues = validate_usable_items_str("<usable_items></usable_items>");
//! assert!(issues.iter().any(|i| i.code == "empty"));
//! ```

use std::collections::HashSet;

// ---------------------------------------------------------------------------
// Issue
// ---------------------------------------------------------------------------

/// One authoring problem found in `usable_items.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsableIssue {
    /// Item id (or `"<row>"` when the row has no usable id).
    pub item: String,
    /// Machine-readable code (`duplicate_id`, `bad_ballistics`, …).
    pub code: String,
    /// Human-readable explanation.
    pub message: String,
}

impl UsableIssue {
    fn new(item: &str, code: &str, message: String) -> Self {
        UsableIssue {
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
pub fn validate_usable_items_str(xml: &str) -> Vec<UsableIssue> {
    let mut issues = Vec::new();
    let doc = match roxmltree::Document::parse(xml) {
        Ok(d) => d,
        Err(e) => {
            return vec![UsableIssue::new(
                "<file>",
                "xml_parse",
                format!("XML parse error: {e}"),
            )]
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "usable_items" {
        return vec![UsableIssue::new(
            "<file>",
            "bad_root",
            format!(
                "expected <usable_items> root, found <{}>",
                root.tag_name().name()
            ),
        )];
    }
    let mut seen: HashSet<String> = HashSet::new();
    let mut rows = 0;
    for node in root.children().filter(|n| n.is_element()) {
        if node.tag_name().name() != "usable_item" {
            issues.push(UsableIssue::new(
                "<file>",
                "unexpected_tag",
                format!(
                    "unexpected <{}> (expected <usable_item>)",
                    node.tag_name().name()
                ),
            ));
            continue;
        }
        rows += 1;
        validate_usable_node(&node, &mut seen, &mut issues);
    }
    if rows == 0 {
        issues.push(UsableIssue::new(
            "<file>",
            "empty",
            "no <usable_item> rows found".to_string(),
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

fn validate_usable_node(
    node: &roxmltree::Node,
    seen: &mut HashSet<String>,
    issues: &mut Vec<UsableIssue>,
) {
    let name = child(node, "item_name")
        .or_else(|| child(node, "name"))
        .unwrap_or_default();
    let id_raw = child(node, "item_id").unwrap_or_default();
    let label = if id_raw.is_empty() {
        "<row>".to_string()
    } else {
        id_raw.clone()
    };
    if name.is_empty() {
        issues.push(UsableIssue::new(
            &label,
            "missing_name",
            "missing <name> (hotbar shows item_N)".to_string(),
        ));
    }
    if id_raw.is_empty() {
        issues.push(UsableIssue::new(
            &label,
            "missing_id",
            "missing <item_id>".to_string(),
        ));
        return;
    }
    if id_raw.parse::<i32>().is_err() {
        issues.push(UsableIssue::new(
            &label,
            "bad_id",
            format!("invalid <item_id> '{id_raw}' (expected integer)"),
        ));
        return;
    }
    if !seen.insert(id_raw.clone()) {
        issues.push(UsableIssue::new(
            &label,
            "duplicate_id",
            format!("duplicate <item_id> {id_raw}"),
        ));
    }
    let kind = child(node, "kind").unwrap_or_else(|| "generic".to_string());
    match kind.trim().to_lowercase().as_str() {
        "gun" | "weapon" | "firearm" => {
            let gun = node
                .children()
                .find(|c| c.is_element() && c.tag_name().name() == "gun");
            let Some(gun) = gun else {
                issues.push(UsableIssue::new(
                    &label,
                    "missing_gun_block",
                    "kind is gun but no <gun …/> ballistics block".to_string(),
                ));
                return;
            };
            let num = |k: &str| gun.attribute(k).map(|v| v.trim().to_string());
            for key in ["fire_interval", "bullet_speed", "bullet_lifetime"] {
                match num(key) {
                    None => issues.push(UsableIssue::new(
                        &label,
                        "missing_ballistics",
                        format!("<gun> missing '{key}' (loader default is used)"),
                    )),
                    Some(v) => match v.parse::<f32>() {
                        Ok(f) if f.is_finite() && f > 0.0 => {}
                        _ => issues.push(UsableIssue::new(
                            &label,
                            "bad_ballistics",
                            format!("<gun> invalid {key}='{v}' (expected positive number)"),
                        )),
                    },
                }
            }
            for art in ["gun_art", "bullet_art"] {
                if gun
                    .attribute(art)
                    .map(|v| v.trim().is_empty())
                    .unwrap_or(true)
                {
                    issues.push(UsableIssue::new(
                        &label,
                        "missing_art",
                        format!("<gun> missing {art}='…' (loader fallback is used)"),
                    ));
                }
            }
        }
        "tool" | "generic" | "consumable" => {}
        other => issues.push(UsableIssue::new(
            &label,
            "unknown_kind",
            format!("unknown <kind> '{other}' (expected gun/tool/generic)"),
        )),
    }
}

#[cfg(test)]
mod item_validate_tests {
    use super::*;

    fn real_xml() -> Option<String> {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("data")
            .join("usable_items.xml");
        std::fs::read_to_string(path).ok()
    }

    #[test]
    fn real_usable_items_xml_is_clean() {
        let Some(xml) = real_xml() else { return };
        let issues = validate_usable_items_str(&xml);
        assert!(issues.is_empty(), "{issues:?}");
    }

    #[test]
    fn flags_duplicates_and_bad_ballistics() {
        let issues = validate_usable_items_str(
            "<usable_items>\
               <usable_item><name>gun</name><item_id>60</item_id><kind>gun</kind>\
                 <gun fire_interval=\"0.12\" bullet_speed=\"900\" bullet_lifetime=\"1.1\" \
                      gun_art=\"g.png\" bullet_art=\"b.png\" /></usable_item>\
               <usable_item><name>copy</name><item_id>60</item_id><kind>gun</kind>\
                 <gun fire_interval=\"nope\" bullet_speed=\"900\" bullet_lifetime=\"1.1\" \
                      gun_art=\"g.png\" bullet_art=\"b.png\" /></usable_item>\
             </usable_items>",
        );
        assert!(
            issues.iter().any(|i| i.code == "duplicate_id"),
            "{issues:?}"
        );
        assert!(
            issues.iter().any(|i| i.code == "bad_ballistics"),
            "{issues:?}"
        );
    }

    #[test]
    fn gun_without_block_is_flagged() {
        let issues = validate_usable_items_str(
            "<usable_items><usable_item><name>g</name><item_id>60</item_id><kind>gun</kind></usable_item></usable_items>",
        );
        assert!(
            issues.iter().any(|i| i.code == "missing_gun_block"),
            "{issues:?}"
        );
    }
}
