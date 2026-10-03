//! Minimal egui overlay on top of the Bevy 2D view (`overlay`).
//!
//! Thin MTT chrome: a slim session bar (brand + mode pill + vehicle button
//! + inventory button + ❌ Close), a bottom status bar (live speed/heading/
//! position + current vehicle + FPS + controls hint), the vehicle switcher
//! window (`V` or the top-bar button), and the inventory window (`Tab` —
//! owned by [`crate::inventory`], toggled from here too). No side panels
//! otherwise — the freeroam world stays fully visible. Runs in the
//! [`EguiPrimaryContextPass`] schedule so it composites over the live 2D
//! scene in the same window.

use crate::avatar::AvatarMode;
use crate::drive::DriveState;
use crate::inventory::{InventoryUiOpen, ItemCatalog, PlayerInventory};
use crate::map_editor::EditorMode;
use crate::scene::RendererArgs;
use crate::vehicles::{CurrentVehicle, SwitchVehicle, VehicleCatalog};
use crate::walk::WalkState;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

// Bevy plugin that owns the overlay (requires `EguiPlugin`, added in
// [`crate::run`] before this one — it provides the egui context).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPlugin;

impl Plugin for OverlayPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(EguiPrimaryContextPass, overlay_ui_system);
    }
}

// Per-frame UI pass: session bar on top, vehicle window center, live drive
// readout along the bottom. Returns `Result` — a missing egui context
// (e.g. headless test) fails the system, never the app.
#[allow(clippy::too_many_arguments)]
fn overlay_ui_system(
    state: Res<DriveState>,
    walker: Res<WalkState>,
    avatar: Option<Res<AvatarMode>>,
    args: Res<RendererArgs>,
    catalog: Option<Res<VehicleCatalog>>,
    current: Option<Res<CurrentVehicle>>,
    editor: Option<ResMut<EditorMode>>,
    inventory_open: Option<ResMut<InventoryUiOpen>>,
    player_inv: Option<Res<PlayerInventory>>,
    item_catalog: Option<Res<ItemCatalog>>,
    diagnostics: Res<DiagnosticsStore>,
    keys: Res<ButtonInput<KeyCode>>,
    mut exit: MessageWriter<AppExit>,
    mut switch: MessageWriter<SwitchVehicle>,
    mut contexts: EguiContexts,
    mut menu_open: Local<bool>,
) -> Result {
    if keys.just_pressed(KeyCode::KeyV) {
        *menu_open = !*menu_open;
    }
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

    let current_name = current
        .as_ref()
        .and_then(|c| catalog.as_ref()?.get(&c.id))
        .map(|e| e.name.clone())
        .unwrap_or_else(|| "Ram 2500".to_string());
    let catalog_len = catalog.as_ref().map(|c| c.len()).unwrap_or(0);

    // Slim session bar: brand + mode left, editor + vehicle menu + close right.
    // The editor toggle is deferred through a flag: the panel closure can
    // only borrow the `ResMut`, so the flip applies after the panel.
    let mut toggle_editor = false;
    egui::Panel::top("mtt_session_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("● MTT")
                    .strong()
                    .color(egui::Color32::from_rgb(255, 180, 50)),
            );
            ui.label(
                egui::RichText::new("mtt · top-down freeroam")
                    .small()
                    .weak()
                    .monospace(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("❌ Close").clicked() {
                    exit.write(AppExit::Success);
                }
                // Map Editor entry: top-bar button mirrors the `P` key.
                // Missing only when MapEditorPlugin isn't registered (never
                // in the real game — and never a panic, just no button).
                if let Some(editor) = editor.as_ref() {
                    let label = if editor.active {
                        "▾ Editor (P)"
                    } else {
                        "▸ Editor (P)"
                    };
                    if ui
                        .small_button(label)
                        .on_hover_text("Draw road splines — driving pauses while editing")
                        .clicked()
                    {
                        toggle_editor = true;
                    }
                }
                let btn = if *menu_open {
                    "▾ Vehicles"
                } else {
                    "▸ Vehicles"
                };
                if ui
                    .small_button(format!("{btn} · {current_name} ({catalog_len})"))
                    .on_hover_text("Switch vehicle (V)")
                    .clicked()
                {
                    *menu_open = !*menu_open;
                }
                if let Some(mut open) = inventory_open {
                    let weight = player_inv
                        .as_ref()
                        .map(|p| p.weight_line())
                        .unwrap_or_else(|| "—".to_string());
                    let items = item_catalog.as_ref().map(|c| c.len()).unwrap_or(0);
                    let ibtn = if open.0 { "▾ Inventory" } else { "▸ Inventory" };
                    if ui
                        .small_button(format!("{ibtn} (Tab) · {weight} · {items} items"))
                        .on_hover_text("Weight-based sack from data/items.xml (Tab)")
                        .clicked()
                    {
                        open.0 = !open.0;
                    }
                }
            });
        });
    });
    // Deferred editor flip (see above): apply outside the panel borrow.
    if toggle_editor {
        if let Some(mut editor) = editor {
            editor.active = !editor.active;
        }
    }

    // Vehicle switcher: scrollable roster with per-vehicle feel + art state.
    if *menu_open {
        let mut close = false;
        let mut want: Option<String> = None;
        egui::Window::new(format!("Vehicles ({catalog_len}) — V to close"))
            .id("mtt_vehicle_menu".into())
            .default_size([620.0, 900.0])
            .max_size([760.0, 900.0])
            .resizable(true)
            .show(ctx, |ui| {
                ui.small("WASD/arrows drive · switching keeps position, zeroes speed.");
                ui.separator();
                match (catalog.as_ref(), current.as_ref()) {
                    (Some(catalog), Some(current)) => {
                        egui::ScrollArea::vertical().id_salt("mtt_vehicle_roster").max_height(150.0).show(ui, |ui| {
                            for entry in &catalog.entries {
                                let is_current = entry.id == current.id;
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.strong(&entry.name);
                                            if is_current {
                                                ui.label(
                                                    egui::RichText::new("● current")
                                                        .small()
                                                        .color(egui::Color32::from_rgb(
                                                            120, 220, 130,
                                                        )),
                                                );
                                            }
                                            if entry.uses_fallback_art {
                                                ui.label(
                                                    egui::RichText::new("ram art")
                                                        .small()
                                                        .weak(),
                                                )
                                                .on_hover_text(
                                                    "No top-down art for this \
                                                     vehicle yet — driving on \
                                                     the Ram 2500 fallback sprite.",
                                                );
                                            }
                                        });
                                        ui.label(
                                            egui::RichText::new(format!(
                                                 "{} · {} · {:.0} kg · {:.0} km/h sim · \
                                                  accel {:.0} · brake {:.0} · wb {:.0}px · \
                                                  grip {:.1}/s · lock {:.0}° @ {:.0}°/s",
                                                 entry.id,
                                                 entry.category,
                                                 entry.mass_kg,
                                                 entry.top_speed_kmh,
                                                 entry.params.accel,
                                                 entry.params.brake,
                                                 entry.params.wheelbase,
                                                 entry.params.lateral_grip,
                                                 entry.params.max_steer_angle.to_degrees(),
                                                 entry.params.steer_speed.to_degrees(),
                                            ))
                                            .small()
                                            .weak()
                                            .monospace(),
                                        );
                                        if !entry.description.is_empty() {
                                            ui.label(
                                                egui::RichText::new(&entry.description)
                                                    .small()
                                                    .weak(),
                                            );
                                        }
                                    });
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if is_current {
                                                ui.add_enabled(
                                                    false,
                                                    egui::Button::new("Driving"),
                                                );
                                            } else if ui.button("Drive →").clicked() {
                                                want = Some(entry.id.clone());
                                            }
                                        },
                                    );
                                });
                                ui.separator();
                            }
                        });
                    }
                    _ => {
                        ui.label("Vehicle catalog still loading…");
                    }
                }
                ui.horizontal(|ui| {
                    if ui.small_button("Close (V)").clicked() {
                        close = true;
                    }
                });
            });
        if let Some(id) = want {
            switch.write(SwitchVehicle(id));
        }
        if close {
            *menu_open = false;
        }
    }

    // Status bar: live avatar readout left, FPS + hints right.
    let on_foot = avatar.as_ref().is_some_and(|a| a.on_foot());
    egui::Panel::bottom("mtt_status_bar").show(&mut viewport_ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(drive_text(
                &state,
                &walker,
                on_foot,
                &args,
                catalog.as_deref(),
                current.as_deref(),
            ))
            .monospace());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(fps_text(&diagnostics))
                        .small()
                        .weak()
                        .monospace(),
                );
                ui.label(
                    egui::RichText::new(if on_foot {
                        "WASD/stick walk · E enter car · V vehicles · Tab sack · P editor · L lighting · R reset · Esc quit"
                    } else {
                        "WASD/stick drive · E hop out · V vehicles · Tab sack · P editor · L lighting · R reset · Esc quit"
                    })
                    .small()
                    .weak(),
                );
            });
        });
    });
    Ok(())
}

// One-line avatar readout. Driving: speed (arcade km/h + raw px/s),
// compass-ish heading, car position, vehicle (+ fallback marker) and art
// file (so a miss shows up here instead of failing silently). On foot:
// pace, facing, walker position, and how far the parked car is (so the
// enter-range reads live).
fn drive_text(
    state: &DriveState,
    walker: &WalkState,
    on_foot: bool,
    args: &RendererArgs,
    catalog: Option<&VehicleCatalog>,
    current: Option<&CurrentVehicle>,
) -> String {
    let (vehicle_label, file) = match (catalog, current) {
        (Some(catalog), Some(current)) => match catalog.get(&current.id) {
            Some(e) => {
                let f = e
                    .asset_file
                    .rsplit('/')
                    .next()
                    .unwrap_or(&e.asset_file);
                let fallback = if e.uses_fallback_art { " [ram art]" } else { "" };
                (format!("{}{}", e.name, fallback), f.to_string())
            }
            None => ("?".to_string(), fallback_file(args)),
        },
        _ => ("?".to_string(), fallback_file(args)),
    };
    if on_foot {
        let gap = walker.pos.distance(state.pos);
        format!(
            "🚶 {:.0} px/s · face {:03.0}° · x {:+.0} y {:+.0} · car {:.0}px away (E to enter) · {}",
            walker.pace(),
            walker.heading.to_degrees().rem_euclid(360.0),
            walker.pos.x,
            walker.pos.y,
            gap,
            vehicle_label,
        )
    } else {
        format!(
            "{:.0} km/h ({:.0} px/s) · hdg {:03.0}° · x {:+.0} y {:+.0} · {} · {} · E hops out",
            state.speed_kmh(),
            state.speed,
            state.heading.to_degrees().rem_euclid(360.0),
            state.pos.x,
            state.pos.y,
            vehicle_label,
            file,
        )
    }
}

fn fallback_file(args: &RendererArgs) -> String {
    args
        .vehicle_file
        .rsplit('/')
        .next()
        .unwrap_or(&args.vehicle_file)
        .to_string()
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
mod overlay_tests {
    use super::*;
    use crate::drive::DriveParams;

    fn catalog_with_ram() -> (VehicleCatalog, CurrentVehicle) {
        let entry = crate::vehicles::VehicleEntry {
            id: "dodge_ram_2500".to_string(),
            name: "Dodge Ram 2500".to_string(),
            category: "trucks".to_string(),
            family: "dodge_ram_2500".to_string(),
            year: Some(2018),
            description: String::new(),
            asset_file: crate::scene::DEFAULT_VEHICLE_FILE.to_string(),
            uses_fallback_art: false,
            params: DriveParams::default(),
            sprite_scale: 1.0,
            sprite_rotation_deg: -180.0,
            headlight: crate::drive::HeadlightMount::default(),
            top_speed_kmh: 160.0,
            mass_kg: 3200.0,
        };
        (
            VehicleCatalog {
                entries: vec![entry],
            },
            CurrentVehicle {
                id: "dodge_ram_2500".to_string(),
                index: 0,
                generation: 0,
            },
        )
    }

    #[test]
    fn drive_line_names_speed_heading_vehicle_and_file() {
        let state = DriveState {
            pos: Vec2::new(10.0, -20.0),
            heading: 0.0,
            speed: 100.0,
            ..Default::default()
        };
        let args = RendererArgs::default();
        let (catalog, current) = catalog_with_ram();
        let line = drive_text(
            &state,
            &WalkState::default(),
            false,
            &args,
            Some(&catalog),
            Some(&current),
        );
        assert!(line.contains("km/h"), "line: {line}");
        assert!(line.contains("hdg"), "line: {line}");
        assert!(line.contains("Dodge Ram 2500"), "line: {line}");
        assert!(
            line.contains("ram_2500_2025_stock_topdown.png"),
            "line: {line}"
        );
    }

    #[test]
    fn fallback_art_is_badged_in_the_readout() {
        let state = DriveState::default();
        let args = RendererArgs::default();
        let (mut catalog, current) = catalog_with_ram();
        catalog.entries[0].uses_fallback_art = true;
        let line = drive_text(
            &state,
            &WalkState::default(),
            false,
            &args,
            Some(&catalog),
            Some(&current),
        );
        assert!(line.contains("[ram art]"), "line: {line}");
    }

    #[test]
    fn heading_wraps_to_360() {
        // -90° must read as 270°, never as a negative bearing.
        let state = DriveState {
            heading: -std::f32::consts::FRAC_PI_2,
            ..Default::default()
        };
        let (catalog, current) = catalog_with_ram();
        let line = drive_text(
            &state,
            &WalkState::default(),
            false,
            &RendererArgs::default(),
            Some(&catalog),
            Some(&current),
        );
        assert!(line.contains("hdg 270°"), "line: {line}");
    }

    #[test]
    fn missing_catalog_never_panics() {
        let state = DriveState::default();
        let line = drive_text(
            &state,
            &WalkState::default(),
            false,
            &RendererArgs::default(),
            None,
            None,
        );
        assert!(line.contains("km/h"), "line: {line}");
    }

    #[test]
    fn on_foot_line_shows_gap_to_car() {
        // Walking readout names the pace, facing, and live car distance —
        // far car reads far, close car reads close.
        let car = DriveState {
            pos: Vec2::new(100.0, 0.0),
            ..Default::default()
        };
        let near = WalkState {
            pos: Vec2::ZERO,
            ..Default::default()
        };
        let line = drive_text(
            &car,
            &near,
            true,
            &RendererArgs::default(),
            None,
            None,
        );
        assert!(line.contains("100px away"), "line: {line}");
        assert!(line.contains("E to enter"), "line: {line}");
    }
}
