//! Vehicle suspension helper (`vehicle_suspension.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_suspension.py`
//! (v1: type holder, geometry/travel later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_s;

/// Extracted `<suspension>` spec.
#[derive(Debug, Clone)]
pub struct SuspensionSpec {
    pub suspension_type: String,
}

/// Extract the suspension spec (defaults to a generic setup).
pub fn suspension_spec(def: &VehicleDef) -> SuspensionSpec {
    let raw = def.block("suspension");
    SuspensionSpec {
        suspension_type: {
            let t = get_s(&raw, "type", "generic");
            if t.trim().is_empty() {
                "generic".to_string()
            } else {
                t
            }
        },
    }
}
