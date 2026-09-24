//! Vehicle steering helper (`vehicle_steering.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_steering.py`
//! (v1: ratio holder; ackermann geometry later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Extracted `<steering>` spec.
#[derive(Debug, Clone)]
pub struct SteeringSpec {
    pub ratio: f64,
}

/// Extract the steering spec (ratio only in v1).
pub fn steering_spec(def: &VehicleDef) -> SteeringSpec {
    let raw = def.block("steering");
    SteeringSpec {
        ratio: get_f(&raw, "ratio", 15.0).max(1.0),
    }
}
