//! mtt_renderer library root.
//!
//! The renderer owns its own OS window + event loop (Bevy 2D), with a
//! minimal MTT readout drawn *on top of* the freeroam view via `bevy_egui`
//! — see [`renderer_overlay`]. The top-down driving world (follow camera,
//! Ram 2500 truck sprite, arcade physics in [`renderer_drive`]) lives in
//! [`renderer_scene`]. The egui game UI (`mtt_game`) never links this
//! crate; it just spawns the `mtt_renderer` binary as a detached process
//! (see `game/systems/renderer/`), optionally passing `--vehicle <stem>`
//! to pick the truck art.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.

use bevy::asset::AssetPlugin;
use bevy::prelude::*;

pub mod renderer_drive;
pub mod renderer_overlay;
pub mod renderer_scene;

// Re-export the pieces integrators reach for most often.
pub use renderer_drive::{DriveInput, DriveParams, DriveState, PlayerTruck};
pub use renderer_overlay::RendererOverlayPlugin;
pub use renderer_scene::{
    DEFAULT_VEHICLE_FILE, RendererArgs, ScenePlugin, resolve_assets_dir,
};

// Entry point shared by the binary: 2D Bevy window (titled so it reads
// as MTT) + frame-time diagnostics (feeds the overlay FPS readout) +
// freeroam scene + minimal egui overlay. Blocking — always run in its own
// process, never on the egui game-UI thread.
pub fn run() {
    // `--vehicle <stem>` selects the truck art; everything else on the
    // command line is Bevy's business (or ignored).
    let args = RendererArgs::from_args(&std::env::args().collect::<Vec<_>>());
    // The `assets/` dir is resolved to an absolute path (see
    // `resolve_assets_dir`): a bare relative path would silently miss from
    // every CWD the renderer actually launches with (workspace root via
    // cargo, game root via the UI, `target/debug/` by hand) and leave the
    // truck invisible.
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| cwd.clone());
    let assets_dir = resolve_assets_dir(
        &cwd,
        &exe_dir,
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    App::new()
        .add_plugins(DefaultPlugins
            .set(WindowPlugin {
                primary_window: Some(Window {
                    title: "MTT Renderer — Top-Down".to_string(),
                    ..default()
                }),
                ..default()
            })
            .set(AssetPlugin {
                file_path: assets_dir.to_string_lossy().into_owned(),
                ..default()
            }))
        .add_plugins(bevy::diagnostic::FrameTimeDiagnosticsPlugin::default())
        .insert_resource(args)
        .add_plugins((
            renderer_drive::DrivePlugin,
            ScenePlugin,
            // `EguiPlugin` must come before the overlay that uses it.
            bevy_egui::EguiPlugin::default(),
            RendererOverlayPlugin,
        ))
        .run();
}
