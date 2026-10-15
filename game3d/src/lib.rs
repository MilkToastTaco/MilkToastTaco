//! `mtt_game3d` — Milk Toast Taco experimental 3D renderer.
//!
//! Proof-of-concept Bevy 3D window: one spinning cube on a ground plane
//! under a shadow-casting directional light + ambient fill. It proves the
//! 3D pipeline (meshes, materials, lights, shadows) works before any real
//! gameplay gets built on top of it.
//!
//! Launched from the `mtt_launcher` ("Play (Experimental 3D)" button,
//! which spawns the `mtt_game3d` binary), or directly via
//! `cargo run -p mtt_game3d`. `Esc` quits.
//!
//! [`run`] composes everything for the thin `src/main.rs` binary entry.

use bevy::light::GlobalAmbientLight;
use bevy::prelude::*;

// How fast the demo cube spins (radians per second).
const SPIN_SPEED: f32 = 1.0;
// Size of the demo cube (world units, 1x1x1).
const CUBE_SIZE: f32 = 1.5;
// Size of the ground plane (world units, square).
const GROUND_SIZE: f32 = 20.0;

// Marker on the demo cube so the spin system only turns that one mesh.
#[derive(Component)]
struct SpinningCube;

// Current spin angle of the demo cube (radians). Stored separately so the
// per-frame update can go through the tested `spin_step` helper below.
#[derive(Component)]
struct SpinAngle(f32);

// Advance a spin angle by `speed * dt`, wrapping back into 0..TAU so the
// value never grows without bound over long sessions. Pure (no Bevy) so
// it is unit-testable without opening a window.
fn spin_step(current: f32, speed: f32, dt: f32) -> f32 {
    (current + speed * dt) % std::f32::consts::TAU
}

// One-shot scene setup: perspective camera, shadow-casting sun, soft
// ambient fill, the spinning cube, and a ground plane to catch the cube's
// shadow (the shadow is the proof the lighting pipeline is live).
fn setup_scene(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    // Camera looking slightly down at the origin from out + back.
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(4.0, 4.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Sun: warm directional light with shadow maps on (the cube's shadow
    // on the ground is the whole point of this demo).
    commands.spawn((
        DirectionalLight {
            illuminance: 3000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(6.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    // Ambient fill so shadowed faces read instead of going pitch black.
    // (In Bevy 0.19 the scene-wide ambient is the `GlobalAmbientLight`
    // resource; per-camera `AmbientLight` components override it.)
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(0.6, 0.7, 1.0),
        brightness: 400.0,
        ..default()
    });
    // The star of the show: a warm-orange cube floating above the ground.
    commands.spawn((
        SpinningCube,
        SpinAngle(0.0),
        Mesh3d(meshes.add(Cuboid::new(CUBE_SIZE, CUBE_SIZE, CUBE_SIZE))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.55, 0.15),
            ..default()
        })),
        Transform::from_xyz(0.0, 1.5, 0.0),
    ));
    // Ground plane: matte grey, catches the cube's shadow.
    commands.spawn((
        Mesh3d(
            meshes.add(
                Plane3d::default()
                    .mesh()
                    .size(GROUND_SIZE, GROUND_SIZE),
            ),
        ),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.25, 0.28, 0.3),
            perceptual_roughness: 1.0,
            ..default()
        })),
    ));
}

// Turn the demo cube a frame's worth of spin (frame-rate independent via
// the `Time` delta), reusing the tested `spin_step` helper.
fn spin_cube(time: Res<Time>, mut query: Query<(&mut Transform, &mut SpinAngle), With<SpinningCube>>) {
    for (mut transform, mut angle) in query.iter_mut() {
        angle.0 = spin_step(angle.0, SPIN_SPEED, time.delta_secs());
        transform.rotation = Quat::from_rotation_y(angle.0);
    }
}

// `Esc` quits the demo window (matches the 2D game's quit key).
fn quit_on_esc(keys: Res<ButtonInput<KeyCode>>, mut exit: MessageWriter<AppExit>) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
    }
}

// Entry point shared by the binary: 3D Bevy window (titled as the
// experimental renderer) + demo scene + spin + Esc-to-quit. Blocking —
// `main` is the only caller.
pub fn run() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Milk Toast Taco — Experimental 3D".to_string(),
                ..default()
            }),
            ..default()
        }))
        .add_systems(Startup, setup_scene)
        .add_systems(Update, (spin_cube, quit_on_esc))
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;

    // Spin advances proportionally to speed * dt.
    #[test]
    fn spin_advances_with_speed_and_dt() {
        let got = spin_step(0.0, 1.0, 0.5);
        assert!((got - 0.5).abs() < 1e-6);
    }

    // Spin wraps at TAU instead of growing forever.
    #[test]
    fn spin_wraps_at_full_turn() {
        let tau = std::f32::consts::TAU;
        let got = spin_step(tau - 0.1, 1.0, 0.2);
        assert!(got >= 0.0 && got < tau);
        assert!((got - 0.1).abs() < 1e-6);
    }

    // Zero dt means no movement (paused frame stays put).
    #[test]
    fn spin_still_with_zero_dt() {
        assert!((spin_step(1.23, SPIN_SPEED, 0.0) - 1.23).abs() < 1e-6);
    }
}
