//! Saved session settings and the F3 configuration menu.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use avian3d::debug_render::{DebugRender, PhysicsGizmos};
use avian3d::prelude::Collider;
use bevy::gizmos::config::GizmoConfigStore;
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};

use crate::world_chunks::MAX_NEIGHBORHOOD_RADIUS;

pub(crate) const AUTO_SAVE_INTERVAL_MIN_SECONDS: u32 = 15;
pub(crate) const AUTO_SAVE_INTERVAL_MAX_SECONDS: u32 = 600;
pub(crate) const TREE_VIEW_DISTANCE_MIN_M: u32 = 50;
pub(crate) const TREE_VIEW_DISTANCE_MAX_M: u32 = 2_000;
pub(crate) const TREE_MODEL_DISTANCE_MIN_M: u32 = 50;
pub(crate) const AI_TRAFFIC_COUNT_MIN: u32 = 1;
pub(crate) const AI_TRAFFIC_COUNT_MAX: u32 = 15;
pub(crate) const AI_VEHICLE_RENDER_DISTANCE_MIN_M: u32 = 100;
pub(crate) const AI_VEHICLE_RENDER_DISTANCE_MAX_M: u32 = 2_000;
pub(crate) const AMBIENT_OCCLUSION_THICKNESS_MIN: f32 = 0.0625;
pub(crate) const AMBIENT_OCCLUSION_THICKNESS_MAX: f32 = 4.0;
pub(crate) const FOG_STRENGTH_MAX_PERCENT: u32 = 100;
pub(crate) const NAME_TAG_DISTANCE_MIN_M: u32 = 10;
pub(crate) const NAME_TAG_DISTANCE_MAX_M: u32 = 2_000;
pub(crate) const MAX_WILDLIFE_COUNT: u32 = 50;

#[derive(Debug, Resource, Clone, Copy, PartialEq)]
pub(crate) struct GameConfiguration {
    pub(crate) terrain_deformation_enabled: bool,
    pub(crate) tire_tracks_enabled: bool,
    pub(crate) dirt_particles_enabled: bool,
    pub(crate) collision_debug_rendering_enabled: bool,
    pub(crate) collision_debug_rendering_vehicles_enabled: bool,
    pub(crate) ambient_occlusion_enabled: bool,
    pub(crate) ambient_occlusion_quality: AmbientOcclusionQuality,
    pub(crate) ambient_occlusion_thickness: f32,
    pub(crate) fps_limit: u32,
    pub(crate) show_time: bool,
    pub(crate) show_date: bool,
    pub(crate) show_fps: bool,
    pub(crate) show_altitude: bool,
    pub(crate) auto_save_enabled: bool,
    pub(crate) auto_save_interval_seconds: u32,
    pub(crate) auto_save_notifications_enabled: bool,
    pub(crate) camera_change_notifications_enabled: bool,
    pub(crate) multiplayer_host_notifications_enabled: bool,
    pub(crate) multiplayer_name_tags_enabled: bool,
    pub(crate) multiplayer_name_tags_distance_enabled: bool,
    pub(crate) multiplayer_name_tags_distance_m: u32,
    pub(crate) multiplayer_show_name_tags: bool,
    pub(crate) map_device_show_other_players: bool,
    pub(crate) notification_duration_seconds: u32,
    pub(crate) radio_message_duration_seconds: u32,
    pub(crate) wanted_level: u32,
    pub(crate) render_distance: u32,
    pub(crate) ai_traffic_enabled: bool,
    pub(crate) ai_traffic_count: u32,
    pub(crate) ai_vehicle_render_distance_m: u32,
    pub(crate) tree_view_distance_m: u32,
    pub(crate) tree_billboards_enabled: bool,
    pub(crate) tree_model_distance_m: u32,
    pub(crate) bushes_enabled: bool,
    pub(crate) fog_enabled: bool,
    pub(crate) fog_strength_percent: u32,
    pub(crate) kangaroos_enabled: bool,
    pub(crate) max_wildlife_count: u32,
    pub(crate) tree_scale_variation: bool,
    pub(crate) tree_collisions_enabled: bool,
    pub(crate) tree_culling_enabled: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AmbientOcclusionQuality {
    Low,
    #[default]
    Medium,
    High,
    Ultra,
}

impl AmbientOcclusionQuality {
    fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::Ultra => "Ultra",
        }
    }

    fn from_xml(value: Option<&str>, default: Self) -> Self {
        match value {
            None => default,
            Some("low") => Self::Low,
            Some("medium") => Self::Medium,
            Some("high") => Self::High,
            Some("ultra") => Self::Ultra,
            Some(value) => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid ambient_occlusion_quality={value:?}; using the default."),
                );
                default
            }
        }
    }

    fn xml_value(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::Ultra => "ultra",
        }
    }
}

impl GameConfiguration {
    fn load() -> Self {
        let path = match configuration_path() {
            Ok(path) => path,
            Err(error) => {
                crate::logging::warning("configuration", &error);
                return Self::default();
            }
        };
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                crate::logging::warning(
                    "configuration",
                    &format!("Could not read {}: {error}", path.display()),
                );
                return Self::default();
            }
        };
        match configuration_from_xml(&contents) {
            Ok(configuration) => configuration,
            Err(error) => {
                crate::logging::warning(
                    "configuration",
                    &format!("Could not parse {}: {error}", path.display()),
                );
                Self::default()
            }
        }
    }
}

impl Default for GameConfiguration {
    fn default() -> Self {
        Self {
            terrain_deformation_enabled: true,
            tire_tracks_enabled: true,
            dirt_particles_enabled: true,
            collision_debug_rendering_enabled: false,
            collision_debug_rendering_vehicles_enabled: false,
            ambient_occlusion_enabled: true,
            ambient_occlusion_quality: AmbientOcclusionQuality::default(),
            ambient_occlusion_thickness: 0.25,
            fps_limit: 60,
            show_time: true,
            show_date: true,
            show_fps: true,
            show_altitude: false,
            auto_save_enabled: true,
            auto_save_interval_seconds: 60,
            auto_save_notifications_enabled: true,
            camera_change_notifications_enabled: true,
            multiplayer_host_notifications_enabled: true,
            multiplayer_name_tags_enabled: true,
            multiplayer_name_tags_distance_enabled: false,
            multiplayer_name_tags_distance_m: 100,
            multiplayer_show_name_tags: true,
            map_device_show_other_players: true,
            notification_duration_seconds: 5,
            radio_message_duration_seconds: 3,
            wanted_level: 0,
            render_distance: 1,
            ai_traffic_enabled: true,
            ai_traffic_count: 5,
            ai_vehicle_render_distance_m: 600,
            tree_view_distance_m: 300,
            tree_billboards_enabled: false,
            tree_model_distance_m: 150,
            bushes_enabled: true,
            fog_enabled: true,
            fog_strength_percent: 50,
            kangaroos_enabled: false,
            max_wildlife_count: 8,
            tree_scale_variation: true,
            tree_collisions_enabled: true,
            tree_culling_enabled: true,
        }
    }
}

#[derive(Resource)]
struct ConfigurationSaveState {
    last_observed: GameConfiguration,
    last_saved: GameConfiguration,
    changed_at: Option<Instant>,
    retry_at: Option<Instant>,
}

impl ConfigurationSaveState {
    fn new(configuration: GameConfiguration) -> Self {
        Self {
            last_observed: configuration,
            last_saved: configuration,
            changed_at: None,
            retry_at: None,
        }
    }
}

const SAVE_DEBOUNCE: Duration = Duration::from_millis(500);
const SAVE_RETRY: Duration = Duration::from_secs(5);

#[derive(Default)]
struct FrameLimiterClock {
    fps_limit: Option<u32>,
    next_frame: Option<Instant>,
}

#[derive(Resource, Default)]
pub(crate) struct ConfigurationMenu {
    pub(crate) open: bool,
    category: ConfigurationCategory,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ConfigurationCategory {
    #[default]
    Terrain,
    Performance,
    Traffic,
    World,
    Multiplayer,
    Hud,
    Notifications,
    Police,
    Developer,
}

pub(crate) struct ConfigurationPlugin;

impl Plugin for ConfigurationPlugin {
    fn build(&self, app: &mut App) {
        let configuration = GameConfiguration::load();
        app.insert_resource(ConfigurationSaveState::new(configuration))
            .insert_resource(configuration)
            .init_resource::<ConfigurationMenu>()
            .init_resource::<crate::multiplayer::MultiplayerSession>()
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_configuration_menu, configuration_menu).chain(),
            )
            .add_systems(Update, apply_collision_debug_rendering)
            .add_systems(Last, (apply_frame_limit, persist_configuration).chain());
    }
}

fn collision_debug_modes(configuration: &GameConfiguration) -> (bool, bool) {
    let all_collisions = configuration.collision_debug_rendering_enabled;
    let vehicles_only = configuration.collision_debug_rendering_vehicles_enabled && !all_collisions;
    (all_collisions, vehicles_only)
}

/// Marks a vehicle whose collider debug component was added by this setting.
#[derive(Component)]
struct VehicleCollisionDebug;

type VehicleColliderFilter = (
    With<Collider>,
    Or<(
        With<crate::vehicle::Vehicle>,
        With<crate::excavator::Excavator>,
    )>,
);
type VehicleColliderQuery<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static DebugRender>,
        Has<VehicleCollisionDebug>,
    ),
    VehicleColliderFilter,
>;

/// Uses global collider gizmos or vehicle-only overrides without including terrain.
fn apply_collision_debug_rendering(
    configuration: Res<GameConfiguration>,
    mut gizmos: ResMut<GizmoConfigStore>,
    mut commands: Commands,
    vehicle_colliders: VehicleColliderQuery,
    mut last_modes: Local<Option<(bool, bool)>>,
) {
    let (all_collisions, vehicles_only) = collision_debug_modes(&configuration);
    if *last_modes != Some((all_collisions, vehicles_only)) {
        let (gizmo_config, physics_gizmos) = gizmos.config_mut::<PhysicsGizmos>();
        gizmo_config.enabled = all_collisions || vehicles_only;
        *physics_gizmos = PhysicsGizmos::none();
        if all_collisions {
            physics_gizmos.collider_color = Some(Color::srgb(1.0, 0.5, 0.0));
        }
        *last_modes = Some((all_collisions, vehicles_only));
    }

    for (entity, render, has_vehicle_debug) in &vehicle_colliders {
        if vehicles_only && render.is_none() && !has_vehicle_debug {
            commands.entity(entity).insert((
                VehicleCollisionDebug,
                DebugRender::collider(Color::srgb(1.0, 0.5, 0.0)),
            ));
        } else if !vehicles_only && has_vehicle_debug {
            commands
                .entity(entity)
                .remove::<VehicleCollisionDebug>()
                .remove::<DebugRender>();
        }
    }
}

fn toggle_configuration_menu(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut menu: ResMut<ConfigurationMenu>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(true);
    if configuration_toggle_requested(&keys, typing) {
        menu.open = !menu.open;
    }
}

fn configuration_toggle_requested(keys: &ButtonInput<KeyCode>, typing: bool) -> bool {
    !typing && keys.just_pressed(KeyCode::F3)
}

#[allow(clippy::too_many_arguments)]
fn configuration_menu(
    mut contexts: EguiContexts,
    mut menu: ResMut<ConfigurationMenu>,
    mut config: ResMut<GameConfiguration>,
    mut notifications: Option<ResMut<crate::notifications::NotificationCenter>>,
    mut save_menu: ResMut<crate::save_system::SaveGameMenu>,
    world_settings: Option<Res<crate::world_terrain::WorldTerrainSettings>>,
    world_identity: Option<Res<crate::world_identity::WorldIdentity>>,
    generated_world: Option<Res<crate::generated_world::ActiveGeneratedWorld>>,
    world_reset: Option<ResMut<crate::world_terrain::WorldResetControl>>,
    mut multiplayer: ResMut<crate::multiplayer::MultiplayerSession>,
    mut app_exit: MessageWriter<AppExit>,
) {
    if !menu.open {
        if let Some(mut reset) = world_reset {
            reset.confirmation_open = false;
        }
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    let mut is_open = menu.open;
    let mut category = menu.category;
    let can_regenerate_world = world_reset.is_some()
        && world_settings
            .as_ref()
            .is_some_and(|settings| settings.enabled && settings.procedural)
        && !multiplayer.is_client();
    let mut confirmation_open = world_reset
        .as_ref()
        .is_some_and(|reset| reset.confirmation_open);
    let mut reset_requested = false;
    let mut host_requested = false;
    let mut stop_host_requested = false;
    let mut disconnect_requested = false;
    egui::Window::new("Configuration (F3)")
        .id("mtt_game3d_configuration".into())
        .default_pos([24.0, 60.0])
        .default_width(510.0)
        .open(&mut is_open)
        .show(ctx, |ui| {
            ui.label("Configuration options are saved for future sessions.");
            ui.separator();
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_min_width(110.0);
                    if ui
                        .selectable_label(
                            category == ConfigurationCategory::Performance,
                            "Performance",
                        )
                        .clicked()
                    {
                        category = ConfigurationCategory::Performance;
                    }
                    if ui
                        .selectable_label(category == ConfigurationCategory::Traffic, "Traffic")
                        .clicked()
                    {
                        category = ConfigurationCategory::Traffic;
                    }
                    if ui
                        .selectable_label(category == ConfigurationCategory::Terrain, "Terrain")
                        .clicked()
                    {
                        category = ConfigurationCategory::Terrain;
                    }
                    if ui
                        .selectable_label(category == ConfigurationCategory::World, "World")
                        .clicked()
                    {
                        category = ConfigurationCategory::World;
                    }
                    if ui
                        .selectable_label(
                            category == ConfigurationCategory::Multiplayer,
                            "Multiplayer",
                        )
                        .clicked()
                    {
                        category = ConfigurationCategory::Multiplayer;
                    }
                    if ui
                        .selectable_label(category == ConfigurationCategory::Hud, "HUD")
                        .clicked()
                    {
                        category = ConfigurationCategory::Hud;
                    }
                    if ui
                        .selectable_label(
                            category == ConfigurationCategory::Notifications,
                            "Notifications",
                        )
                        .clicked()
                    {
                        category = ConfigurationCategory::Notifications;
                    }
                    if ui
                        .selectable_label(category == ConfigurationCategory::Police, "Police")
                        .clicked()
                    {
                        category = ConfigurationCategory::Police;
                    }
                    if ui
                        .selectable_label(
                            category == ConfigurationCategory::Developer,
                            "Developer",
                        )
                        .clicked()
                    {
                        category = ConfigurationCategory::Developer;
                    }
                });
                ui.separator();
                ui.vertical(|ui| match category {
                    ConfigurationCategory::Terrain => {
                        ui.heading("Terrain");
                        ui.checkbox(
                            &mut config.terrain_deformation_enabled,
                            "Enable Terrain Deformation while driving",
                        );
                        ui.checkbox(&mut config.tire_tracks_enabled, "Enable tire tracks");
                        ui.checkbox(&mut config.dirt_particles_enabled, "Enable dirt particles");
                        ui.separator();
                        ui.heading("Expandable World");
                        if ui
                            .add_enabled(
                                can_regenerate_world,
                                egui::Button::new("Regenerate world..."),
                            )
                            .clicked()
                        {
                            confirmation_open = true;
                        }
                        if can_regenerate_world {
                            ui.weak("Create a new world with a different terrain seed.");
                        } else {
                            ui.weak("World regeneration is available in the expandable world.");
                        }
                    }
                    ConfigurationCategory::Performance => {
                        egui::ScrollArea::vertical()
                            .max_height(560.0)
                            .show(ui, |ui| {
                                ui.heading("Ambient Occlusion");
                                ui.checkbox(
                                    &mut config.ambient_occlusion_enabled,
                                    "Enable Ambient Occlusion",
                                );
                                ui.add_enabled_ui(config.ambient_occlusion_enabled, |ui| {
                                    egui::ComboBox::from_label("Quality")
                                        .selected_text(config.ambient_occlusion_quality.label())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut config.ambient_occlusion_quality,
                                                AmbientOcclusionQuality::Low,
                                                "Low",
                                            );
                                            ui.selectable_value(
                                                &mut config.ambient_occlusion_quality,
                                                AmbientOcclusionQuality::Medium,
                                                "Medium",
                                            );
                                            ui.selectable_value(
                                                &mut config.ambient_occlusion_quality,
                                                AmbientOcclusionQuality::High,
                                                "High",
                                            );
                                            ui.selectable_value(
                                                &mut config.ambient_occlusion_quality,
                                                AmbientOcclusionQuality::Ultra,
                                                "Ultra",
                                            );
                                        });
                                    ui.add(
                                        egui::Slider::new(
                                            &mut config.ambient_occlusion_thickness,
                                            AMBIENT_OCCLUSION_THICKNESS_MIN
                                                ..=AMBIENT_OCCLUSION_THICKNESS_MAX,
                                        )
                                        .logarithmic(true)
                                        .text("Occlusion thickness"),
                                    );
                                    ui.weak(
                                        "Higher thickness makes nearby geometry occlude more light; very high values can add dark halos.",
                                    );
                                });
                                ui.weak(
                                    "Ambient occlusion adds contact shading. Higher quality uses more GPU time.",
                                );
                                ui.separator();
                                ui.heading("Performance");
                                ui.add(
                                    egui::Slider::new(&mut config.fps_limit, 1..=100)
                                        .text("FPS limit")
                                        .integer(),
                                );
                                ui.weak("Limits the game to this frame rate.");
                                ui.add(
                                    egui::Slider::new(
                                        &mut config.render_distance,
                                        1..=MAX_NEIGHBORHOOD_RADIUS,
                                    )
                                    .text("Chunk view distance (chunks)")
                                    .integer(),
                                );
                                ui.weak(
                                    "Loads this many 1 km chunks in each direction (up to 31 x 31); higher settings use more memory and take longer to load.",
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut config.tree_view_distance_m,
                                        TREE_VIEW_DISTANCE_MIN_M..=TREE_VIEW_DISTANCE_MAX_M,
                                    )
                                    .text("Tree view distance (m)")
                                    .integer()
                                    .step_by(10.0),
                                );
                                ui.weak(
                                    "Trees and bushes disappear beyond this distance. Higher distances keep more vegetation models loaded and may affect performance.",
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut config.ai_vehicle_render_distance_m,
                                        AI_VEHICLE_RENDER_DISTANCE_MIN_M
                                            ..=AI_VEHICLE_RENDER_DISTANCE_MAX_M,
                                    )
                                    .text("AI Vehicle render distance (m)")
                                    .integer()
                                    .step_by(50.0),
                                );
                                ui.weak(
                                    "AI traffic is removed when it is farther from every player than this distance.",
                                );
                                ui.checkbox(
                                    &mut config.tree_billboards_enabled,
                                    "Enable Tree Billboards",
                                );
                                let max_tree_model_distance_m = config.tree_view_distance_m;
                                config.tree_model_distance_m = config
                                    .tree_model_distance_m
                                    .clamp(TREE_MODEL_DISTANCE_MIN_M, max_tree_model_distance_m);
                                ui.add(
                                    egui::Slider::new(
                                        &mut config.tree_model_distance_m,
                                        TREE_MODEL_DISTANCE_MIN_M..=max_tree_model_distance_m,
                                    )
                                    .text("3D tree model range (m)")
                                    .integer()
                                    .step_by(10.0),
                                );
                                ui.weak(
                                    "Beyond this range, tree models are replaced with player-facing billboards up to the tree view distance.",
                                );
                                ui.checkbox(&mut config.bushes_enabled, "Enable Bushes");
                                ui.checkbox(
                                    &mut config.tree_scale_variation,
                                    "Vary tree sizes (±5%)",
                                );
                                ui.checkbox(
                                    &mut config.tree_collisions_enabled,
                                    "Tree branch collisions",
                                );
                                ui.checkbox(&mut config.tree_culling_enabled, "Enable tree culling");
                                ui.weak("Trees outside the camera view are not rendered.");
                                if world_settings
                                    .as_ref()
                                    .is_some_and(|settings| settings.radius_override)
                                {
                                    ui.weak(
                                        "The command-line world radius overrides this setting for this session.",
                                    );
                                }
                            });
                    }
                    ConfigurationCategory::Traffic => {
                        ui.heading("Traffic");
                        if multiplayer.is_client() {
                            ui.weak("Traffic population is controlled by the host.");
                        } else {
                            ui.checkbox(&mut config.ai_traffic_enabled, "Enable AI Traffic");
                            ui.add_enabled_ui(config.ai_traffic_enabled, |ui| {
                                ui.add(
                                    egui::Slider::new(
                                        &mut config.ai_traffic_count,
                                        AI_TRAFFIC_COUNT_MIN..=AI_TRAFFIC_COUNT_MAX,
                                    )
                                    .text("AI traffic vehicles")
                                    .integer(),
                                );
                            });
                            ui.weak(
                                "Vehicles use the generated roads and keep to the left-hand side of the road.",
                            );
                        }
                    }
                    ConfigurationCategory::World => {
                        ui.heading("Automatic saves");
                        ui.checkbox(&mut config.auto_save_enabled, "Enable periodic auto-saves");
                        ui.add_enabled_ui(config.auto_save_enabled, |ui| {
                            ui.add(
                                egui::Slider::new(
                                    &mut config.auto_save_interval_seconds,
                                    AUTO_SAVE_INTERVAL_MIN_SECONDS
                                        ..=AUTO_SAVE_INTERVAL_MAX_SECONDS,
                                )
                                .text("Auto-save interval (seconds)")
                                .integer()
                                .step_by(15.0),
                            );
                        });
                        ui.weak(
                            "Manual saves and saves on exit or when returning to the Launcher are unaffected.",
                        );
                        ui.separator();
                        if multiplayer.is_client() {
                            ui.separator();
                            ui.label("The host owns this world's save. This client does not save world data locally.");
                        } else {
                            save_menu.draw(ui, world_identity.as_deref());
                        }
                    }
                    ConfigurationCategory::Multiplayer => {
                        ui.heading("LAN Multiplayer");
                        ui.label(format!("Player name: {}", multiplayer.player_name));
                        ui.weak("Your player name comes from the Launcher profile you selected.");
                        ui.separator();
                        if !multiplayer.is_client() {
                            ui.checkbox(
                                &mut config.multiplayer_host_notifications_enabled,
                                "Enable Multiplayer Host Notifications?",
                            );
                            ui.checkbox(
                                &mut config.multiplayer_name_tags_enabled,
                                "Enable Name Tags Server Wide?",
                            );
                            ui.checkbox(
                                &mut config.multiplayer_name_tags_distance_enabled,
                                "Enable Distance Based Player Name Tags?",
                            );
                            ui.add_enabled_ui(
                                config.multiplayer_name_tags_distance_enabled,
                                |ui| {
                                    ui.add(
                                        egui::Slider::new(
                                            &mut config.multiplayer_name_tags_distance_m,
                                            NAME_TAG_DISTANCE_MIN_M..=NAME_TAG_DISTANCE_MAX_M,
                                        )
                                        .text("Name Tag Distance")
                                        .suffix(" m")
                                        .integer(),
                                    );
                                },
                            );
                            ui.weak(
                                "These settings apply to everyone in a session you host.",
                            );
                        } else {
                            ui.checkbox(
                                &mut config.multiplayer_show_name_tags,
                                "Show Nametags?",
                            );
                            ui.weak(
                                "This only changes which name tags you see; other players can still see yours.",
                            );
                        }
                        if !multiplayer.is_client() {
                            ui.separator();
                        }
                        match multiplayer.mode {
                            crate::multiplayer::SessionMode::Offline => {
                                ui.heading("Host Options");
                                ui.label("Host the world that is already open.");
                                ui.weak(&multiplayer.status);
                                ui.add(
                                    egui::TextEdit::singleline(&mut multiplayer.game_name)
                                        .hint_text("Game name")
                                        .desired_width(260.0),
                                );
                                ui.add(
                                    egui::Slider::new(
                                        &mut multiplayer.max_players,
                                        crate::multiplayer::MIN_PLAYERS
                                            ..=crate::multiplayer::MAX_PLAYERS,
                                    )
                                    .text("Max players (including host)")
                                    .integer(),
                                );
                                let can_host = world_settings.as_ref().is_some_and(|settings| {
                                    settings.enabled && settings.procedural
                                }) && generated_world
                                    .as_ref()
                                    .is_some_and(|world| world.0.is_some());
                                if ui
                                    .add_enabled(can_host, egui::Button::new("Host This World on LAN"))
                                    .clicked()
                                {
                                    host_requested = true;
                                }
                                if !can_host {
                                    ui.weak("LAN hosting currently requires an expandable world.");
                                }
                                ui.weak("The host's computer is authoritative. On-foot movement, the world clock, fog, and player name tags are shared; other gameplay actions and terrain edits are not synchronized yet.");
                                if let Some(error) = &multiplayer.error {
                                    ui.colored_label(ui.visuals().error_fg_color, error);
                                }
                            }
                            crate::multiplayer::SessionMode::Hosting => {
                                ui.heading(&multiplayer.game_name);
                                ui.label(&multiplayer.status);
                                ui.label("The host's world is the source of truth and is saved with the host's world.");
                                ui.weak("On-foot movement, the world clock, fog, and player name tags are shared. Other gameplay actions and terrain edits are not synchronized yet.");
                                ui.add_space(6.0);
                                ui.label(format!(
                                    "Players: {} / {}",
                                    multiplayer.players().count(),
                                    multiplayer.max_players
                                ));
                                for player in multiplayer.players() {
                                    let role = if player.host { "Host" } else { "Player" };
                                    ui.label(format!("{role}: {}", player.name));
                                }
                                if ui.button("Stop Hosting").clicked() {
                                    stop_host_requested = true;
                                }
                                if let Some(error) = &multiplayer.error {
                                    ui.colored_label(ui.visuals().error_fg_color, error);
                                }
                            }
                            crate::multiplayer::SessionMode::Joined => {
                                ui.heading(&multiplayer.game_name);
                                ui.label(format!("World: {}", multiplayer.world_name));
                                ui.label(&multiplayer.status);
                                ui.weak("The host owns the world save and controls shared name-tag settings. Most gameplay actions and terrain edits are not synchronized yet.");
                                ui.add_space(6.0);
                                for player in multiplayer.players() {
                                    let role = if player.host { "Host" } else { "Player" };
                                    ui.label(format!("{role}: {}", player.name));
                                }
                                if ui.button("Disconnect and Return to Launcher").clicked() {
                                    disconnect_requested = true;
                                }
                                if let Some(error) = &multiplayer.error {
                                    ui.colored_label(ui.visuals().error_fg_color, error);
                                }
                            }
                        }
                    }
                    ConfigurationCategory::Hud => {
                        ui.heading("HUD");
                        ui.checkbox(&mut config.show_time, "Show Time widget");
                        ui.checkbox(&mut config.show_date, "Show Date widget");
                        ui.checkbox(&mut config.show_fps, "Show FPS widget");
                        ui.checkbox(&mut config.show_altitude, "Show altitude reading");
                    }
                    ConfigurationCategory::Notifications => {
                        ui.heading("Notifications");
                        ui.checkbox(
                            &mut config.auto_save_notifications_enabled,
                            "Show auto-save notifications",
                        );
                        ui.checkbox(
                            &mut config.camera_change_notifications_enabled,
                            "Show camera change notifications",
                        );
                        ui.add(
                            egui::Slider::new(&mut config.notification_duration_seconds, 1..=15)
                                .text("Display time (seconds)")
                                .integer(),
                        );
                        ui.weak("Notifications fade out before they disappear.");
                        ui.add(
                            egui::Slider::new(&mut config.radio_message_duration_seconds, 1..=15)
                                .text("Walkie Talkie message time (seconds)")
                                .integer(),
                        );
                        ui.weak("Recent radio chat fades out after this long.");
                    }
                    ConfigurationCategory::Police => {
                        ui.heading("Police");
                        ui.add(
                            egui::Slider::new(&mut config.wanted_level, 0..=10)
                                .text("Wanted level")
                                .integer(),
                        );
                        ui.weak(
                            "Higher wanted levels bring more officers. Nearby officers can arrest you.",
                        );
                    }
                    ConfigurationCategory::Developer => {
                        ui.heading("Developer");
                        ui.checkbox(
                            &mut config.collision_debug_rendering_enabled,
                            "Enable collision debug rendering",
                        );
                        ui.checkbox(
                            &mut config.collision_debug_rendering_vehicles_enabled,
                            "Enable collision debug rendering for vehicles",
                        );
                        ui.weak(
                            "Vehicle-only rendering excludes terrain and other objects. The all-collisions option takes precedence when both are enabled.",
                        );
                    }
                });
            });
        });
    if is_open && confirmation_open {
        let mut confirmation_is_open = true;
        let mut confirm_reset = false;
        let mut cancel_reset = false;
        egui::Window::new("Regenerate expandable world?")
            .id("mtt_game3d_world_reset_confirmation".into())
            .collapsible(false)
            .resizable(false)
            .open(&mut confirmation_is_open)
            .show(ctx, |ui| {
                ui.label("This creates a new terrain seed and removes saved terrain and objects for this world.");
                ui.label("Your player and career saves will be kept.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Regenerate world").clicked() {
                        confirm_reset = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel_reset = true;
                    }
                });
            });
        if confirm_reset {
            reset_requested = true;
            confirmation_is_open = false;
        }
        if cancel_reset {
            confirmation_is_open = false;
        }
        confirmation_open = confirmation_is_open;
    } else {
        confirmation_open = false;
    }
    menu.open = is_open;
    menu.category = category;
    if host_requested {
        let world_name = world_identity
            .as_ref()
            .map(|identity| identity.display_name.as_str())
            .unwrap_or("Expandable World");
        let world_xml = generated_world
            .as_ref()
            .and_then(|world| world.0.as_ref())
            .map(crate::generated_world::GeneratedWorld::to_xml);
        match world_xml {
            Some(world_xml) => {
                if let Err(error) = multiplayer.start_host(world_name, &world_xml) {
                    crate::multiplayer::notify_host_notification(
                        &config,
                        notifications.as_deref_mut(),
                        crate::notifications::NotificationLevel::Error,
                        format!("Could not start hosting: {error}"),
                    );
                    multiplayer.error = Some(error);
                }
            }
            None => {
                let error = "The current world cannot be shared.".to_string();
                crate::multiplayer::notify_host_notification(
                    &config,
                    notifications.as_deref_mut(),
                    crate::notifications::NotificationLevel::Error,
                    error.clone(),
                );
                multiplayer.error = Some(error);
            }
        }
    }
    if stop_host_requested {
        multiplayer.request_stop_hosting();
    }
    if disconnect_requested {
        multiplayer.request_disconnect();
        app_exit.write(AppExit::Success);
    }
    if let Some(mut reset) = world_reset {
        reset.confirmation_open = confirmation_open;
        if reset_requested {
            reset.requested = true;
        }
    }
}

fn persist_configuration(
    configuration: Res<GameConfiguration>,
    mut save_state: ResMut<ConfigurationSaveState>,
) {
    let now = Instant::now();
    if *configuration != save_state.last_observed {
        save_state.last_observed = *configuration;
        save_state.changed_at = Some(now);
        save_state.retry_at = None;
    }
    if *configuration == save_state.last_saved {
        save_state.changed_at = None;
        save_state.retry_at = None;
        return;
    }
    let Some(changed_at) = save_state.changed_at else {
        return;
    };
    if now.duration_since(changed_at) < SAVE_DEBOUNCE
        || save_state.retry_at.is_some_and(|retry_at| now < retry_at)
    {
        return;
    }
    match save_configuration(&configuration) {
        Ok(()) => {
            save_state.last_saved = *configuration;
            save_state.changed_at = None;
            save_state.retry_at = None;
        }
        Err(error) => {
            crate::logging::error("configuration", &error);
            save_state.retry_at = now.checked_add(SAVE_RETRY);
        }
    }
}

fn configuration_path() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|home| PathBuf::from(home).join("AppData").join("Roaming"))
    });

    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

    root.map(|path| path.join("MilkToastTaco").join("game3d_settings.xml"))
        .ok_or_else(|| "No user configuration directory is available.".to_string())
}

fn save_configuration(configuration: &GameConfiguration) -> Result<(), String> {
    let path = configuration_path()?;
    let parent = path
        .parent()
        .ok_or_else(|| "Game3D configuration path has no parent directory.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    fs::write(&path, configuration_to_xml(configuration))
        .map_err(|error| format!("Could not save {}: {error}", path.display()))
}

fn configuration_from_xml(xml: &str) -> Result<GameConfiguration, String> {
    let document = roxmltree::Document::parse(xml).map_err(|error| error.to_string())?;
    let root = document.root_element();
    if !root.has_tag_name("game3d_settings") {
        return Err("unexpected root element".to_string());
    }
    let defaults = GameConfiguration::default();
    let ambient_occlusion_thickness = match root.attribute("ambient_occlusion_thickness") {
        None => defaults.ambient_occlusion_thickness,
        Some(raw) => match raw.parse::<f32>().ok().filter(|value| {
            value.is_finite()
                && (AMBIENT_OCCLUSION_THICKNESS_MIN..=AMBIENT_OCCLUSION_THICKNESS_MAX)
                    .contains(value)
        }) {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid ambient_occlusion_thickness={raw:?}; using the default."),
                );
                defaults.ambient_occlusion_thickness
            }
        },
    };
    let fps_limit = match root.attribute("fps_limit") {
        None => defaults.fps_limit,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=100).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid fps_limit={raw:?}; using the default."),
                );
                defaults.fps_limit
            }
        },
    };
    let notification_duration_seconds = match root.attribute("notification_duration_seconds") {
        None => defaults.notification_duration_seconds,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=15).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid notification_duration_seconds={raw:?}; using the default."),
                );
                defaults.notification_duration_seconds
            }
        },
    };
    let auto_save_interval_seconds = match root.attribute("auto_save_interval_seconds") {
        None => defaults.auto_save_interval_seconds,
        Some(raw) => match raw.parse::<u32>().ok().filter(|value| {
            (AUTO_SAVE_INTERVAL_MIN_SECONDS..=AUTO_SAVE_INTERVAL_MAX_SECONDS).contains(value)
        }) {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid auto_save_interval_seconds={raw:?}; using the default."),
                );
                defaults.auto_save_interval_seconds
            }
        },
    };
    let radio_message_duration_seconds = match root.attribute("radio_message_duration_seconds") {
        None => defaults.radio_message_duration_seconds,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=15).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid radio_message_duration_seconds={raw:?}; using the default."),
                );
                defaults.radio_message_duration_seconds
            }
        },
    };
    let wanted_level = match root.attribute("wanted_level") {
        None => defaults.wanted_level,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (0..=10).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid wanted_level={raw:?}; using the default."),
                );
                defaults.wanted_level
            }
        },
    };
    let render_distance = match root.attribute("render_distance") {
        None => defaults.render_distance,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (1..=MAX_NEIGHBORHOOD_RADIUS).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid render_distance={raw:?}; using the default."),
                );
                defaults.render_distance
            }
        },
    };
    let ai_traffic_count = match root.attribute("ai_traffic_count") {
        None => defaults.ai_traffic_count,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (AI_TRAFFIC_COUNT_MIN..=AI_TRAFFIC_COUNT_MAX).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid ai_traffic_count={raw:?}; using the default."),
                );
                defaults.ai_traffic_count
            }
        },
    };
    let ai_vehicle_render_distance_m = match root.attribute("ai_vehicle_render_distance_m") {
        None => defaults.ai_vehicle_render_distance_m,
        Some(raw) => match raw.parse::<u32>().ok().filter(|value| {
            (AI_VEHICLE_RENDER_DISTANCE_MIN_M..=AI_VEHICLE_RENDER_DISTANCE_MAX_M).contains(value)
        }) {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid ai_vehicle_render_distance_m={raw:?}; using the default."),
                );
                defaults.ai_vehicle_render_distance_m
            }
        },
    };
    let tree_view_distance_m =
        match root.attribute("tree_view_distance_m") {
            None => defaults.tree_view_distance_m,
            Some(raw) => match raw.parse::<u32>().ok().filter(|value| {
                (TREE_VIEW_DISTANCE_MIN_M..=TREE_VIEW_DISTANCE_MAX_M).contains(value)
            }) {
                Some(value) => value,
                None => {
                    crate::logging::warning(
                        "configuration",
                        &format!("Invalid tree_view_distance_m={raw:?}; using the default."),
                    );
                    defaults.tree_view_distance_m
                }
            },
        };
    let tree_model_distance_m = match root.attribute("tree_model_distance_m") {
        None => defaults
            .tree_model_distance_m
            .clamp(TREE_MODEL_DISTANCE_MIN_M, tree_view_distance_m),
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (TREE_MODEL_DISTANCE_MIN_M..=tree_view_distance_m).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid tree_model_distance_m={raw:?}; using the default."),
                );
                defaults
                    .tree_model_distance_m
                    .clamp(TREE_MODEL_DISTANCE_MIN_M, tree_view_distance_m)
            }
        },
    };
    let fog_strength_percent = match root.attribute("fog_strength_percent") {
        None => defaults.fog_strength_percent,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| *value <= FOG_STRENGTH_MAX_PERCENT)
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid fog_strength_percent={raw:?}; using the default."),
                );
                defaults.fog_strength_percent
            }
        },
    };
    let multiplayer_name_tags_distance_m = match root.attribute("multiplayer_name_tags_distance_m")
    {
        None => defaults.multiplayer_name_tags_distance_m,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| (NAME_TAG_DISTANCE_MIN_M..=NAME_TAG_DISTANCE_MAX_M).contains(value))
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!(
                        "Invalid multiplayer_name_tags_distance_m={raw:?}; using the default."
                    ),
                );
                defaults.multiplayer_name_tags_distance_m
            }
        },
    };
    let max_wildlife_count = match root.attribute("max_wildlife_count") {
        None => defaults.max_wildlife_count,
        Some(raw) => match raw
            .parse::<u32>()
            .ok()
            .filter(|value| *value <= MAX_WILDLIFE_COUNT)
        {
            Some(value) => value,
            None => {
                crate::logging::warning(
                    "configuration",
                    &format!("Invalid max_wildlife_count={raw:?}; using the default."),
                );
                defaults.max_wildlife_count
            }
        },
    };
    Ok(GameConfiguration {
        terrain_deformation_enabled: bool_attribute(
            root.attribute("terrain_deformation_enabled"),
            "terrain_deformation_enabled",
            defaults.terrain_deformation_enabled,
        ),
        tire_tracks_enabled: bool_attribute(
            root.attribute("tire_tracks_enabled"),
            "tire_tracks_enabled",
            defaults.tire_tracks_enabled,
        ),
        dirt_particles_enabled: bool_attribute(
            root.attribute("dirt_particles_enabled"),
            "dirt_particles_enabled",
            defaults.dirt_particles_enabled,
        ),
        collision_debug_rendering_enabled: bool_attribute(
            root.attribute("collision_debug_rendering_enabled"),
            "collision_debug_rendering_enabled",
            defaults.collision_debug_rendering_enabled,
        ),
        collision_debug_rendering_vehicles_enabled: bool_attribute(
            root.attribute("collision_debug_rendering_vehicles_enabled"),
            "collision_debug_rendering_vehicles_enabled",
            defaults.collision_debug_rendering_vehicles_enabled,
        ),
        ambient_occlusion_enabled: bool_attribute(
            root.attribute("ambient_occlusion_enabled"),
            "ambient_occlusion_enabled",
            defaults.ambient_occlusion_enabled,
        ),
        ambient_occlusion_quality: AmbientOcclusionQuality::from_xml(
            root.attribute("ambient_occlusion_quality"),
            defaults.ambient_occlusion_quality,
        ),
        ambient_occlusion_thickness,
        fps_limit,
        show_time: bool_attribute(root.attribute("show_time"), "show_time", defaults.show_time),
        show_date: bool_attribute(root.attribute("show_date"), "show_date", defaults.show_date),
        show_fps: bool_attribute(root.attribute("show_fps"), "show_fps", defaults.show_fps),
        show_altitude: bool_attribute(
            root.attribute("show_altitude"),
            "show_altitude",
            defaults.show_altitude,
        ),
        auto_save_enabled: bool_attribute(
            root.attribute("auto_save_enabled"),
            "auto_save_enabled",
            defaults.auto_save_enabled,
        ),
        auto_save_interval_seconds,
        auto_save_notifications_enabled: bool_attribute(
            root.attribute("auto_save_notifications_enabled"),
            "auto_save_notifications_enabled",
            defaults.auto_save_notifications_enabled,
        ),
        camera_change_notifications_enabled: bool_attribute(
            root.attribute("camera_change_notifications_enabled"),
            "camera_change_notifications_enabled",
            defaults.camera_change_notifications_enabled,
        ),
        multiplayer_host_notifications_enabled: bool_attribute(
            root.attribute("multiplayer_host_notifications_enabled"),
            "multiplayer_host_notifications_enabled",
            defaults.multiplayer_host_notifications_enabled,
        ),
        multiplayer_name_tags_enabled: bool_attribute(
            root.attribute("multiplayer_name_tags_enabled"),
            "multiplayer_name_tags_enabled",
            defaults.multiplayer_name_tags_enabled,
        ),
        multiplayer_name_tags_distance_enabled: bool_attribute(
            root.attribute("multiplayer_name_tags_distance_enabled"),
            "multiplayer_name_tags_distance_enabled",
            defaults.multiplayer_name_tags_distance_enabled,
        ),
        multiplayer_name_tags_distance_m,
        multiplayer_show_name_tags: bool_attribute(
            root.attribute("multiplayer_show_name_tags"),
            "multiplayer_show_name_tags",
            defaults.multiplayer_show_name_tags,
        ),
        map_device_show_other_players: bool_attribute(
            root.attribute("map_device_show_other_players"),
            "map_device_show_other_players",
            defaults.map_device_show_other_players,
        ),
        notification_duration_seconds,
        radio_message_duration_seconds,
        wanted_level,
        render_distance,
        ai_traffic_enabled: bool_attribute(
            root.attribute("ai_traffic_enabled"),
            "ai_traffic_enabled",
            defaults.ai_traffic_enabled,
        ),
        ai_traffic_count,
        ai_vehicle_render_distance_m,
        tree_view_distance_m,
        tree_billboards_enabled: bool_attribute(
            root.attribute("tree_billboards_enabled"),
            "tree_billboards_enabled",
            defaults.tree_billboards_enabled,
        ),
        tree_model_distance_m,
        bushes_enabled: bool_attribute(
            root.attribute("bushes_enabled"),
            "bushes_enabled",
            defaults.bushes_enabled,
        ),
        fog_enabled: bool_attribute(
            root.attribute("fog_enabled"),
            "fog_enabled",
            defaults.fog_enabled,
        ),
        fog_strength_percent,
        kangaroos_enabled: bool_attribute(
            root.attribute("kangaroos_enabled"),
            "kangaroos_enabled",
            defaults.kangaroos_enabled,
        ),
        max_wildlife_count,
        tree_scale_variation: bool_attribute(
            root.attribute("tree_scale_variation"),
            "tree_scale_variation",
            defaults.tree_scale_variation,
        ),
        tree_collisions_enabled: bool_attribute(
            root.attribute("tree_collisions_enabled"),
            "tree_collisions_enabled",
            defaults.tree_collisions_enabled,
        ),
        tree_culling_enabled: bool_attribute(
            root.attribute("tree_culling_enabled"),
            "tree_culling_enabled",
            defaults.tree_culling_enabled,
        ),
    })
}

fn bool_attribute(value: Option<&str>, name: &str, default: bool) -> bool {
    match value {
        None => default,
        Some("true") => true,
        Some("false") => false,
        Some(value) => {
            crate::logging::warning(
                "configuration",
                &format!("Invalid {name}={value:?}; using the default."),
            );
            default
        }
    }
}

fn configuration_to_xml(configuration: &GameConfiguration) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <game3d_settings version=\"1\" terrain_deformation_enabled=\"{}\" \
         tire_tracks_enabled=\"{}\" dirt_particles_enabled=\"{}\" \
         collision_debug_rendering_enabled=\"{}\" \
         collision_debug_rendering_vehicles_enabled=\"{}\" \
         ambient_occlusion_enabled=\"{}\" ambient_occlusion_quality=\"{}\" \
         ambient_occlusion_thickness=\"{}\" fps_limit=\"{}\" \
         show_time=\"{}\" show_date=\"{}\" show_fps=\"{}\" \
         show_altitude=\"{}\" \
         auto_save_enabled=\"{}\" auto_save_interval_seconds=\"{}\" \
         auto_save_notifications_enabled=\"{}\" \
         camera_change_notifications_enabled=\"{}\" \
         multiplayer_host_notifications_enabled=\"{}\" \
         multiplayer_name_tags_enabled=\"{}\" \
         multiplayer_name_tags_distance_enabled=\"{}\" \
         multiplayer_name_tags_distance_m=\"{}\" \
         multiplayer_show_name_tags=\"{}\" \
         map_device_show_other_players=\"{}\" \
         notification_duration_seconds=\"{}\" radio_message_duration_seconds=\"{}\" \
         wanted_level=\"{}\" render_distance=\"{}\" ai_traffic_enabled=\"{}\" \
         ai_traffic_count=\"{}\" ai_vehicle_render_distance_m=\"{}\" \
         tree_view_distance_m=\"{}\" \
         tree_billboards_enabled=\"{}\" tree_model_distance_m=\"{}\" \
         bushes_enabled=\"{}\" fog_enabled=\"{}\" fog_strength_percent=\"{}\" \
         kangaroos_enabled=\"{}\" max_wildlife_count=\"{}\" \
         tree_scale_variation=\"{}\" tree_collisions_enabled=\"{}\" \
         tree_culling_enabled=\"{}\" />\n",
        configuration.terrain_deformation_enabled,
        configuration.tire_tracks_enabled,
        configuration.dirt_particles_enabled,
        configuration.collision_debug_rendering_enabled,
        configuration.collision_debug_rendering_vehicles_enabled,
        configuration.ambient_occlusion_enabled,
        configuration.ambient_occlusion_quality.xml_value(),
        configuration.ambient_occlusion_thickness,
        configuration.fps_limit,
        configuration.show_time,
        configuration.show_date,
        configuration.show_fps,
        configuration.show_altitude,
        configuration.auto_save_enabled,
        configuration.auto_save_interval_seconds,
        configuration.auto_save_notifications_enabled,
        configuration.camera_change_notifications_enabled,
        configuration.multiplayer_host_notifications_enabled,
        configuration.multiplayer_name_tags_enabled,
        configuration.multiplayer_name_tags_distance_enabled,
        configuration.multiplayer_name_tags_distance_m,
        configuration.multiplayer_show_name_tags,
        configuration.map_device_show_other_players,
        configuration.notification_duration_seconds,
        configuration.radio_message_duration_seconds,
        configuration.wanted_level,
        configuration.render_distance,
        configuration.ai_traffic_enabled,
        configuration.ai_traffic_count,
        configuration.ai_vehicle_render_distance_m,
        configuration.tree_view_distance_m,
        configuration.tree_billboards_enabled,
        configuration.tree_model_distance_m,
        configuration.bushes_enabled,
        configuration.fog_enabled,
        configuration.fog_strength_percent,
        configuration.kangaroos_enabled,
        configuration.max_wildlife_count,
        configuration.tree_scale_variation,
        configuration.tree_collisions_enabled,
        configuration.tree_culling_enabled
    )
}

fn apply_frame_limit(config: Res<GameConfiguration>, mut clock: Local<FrameLimiterClock>) {
    let fps_limit = config.fps_limit.clamp(1, 100);
    let frame_period = Duration::from_secs_f64(1.0 / f64::from(fps_limit));
    let now = Instant::now();

    if clock.fps_limit != Some(fps_limit) {
        clock.fps_limit = Some(fps_limit);
        clock.next_frame = Some(now);
    }

    if let Some(deadline) = clock.next_frame {
        if let Some(delay) = deadline.checked_duration_since(now) {
            std::thread::sleep(delay);
        }
        clock.next_frame = Some(next_frame_deadline(deadline, frame_period, Instant::now()));
    }
}

fn next_frame_deadline(deadline: Instant, frame_period: Duration, now: Instant) -> Instant {
    let next = deadline + frame_period;
    if next > now { next } else { now + frame_period }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_menu_uses_f3_without_toggling_while_typing() {
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyC);
        assert!(!configuration_toggle_requested(&keys, false));
        keys.reset_all();
        keys.press(KeyCode::F3);
        assert!(configuration_toggle_requested(&keys, false));
        assert!(!configuration_toggle_requested(&keys, true));
    }

    #[test]
    fn frame_limiter_skips_missed_deadlines_instead_of_catching_up() {
        let frame_period = Duration::from_millis(100);
        let deadline = Instant::now();

        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline),
            deadline + frame_period
        );
        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline + frame_period),
            deadline + frame_period + frame_period
        );
        assert_eq!(
            next_frame_deadline(deadline, frame_period, deadline + frame_period * 3),
            deadline + frame_period * 4
        );
    }

    #[test]
    fn configuration_settings_round_trip_and_bad_values_fall_back() {
        let configuration = GameConfiguration {
            terrain_deformation_enabled: false,
            tire_tracks_enabled: false,
            dirt_particles_enabled: false,
            collision_debug_rendering_enabled: true,
            collision_debug_rendering_vehicles_enabled: true,
            ambient_occlusion_enabled: false,
            ambient_occlusion_quality: AmbientOcclusionQuality::Ultra,
            ambient_occlusion_thickness: 1.75,
            fps_limit: 42,
            show_time: false,
            show_date: true,
            show_fps: false,
            show_altitude: true,
            auto_save_enabled: false,
            auto_save_interval_seconds: 300,
            auto_save_notifications_enabled: false,
            camera_change_notifications_enabled: false,
            multiplayer_host_notifications_enabled: false,
            multiplayer_name_tags_enabled: false,
            multiplayer_name_tags_distance_enabled: true,
            multiplayer_name_tags_distance_m: 315,
            multiplayer_show_name_tags: false,
            map_device_show_other_players: false,
            notification_duration_seconds: 9,
            radio_message_duration_seconds: 7,
            wanted_level: 6,
            render_distance: 15,
            ai_traffic_enabled: false,
            ai_traffic_count: 12,
            ai_vehicle_render_distance_m: 1_250,
            tree_view_distance_m: 640,
            tree_billboards_enabled: true,
            tree_model_distance_m: 420,
            bushes_enabled: false,
            fog_enabled: false,
            fog_strength_percent: 67,
            kangaroos_enabled: true,
            max_wildlife_count: MAX_WILDLIFE_COUNT,
            tree_scale_variation: false,
            tree_collisions_enabled: false,
            tree_culling_enabled: false,
        };
        let xml = configuration_to_xml(&configuration);
        assert_eq!(configuration_from_xml(&xml).unwrap(), configuration);

        let parsed = configuration_from_xml(
            r#"<game3d_settings terrain_deformation_enabled="unknown" ambient_occlusion_enabled="unknown" ambient_occlusion_quality="cinematic" ambient_occlusion_thickness="NaN" fps_limit="120" show_time="unknown" show_date="false" show_fps="false" auto_save_enabled="unknown" auto_save_interval_seconds="0" auto_save_notifications_enabled="unknown" camera_change_notifications_enabled="unknown" multiplayer_host_notifications_enabled="unknown" multiplayer_name_tags_enabled="unknown" multiplayer_name_tags_distance_enabled="unknown" multiplayer_name_tags_distance_m="1" multiplayer_show_name_tags="unknown" map_device_show_other_players="unknown" notification_duration_seconds="0" radio_message_duration_seconds="0" wanted_level="11" render_distance="99" ai_traffic_enabled="unknown" ai_traffic_count="16" ai_vehicle_render_distance_m="99" tree_view_distance_m="2100" tree_billboards_enabled="unknown" tree_model_distance_m="2100" fog_enabled="unknown" fog_strength_percent="101" kangaroos_enabled="unknown" max_wildlife_count="51" tree_scale_variation="unknown" tree_collisions_enabled="unknown" collision_debug_rendering_enabled="unknown" collision_debug_rendering_vehicles_enabled="unknown" tree_culling_enabled="unknown" />"#,
        )
        .unwrap();
        assert!(parsed.terrain_deformation_enabled);
        assert!(parsed.tire_tracks_enabled);
        assert!(parsed.dirt_particles_enabled);
        assert!(!parsed.collision_debug_rendering_enabled);
        assert!(!parsed.collision_debug_rendering_vehicles_enabled);
        assert!(parsed.ambient_occlusion_enabled);
        assert_eq!(
            parsed.ambient_occlusion_quality,
            AmbientOcclusionQuality::default()
        );
        assert_eq!(parsed.ambient_occlusion_thickness, 0.25);
        assert_eq!(parsed.fps_limit, 60);
        assert!(parsed.show_time);
        assert!(!parsed.show_date);
        assert!(!parsed.show_fps);
        assert!(!parsed.show_altitude);
        assert!(parsed.auto_save_enabled);
        assert_eq!(parsed.auto_save_interval_seconds, 60);
        assert!(parsed.auto_save_notifications_enabled);
        assert!(parsed.camera_change_notifications_enabled);
        assert!(parsed.multiplayer_host_notifications_enabled);
        assert!(parsed.multiplayer_name_tags_enabled);
        assert!(!parsed.multiplayer_name_tags_distance_enabled);
        assert_eq!(parsed.multiplayer_name_tags_distance_m, 100);
        assert!(parsed.multiplayer_show_name_tags);
        assert!(parsed.map_device_show_other_players);
        assert_eq!(parsed.notification_duration_seconds, 5);
        assert_eq!(parsed.radio_message_duration_seconds, 3);
        assert_eq!(parsed.wanted_level, 0);
        assert_eq!(parsed.render_distance, 1);
        assert!(parsed.ai_traffic_enabled);
        assert_eq!(parsed.ai_traffic_count, 5);
        assert_eq!(parsed.ai_vehicle_render_distance_m, 600);
        assert_eq!(parsed.tree_view_distance_m, 300);
        assert!(!parsed.tree_billboards_enabled);
        assert_eq!(parsed.tree_model_distance_m, 150);
        assert!(parsed.bushes_enabled);
        assert!(parsed.fog_enabled);
        assert_eq!(parsed.fog_strength_percent, 50);
        assert!(!parsed.kangaroos_enabled);
        assert_eq!(parsed.max_wildlife_count, 8);
        assert!(parsed.tree_scale_variation);
        assert!(parsed.tree_collisions_enabled);
        assert!(parsed.tree_culling_enabled);
        let legacy = configuration_from_xml("<game3d_settings />").unwrap();
        assert!(legacy.show_time);
        assert!(legacy.show_date);
        assert!(legacy.show_fps);
        assert!(!legacy.show_altitude);
        assert!(legacy.ambient_occlusion_enabled);
        assert_eq!(
            legacy.ambient_occlusion_quality,
            AmbientOcclusionQuality::default()
        );
        assert!(legacy.auto_save_enabled);
        assert_eq!(legacy.auto_save_interval_seconds, 60);
        assert!(legacy.auto_save_notifications_enabled);
        assert!(legacy.camera_change_notifications_enabled);
        assert!(legacy.multiplayer_host_notifications_enabled);
        assert!(legacy.multiplayer_name_tags_enabled);
        assert!(!legacy.multiplayer_name_tags_distance_enabled);
        assert_eq!(legacy.multiplayer_name_tags_distance_m, 100);
        assert!(legacy.multiplayer_show_name_tags);
        assert!(legacy.map_device_show_other_players);
        assert!(legacy.dirt_particles_enabled);
        assert_eq!(legacy.notification_duration_seconds, 5);
        assert_eq!(legacy.radio_message_duration_seconds, 3);
        assert!(!legacy.collision_debug_rendering_enabled);
        assert!(!legacy.collision_debug_rendering_vehicles_enabled);
        assert_eq!(legacy.wanted_level, 0);
        assert_eq!(legacy.render_distance, 1);
        assert!(legacy.ai_traffic_enabled);
        assert_eq!(legacy.ai_traffic_count, 5);
        assert_eq!(legacy.ai_vehicle_render_distance_m, 600);
        assert_eq!(legacy.tree_view_distance_m, 300);
        assert!(!legacy.tree_billboards_enabled);
        assert_eq!(legacy.tree_model_distance_m, 150);
        assert!(legacy.bushes_enabled);
        assert!(legacy.fog_enabled);
        assert_eq!(legacy.fog_strength_percent, 50);
        assert!(!legacy.kangaroos_enabled);
        assert_eq!(legacy.max_wildlife_count, 8);
        assert!(legacy.tree_scale_variation);
        assert!(legacy.tree_collisions_enabled);
        assert!(legacy.tree_culling_enabled);
        assert!(configuration_from_xml("<settings />").is_err());
        assert_eq!(
            configuration_from_xml(r#"<game3d_settings tree_view_distance_m="2000" />"#)
                .unwrap()
                .tree_view_distance_m,
            TREE_VIEW_DISTANCE_MAX_M
        );
        assert_eq!(
            configuration_from_xml(
                r#"<game3d_settings tree_view_distance_m="100" tree_model_distance_m="150" />"#
            )
            .unwrap()
            .tree_model_distance_m,
            100
        );
    }

    #[test]
    fn collision_debug_modes_keep_vehicle_only_separate_from_global_rendering() {
        let mut configuration = GameConfiguration::default();
        assert_eq!(collision_debug_modes(&configuration), (false, false));

        configuration.collision_debug_rendering_vehicles_enabled = true;
        assert_eq!(collision_debug_modes(&configuration), (false, true));

        configuration.collision_debug_rendering_enabled = true;
        assert_eq!(collision_debug_modes(&configuration), (true, false));
    }

    #[test]
    fn vehicle_only_collision_debug_excludes_terrain_and_tracks_setting_changes() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_gizmo_group::<PhysicsGizmos>()
            .insert_resource(GameConfiguration {
                collision_debug_rendering_vehicles_enabled: true,
                ..default()
            })
            .add_systems(Update, apply_collision_debug_rendering);
        let vehicle = app
            .world_mut()
            .spawn((crate::vehicle::Vehicle, Collider::cuboid(1.0, 1.0, 1.0)))
            .id();
        let excavator = app
            .world_mut()
            .spawn((crate::excavator::Excavator, Collider::cuboid(1.0, 1.0, 1.0)))
            .id();
        let terrain = app.world_mut().spawn(Collider::cuboid(1.0, 1.0, 1.0)).id();

        app.world_mut().run_schedule(Update);

        assert!(app.world().get::<DebugRender>(vehicle).is_some());
        assert!(app.world().get::<DebugRender>(excavator).is_some());
        assert!(app.world().get::<DebugRender>(terrain).is_none());
        let (gizmo_config, physics_gizmos) = app
            .world()
            .resource::<GizmoConfigStore>()
            .config::<PhysicsGizmos>();
        assert!(gizmo_config.enabled);
        assert!(physics_gizmos.collider_color.is_none());

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .collision_debug_rendering_enabled = true;
        app.world_mut().run_schedule(Update);

        assert!(app.world().get::<DebugRender>(vehicle).is_none());
        assert!(app.world().get::<DebugRender>(excavator).is_none());
        let (gizmo_config, physics_gizmos) = app
            .world()
            .resource::<GizmoConfigStore>()
            .config::<PhysicsGizmos>();
        assert!(gizmo_config.enabled);
        assert!(physics_gizmos.collider_color.is_some());
    }
}
