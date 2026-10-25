//! Gameplay systems (`game/src/gameplay/`).
//!
//! One folder per large system below this directory (see
//! `game/src/systems_rules.md`); every file inside a system folder
//! is prefixed with that system's name.

/// Delivery-job logic, independent of the Bevy presentation layer.
pub mod delivery_system;

/// MTT vehicle system — Rust port of `game/core/systems/vehicles/`.
pub mod vehicle_system;

/// MTT radio system — Rust port of `archive/game_old/core/systems/radio.py`
/// (`data/radio.xml`: CB/VHF/UHF bands, range physics, streamed speech).
pub mod radio_system;

/// MTT game time system — drives in-game time, time scales (1×–25×),
/// time skipping, and `game.time_tick` / `game.time_scale_changed` /
/// `game.time_skipped` bus events.
pub mod game_time_system;

/// MTT bank + wallet system — player finances (wallet cash, multi-bank
/// debit/credit cards, term loans with scheduled interest, membership
/// fees) driven by game time through the event bus.
pub mod bank_wallet_system;

/// MTT inventory system — weight-based carrying (no fixed slots) from
/// `data/items.xml` (Rust port of the archived Python inventory loader +
/// manager).
pub mod inventory_system;

/// MTT usable-item system — hotbar selection, gun aim/fire, projectiles
/// from `data/usable_items.xml` (foundation for guns, tools, and every
/// future actively-used item).
pub mod item_system;
