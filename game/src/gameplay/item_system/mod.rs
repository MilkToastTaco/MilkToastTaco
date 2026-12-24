//! MTT usable-item system module root
//! (`game/src/gameplay/item_system/`).
//!
//! Foundation for every item the player can actively *use*: guns today,
//! tools / consumables / placeables tomorrow. The inventory system owns
//! *carrying* (weight-checked sacks from `data/items.xml`); this system
//! owns *using* (hotbar selection, aim, firing, projectiles) driven by
//! `data/usable_items.xml`.
//!
//! ```rust,no_run
//! use mtt_game::item_system::item_defs::UsableItemDefs;
//! use mtt_game::item_system::item_hotbar::Hotbar;
//!
//! let defs = UsableItemDefs::load_default(); // data/usable_items.xml
//! let mut bar = Hotbar::with_starter(60);   // slot 1 = machine gun
//! bar.select(0);
//! assert_eq!(bar.selected_item(), Some(60));
//! ```
//!
//! Per `systems_rules.md`: no sub-folders below this directory; every file
//! is prefixed with `item_`.
//!
//! Currently houses:
//! - [`item_defs`] — `data/usable_items.xml` loader (kinds, gun tuning, art)
//! - [`item_hotbar`] — [`item_hotbar::Hotbar`] (5 slots, selection, assign)
//! - [`item_aim`] — aim math (mouse world delta / right stick, muzzle, art)
//! - [`item_gun`] — [`item_gun::GunState`] (fire-rate, ammo, and overheat state)
//! - [`item_projectile`] — [`item_projectile::Projectile`] (bullets, pure)
//! - [`item_system`] — thin orchestration (can-fire gates, shot builder)
//! - [`item_validate`] — strict authoring-time checks for `usable_items.xml`

pub mod item_aim;
pub mod item_defs;
pub mod item_gun;
pub mod item_hotbar;
pub mod item_projectile;
pub mod item_system;
pub mod item_validate;

// Convenient re-exports for the most common types.
pub use item_aim::{
    aim_from_stick, aim_from_world_delta, gun_hold_pos, gun_rotation_for_aim, muzzle_pos,
    muzzle_tip_pos, right_of_aim,
};
pub use item_defs::{GunDef, UsableItemDef, UsableItemDefs, UsableKind};
pub use item_gun::GunState;
pub use item_hotbar::{Hotbar, HOTBAR_SLOTS};
pub use item_projectile::Projectile;
pub use item_system::{can_fire, fire_bullet};
pub use item_validate::{validate_usable_items_str, UsableIssue};
