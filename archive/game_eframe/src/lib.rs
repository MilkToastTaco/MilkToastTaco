//! mtt_game library root.
//!
//! System implementations live under `game/systems/` per
//! `game/systems/systems_rules.md` (one folder per large system,
//! files prefixed with the system name, no nesting below that).
//! This file only wires those directories into the Rust module tree
//! via explicit `#[path]` attributes so the on-disk layout requested
//! in `systems/` stays canonical.

// Engine system: `game/systems/engine/`.
#[path = "../systems/engine/mod.rs"]
pub mod engine;

// Gameplay systems: `game/systems/gameplay/` (one folder per large
// system below it, e.g. `gameplay/vehicle_system/`).
#[path = "../systems/gameplay/mod.rs"]
pub mod gameplay;

// Renderer system: `game/systems/renderer/` (game-side half of the Bevy
// 2D top-down freeroam renderer: launch protocol/options + process
// launcher for the egui "Test Renderer" / "Test drive" buttons — the
// renderer runs as its own window/process, never in-process).
#[path = "../systems/renderer/mod.rs"]
pub mod renderer;
