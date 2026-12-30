//! Physically based atmosphere, moving sun, and the in-game lighting panel.
//!
//! The visual systems consume the independent [`crate::game_time::GameTime`]
//! resource; the clock itself has no dependency on this module.

use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::light_consts::lux;
use bevy::light::{Atmosphere, AtmosphereEnvironmentMapLight, GlobalAmbientLight};
use bevy::pbr::{AtmosphereSettings, DistanceFog, FogFalloff};
use bevy::prelude::*;
use bevy_egui::{EguiContexts, EguiPrimaryContextPass, egui};
use serde::{Deserialize, Serialize};

use crate::configuration::{FOG_STRENGTH_MAX_PERCENT, GameConfiguration, MAX_WILDLIFE_COUNT};
use crate::game_time::{GameTime, clock_label};
use crate::multiplayer::{MultiplayerMessage, MultiplayerSession, SessionMode};
use crate::player::FollowCamera;

const SUNRISE_HOUR: f32 = 6.0;
const DAYLIGHT_AMBIENT: f32 = 450.0;
const NIGHT_AMBIENT: f32 = 55.0;
const FOG_BUILD_START_HOUR: f32 = 18.0;
const FOG_PEAK_HOUR: f32 = 6.0;
const FOG_CLEAR_HOUR: f32 = 10.0;
const MAX_FOG_DENSITY: f32 = 0.0025;
const LIGHTING_TOPIC: &str = "lighting.state";
const LIGHTING_SYNC_INTERVAL_SECONDS: f32 = 0.1;

/// Marks the one directional sunlight entity controlled by the world clock.
#[derive(Component)]
struct DaylightSun;

/// Host-owned clock and fog values shared with joined clients.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct LightingSnapshot {
    hours: f32,
    running: bool,
    day_length_seconds: f32,
    total_days: u64,
    fog_enabled: bool,
    fog_strength_percent: u32,
}

impl LightingSnapshot {
    fn is_valid(self) -> bool {
        self.hours.is_finite()
            && (0.0..24.0).contains(&self.hours)
            && self.day_length_seconds.is_finite()
            && (60.0..=7_200.0).contains(&self.day_length_seconds)
            && self.fog_strength_percent <= FOG_STRENGTH_MAX_PERCENT
    }
}

#[derive(Resource, Default)]
struct ClientLightingState(Option<LightingSnapshot>);

#[derive(Default)]
struct LightingBroadcastState {
    was_host: bool,
    elapsed_seconds: f32,
    last_error: Option<String>,
}

/// Whether the lighting controls are visible.
#[derive(Resource, Default)]
struct LightingPanel {
    open: bool,
}

/// Adds Bevy's atmospheric sky, sun, dynamic ambient light, and `L` panel.
pub struct SkyPlugin;

impl Plugin for SkyPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LightingPanel>()
            .init_resource::<ClientLightingState>()
            .insert_resource(GlobalAmbientLight {
                color: Color::srgb(0.16, 0.22, 0.42),
                brightness: NIGHT_AMBIENT,
                ..default()
            })
            .add_systems(Startup, setup_atmosphere)
            .add_systems(
                Update,
                (
                    synchronize_lighting,
                    update_sun_and_ambient,
                    update_weather_fog,
                )
                    .chain(),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (toggle_lighting_panel, lighting_panel).chain(),
            );
    }
}

fn setup_atmosphere(
    mut commands: Commands,
    mut scattering_media: ResMut<Assets<ScatteringMedium>>,
) {
    let earth_medium = scattering_media.add(ScatteringMedium::earth(128, 128));
    commands.spawn(Atmosphere::earth(earth_medium));
    commands.spawn((
        DaylightSun,
        DirectionalLight {
            illuminance: lux::RAW_SUNLIGHT,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(1.0, 1.0, 0.0).looking_at(Vec3::ZERO, Vec3::Z),
    ));
}

/// Send host clock and fog snapshots; clients only apply snapshots from player 1.
fn synchronize_lighting(
    time: Res<Time>,
    session: Res<MultiplayerSession>,
    mut clock: ResMut<GameTime>,
    configuration: Res<GameConfiguration>,
    mut incoming: MessageReader<MultiplayerMessage>,
    mut client_state: ResMut<ClientLightingState>,
    mut broadcast: Local<LightingBroadcastState>,
) {
    if session.is_client() {
        for message in incoming.read() {
            if message.topic != LIGHTING_TOPIC
                || !accepts_lighting_message(session.mode(), message.from_player_id)
            {
                continue;
            }

            match message.decode::<LightingSnapshot>() {
                Ok(snapshot) if snapshot.is_valid() => {
                    apply_lighting_snapshot(snapshot, &mut clock, &mut client_state);
                }
                Ok(_) => crate::logging::warning(
                    "multiplayer",
                    "Ignoring invalid host lighting snapshot.",
                ),
                Err(error) => crate::logging::warning(
                    "multiplayer",
                    &format!("Ignoring invalid host lighting snapshot: {error}"),
                ),
            }
        }
        broadcast.was_host = false;
        broadcast.elapsed_seconds = 0.0;
        return;
    }

    if !session.is_host() {
        for _ in incoming.read() {}
        client_state.0 = None;
        broadcast.was_host = false;
        broadcast.elapsed_seconds = 0.0;
        return;
    }

    for _ in incoming.read() {}

    let elapsed = time.delta_secs().max(0.0);
    if broadcast.was_host {
        broadcast.elapsed_seconds += elapsed;
    }
    if broadcast.was_host && broadcast.elapsed_seconds < LIGHTING_SYNC_INTERVAL_SECONDS {
        return;
    }

    let snapshot = LightingSnapshot {
        hours: clock.hours,
        running: clock.running,
        day_length_seconds: clock.day_length_seconds,
        total_days: clock.total_days,
        fog_enabled: configuration.fog_enabled,
        fog_strength_percent: configuration
            .fog_strength_percent
            .min(FOG_STRENGTH_MAX_PERCENT),
    };
    match session.broadcast_gameplay(LIGHTING_TOPIC, &snapshot) {
        Ok(_) => {
            broadcast.was_host = true;
            broadcast.elapsed_seconds = 0.0;
            broadcast.last_error = None;
        }
        Err(error) => {
            if broadcast.last_error.as_deref() != Some(&error) {
                crate::logging::warning(
                    "multiplayer",
                    &format!("Could not broadcast lighting state: {error}"),
                );
                broadcast.last_error = Some(error);
            }
        }
    }
}

fn accepts_lighting_message(mode: SessionMode, from_player_id: u64) -> bool {
    mode == SessionMode::Joined && from_player_id == 1
}

fn lighting_controls_enabled(mode: SessionMode) -> bool {
    mode != SessionMode::Joined
}

fn apply_lighting_snapshot(
    snapshot: LightingSnapshot,
    clock: &mut GameTime,
    client_state: &mut ClientLightingState,
) {
    clock.set_hours(snapshot.hours);
    clock.running = snapshot.running;
    clock.day_length_seconds = snapshot.day_length_seconds;
    clock.total_days = snapshot.total_days;
    client_state.0 = Some(snapshot);
}

fn fog_settings_for(
    mode: SessionMode,
    client_state: Option<LightingSnapshot>,
    configuration: &GameConfiguration,
) -> (bool, u32) {
    if mode == SessionMode::Joined {
        client_state
            .map(|state| (state.fog_enabled, state.fog_strength_percent))
            .unwrap_or((
                configuration.fog_enabled,
                configuration.fog_strength_percent,
            ))
    } else {
        (
            configuration.fog_enabled,
            configuration.fog_strength_percent,
        )
    }
}

// The sun makes one circuit every 24 game hours. Its direct light fades
// smoothly through dawn and dusk while the ambient fill remains at night.
fn update_sun_and_ambient(
    clock: Res<GameTime>,
    mut suns: Query<(&mut Transform, &mut DirectionalLight), With<DaylightSun>>,
    mut ambient: ResMut<GlobalAmbientLight>,
) {
    let angle = (clock.hours - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0;
    let sun_direction = Vec3::new(angle.cos(), angle.sin(), 0.0);
    let daylight = daylight_factor(clock.hours);
    let twilight = (1.0 - (sun_direction.y / 0.18).abs()).clamp(0.0, 1.0);

    for (mut transform, mut sun) in &mut suns {
        *transform =
            Transform::from_translation(sun_direction * 100.0).looking_at(Vec3::ZERO, Vec3::Z);
        sun.illuminance = lux::RAW_SUNLIGHT * daylight;
        sun.color = Color::srgb(1.0, 1.0 - 0.48 * twilight, 1.0 - 0.78 * twilight);
    }

    ambient.brightness = NIGHT_AMBIENT + (DAYLIGHT_AMBIENT - NIGHT_AMBIENT) * daylight;
    ambient.color = Color::srgb(
        0.16 + 0.34 * daylight,
        0.22 + 0.38 * daylight,
        0.42 + 0.28 * daylight,
    );
}

/// Apply clock-driven distance fog to the first-person camera.
fn update_weather_fog(
    mut commands: Commands,
    clock: Res<GameTime>,
    configuration: Res<GameConfiguration>,
    session: Res<MultiplayerSession>,
    client_state: Res<ClientLightingState>,
    mut cameras: Query<(Entity, Option<&mut DistanceFog>), With<FollowCamera>>,
) {
    let (fog_enabled, fog_strength_percent) =
        fog_settings_for(session.mode(), client_state.0, &configuration);
    let density = fog_density_for(clock.hours, fog_enabled, fog_strength_percent);
    for (entity, existing_fog) in &mut cameras {
        if density <= 0.0 {
            if existing_fog.is_some() {
                commands.entity(entity).remove::<DistanceFog>();
            }
            continue;
        }

        let fog_color = weather_fog_color(clock.hours);
        let fog = DistanceFog {
            color: Color::srgb(fog_color.x, fog_color.y, fog_color.z),
            falloff: FogFalloff::Exponential { density },
            ..default()
        };
        if let Some(mut existing_fog) = existing_fog {
            *existing_fog = fog;
        } else {
            commands.entity(entity).insert(fog);
        }
    }
}

pub(crate) fn daylight_factor(hours: f32) -> f32 {
    let solar_height = ((hours - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0).sin();
    smoothstep(-0.12, 0.16, solar_height)
}

fn weather_fog_color(hours: f32) -> Vec3 {
    let daylight = daylight_factor(hours);
    let ambient_brightness =
        (NIGHT_AMBIENT + (DAYLIGHT_AMBIENT - NIGHT_AMBIENT) * daylight) / DAYLIGHT_AMBIENT;
    Vec3::new(
        0.16 + 0.34 * daylight,
        0.22 + 0.38 * daylight,
        0.42 + 0.28 * daylight,
    ) * ambient_brightness
}

fn fog_density_for(hours: f32, enabled: bool, strength_percent: u32) -> f32 {
    if !enabled {
        return 0.0;
    }
    let strength =
        strength_percent.min(FOG_STRENGTH_MAX_PERCENT) as f32 / FOG_STRENGTH_MAX_PERCENT as f32;
    MAX_FOG_DENSITY * strength * weather_fog_factor(hours)
}

/// Rise from dusk to sunrise, then clear the fog by mid-morning.
fn weather_fog_factor(hours: f32) -> f32 {
    if !hours.is_finite() {
        return 0.0;
    }
    let elapsed = (hours.rem_euclid(24.0) - FOG_BUILD_START_HOUR).rem_euclid(24.0);
    let peak_elapsed = FOG_PEAK_HOUR - FOG_BUILD_START_HOUR + 24.0;
    let clear_elapsed = FOG_CLEAR_HOUR - FOG_BUILD_START_HOUR + 24.0;
    if elapsed <= peak_elapsed {
        smoothstep(0.0, peak_elapsed, elapsed)
    } else if elapsed <= clear_elapsed {
        1.0 - smoothstep(peak_elapsed, clear_elapsed, elapsed)
    } else {
        0.0
    }
}

fn smoothstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let t = ((value - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn toggle_lighting_panel(
    keys: Res<ButtonInput<KeyCode>>,
    mut contexts: EguiContexts,
    mut panel: ResMut<LightingPanel>,
) {
    let typing = contexts
        .ctx_mut()
        .map(|ctx| ctx.egui_wants_keyboard_input())
        .unwrap_or(false);
    if !typing && keys.just_pressed(KeyCode::KeyL) {
        panel.open = !panel.open;
    }
}

fn lighting_panel(
    mut contexts: EguiContexts,
    mut panel: ResMut<LightingPanel>,
    mut clock: ResMut<GameTime>,
    mut configuration: ResMut<GameConfiguration>,
    session: Res<MultiplayerSession>,
    client_state: Res<ClientLightingState>,
) {
    if !panel.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Window::new(format!("Lighting — {} (L)", clock_label(clock.hours)))
        .id("mtt_game3d_lighting_window".into())
        .default_size([340.0, 420.0])
        .resizable(true)
        .open(&mut panel.open)
        .show(ctx, |ui| {
            let client = session.is_client();
            let controls_enabled = lighting_controls_enabled(session.mode());
            if client {
                ui.weak("The host controls lighting and fog for this world.");
            }
            ui.label(sky_description(clock.hours));
            ui.add_enabled_ui(controls_enabled, |ui| {
                let mut hours = clock.hours;
                if ui
                    .add(egui::Slider::new(&mut hours, 0.0..=24.0).text("time"))
                    .changed()
                {
                    clock.set_hours(hours);
                }
                ui.checkbox(&mut clock.running, "Run day/night cycle");
                let mut day_minutes = clock.day_length_seconds / 60.0;
                if ui
                    .add(
                        egui::Slider::new(&mut day_minutes, 1.0..=120.0)
                            .text("Day length")
                            .suffix(" min"),
                    )
                    .changed()
                {
                    clock.day_length_seconds = day_minutes * 60.0;
                }
            });
            ui.separator();
            ui.label("The sun, shadows, sky colour, and ambient light follow the clock.");
            ui.separator();
            egui::CollapsingHeader::new("Weather")
                .default_open(true)
                .show(ui, |ui| {
                    let (fog_enabled, fog_strength_percent) =
                        fog_settings_for(session.mode(), client_state.0, &configuration);
                    let mut editable_fog_enabled = fog_enabled;
                    let mut editable_fog_strength = fog_strength_percent;
                    ui.add_enabled_ui(controls_enabled, |ui| {
                        if ui
                            .checkbox(&mut editable_fog_enabled, "Enable Fog")
                            .changed()
                        {
                            configuration.fog_enabled = editable_fog_enabled;
                        }
                        ui.add_enabled_ui(editable_fog_enabled, |ui| {
                            if ui
                                .add(
                                    egui::Slider::new(
                                        &mut editable_fog_strength,
                                        0..=FOG_STRENGTH_MAX_PERCENT,
                                    )
                                    .text("Fog strength")
                                    .suffix("%")
                                    .integer(),
                                )
                                .changed()
                            {
                                configuration.fog_strength_percent = editable_fog_strength;
                            }
                        });
                    });
                    ui.weak("Fog builds overnight, peaks around sunrise, and fades by 10:00.");
                });
            egui::CollapsingHeader::new("Wildlife")
                .default_open(false)
                .show(ui, |ui| {
                    ui.checkbox(&mut configuration.kangaroos_enabled, "Enable Kangaroos");
                    ui.add_enabled_ui(configuration.kangaroos_enabled, |ui| {
                        ui.add(
                            egui::Slider::new(
                                &mut configuration.max_wildlife_count,
                                0..=MAX_WILDLIFE_COUNT,
                            )
                            .text("Max number of wildlife")
                            .integer(),
                        );
                    });
                    ui.weak(
                        "Kangaroos wander through nearby chunks and hop away when you get close.",
                    );
                });
        });
}

fn sky_description(hours: f32) -> &'static str {
    let solar_height = ((hours - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0).sin();
    if solar_height > 0.08 {
        "Daylight"
    } else if solar_height > -0.12 {
        "Sunrise / sunset"
    } else {
        "Night"
    }
}

/// Atmospheric camera components used by the first-person follow camera.
pub fn atmosphere_camera_components() -> impl Bundle {
    (
        AtmosphereSettings::default(),
        AtmosphereEnvironmentMapLight::default(),
        Exposure { ev100: 13.0 },
        Tonemapping::AcesFitted,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sun_is_highest_at_noon_and_below_horizon_at_midnight() {
        let noon = ((12.0 - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0).sin();
        let midnight = ((0.0 - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0).sin();
        assert!((noon - 1.0).abs() < 1e-6);
        assert!((midnight + 1.0).abs() < 1e-6);
    }

    #[test]
    fn daylight_fades_through_dawn_and_dusk() {
        assert_eq!(smoothstep(-0.12, 0.16, -1.0), 0.0);
        assert_eq!(smoothstep(-0.12, 0.16, 1.0), 1.0);
        assert_eq!(sky_description(12.0), "Daylight");
        assert_eq!(sky_description(6.0), "Sunrise / sunset");
        assert_eq!(sky_description(0.0), "Night");
    }

    #[test]
    fn weather_fog_builds_overnight_peaks_at_sunrise_and_clears_by_ten() {
        assert_eq!(weather_fog_factor(18.0), 0.0);
        assert!(weather_fog_factor(0.0) > 0.0);
        assert!(weather_fog_factor(0.0) < weather_fog_factor(3.0));
        assert_eq!(weather_fog_factor(FOG_PEAK_HOUR), 1.0);
        assert!(weather_fog_factor(9.0) > 0.0);
        assert_eq!(weather_fog_factor(FOG_CLEAR_HOUR), 0.0);
        assert_eq!(weather_fog_factor(f32::NAN), 0.0);
    }

    #[test]
    fn fog_strength_and_enable_setting_control_density() {
        assert_eq!(fog_density_for(6.0, false, 100), 0.0);
        assert_eq!(fog_density_for(6.0, true, 0), 0.0);
        assert_eq!(fog_density_for(6.0, true, 100), MAX_FOG_DENSITY);
        assert_eq!(
            fog_density_for(6.0, true, 150),
            fog_density_for(6.0, true, 100)
        );
        assert_eq!(fog_density_for(12.0, true, 100), 0.0);
    }

    #[test]
    fn fog_color_stays_dark_at_night_and_tracks_rising_ambient_light() {
        let night = weather_fog_color(20.0);
        let sunrise = weather_fog_color(FOG_PEAK_HOUR);

        assert!(night.max_element() < 0.1);
        assert!(sunrise.max_element() > night.max_element());
    }

    #[test]
    fn weather_fog_is_added_and_removed_from_the_follow_camera() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(GameTime {
                hours: FOG_PEAK_HOUR,
                ..default()
            })
            .insert_resource(GameConfiguration::default())
            .insert_resource(MultiplayerSession::default())
            .init_resource::<ClientLightingState>()
            .add_systems(Update, update_weather_fog);
        let camera = app
            .world_mut()
            .spawn((FollowCamera, Camera3d::default()))
            .id();

        app.update();
        let fog = app.world().get::<DistanceFog>(camera).unwrap();
        assert!(matches!(
            fog.falloff,
            FogFalloff::Exponential { density } if density > 0.0
        ));

        app.world_mut()
            .resource_mut::<GameConfiguration>()
            .fog_enabled = false;
        app.update();
        assert!(app.world().get::<DistanceFog>(camera).is_none());
    }

    #[test]
    fn lighting_updates_are_accepted_only_from_the_host_in_a_joined_session() {
        assert!(accepts_lighting_message(SessionMode::Joined, 1));
        assert!(!accepts_lighting_message(SessionMode::Joined, 2));
        assert!(!accepts_lighting_message(SessionMode::Hosting, 1));
        assert!(!accepts_lighting_message(SessionMode::Offline, 1));
        assert!(!lighting_controls_enabled(SessionMode::Joined));
        assert!(lighting_controls_enabled(SessionMode::Hosting));
        assert!(lighting_controls_enabled(SessionMode::Offline));
    }

    #[test]
    fn valid_host_snapshot_updates_the_client_clock_and_fog_settings() {
        let snapshot = LightingSnapshot {
            hours: 5.5,
            running: false,
            day_length_seconds: 900.0,
            total_days: 42,
            fog_enabled: false,
            fog_strength_percent: 75,
        };
        assert!(snapshot.is_valid());

        let mut clock = GameTime::default();
        let mut client_state = ClientLightingState::default();
        apply_lighting_snapshot(snapshot, &mut clock, &mut client_state);

        assert_eq!(clock.hours, 5.5);
        assert!(!clock.running);
        assert_eq!(clock.day_length_seconds, 900.0);
        assert_eq!(clock.total_days, 42);
        assert_eq!(client_state.0, Some(snapshot));
    }

    #[test]
    fn malformed_host_lighting_snapshots_are_rejected() {
        let mut snapshot = LightingSnapshot {
            hours: 5.5,
            running: true,
            day_length_seconds: 900.0,
            total_days: 0,
            fog_enabled: true,
            fog_strength_percent: 50,
        };
        snapshot.hours = f32::NAN;
        assert!(!snapshot.is_valid());

        snapshot.hours = 5.5;
        snapshot.day_length_seconds = 59.0;
        assert!(!snapshot.is_valid());

        snapshot.day_length_seconds = 900.0;
        snapshot.fog_strength_percent = FOG_STRENGTH_MAX_PERCENT + 1;
        assert!(!snapshot.is_valid());
    }

    #[test]
    fn joined_clients_render_the_host_fog_settings_instead_of_local_preferences() {
        let configuration = GameConfiguration {
            fog_enabled: true,
            fog_strength_percent: 25,
            ..default()
        };
        let host_state = LightingSnapshot {
            hours: 5.5,
            running: true,
            day_length_seconds: 900.0,
            total_days: 0,
            fog_enabled: false,
            fog_strength_percent: 80,
        };

        assert_eq!(
            fog_settings_for(SessionMode::Joined, Some(host_state), &configuration),
            (false, 80)
        );
        assert_eq!(
            fog_settings_for(SessionMode::Joined, None, &configuration),
            (true, 25)
        );
        assert_eq!(
            fog_settings_for(SessionMode::Offline, Some(host_state), &configuration),
            (true, 25)
        );
    }
}
