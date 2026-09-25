//! Vehicle physics helper (`vehicle_physics.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_physics.py`: v1 arcade
//! kinematics (no rigid bodies yet) — believable straight-line accel/brake
//! + top speed so `tick()` can move vehicles around.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Extracted `<physics>` spec (mass, top speed, accel, brake).
#[derive(Debug, Clone)]
pub struct PhysicsSpec {
    pub mass_kg: f64,
    pub top_speed_ms: f64,
    pub accel_ms2: f64,
    pub brake_ms2: f64,
}

/// Extract the `<physics>` spec block (code defaults when absent).
pub fn physics_spec(def: &VehicleDef) -> PhysicsSpec {
    let phys = def.block("physics");
    PhysicsSpec {
        mass_kg: get_f(&phys, "mass_kg", 1500.0).max(1.0),
        top_speed_ms: (get_f(&phys, "top_speed_kmh", 150.0) / 3.6).max(0.0),
        accel_ms2: get_f(&phys, "accel_ms2", 5.0).max(0.0),
        brake_ms2: get_f(&phys, "brake_ms2", 10.0).max(0.0),
    }
}

/// Advance speed; returns `(new_speed_ms, distance_m)`.
///
/// - Throttle accelerates toward top speed (drag tapers near the top).
/// - Brake decelerates hard; with no input the vehicle coasts down slowly.
/// - Engine off (or starved): no throttle force, only coast/brake.
/// - `power_scale` (turbo boost, 1.0 = NA) multiplies the accel term only;
///   top speed stays drag-limited.
/// - `mass_factor` (cargo weight, 1.0 = empty) scales accel AND braking.
pub fn step(
    speed_ms: f64,
    throttle: f64,
    brake: f64,
    engine_on: bool,
    def: &VehicleDef,
    dt_s: f64,
    power_scale: f64,
    mass_factor: f64,
) -> (f64, f64) {
    let spec = physics_spec(def);
    if !dt_s.is_finite() || !speed_ms.is_finite() {
        return (0.0, 0.0);
    }
    let dt = dt_s.max(0.0);
    let mut v = speed_ms;
    let t = throttle.clamp(0.0, 1.0);
    let b = brake.clamp(0.0, 1.0);
    let top = spec.top_speed_ms;
    let scale = if power_scale.is_finite() {
        power_scale.max(0.0)
    } else {
        1.0
    };
    let mass = if mass_factor.is_finite() {
        mass_factor.max(0.05).min(1.0)
    } else {
        1.0
    };
    if engine_on && t > 0.0 && v < top {
        // Taper: full accel at standstill, ~10% left at top speed.
        let taper = 1.0 - 0.9 * (if top > 0.0 { v.max(0.0) / top } else { 1.0 });
        v += spec.accel_ms2 * t * taper.max(0.0) * scale * mass * dt;
        v = v.min(top);
    }
    // Brakes always work (even engine-off — they're mechanical).
    v -= spec.brake_ms2 * b * mass * dt;
    // Coast drag when neither pedal is pressed.
    if t <= 0.0 && b <= 0.0 && v != 0.0 {
        let drag = v.abs().min(0.6 * dt).copysign(v);
        v -= drag;
    }
    if v < 0.0 {
        v = 0.0; // v1: no reverse yet
    }
    (v, v * dt)
}

/// Move a position along a heading (degrees, 0 = +x).
pub fn move_pos(pos: [f64; 3], heading_deg: f64, distance_m: f64) -> [f64; 3] {
    if !heading_deg.is_finite() || !distance_m.is_finite() {
        return [0.0, 0.0, 0.0];
    }
    let rad = heading_deg.to_radians();
    [
        pos[0] + rad.cos() * distance_m,
        pos[1] + rad.sin() * distance_m,
        pos[2],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def() -> VehicleDef {
        VehicleDef::default()
    }

    #[test]
    fn accel_moves_and_brake_stops() {
        let (v, d) = step(0.0, 1.0, 0.0, true, &def(), 1.0, 1.0, 1.0);
        assert!(v > 0.0 && d > 0.0);
        let (v2, _) = step(v, 0.0, 1.0, true, &def(), 10.0, 1.0, 1.0);
        assert_eq!(v2, 0.0);
    }
}
