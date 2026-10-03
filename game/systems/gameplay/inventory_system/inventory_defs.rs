//! Item definitions for the MTT inventory system
//! (`game/systems/gameplay/inventory_system/inventory_defs.rs`).
//!
//! Loads the same `data/items.xml` the archived Python inventory loader
//! used, so no data migration is needed. Lenient where it matters: one bad
//! `<item>` row warns + is skipped, a missing file warns + keeps previous
//! defs, and the game never breaks on authoring mistakes.
//!
//! ```rust,no_run
//! use mtt_game::inventory_system::inventory_defs::ItemDefs;
//! let defs = ItemDefs::load_default(); // auto-discovers data/items.xml
//! let bread = defs.get(1).expect("bread loaf exists");
//! assert!((bread.weight - 0.5).abs() < 1e-9);
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Warning sink. Item loading never panics the game — one bad `<item>` row
/// warns and is skipped, a missing file warns and keeps previous defs.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// One item type from `data/items.xml`. Weight is always in KG.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemDef {
    /// Numeric id from `<item_id>` (e.g. `1` = bread loaf).
    pub item_id: i32,
    /// Display name from `<item_name>`.
    pub name: String,
    /// Shop value from `<value>` (informational).
    pub value: i32,
    /// Carry weight in KG from `<weight>`.
    pub weight: f64,
    /// Category from `<category>` (e.g. `"food"`, `"tool"`).
    pub category: String,
    /// True when `<perishable>` is truthy.
    pub perishable: bool,
    /// Hours until spoilage (`<spoil_time_hours>`, None when not perishable
    /// or unspecified).
    pub spoil_hours: Option<u32>,
    /// Long description from `<item_description>`.
    pub description: String,
    /// Tags from `<tags><tag>…`.
    pub tags: Vec<String>,
}

impl ItemDef {
    /// Fallback used when XML is missing a field.
    pub fn fallback(item_id: i32) -> Self {
        ItemDef {
            item_id,
            name: format!("item_{item_id}"),
            value: 0,
            weight: 0.0,
            category: "misc".to_string(),
            perishable: false,
            spoil_hours: None,
            description: String::new(),
            tags: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// All known items, keyed by numeric id.
#[derive(Debug, Clone, Default)]
pub struct ItemDefs {
    /// item_id -> def. Insertion order is preserved separately.
    items: HashMap<i32, ItemDef>,
    /// item_ids in load order (stable UI listing).
    order: Vec<i32>,
    /// Warnings collected during the last load (tests / validator).
    pub last_warnings: Vec<String>,
}

impl ItemDefs {
    /// Empty registry (no items — lookups fail until `load_*` is called).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Load from the canonical `data/items.xml` discovered from the
    /// current working directory (walks up like the other loaders).
    /// A missing file leaves the registry empty (the caller decides on a
    /// fallback — the Bevy bridge ships an empty catalog, never a crash).
    pub fn load_default() -> Self {
        let mut defs = Self::empty();
        if let Some(path) = discover_items_xml() {
            defs.load_file(&path);
        }
        defs
    }

    /// Load from an explicit file. Missing/unparseable files warn and keep
    /// previous defs (mirrors the bank/radio loader contract).
    pub fn load_file(&mut self, path: &Path) {
        let warn: WarnSink = Arc::new(|_| {});
        self.load_file_with_warn(path, &warn);
    }

    /// Load from an explicit file with a warning sink.
    pub fn load_file_with_warn(&mut self, path: &Path, warn: &WarnSink) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("items.xml: cannot read {}: {e}", path.display());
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
                let msg = format!("items.xml: XML parse error: {e}");
                self.last_warnings.push(msg.clone());
                safe_warn(warn, msg);
                return;
            }
        };
        let root = doc.root_element();
        if root.tag_name().name() != "items" {
            let msg = format!(
                "items.xml: expected <items> root, found <{}>",
                root.tag_name().name()
            );
            self.last_warnings.push(msg.clone());
            safe_warn(warn, msg);
            return;
        }
        for node in root.children().filter(|n| n.is_element()) {
            if node.tag_name().name() != "item" {
                continue;
            }
            match parse_item_node(&node) {
                Ok(def) => {
                    // Duplicate ids: last wins (warn, mirrors bank loader).
                    if self.items.contains_key(&def.item_id) {
                        let msg = format!(
                            "items.xml: duplicate item_id {}, overwriting",
                            def.item_id
                        );
                        self.last_warnings.push(msg.clone());
                        safe_warn(warn, msg);
                    } else {
                        self.order.push(def.item_id);
                    }
                    self.items.insert(def.item_id, def);
                }
                Err(e) => {
                    let msg = format!("items.xml: skipping <item> row: {e}");
                    self.last_warnings.push(msg.clone());
                    safe_warn(warn, msg);
                }
            }
        }
    }

    /// Number of items loaded.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when no items are loaded.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Lookup by numeric id. None for unknown ids.
    pub fn get(&self, item_id: i32) -> Option<&ItemDef> {
        self.items.get(&item_id)
    }

    /// Item ids in load order.
    pub fn ids(&self) -> &[i32] {
        &self.order
    }

    /// Iterate defs in load order.
    pub fn iter(&self) -> impl Iterator<Item = &ItemDef> {
        self.order.iter().filter_map(|id| self.items.get(id))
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

/// Lenient bool: `true`/`1`/`yes` (case-insensitive).
fn parse_bool(raw: &str) -> bool {
    matches!(raw.trim().to_lowercase().as_str(), "true" | "1" | "yes")
}

/// Parse one `<item>` node. Errors only when the row is unusable (no usable
/// name + id pair).
fn parse_item_node(node: &roxmltree::Node) -> Result<ItemDef, String> {
    let name = child_text(node, "item_name")
        .ok_or_else(|| "missing <item_name>".to_string())?;
    let id_raw = child_text(node, "item_id")
        .ok_or_else(|| format!("item '{name}': missing <item_id>"))?;
    let item_id: i32 = id_raw
        .parse()
        .map_err(|_| format!("item '{name}': invalid <item_id> '{id_raw}'"))?;

    let mut def = ItemDef::fallback(item_id);
    def.name = name;
    def.value = child_text(node, "value")
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);
    def.weight = child_text(node, "weight")
        .and_then(|s| s.parse::<f64>().ok().filter(|v| v.is_finite()))
        .unwrap_or(0.0)
        .max(0.0);
    def.category = child_text(node, "category").unwrap_or_else(|| "misc".to_string());
    def.perishable = child_text(node, "perishable")
        .map(|s| parse_bool(&s))
        .unwrap_or(false);
    def.spoil_hours = if def.perishable {
        child_text(node, "spoil_time_hours").and_then(|s| s.parse::<u32>().ok())
    } else {
        None
    };
    def.description = child_text(node, "item_description").unwrap_or_default();
    if let Some(tags_node) = node
        .children()
        .find(|c| c.is_element() && c.tag_name().name() == "tags")
    {
        for tag_node in tags_node
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "tag")
        {
            if let Some(t) = tag_node.text().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                def.tags.push(t);
            }
        }
    }
    Ok(def)
}

/// Never let a warning sink break loading logic.
fn safe_warn(warn: &WarnSink, msg: String) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| warn(msg)));
}

/// Walk up from CWD looking for `data/items.xml` (same discovery pattern
/// as the bank/radio loaders so tests + game + tools all agree). Falls back
/// to the compile-time manifest sibling (`game/../data/items.xml`).
pub fn discover_items_xml() -> Option<PathBuf> {
    if let Ok(mut dir) = std::env::current_dir() {
        loop {
            let candidate = dir.join("data").join("items.xml");
            if candidate.is_file() {
                return Some(candidate);
            }
            if !dir.pop() {
                break;
            }
        }
    }
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("data")
        .join("items.xml");
    if manifest.is_file() {
        return Some(manifest);
    }
    None
}

#[cfg(test)]
mod inventory_defs_tests {
    use super::*;

    fn test_data_path() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("data")
            .join("items.xml")
    }

    fn no_warn() -> WarnSink {
        Arc::new(|_| {})
    }

    #[test]
    fn loads_real_items_xml() {
        let path = test_data_path();
        assert!(path.is_file(), "missing {}", path.display());
        let mut defs = ItemDefs::empty();
        defs.load_file(&path);
        assert!(defs.len() >= 20, "expected 20+ items, got {}", defs.len());
        let bread = defs.get(1).expect("bread loaf (id 1)");
        assert_eq!(bread.name, "bread loaf");
        assert!((bread.weight - 0.5).abs() < 1e-9);
        assert!(bread.perishable);
        assert_eq!(bread.spoil_hours, Some(72));
        let battery = defs.get(3).expect("car battery (id 3)");
        assert!((battery.weight - 7.0).abs() < 1e-9);
        let beans = defs.get(5).expect("canned beans (id 5)");
        assert!(!beans.perishable);
        assert!(beans.spoil_hours.is_none());
    }

    #[test]
    fn missing_name_or_id_rows_are_skipped() {
        let mut defs = ItemDefs::empty();
        defs.load_str(
            "<items><item><item_name></item_name><item_id>99</item_id></item><item><item_name>ok</item_name><item_id>100</item_id></item></items>",
            &no_warn(),
        );
        assert_eq!(defs.len(), 1);
        assert!(defs.get(100).is_some());
    }

    #[test]
    fn garbage_numbers_degrade_to_defaults() {
        let mut defs = ItemDefs::empty();
        defs.load_str(
            "<items><item><item_name>weird</item_name><item_id>7</item_id><value>abc</value><weight>nope</weight></item></items>",
            &no_warn(),
        );
        let item = defs.get(7).expect("row survives");
        assert_eq!(item.value, 0);
        assert!((item.weight - 0.0).abs() < 1e-9);
    }

    #[test]
    fn missing_file_keeps_previous_defs() {
        let mut defs = ItemDefs::empty();
        defs.load_str(
            "<items><item><item_name>kept</item_name><item_id>60</item_id></item></items>",
            &no_warn(),
        );
        defs.load_file(Path::new("/definitely/not/items.xml"));
        assert_eq!(defs.len(), 1, "previous defs survive a bad path");
    }
}
