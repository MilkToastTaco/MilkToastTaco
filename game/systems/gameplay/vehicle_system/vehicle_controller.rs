//! Vehicle controller helper (`vehicle_controller.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_controller.py`:
//! validates/clamps driver inputs; steering nudges heading in `tick()`.

/// Clamped driver inputs: throttle/brake 0..1, steering -1..1.
#[derive(Debug, Clone, Copy)]
pub struct ClampedInputs {
    pub throttle: f64,
    pub brake: f64,
    pub steering: f64,
}

fn clamp_num(value: f64, lo: f64, hi: f64) -> f64 {
    if value.is_finite() {
        value.max(lo).min(hi)
    } else {
        0.0
    }
}

/// Clamp raw inputs (non-numbers become 0, mirroring Python grace).
pub fn clamp_inputs(throttle: f64, brake: f64, steering: f64) -> ClampedInputs {
    ClampedInputs {
        throttle: clamp_num(throttle, 0.0, 1.0),
        brake: clamp_num(brake, 0.0, 1.0),
        steering: clamp_num(steering, -1.0, 1.0),
    }
}

/// New heading after steering (vehicles need speed to turn).
pub fn heading_after_steer(
    heading_deg: f64,
    steering: f64,
    speed_ms: f64,
    dt_s: f64,
) -> f64 {
    if !heading_deg.is_finite()
        || !steering.is_finite()
        || !speed_ms.is_finite()
        || !dt_s.is_finite()
    {
        return 0.0;
    }
    let s = steering.max(-1.0).min(1.0);
    let v = speed_ms.max(0.0);
    let dt = dt_s.max(0.0);
    // Full lock turns ~45 deg/s at speed; scaled down near standstill.
    let agility = (v / 8.0).min(1.0);
    (heading_deg + s * 45.0 * agility * dt) % 360.0
}
