//! Vehicle engine helper (`vehicle_engine.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_engine.py`: ratings
//! derived from the engine simulator. Every reported figure is COMPUTED by
//! [`super::vehicle_engine_sim`] from physical inputs; the old hardcoded
//! `power_kw`/`torque_nm`/`fuel_per_hour_full` attributes survive only as a
//! legacy fallback for data without displacement (and for electric motors).

use super::vehicle_defs::VehicleDef;
use super::vehicle_engine_sim as sim;

/// Simulator-driven engine spec (same keys as the Python `engine_spec`).
#[derive(Debug, Clone)]
pub struct EngineSpec {
    pub power_kw: f64,
    pub power_hp: f64,
    pub torque_nm: f64,
    pub displacement_cc: f64,
    pub cylinders: i32,
    pub compression_ratio: f64,
    pub idle_rpm: f64,
    pub redline_rpm: f64,
    pub fuel_per_hour_full: f64,
    pub bsfc_gpkwh: f64,
    pub bmep_bar: f64,
    pub bte: f64,
    pub rated_rpm: f64,
    pub peak_torque_rpm: f64,
    pub coolant_load_kw: f64,
    pub stroke_mm: f64,
    pub fuel_limited: bool,
    pub engine_source: String,
}

/// Extract the engine spec from a loaded def (simulator-driven; turbo boost
/// is applied separately by [`super::vehicle_turbo`]).
pub fn engine_spec(def: &VehicleDef) -> EngineSpec {
    let s = sim::simulate(def);
    EngineSpec {
        power_kw: s.power_kw,
        power_hp: s.power_hp,
        torque_nm: s.torque_nm,
        displacement_cc: s.displacement_cc,
        cylinders: s.cylinders,
        compression_ratio: s.compression_ratio,
        idle_rpm: s.idle_rpm,
        redline_rpm: s.redline_rpm,
        fuel_per_hour_full: s.fuel_per_hour_full,
        bsfc_gpkwh: s.bsfc_gpkwh,
        bmep_bar: s.bmep_bar,
        bte: s.bte,
        rated_rpm: s.rated_rpm,
        peak_torque_rpm: s.peak_torque_rpm,
        coolant_load_kw: s.coolant_load_kw,
        stroke_mm: s.stroke_mm,
        fuel_limited: s.fuel_limited,
        engine_source: s.source,
    }
}

/// Usable power in kW: rated * clamped throttle, 0 when off.
pub fn power_output_kw(def: &VehicleDef, throttle: f64, engine_on: bool) -> f64 {
    if !engine_on {
        return 0.0;
    }
    let t = if throttle.is_finite() {
        throttle.max(0.0).min(1.0)
    } else {
        0.0
    };
    engine_spec(def).power_kw * t
}

/// Fuel burn in L/h: idle trickle + full-load rate * throttle.
/// `fuel_penalty_pct` (turbo thirst, 0 = NA) scales the whole rate.
pub fn fuel_rate_l_per_h(
    def: &VehicleDef,
    throttle: f64,
    engine_on: bool,
    fuel_penalty_pct: f64,
) -> f64 {
    if !engine_on {
        return 0.0;
    }
    let spec = engine_spec(def);
    let t = if throttle.is_finite() {
        throttle.max(0.0).min(1.0)
    } else {
        0.0
    };
    let penalty = if fuel_penalty_pct.is_finite() {
        fuel_penalty_pct.max(0.0)
    } else {
        0.0
    };
    let idle = spec.fuel_per_hour_full * 0.05; // idling sips ~5% of full load
    (idle + spec.fuel_per_hour_full * t) * (1.0 + penalty / 100.0)
}
