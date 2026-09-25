//! Gameplay systems (`game_new/systems/gameplay/`).
//!
//! One folder per large system below this directory (see
//! `game_new/systems/systems_rules.md`); every file inside a system folder
//! is prefixed with that system's name.

/// MTT vehicle system — Rust port of `game/core/systems/vehicles/`.
#[path = "vehicle_system/mod.rs"]
pub mod vehicle_system;
