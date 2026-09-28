//! MTT renderer wiring — game-UI side (`game/systems/renderer/`).
//!
//! Per `systems_rules.md`: one folder per large system, every file prefixed
//! with `renderer_`. The actual 2D freeroam world lives in the standalone
//! `renderer/` crate (Bevy owns that window, `bevy_egui` draws a minimal
//! MTT readout on top of the top-down view — kept out of `mtt_game`
//! because Bevy + eframe in one lib break `cargo test --doc` linking).
//! This module only speaks to the renderer across the process boundary:
//!
//! - [`renderer_protocol`] — the game→renderer link: typed launch options
//!   (today: `--vehicle <stem>` art selection; tomorrow: live state sync).
//! - [`renderer_launcher`] — locates/spawns the `mtt_renderer` binary
//!   (workspace `target/` first, legacy `game/target/` fallback,
//!   `cargo run -p mtt_renderer` fallback when no binary exists yet).

pub mod renderer_launcher;
pub mod renderer_protocol;

// Re-export the bits the game UI needs.
pub use renderer_launcher::{
    RENDERER_EXE, RENDERER_PACKAGE, find_renderer_binary, launch_renderer,
    launch_renderer_with_options, renderer_candidates,
};
pub use renderer_protocol::{RendererLaunchOptions, sanitize_vehicle_stem};
