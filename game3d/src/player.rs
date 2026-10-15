//! On-foot player: WASD walker glued to the terrain + follow camera.
//!
//! Kinematic arcade movement (no physics engine yet): a wish direction
//! from the keys, frame-rate independent stepping, terrain height sampling
//! for the y ("collision" with the heightmap is ground-clamping — feet stay
//! on the hills), world-edge clamping so you can't walk off the land, and
//! a smoothed fixed-offset camera trailing behind. Facing turns toward
//! travel so future asymmetric models just work.
//!
//! All the math helpers are pure (no Bevy) so movement stays unit-tested
//! without opening a window.

use std::f32::consts::{PI, TAU};

use bevy::prelude::*;

use crate::editor::EditorState;
use crate::terrain::{HeightSource, Terrain};
use crate::maps::TerrainHeights;

// Walk speed in world units per second.
const WALK_SPEED: f32 = 6.0;
// Sprint multiplier while holding Shift.
const SPRINT_MULTIPLIER: f32 = 1.8;
// How fast facing turns toward travel (radians per second).
const TURN_SPEED: f32 = 10.0;
// Camera chase smoothing (higher = tighter).
const CAMERA_TIGHTNESS: f32 = 5.0;
// Camera offset from the player (up + behind, looking down a little).
const CAMERA_OFFSET: Vec3 = Vec3::new(0.0, 9.0, 10.0);
// Player body: capsule radius 0.4, mid-section 1.0 -> 1.8 tall.
const BODY_RADIUS: f32 = 0.4;
const BODY_LENGTH: f32 = 1.0;
// Feet rest on the terrain, so the capsule centre hovers half its height.
const STAND_OFFSET: f32 = BODY_LENGTH * 0.5 + BODY_RADIUS;
// Keep this far from the world edge so you can't leave the land.
const EDGE_MARGIN: f32 = 1.0;
// Player paint: bright blue (reads against green hills + orange cube).
const BODY_COLOR: Color = Color::srgb(0.2, 0.5, 1.0);

/// Marker on the walker body.
#[derive(Component)]
pub struct Player;

/// Facing of the walker (radians, yaw). Turns toward travel each frame.
#[derive(Component)]
struct PlayerHeading(f32);

/// Marker on the chase camera so follow + editor systems find it.
#[derive(Component)]
pub struct FollowCamera;

/// Read the WASD/arrows wish direction (x = strafe, y = forward/back).
/// Screen-relative under the fixed follow cam: W is up-screen (-z).
/// Normalised so diagonals don't sprint for free. Pure for testability.
fn wish_dir(keys: &ButtonInput<KeyCode>) -> Vec2 {
    let x = (keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight)) as i8 as f32
        - (keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft)) as i8 as f32;
    let y = (keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown)) as i8 as f32
        - (keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp)) as i8 as f32;
    let dir = Vec2::new(x, y);
    if dir.length_squared() > 1.0 {
        dir.normalize()
    } else {
        dir
    }
}

/// Walk speed for this frame (sprint while holding either Shift).
fn move_speed(keys: &ButtonInput<KeyCode>) -> f32 {
    if keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight) {
        WALK_SPEED * SPRINT_MULTIPLIER
    } else {
        WALK_SPEED
    }
}

/// Step a world position along a wish direction. Pure for testability.
fn step_position(pos: Vec3, dir: Vec2, speed: f32, dt: f32) -> Vec3 {
    Vec3::new(
        pos.x + dir.x * speed * dt,
        pos.y,
        pos.z + dir.y * speed * dt,
    )
}

/// Keep a position on the land (half-extent per axis). Pure for testability.
fn clamp_bounds(pos: Vec3, half_extent: Vec2) -> Vec3 {
    Vec3::new(
        pos.x.clamp(-half_extent.x, half_extent.x),
        pos.y,
        pos.z.clamp(-half_extent.y, half_extent.y),
    )
}

/// Yaw facing a wish direction (forward = -z at yaw 0, Bevy convention).
/// Pure for testability.
fn target_heading(dir: Vec2) -> f32 {
    (-dir.x).atan2(-dir.y)
}

/// Turn `current` toward `target` by at most `max_step`, taking the short
/// way around the wrap. Pure for testability.
fn turn_towards(current: f32, target: f32, max_step: f32) -> f32 {
    let mut diff = (target - current).rem_euclid(TAU);
    if diff > PI {
        diff -= TAU;
    }
    current + diff.clamp(-max_step, max_step)
}

/// Exponential smoothing factor for `rate` over `dt` (frame-rate
/// independent lerp weight, always 0..1). Pure for testability.
fn damp_factor(rate: f32, dt: f32) -> f32 {
    1.0 - (-rate * dt).exp()
}

/// Bevy glue: spawn walker + chase camera, then move + follow each frame
/// (move first so the camera trails the fresh position).
pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, (spawn_player, spawn_camera))
            .add_systems(Update, (move_player, follow_camera).chain());
    }
}

// One-shot: blue capsule walker dropped near the middle of the land (the
// first move tick settles its feet onto the exact hill height).
fn spawn_player(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    heights: Res<TerrainHeights>,
) {
    let y = heights.height(0.0, 6.0) + STAND_OFFSET;
    commands.spawn((
        Player,
        PlayerHeading(0.0),
        Mesh3d(meshes.add(Capsule3d::new(BODY_RADIUS, BODY_LENGTH))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: BODY_COLOR,
            ..default()
        })),
        Transform::from_xyz(0.0, y, 6.0),
    ));
}

// One-shot: the chase camera (positioned properly on its first follow tick).
fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        FollowCamera,
        Camera3d::default(),
        Transform::from_xyz(0.0, 10.0, 16.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

// Per-frame walker: wish dir -> step -> clamp to land -> glue feet to the
// hills -> face travel. Sampling the shared heights source keeps feet
// exactly on the visible ground (that sampling IS the terrain collision).
fn move_player(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    terrain: Query<&Terrain>,
    heights: Res<TerrainHeights>,
    editor: Res<EditorState>,
    mut players: Query<(&mut Transform, &mut PlayerHeading), With<Player>>,
) {
    // Frozen while the editor is open (the orbit rig owns movement then).
    if editor.open {
        return;
    }
    let Some(land) = terrain.iter().next() else {
        return;
    };
    let half_extent =
        Vec2::new(land.config.size.x, land.config.size.y) * 0.5 - Vec2::splat(EDGE_MARGIN);
    let dt = time.delta_secs();
    let dir = wish_dir(&keys);
    let speed = move_speed(&keys);

    for (mut transform, mut heading) in players.iter_mut() {
        if dir != Vec2::ZERO {
            let stepped = step_position(transform.translation, dir, speed, dt);
            let bounded = clamp_bounds(stepped, half_extent);
            transform.translation.x = bounded.x;
            transform.translation.z = bounded.z;
            heading.0 = turn_towards(heading.0, target_heading(dir), TURN_SPEED * dt);
            transform.rotation = Quat::from_rotation_y(heading.0);
        }
        // Feet on the hills, every frame (land may regrow under you on T).
        transform.translation.y =
            heights.height(transform.translation.x, transform.translation.z) + STAND_OFFSET;
    }
}

// Per-frame chase cam: ease toward player + fixed offset, gaze at the
// walker's chest. Exponential damping keeps it smooth at any frame rate.
fn follow_camera(
    time: Res<Time>,
    players: Query<&Transform, With<Player>>,
    editor: Res<EditorState>,
    mut cameras: Query<&mut Transform, (With<FollowCamera>, Without<Player>)>,
) {
    // Yields to the editor's orbit rig while open.
    if editor.open {
        return;
    }
    let Some(body) = players.iter().next() else {
        return;
    };
    let weight = damp_factor(CAMERA_TIGHTNESS, time.delta_secs());
    for mut cam in cameras.iter_mut() {
        let goal = body.translation + CAMERA_OFFSET;
        cam.translation = cam.translation.lerp(goal, weight);
        cam.look_at(body.translation + Vec3::Y, Vec3::Y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper: fresh input state with exactly these keys held.
    fn held(keys: &[KeyCode]) -> ButtonInput<KeyCode> {
        let mut input = ButtonInput::default();
        for key in keys {
            input.press(*key);
        }
        input
    }

    // W is up-screen (-z), D is +x; diagonals come out normalised.
    #[test]
    fn wish_dir_maps_keys() {
        assert_eq!(wish_dir(&held(&[KeyCode::KeyW])), Vec2::new(0.0, -1.0));
        assert_eq!(wish_dir(&held(&[KeyCode::KeyS])), Vec2::new(0.0, 1.0));
        assert_eq!(wish_dir(&held(&[KeyCode::KeyA])), Vec2::new(-1.0, 0.0));
        assert_eq!(wish_dir(&held(&[KeyCode::KeyD])), Vec2::new(1.0, 0.0));
        assert_eq!(wish_dir(&held(&[])), Vec2::ZERO);
        let diag = wish_dir(&held(&[KeyCode::KeyW, KeyCode::KeyD]));
        assert!((diag.length() - 1.0).abs() < 1e-6, "diag {:?}", diag);
    }

    // Arrows mirror WASD.
    #[test]
    fn arrows_mirror_wasd() {
        assert_eq!(
            wish_dir(&held(&[KeyCode::ArrowUp])),
            wish_dir(&held(&[KeyCode::KeyW]))
        );
        assert_eq!(
            wish_dir(&held(&[KeyCode::ArrowLeft])),
            wish_dir(&held(&[KeyCode::KeyA]))
        );
    }

    // Shift sprints, anything else walks.
    #[test]
    fn shift_sprints() {
        assert_eq!(move_speed(&held(&[])), WALK_SPEED);
        assert_eq!(
            move_speed(&held(&[KeyCode::ShiftLeft])),
            WALK_SPEED * SPRINT_MULTIPLIER
        );
        assert_eq!(
            move_speed(&held(&[KeyCode::ShiftRight])),
            WALK_SPEED * SPRINT_MULTIPLIER
        );
    }

    // Steps scale with speed * dt along the wish direction.
    #[test]
    fn steps_scale_with_speed_and_dt() {
        let stepped = step_position(Vec3::ZERO, Vec2::new(0.0, -1.0), 6.0, 0.5);
        assert!((stepped.z + 3.0).abs() < 1e-6);
        assert_eq!(stepped.y, 0.0, "stepping never touches y (ground clamp owns it)");
    }

    // Bounds clamp each axis independently.
    #[test]
    fn bounds_clamp_per_axis() {
        let clamped = clamp_bounds(Vec3::new(99.0, 5.0, -99.0), Vec2::new(10.0, 10.0));
        assert_eq!(clamped, Vec3::new(10.0, 5.0, -10.0));
    }

    // Facing pins: W faces away (-z, yaw 0), S faces the camera (yaw PI).
    #[test]
    fn headings_face_travel() {
        assert!((target_heading(Vec2::new(0.0, -1.0))).abs() < 1e-6);
        assert!((target_heading(Vec2::new(0.0, 1.0)).abs() - PI) < 1e-6);
        assert!((target_heading(Vec2::new(1.0, 0.0)) + PI * 0.5).abs() < 1e-6);
        assert!((target_heading(Vec2::new(-1.0, 0.0)) - PI * 0.5).abs() < 1e-6);
    }

    // Turning takes the short way around the wrap (3.1 -> -3.1 is a tiny
    // nudge, not a full spin).
    #[test]
    fn turning_takes_short_way() {
        let turned = turn_towards(3.1, -3.1, 10.0);
        let wrapped = turned.rem_euclid(TAU);
        let target = (-3.1f32).rem_euclid(TAU);
        assert!((wrapped - target).abs() < 1e-4, "got {}", turned);
    }

    // Turning respects the per-frame step budget.
    #[test]
    fn turning_respects_step_budget() {
        assert_eq!(turn_towards(0.0, PI, 0.1), 0.1);
        assert_eq!(turn_towards(0.0, -0.5, 0.1), -0.1);
    }

    // Smoothing weight is always a valid lerp factor.
    #[test]
    fn damp_factor_stays_unit() {
        for dt in [0.0, 0.008, 0.016, 0.05, 1.0] {
            let w = damp_factor(CAMERA_TIGHTNESS, dt);
            assert!((0.0..=1.0).contains(&w), "dt {} -> {}", dt, w);
        }
        assert!(damp_factor(5.0, 0.016) > damp_factor(5.0, 0.008));
    }
}
