//! Weight-based inventory (`inventory_system.rs`).
//!
//! Rust port of `archive/game_old/core/systems/inventory_manager.py`: no
//! fixed slots, capacity is enforced purely by total weight (KG). One
//! [`Inventory`] per player; item facts (weight, spoilage) always come from
//! [`ItemDefs`](super::inventory_defs::ItemDefs) so tuning stays in
//! `data/items.xml`.
//!
//! ## Quick start
//!
//! ```rust,ignore
//! // Ignored: rustdoc cannot link mtt_game's Bevy staticlibs.
//! use mtt_game::gameplay::inventory_system::inventory_defs::ItemDefs;
//! use mtt_game::gameplay::inventory_system::inventory_system::Inventory;
//! let defs = ItemDefs::load_default();
//! let mut inv = Inventory::new(50.0);
//! assert!(inv.add(&defs, 1, 2)); // 2x bread loaf @ 0.5kg
//! assert!((inv.total_weight(&defs) - 1.0).abs() < 1e-9);
//! ```

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{json, Value};

use super::inventory_defs::ItemDefs;

/// Default max carry weight in KG for a fresh player inventory.
///
/// 50 KG per the in-game default (the archived Python sim used 35 KG —
/// roughly ~70 bread loaves or 2 jerry cans; 50 KG is the more forgiving
/// freeroam default picked for the Bevy game).
pub const DEFAULT_MAX_WEIGHT: f64 = 50.0;

/// Save provider key. Canonical `"inventory"` matches the archived Python
/// system.
pub const INVENTORY_SAVE_KEY: &str = "inventory";

/// Save format version for the `inventory` section.
pub const INVENTORY_SAVE_VERSION: u32 = 1;

/// Warning sink. Inventory logic never panics the game on bad data.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync + 'static>;

fn default_warn() -> WarnSink {
    Arc::new(|msg: String| eprintln!("WARNING: {msg}"))
}

fn safe_warn(warn: &WarnSink, msg: String) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| warn(msg)));
}

// ---------------------------------------------------------------------------
// InventoryStack
// ---------------------------------------------------------------------------

/// A stack of identical items. `quantity` tracks how many of the same
/// `item_id`; `acquired_game_hours` is the earliest acquisition time in the
/// stack (game-hours clock, used for spoilage — keeps the core pure and
/// unit-testable without wall-clock coupling).
#[derive(Debug, Clone, PartialEq)]
pub struct InventoryStack {
    /// Item id (matches `data/items.xml` `<item_id>`).
    pub item_id: i32,
    /// How many of this item (always > 0).
    pub quantity: u32,
    /// Game-hours timestamp of the earliest item in the stack.
    pub acquired_game_hours: f64,
}

impl InventoryStack {
    /// True when the stack has spoiled by `now_game_hours` per the def's
    /// `perishable` + `spoil_hours` (unknown defs never spoil here — weight
    /// accounting warns about them instead).
    pub fn is_spoiled(&self, defs: &ItemDefs, now_game_hours: f64) -> bool {
        match defs.get(self.item_id) {
            Some(def) if def.perishable => match def.spoil_hours {
                Some(h) => (now_game_hours - self.acquired_game_hours) >= h as f64,
                None => false,
            },
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// Inventory
// ---------------------------------------------------------------------------

/// Per-player weight-based inventory: `item_id -> stack`, capacity enforced
/// by summed `weight * quantity` against `max_weight`.
#[derive(Clone)]
pub struct Inventory {
    /// Max carry weight in KG (> 0).
    max_weight: f64,
    /// Stacks by item id.
    stacks: HashMap<i32, InventoryStack>,
    warn: WarnSink,
}

impl std::fmt::Debug for Inventory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inventory")
            .field("max_weight", &self.max_weight)
            .field("stacks", &self.stacks)
            .finish_non_exhaustive()
    }
}

impl Inventory {
    /// Fresh empty inventory. Panics on non-positive `max_weight` (a
    /// programming error — use `from_state` for save data, which coerces).
    pub fn new(max_weight: f64) -> Self {
        assert!(max_weight > 0.0, "max_weight must be > 0");
        Inventory {
            max_weight,
            stacks: HashMap::new(),
            warn: default_warn(),
        }
    }

    /// Fresh empty inventory with an explicit warning sink.
    pub fn with_warn(max_weight: f64, warn: WarnSink) -> Self {
        assert!(max_weight > 0.0, "max_weight must be > 0");
        Inventory {
            max_weight,
            stacks: HashMap::new(),
            warn,
        }
    }

    /// Max carry weight in KG.
    pub fn max_weight(&self) -> f64 {
        self.max_weight
    }

    /// Set a new max (e.g. backpack perk). Errors on non-positive values.
    pub fn set_max_weight(&mut self, new_max: f64) -> Result<(), String> {
        if !(new_max > 0.0) || !new_max.is_finite() {
            return Err(format!("new_max must be > 0 (got {new_max})"));
        }
        self.max_weight = new_max;
        Ok(())
    }

    /// Total carried weight in KG. Unknown item ids warn + count as 0.
    pub fn total_weight(&self, defs: &ItemDefs) -> f64 {
        let mut total = 0.0;
        for stack in self.stacks.values() {
            match defs.get(stack.item_id) {
                Some(def) => total += def.weight * stack.quantity as f64,
                None => safe_warn(
                    &self.warn,
                    format!(
                        "inventory: unknown item_id {}, counting as 0 weight",
                        stack.item_id
                    ),
                ),
            }
        }
        total
    }

    /// Remaining capacity in KG (`max - total`, may go negative).
    pub fn remaining_capacity(&self, defs: &ItemDefs) -> f64 {
        self.max_weight - self.total_weight(defs)
    }

    /// True when over the limit (with a tiny epsilon for float noise).
    pub fn is_overweight(&self, defs: &ItemDefs) -> bool {
        self.total_weight(defs) > self.max_weight + 1e-9
    }

    /// True when the player holds at least `quantity` of `item_id`.
    pub fn has(&self, item_id: i32, quantity: u32) -> Result<bool, String> {
        if quantity == 0 {
            return Err("quantity must be > 0".to_string());
        }
        Ok(self
            .stacks
            .get(&item_id)
            .is_some_and(|s| s.quantity >= quantity))
    }

    /// How many of `item_id` are held (0 when none).
    pub fn count(&self, item_id: i32) -> u32 {
        self.stacks.get(&item_id).map(|s| s.quantity).unwrap_or(0)
    }

    /// True when `quantity` more of `item_id` would stay within the limit.
    /// Unknown ids warn + return false.
    pub fn can_add(&self, defs: &ItemDefs, item_id: i32, quantity: u32) -> Result<bool, String> {
        if quantity == 0 {
            return Err("quantity must be > 0".to_string());
        }
        let def = defs.get(item_id).ok_or_else(|| {
            safe_warn(
                &self.warn,
                format!("inventory can_add: unknown item_id {item_id}"),
            );
            format!("unknown item_id {item_id}")
        })?;
        Ok(self.total_weight(defs) + def.weight * quantity as f64 <= self.max_weight + 1e-9)
    }

    /// Stacks in ascending item-id order (stable UI listing).
    pub fn list(&self) -> Vec<&InventoryStack> {
        let mut out: Vec<&InventoryStack> = self.stacks.values().collect();
        out.sort_by_key(|s| s.item_id);
        out
    }

    /// True when no stacks are held.
    pub fn is_empty(&self) -> bool {
        self.stacks.is_empty()
    }

    /// Number of distinct item types held.
    pub fn distinct(&self) -> usize {
        self.stacks.len()
    }

    /// Add items (weight-checked). Returns false + warns when the item is
    /// unknown or the weight limit would break. Errors on zero quantity.
    pub fn add(
        &mut self,
        defs: &ItemDefs,
        item_id: i32,
        quantity: u32,
        now_game_hours: f64,
    ) -> Result<bool, String> {
        if quantity == 0 {
            return Err("quantity must be > 0".to_string());
        }
        let def = match defs.get(item_id) {
            Some(d) => d,
            None => {
                safe_warn(
                    &self.warn,
                    format!("inventory add: unknown item_id {item_id}, refusing"),
                );
                return Ok(false);
            }
        };
        if !self.can_add(defs, item_id, quantity).unwrap_or(false) {
            safe_warn(
                &self.warn,
                format!(
                    "cannot add {quantity}x '{}' ({:.2}kg) — would exceed {:.1}kg limit (current {:.2}kg)",
                    def.name,
                    def.weight * quantity as f64,
                    self.max_weight,
                    self.total_weight(defs),
                ),
            );
            return Ok(false);
        }
        match self.stacks.get_mut(&item_id) {
            Some(stack) => {
                stack.quantity += quantity;
                stack.acquired_game_hours = stack.acquired_game_hours.min(now_game_hours);
            }
            None => {
                self.stacks.insert(
                    item_id,
                    InventoryStack {
                        item_id,
                        quantity,
                        acquired_game_hours: now_game_hours,
                    },
                );
            }
        }
        Ok(true)
    }

    /// Remove items. Returns false when not enough are held. Errors on zero
    /// quantity.
    pub fn remove(&mut self, item_id: i32, quantity: u32) -> Result<bool, String> {
        if quantity == 0 {
            return Err("quantity must be > 0".to_string());
        }
        let stack = match self.stacks.get_mut(&item_id) {
            Some(s) => s,
            None => return Ok(false),
        };
        if stack.quantity < quantity {
            return Ok(false);
        }
        stack.quantity -= quantity;
        if stack.quantity == 0 {
            self.stacks.remove(&item_id);
        }
        Ok(true)
    }

    /// Drop every stack.
    pub fn clear(&mut self) {
        self.stacks.clear();
    }

    /// Spoiled stacks at `now_game_hours`.
    pub fn spoiled(&self, defs: &ItemDefs, now_game_hours: f64) -> Vec<i32> {
        self.stacks
            .values()
            .filter(|s| s.is_spoiled(defs, now_game_hours))
            .map(|s| s.item_id)
            .collect()
    }

    /// Remove every spoiled stack. Returns how many item types were tossed.
    pub fn remove_spoiled(&mut self, defs: &ItemDefs, now_game_hours: f64) -> usize {
        let bad = self.spoiled(defs, now_game_hours);
        for id in &bad {
            self.stacks.remove(id);
        }
        bad.len()
    }

    // -- save / load (serde_json, mirrors the bank system contract) --------

    /// Snapshot for the save registry.
    pub fn save_state(&self) -> Value {
        json!({
            "version": INVENTORY_SAVE_VERSION,
            "max_weight": self.max_weight,
            "stacks": self
                .list()
                .iter()
                .map(|s| json!({
                    "item_id": s.item_id,
                    "quantity": s.quantity,
                    "acquired_game_hours": s.acquired_game_hours,
                }))
                .collect::<Vec<_>>(),
        })
    }

    /// Restore from a snapshot. One corrupt stack never kills the whole
    /// inventory: bad rows warn + are skipped (mirrors Python `from_dict`).
    pub fn load_state(&mut self, value: Value) {
        if let Some(w) = value.get("max_weight").and_then(|v| v.as_f64()) {
            if w > 0.0 && w.is_finite() {
                self.max_weight = w;
            } else {
                safe_warn(
                    &self.warn,
                    format!(
                        "inventory load: bad max_weight {w}, keeping {}",
                        self.max_weight
                    ),
                );
            }
        }
        let stacks = match value.get("stacks").and_then(|v| v.as_array()) {
            Some(a) => a.clone(),
            None => {
                safe_warn(
                    &self.warn,
                    "inventory load: 'stacks' is not a list, keeping current".to_string(),
                );
                return;
            }
        };
        self.stacks.clear();
        for entry in stacks {
            let item_id = match entry.get("item_id").and_then(|v| v.as_i64()) {
                Some(v) => v as i32,
                None => {
                    safe_warn(
                        &self.warn,
                        format!("inventory load: skipping corrupt stack {entry}"),
                    );
                    continue;
                }
            };
            let quantity = match entry.get("quantity").and_then(|v| v.as_u64()) {
                Some(q) if q > 0 && q <= 999_999 => q as u32,
                _ => {
                    safe_warn(
                        &self.warn,
                        format!("inventory load: skipping corrupt stack {entry}"),
                    );
                    continue;
                }
            };
            let acquired = entry
                .get("acquired_game_hours")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            self.stacks.insert(
                item_id,
                InventoryStack {
                    item_id,
                    quantity,
                    acquired_game_hours: acquired,
                },
            );
        }
    }
}

#[cfg(test)]
mod inventory_system_tests {
    use super::*;
    use crate::inventory_system::inventory_defs::ItemDefs;
    use std::sync::{Arc, Mutex};

    fn defs() -> ItemDefs {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("data")
            .join("items.xml");
        let mut d = ItemDefs::empty();
        d.load_file(&path);
        assert!(d.len() >= 20, "need real items.xml, got {}", d.len());
        d
    }

    fn quiet() -> WarnSink {
        Arc::new(|_| {})
    }

    fn inv() -> Inventory {
        Inventory::with_warn(DEFAULT_MAX_WEIGHT, quiet())
    }

    #[test]
    fn default_max_weight_is_50kg() {
        assert!((DEFAULT_MAX_WEIGHT - 50.0).abs() < 1e-9);
    }

    #[test]
    fn add_and_weight_math() {
        let defs = defs();
        let mut inv = inv();
        assert!(inv.add(&defs, 1, 2, 0.0).unwrap()); // 2x bread @ 0.5
        assert!(inv.add(&defs, 6, 1, 0.0).unwrap()); // 1x water @ 0.6
        assert!((inv.total_weight(&defs) - 1.6).abs() < 1e-9);
        assert!((inv.remaining_capacity(&defs) - (50.0 - 1.6)).abs() < 1e-9);
        assert!(!inv.is_overweight(&defs));
        assert_eq!(inv.count(1), 2);
        assert!(inv.has(1, 2).unwrap());
        assert!(!inv.has(1, 3).unwrap());
    }

    #[test]
    fn overweight_add_is_refused() {
        let defs = defs();
        let mut inv = Inventory::with_warn(1.0, quiet());
        assert!(inv.add(&defs, 1, 2, 0.0).unwrap()); // 1.0kg exactly
        assert!(!inv.add(&defs, 1, 1, 0.0).unwrap()); // +0.5 over
        assert_eq!(inv.count(1), 2);
    }

    #[test]
    fn heavy_single_item_can_block_a_small_sack() {
        let defs = defs();
        let mut inv = Inventory::with_warn(10.0, quiet());
        // Spare tyre @ 12kg never fits a 10kg sack.
        assert!(!inv.add(&defs, 31, 1, 0.0).unwrap());
        assert!(inv.is_empty());
    }

    #[test]
    fn unknown_item_is_refused_not_panicked() {
        let defs = defs();
        let mut inv = inv();
        assert!(!inv.add(&defs, 999_999, 1, 0.0).unwrap());
        assert!(inv.can_add(&defs, 999_999, 1).is_err());
        assert!(inv.is_empty());
    }

    #[test]
    fn remove_drains_and_clears_stacks() {
        let defs = defs();
        let mut inv = inv();
        assert!(inv.add(&defs, 1, 3, 0.0).unwrap());
        assert!(inv.remove(1, 2).unwrap());
        assert_eq!(inv.count(1), 1);
        assert!(!inv.remove(1, 5).unwrap());
        assert!(inv.remove(1, 1).unwrap());
        assert!(inv.is_empty());
    }

    #[test]
    fn spoilage_follows_spoil_hours() {
        let defs = defs();
        let mut inv = inv();
        assert!(inv.add(&defs, 1, 1, 0.0).unwrap()); // bread: 72h
        assert!(inv.add(&defs, 5, 1, 0.0).unwrap()); // beans: not perishable
        assert!(inv.spoiled(&defs, 71.0).is_empty());
        assert_eq!(inv.spoiled(&defs, 72.0), vec![1]);
        assert_eq!(inv.remove_spoiled(&defs, 72.0), 1);
        assert_eq!(inv.count(1), 0);
        assert_eq!(inv.count(5), 1);
    }

    #[test]
    fn save_load_roundtrip_and_corrupt_rows_skip() {
        let defs = defs();
        let mut inv = inv();
        assert!(inv.add(&defs, 1, 2, 3.0).unwrap());
        let snap = inv.save_state();
        let mut restored = Inventory::with_warn(DEFAULT_MAX_WEIGHT, quiet());
        restored.load_state(snap);
        assert_eq!(restored.count(1), 2);
        assert!((restored.total_weight(&defs) - 1.0).abs() < 1e-9);
        // Corrupt rows skip, good rows survive.
        let warnings: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let w = warnings.clone();
        let mut messy = Inventory::with_warn(
            DEFAULT_MAX_WEIGHT,
            Arc::new(move |m: String| w.lock().unwrap().push(m)),
        );
        messy.load_state(json!({
            "max_weight": 50.0,
            "stacks": [
                {"item_id": 1, "quantity": 1, "acquired_game_hours": 0.0},
                {"item_id": "bad", "quantity": 1},
                {"item_id": 6, "quantity": 0},
            ],
        }));
        assert_eq!(messy.count(1), 1);
        assert_eq!(messy.count(6), 0);
        assert!(!warnings.lock().unwrap().is_empty());
    }
}
