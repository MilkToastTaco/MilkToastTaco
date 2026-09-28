//! Vehicle wheels helper (`vehicle_wheels.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_wheels.py`
//! (v1: count + radius holder).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Extracted `<wheels>` spec.
#[derive(Debug, Clone)]
pub struct WheelsSpec {
    pub count: i32,
    pub radius_m: f64,
}

/// Extract the `<wheels>` spec block.
pub fn wheels_spec(def: &VehicleDef) -> WheelsSpec {
    let raw = def.block("wheels");
    WheelsSpec {
        count: (get_f(&raw, "count", 4.0) as i32).max(1),
        radius_m: get_f(&raw, "radius_m", 0.33).max(0.1),
    }
}
