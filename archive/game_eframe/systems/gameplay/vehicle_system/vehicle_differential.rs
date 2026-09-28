//! Vehicle differential helper (`vehicle_differential.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_differential.py`
//! (v1: type holder, detailed LSD/locker later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_s;

/// Extracted `<differential>` spec.
#[derive(Debug, Clone)]
pub struct DifferentialSpec {
    pub differential_type: String,
}

/// Extract the differential spec (defaults to open diff).
pub fn differential_spec(def: &VehicleDef) -> DifferentialSpec {
    let raw = def.block("differential");
    DifferentialSpec {
        differential_type: {
            let t = get_s(&raw, "type", "open");
            if t.trim().is_empty() {
                "open".to_string()
            } else {
                t
            }
        },
    }
}
