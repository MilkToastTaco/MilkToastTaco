//! MTT inventory system module root
//! (`game/systems/gameplay/inventory_system/`).
//!
//! Weight-based carrying (no fixed slots): the player has a max carry weight
//! and every `data/items.xml` `<weight>` counts against it. Rust port of
//! `archive/game_old/core/systems/inventory_loader.py` +
//! `inventory_manager.py`.
//!
//! ```rust,no_run
//! use mtt_game::inventory_system::inventory_defs::ItemDefs;
//! use mtt_game::inventory_system::inventory_system::Inventory;
//!
//! let defs = ItemDefs::load_default(); // auto-discovers data/items.xml
//! let mut inv = Inventory::new(50.0);
//! assert!(inv.add(&defs, 1, 2, 0.0).unwrap()); // 2x bread loaf
//! ```
//!
//! Per `systems_rules.md`: no sub-folders below this directory; every file
//! is prefixed with `inventory_`.
//!
//! Currently houses:
//! - [`inventory_defs`] — `data/items.xml` loader (ids, weights, spoilage)
//! - [`inventory_system`] — [`inventory_system::Inventory`] (weight checks,
//!   add/remove, spoilage, save/load)
//! - [`inventory_validate`] — strict authoring-time checks for `items.xml`

pub mod inventory_defs;
pub mod inventory_system;
pub mod inventory_validate;

// Convenient re-exports for the most common types.
pub use inventory_defs::{ItemDef, ItemDefs};
pub use inventory_system::{Inventory, InventoryStack, INVENTORY_SAVE_KEY, DEFAULT_MAX_WEIGHT};
pub use inventory_validate::{ItemIssue, validate_items_str};
