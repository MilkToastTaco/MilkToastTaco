//! Vehicle fuel helper (`vehicle_fuel.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_fuel.py`: tank
//! capacity/type + consume/refuel math.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{get_f, get_s};

/// Extracted `<fuel>` spec block.
#[derive(Debug, Clone)]
pub struct FuelSpec {
    pub capacity_l: f64,
    pub fuel_type: String,
    pub usage_l_per_100km: f64,
}

/// Extract the `<fuel>` spec block (capacity, type, usage).
pub fn fuel_spec(def: &VehicleDef) -> FuelSpec {
    let fuel = def.block("fuel");
    FuelSpec {
        capacity_l: get_f(&fuel, "capacity_l", 50.0).max(0.0),
        fuel_type: {
            let t = get_s(&fuel, "type", "petrol");
            if t.trim().is_empty() {
                "petrol".to_string()
            } else {
                t
            }
        },
        usage_l_per_100km: get_f(&fuel, "usage_l_per_100km", 8.0).max(0.0),
    }
}

/// Burn fuel for `dt` seconds; never goes below 0.
pub fn consume(fuel_l: f64, rate_l_per_h: f64, dt_s: f64) -> f64 {
    if !fuel_l.is_finite() || !rate_l_per_h.is_finite() || !dt_s.is_finite() {
        return fuel_l.max(0.0);
    }
    (fuel_l - rate_l_per_h.max(0.0) * dt_s.max(0.0) / 3600.0).max(0.0)
}

/// Add fuel, clamped to `[0, capacity]`. Negative amounts are ignored.
pub fn refuel(fuel_l: f64, amount_l: f64, capacity_l: f64) -> f64 {
    if !amount_l.is_finite() || !capacity_l.is_finite() || !fuel_l.is_finite() {
        return fuel_l.max(0.0);
    }
    (fuel_l.max(0.0) + amount_l.max(0.0)).max(0.0).min(capacity_l.max(0.0))
}

/// Tank level as 0..100 (0 when capacity is 0).
pub fn fuel_pct(fuel_l: f64, capacity_l: f64) -> f64 {
    if !capacity_l.is_finite() || capacity_l <= 0.0 || !fuel_l.is_finite() {
        return 0.0;
    }
    (fuel_l / capacity_l * 100.0).max(0.0).min(100.0)
}

/// True when the tank is empty (engine cannot run).
pub fn is_starved(fuel_l: f64) -> bool {
    !fuel_l.is_finite() || fuel_l <= 0.0
}
