//! Physically based atmosphere, moving sun, and the in-game lighting panel.
//!
//! The visual systems consume the independent [`crate::time_of_day::TimeOfDay`]
//! resource; the clock itself has no dependency on this module.

use bevy::camera::Exposure;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::light::atmosphere::ScatteringMedium;
use bevy::light::light_consts::lux;
use bevy::light::{Atmosphere, AtmosphereEnvironmentMapLight, GlobalAmbientLight};
use bevy::pbr::AtmosphereSettings;
use bevy::prelude::*;
use bevy_egui::{egui, EguiContexts, EguiPrimaryContextPass};

use crate::time_of_day::{clock_label, TimeOfDay};

const SUNRISE_HOUR: f32 = 6.0;
const DAYLIGHT_AMBIENT: f32 = 450.0;
const NIGHT_AMBIENT: f32 = 55.0;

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
            .add_systems(Update, update_sun_and_ambient)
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
    clock: Res<TimeOfDay>,
    mut suns: Query<(&mut Transform, &mut DirectionalLight), With<DaylightSun>>,
    mut ambient: ResMut<GlobalAmbientLight>,
) {
    let angle = (clock.hours - SUNRISE_HOUR) * std::f32::consts::TAU / 24.0;
    let sun_direction = Vec3::new(angle.cos(), angle.sin(), 0.0);
    let daylight = smoothstep(-0.12, 0.16, sun_direction.y);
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
    mut clock: ResMut<TimeOfDay>,
) {
    if !panel.open {
        return;
    }
    let Ok(ctx) = contexts.ctx_mut() else {
        return;
    };
    egui::Window::new(format!("Lighting — {} (L)", clock_label(clock.hours)))
        .id("mtt_game3d_lighting_window".into())
        .default_size([300.0, 170.0])
        .resizable(false)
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
}
