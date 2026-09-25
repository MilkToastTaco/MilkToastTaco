//! Gameplay systems (`game/systems/gameplay/`).
//!
//! One folder per large system below this directory (see
//! `game/systems/systems_rules.md`); every file inside a system folder
//! is prefixed with that system's name.

/// MTT vehicle system — Rust port of `game/core/systems/vehicles/`.
#[path = "vehicle_system/mod.rs"]
pub mod vehicle_system;

/// MTT radio system — Rust port of `archive/game_old/core/systems/radio.py`
/// (`data/radio.xml`: CB/VHF/UHF bands, range physics, streamed speech).
#[path = "radio_system/mod.rs"]
pub mod radio_system;
