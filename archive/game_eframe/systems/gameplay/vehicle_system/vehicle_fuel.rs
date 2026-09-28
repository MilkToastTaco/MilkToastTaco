//! Vehicle fuel helper (`vehicle_fuel.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_fuel.py`: tank
//! capacity/type + consume/refuel math.
//!
//! Energy units are type-dependent: combustion fuels are measured in
//! litres (`L`), electrics in kilowatt-hours (`kWh` — energy capacity,
//! i.e. battery size; power is already reported in kW by the engine
//! helpers). The sim math itself is unit-agnostic, so `capacity`/`level`
//! just flow through; only parsing (which attribute to read) and display
//! (which unit label to show) branch on the fuel type.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{get_f, get_s};

/// Display/parse unit for a fuel type id (`"electric"` -> `"kWh"`,
/// everything else -> `"L"`). Case-insensitive; unknown types are fuel.
pub fn fuel_unit_for(fuel_type: &str) -> &'static str {
    if fuel_type.trim().eq_ignore_ascii_case("electric") {
        "kWh"
    } else {
        "L"
    }
}

/// True when the fuel type stores energy as charge rather than liquid.
pub fn is_electric(fuel_type: &str) -> bool {
    fuel_unit_for(fuel_type) == "kWh"
}

/// Extracted `<fuel>` spec block.
#[derive(Debug, Clone)]
pub struct FuelSpec {
    /// Energy capacity in [`FuelSpec::unit`] (`L` or `kWh`).
    pub capacity: f64,
    /// Display unit for [`FuelSpec::capacity`] (`"L"` or `"kWh"`).
    pub unit: String,
    pub fuel_type: String,
    /// Consumption per 100 km in [`FuelSpec::unit`].
    pub usage_per_100km: f64,
}

/// Extract the `<fuel>` spec block (capacity, type, usage).
///
/// Electrics prefer `capacity_kwh` / `usage_kwh_per_100km` but fall back
/// to the legacy `capacity_l` / `usage_l_per_100km` attributes (whose
/// values are then interpreted as kWh) so old data files keep parsing.
pub fn fuel_spec(def: &VehicleDef) -> FuelSpec {
    let fuel = def.block("fuel");
    let fuel_type = {
        let t = get_s(&fuel, "type", "petrol");
        if t.trim().is_empty() {
            "petrol".to_string()
        } else {
            t
        }
    };
    let unit = fuel_unit_for(&fuel_type).to_string();
    if is_electric(&fuel_type) {
        // `contains_key` (not a default sentinel): an explicitly authored
        // zero must stay zero rather than falling through to the legacy key.
        let capacity = if fuel.contains_key("capacity_kwh") {
            get_f(&fuel, "capacity_kwh", 50.0)
        } else {
            get_f(&fuel, "capacity_l", 50.0)
        };
        let usage = if fuel.contains_key("usage_kwh_per_100km") {
            get_f(&fuel, "usage_kwh_per_100km", 8.0)
        } else {
            get_f(&fuel, "usage_l_per_100km", 8.0)
        };
        FuelSpec {
            capacity: capacity.max(0.0),
            unit,
            fuel_type,
            usage_per_100km: usage.max(0.0),
        }
    } else {
        FuelSpec {
            capacity: get_f(&fuel, "capacity_l", 50.0).max(0.0),
            unit,
            fuel_type,
            usage_per_100km: get_f(&fuel, "usage_l_per_100km", 8.0).max(0.0),
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gameplay::vehicle_system::vehicle_parts::PartRegistry;
    use crate::gameplay::vehicle_system::vehicle_defs::VehicleDefs;
    use std::sync::Arc;

    fn def_from_xml(xml: &str) -> VehicleDef {
        let warn: crate::gameplay::vehicle_system::vehicle_parts::WarnSink =
            Arc::new(|_: String| {});
        let parts = PartRegistry::new(warn.clone());
        let mut defs = VehicleDefs::new(warn);
        let dir = std::env::temp_dir().join(format!(
            "mtt_fuel_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("v.xml");
        std::fs::write(&file, xml).expect("write xml");
        // Load the single file directly: the directory branch only scans
        // `<family>/*.xml` subfolders, which a temp dir doesn't have.
        defs.load(&file, &parts, true);
        let def = defs
            .defs
            .values()
            .next()
            .expect("one def parsed")
            .clone();
        let _ = std::fs::remove_dir_all(&dir);
        def
    }

    #[test]
    fn electric_prefers_kwh_keys() {
        let def = def_from_xml(
            r#"<vehicle id="ev" name="EV"><fuel capacity_kwh="15" type="electric" usage_kwh_per_100km="13.5" /></vehicle>"#,
        );
        let spec = fuel_spec(&def);
        assert_eq!(spec.unit, "kWh");
        assert_eq!(spec.fuel_type, "electric");
        assert!((spec.capacity - 15.0).abs() < 1e-9);
        assert!((spec.usage_per_100km - 13.5).abs() < 1e-9);
    }

    #[test]
    fn electric_falls_back_to_legacy_litre_keys() {
        let def = def_from_xml(
            r#"<vehicle id="ev" name="EV"><fuel capacity_l="15" type="electric" usage_l_per_100km="13.5" /></vehicle>"#,
        );
        let spec = fuel_spec(&def);
        assert_eq!(spec.unit, "kWh");
        assert!((spec.capacity - 15.0).abs() < 1e-9);
        assert!((spec.usage_per_100km - 13.5).abs() < 1e-9);
    }

    #[test]
    fn combustion_stays_litres() {
        let def = def_from_xml(
            r#"<vehicle id="ice" name="ICE"><fuel capacity_l="60" type="diesel" usage_l_per_100km="9.5" /></vehicle>"#,
        );
        let spec = fuel_spec(&def);
        assert_eq!(spec.unit, "L");
        assert!((spec.capacity - 60.0).abs() < 1e-9);
        assert!((spec.usage_per_100km - 9.5).abs() < 1e-9);
    }

    #[test]
    fn unit_mapping() {
        assert_eq!(fuel_unit_for("electric"), "kWh");
        assert_eq!(fuel_unit_for(" Electric "), "kWh");
        assert_eq!(fuel_unit_for("petrol"), "L");
        assert_eq!(fuel_unit_for("diesel"), "L");
        assert_eq!(fuel_unit_for("unobtainium"), "L");
    }
}
