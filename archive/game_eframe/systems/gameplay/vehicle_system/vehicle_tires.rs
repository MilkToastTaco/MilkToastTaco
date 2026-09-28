//! Vehicle tires helper (`vehicle_tires.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_tires.py`
//! (v1: kind + grip factor holder; per-surface grip, wear, temperature,
//! pressure come later).

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{get_f, get_s};

/// Extracted `<tires>` spec.
#[derive(Debug, Clone)]
pub struct TiresSpec {
    pub kind: String,
    pub grip: f64,
}

/// Extract the `<tires>` spec block.
pub fn tires_spec(def: &VehicleDef) -> TiresSpec {
    let raw = def.block("tires");
    TiresSpec {
        kind: {
            let k = get_s(&raw, "kind", "road");
            if k.trim().is_empty() {
                "road".to_string()
            } else {
                k
            }
        },
        grip: get_f(&raw, "grip", 1.0).max(0.1).min(2.0),
    }
}
