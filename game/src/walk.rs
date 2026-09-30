//! On-foot walking mode (`walk`).
//!
//! Pure math + Bevy glue, mirroring [`crate::drive`]: [`WalkState::step`]
//! is dependency-free (wish-vector in, new state out) so the whole feel is
//! unit-tested without a window. The [`WalkPlugin`] below wires the unified
//! input ([`crate::input::walk_wish`]) into that math each frame.
//!
//! Conventions (same world as driving):
//! - World units are pixels, Y-up. `heading` is radians, `0.0` = facing +X,
//!   positive = counter-clockwise. `vel` is the true world velocity.
//! - The sprite rotates to face the direction of travel: standing still
//!   keeps the last facing (no snap-to-zero), and turns sweep at
//!   `turn_rate` so direction changes read as a swivel, not a pop.

use bevy::input::gamepad::Gamepad;
use bevy::prelude::*;

// Display size of the walker sprite, px. Native art is 245x216 (~1.13:1),
// so 63.5x56 keeps the aspect exact — no squash. 56px tall keeps them
// readable next to the 180px truck without towering over the dots.
pub const WALKER_SIZE: Vec2 = Vec2::new(63.5, 56.0);

// Asset path (under the root `assets/` dir) for the on-foot sprite.
pub const WALKER_FILE: &str = "2D/characters/cute_little_player_guy_small1.png";

// Extra yaw added to the physics heading for the walker art. Calibrated
// in-game: the fellow faces travel with a `+90°` offset, i.e. entity
// rotation = heading + PI/2.
pub const WALKER_BASE_ROTATION: f32 = std::f32::consts::FRAC_PI_2;

// Walking tuning. One resource per game window (single walker).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct WalkParams {
    // Top foot speed, px/s (~half a truck's cruise — legs, not wheels).
    pub max_speed: f32,
    // How fast the feet get up to / down from pace, px/s^2.
    pub accel: f32,
    // How fast the facing swivels toward travel, rad/s.
    pub turn_rate: f32,
    // Below this pace the walker counts as standing (keeps last facing).
    pub standstill: f32,
}

impl Default for WalkParams {
    fn default() -> Self {
        WalkParams {
            max_speed: 220.0,
            accel: 1400.0,
            turn_rate: 12.0,
            standstill: 20.0,
        }
    }
}

// Normalized wish direction for one frame, length `<= 1` (see
// [`crate::input::walk_wish`]). Zero = stand still.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct WalkInput {
    pub wish: Vec2,
}

// The walker's kinematic state. A `Resource` (single walker per window),
// mirroring [`crate::drive::DriveState`]: the scene syncs this into the
// walker sprite each frame, the camera follows it on foot, and the avatar
// logic reads it for enter/exit placement.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct WalkState {
    pub pos: Vec2,
    pub heading: f32,
    pub vel: Vec2,
}

// Shortest-arc angular step toward `target` by at most `max_step`.
fn rotate_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let mut diff = (target - current).rem_euclid(std::f32::consts::TAU);
    if diff > std::f32::consts::PI {
        diff -= std::f32::consts::TAU;
    }
    if diff.abs() <= max_step {
        target
    } else {
        current + max_step * diff.signum()
    }
}

impl WalkState {
    // Advance the state by `dt` seconds. Pure: covered by the unit tests.
    pub fn step(&mut self, input: WalkInput, params: &WalkParams, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        let wish = if input.wish.length_squared() > 1.0 {
            input.wish.normalize()
        } else {
            input.wish
        };
        // Feet: chase the wish pace, glide to a stop on release.
        let target = wish * params.max_speed;
        let max_step = params.accel.max(0.0) * dt;
        let diff = target - self.vel;
        let dist = diff.length();
        self.vel = if dist <= max_step {
            target
        } else {
            self.vel + diff / dist * max_step
        };
        self.pos += self.vel * dt;
        // Face: swivel toward travel while actually moving; standing keeps
        // the last facing so the sprite never snaps to a default.
        if self.vel.length() > params.standstill.max(0.0) {
            let face = self.vel.y.atan2(self.vel.x);
            self.heading = rotate_toward(self.heading, face, params.turn_rate.max(0.0) * dt);
        }
    }

    // Pace along the ground, px/s (HUD + proximity pacing).
    pub fn pace(&self) -> f32 {
        self.vel.length()
    }
}

// Marker for the walker sprite so the sync system can find it.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlayerWalker;

// Bevy plugin: owns the [`WalkState`] + [`WalkParams`] resources and the
// per-frame input -> physics -> sprite chain. Paused while driving or
// while the Map Editor owns the camera/keys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkPlugin;

impl Plugin for WalkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WalkState>()
            .init_resource::<WalkParams>()
            .add_systems(Update, (walk_system, sync_walker_transform_system).chain());
    }
}

// Step the walker from the unified input. Yields while driving (the car
// owns the keys/pad/stick) or while the Map Editor is open.
fn walk_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    params: Res<WalkParams>,
    mut state: ResMut<WalkState>,
    avatar: Option<Res<crate::avatar::AvatarMode>>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if avatar.as_ref().is_some_and(|a| !a.on_foot()) {
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        *state = WalkState::default();
        return;
    }
    state.step(
        WalkInput {
            wish: crate::input::walk_wish(&keys, &gamepads),
        },
        &params,
        time.delta_secs(),
    );
}

// Push the walker state into the sprite transform (position + facing).
// The scene toggles visibility by avatar mode; this only moves it.
fn sync_walker_transform_system(
    state: Res<WalkState>,
    mut query: Query<&mut Transform, With<PlayerWalker>>,
) {
    for mut transform in &mut query {
        transform.translation.x = state.pos.x;
        transform.translation.y = state.pos.y;
        transform.rotation = Quat::from_rotation_z(state.heading + WALKER_BASE_ROTATION);
    }
}

#[cfg(test)]
mod walk_tests {
    use super::*;

    fn params() -> WalkParams {
        WalkParams::default()
    }

    fn wish(x: f32, y: f32) -> WalkInput {
        WalkInput {
            wish: Vec2::new(x, y),
        }
    }

    #[test]
    fn walks_where_pushed() {
        let mut s = WalkState::default();
        for _ in 0..60 {
            s.step(wish(1.0, 0.0), &params(), 1.0 / 60.0);
        }
        assert!(s.pos.x > 50.0, "pos: {:?}", s.pos);
        assert!(s.pos.y.abs() < 1.0, "pos: {:?}", s.pos);
        assert!(s.pace() > 100.0, "pace: {}", s.pace());
    }

    #[test]
    fn caps_at_max_speed() {
        let mut s = WalkState::default();
        s.step(wish(1.0, 0.0), &params(), 10.0);
        assert!((s.pace() - params().max_speed).abs() < 1e-3, "pace: {}", s.pace());
    }

    #[test]
    fn glides_to_a_stop() {
        let mut s = WalkState {
            vel: Vec2::new(200.0, 0.0),
            ..Default::default()
        };
        s.step(wish(0.0, 0.0), &params(), 10.0);
        assert_eq!(s.vel, Vec2::ZERO);
    }

    #[test]
    fn faces_travel_not_default() {
        // Facing north (+Y) means heading ~90°, reached by swivel — and
        // standing still afterwards keeps it (no snap back to 0).
        let mut s = WalkState::default();
        for _ in 0..60 {
            s.step(wish(0.0, 1.0), &params(), 1.0 / 60.0);
        }
        let quarter = std::f32::consts::FRAC_PI_2;
        assert!((s.heading - quarter).abs() < 0.2, "heading: {}", s.heading);
        let held = s.heading;
        for _ in 0..30 {
            s.step(wish(0.0, 0.0), &params(), 1.0 / 60.0);
        }
        assert!((s.heading - held).abs() < 1e-4, "heading: {}", s.heading);
    }

    #[test]
    fn turns_sweep_dont_pop() {
        // Strafing while running: facing follows the *velocity* (which
        // swings gradually), so one frame only *starts* the swivel — a
        // nudge, never a snap to the new bearing.
        let mut s = WalkState {
            heading: 0.0,
            vel: Vec2::new(200.0, 0.0),
            ..Default::default()
        };
        s.step(wish(0.0, 1.0), &params(), 1.0 / 60.0);
        assert!(s.heading > 0.0, "swivel never started: {}", s.heading);
        assert!(
            s.heading < std::f32::consts::FRAC_PI_2 - 0.5,
            "snapped: {}",
            s.heading
        );
        // …and given time it arrives at the new bearing.
        for _ in 0..120 {
            s.step(wish(0.0, 1.0), &params(), 1.0 / 60.0);
        }
        assert!(
            (s.heading - std::f32::consts::FRAC_PI_2).abs() < 0.2,
            "heading: {}",
            s.heading
        );
    }

    #[test]
    fn diagonal_wish_is_not_faster() {
        let mut a = WalkState::default();
        let mut b = WalkState::default();
        for _ in 0..60 {
            a.step(wish(1.0, 0.0), &params(), 1.0 / 60.0);
            b.step(wish(1.0, 1.0), &params(), 1.0 / 60.0);
        }
        assert!(
            (a.pace() - b.pace()).abs() < 1.0,
            "straight {} vs diagonal {}",
            a.pace(),
            b.pace()
        );
    }

    #[test]
    fn zero_dt_is_a_noop() {
        let mut s = WalkState {
            pos: Vec2::new(3.0, 4.0),
            heading: 1.0,
            vel: Vec2::new(50.0, 0.0),
        };
        let before = s;
        s.step(wish(1.0, 0.0), &params(), 0.0);
        assert_eq!(s, before);
    }

    #[test]
    fn walker_art_exists_in_root_assets() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("game/ has a parent");
        let path = root.join("assets").join(WALKER_FILE);
        assert!(path.is_file(), "missing walker art: {}", path.display());
    }
}
