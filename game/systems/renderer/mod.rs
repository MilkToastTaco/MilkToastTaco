//! MTT renderer system — Bevy-based 3D foundation (`game/systems/renderer/`).
//!
//! Per `systems_rules.md`: one folder per large system, every file prefixed
//! with `renderer_`. The egui game UI (`game/src/main.rs`) stays the shell
//! for now; the Bevy renderer runs as a separate OS window/process launched
//! via the "Test Renderer" button (see [`renderer_launcher`]).
//!
//! Currently houses:
//! - [`renderer_demo`] — minimal spinning-cube Bevy demo (`RendererDemoPlugin`
//!   + [`renderer_demo::run`] entry point for the `mtt_renderer` binary).
//! - [`renderer_launcher`] — locates/spawns the `mtt_renderer` binary from
//!   the egui UI (workspace `target/` first, legacy `game/target/` fallback,
//!   `cargo run` fallback when no binary exists yet).

pub mod renderer_demo;
pub mod renderer_launcher;

// Re-export the bits the game UI + binary entry point need most often.
pub use renderer_demo::{RendererDemoPlugin, SPIN_SPEED, next_angle};
pub use renderer_launcher::{find_renderer_binary, launch_renderer};
