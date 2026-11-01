//! Minimal egui overlay on top of the Bevy 2D view (`overlay`).
//!
//! Floating MTT HUD:
//!
//! - A compact action tray, per-player digital speedometer cards, and a
//!   single shared hotbar surface that groups each player's slots.
//! - Vehicle switcher (`V`), inventory (`Tab`), multiplayer lobby (`M`),
//!   and HUD configuration (`C`) remain separate windows.
//! - No full-width bars — the freeroam world stays visible around the HUD.
//!   Runs in the [`EguiPrimaryContextPass`] schedule so it composites over
//!   the live 2D scene in the same window.

use crate::avatar::AvatarMode;
use crate::config::{ConfigMenuOpen, HudSettings};
use crate::drive::DriveState;
use crate::inventory::InventoryUiOpen;
use crate::map_editor::EditorMode;
use crate::players::{
    MultiplayerMenuOpen, Player, PlayerColor, PlayerId, PlayerInputSource, PlayersRoster,
};
use crate::police::{
    PoliceOfficer, PoliceOfficerMode, PoliceSettings, WantedLevel, MAX_WANTED_LEVEL,
};
use crate::status::PlayerStatus;
use crate::vehicles::{CurrentVehicle, PlayerVehicle, SwitchVehicle, VehicleCatalog};
use crate::walk::WalkState;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass, EguiTextureHandle};
use egui::CornerRadius;
use std::collections::HashMap;

const POLICE_SCANNER_ITEM_ID: i32 = 9001;
const GPS_DEVICE_ITEM_ID: i32 = 9002;
const DELIVERY_MINIMAP_RANGE: f32 = 2000.0;
const POLICE_RADAR_BEAM_HALF_WIDTH: f32 = 0.08;

#[derive(Clone, Copy)]
struct RadarBlip {
    offset: Vec2,
    age: f32,
    chasing: bool,
}

#[derive(Default)]
struct PoliceRadarState {
    sweep_angle: f32,
    sweep_seconds: f32,
    radar_range: f32,
    blips: HashMap<u32, RadarBlip>,
}

impl PoliceRadarState {
    fn update(
        &mut self,
        dt: f32,
        sweep_seconds: f32,
        radar_range: f32,
        center: Vec2,
        officers: &[(u32, Vec2, bool)],
    ) {
        let sweep_seconds = if sweep_seconds.is_finite() {
            sweep_seconds.clamp(1.0, 20.0)
        } else {
            crate::police::PoliceSettings::default().radar_sweep_seconds
        };
        self.sweep_seconds = sweep_seconds;
        let radar_range = if radar_range.is_finite() {
            radar_range.clamp(250.0, 5000.0)
        } else {
            crate::police::PoliceSettings::default().radar_range
        };
        self.radar_range = radar_range;
        if dt > 0.0 {
            self.sweep_angle = (self.sweep_angle
                + std::f32::consts::TAU * dt / sweep_seconds)
                .rem_euclid(std::f32::consts::TAU);
            self.blips.retain(|_, blip| {
                blip.age += dt;
                blip.age < sweep_seconds
            });
        }
        for (id, pos, chasing) in officers {
            let offset = *pos - center;
            if offset.length_squared() > radar_range.powi(2) {
                continue;
            }
            let difference = (offset.to_angle() - self.sweep_angle + std::f32::consts::PI)
                .rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            if difference.abs() <= POLICE_RADAR_BEAM_HALF_WIDTH {
                self.blips.insert(
                    *id,
                    RadarBlip {
                        offset,
                        age: 0.0,
                        chasing: *chasing,
                    },
                );
            }
        }
    }

    fn clear(&mut self) {
        self.blips.clear();
        self.sweep_angle = 0.0;
    }
}

// Whether the vehicle switcher window is open (`V` or the top-bar button).
// A resource (not a `Local`) so the action tray and vehicle switcher can
// share it. The overlay is split into systems to stay below Bevy's param cap.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VehicleMenuOpen(pub bool);

#[derive(Resource)]
struct WantedStarImage(Handle<Image>);

#[derive(Resource)]
struct UnconsciousMessageImage(Handle<Image>);

// Bevy plugin that owns the overlay (requires `EguiPlugin`, added in
// [`crate::run`] before this one — it provides the egui context).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct OverlayPlugin;

impl Plugin for OverlayPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VehicleMenuOpen>()
            .add_systems(Startup, setup_hud_images)
            .add_systems(Update, premultiply_unconscious_message_alpha)
            .add_systems(
                EguiPrimaryContextPass,
                (overlay_ui_system, vehicle_menu_system, nametag_system),
            );
    }
}

fn setup_hud_images(mut commands: Commands, asset_server: Res<AssetServer>) {
    commands.insert_resource(WantedStarImage(
        asset_server.load("2D/wanted_level_star1.png"),
    ));
    commands.insert_resource(UnconsciousMessageImage(
        asset_server.load(crate::medical::UNCONSCIOUS_MESSAGE_FILE),
    ));
}

fn premultiply_unconscious_message_alpha(
    mut events: MessageReader<AssetEvent<Image>>,
    mut images: ResMut<Assets<Image>>,
    message: Option<Res<UnconsciousMessageImage>>,
) {
    let Some(message) = message else {
        return;
    };
    for event in events.read() {
        let AssetEvent::LoadedWithDependencies { id } = event else {
            continue;
        };
        if *id != message.0.id() {
            continue;
        }
        let Some(mut image) = images.get_mut(*id) else {
            bevy::log::warn!("overlay: unconscious message image loaded without image data");
            continue;
        };
        for y in 0..image.height() {
            for x in 0..image.width() {
                let color = image
                    .get_color_at(x, y)
                    .expect("loaded unconscious image pixel should be readable");
                image
                    .set_color_at(x, y, premultiply_color_alpha(color))
                    .expect("existing unconscious image pixel should be writable");
            }
        }
    }
}

fn premultiply_color_alpha(color: Color) -> Color {
    let mut linear = color.to_linear();
    linear.red *= linear.alpha;
    linear.green *= linear.alpha;
    linear.blue *= linear.alpha;
    Color::LinearRgba(linear)
}

// The player bodies the HUD reads (one row per couch player).
type OverlayPlayers<'w, 's> = Query<
    'w,
    's,
    (
        &'static Player,
        &'static PlayerInputSource,
        &'static AvatarMode,
        &'static DriveState,
        &'static PlayerStatus,
        &'static PlayerColor,
        Option<&'static PlayerVehicle>,
        Option<&'static crate::downed::Downed>,
        Option<&'static WantedLevel>,
    ),
>;

#[derive(SystemParam)]
struct OverlayHudWorld<'w, 's> {
    map: Option<Res<'w, crate::surfaces::SurfaceMap>>,
    defs: Option<Res<'w, crate::surfaces::SurfaceDefs>>,
    police_settings: Option<Res<'w, PoliceSettings>>,
    delivery: Option<Res<'w, crate::delivery::DeliveryRuntime>>,
    unconscious_message: Option<Res<'w, UnconsciousMessageImage>>,
    officers: Query<'w, 's, &'static PoliceOfficer>,
    hotbars: Query<
        'w,
        's,
        (
            &'static Player,
            &'static crate::usable_items::PlayerHotbar,
        ),
    >,
    camera: Query<'w, 's, &'static Transform, With<Camera>>,
    time: Res<'w, Time>,
    radar: Local<'s, PoliceRadarState>,
}

// Compact floating HUD and navigation controls; one surface for the whole
// session regardless of the number of couch players.
#[allow(clippy::too_many_arguments)]
fn overlay_ui_system(
    players: OverlayPlayers,
    roster: Option<Res<PlayersRoster>>,
    catalog: Option<Res<VehicleCatalog>>,
    current: Option<Res<CurrentVehicle>>,
    settings: Res<HudSettings>,
    mut hud_world: OverlayHudWorld,
    wallet: Option<Res<crate::wallet::Wallet>>,
    wanted_star: Option<Res<WantedStarImage>>,
    mut config_open: ResMut<ConfigMenuOpen>,
    editor: Option<ResMut<EditorMode>>,
    inventory_open: Option<ResMut<InventoryUiOpen>>,
    mp_open: Option<ResMut<MultiplayerMenuOpen>>,
    menu_open: Option<ResMut<VehicleMenuOpen>>,
    diagnostics: Res<DiagnosticsStore>,
    mut exit: MessageWriter<AppExit>,
    mut contexts: EguiContexts,
) -> Result {
    let has_scanner = hotbars_contain_device(
        hud_world.hotbars.iter().map(|(_, bar)| bar),
        POLICE_SCANNER_ITEM_ID,
    );
    let radar_enabled = police_radar_enabled(hud_world.police_settings.as_deref(), has_scanner);
    let gps_destination = hud_world.delivery.as_ref().and_then(|delivery| {
        hud_world.hotbars.iter().find_map(|(player, bar)| {
            bar.hotbar
                .contains(GPS_DEVICE_ITEM_ID)
                .then(|| delivery.active_destination(player.id.0))
                .flatten()
                .map(|(name, position)| (name.to_owned(), position))
        })
    });
    if radar_enabled {
        if let Ok(camera) = hud_world.camera.single() {
            let officers: Vec<_> = hud_world
                .officers
                .iter()
                .map(|officer| {
                    (
                        officer.id,
                        officer.pos,
                        officer.mode == PoliceOfficerMode::Chase,
                    )
                })
                .collect();
            hud_world.radar.update(
                hud_world.time.delta_secs(),
                hud_world
                    .police_settings
                    .as_ref()
                    .map_or(
                        crate::police::PoliceSettings::default().radar_sweep_seconds,
                        |settings| settings.radar_sweep_seconds,
                    ),
                hud_world
                    .police_settings
                    .as_ref()
                    .map_or(crate::police::PoliceSettings::default().radar_range, |settings| {
                        settings.radar_range
                    }),
                camera.translation.truncate(),
                &officers,
            );
        } else {
            hud_world.radar.clear();
        }
    } else {
        hud_world.radar.clear();
    }
    let wanted_star_texture = wanted_star
        .as_ref()
        .map(|star| contexts.add_image(EguiTextureHandle::Strong(star.0.clone())));
    let unconscious_texture = hud_world
        .unconscious_message
        .as_ref()
        .map(|message| contexts.add_image(EguiTextureHandle::Strong(message.0.clone())));
    let ctx = contexts.ctx_mut()?;
    let viewport = ctx.viewport_rect();
    if let Some(texture) = unconscious_texture {
        let alpha = players
            .iter()
            .filter_map(|(_, _, _, _, _, _, _, downed, _)| downed)
            .map(|downed| {
                ((crate::downed::RESPAWN_SECONDS - downed.seconds_left()) / 0.65).clamp(0.0, 1.0)
            })
            .fold(0.0_f32, f32::max);
        if alpha > 0.0 {
            let width = viewport.width().min(545.0);
            let size = egui::vec2(width, width * (111.0 / 545.0));
            egui::Area::new("mtt_unconscious_message".into())
                .fixed_pos(viewport.center())
                .pivot(egui::Align2::CENTER_CENTER)
                .interactable(false)
                .show(ctx, |ui| {
                    ui.add(egui::Image::new((texture, size)).tint(
                        egui::Color32::from_white_alpha((alpha * 255.0).round() as u8),
                    ));
                });
        }
    }

    // The rig name in the tray: the keyboard player's own vehicle (each
    // player owns theirs — the label must not claim someone else's truck).
    let keyboard_player = roster.as_ref().and_then(|roster| roster.keyboard_holder());
    let current_name = players
        .iter()
        .find(|(player, .., vehicle)| {
            Some(player.id) == keyboard_player && vehicle.is_some()
        })
        .and_then(|(_, _, _, _, _, _, vehicle, _, _)| {
            vehicle.map(|vehicle| vehicle.id.clone())
        })
        .and_then(|id| catalog.as_ref()?.get(&id))
        .map(|e| e.name.clone())
        .or_else(|| {
            current
                .as_ref()
                .and_then(|c| catalog.as_ref()?.get(&c.id))
                .map(|e| e.name.clone())
        })
        .unwrap_or_else(|| "Ram 2500".to_string());
    let scale = settings.scale;
    // The World Editor's panel owns the left edge of the screen — the same
    // edge the player cards (speedometer + health) live on. Hide the cards
    // while editing so they stop overlapping the editor UI.
    let editor_open = editor.as_ref().is_some_and(|mode| mode.active);

    // Floating action tray, not a full-width session bar.
    egui::Area::new("mtt_hud_actions".into())
        .fixed_pos(egui::pos2(viewport.right() - 12.0, viewport.top() + 12.0))
        .pivot(egui::Align2::RIGHT_TOP)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(190))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same((8.0 * scale) as i8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.strong(
                            egui::RichText::new("MTT").color(egui::Color32::from_rgb(255, 190, 75)),
                        );
                        ui.label(
                            egui::RichText::new(fps_text(&diagnostics))
                                .small()
                                .weak()
                                .monospace(),
                        );
                        if ui.button("Config (C)").clicked() {
                            config_open.0 = !config_open.0;
                        }
                        if ui
                            .button(format!("Vehicles (V) · {current_name}"))
                            .clicked()
                        {
                            if let Some(mut open) = menu_open {
                                open.0 = !open.0;
                            }
                        }
                        if let Some(mut open) = inventory_open {
                            if ui.button("Inventory (Tab)").clicked() {
                                open.0 = !open.0;
                            }
                        }
                        if let Some(mut editor) = editor {
                            let label = if editor.active {
                                "Editor (P) ▾"
                            } else {
                                "Editor (P)"
                            };
                            if ui.button(label).clicked() {
                                editor.active = !editor.active;
                            }
                        }
                        if let Some(mut mp) = mp_open {
                            let count = roster.as_ref().map(|r| r.count()).unwrap_or(1);
                            if ui.button(format!("Players (M) · {count}")).clicked() {
                                mp.0 = !mp.0;
                            }
                        }
                        if ui.button("✕").on_hover_text("Close game").clicked() {
                            exit.write(AppExit::Success);
                        }
                    });
                });
        });

    // One speedometer card per active player, with no repeated status-bar
    // chrome. Independent speed readouts are useful on a shared screen.
    // (Hidden while the World Editor is open — see `editor_open` above.)
    if (settings.show_speedometer || settings.show_health) && !editor_open {
        let mut rows: Vec<_> = players
            .iter()
            .map(
                |(player, source, avatar, car, status, color, _vehicle, downed, wanted)| {
                    (
                        player.id,
                        *source,
                        avatar.on_foot(),
                        car.speed_kmh().abs(),
                        car.heading,
                        status.health,
                        color.0.to_srgba(),
                        // What the tyres are standing on (only while driving —
                        // on foot the surface does not matter).
                        hud_world
                            .map
                            .as_ref()
                            .zip(hud_world.defs.as_ref())
                            .map(|(map, defs)| {
                                if avatar.on_foot() {
                                    String::new()
                                } else {
                                    defs.name_of(map.index_at(car.pos)).to_string()
                                }
                            })
                            .unwrap_or_default(),
                        // The player's wallet balance.
                        wallet
                            .as_ref()
                            .map(|wallet| crate::wallet::format_money(wallet.balance(player.id)))
                            .unwrap_or_default(),
                        // The down state (with the respawn countdown).
                        downed.copied(),
                        wanted.map(|wanted| wanted.0.min(MAX_WANTED_LEVEL)),
                    )
                },
            )
            .collect();
        rows.sort_by_key(|row| row.0 .0);
        egui::Area::new("mtt_hud_players".into())
            .fixed_pos(viewport.left_top() + egui::vec2(12.0, 70.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(175))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same((10.0 * scale) as i8))
                    .show(ui, |ui| {
                        for (
                            id,
                            source,
                            on_foot,
                            kmh,
                            heading,
                            health,
                            tint,
                            surface,
                            money,
                            downed,
                            wanted,
                        ) in rows
                        {
                            ui.horizontal(|ui| {
                                let player_color = egui::Color32::from_rgb(
                                    (tint.red * 255.0) as u8,
                                    (tint.green * 255.0) as u8,
                                    (tint.blue * 255.0) as u8,
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "P{} {}",
                                        id.index() + 1,
                                        input_chip(&source)
                                    ))
                                    .strong()
                                    .color(player_color),
                                );
                                if let Some(wanted) = wanted {
                                    if wanted > 0 {
                                        if let Some(texture) = wanted_star_texture {
                                            ui.add(egui::Image::new((
                                                texture,
                                                egui::vec2(16.0 * scale, 16.0 * scale),
                                            )));
                                        }
                                    }
                                    ui.label(
                                        egui::RichText::new(format!("{wanted}/{MAX_WANTED_LEVEL}"))
                                            .small()
                                            .strong()
                                            .color(if wanted > 0 {
                                                egui::Color32::from_rgb(255, 205, 65)
                                            } else {
                                                egui::Color32::GRAY
                                            }),
                                    );
                                }
                                if settings.show_speedometer && !on_foot {
                                    let speed = settings.speed_unit.from_kmh(kmh);
                                    ui.label(
                                        egui::RichText::new(format!("{speed:03.0}"))
                                            .size(36.0 * scale)
                                            .strong()
                                            .monospace()
                                            .color(egui::Color32::WHITE),
                                    );
                                    ui.label(
                                        egui::RichText::new(settings.speed_unit.label())
                                            .small()
                                            .weak(),
                                    );
                                } else if on_foot {
                                    ui.label(
                                        egui::RichText::new("ON FOOT").small().weak().strong(),
                                    );
                                }
                                if settings.show_health {
                                    ui.label(
                                        egui::RichText::new(format!("♥ {:.0}", health.max(0.0)))
                                            .small()
                                            .color(egui::Color32::from_rgb(255, 105, 120)),
                                    );
                                }
                                // A player who is down says so (with the
                                // respawn countdown + the hospital fee).
                                if let Some(downed) = downed {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "DOWN {:.0}s{}",
                                            downed.seconds_left(),
                                            if downed.fee > 0.0 {
                                                format!(
                                                    " · fee {}",
                                                    crate::wallet::format_money(downed.fee)
                                                )
                                            } else {
                                                String::new()
                                            }
                                        ))
                                        .small()
                                        .strong()
                                        .color(egui::Color32::from_rgb(255, 90, 90)),
                                    );
                                }
                            });
                            ui.label(
                                egui::RichText::new(format!(
                                    "HDG {:03.0}° · {}{}",
                                    heading.to_degrees().rem_euclid(360.0),
                                    if on_foot { "walking" } else { "driving" },
                                    // The surface the tyres are on (why the
                                    // truck handles differently on gravel).
                                    if surface.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" · on {surface}")
                                    }
                                ))
                                .small()
                                .weak()
                                .monospace(),
                            );
                            // The wallet balance (delivery earnings).
                            if !money.is_empty() {
                                ui.label(
                                    egui::RichText::new(money)
                                        .small()
                                        .strong()
                                        .color(egui::Color32::from_rgb(120, 230, 140)),
                                );
                            }
                        }
                    });
            });
    }

    if radar_enabled {
        egui::Area::new("mtt_police_radar".into())
            .fixed_pos(viewport.right_bottom() - egui::vec2(14.0, 14.0))
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .show(ctx, |ui| police_radar_widget(ui, &hud_world.radar, scale));
    }

    if let Some((destination_name, destination)) = gps_destination {
        let camera_position = hud_world
            .camera
            .single()
            .map(|camera| camera.translation.truncate())
            .unwrap_or(Vec2::ZERO);
        egui::Area::new("mtt_delivery_minimap".into())
            .fixed_pos(viewport.right_bottom() - egui::vec2(14.0, 146.0))
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new(format!("GPS · {destination_name}"))
                        .small()
                        .strong(),
                );
                delivery_minimap_widget(ui, camera_position, destination, scale);
            });
    }

    if settings.show_controls {
        egui::Area::new("mtt_hud_controls".into())
            .fixed_pos(viewport.left_bottom() + egui::vec2(12.0, -12.0))
            .pivot(egui::Align2::LEFT_BOTTOM)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_black_alpha(150))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(
                                "WASD drive/walk · E enter/exit · C config · V vehicles · Tab inventory",
                            )
                            .small()
                            .weak(),
                        );
                    });
            });
    }

    Ok(())
}

fn police_radar_enabled(settings: Option<&PoliceSettings>, has_scanner: bool) -> bool {
    has_scanner && settings.is_some_and(|settings| settings.show_radar)
}

fn hotbars_contain_device<'a>(
    mut hotbars: impl Iterator<Item = &'a crate::usable_items::PlayerHotbar>,
    item_id: i32,
) -> bool {
    hotbars.any(|bar| bar.hotbar.contains(item_id))
}

fn police_radar_widget(ui: &mut egui::Ui, state: &PoliceRadarState, scale: f32) {
    let diameter = 120.0 * scale;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(diameter, diameter), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = diameter * 0.5 - 4.0 * scale;
    painter.circle_filled(center, radius, egui::Color32::from_black_alpha(225));
    painter.circle_stroke(
        center,
        radius,
        egui::Stroke::new(1.5 * scale, egui::Color32::from_rgb(95, 145, 105)),
    );
    for fraction in [0.35, 0.7] {
        painter.circle_stroke(
            center,
            radius * fraction,
            egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
        );
    }
    painter.line_segment(
        [center, center + egui::vec2(0.0, -radius)],
        egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
    );
    painter.line_segment(
        [center, center + egui::vec2(radius, 0.0)],
        egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
    );
    let sweep_end = center + egui::vec2(state.sweep_angle.cos(), -state.sweep_angle.sin()) * radius;
    painter.line_segment(
        [center, sweep_end],
        egui::Stroke::new(2.0 * scale, egui::Color32::from_rgb(90, 255, 125)),
    );
    for blip in state.blips.values() {
        let fade = (1.0 - blip.age / state.sweep_seconds.max(1.0)).clamp(0.0, 1.0);
        let alpha = (fade * 255.0) as u8;
        let offset =
            egui::vec2(blip.offset.x, -blip.offset.y) * (radius / state.radar_range.max(1.0));
        let color = if blip.chasing {
            egui::Color32::from_rgba_unmultiplied(255, 75, 75, alpha)
        } else {
            egui::Color32::from_rgba_unmultiplied(75, 255, 110, alpha)
        };
        painter.circle_filled(
            center + offset,
            3.0 * scale,
            color,
        );
    }
    painter.text(
        rect.center_top() + egui::vec2(0.0, 5.0 * scale),
        egui::Align2::CENTER_TOP,
        "POLICE",
        egui::FontId::proportional(9.0 * scale),
        egui::Color32::from_rgb(145, 205, 155),
    );
    painter.text(
        rect.center_bottom() - egui::vec2(0.0, 5.0 * scale),
        egui::Align2::CENTER_BOTTOM,
        format!("{:.0}m", state.radar_range),
        egui::FontId::proportional(8.0 * scale),
        egui::Color32::from_gray(170),
    );
}

fn delivery_minimap_widget(ui: &mut egui::Ui, player: Vec2, destination: Vec2, scale: f32) {
    let diameter = 112.0 * scale;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(diameter, diameter), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let center = rect.center();
    let radius = diameter * 0.5 - 5.0 * scale;
    let color = egui::Color32::from_rgb(255, 170, 45);
    painter.circle_filled(center, radius, egui::Color32::from_black_alpha(225));
    painter.circle_stroke(center, radius, egui::Stroke::new(1.5 * scale, color));
    painter.circle_stroke(
        center,
        radius * 0.5,
        egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
    );
    painter.line_segment(
        [center + egui::vec2(-radius, 0.0), center + egui::vec2(radius, 0.0)],
        egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
    );
    painter.line_segment(
        [center + egui::vec2(0.0, -radius), center + egui::vec2(0.0, radius)],
        egui::Stroke::new(0.7 * scale, egui::Color32::from_gray(65)),
    );

    let offset = destination - player;
    let marker_offset = delivery_marker_offset(offset, radius - 7.0 * scale);
    let marker = center + marker_offset;
    painter.line_segment(
        [center, marker],
        egui::Stroke::new(1.5 * scale, color),
    );
    painter.circle_filled(center, 3.0 * scale, egui::Color32::from_rgb(100, 220, 130));
    painter.circle_filled(marker, 4.0 * scale, color);
    painter.circle_stroke(
        marker,
        6.0 * scale,
        egui::Stroke::new(1.0 * scale, egui::Color32::WHITE),
    );
    ui.small(format!("Distance · {:.0} map units", offset.length()));
}

fn delivery_marker_offset(offset: Vec2, radius: f32) -> egui::Vec2 {
    let direction = egui::vec2(offset.x, -offset.y);
    let distance = direction.length();
    if distance > 0.0 {
        direction / distance * (distance / DELIVERY_MINIMAP_RANGE).min(1.0) * radius
    } else {
        egui::Vec2::ZERO
    }
}

// Vehicle switcher window (`V` or the top-bar button): scrollable roster
// with per-vehicle feel + art state. Own system so the overlay stays under
// Bevy's 16-param system cap.
//
// The menu acts for ONE player — the keyboard holder (the only one who
// can open it with a key), else the first live player. Their own truck
// changes; nobody else's does.
fn vehicle_menu_system(
    keys: Res<ButtonInput<KeyCode>>,
    catalog: Option<Res<VehicleCatalog>>,
    roster: Option<Res<PlayersRoster>>,
    players: Query<(&Player, Option<&PlayerVehicle>)>,
    mut menu_open: ResMut<VehicleMenuOpen>,
    mut switch: MessageWriter<SwitchVehicle>,
    mut contexts: EguiContexts,
) -> Result {
    if keys.just_pressed(KeyCode::KeyV) {
        menu_open.0 = !menu_open.0;
    }
    if !menu_open.0 {
        return Ok(());
    }
    let ctx = contexts.ctx_mut()?;
    let catalog_len = catalog.as_ref().map(|c| c.len()).unwrap_or(0);
    // Who does the menu drive for?
    let ids: Vec<PlayerId> = players.iter().map(|(player, _)| player.id).collect();
    let target = roster
        .as_ref()
        .and_then(|roster| roster.keyboard_holder())
        .filter(|id| ids.contains(id))
        .or_else(|| ids.first().copied());
    // The rig that player currently drives (their own, not the world's).
    let current_id: Option<String> = target
        .and_then(|id| {
            players
                .iter()
                .find(|(player, _)| player.id == id)
                .and_then(|(_, vehicle)| vehicle.map(|vehicle| vehicle.id.clone()))
        });
    let mut close = false;
    let mut want: Option<String> = None;
    egui::Window::new(format!("Vehicles ({catalog_len}) — V to close"))
        .id("mtt_vehicle_menu".into())
        .default_size([620.0, 900.0])
        .max_size([760.0, 900.0])
        .resizable(true)
        .show(ctx, |ui| {
            ui.small("WASD/arrows drive · switching keeps position, zeroes speed.");
            if let Some(target) = target {
                ui.small(format!("Driving rig for P{}.", target.index() + 1));
            }
            ui.separator();
            match (catalog.as_ref(), current_id.as_ref()) {
                (Some(catalog), Some(current)) => {
                    egui::ScrollArea::vertical()
                        .id_salt("mtt_vehicle_roster")
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for entry in &catalog.entries {
                                let is_current = entry.id == *current;
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            ui.strong(&entry.name);
                                            if is_current {
                                                ui.label(
                                                    egui::RichText::new("● current").small().color(
                                                        egui::Color32::from_rgb(120, 220, 130),
                                                    ),
                                                );
                                            }
                                            if entry.uses_fallback_art {
                                                ui.label(
                                                    egui::RichText::new("ram art").small().weak(),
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
                                                ui.add_enabled(false, egui::Button::new("Driving"));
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
        // Only the target player's rig changes.
        if let Some(owner) = target {
            switch.write(SwitchVehicle::new(owner, id));
        }
    }
    if close {
        menu_open.0 = false;
    }
    Ok(())
}

// Floating nametags: one per live player, projected just above their active
// avatar (roof while driving, head on foot). Screen-space egui Areas — egui
// owns a font, so no asset is needed. Own system (param cap, see above).
// Skipped when the camera/window is missing (headless) or a tag lands
// off-screen.
fn nametag_system(
    players: Query<(
        &Player,
        &PlayerInputSource,
        &AvatarMode,
        &DriveState,
        &WalkState,
        &PlayerColor,
        &PlayerStatus,
    )>,
    cameras: Query<(&Camera, &GlobalTransform)>,
    mut contexts: EguiContexts,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    let Ok((camera, cam_xform)) = cameras.single() else {
        return Ok(());
    };
    let view = ctx.viewport_rect();
    for (p, source, avatar, car, feet, tint, status) in &players {
        let (base, lift) = if avatar.on_foot() {
            (feet.pos, 62.0)
        } else {
            (car.pos, 95.0)
        };
        let world = Vec3::new(base.x, base.y + lift, 0.0);
        // NOTE: `world_to_viewport` already returns logical (egui-point)
        // coordinates — do NOT divide by the window scale factor again
        // (that shrank every tag toward the top-left, worse with zoom).
        let Ok(point) = camera
            .world_to_viewport(cam_xform, world)
            .map(|px| egui::Pos2::new(px.x, px.y))
        else {
            continue;
        };
        if !view.contains(point) {
            continue;
        }
        let c = tint.0.to_srgba();
        let color = egui::Color32::from_rgb(
            (c.red * 255.0) as u8,
            (c.green * 255.0) as u8,
            (c.blue * 255.0) as u8,
        );
        // Health fraction for the bar (0..1).
        let hp_frac = status.fraction();
        // Center-bottom pivot: the tag hangs centered over the avatar no
        // matter how wide the label is (no width wobble between Pn chips).
        egui::Area::new(format!("mtt_nametag_{}", p.id.0).into())
            .fixed_pos(point)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "P{} {}",
                            p.id.index() + 1,
                            input_chip(source)
                        ))
                        .strong()
                        .color(color),
                    );
                    // Red health bar under the name.
                    let bar_width = 60.0;
                    let bar_height = 6.0;
                    let (rect, _) = ui.allocate_exact_size(
                        egui::Vec2::new(bar_width, bar_height),
                        egui::Sense::hover(),
                    );
                    let painter = ui.painter();
                    let rounding = CornerRadius::same(2);
                    // Background (dark).
                    painter.rect_filled(rect, rounding, egui::Color32::from_rgb(60, 20, 20));
                    // Foreground (red, scaled by health).
                    if hp_frac > 0.0 {
                        let fill_width = bar_width * hp_frac;
                        let fill_rect = egui::Rect::from_min_size(
                            rect.min,
                            egui::Vec2::new(fill_width, bar_height),
                        );
                        painter.rect_filled(
                            fill_rect,
                            rounding,
                            egui::Color32::from_rgb(220, 50, 50),
                        );
                    }
                    // Border.
                    painter.rect_stroke(
                        rect,
                        rounding,
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 30, 30)),
                        egui::StrokeKind::Outside,
                    );
                });
            });
    }
    Ok(())
}

// Controller chip shared by HUD player cards + floating nametags.
fn input_chip(source: &PlayerInputSource) -> &'static str {
    match source {
        PlayerInputSource::Keyboard => "⌨",
        PlayerInputSource::Gamepad(n) => {
            if *n == 0 {
                "①"
            } else if *n == 1 {
                "②"
            } else if *n == 2 {
                "③"
            } else {
                "④"
            }
        }
    }
}

// Human FPS readout for the action tray ("—" until diagnostics warm up).
//
// FIXED WIDTH on purpose: the readout sits inside the action tray, so a
// readout that grew a character ("99 fps" -> "100 fps") widened the tray
// and the whole bar visibly resized ~15 times a second. The number is
// padded to a fixed three-column field so the tray never changes width.
fn fps_text(diagnostics: &DiagnosticsStore) -> String {
    let fps = diagnostics
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|fps| fps.smoothed());
    fps_label(fps)
}

// The FPS label itself, split out so the width rule is unit-testable
// without a live diagnostics store.
fn fps_label(fps: Option<f64>) -> String {
    let value = match fps {
        Some(fps) if fps.is_finite() => format!("{fps:3.0}"),
        _ => "  —".to_string(),
    };
    format!("{value} fps")
}

#[cfg(test)]
mod overlay_tests {
    use super::*;

    #[test]
    fn egui_image_alpha_is_premultiplied_before_rendering() {
        let transparent_white =
            premultiply_color_alpha(Color::srgba(1.0, 1.0, 1.0, 0.0)).to_linear();
        assert_eq!(transparent_white.alpha, 0.0);
        assert_eq!(transparent_white.red, 0.0);
        assert_eq!(transparent_white.green, 0.0);
        assert_eq!(transparent_white.blue, 0.0);

        let half_alpha = premultiply_color_alpha(Color::srgba(1.0, 0.0, 0.0, 0.5)).to_linear();
        assert!((half_alpha.red - 0.5).abs() < 1e-6);
        assert_eq!(half_alpha.alpha, 0.5);
    }

    #[test]
    fn fps_label_keeps_a_constant_width() {
        // The action tray resizes with its content, so a readout that
        // changed width (99 -> 100) made the whole bar jitter.
        let widths: Vec<usize> = [None, Some(9.0), Some(59.0), Some(99.0), Some(100.0), Some(999.0)]
            .iter()
            .map(|fps| fps_label(*fps).chars().count())
            .collect();
        assert!(
            widths.windows(2).all(|pair| pair[0] == pair[1]),
            "FPS label width changed: {widths:?}"
        );
    }

    #[test]
    fn fps_label_falls_back_when_diagnostics_are_cold() {
        assert!(fps_label(None).contains("—"));
        assert!(fps_label(Some(f64::NAN)).contains("—"));
        assert!(fps_label(Some(60.0)).contains("60"));
    }

    #[test]
    fn radar_detects_nearby_officers_when_the_sweep_passes() {
        let mut radar = PoliceRadarState::default();
        radar.update(
            1.25,
            5.0,
            1200.0,
            Vec2::ZERO,
            &[(7, Vec2::new(0.0, 500.0), false)],
        );
        assert_eq!(radar.blips.len(), 1);
        assert_eq!(radar.blips[&7].age, 0.0);

        radar.update(
            0.0,
            5.0,
            1200.0,
            Vec2::ZERO,
            &[(8, Vec2::new(0.0, 1500.0), false)],
        );
        assert_eq!(radar.blips.len(), 1, "off-range officers are not detected");
    }

    #[test]
    fn radar_blips_fade_out_and_expire_before_the_next_sweep() {
        let mut radar = PoliceRadarState::default();
        radar.update(
            1.25,
            5.0,
            1200.0,
            Vec2::ZERO,
            &[(7, Vec2::new(0.0, 500.0), false)],
        );
        radar.update(4.9, 5.0, 1200.0, Vec2::ZERO, &[]);
        assert!(radar.blips[&7].age >= 4.9);
        radar.update(0.2, 5.0, 1200.0, Vec2::ZERO, &[]);
        assert!(radar.blips.is_empty());
    }

    #[test]
    fn radar_sweep_speed_changes_rotation_rate() {
        let mut fast = PoliceRadarState::default();
        let mut slow = PoliceRadarState::default();
        fast.update(1.0, 2.0, 1200.0, Vec2::ZERO, &[]);
        slow.update(1.0, 10.0, 1200.0, Vec2::ZERO, &[]);
        assert!((fast.sweep_angle - std::f32::consts::PI).abs() < 1e-6);
        assert!((slow.sweep_angle - std::f32::consts::TAU / 10.0).abs() < 1e-6);
    }

    #[test]
    fn radar_uses_configured_detection_range_and_chase_state() {
        let mut radar = PoliceRadarState::default();
        radar.update(
            1.25,
            5.0,
            600.0,
            Vec2::ZERO,
            &[
                (7, Vec2::new(0.0, 500.0), true),
                (8, Vec2::new(0.0, 900.0), false),
            ],
        );
        assert_eq!(radar.radar_range, 600.0);
        assert_eq!(radar.blips.len(), 1);
        assert!(radar.blips[&7].chasing);

        radar.update(0.0, 5.0, 700.0, Vec2::ZERO, &[]);
        assert_eq!(radar.radar_range, 700.0);
    }

    #[test]
    fn police_radar_requires_the_setting_and_a_hotbar_scanner() {
        let settings = PoliceSettings::default();
        assert!(!police_radar_enabled(Some(&settings), false));
        assert!(police_radar_enabled(Some(&settings), true));

        let mut disabled = settings;
        disabled.show_radar = false;
        assert!(!police_radar_enabled(Some(&disabled), true));
    }

    #[test]
    fn police_scanner_may_be_in_any_players_hotbar_slot() {
        use crate::item_system::item_hotbar::Hotbar;

        let empty = crate::usable_items::PlayerHotbar {
            hotbar: Hotbar::empty(),
        };
        let equipped = crate::usable_items::PlayerHotbar {
            hotbar: Hotbar::with_starter(POLICE_SCANNER_ITEM_ID),
        };
        let gps = crate::usable_items::PlayerHotbar {
            hotbar: Hotbar::with_starter(GPS_DEVICE_ITEM_ID),
        };
        assert!(!hotbars_contain_device(
            [&empty].into_iter(),
            POLICE_SCANNER_ITEM_ID
        ));
        assert!(hotbars_contain_device(
            [&empty, &equipped].into_iter(),
            POLICE_SCANNER_ITEM_ID
        ));
        assert!(hotbars_contain_device(
            [&empty, &gps].into_iter(),
            GPS_DEVICE_ITEM_ID
        ));
    }

    #[test]
    fn delivery_minimap_clamps_distant_destinations_to_the_edge() {
        let radius = 40.0;
        let near = delivery_marker_offset(Vec2::new(0.0, 1000.0), radius);
        let far = delivery_marker_offset(Vec2::new(0.0, 5000.0), radius);
        assert!((near.length() - radius * 0.5).abs() < 1e-5);
        assert!((far.length() - radius).abs() < 1e-5);
        assert_eq!(
            delivery_marker_offset(Vec2::ZERO, radius),
            egui::Vec2::ZERO
        );
    }
}
