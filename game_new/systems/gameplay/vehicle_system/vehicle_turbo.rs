//! Vehicle turbo/supercharger helper (`vehicle_turbo.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_turbo.py`: a fitted
//! turbo scales the engine's rated power/torque and adds a fuel-burn
//! penalty. v1 arcade mapping: the power boost scales acceleration in
//! `tick()` via `physics::step(power_scale)`; top speed stays drag-limited.

use super::vehicle_defs::VehicleDef;
use super::vehicle_engine::engine_spec;
use super::vehicle_spec::{get_f, get_s};

/// Extracted `<turbo>` spec (zeros when no turbo fitted).
#[derive(Debug, Clone)]
pub struct TurboSpec {
    pub kind: String,
    pub power_boost_pct: f64,
    pub torque_boost_pct: f64,
    pub fuel_penalty_pct: f64,
    pub redline_shift_rpm: f64,
}

/// Extract the `<turbo>` spec block.
pub fn turbo_spec(def: &VehicleDef) -> TurboSpec {
    let raw = def.block("turbo");
    TurboSpec {
        kind: {
            let k = get_s(&raw, "kind", "turbo");
            if k.trim().is_empty() {
                "turbo".to_string()
            } else {
                k
            }
        },
        power_boost_pct: get_f(&raw, "power_boost_pct", 0.0).max(0.0),
        torque_boost_pct: get_f(&raw, "torque_boost_pct", 0.0).max(0.0),
        fuel_penalty_pct: get_f(&raw, "fuel_penalty_pct", 0.0).max(0.0),
        redline_shift_rpm: get_f(&raw, "redline_shift_rpm", 0.0).max(0.0),
    }
}

/// True when a turbo/supercharger part (or inline boost) is fitted.
pub fn has_turbo(def: &VehicleDef) -> bool {
    if def.part_key("turbo").is_some() {
        return true;
    }
    let spec = turbo_spec(def);
    spec.power_boost_pct > 0.0 || spec.torque_boost_pct > 0.0
}

/// Acceleration multiplier from the power boost (1.0 = naturally aspirated).
pub fn power_scale(def: &VehicleDef) -> f64 {
    1.0 + turbo_spec(def).power_boost_pct / 100.0
}

/// Extra fuel-burn percent from forcing more air (and fun) in.
pub fn fuel_penalty_pct(def: &VehicleDef) -> f64 {
    turbo_spec(def).fuel_penalty_pct
}

/// Rated engine power after the boost (dashboards + tests).
pub fn effective_power_kw(def: &VehicleDef) -> f64 {
    engine_spec(def).power_kw * power_scale(def)
}

/// Rated engine torque after the boost.
pub fn effective_torque_nm(def: &VehicleDef) -> f64 {
    engine_spec(def).torque_nm * (1.0 + turbo_spec(def).torque_boost_pct / 100.0)
}
