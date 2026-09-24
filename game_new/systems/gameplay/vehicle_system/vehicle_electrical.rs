//! Vehicle electrical helper (`vehicle_electrical.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_electrical.py`
//! (v1: battery/voltage holder; ECU/lights later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Extracted `<electrical>` spec.
#[derive(Debug, Clone)]
pub struct ElectricalSpec {
    pub battery_ah: f64,
    pub voltage: f64,
}

/// Extract the electrical spec (battery capacity + voltage).
pub fn electrical_spec(def: &VehicleDef) -> ElectricalSpec {
    let raw = def.block("electrical");
    ElectricalSpec {
        battery_ah: get_f(&raw, "battery_ah", 60.0).max(0.0),
        voltage: get_f(&raw, "voltage", 12.0).max(0.0),
    }
}
