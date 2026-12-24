//! Usable-item definitions (`item_defs.rs`).
//!
//! Loads `data/usable_items.xml` — the *behavior* side of items. Carrying
//! facts (weight, value) always come from the inventory system's
//! `data/items.xml`; this file adds what a carried item *does* when the
//! player highlights it in the hotbar and squeezes the trigger:
//!
//! ```xml
//! <usable_items>
//!   <usable_item>
//!     <item_id>60</item_id>
//!     <name>machine gun</name>
//!     <kind>gun</kind>
//!     <gun fire_interval="0.12" bullet_speed="900" bullet_lifetime="1.1"
//!          damage="10" muzzle_offset="42" side_offset="14" spread_deg="2.5"
//!          auto="true"
//!          gun_art="2D/world/objects/misc/semi_automatic_machine_gun_with_handle_left.png"
//!          bullet_art="2D/world/objects/misc/bullet1.png" />
//!   </usable_item>
//! </usable_items>
//! ```
//!
//! Lenient like the inventory loader: one bad row warns + is skipped, a
//! missing file warns + keeps previous defs, the game never breaks on
//! authoring mistakes. Future kinds (`tool`, `consumable`, …) add new
//! optional blocks next to `<gun>` — the [`UsableKind`] enum grows without
//! touching the hotbar or aim code.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Warning sink. Loading never panics the game.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// What a carried item does in the hotbar. `Gun` is the only live kind
/// today; `Tool` / `Generic` reserve the foundation for the next items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsableKind {
    Gun,
    Tool,
    Generic,
}

impl UsableKind {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "gun" | "weapon" | "firearm" => UsableKind::Gun,
            "tool" => UsableKind::Tool,
            _ => UsableKind::Generic,
        }
    }

    /// Display label for the hotbar (`🔫 gun`, `🔧 tool`, `• use`).
    pub fn label(self) -> &'static str {
        match self {
            UsableKind::Gun => "gun",
            UsableKind::Tool => "tool",
            UsableKind::Generic => "use",
        }
    }
}

/// Tuning for one gun kind. All ballistics live here (tune in XML, not code).
#[derive(Debug, Clone, PartialEq)]
pub struct GunDef {
    /// Seconds between rounds (0.12 ≈ 8 shots/sec machine gun).
    pub fire_interval: f32,
    /// Bullet pace, px/s.
    pub bullet_speed: f32,
    /// Bullet life, seconds (speed × lifetime ≈ range).
    pub bullet_lifetime: f32,
    /// Nominal damage (visual-only today; future combat reads this).
    pub damage: f32,
    /// Muzzle distance from the walker center, px (orbits the player).
    pub muzzle_offset: f32,
    /// Lateral hold offset, px: positive rides at the shooter's RIGHT hip
    /// (negative = left hip). Tune in XML, not code.
    pub side_offset: f32,
    /// Random spread per shot, degrees (0 = laser).
    pub spread_deg: f32,
    /// True = hold trigger to keep firing; false = one shot per squeeze.
    pub auto_fire: bool,
    /// Sprite paths under root `assets/` (see `WALKER_FILE` convention).
    pub gun_art: String,
    pub bullet_art: String,
}

impl Default for GunDef {
    fn default() -> Self {
        GunDef {
            fire_interval: 0.12,
            bullet_speed: 900.0,
            bullet_lifetime: 1.1,
            damage: 10.0,
            muzzle_offset: 42.0,
            side_offset: 14.0,
            spread_deg: 2.5,
            auto_fire: true,
            gun_art: super::item_system::GUN_FILE_FALLBACK.to_string(),
            bullet_art: super::item_system::BULLET_FILE_FALLBACK.to_string(),
        }
    }
}

/// One usable item type, keyed by its inventory `item_id`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsableItemDef {
    /// Matches `data/items.xml` `<item_id>` (weight/value source).
    pub item_id: i32,
    /// Display name (mirrors the inventory name).
    pub name: String,
    /// What the hotbar does with it.
    pub kind: UsableKind,
    /// Gun tuning (Some exactly when kind is Gun).
    pub gun: Option<GunDef>,
    /// Art for the hotbar/world sprite (usually the gun art).
    pub art: String,
}

impl UsableItemDef {
    fn fallback(item_id: i32) -> Self {
        UsableItemDef {
            item_id,
            name: format!("item_{item_id}"),
            kind: UsableKind::Generic,
            gun: None,
            art: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------

/// All known usable items, keyed by inventory item id.
#[derive(Debug, Clone, Default)]
pub struct UsableItemDefs {
    items: HashMap<i32, UsableItemDef>,
    order: Vec<i32>,
    /// Warnings from the last load (tests / validator).
    pub last_warnings: Vec<String>,
}

impl UsableItemDefs {
    /// Empty registry (lookups fail until `load_*` is called).
    pub fn empty() -> Self {
        Self::default()
    }

    /// Load the canonical `data/usable_items.xml` discovered from the CWD.
    /// A missing file leaves the registry empty (the Bevy bridge falls back
    /// to a built-in machine-gun def — never a crash, never invisible).
    pub fn load_default() -> Self {
        let mut defs = Self::empty();
        if let Some(path) = discover_usable_items_xml() {
            defs.load_file(&path);
        }
        defs
    }

    /// Load from an explicit file (missing/unparseable warns + keeps defs).
    pub fn load_file(&mut self, path: &Path) {
        let warn: WarnSink = Arc::new(|_| {});
        self.load_file_with_warn(path, &warn);
    }

    /// Load from an explicit file with a warning sink.
    pub fn load_file_with_warn(&mut self, path: &Path, warn: &WarnSink) {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                let msg = format!("usable_items.xml: cannot read {}: {e}", path.display());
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
                let msg = format!("usable_items.xml: XML parse error: {e}");
                self.last_warnings.push(msg.clone());
                safe_warn(warn, msg);
                return;
            }
        };
        let root = doc.root_element();
        if root.tag_name().name() != "usable_items" {
            let msg = format!(
                "usable_items.xml: expected <usable_items> root, found <{}>",
                root.tag_name().name()
            );
            self.last_warnings.push(msg.clone());
            safe_warn(warn, msg);
            return;
        }
        for node in root.children().filter(|n| n.is_element()) {
            if node.tag_name().name() != "usable_item" {
                continue;
            }
            match parse_usable_node(&node) {
                Ok(def) => {
                    if self.items.contains_key(&def.item_id) {
                        let msg = format!(
                            "usable_items.xml: duplicate item_id {}, overwriting",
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
                    let msg = format!("usable_items.xml: skipping <usable_item> row: {e}");
                    self.last_warnings.push(msg.clone());
                    safe_warn(warn, msg);
                }
            }
        }
    }

    /// Number of usable items loaded.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when nothing is loaded.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Lookup by inventory item id.
    pub fn get(&self, item_id: i32) -> Option<&UsableItemDef> {
        self.items.get(&item_id)
    }

    /// Ids in load order.
    pub fn ids(&self) -> &[i32] {
        &self.order
    }

    /// Iterate defs in load order.
    pub fn iter(&self) -> impl Iterator<Item = &UsableItemDef> {
        self.order.iter().filter_map(|id| self.items.get(id))
    }

    /// Built-in machine-gun def used when the XML is missing (demo never
    /// breaks: the hotbar still shows a gun that fires real bullets).
    pub fn fallback_machine_gun(item_id: i32) -> UsableItemDef {
        UsableItemDef {
            item_id,
            name: "machine gun".to_string(),
            kind: UsableKind::Gun,
            gun: Some(GunDef::default()),
            art: GunDef::default().gun_art,
        }
    }
}

// ---------------------------------------------------------------------------
// XML parsing
// ---------------------------------------------------------------------------

fn child_text<'a, 'input>(node: &roxmltree::Node<'a, 'input>, tag: &str) -> Option<String> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == tag)
        .and_then(|c| c.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn parse_f(raw: Option<&str>, default: f32) -> f32 {
    raw.and_then(|s| s.trim().parse::<f32>().ok().filter(|v| v.is_finite()))
        .unwrap_or(default)
}

fn parse_bool(raw: &str) -> bool {
    matches!(raw.trim().to_lowercase().as_str(), "true" | "1" | "yes")
}

fn parse_gun_node(node: &roxmltree::Node) -> GunDef {
    let mut gun = GunDef::default();
    for c in node.children().filter(|n| n.is_element()) {
        if c.tag_name().name() != "gun" {
            continue;
        }
        let attr = |k: &str| c.attribute(k);
        gun.fire_interval = parse_f(attr("fire_interval"), gun.fire_interval).clamp(0.02, 5.0);
        gun.bullet_speed = parse_f(attr("bullet_speed"), gun.bullet_speed).clamp(50.0, 4000.0);
        gun.bullet_lifetime =
            parse_f(attr("bullet_lifetime"), gun.bullet_lifetime).clamp(0.05, 10.0);
        gun.damage = parse_f(attr("damage"), gun.damage).max(0.0);
        gun.muzzle_offset = parse_f(attr("muzzle_offset"), gun.muzzle_offset).clamp(0.0, 200.0);
        gun.side_offset = parse_f(attr("side_offset"), gun.side_offset).clamp(-60.0, 60.0);
        gun.spread_deg = parse_f(attr("spread_deg"), gun.spread_deg).clamp(0.0, 45.0);
        if let Some(a) = attr("auto") {
            gun.auto_fire = parse_bool(a);
        }
        if let Some(a) = attr("gun_art").map(str::trim).filter(|s| !s.is_empty()) {
            gun.gun_art = a.to_string();
        }
        if let Some(a) = attr("bullet_art").map(str::trim).filter(|s| !s.is_empty()) {
            gun.bullet_art = a.to_string();
        }
    }
    gun
}

fn parse_usable_node(node: &roxmltree::Node) -> Result<UsableItemDef, String> {
    let id_raw = child_text(node, "item_id").ok_or_else(|| "missing <item_id>".to_string())?;
    let item_id: i32 = id_raw
        .parse()
        .map_err(|_| format!("invalid <item_id> '{id_raw}'"))?;
    let mut def = UsableItemDef::fallback(item_id);
    if let Some(name) = child_text(node, "item_name").or_else(|| child_text(node, "name")) {
        def.name = name;
    }
    def.kind = child_text(node, "kind")
        .map(|k| UsableKind::parse(&k))
        .unwrap_or(UsableKind::Generic);
    let has_gun = node
        .children()
        .any(|c| c.is_element() && c.tag_name().name() == "gun");
    if def.kind == UsableKind::Gun || has_gun {
        def.kind = UsableKind::Gun;
        let gun = parse_gun_node(node);
        def.art = gun.gun_art.clone();
        def.gun = Some(gun);
    } else if let Some(art) = child_text(node, "art") {
        def.art = art;
    }
    Ok(def)
}

fn safe_warn(warn: &WarnSink, msg: String) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| warn(msg)));
}

/// Walk up from CWD looking for `data/usable_items.xml`, else the
/// compile-time manifest sibling (`game/../data/usable_items.xml`).
pub fn discover_usable_items_xml() -> Option<PathBuf> {
    if let Ok(mut dir) = std::env::current_dir() {
        loop {
            let candidate = dir.join("data").join("usable_items.xml");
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
        .join("usable_items.xml");
    if manifest.is_file() {
        return Some(manifest);
    }
    None
}

#[cfg(test)]
mod item_defs_tests {
    use super::*;

    fn no_warn() -> WarnSink {
        Arc::new(|_| {})
    }

    #[test]
    fn parses_machine_gun_row() {
        let mut defs = UsableItemDefs::empty();
        defs.load_str(
            r#"<usable_items><usable_item>
              <item_id>60</item_id><name>machine gun</name><kind>gun</kind>
              <gun fire_interval="0.12" bullet_speed="900" bullet_lifetime="1.1"
                   damage="10" muzzle_offset="42" spread_deg="2.5" auto="true"
                   gun_art="g.png" bullet_art="b.png" />
            </usable_item></usable_items>"#,
            &no_warn(),
        );
        assert_eq!(defs.len(), 1);
        let gun = defs.get(60).expect("gun def");
        assert_eq!(gun.kind, UsableKind::Gun);
        let tuning = gun.gun.as_ref().expect("gun tuning");
        assert!((tuning.fire_interval - 0.12).abs() < 1e-6);
        assert!((tuning.bullet_speed - 900.0).abs() < 1e-6);
        assert!(tuning.auto_fire);
    }

    #[test]
    fn bad_rows_skip_but_good_rows_survive() {
        let mut defs = UsableItemDefs::empty();
        defs.load_str(
            "<usable_items><usable_item><name>no id</name></usable_item>\
             <usable_item><item_id>61</item_id><kind>tool</kind></usable_item></usable_items>",
            &no_warn(),
        );
        assert_eq!(defs.len(), 1);
        assert_eq!(defs.get(61).unwrap().kind, UsableKind::Tool);
    }

    #[test]
    fn garbage_gun_numbers_clamp_to_sane() {
        let mut defs = UsableItemDefs::empty();
        defs.load_str(
            r#"<usable_items><usable_item><item_id>62</item_id><kind>gun</kind>
               <gun fire_interval="nope" bullet_speed="-5" bullet_lifetime="99" />
               </usable_item></usable_items>"#,
            &no_warn(),
        );
        let tuning = defs.get(62).unwrap().gun.as_ref().unwrap();
        assert!((tuning.fire_interval - 0.12).abs() < 1e-6);
        assert!((tuning.bullet_speed - 50.0).abs() < 1e-6);
        assert!((tuning.bullet_lifetime - 10.0).abs() < 1e-6);
    }

    #[test]
    fn missing_file_keeps_previous_defs() {
        let mut defs = UsableItemDefs::empty();
        defs.load_str(
            "<usable_items><usable_item><item_id>60</item_id><kind>gun</kind></usable_item></usable_items>",
            &no_warn(),
        );
        defs.load_file(Path::new("/definitely/not/usable_items.xml"));
        assert_eq!(defs.len(), 1);
    }
}
