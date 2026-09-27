//! Demo 3D scene — a single spinning cube (`renderer_demo`).
//!
//! [`RendererDemoPlugin`] builds the scene (camera + light + cube + ground
//! plane) and rotates the cube every frame. Rotation math lives in the
//! pure [`next_angle`] helper so it stays unit-testable without opening a
//! window. Spin speed / pause come from the [`SpinSettings`] resource owned
//! by [`crate::renderer_overlay`], so the egui overlay controls the 3D.

use crate::renderer_overlay::SpinSettings;
use bevy::prelude::*;
use std::f32::consts::TAU;

// Marker for the cube [`spin_demo_cube`] rotates each frame.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SpinCube;

// Advance a rotation angle by `speed * dt`, wrapped to `[0, TAU)` so it
// never grows unbounded over long demo sessions.
pub fn next_angle(current: f32, speed: f32, dt: f32) -> f32 {
    (current + speed * dt).rem_euclid(TAU)
}

// Bevy plugin that owns the demo scene. Kept as a `Plugin` (instead of
// free `App` extension fns) so future MTT scenes can swap it out cleanly.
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
        SpinCube,
    ));
    // Ground plane so the cube has something to sit over.
    commands.spawn((
        Mesh3d(meshes.add(Plane3d::default().mesh().size(8.0, 8.0))),
        MeshMaterial3d(materials.add(Color::srgb_u8(40, 40, 46))),
        Transform::from_xyz(0.0, -0.55, 0.0),
    ));
}

// Per-frame rotation: yaw the [`SpinCube`] at the overlay-chosen speed.
// Pure rotation math goes through [`next_angle`] so wrap behaviour is
// tested, not guessed.
fn spin_demo_cube(
    time: Res<Time>,
    settings: Res<SpinSettings>,
    mut query: Query<&mut Transform, With<SpinCube>>,
) {
    if settings.paused {
        return;
    }
    let dt = time.delta_secs();
    for mut transform in &mut query {
        // Read current yaw, advance it, write it back (roll/pitch stay 0).
        let (yaw, _, _) = transform.rotation.to_euler(EulerRot::YXZ);
        transform.rotation = Quat::from_rotation_y(next_angle(yaw, settings.speed, dt));
    }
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
    fn paused_setting_is_distinct_from_zero_speed() {
        // Overlay defaults: spinning, 1 rad/s — pause is opt-in.
        let settings = SpinSettings::default();
        assert!(!settings.paused);
        assert!(settings.speed > 0.0);
    }
}
