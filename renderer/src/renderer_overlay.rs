//! Minimal egui overlay on top of the Bevy 2D view (`renderer_overlay`).
//!
//! Thin MTT chrome only: a slim session bar (brand + mode pill + ❌ Close)
//! and a bottom status bar (live speed/heading/position + FPS + controls
//! hint). No side panels — the freeroam world stays fully visible. Runs in
//! the [`EguiPrimaryContextPass`] schedule so it composites over the live
//! 2D scene in the same window.

use crate::renderer_drive::DriveState;
use crate::renderer_scene::RendererArgs;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

// Bevy plugin that owns the overlay (requires `EguiPlugin`, added in
// [`crate::run`] before this one — it provides the egui context).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RendererOverlayPlugin;

impl Plugin for RendererOverlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(EguiPrimaryContextPass, overlay_ui_system);
    }
}

// Per-frame UI pass: session bar on top, live drive readout along the
// bottom. Returns `Result` — a missing egui context (e.g. headless test)
// fails the system, never the app.
fn overlay_ui_system(
    state: Res<DriveState>,
    args: Res<RendererArgs>,
    diagnostics: Res<DiagnosticsStore>,
    mut exit: MessageWriter<AppExit>,
    mut contexts: EguiContexts,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    // Root Ui on the background layer: panels anchor to it, and the 2D
    // scene shows through everywhere the panels don't cover.
    let mut viewport_ui = egui::Ui::new(
        ctx.clone(),
        "mtt_viewport".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    // Slim session bar: brand dot + mode pill left, close pinned right.
    egui::Panel::top("mtt_session_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("● MTT")
                    .strong()
                    .color(egui::Color32::from_rgb(255, 180, 50)),
            );
            ui.label(
                egui::RichText::new("renderer · top-down freeroam")
                    .small()
                    .weak()
                    .monospace(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("❌ Close").clicked() {
                    exit.write(AppExit::Success);
                }
            });
        });
    });

    // Status bar: live drive readout left, FPS + hints right.
    egui::Panel::bottom("mtt_status_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(drive_text(&state, &args)).monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(fps_text(&diagnostics))
                        .small()
                        .weak()
                        .monospace(),
                );
                ui.label(
                    egui::RichText::new("WASD/arrows drive · R reset · Esc quit")
                        .small()
                        .weak(),
                );
            });
        });
    });
    Ok(())
}

// One-line drive readout: speed (arcade km/h + raw px/s), compass-ish
// heading in degrees, world position, and the art file actually loaded
// (so a `--vehicle` miss shows up here instead of failing silently).
fn drive_text(state: &DriveState, args: &RendererArgs) -> String {
    let file = args
        .vehicle_file
        .rsplit('/')
        .next()
        .unwrap_or(&args.vehicle_file);
    format!(
        "{:.0} km/h ({:.0} px/s) · hdg {:03.0}° · x {:+.0} y {:+.0} · {}",
        state.speed_kmh(),
        state.speed,
        state.heading.to_degrees().rem_euclid(360.0),
        state.pos.x,
        state.pos.y,
        file,
    )
}

// Human FPS readout for the status bar ("—" until diagnostics warm up).
fn fps_text(diagnostics: &DiagnosticsStore) -> String {
    diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|fps| fps.smoothed())
        .map(|fps| format!("{:.0} fps", fps))
        .unwrap_or_else(|| "— fps".to_string())
}

#[cfg(test)]
mod renderer_overlay_tests {
    use super::*;

    #[test]
    fn drive_line_names_speed_heading_and_file() {
        let state = DriveState {
            pos: Vec2::new(10.0, -20.0),
            heading: 0.0,
            speed: 100.0,
        };
        let args = RendererArgs::default();
        let line = drive_text(&state, &args);
        assert!(line.contains("km/h"), "line: {line}");
        assert!(line.contains("hdg"), "line: {line}");
        assert!(
            line.contains("ram_2500_2025_stock_topdown.png"),
            "line: {line}"
        );
    }

    #[test]
    fn heading_wraps_to_360() {
        // -90° must read as 270°, never as a negative bearing.
        let state = DriveState {
            heading: -std::f32::consts::FRAC_PI_2,
            ..Default::default()
        };
        let line = drive_text(&state, &RendererArgs::default());
        assert!(line.contains("hdg 270°"), "line: {line}");
    }
}
