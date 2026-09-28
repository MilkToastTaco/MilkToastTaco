//! Vehicle brakes helper (`vehicle_brakes.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_brakes.py`
//! (v1: ABS/bias holders; per-wheel temps later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Extracted `<brakes>` spec.
#[derive(Debug, Clone)]
pub struct BrakesSpec {
    pub abs: bool,
    pub bias_front: f64,
}

/// Extract the brakes spec (abs on/off, front bias).
pub fn brakes_spec(def: &VehicleDef) -> BrakesSpec {
    let raw = def.block("brakes");
    BrakesSpec {
        abs: raw
            .get("abs")
            .map(|v| v.as_bool())
            .unwrap_or(true),
        bias_front: get_f(&raw, "bias_front", 0.6).max(0.0).min(1.0),
    }
}
