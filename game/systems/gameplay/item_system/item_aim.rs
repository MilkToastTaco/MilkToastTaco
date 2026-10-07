//! Aim math (`item_aim.rs`).
//!
//! Where the held gun points. The Bevy bridge feeds either the mouse (world
//! cursor minus walker pos) or the gamepad right stick; everything here is
//! plain `(x, y)` tuples so the math stays unit-testable without a window.
//!
//! Conventions (same world as driving/walking):
//! - Angles are radians, `0.0` = +X, positive = counter-clockwise.
//! - The gun art points LEFT (`-X`, i.e. angle PI) as drawn, so the sprite
//!   rotation is `aim - PI` (see [`gun_rotation_for_aim`]).
//! - The gun orbits the walker: its sprite sits at [`muzzle_pos`] half-way
//!   out, bullets spawn at the full muzzle offset (see `item_projectile`).

use std::f32::consts::PI;

/// Resting-thumb slop for the right stick: shorter vectors keep the old aim.
pub const AIM_STICK_DEADZONE: f32 = 0.25;

/// Aim angle from a world-space delta (cursor minus walker pos).
/// None when the delta is ~zero (cursor exactly on the walker — keep old aim).
pub fn aim_from_world_delta(dx: f32, dy: f32) -> Option<f32> {
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    if dx * dx + dy * dy < 1e-6 {
        return None;
    }
    Some(dy.atan2(dx))
}

/// Aim angle from a right-stick deflection (`-1..1` each).
/// None inside the deadzone (keep the old aim so the gun doesn't snap).
pub fn aim_from_stick(x: f32, y: f32, deadzone: f32) -> Option<f32> {
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let dz = deadzone.max(0.0);
    if x * x + y * y < dz * dz {
        return None;
    }
    Some(y.atan2(x))
}

/// Gun sprite center for `aim`: the walker pos plus half the muzzle offset
/// along the aim dir (the gun orbits the player as the aim swings around).
/// Garbage in reads as the walker pos (never NaN out).
pub fn muzzle_pos(
    player_x: f32,
    player_y: f32,
    aim: f32,
    muzzle_offset: f32,
) -> (f32, f32) {
    if !player_x.is_finite() || !player_y.is_finite() || !aim.is_finite() {
        return (player_x, player_y);
    }
    let offset = muzzle_offset.max(0.0);
    (
        player_x + aim.cos() * offset,
        player_y + aim.sin() * offset,
    )
}

/// Right-hand perpendicular of an aim bearing (Y-up, CCW-positive world:
/// facing +X, right is -Y; facing +Y, right is +X).
pub fn right_of_aim(aim: f32) -> (f32, f32) {
    (aim.sin(), -aim.cos())
}

/// Gun hold position: `forward` px out along the aim bearing plus `side` px
/// to the shooter's RIGHT (see [`right_of_aim`]) — the gun rides at the hip
/// instead of the chest, orbiting the walker as the aim swings around.
/// Garbage in reads as the walker pos (never NaN out).
pub fn gun_hold_pos(
    player_x: f32,
    player_y: f32,
    aim: f32,
    forward: f32,
    side: f32,
) -> (f32, f32) {
    if !player_x.is_finite() || !player_y.is_finite() || !aim.is_finite() {
        return (player_x, player_y);
    }
    let forward = if forward.is_finite() { forward.max(0.0) } else { 0.0 };
    let side = if side.is_finite() { side } else { 0.0 };
    let (rx, ry) = right_of_aim(aim);
    (
        player_x + aim.cos() * forward + rx * side,
        player_y + aim.sin() * forward + ry * side,
    )
}

/// Muzzle tip for a held gun: `forward` px further along the aim bearing
/// from the hold position (bullets spawn here so they leave the gun's nose,
/// not the walker's chest).
pub fn muzzle_tip_pos(hold_x: f32, hold_y: f32, aim: f32, forward: f32) -> (f32, f32) {
    if !hold_x.is_finite() || !hold_y.is_finite() || !aim.is_finite() {
        return (hold_x, hold_y);
    }
    let forward = if forward.is_finite() { forward.max(0.0) } else { 0.0 };
    (
        hold_x + aim.cos() * forward,
        hold_y + aim.sin() * forward,
    )
}

/// Sprite `rotation.z` for the gun art, which points LEFT as drawn:
/// `aim - PI` (aim right = spin the art half a turn).
pub fn gun_rotation_for_aim(aim: f32) -> f32 {
    if !aim.is_finite() {
        return 0.0;
    }
    aim - PI
}

#[cfg(test)]
mod item_aim_tests {
    use super::*;
    use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

    #[test]
    fn world_delta_points_where_pushed() {
        assert!((aim_from_world_delta(10.0, 0.0).unwrap() - 0.0).abs() < 1e-6);
        assert!((aim_from_world_delta(0.0, 10.0).unwrap() - FRAC_PI_2).abs() < 1e-6);
        assert!((aim_from_world_delta(-5.0, 0.0).unwrap().abs() - std::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn zero_delta_keeps_old_aim() {
        assert!(aim_from_world_delta(0.0, 0.0).is_none());
        assert!(aim_from_world_delta(f32::NAN, 1.0).is_none());
    }

    #[test]
    fn stick_deadzone_keeps_old_aim() {
        assert!(aim_from_stick(0.1, 0.0, AIM_STICK_DEADZONE).is_none());
        let aim = aim_from_stick(0.0, 1.0, AIM_STICK_DEADZONE).unwrap();
        assert!((aim - FRAC_PI_2).abs() < 1e-6);
        assert!(aim_from_stick(f32::INFINITY, 0.0, AIM_STICK_DEADZONE).is_none());
    }

    #[test]
    fn muzzle_sits_out_along_aim() {
        let (x, y) = muzzle_pos(100.0, 50.0, 0.0, 40.0);
        assert!((x - 140.0).abs() < 1e-4 && (y - 50.0).abs() < 1e-4);
        let (x, y) = muzzle_pos(0.0, 0.0, FRAC_PI_2, 40.0);
        assert!(x.abs() < 1e-4 && (y - 40.0).abs() < 1e-4);
        // Diagonal: full offset length along the bearing.
        let (x, y) = muzzle_pos(0.0, 0.0, FRAC_PI_4, 40.0);
        assert!(((x * x + y * y).sqrt() - 40.0).abs() < 1e-3);
    }

    #[test]
    fn gun_art_rotation_compensates_left_facing() {
        // Aiming right (+X) spins the left-facing art half a turn.
        assert!((gun_rotation_for_aim(0.0) - -PI).abs() < 1e-6);
        // Aiming left keeps the art as drawn.
        assert!(gun_rotation_for_aim(PI).abs() < 1e-6);
    }

    #[test]
    fn gun_rides_off_to_the_right() {
        // Facing +X: right is -Y, so the hold drops below the walker.
        let (x, y) = gun_hold_pos(100.0, 50.0, 0.0, 20.0, 14.0);
        assert!((x - 120.0).abs() < 1e-4, "x: {x}");
        assert!((y - 36.0).abs() < 1e-4, "y: {y}");
        // Facing +Y: right is +X, so the hold shifts east.
        let (x, y) = gun_hold_pos(0.0, 0.0, FRAC_PI_2, 20.0, 14.0);
        assert!((x - 14.0).abs() < 1e-4, "x: {x}");
        assert!((y - 20.0).abs() < 1e-4, "y: {y}");
    }

    #[test]
    fn muzzle_tip_leaves_the_gun_nose() {
        let (hx, hy) = gun_hold_pos(0.0, 0.0, 0.0, 21.0, 14.0);
        let (tx, ty) = muzzle_tip_pos(hx, hy, 0.0, 21.0);
        // Full 42px forward along aim, 14px right of the walker.
        assert!((tx - 42.0).abs() < 1e-4, "x: {tx}");
        assert!((ty + 14.0).abs() < 1e-4, "y: {ty}");
    }
}
