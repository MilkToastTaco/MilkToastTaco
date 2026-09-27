//! egui overlay drawn on top of the Bevy 3D view (`renderer_overlay`).
//!
//! This is the "egui inside the renderer" half of MTT's presentation
//! layer: [`RendererOverlayPlugin`] runs [`overlay_ui_system`] in the
//! [`EguiPrimaryContextPass`] schedule, so every panel below composites
//! over the live 3D scene in the same window. The demo keeps the MTT
//! chrome (session bar + control panel + status bar) with only panels and
//! windows — no central panel — so the spinning cube stays visible.
//!
//! UI-to-3D wiring flows through the [`SpinSettings`] resource: the slider
//! / pause checkbox mutate it, [`crate::renderer_demo`] reads it.

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use std::f32::consts::TAU;

// UI-controlled demo state. A `Resource` (not a component) because exactly
// one demo runs per renderer window.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct SpinSettings {
    // Cube yaw speed, radians per second.
    pub speed: f32,
    // Freeze the cube when true (speed slider value is kept).
    pub paused: bool,
}

impl Default for SpinSettings {
    // Spinning at 1 rad/s: visibly rotating, not a blur.
    fn default() -> Self {
        SpinSettings {
            speed: 1.0,
            paused: false,
        }
    }
}

// Bevy plugin that owns the overlay. Requires `EguiPlugin` (added in
// [`crate::run`] before this one) — it provides the egui context.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RendererOverlayPlugin;

impl Plugin for RendererOverlayPlugin {
    // One shared settings resource + the per-frame UI pass.
    fn build(&self, app: &mut App) {
        app.init_resource::<SpinSettings>()
            .add_systems(EguiPrimaryContextPass, overlay_ui_system);
    }
}

// Per-frame UI pass: session bar on top, demo controls left, hints +
// live FPS along the bottom. Returns `Result` — a missing egui context
// (e.g. headless test) fails the system, never the app.
fn overlay_ui_system(
    mut settings: ResMut<SpinSettings>,
    diagnostics: Res<DiagnosticsStore>,
    mut exit: MessageWriter<AppExit>,
    mut contexts: EguiContexts,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    // Root Ui on the background layer: panels anchor to it, and the 3D
    // scene shows through everywhere the panels don't cover.
    let mut viewport_ui = egui::Ui::new(
        ctx.clone(),
        "mtt_viewport".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );

    // Slim session bar: brand dot + demo pill left, close pinned right.
    egui::Panel::top("mtt_session_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("● MTT")
                    .strong()
                    .color(egui::Color32::from_rgb(255, 180, 50)),
            );
            ui.label(
                egui::RichText::new("renderer · spinning-cube demo")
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

    // Left control panel: live 3D controls (proves UI drives the scene).
    egui::Panel::left("mtt_control_panel")
        .resizable(false)
        .default_size(232.0)
        .show(&mut viewport_ui, |ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("RENDERER").small().heading());
            ui.group(|ui| {
                ui.label(
                    egui::RichText::new(format!("{:.2} rad/s", settings.speed)).monospace(),
                );
                ui.add(egui::Slider::new(&mut settings.speed, 0.0..=TAU).text("spin speed"));
                ui.checkbox(&mut settings.paused, "⏸ Paused");
                if ui.small_button("Reset demo").clicked() {
                    *settings = SpinSettings::default();
                }
            });
            ui.add_space(6.0);
            ui.label(egui::RichText::new("SCENE").small().heading());
            ui.group(|ui| {
                ui.label(egui::RichText::new("1 cube · 1 light · 1 plane").small());
                ui.label(
                    egui::RichText::new("overlay: egui on top of Bevy 3D")
                        .small()
                        .weak()
                        .italics(),
                );
            });
        });

    // Status bar: hints left, live FPS right.
    egui::Panel::bottom("mtt_status_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Status:").strong());
            ui.label("spinning-cube demo — tune it in the panel");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(fps_text(&diagnostics))
                        .small()
                        .weak()
                        .monospace(),
                );
            });
        });
    });
    Ok(())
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
    fn default_spins_at_one_rad_per_second() {
        let settings = SpinSettings::default();
        assert!((settings.speed - 1.0).abs() < 1e-6);
        assert!(!settings.paused);
    }

    #[test]
    fn reset_restores_defaults() {
        // Mirrors the "Reset demo" button: assign-then-compare.
        let mut settings = SpinSettings {
            speed: TAU,
            paused: true,
        };
        settings = SpinSettings::default();
        assert_eq!(settings, SpinSettings::default());
    }
}
