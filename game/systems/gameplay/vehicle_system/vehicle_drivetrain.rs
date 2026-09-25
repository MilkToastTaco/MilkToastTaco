//! Vehicle drivetrain helper (`vehicle_drivetrain.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_drivetrain.py`
//! (v1: layout + efficiency factor).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{get_f, get_s};

/// Extracted `<drivetrain>` spec.
#[derive(Debug, Clone)]
pub struct DrivetrainSpec {
    pub layout: String,
    pub efficiency: f64,
}

/// Extract the `<drivetrain>` spec block (layout, efficiency).
pub fn drivetrain_spec(def: &VehicleDef) -> DrivetrainSpec {
    let raw = def.block("drivetrain");
    DrivetrainSpec {
        layout: {
            let l = get_s(&raw, "layout", "fwd");
            if l.trim().is_empty() {
                "fwd".to_string()
            } else {
                l
            }
        },
        efficiency: get_f(&raw, "efficiency", 0.9).max(0.1).min(1.0),
    }
}
