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
pub const TASER_SLOW_DURATION_SECS: f32 = 3.0;
pub const TASER_SLOW_SPEED_MULTIPLIER: f32 = 0.7;

#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
pub struct TaserSlow {
    remaining_seconds: f32,
}

impl TaserSlow {
    pub fn new(duration: f32) -> Self {
        let mut slow = Self::default();
        slow.apply(duration);
        slow
    }

    pub fn apply(&mut self, duration: f32) {
        if duration.is_finite() && duration > 0.0 {
            self.remaining_seconds = self.remaining_seconds.max(duration);
        }
    }

    fn tick(&mut self, dt: f32) {
        if dt.is_finite() && dt > 0.0 {
            self.remaining_seconds = (self.remaining_seconds - dt).max(0.0);
        }
    }

    fn is_active(&self) -> bool {
        self.remaining_seconds > 0.0
    }

    pub fn remaining_seconds(&self) -> f32 {
        self.remaining_seconds
    }
}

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

// The walker's kinematic state. A per-player `Component` on the player entity
// (see `crate::players`), mirroring [`crate::drive::DriveState`]: the scene
// syncs each into its walker sprite, the camera follows whoever is on foot,
// and the avatar logic reads them for enter/exit placement.
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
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

// Marker for a walker sprite, linked to its owning player slot.
// `With<PlayerWalker>` still matches every walker.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerWalker {
    pub owner: crate::players::PlayerId,
}

// Bevy plugin: owns the [`WalkState`] + [`WalkParams`] resources and the
// per-frame input -> physics -> sprite chain. Paused while driving or
// while the Map Editor owns the camera/keys.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WalkPlugin;

impl Plugin for WalkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<WalkParams>()
            .add_systems(Update, (walk_system, sync_walker_transform_system).chain());
    }
}

// The walking player bodies (one row per couch player).
type WalkPlayers<'w, 's> = Query<
    'w,
    's,
    (
        &'static crate::players::Player,
        &'static crate::players::PlayerInputSource,
        &'static crate::avatar::AvatarMode,
        &'static mut WalkState,
        Option<&'static crate::downed::Downed>,
        Option<&'static mut TaserSlow>,
    ),
    With<crate::players::Player>,
>;

// Step every on-foot player's walker from their own controller. Yields while
// driving (the car owns that player's input) or while the Map Editor owns
// the world. `R` re-parks every walking player's feet on their spawn ring.
fn walk_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad)>,
    params: Res<WalkParams>,
    editor: Option<Res<crate::map_editor::EditorMode>>,
    mut players: WalkPlayers,
) {
    if editor.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        let n = players.iter().count();
        for (player, _, avatar, mut state, _, _) in &mut players {
            if !avatar.on_foot() {
                continue;
            }
            let home = crate::players::spawn_pos(player.id.index(), n);
            *state = WalkState {
                pos: home,
                ..Default::default()
            };
        }
        return;
    }
    for (_, source, avatar, mut state, downed, slow) in &mut players {
        let is_slowed = if let Some(mut slow) = slow {
            slow.tick(time.delta_secs());
            slow.is_active()
        } else {
            false
        };
        if !avatar.on_foot() {
            continue;
        }
        // A player who is down cannot walk (see `crate::downed`).
        if downed.is_some() {
            state.vel = Vec2::ZERO;
            continue;
        }
        let mut effective_params = *params;
        if is_slowed {
            effective_params.max_speed *= TASER_SLOW_SPEED_MULTIPLIER;
        }
        state.step(
            WalkInput {
                wish: crate::input::walk_wish_for(*source, &keys, &gamepads),
            },
            &effective_params,
            time.delta_secs(),
        );
    }
}

// Push each player entity's walker pose into its own sprite transform
// (position + facing). The scene toggles visibility by avatar mode; this
// only moves them.
fn sync_walker_transform_system(
    players: Query<(&crate::players::Player, &WalkState)>,
    mut query: Query<(&PlayerWalker, &mut Transform)>,
) {
    let poses: Vec<(crate::players::PlayerId, Vec2, f32)> = players
        .iter()
        .map(|(p, s)| (p.id, s.pos, s.heading))
        .collect();
    for (walker, mut transform) in &mut query {
        if let Some((_, pos, heading)) = poses.iter().find(|(id, _, _)| *id == walker.owner) {
            transform.translation.x = pos.x;
            transform.translation.y = pos.y;
            transform.rotation = Quat::from_rotation_z(*heading + WALKER_BASE_ROTATION);
        }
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
        assert!(
            (s.pace() - params().max_speed).abs() < 1e-3,
            "pace: {}",
            s.pace()
        );
    }

    #[test]
    fn taser_slow_limits_walk_speed_to_seventy_percent_for_three_seconds() {
        let mut slow = TaserSlow::default();
        slow.apply(TASER_SLOW_DURATION_SECS);
        assert!(slow.is_active());
        assert_eq!(slow.remaining_seconds(), 3.0);

        let mut slowed_params = params();
        slowed_params.max_speed *= TASER_SLOW_SPEED_MULTIPLIER;
        let mut state = WalkState::default();
        state.step(wish(1.0, 0.0), &slowed_params, 10.0);
        assert!((state.pace() - params().max_speed * 0.7).abs() < 1e-3);

        slow.tick(3.0);
        assert!(!slow.is_active());
    }

    #[test]
    fn repeated_taser_hits_refresh_but_do_not_stack_slow_duration() {
        let mut slow = TaserSlow::default();
        slow.apply(3.0);
        slow.tick(2.0);
        slow.apply(1.0);
        assert_eq!(slow.remaining_seconds(), 1.0);
        slow.apply(3.0);
        assert_eq!(slow.remaining_seconds(), 3.0);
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
