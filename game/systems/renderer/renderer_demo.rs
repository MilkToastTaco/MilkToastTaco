//! Bevy renderer demo — a single spinning cube (`renderer_demo`).
//!
//! [`RendererDemoPlugin`] builds the whole demo scene (camera + light +
//! cube + ground plane); [`run`] wraps it in `DefaultPlugins` for the
//! `mtt_renderer` binary. Rotation math lives in [`next_angle`] so it stays
//! unit-testable without opening a window.

use bevy::prelude::*;
use std::f32::consts::TAU;

// Default spin speed for the demo cube, radians per second.
pub const SPIN_SPEED: f32 = 1.0;

// Marker for the cube [`spin_demo_cube`] rotates each frame.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct SpinCube {
    // Rotation speed in radians per second.
    pub speed: f32,
}

// Advance a rotation angle by `speed * dt`, wrapped to `[0, TAU)` so it
// never grows unbounded over long demo sessions.
pub fn next_angle(current: f32, speed: f32, dt: f32) -> f32 {
    (current + speed * dt).rem_euclid(TAU)
}

// Bevy plugin that owns the demo scene. Kept as a `Plugin` (instead of free
// `App` extension fns) so future MTT scenes can swap it out cleanly.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RendererDemoPlugin;

impl Plugin for RendererDemoPlugin {
    // Register the one-shot scene setup plus the per-frame spin system.
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_demo_scene)
            .add_systems(Update, spin_demo_cube);
    }
}

// One-shot scene setup: orbit-friendly camera, one shadow-casting light,
// the spinning cube, and a ground plane for depth reference.
fn setup_demo_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Camera looking at the origin from an angle.
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(-2.5, 4.5, 9.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Warm key light with shadows.
    commands.spawn((
        PointLight {
            intensity: 300.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 4.0),
    ));
    // The demo cube itself (MTT orange-ish).
    commands.spawn((
        Mesh3d(meshes.add(Cuboid::new(1.0, 1.0, 1.0))),
        MeshMaterial3d(materials.add(Color::srgb_u8(255, 180, 50))),
        Transform::from_xyz(0.0, 0.5, 0.0),
        SpinCube { speed: SPIN_SPEED },
    ));
    // Ground plane so the cube has something to sit over.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(8.0, 8.0))),
        MeshMaterial3d(materials.add(Color::srgb_u8(40, 40, 46))),
        Transform::from_xyz(0.0, -0.55, 0.0),
    ));
}

// Per-frame rotation: yaw the [`SpinCube`] by its speed. Pure rotation math
// goes through [`next_angle`] so the wrap behaviour is tested, not guessed.
fn spin_demo_cube(time: Res<Time>, mut query: Query<(&SpinCube, &mut Transform)>) {
    let dt = time.delta_secs();
    for (cube, mut transform) in &mut query {
        // Read current yaw, advance it, write it back (keeps roll/pitch at 0).
        let (yaw, _, _) = transform.rotation.to_euler(EulerRot::YXZ);
        let next = next_angle(yaw, cube.speed, dt);
        transform.rotation = Quat::from_rotation_y(next);
    }
}

// Binary entry point: default Bevy window (titled so it reads as MTT) +
// the demo plugin. Blocking — run it in its own process, never on the egui
// UI thread (see `renderer_launcher::launch_renderer` which spawns it).
pub fn run() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "MTT Renderer — spinning cube demo".to_string(),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(RendererDemoPlugin)
        .run();
}

#[cfg(test)]
mod renderer_demo_tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, PI};

    #[test]
    fn advances_by_speed_times_dt() {
        assert!((next_angle(0.0, 1.0, 0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn wraps_full_turns() {
        // 350° + 20° spin = 10°, not 370°.
        let start = TAU - 0.2;
        assert!((next_angle(start, 1.0, 0.4) - 0.2).abs() < 1e-5);
    }

    #[test]
    fn half_turn_from_zero() {
        assert!((next_angle(0.0, PI, 0.5) - FRAC_PI_2).abs() < 1e-6);
    }

    #[test]
    fn default_spin_speed_is_sane() {
        // Demo should visibly rotate but not blur: (0, 2π] rad/s.
        assert!(SPIN_SPEED > 0.0 && SPIN_SPEED <= TAU);
    }
}
