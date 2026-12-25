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

use crate::configuration::{FOG_STRENGTH_MAX_PERCENT, GameConfiguration, MAX_WILDLIFE_COUNT};
use crate::game_time::{GameTime, clock_label};
use crate::player::FollowCamera;

const SUNRISE_HOUR: f32 = 6.0;
const DAYLIGHT_AMBIENT: f32 = 450.0;
const NIGHT_AMBIENT: f32 = 55.0;
const FOG_BUILD_START_HOUR: f32 = 18.0;
const FOG_PEAK_HOUR: f32 = 6.0;
const FOG_CLEAR_HOUR: f32 = 10.0;
const MAX_FOG_DENSITY: f32 = 0.0025;

/// Marks the one directional sunlight entity controlled by the world clock.
#[derive(Component)]
struct DaylightSun;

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
            .insert_resource(GlobalAmbientLight {
                color: Color::srgb(0.16, 0.22, 0.42),
                brightness: NIGHT_AMBIENT,
                ..default()
            })
            .add_systems(Startup, setup_atmosphere)
            .add_systems(Update, (update_sun_and_ambient, update_weather_fog))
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
    mut cameras: Query<(Entity, Option<&mut DistanceFog>), With<FollowCamera>>,
) {
    let density = fog_density_for(
        clock.hours,
        configuration.fog_enabled,
        configuration.fog_strength_percent,
    );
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
            ui.label(sky_description(clock.hours));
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
            ui.separator();
            ui.label("The sun, shadows, sky colour, and ambient light follow the clock.");
            ui.separator();
            egui::CollapsingHeader::new("Weather")
                .default_open(true)
                .show(ui, |ui| {
                    ui.checkbox(&mut configuration.fog_enabled, "Enable Fog");
                    ui.add_enabled_ui(configuration.fog_enabled, |ui| {
                        ui.add(
                            egui::Slider::new(
                                &mut configuration.fog_strength_percent,
                                0..=FOG_STRENGTH_MAX_PERCENT,
                            )
                            .text("Fog strength")
                            .suffix("%")
                            .integer(),
                        );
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
}
