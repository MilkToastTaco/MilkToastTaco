//! `mtt_game3d` — Milk Toast Taco experimental 3D renderer.
//!
//! Experimental Bevy 3D game: rolling terrain, a walker, a time-driven
//! atmospheric sky, and a World Editor.
//!
//! Launched from the `mtt_launcher` ("Play (Experimental 3D)" button,
//! which spawns the `mtt_game3d` binary), or directly via
//! `cargo run -p mtt_game3d`. Use the window close button to quit.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.
//!
//! The window combines [`terrain`] (heightmap hills), [`player`] (a WASD
//! walker and follow camera), [`game_time`] (the shared calendar and clock),
//! [`sky`] (atmosphere and sunlight), and [`maps`] (authored worlds).
//! [`editor`] opens an in-game sculpt panel over the top of it all.

use avian3d::debug_render::PhysicsDebugPlugin;
use avian3d::prelude::PhysicsPlugins;
use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PrimaryWindow};
use bevy_egui::{EguiContexts, EguiPlugin, EguiPrimaryContextPass, egui};
use std::path::{Path, PathBuf};

use ambient_occlusion::AmbientOcclusionPlugin;
use command_console::{CommandConsolePlugin, CommandConsoleState};
use configuration::{ConfigurationMenu, ConfigurationPlugin, GameConfiguration};
use crosshair::CrosshairPlugin;
use depots::DepotsPlugin;
use dirt_particles::DirtParticlePlugin;
use drone::DronePlugin;
use editor::{EditorPlugin, EditorState};
use electrical::ElectricalPlugin;
use excavator::ExcavatorPlugin;
use finance_menu::{FinanceMenu, FinancePlugin};
use fire_tools::FireToolsPlugin;
use game_time::{GameDateTime, GameTime, GameTimePlugin};
use inventory::InventoryPlugin;
use jobs::{JobBoardMenu, JobPlugin};
use liquids::LiquidsPlugin;
use map_device::MapDevicePlugin;
use maps::MapsPlugin;
use multiplayer::{MultiplayerPlugin, MultiplayerSession};
use notifications::NotificationPlugin;
use ownership::OwnershipPlugin;
use player::PlayerPlugin;
use player_stats::PlayerStatsPlugin;
use police::PolicePlugin;
use radio::{RadioPlugin, WalkieTalkieState};
use save_system::SaveSystemPlugin;
use shop::{ShopMenu, ShopPlugin};
use sky::SkyPlugin;
use storage::StoragePlugin;
use surveying::{SurveyingController, SurveyingPlugin};
use temperature::TemperaturePlugin;
use terrain::TerrainPlugin;
use tool_placement::{PlacedToolAdjustment, ToolPlacementPlugin, ToolPlacementState};
use traffic::TrafficPlugin;
use trailer::TrailerPlugin;
use vehicle::VehiclePlugin;
use vehicle_definitions::VehicleDefinitionsPlugin;
use vehicle_menu::{VehicleMenu, VehicleMenuPlugin};
use wildlife::WildlifePlugin;
use wires::{WireModeState, WirePlugin};
use world_terrain::{WorldTerrainPlugin, WorldTerrainSettings};

// The terrain + player + map + editor systems live in their own modules
// (config + height sources + mesher / walker + follow cam / authored map
// folders / sculpt panel), not inline here — they are meant to grow
// (smooth voxels, vehicles, editor tools, ...) without touching this file.
mod ambient_occlusion;
mod benchmark;
pub mod command_console;
pub mod companies;
mod configuration;
mod crosshair;
mod depots;
mod dirt_particles;
mod drone;
pub mod editor;
mod electrical;
mod excavator;
mod finance_menu;
mod fire_tools;
mod fuel_bowser;
pub mod game_time;
mod gamepad_input;
mod generated_world;
pub mod inventory;
pub mod jobs;
pub mod liquids;
pub mod logging;
mod map_device;
pub mod maps;
pub mod multiplayer;
pub mod notifications;
pub mod ownership;
mod performance;
pub mod physics;
pub mod player;
pub mod player_stats;
mod police;
mod radio;
pub mod roads;
pub mod save_system;
pub mod shop;
pub mod sky;
mod storage;
pub mod surveying;
pub mod temperature;
pub mod terrain;
mod terrain_deformation;
mod theme;
pub mod time_of_day;
mod tire_tracks;
mod tool_placement;
mod traffic;
mod trailer;
mod trees;
pub mod vehicle;
pub mod vehicle_definitions;
mod vehicle_menu;
pub mod wallet;
mod wildlife;
mod wires;
pub mod world_chunks;
pub mod world_coords;
mod world_identity;
pub mod world_interaction;
mod world_roads;
pub mod world_terrain;

// Escape gives back the mouse first, then closes an open menu. It never quits.
#[derive(SystemParam)]
struct SurveyingEscape<'w> {
    controller: ResMut<'w, SurveyingController>,
    adjustment: ResMut<'w, PlacedToolAdjustment>,
    notifications: Option<ResMut<'w, crate::notifications::NotificationCenter>>,
    walkie_talkie: ResMut<'w, WalkieTalkieState>,
}

#[derive(SystemParam)]
struct CommandConsoleEscape<'w> {
    console: ResMut<'w, CommandConsoleState>,
    keyboard_blocked: ResMut<'w, player::UiKeyboardBlocked>,
    camera_mode: ResMut<'w, player::CameraMode>,
    depot_menu: Option<ResMut<'w, depots::DepotTerminalMenu>>,
    wire_state: Option<ResMut<'w, WireModeState>>,
}

#[allow(clippy::too_many_arguments)]
fn handle_escape(
    keys: Res<ButtonInput<KeyCode>>,
    mut drone_flight: Option<ResMut<drone::DroneFlightState>>,
    mut commands: Commands,
    mut editor: ResMut<EditorState>,
    mut finances: ResMut<FinanceMenu>,
    mut performance: ResMut<performance::PerformancePanel>,
    mut configuration: ResMut<ConfigurationMenu>,
    mut inventory: ResMut<inventory::InventoryMenu>,
    mut radial: ResMut<inventory::RadialMenu>,
    mut vehicles: ResMut<VehicleMenu>,
    mut job_board: ResMut<JobBoardMenu>,
    mut shop: ResMut<ShopMenu>,
    mut placement: ResMut<ToolPlacementState>,
    mut surveying_escape: SurveyingEscape,
    mut console_escape: CommandConsoleEscape,
    mut cursors: Query<&mut CursorOptions, With<PrimaryWindow>>,
) {
    if keys.just_pressed(KeyCode::Escape) {
        if drone_flight
            .as_deref_mut()
            .is_some_and(drone::DroneFlightState::consume_escape)
        {
            return;
        }
        if let Some(menu) = console_escape.depot_menu.as_deref_mut() {
            if menu.is_open() {
                menu.number = None;
                return;
            }
        }
        if let Some(state) = console_escape.wire_state.as_deref_mut() {
            if state.active {
                state.finish_requested = true;
                return;
            }
        }
        if surveying_escape.controller.open {
            surveying_escape.controller.close();
            tool_placement::finish_adjustment_with_notification(
                &mut surveying_escape.adjustment,
                surveying_escape.notifications.as_deref_mut(),
            );
            return;
        }
        if surveying_escape.adjustment.active {
            tool_placement::finish_adjustment_with_notification(
                &mut surveying_escape.adjustment,
                surveying_escape.notifications.as_deref_mut(),
            );
            return;
        }
        if placement.active {
            tool_placement::cancel_tool_placement(
                &mut commands,
                &mut placement,
                &mut console_escape.camera_mode,
            );
            if let Ok(mut cursor) = cursors.single_mut() {
                cursor.grab_mode = CursorGrabMode::None;
                cursor.visible = true;
            }
            return;
        }
        if surveying_escape.walkie_talkie.open {
            surveying_escape.walkie_talkie.open = false;
            return;
        }
        if console_escape.console.open {
            console_escape.console.close();
            console_escape.keyboard_blocked.0 = false;
            return;
        }
        if let Ok(mut cursor) = cursors.single_mut() {
            if cursor.grab_mode != CursorGrabMode::None {
                cursor.grab_mode = CursorGrabMode::None;
                cursor.visible = true;
                return;
            }
        }
        if editor.open {
            editor.open = false;
            editor.sculpting = false;
        } else if finances.open {
            finances.open = false;
        } else if performance.open {
            performance.open = false;
        } else if configuration.open {
            configuration.open = false;
        } else if inventory.open {
            inventory.open = false;
        } else if radial.open {
            radial.open = false;
        } else if vehicles.open {
            vehicles.open = false;
        } else if job_board.open {
            job_board.open = false;
        } else if shop.open {
            shop.open = false;
        }
    }
}

fn fps_label(fps: Option<f64>) -> String {
    match fps {
        Some(value) if value.is_finite() && value > 0.0 => format!("FPS: {value:.0}"),
        _ => "FPS: --".to_string(),
    }
}

fn time_widget_label(date_time: GameDateTime) -> String {
    format!(
        "Time: {:02}:{:02}:{:02}",
        date_time.hour, date_time.minute, date_time.second
    )
}

fn date_widget_label(date_time: GameDateTime) -> String {
    format!("Date: {}", date_time.date_label())
}

fn fps_overlay(
    mut contexts: EguiContexts,
    diagnostics: Res<DiagnosticsStore>,
    configuration: Res<GameConfiguration>,
    game_time: Res<GameTime>,
) {
    if !configuration.show_time && !configuration.show_date && !configuration.show_fps {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let fps = if configuration.show_fps {
        diagnostics
            .get(&FrameTimeDiagnosticsPlugin::FPS)
            .and_then(|diagnostic| diagnostic.smoothed())
    } else {
        None
    };
    let date_time = game_time.date_time();
    egui::Area::new("mtt_game3d_hud".into())
        .anchor(egui::Align2::RIGHT_TOP, [-12.0, 12.0])
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_black_alpha(170))
                .corner_radius(4)
                .inner_margin(egui::Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    if configuration.show_time {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(time_widget_label(date_time))
                                    .color(egui::Color32::WHITE),
                            )
                            .extend(),
                        );
                    }
                    if configuration.show_date {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(date_widget_label(date_time))
                                    .color(egui::Color32::WHITE),
                            )
                            .extend(),
                        );
                    }
                    if configuration.show_fps {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(fps_label(fps)).color(egui::Color32::WHITE),
                            )
                            .extend(),
                        );
                    }
                });
        });
}

// Bevy resolves relative asset directories from the executable, not the CWD.
fn resolve_assets_dir(cwd: &Path, exe_dir: &Path, manifest_dir: &Path) -> PathBuf {
    for start in [cwd, exe_dir] {
        for parent in start.ancestors() {
            let candidate = parent.join("assets");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }
    manifest_dir.parent().unwrap_or(manifest_dir).join("assets")
}

// Entry point shared by the binary: experimental 3D window with authored
// terrain, player, live atmosphere and time-of-day lighting, and the in-game
// editor. Blocking — `main` is the only caller.
pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    let log_path = logging::path();
    mtt_logging::install_panic_hook_at("Game3D", log_path.clone());
    logging::note("startup", "Experimental 3D game starting");
    let profile_id = match world_identity::profile_id_from_args(&args) {
        Ok(profile_id) => profile_id,
        Err(error) => {
            logging::error("world", &error);
            return;
        }
    };
    let player_name = match multiplayer::player_name_from_args(&args) {
        Ok(name) => name,
        Err(error) => {
            logging::error("multiplayer", &error);
            return;
        }
    };
    let join_address = match multiplayer::join_address_from_args(&args) {
        Ok(address) => address,
        Err(error) => {
            logging::error("multiplayer", &error);
            return;
        }
    };
    let world_id = match world_identity::world_id_from_args(&args) {
        Ok(world_id) => world_id,
        Err(error) => {
            logging::error("world", &error);
            return;
        }
    };
    if join_address.is_some() && world_id.is_some() {
        logging::error(
            "multiplayer",
            "Joined clients use the host's world; do not specify --world-id.",
        );
        return;
    }
    let world_identity = match (join_address.is_some(), world_id) {
        (true, _) => None,
        (false, Some(id)) => match world_identity::load_world(profile_id, &id) {
            Ok(identity) => Some(identity),
            Err(error) => {
                logging::error("world", &error);
                return;
            }
        },
        (false, None) => None,
    };
    let mut world_settings = match WorldTerrainSettings::from_args(&args) {
        Ok(settings) => settings,
        Err(error) => {
            logging::error(
                "world",
                &format!("Invalid world terrain arguments: {error}"),
            );
            return;
        }
    };
    if let Some(identity) = &world_identity {
        world_settings.enabled = true;
        world_settings.procedural = true;
        world_settings.world_dir = identity.directory.clone();
    }
    let mut client_world_dir = None;
    let multiplayer_session = if let Some(address) = join_address {
        let client = match mtt_multiplayer::LanClient::connect(address, &player_name) {
            Ok(client) => client,
            Err(error) => {
                logging::error("multiplayer", &error);
                return;
            }
        };
        let world_dir = match multiplayer::create_world_cache(&client.world_definition_xml) {
            Ok(directory) => directory,
            Err(error) => {
                logging::error("multiplayer", &error);
                return;
            }
        };
        world_settings.enabled = true;
        world_settings.procedural = true;
        world_settings.world_dir = world_dir.clone();
        client_world_dir = Some(world_dir);
        MultiplayerSession::joined(player_name, client)
    } else {
        MultiplayerSession::offline(player_name)
    };
    let client_mode = multiplayer_session.is_client();
    let active_theme = theme::load_active_theme();
    logging::note(
        "startup",
        &format!("Writing Markdown diagnostics to {}", log_path.display()),
    );
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let exe = std::env::current_exe().unwrap_or_else(|_| cwd.clone());
    let assets = resolve_assets_dir(
        &cwd,
        exe.parent().unwrap_or(&cwd),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    );
    let mut app = App::new();
    app.insert_resource(theme::ActiveTheme(active_theme))
        .insert_resource(world_settings)
        .insert_resource(multiplayer_session)
        .insert_resource(Time::<Fixed>::from_hz(120.0))
        .insert_resource(ClearColor(Color::BLACK))
        .add_plugins(
            DefaultPlugins
                .set(bevy::log::LogPlugin {
                    custom_layer: |_| {
                        Some(Box::new(mtt_logging::MarkdownLogLayer::at_path(
                            "Game3D",
                            logging::LOG_PATH,
                        )))
                    },
                    ..default()
                })
                // 3D assets live in the repository-level assets folder.
                .set(bevy::asset::AssetPlugin {
                    file_path: assets.to_string_lossy().into_owned(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Milk Toast Taco — Experimental 3D".to_string(),
                        ..default()
                    }),
                    ..default()
                }),
        );
    if let Some(identity) = world_identity {
        app.insert_resource(identity);
    }
    app.add_plugins(EguiPlugin::default())
        .add_systems(EguiPrimaryContextPass, theme::apply_active_theme)
        .add_plugins(PhysicsPlugins::default())
        .add_plugins(PhysicsDebugPlugin)
        .add_plugins(VehicleDefinitionsPlugin)
        // Maps first: it inserts MapDef + TerrainConfig + TerrainHeights in
        // build(), before terrain/player startup systems run.
        .add_plugins((
            MapsPlugin,
            ConfigurationPlugin,
            WorldTerrainPlugin,
            DepotsPlugin,
            TerrainPlugin,
            roads::RoadPlugin,
            PlayerPlugin,
            AmbientOcclusionPlugin,
            physics::TerrainPhysicsPlugin,
        ))
        .add_plugins((
            VehiclePlugin,
            TrailerPlugin,
            MultiplayerPlugin,
            TrafficPlugin,
            world_interaction::WorldInteractionPlugin,
            SaveSystemPlugin,
            GameTimePlugin,
            SkyPlugin,
            trees::ProceduralTreesPlugin,
            FrameTimeDiagnosticsPlugin::default(),
        ))
        .add_systems(EguiPrimaryContextPass, fps_overlay)
        .add_systems(Startup, log_game_ready);

    if client_mode {
        app.init_resource::<EditorState>()
            .init_resource::<inventory::InventoryMenu>()
            .init_resource::<inventory::RadialMenu>()
            .init_resource::<VehicleMenu>()
            .add_systems(Startup, inventory::load_item_catalog)
            .add_systems(Update, player::handle_client_escape);
    } else {
        app.add_plugins((
            tire_tracks::TireTrackPlugin,
            DirtParticlePlugin,
            terrain_deformation::TerrainDeformationPlugin,
            performance::PerformancePlugin,
            TemperaturePlugin,
            WildlifePlugin,
            PolicePlugin,
        ))
        .add_plugins((
            wallet::WalletPlugin,
            companies::CompanyPlugin,
            VehicleMenuPlugin,
            ExcavatorPlugin,
            FinancePlugin,
            OwnershipPlugin,
            InventoryPlugin,
            MapDevicePlugin,
            DronePlugin,
            PlayerStatsPlugin,
        ))
        .add_plugins((
            JobPlugin,
            ShopPlugin,
            ToolPlacementPlugin,
            StoragePlugin,
            SurveyingPlugin,
            RadioPlugin,
            FireToolsPlugin,
            ElectricalPlugin,
            WirePlugin,
        ))
        .add_plugins((EditorPlugin, NotificationPlugin, CommandConsolePlugin))
        .add_systems(Update, handle_escape);
    }

    app.add_plugins((
        LiquidsPlugin,
        fuel_bowser::FuelBowserPlugin,
        CrosshairPlugin,
    ));
    app.run();
    drop(app);
    if let Some(directory) = client_world_dir {
        if let Err(error) = std::fs::remove_dir_all(&directory) {
            logging::warning(
                "multiplayer",
                &format!(
                    "Could not remove temporary joined-world data at {}: {error}",
                    directory.display()
                ),
            );
        }
    }
}

fn log_game_ready() {
    logging::note("startup", "Game3D startup systems are ready");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fps_readout_handles_missing_and_invalid_measurements() {
        assert_eq!(fps_label(None), "FPS: --");
        assert_eq!(fps_label(Some(f64::NAN)), "FPS: --");
        assert_eq!(fps_label(Some(0.0)), "FPS: --");
        assert_eq!(fps_label(Some(59.6)), "FPS: 60");
    }

    #[test]
    fn hud_time_and_date_labels_use_game_calendar_values() {
        let date_time = GameDateTime {
            year: 3,
            month: 4,
            day: 5,
            hour: 6,
            minute: 7,
            second: 8,
        };
        assert_eq!(time_widget_label(date_time), "Time: 06:07:08");
        assert_eq!(date_widget_label(date_time), "Date: Year 3, Month 4, Day 5");
    }

    #[test]
    fn asset_resolver_finds_repo_from_external_executable() {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest.parent().unwrap();
        let missing = root.join("nonexistent-asset-test-location");
        assert_eq!(
            resolve_assets_dir(&missing, &missing, manifest),
            root.join("assets")
        );
        assert_eq!(
            resolve_assets_dir(manifest, &missing, manifest),
            root.join("assets")
        );
    }
}
