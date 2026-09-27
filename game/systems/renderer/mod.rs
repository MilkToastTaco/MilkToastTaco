//! MTT renderer wiring — game-UI side (`game/systems/renderer/`).
//!
//! Per `systems_rules.md`: one folder per large system, every file prefixed
//! with `renderer_`. The actual 3D lives in the standalone `renderer/`
//! crate (Bevy owns that window, `bevy_egui` draws the MTT chrome on top
//! of the 3D — kept out of `mtt_game` because Bevy + eframe in one lib
//! break `cargo test --doc` linking). This module only locates/spawns the
//! `mtt_renderer` binary for the egui "Test Renderer" button.
//!
//! Currently houses:
//! - [`renderer_launcher`] — locates/spawns the `mtt_renderer` binary
//!   (workspace `target/` first, legacy `game/target/` fallback,
//!   `cargo run -p mtt_renderer` fallback when no binary exists yet).

pub mod renderer_launcher;

// Re-export the bits the game UI needs.
pub use renderer_launcher::{RENDERER_EXE, RENDERER_PACKAGE, find_renderer_binary, launch_renderer};
