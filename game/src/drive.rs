//! Arcade top-down driving model (`drive`).
//!
//! Pure math + Bevy glue for the 2D freeroam test. The interesting part —
//! [`DriveState::step`] — is dependency-free (plain `Vec2` in, new state
//! out) so it stays unit-testable without opening a window. The [`DrivePlugin`]
//! below only wires the unified keyboard + pad input into that math.
//!
//! Conventions:
//! - World units are pixels, Y-up. `heading` is radians, `0.0` = facing +X,
//!   positive = counter-clockwise. `speed` is signed wheel/longitudinal
//!   px/s (negative = reversing); `vel` is the actual world velocity
//!   (lags the nose when sliding, so the tail steps out in hard turns).
//! - Steering is a physical rack, not a switch: `steer_angle` (rad, + = left)
//!   ramps toward `input * max_steer_angle` at `steer_speed` and unwinds at
//!   `steer_return_speed`. Yaw follows the kinematic bicycle model
//!   (`speed / wheelbase * tan(steer_angle)`): constant turning radius per
//!   lock, pivoting around the rear axle via slip-angle, not the sprite
//!   center. `grip_ramp` keeps crawl turn-in lazy, `high_speed_fade` keeps
//!   the top end calm, and `lateral_grip` (1/s) sets how fast the body
//!   velocity chases the rolling target (low = drifty tail).
//! - The Ram 2500 art faces `-X` (nose on the left of the PNG), so the
//!   scene renders it with a fixed [`SPRITE_BASE_ROTATION`] offset of `-PI`
//!   — i.e. entity rotation = `heading - PI`. Art changes that face a
//!   different way only need that constant touched, never the physics.

use bevy::input::gamepad::Gamepad;
use bevy::prelude::*;
use std::f32::consts::PI;

// Shared steering-tighten helper (data layer owns it; physics mirrors it so
// the bare default and every derived rig agree exactly).
use crate::config::{HandlingMode, VehicleHandlingSettings};
use crate::surfaces::Surface;
use crate::vehicle_system::vehicle_arcade::tighten_lock_deg;

// Fixed yaw added to the physics heading so the sprite art (nose at -X)
// points along the direction of travel. Entity rotation = heading + this.
pub const SPRITE_BASE_ROTATION: f32 = -PI;

// Vehicle arcade speed is authored in px/s. This conversion makes vehicle
// caps line up with the top_speed_kmh values in vehicle data.
pub const PX_S_TO_KMH: f32 = 0.30;
// Legacy arcade acceleration values launch too quickly at the corrected
// speed scale; keep a smoother baseline and let the config tune it.
const ARCADE_ACCELERATION_SCALE: f32 = 0.12;
const ADVANCED_TIRE_ACCELERATION: f32 = 760.0;

// Arcade tuning knobs. One resource per game window (single truck).
//
// Every field is data-driven: vehicle XML files under `data/vehicles/`
// carry an optional `<arcade .../>` block (see `vehicle_arcade.rs`) that
// overrides these per vehicle; missing values fall back to the defaults
// below or derive from the sim `<physics>` block.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DriveParams {
    // Top forward speed, px/s.
    pub max_forward: f32,
    // Top reverse speed, px/s (positive number, applied negated).
    pub max_reverse: f32,
    // Throttle acceleration, px/s^2.
    pub accel: f32,
    // Braking (pushing against the current motion), px/s^2.
    pub brake: f32,
    // Constant rolling decay toward 0 with no input, px/s^2.
    pub rolling_drag: f32,
    // Speed-proportional drag with no input, 1/s.
    pub speed_drag: f32,
    // Wheelbase (front-to-rear axle distance), px. Sets the turning
    // geometry: radius = wheelbase / tan(steer_angle). Long = barge-like
    // (haulers), short = darty (kei cars). Derived from legacy `turn_rate`
    // when unstated so old `<arcade turn_rate="...">` files keep their
    // top-speed yaw.
    pub wheelbase: f32,
    // How fast the body velocity chases the rolling target, 1/s. High
    // (~12) = kart-glued, low (~4) = loose tail that slides then grips.
    pub lateral_grip: f32,
    // Speed below which steering fades out completely, px/s.
    pub steer_deadband: f32,
    // Speed (px/s) where steering grip saturates. Lower = twitchy at
    // parking speeds, higher = lazier low-speed turn-in.
    pub grip_ramp: f32,
    // 0..1 fraction of turn lost at top speed (high-speed stability).
    pub high_speed_fade: f32,
    // Road-wheel angle at full lock, rad. The wheels ramp toward
    // `input * max_steer_angle` instead of snapping there (see
    // `steer_speed`); yaw scales with the live angle, so turn-in is
    // progressive: 0° → 5° → … → lock, never 0° → lock in one frame.
    pub max_steer_angle: f32,
    // How fast the wheels wind toward *more* lock, rad/s.
    pub steer_speed: f32,
    // How fast the wheels unwind toward *less* lock, rad/s. Faster than
    // `steer_speed` (centering is spring-assisted): releasing the keys
    // glides back through 25° → 15° → 5° → 0° instead of snapping center.
    pub steer_return_speed: f32,
    // How fast the yaw rate chases its target, 1/s. A loaded truck swaps
    // ends slower than a runabout (mass-derived in the vehicle data), so
    // this is the "how heavy does this feel" knob.
    pub yaw_response: f32,
    // How much of the tyre budget shifts between the axles under hard
    // braking or acceleration, 0..1. 0 = no load transfer (the tyres
    // always have the same grip); 0.3 is roughly a real 60/40 car under
    // 1 g braking.
    pub load_transfer: f32,
}

impl Default for DriveParams {
    // Ram-2500-ish arcade feel: brisk but weighty, tighter than a semi,
    // lazier than a hatchback. Full lock (~44.3°, i.e. the historic 38°
    // tightened ~20% via the shared `TURN_TIGHTEN` idea — mirrors
    // `ArcadeSpec::default` so data and physics agree) in ~0.22 s, back to
    // center in ~0.15 s. Geometry (~108 px radius at full lock + full
    // grip) turns inside a typical intersection without a 3-point shuffle,
    // while `grip_ramp` still keeps crawl turn-in calm and `high_speed_fade`
    // keeps the top end stable.
    fn default() -> Self {
        DriveParams {
            max_forward: 460.0,
            max_reverse: 150.0,
            accel: 340.0,
            brake: 620.0,
            rolling_drag: 60.0,
            speed_drag: 1.8,
            wheelbase: 105.0,
            lateral_grip: 9.0,
            steer_deadband: 30.0,
            grip_ramp: 95.0,
            high_speed_fade: 0.35,
            max_steer_angle: (tighten_lock_deg(38.0) as f32).to_radians(),
            steer_speed: 200.0_f32.to_radians(),
            steer_return_speed: 300.0_f32.to_radians(),
            // A mid-weight pickup: it takes a moment to swap ends.
            yaw_response: 5.0,
            // Real-ish load transfer under braking.
            load_transfer: 0.3,
        }
    }
}

impl DriveParams {
    fn with_handling(self, handling: &VehicleHandlingSettings) -> Self {
        let mut tuned = self;
        tuned.max_forward *= handling.top_speed;
        tuned.max_reverse *= handling.top_speed;
        tuned.accel *= ARCADE_ACCELERATION_SCALE * handling.acceleration;
        tuned.brake *= handling.braking;
        tuned.steer_speed *= handling.steering;
        tuned.steer_return_speed *= handling.steering;
        tuned.max_steer_angle *= handling.steering;
        tuned.lateral_grip *= handling.grip;
        tuned.rolling_drag *= handling.coasting_deceleration;
        tuned.speed_drag *= handling.coasting_deceleration;
        tuned
    }
}

// Normalized driver intent for one frame: both axes in `[-1.0, 1.0]`.
// `throttle`: +1 = full gas, -1 = full brake/reverse.
// `steer`: +1 = full left, -1 = full right.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct DriveInput {
    pub throttle: f32,
    pub steer: f32,
}

impl DriveInput {
    // Snapshot the keyboard into a normalized input. WASD + arrows both
    // work; opposing keys cancel out.
    pub fn from_keys(keys: &ButtonInput<KeyCode>) -> Self {
        let down = |c: KeyCode| keys.pressed(c);
        let fwd = down(KeyCode::KeyW) || down(KeyCode::ArrowUp);
        let back = down(KeyCode::KeyS) || down(KeyCode::ArrowDown);
        let left = down(KeyCode::KeyA) || down(KeyCode::ArrowLeft);
        let right = down(KeyCode::KeyD) || down(KeyCode::ArrowRight);
        DriveInput {
            throttle: (fwd as i8 - back as i8) as f32,
            steer: (left as i8 - right as i8) as f32,
        }
    }
}

// The truck's kinematic state. A per-player `Component` living on the player
// entity (see `crate::players`): with 1 player this is the historic solo
// truck; with 2–4 each couch player owns one. The scene syncs each into its
// sprite transform, the overlay reads them for the readout, and
// [`DriveState::step`] stays pure math (dependency-free, unit-tested).
#[derive(Component, Debug, Default, Clone, Copy, PartialEq)]
pub struct DriveState {
    pub pos: Vec2,
    pub heading: f32,
    pub speed: f32,
    // Actual world velocity, px/s. Chases the kinematic rolling target
    // each frame at `lateral_grip` — the lag between `vel` and the nose
    // is what makes slides visible instead of on-rails rotation.
    pub vel: Vec2,
    // Live road-wheel angle, rad, signed (+ = left). Ramps toward the
    // driver's intent each frame (`steer_speed` winding on,
    // `steer_return_speed` unwinding) — this is what makes turn-in and
    // centering gradual instead of instant.
    pub steer_angle: f32,
    // Live yaw rate, rad/s. Chases the kinematic target with a time
    // constant (the vehicle's mass) instead of snapping to it, so a
    // loaded truck takes longer to swap ends than a runabout.
    pub yaw_rate: f32,
    // Last frame's longitudinal acceleration, px/s^2. Drives the load
    // transfer (braking loads the front axle, pulling power loads the
    // rear) with one frame of lag, the way a real suspension settles.
    pub accel_long: f32,
}

// Move `current` toward `target` by at most `max_step` (no overshoot).
fn move_toward(current: f32, target: f32, max_step: f32) -> f32 {
    let diff = target - current;
    if diff.abs() <= max_step {
        target
    } else {
        current + max_step * diff.signum()
    }
}

impl DriveState {
    // Advance the state by `dt` seconds. Pure: no Bevy systems involved,
    // so the whole driving feel is covered by the unit tests below.
    pub fn step(&mut self, input: DriveInput, params: &DriveParams, dt: f32) {
        self.step_internal(input, params, dt, None, Surface::default());
    }

    pub fn step_with_handling(
        &mut self,
        input: DriveInput,
        params: &DriveParams,
        dt: f32,
        handling: &VehicleHandlingSettings,
    ) {
        self.step_internal(
            input,
            &params.with_handling(handling),
            dt,
            Some(handling),
            Surface::default(),
        );
    }

    // The full model: driver intent + handling settings + the surface the
    // tyres are standing on.
    pub fn step_on(
        &mut self,
        input: DriveInput,
        params: &DriveParams,
        dt: f32,
        handling: &VehicleHandlingSettings,
        surface: Surface,
    ) {
        self.step_internal(
            input,
            &params.with_handling(handling),
            dt,
            Some(handling),
            surface,
        );
    }

    /// Advance a tracked rig from independent left/right track commands.
    /// Differential throttle produces yaw even at a standstill, enabling
    /// the in-place pivots ordinary wheeled steering cannot make.
    pub fn step_tracked_on(
        &mut self,
        tracks: crate::input::TrackInput,
        params: &DriveParams,
        dt: f32,
        handling: &VehicleHandlingSettings,
        surface: Surface,
        max_turn_rate: f32,
    ) {
        let left = if tracks.left.is_finite() {
            tracks.left.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let right = if tracks.right.is_finite() {
            tracks.right.clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let turn_rate = if max_turn_rate.is_finite() {
            max_turn_rate.clamp(0.1, 4.0)
        } else {
            1.0
        };
        self.yaw_rate = 0.0;
        self.step_on(
            DriveInput {
                throttle: (left + right) * 0.5,
                steer: 0.0,
            },
            params,
            dt,
            handling,
            surface,
        );
        if dt.is_finite() && dt > 0.0 {
            self.yaw_rate = (right - left) * 0.5 * turn_rate;
            self.heading = (self.heading + self.yaw_rate * dt).rem_euclid(std::f32::consts::TAU);
        }
    }

    fn step_internal(
        &mut self,
        input: DriveInput,
        params: &DriveParams,
        dt: f32,
        handling: Option<&VehicleHandlingSettings>,
        surface: Surface,
    ) {
        if dt <= 0.0 {
            return;
        }
        let throttle = input.throttle.clamp(-1.0, 1.0);
        let steer = input.steer.clamp(-1.0, 1.0);
        let advanced = handling.is_some_and(|h| h.mode == HandlingMode::Advanced);
        // Loose surfaces hold less grip (the tyres give up sooner) and
        // scrub off speed faster (rolling resistance).
        let surface_grip = surface.grip.clamp(0.2, 1.5);
        let surface_rolling = surface.rolling.clamp(0.5, 4.0);
        let tire_acceleration =
            ADVANCED_TIRE_ACCELERATION * handling.map_or(1.0, |h| h.grip) * surface_grip;
        let wheelbase = params.wheelbase.clamp(60.0, 300.0);
        let cornering_demand = self.speed.abs().powi(2) * self.steer_angle.tan().abs() / wheelbase;

        // --- Load transfer (Advanced) ---
        // Weight moves between the axles under braking (to the front) and
        // under power (to the rear). The shift follows the PREVIOUS
        // frame's acceleration, the way a real suspension settles.
        // Braking therefore lightens the rear axle (the tail steps out)
        // and loading the front gives the steering more bite.
        let load_shift = if advanced {
            (self.accel_long / tire_acceleration.max(1.0)).clamp(-1.0, 1.0)
                * params.load_transfer.clamp(0.0, 0.6)
        } else {
            0.0
        };
        let front_grip = (1.0 - load_shift).clamp(0.25, 1.75);
        let rear_grip = (1.0 + load_shift).clamp(0.25, 1.75);

        // The driven (rear) axle is what has to hold the car around a
        // corner, so it sets the traction budget.
        let rear_tire_limit = (tire_acceleration * rear_grip).max(1.0);
        let longitudinal_grip = if advanced && handling.is_some_and(|h| h.traction_control) {
            (1.0 - (cornering_demand / rear_tire_limit).powi(2))
                .max(0.0)
                .sqrt()
        } else {
            1.0
        };
        let braking_grip = if advanced && handling.is_some_and(|h| h.abs) {
            (1.0 - (cornering_demand / rear_tire_limit).powi(2))
                .max(0.0)
                .sqrt()
        } else {
            1.0
        };

        // --- Longitudinal: throttle / brake / coast ---
        let speed_before = self.speed;
        if throttle > 0.0 {
            if self.speed < 0.0 {
                // Rolling backwards while flooring it: brake first.
                self.speed = (self.speed + params.brake * throttle * dt * braking_grip).min(0.0);
            } else {
                self.speed = (self.speed + params.accel * throttle * dt * longitudinal_grip)
                    .min(params.max_forward);
            }
        } else if throttle < 0.0 {
            if self.speed > 0.0 {
                // Rolling forwards while holding S: brake toward standstill.
                self.speed = (self.speed + params.brake * throttle * dt * braking_grip).max(0.0);
            } else {
                self.speed = (self.speed + params.accel * throttle * dt * longitudinal_grip)
                    .max(-params.max_reverse);
            }
        } else {
            // Coasting: constant + proportional decay toward exactly 0.
            // Loose surfaces scrub off speed faster than tarmac.
            let decay =
                params.rolling_drag * surface_rolling + params.speed_drag * self.speed.abs();
            if self.speed > 0.0 {
                self.speed = (self.speed - decay * dt).max(0.0);
            } else {
                self.speed = (self.speed + decay * dt).min(0.0);
            }
        }
        // This frame's longitudinal acceleration (px/s^2) — the load
        // transfer reads it next frame.
        self.accel_long = (self.speed - speed_before) / dt;

        // --- Steering rack: wheels ramp toward the driver's intent ---
        // Full-left input targets +lock, full-right targets −lock, release
        // targets center. Unwinding (toward less deflection, spring-assisted)
        // is faster than winding on — so both turn-in AND centering glide
        // through intermediate angles instead of snapping.
        let max_lock = params.max_steer_angle.max(0.05);
        let target = steer * max_lock;
        let unwinding = target.abs() < self.steer_angle.abs();
        let rack_rate = if unwinding {
            params.steer_return_speed
        } else {
            params.steer_speed
        }
        .max(0.0);
        self.steer_angle =
            move_toward(self.steer_angle, target, rack_rate * dt).clamp(-max_lock, max_lock);

        // --- Lateral: kinematic bicycle with drift ---
        // Yaw comes from the LIVE front-wheel angle through the wheelbase:
        // yaw_rate = speed / L * tan(steer). Constant radius per lock
        // (no turn-on-a-dime), pivoting around the rear axle. Sign follows
        // `speed`, so reversing naturally counter-steers like a real car.
        // `grip_ramp` keeps crawl turn-in lazy, `high_speed_fade` keeps the
        // top end calm. Because yaw follows the wheel angle — not the raw
        // input — a half-wound rack yaws half as hard, and residual lock
        // keeps biting briefly after release.
        let pace = self.speed.abs();
        let mut yaw_target = 0.0;
        if pace > params.steer_deadband {
            let base = wheelbase;
            let ramp = params.grip_ramp.max(1.0);
            let fade = params.high_speed_fade.clamp(0.0, 0.9);
            let top = params.max_forward.max(1.0);
            let grip = (pace / ramp).min(1.0) * (1.0 - fade * (pace / top).min(1.0));
            yaw_target = self.speed / base * self.steer_angle.tan() * grip;
            if advanced {
                if handling.is_some_and(|h| h.stability_assist) {
                    let old_forward = Vec2::new(self.heading.cos(), self.heading.sin());
                    let old_side = Vec2::new(-old_forward.y, old_forward.x);
                    let slip_angle = self
                        .vel
                        .dot(old_side)
                        .atan2(self.vel.dot(old_forward).abs().max(1.0));
                    yaw_target -= slip_angle * 1.4;
                }
                // The rear axle has to hold the car around the corner, so
                // its grip is the ceiling — and it is the axle that
                // unloads under braking, so trail-braking steps the tail
                // out (and the stability assist has to catch it).
                let max_yaw_rate = rear_tire_limit / pace.max(1.0);
                yaw_target = yaw_target.clamp(-max_yaw_rate, max_yaw_rate);
            }
        }
        // The yaw rate chases its target instead of snapping to it: a
        // heavy vehicle takes longer to swap ends (the time constant
        // comes from the vehicle's mass).
        let response = params.yaw_response.clamp(0.5, 30.0);
        let blend = 1.0 - (-response * dt).exp();
        self.yaw_rate += (yaw_target - self.yaw_rate) * blend;
        let yaw_rate = self.yaw_rate;
        self.heading += yaw_rate * dt;

        // Rolling target for the vehicle CENTER (rear-axle no-slip +
        // rotation about it): v = speed * fwd + yaw_rate * lr * side,
        // with lr = L/2 (mid-mounted CoG). The `yaw_rate * lr` sideways
        // term is the slip angle — the nose points inside the velocity,
        // so the body visibly arcs around the rear wheels instead of
        // spinning on its center.
        let fwd = Vec2::new(self.heading.cos(), self.heading.sin());
        let side = Vec2::new(-fwd.y, fwd.x);
        let lr = wheelbase * 0.5;
        let target = fwd * self.speed + side * (yaw_rate * lr);
        if advanced {
            let grip_rate = params.lateral_grip.clamp(1.0, 30.0);
            let blend = 1.0 - (-grip_rate * dt).exp();
            let forward_speed = self.vel.dot(fwd);
            let lateral_speed = self.vel.dot(side);
            let forward_delta = (self.speed - forward_speed) * blend;
            // The front tyres hold the body: their grip is the ceiling
            // (they unload under hard acceleration, so the nose washes
            // out when you power out of a bend).
            let lateral_limit = tire_acceleration * front_grip;
            let lateral_delta =
                (target.dot(side) - lateral_speed).clamp(-lateral_limit * dt, lateral_limit * dt);
            self.vel =
                fwd * (forward_speed + forward_delta) + side * (lateral_speed + lateral_delta);
            self.pos += self.vel * dt;
            return;
        }
        // Drift: the body chases the rolling target at `lateral_grip`.
        // High grip ~= glued (lag ~1/grip seconds); low grip lets the
        // tail hang out through quick transitions, then regrip.
        let grip_rate = params.lateral_grip.clamp(1.0, 30.0);
        let blend = 1.0 - (-grip_rate * dt).exp();
        self.vel += (target - self.vel) * blend;

        // --- Integrate position along the (sliding) body velocity ---
        self.pos += self.vel * dt;
    }

    // Cosmetic dashboard conversion (overlay readout only).
    pub fn speed_kmh(&self) -> f32 {
        self.speed * PX_S_TO_KMH
    }
}

// Per-vehicle sprite tuning (set by the vehicle catalog on switch).
// `scale` multiplies the base truck size; `base_rotation` is added to the
// physics heading (default [`SPRITE_BASE_ROTATION`], correct for the
// nose-at-minus-X top-down art; side-view art can state its own offset
// via `<arcade sprite_rotation_deg="...">`).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct DriveVisual {
    pub scale: f32,
    pub base_rotation: f32,
    /// Vehicle collision footprint before the sprite scale is applied.
    /// Zero uses the legacy sprite-sized footprint.
    pub collision_size: Vec2,
}

impl Default for DriveVisual {
    fn default() -> Self {
        DriveVisual {
            scale: 1.0,
            base_rotation: SPRITE_BASE_ROTATION,
            collision_size: Vec2::ZERO,
        }
    }
}

// Headlight mount for the night driving light (see `crate::lighting`).
// A `Resource` (single truck) set by the vehicle catalog on switch from the
// def's `<arcade headlight_*>` attrs. `forward_px` is ahead of the vehicle
// center along travel (bumper-ish), `side_px` is lateral (+ = left of
// travel), `radius_px` is the cone throw, and the angles are the Firefly
// cone spread in degrees (inner hot core, outer falloff edge).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct HeadlightMount {
    pub forward_px: f32,
    pub side_px: f32,
    pub radius_px: f32,
    pub inner_deg: f32,
    pub outer_deg: f32,
}

impl Default for HeadlightMount {
    // Pickup-ish mount: cone starts just ahead of the bumper with a wide
    // long throw (~1000 px) so night driving sees the road, not the grille.
    fn default() -> Self {
        HeadlightMount {
            forward_px: 120.0,
            side_px: 0.0,
            radius_px: 1000.0,
            inner_deg: 42.0,
            outer_deg: 88.0,
        }
    }
}

// Marker for a player truck sprite, linked to its owning player slot so the
// sync system can push each car pose into the right picture. `With<PlayerTruck>`
// still matches every truck (lighting occluders, vehicle art sync).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerTruck {
    pub owner: crate::players::PlayerId,
}

// Bevy plugin: owns the shared [`DriveParams`] tuning resource and the
// per-frame per-player input -> physics -> sprite-transform chain. Bodies
// live on the player entities (see `crate::players`); the scene plugin
// (camera, ground, sprites) lives in `scene`; this one only drives.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct DrivePlugin;

impl Plugin for DrivePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DriveParams>()
            .init_resource::<DriveVisual>()
            .init_resource::<HeadlightMount>()
            .add_systems(
                Update,
                (drive_truck_system, sync_truck_transform_system).chain(),
            );
    }
}

// The player's body + their own rig: the driving params, the art offset
// and the headlight mount all come from THEIR vehicle.
type PlayerBodies<'w, 's> = Query<
    'w,
    's,
    (
        &'static crate::players::Player,
        &'static crate::players::PlayerInputSource,
        &'static crate::avatar::AvatarMode,
        &'static mut DriveState,
        Option<&'static crate::vehicles::PlayerVehicle>,
        Option<&'static crate::downed::Downed>,
    ),
    With<crate::players::Player>,
>;

// Step every driving player's car from their own controller. Paused while
// the Map Editor is open (its WASD pans the camera instead — driving
// straight into your fresh spline would be rude). `R` re-parks every
// driving player's car on their own spawn ring (solo: historic reset).
#[allow(clippy::too_many_arguments)]
fn drive_truck_system(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<(Entity, &Gamepad)>,
    params: Res<DriveParams>,
    catalog: Option<Res<crate::vehicles::VehicleCatalog>>,
    handling: Res<VehicleHandlingSettings>,
    mode: Option<Res<crate::map_editor::EditorMode>>,
    surfaces: Option<Res<crate::surfaces::SurfaceMap>>,
    surface_defs: Option<Res<crate::surfaces::SurfaceDefs>>,
    mut players: PlayerBodies,
) {
    if mode.as_ref().is_some_and(|m| m.active) {
        return;
    }
    if keys.just_pressed(KeyCode::KeyR) {
        let n = players.iter().count();
        for (player, _, _, mut state, _, _) in &mut players {
            let home = crate::players::spawn_pos(player.id.index(), n);
            *state = DriveState {
                pos: home,
                ..Default::default()
            };
        }
        return;
    }
    for (_, source, avatar, mut state, vehicle, downed) in &mut players {
        if avatar.on_foot() {
            continue;
        }
        // A player who is down cannot drive (see `crate::downed`).
        if downed.is_some() {
            state.speed = 0.0;
            state.vel = Vec2::ZERO;
            continue;
        }
        // Each player drives THEIR rig: the handling params come from the
        // player's own vehicle (a per-player component), falling back to
        // the game-wide default for a player whose vehicle has not been
        // seeded yet.
        let params = vehicle
            .as_ref()
            .map(|vehicle| vehicle.params)
            .unwrap_or(*params);
        // What are the tyres standing on? (Gravel and dirt hold less grip
        // and scrub off speed faster than tarmac — see `crate::surfaces`.)
        let surface = match (surfaces.as_ref(), surface_defs.as_ref()) {
            (Some(map), Some(defs)) => map.surface_at(state.pos, defs),
            _ => Surface::default(),
        };
        let is_tracked = vehicle
            .as_ref()
            .and_then(|vehicle| catalog.as_ref()?.get(&vehicle.id))
            .is_some_and(|entry| entry.tracked);
        if is_tracked {
            let turn_rate = vehicle
                .as_ref()
                .and_then(|vehicle| catalog.as_ref()?.get(&vehicle.id))
                .map(|entry| entry.track_turn_rate)
                .unwrap_or(1.0);
            state.step_tracked_on(
                crate::input::track_input_for(*source, &keys, &gamepads),
                &params,
                time.delta_secs(),
                &handling,
                surface,
                turn_rate,
            );
        } else {
            state.step_on(
                crate::input::drive_input_for(*source, &keys, &gamepads),
                &params,
                time.delta_secs(),
                &handling,
                surface,
            );
        }
    }
}

// Push each player entity's car pose into its own sprite transform
// (position + yaw with the per-vehicle art-facing offset). Runs after
// [`drive_truck_system`] (chained).
fn sync_truck_transform_system(
    players: Query<(
        &crate::players::Player,
        &DriveState,
        Option<&crate::vehicles::PlayerVehicle>,
    )>,
    visual: Res<DriveVisual>,
    mut query: Query<(&PlayerTruck, &mut Transform)>,
) {
    let poses: Vec<(crate::players::PlayerId, Vec2, f32, f32)> = players
        .iter()
        .map(|(p, s, vehicle)| {
            // Each rig faces its own way (the art offset is per vehicle).
            let base_rotation = vehicle
                .map(|vehicle| vehicle.visual.base_rotation)
                .unwrap_or(visual.base_rotation);
            (p.id, s.pos, s.heading, base_rotation)
        })
        .collect();
    for (truck, mut transform) in &mut query {
        if let Some((_, pos, heading, base_rotation)) =
            poses.iter().find(|(id, _, _, _)| *id == truck.owner)
        {
            transform.translation.x = pos.x;
            transform.translation.y = pos.y;
            transform.rotation = Quat::from_rotation_z(*heading + base_rotation);
        }
    }
}

#[cfg(test)]
mod drive_tests {
    use super::*;

    fn params() -> DriveParams {
        DriveParams::default()
    }

    fn gas() -> DriveInput {
        DriveInput {
            throttle: 1.0,
            steer: 0.0,
        }
    }

    #[test]
    fn differential_tracks_can_pivot_at_a_standstill() {
        let mut state = DriveState::default();
        let handling = VehicleHandlingSettings::default();
        state.step_tracked_on(
            crate::input::TrackInput {
                left: 1.0,
                right: -1.0,
            },
            &params(),
            0.1,
            &handling,
            Surface::default(),
            1.5,
        );
        assert_eq!(state.speed, 0.0);
        assert!((state.heading - (std::f32::consts::TAU - 0.15)).abs() < 1e-4);
    }

    #[test]
    fn accelerates_forward_up_to_max() {
        let mut s = DriveState::default();
        s.step(gas(), &params(), 10.0);
        assert!((s.speed - params().max_forward).abs() < 1e-4);
        assert!(s.pos.x > 0.0);
    }

    #[test]
    fn vehicle_speed_conversion_matches_authored_kilometres_per_hour() {
        let speedometer_state = DriveState {
            speed: 491.0,
            ..Default::default()
        };
        assert!((speedometer_state.speed_kmh() - 147.3).abs() < 0.01);

        let handling = VehicleHandlingSettings::default();
        let tuned = params().with_handling(&handling);
        assert_eq!(tuned.max_forward, params().max_forward);
        assert_eq!(tuned.accel, params().accel * ARCADE_ACCELERATION_SCALE);

        let coast_tuned = params().with_handling(&VehicleHandlingSettings {
            coasting_deceleration: 1.4,
            ..handling
        });
        assert_eq!(coast_tuned.rolling_drag, params().rolling_drag * 1.4);
        assert_eq!(coast_tuned.speed_drag, params().speed_drag * 1.4);

        let mut state = DriveState::default();
        for _ in 0..60 {
            state.step(gas(), &tuned, 1.0 / 60.0);
        }
        assert!(
            state.speed < 100.0,
            "one-second launch should stay well below the 460 px/s cap"
        );
    }

    #[test]
    fn advanced_handling_limits_cornering_force() {
        let params = params();
        let mut state = DriveState {
            speed: 500.0,
            vel: Vec2::new(500.0, 0.0),
            steer_angle: params.max_steer_angle,
            ..Default::default()
        };
        let settings = VehicleHandlingSettings {
            stability_assist: false,
            traction_control: false,
            ..default()
        };
        state.step_with_handling(
            DriveInput {
                throttle: 0.0,
                steer: 1.0,
            },
            &params,
            1.0 / 60.0,
            &settings,
        );
        let max_yaw = ADVANCED_TIRE_ACCELERATION / state.speed.abs();
        assert!(state.heading > 0.0);
        assert!(
            state.heading <= max_yaw / 60.0 + 1e-4,
            "cornering exceeded the tire-force limit: {}",
            state.heading
        );
    }

    #[test]
    fn traction_control_reduces_throttle_when_cornering_at_the_limit() {
        let params = params();
        let initial = DriveState {
            speed: 400.0,
            vel: Vec2::new(400.0, 0.0),
            steer_angle: params.max_steer_angle,
            ..Default::default()
        };
        let mut assisted = initial;
        let mut unassisted = initial;
        let mut settings = VehicleHandlingSettings {
            stability_assist: false,
            ..default()
        };
        assisted.step_with_handling(gas(), &params, 1.0 / 60.0, &settings);
        settings.traction_control = false;
        unassisted.step_with_handling(gas(), &params, 1.0 / 60.0, &settings);
        assert!(
            assisted.speed < unassisted.speed,
            "traction control should trade throttle for cornering grip"
        );
    }

    #[test]
    fn stability_assist_counters_yaw_when_vehicle_is_sliding() {
        let params = params();
        let initial = DriveState {
            speed: 300.0,
            vel: Vec2::new(300.0, 90.0),
            steer_angle: 0.3,
            ..Default::default()
        };
        let mut assisted = initial;
        let mut unassisted = initial;
        let settings = VehicleHandlingSettings {
            traction_control: false,
            abs: false,
            ..default()
        };
        assisted.step_with_handling(DriveInput::default(), &params, 0.1, &settings);
        let unassisted_settings = VehicleHandlingSettings {
            stability_assist: false,
            ..settings
        };
        unassisted.step_with_handling(DriveInput::default(), &params, 0.1, &unassisted_settings);
        assert!(
            assisted.heading < unassisted.heading,
            "stability assist should counter excess yaw while sliding"
        );
    }

    #[test]
    fn abs_preserves_cornering_grip_under_braking() {
        let params = params();
        let initial = DriveState {
            speed: 400.0,
            vel: Vec2::new(400.0, 0.0),
            steer_angle: params.max_steer_angle,
            ..Default::default()
        };
        let mut abs = initial;
        let mut no_abs = initial;
        let settings = VehicleHandlingSettings {
            traction_control: false,
            stability_assist: false,
            ..default()
        };
        abs.step_with_handling(
            DriveInput {
                throttle: -1.0,
                steer: 0.0,
            },
            &params,
            1.0 / 60.0,
            &settings,
        );
        let no_abs_settings = VehicleHandlingSettings {
            abs: false,
            ..settings
        };
        no_abs.step_with_handling(
            DriveInput {
                throttle: -1.0,
                steer: 0.0,
            },
            &params,
            1.0 / 60.0,
            &no_abs_settings,
        );
        assert!(
            abs.speed > no_abs.speed,
            "ABS should limit braking when the tires are already cornering"
        );
    }

    #[test]
    fn brakes_before_reversing_direction() {
        // Rolling backwards + full gas must brake toward 0, never jump
        // straight to forward motion in one step.
        let mut s = DriveState {
            speed: -50.0,
            ..Default::default()
        };
        s.step(gas(), &params(), 0.05);
        assert!(s.speed > -50.0 && s.speed <= 0.0);
    }

    #[test]
    fn reverse_caps_at_max_reverse() {
        let mut s = DriveState::default();
        let rev = DriveInput {
            throttle: -1.0,
            steer: 0.0,
        };
        s.step(rev, &params(), 10.0);
        assert!((s.speed + params().max_reverse).abs() < 1e-4);
    }

    #[test]
    fn coasts_to_a_stop() {
        let mut s = DriveState {
            speed: 200.0,
            ..Default::default()
        };
        let coast = DriveInput::default();
        s.step(coast, &params(), 10.0);
        assert_eq!(s.speed, 0.0);
    }

    #[test]
    fn no_steer_at_standstill() {
        let mut s = DriveState::default();
        let turn = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        s.step(turn, &params(), 1.0);
        assert!((s.heading).abs() < 1e-6);
    }

    #[test]
    fn steers_left_when_moving_forward() {
        let mut s = DriveState {
            speed: 200.0,
            ..Default::default()
        };
        let turn = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        // Short step: long coasts bleed speed below the steer deadband.
        s.step(turn, &params(), 0.1);
        assert!(s.heading > 0.0);
    }

    #[test]
    fn steering_flips_in_reverse() {
        // Same left input while reversing yaws the other way.
        let mut fwd = DriveState {
            speed: 200.0,
            ..Default::default()
        };
        let mut rev = DriveState {
            speed: -120.0,
            ..Default::default()
        };
        let turn = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        fwd.step(turn, &params(), 0.1);
        rev.step(turn, &params(), 0.1);
        assert!(fwd.heading > 0.0);
        assert!(rev.heading < 0.0);
    }

    #[test]
    fn steering_winds_gradually_not_instant() {
        // One frame of full lock must only *start* the rack moving —
        // 0° → ~3°, never 0° → full lock.
        let mut s = DriveState::default();
        let full_lock = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        s.step(full_lock, &params(), 1.0 / 60.0);
        let max = params().max_steer_angle;
        assert!(s.steer_angle > 0.0, "rack didn't move: {}", s.steer_angle);
        assert!(
            s.steer_angle < max,
            "rack snapped to lock: {} >= {max}",
            s.steer_angle
        );
    }

    #[test]
    fn steering_reaches_full_lock_when_held() {
        let mut s = DriveState::default();
        let full_lock = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        s.step(full_lock, &params(), 1.0);
        assert!(
            (s.steer_angle - params().max_steer_angle).abs() < 1e-4,
            "angle: {}",
            s.steer_angle
        );
    }

    #[test]
    fn steering_unwinds_gradually_on_release() {
        // Park the rack at full lock, release, and watch it glide home
        // through intermediate angles instead of snapping to center.
        let mut s = DriveState {
            steer_angle: params().max_steer_angle,
            ..Default::default()
        };
        let release = DriveInput::default();
        s.step(release, &params(), 1.0 / 60.0);
        assert!(
            s.steer_angle > 0.0 && s.steer_angle < params().max_steer_angle,
            "angle: {}",
            s.steer_angle
        );
        s.step(release, &params(), 1.0);
        assert_eq!(s.steer_angle, 0.0);
    }

    #[test]
    fn centering_beats_winding() {
        // Spring-assisted return is faster than winding on: fewer frames
        // lock → center than center → lock.
        fn frames_to(mut s: DriveState, input: DriveInput, done: impl Fn(f32) -> bool) -> u32 {
            let p = params();
            for i in 1..=600 {
                s.step(input, &p, 1.0 / 60.0);
                if done(s.steer_angle) {
                    return i;
                }
            }
            panic!("rack never arrived");
        }
        let lock = params().max_steer_angle;
        let wind = frames_to(
            DriveState::default(),
            DriveInput {
                throttle: 0.0,
                steer: 1.0,
            },
            |a| a >= lock,
        );
        let unwind = frames_to(
            DriveState {
                steer_angle: lock,
                ..Default::default()
            },
            DriveInput::default(),
            |a| a <= 0.0,
        );
        assert!(unwind < wind, "wind {wind} vs unwind {unwind}");
    }

    #[test]
    fn residual_lock_still_yaws_after_release() {
        // Yaw follows the *wheels*, not the fingers: with the rack still
        // half-wound and zero input, a moving truck keeps turning.
        let mut s = DriveState {
            speed: 200.0,
            steer_angle: params().max_steer_angle * 0.5,
            ..Default::default()
        };
        // Frame-sized step: the spring only unwinds part-way, so the
        // leftover lock still bites.
        s.step(DriveInput::default(), &params(), 1.0 / 60.0);
        assert!(s.steer_angle > 0.0, "rack snapped: {}", s.steer_angle);
        assert!(s.heading > 0.0, "heading: {}", s.heading);
    }

    #[test]
    fn sustained_lock_turns_hard() {
        // Held lock at pace produces a serious yaw rate (sanity: the
        // bicycle keeps the old arcade eagerness once wound up).
        let mut s = DriveState {
            speed: 400.0,
            ..Default::default()
        };
        let hold = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        for _ in 0..30 {
            s.step(hold, &params(), 1.0 / 60.0);
        }
        assert!(s.heading > 0.3, "heading: {}", s.heading);
    }

    #[test]
    fn default_geometry_turns_inside_intersections() {
        // Full lock + full grip: tight enough for an intersection U-turn
        // (~108 px after the 20% tighten pass — was ~134 px, and the old
        // ~171 px needed a 3-point shuffle), never a spin on the center dot.
        let p = params();
        let radius = p.wheelbase / p.max_steer_angle.tan();
        assert!(radius < 120.0, "radius {radius} still needs a 3-point turn");
        assert!(radius > 100.0, "radius {radius} is dime-turn territory");
    }

    #[test]
    fn turning_radius_follows_wheelbase_not_dime() {
        // Bicycle geometry: radius ~= wheelbase / tan(lock). At parking
        // crawl the circle must stay larger than the truck itself —
        // no spinning on the center dot.
        let mut p = params();
        // Hold pace constant for the geometry check (no coast-down).
        p.rolling_drag = 0.0;
        p.speed_drag = 0.0;
        let lock = p.max_steer_angle;
        let expected = p.wheelbase / lock.tan();
        assert!(expected > 100.0, "radius {expected} is dime-turn territory");
        // Short vs long wheelbase: same lock + pace, the hauler yaws less.
        // Pre-wound rack + frame steps so the unwind spring can't eat it.
        let wound = |speed: f32| DriveState {
            pos: Vec2::ZERO,
            heading: 0.0,
            speed,
            vel: Vec2::new(speed, 0.0),
            steer_angle: lock,
            ..Default::default()
        };
        let hold = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        let mut short = wound(150.0);
        let mut long = wound(150.0);
        let mut p_long = p;
        p_long.wheelbase = (p.wheelbase * 1.8).min(300.0);
        for _ in 0..30 {
            short.step(hold, &p, 1.0 / 60.0);
            long.step(hold, &p_long, 1.0 / 60.0);
        }
        assert!(short.heading > 0.0 && long.heading > 0.0);
        assert!(
            long.heading < short.heading,
            "long {} should yaw less than short {}",
            long.heading,
            short.heading
        );
    }

    #[test]
    fn velocity_points_inside_heading_in_turns() {
        // Slip angle: the body velocity sits inside the nose (rear-pivot
        // look), not glued exactly to the heading vector. Throttle held
        // so coast-down can't bleed pace to a crawl mid-turn.
        let mut s = DriveState {
            speed: 250.0,
            vel: Vec2::new(250.0, 0.0),
            ..Default::default()
        };
        let hold = DriveInput {
            throttle: 1.0,
            steer: 1.0,
        };
        for _ in 0..90 {
            s.step(hold, &params(), 1.0 / 60.0);
        }
        let fwd = Vec2::new(s.heading.cos(), s.heading.sin());
        let speed_along_nose = s.vel.dot(fwd);
        let lateral = (s.vel - fwd * speed_along_nose).length();
        assert!(speed_along_nose > 0.0, "vel {s:?} went backwards");
        assert!(lateral > 1.0, "no slip angle, still center-spinning: {s:?}");
        // Nose and velocity must roughly agree (no full drift-out). The lean
        // narrows toward top speed (slip ~ wheelbase/2 − speed/grip), and the
        // tighter baseline wheelbase reads ~1.4° there — still a visible
        // lean, just subtler than the old geometry's ~2°+.
        let slip_deg = (lateral / speed_along_nose.max(1.0)).atan().to_degrees();
        assert!(
            (1.0..=30.0).contains(&slip_deg),
            "slip {slip_deg}° should read as a lean, not a spin"
        );
    }

    #[test]
    fn tail_slides_then_regrips() {
        // Loose tail slides wider than a glued one through the same flick,
        // then both settle back onto the nose once straightened. Throttle
        // held so pace can't collapse mid-test.
        let flick = DriveInput {
            throttle: 1.0,
            steer: 1.0,
        };
        let run = |grip: f32| {
            let mut p = params();
            p.lateral_grip = grip;
            let mut s = DriveState {
                speed: 350.0,
                vel: Vec2::new(350.0, 0.0),
                ..Default::default()
            };
            for _ in 0..20 {
                s.step(flick, &p, 1.0 / 60.0);
            }
            let nose = Vec2::new(s.heading.cos(), s.heading.sin());
            let off = (s.vel.normalize_or_zero() - nose).length();
            (s, p, off)
        };
        let (_, _, loose) = run(3.0);
        let (_, _, glued) = run(12.0);
        assert!(
            loose > glued,
            "loose tail {loose} should slide wider than glued {glued}"
        );
        // Regrip: straighten a loose slider and watch it settle.
        let (mut s, p, _) = run(5.0);
        let straight = DriveInput {
            throttle: 1.0,
            steer: 0.0,
        };
        for _ in 0..180 {
            s.step(straight, &p, 1.0 / 60.0);
        }
        let nose2 = Vec2::new(s.heading.cos(), s.heading.sin());
        let aligned = s.vel.normalize_or_zero().dot(nose2);
        assert!(aligned > 0.98, "never regripped: {aligned}");
    }

    #[test]
    fn zero_dt_is_a_noop() {
        let mut s = DriveState {
            pos: Vec2::new(3.0, 4.0),
            heading: 1.0,
            speed: 100.0,
            ..Default::default()
        };
        let before = s;
        s.step(gas(), &params(), 0.0);
        assert_eq!(s, before);
    }

    // --- surfaces, load transfer and yaw inertia -------------------------

    // Drive the same corner on two surfaces and compare how much yaw the
    // tyres could produce.
    fn corner_yaw(surface: Surface) -> f32 {
        let p = params();
        let mut state = DriveState {
            speed: 300.0,
            vel: Vec2::new(300.0, 0.0),
            steer_angle: p.max_steer_angle,
            ..Default::default()
        };
        let settings = VehicleHandlingSettings {
            traction_control: false,
            stability_assist: false,
            abs: false,
            ..default()
        };
        let turn = DriveInput {
            throttle: 0.0,
            steer: 1.0,
        };
        for _ in 0..30 {
            state.step_on(turn, &p, 1.0 / 60.0, &settings, surface);
        }
        state.yaw_rate
    }

    #[test]
    fn loose_surfaces_hold_less_grip() {
        let tarmac = corner_yaw(Surface {
            grip: 1.0,
            rolling: 1.0,
        });
        let gravel = corner_yaw(Surface {
            grip: 0.8,
            rolling: 1.5,
        });
        assert!(
            gravel < tarmac,
            "gravel {gravel} should corner less than tarmac {tarmac}"
        );
        assert!(gravel > 0.0, "the truck should still turn on gravel");
    }

    #[test]
    fn loose_surfaces_scrub_off_speed_faster() {
        // Coasting on gravel (more rolling resistance) bleeds speed
        // faster than coasting on tarmac.
        let p = params();
        let settings = VehicleHandlingSettings::default();
        let coast = DriveInput::default();
        let run = |rolling: f32| {
            let mut s = DriveState {
                speed: 200.0,
                ..Default::default()
            };
            let surface = Surface { grip: 1.0, rolling };
            for _ in 0..60 {
                s.step_on(coast, &p, 1.0 / 60.0, &settings, surface);
            }
            s.speed
        };
        let tarmac = run(1.0);
        let rough = run(2.5);
        assert!(
            rough < tarmac,
            "rough ground should scrub speed ({rough} vs {tarmac})"
        );
        assert!(rough >= 0.0, "the speed never goes negative");
    }

    #[test]
    fn braking_shifts_grip_to_the_front_and_lightens_the_rear() {
        // Under braking the rear axle carries less weight, so the tyres
        // can hold less cornering force — the tail steps out.
        let p = params();
        let settings = VehicleHandlingSettings {
            traction_control: false,
            stability_assist: false,
            abs: false,
            ..default()
        };
        let turn = DriveInput {
            throttle: -1.0,
            steer: 1.0,
        };
        let mut state = DriveState {
            speed: 400.0,
            vel: Vec2::new(400.0, 0.0),
            steer_angle: p.max_steer_angle,
            ..Default::default()
        };
        // Settle the braking acceleration first.
        for _ in 0..10 {
            state.step_on(turn, &p, 1.0 / 60.0, &settings, Surface::default());
        }
        assert!(state.accel_long < 0.0, "braking should be negative");
        // The yaw ceiling now sits on the lightened rear axle.
        let rear_limit = ADVANCED_TIRE_ACCELERATION
            * (1.0 + state.accel_long / ADVANCED_TIRE_ACCELERATION * p.load_transfer);
        assert!(
            rear_limit < ADVANCED_TIRE_ACCELERATION,
            "the rear axle should be lighter under braking ({rear_limit})"
        );
    }

    #[test]
    fn heavy_vehicles_take_longer_to_swap_ends() {
        let p = params();
        let settings = VehicleHandlingSettings::default();
        let turn = DriveInput {
            throttle: 1.0,
            steer: 1.0,
        };
        let run = |response: f32| {
            let mut params = p;
            params.yaw_response = response;
            let mut s = DriveState {
                speed: 250.0,
                vel: Vec2::new(250.0, 0.0),
                ..Default::default()
            };
            for _ in 0..30 {
                s.step_on(turn, &params, 1.0 / 60.0, &settings, Surface::default());
            }
            s.yaw_rate
        };
        let light = run(12.0);
        let heavy = run(3.0);
        assert!(
            heavy < light,
            "heavy {heavy} should turn in slower than light {light}"
        );
        assert!(heavy > 0.0, "the truck should still turn");
    }

    #[test]
    fn mass_picks_the_yaw_response() {
        // A light runabout snaps around; a hauler takes a moment.
        assert!(
            crate::vehicles::yaw_response_for_mass(1000.0)
                > crate::vehicles::yaw_response_for_mass(9000.0)
        );
        // Garbage mass falls back to a mid-weight default.
        assert!(crate::vehicles::yaw_response_for_mass(f64::NAN) > 0.0);
        assert!(crate::vehicles::yaw_response_for_mass(-5.0) > 0.0);
    }

    #[test]
    fn kmh_scale_is_documented() {
        let s = DriveState {
            speed: 200.0,
            ..Default::default()
        };
        assert!((s.speed_kmh() - 200.0 * PX_S_TO_KMH).abs() < 1e-6);
    }
}
