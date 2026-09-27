//! mtt_renderer library root.
//!
//! The renderer owns its own OS window + event loop (Bevy), with the MTT
//! UI drawn *on top of* the 3D view via `bevy_egui` — see
//! [`renderer_overlay`]. The demo 3D content (spinning cube) lives in
//! [`renderer_demo`]. The egui game UI (`mtt_game`) never links this crate;
//! it just spawns the `mtt_renderer` binary as a detached process.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.

use bevy::prelude::*;

pub mod renderer_demo;
pub mod renderer_overlay;

// Re-export the pieces integrators reach for most often.
pub use renderer_demo::{RendererDemoPlugin, next_angle};
pub use renderer_overlay::{RendererOverlayPlugin, SpinSettings};

// Entry point shared by the binary: default Bevy window (titled so it
// reads as MTT) + frame-time diagnostics (feeds the overlay FPS readout)
// + demo scene + egui overlay. Blocking — always run in its own process,
// never on the egui game-UI thread.
pub fn run() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "MTT Renderer".to_string(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(bevy::diagnostic::FrameTimeDiagnosticsPlugin::default())
        .add_plugins((
            RendererDemoPlugin,
            // `EguiPlugin` must come before the overlay that uses it.
            bevy_egui::EguiPlugin::default(),
            RendererOverlayPlugin,
        ))
        .run();
}
