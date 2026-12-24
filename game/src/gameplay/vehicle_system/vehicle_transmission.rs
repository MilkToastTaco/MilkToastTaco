//! Vehicle transmission helper (`vehicle_transmission.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_transmission.py`
//! (v1: spec holder + gear estimate; real shift logic comes later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{get_f, get_s};

/// Extracted `<transmission>` spec.
#[derive(Debug, Clone)]
pub struct TransmissionSpec {
    pub gearbox_type: String,
    pub gears: i32,
}

/// Extract the `<transmission>` spec block.
pub fn transmission_spec(def: &VehicleDef) -> TransmissionSpec {
    let raw = def.block("transmission");
    let gears = get_f(&raw, "gears", 6.0) as i32;
    TransmissionSpec {
        gearbox_type: {
            let t = get_s(&raw, "type", "automatic");
            if t.trim().is_empty() {
                "automatic".to_string()
            } else {
                t
            }
        },
        gears: gears.max(1),
    }
}

/// Rough gear from speed fraction (1..gears, 1 at standstill).
pub fn estimate_gear(speed_ms: f64, def: &VehicleDef, top_speed_ms: f64) -> i32 {
    let spec = transmission_spec(def);
    if !speed_ms.is_finite() || !top_speed_ms.is_finite() {
        return 1;
    }
    let v = speed_ms.max(0.0);
    let top = if top_speed_ms > 0.0 {
        top_speed_ms
    } else {
        1.0
    };
    let frac = (v / top.max(0.001)).max(0.0).min(1.0);
    (1 + (frac * spec.gears as f64) as i32)
        .max(1)
        .min(spec.gears)
}
