//! game_new library root.
//!
//! System implementations live under `game_new/systems/` per
//! `game_new/systems/systems_rules.md` (one folder per large system,
//! files prefixed with the system name, no nesting below that).
//! This file only wires those directories into the Rust module tree
//! via explicit `#[path]` attributes so the on-disk layout requested
//! in `systems/` stays canonical.

// Engine system: `game_new/systems/engine/`.
#[path = "../systems/engine/mod.rs"]
pub mod engine;
