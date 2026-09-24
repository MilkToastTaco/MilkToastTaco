//! MTT engine simulator (`vehicle_engine_sim.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_engine_sim.py`:
//! formula-based combustion model. Every reported figure (peak torque,
//! rated power, redline, idle, fuel burn, coolant load) is DERIVED from
//! physical inputs — displacement, bore/stroke (or the crankshaft part),
//! compression ratio, fuel type, boost, and the fitted sub-component parts
//! (starter, crankshaft, injectors, pistons, radiator).
//!
//! Model (4-stroke Otto/Diesel, deliberately simple and documented):
//! - Ideal Otto efficiency from compression ratio: eta = 1 - r^(1-gamma).
//! - Brake thermal efficiency = eta * combustion factor (per fuel) *
//!   injector efficiency * piston thermal bonus * (1 - friction losses).
//! - Air per cycle = displacement * air density * volumetric efficiency
//!   (VE = base * boost_ratio * tuning). Fuel per cycle = air / (AFR*lambda).
//! - BMEP = energy-per-cycle * BTE / displacement; torque = BMEP*V/(4*pi).
//! - Torque curve: VE falls off quadratically above peak-torque rpm and
//!   friction (FMEP) rises with rpm. Power(rpm) = T(rpm)*rpm/9549.
//! - Redline from mean-piston-speed limit: N = MPS*30000/stroke_mm
//!   (explicit redline_rpm always wins).
//! - BSFC = 3.6e6/(BTE*LHV) g/kWh; fuel burn follows from power.
//! - Coolant: waste heat = fuel thermal - brake power, ~32% to coolant;
//!   radiator capacity vs that load sets equilibrium temperature.
//!
//! Electric motors (`fuel_type="electric"`, zero displacement) bypass
//! combustion and report their stated ratings (`source="electric"`).
//!
//! Nothing here fails on bad data — garbage in, code defaults out.

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::{SpecMap, get_f, get_s};

/// Sea-level air density for the air-mass calc.
pub const RHO_AIR_KG_M3: f64 = 1.2;
/// Fraction of waste heat rejected to coolant.
pub const COOLANT_SHARE: f64 = 0.32;
/// Ambient air temperature for the thermal model.
pub const AMBIENT_C: f64 = 15.0;
/// Coolant regulates to at least this when running.
pub const THERMOSTAT_C: f64 = 88.0;
/// Sustained equilibrium above this = overheat damage.
pub const OVERHEAT_C: f64 = 118.0;

fn block(def: &VehicleDef, name: &str) -> SpecMap {
    def.block(name)
}

/// Fuel property row (diesel when unknown-but-combustion, else petrol —
/// unknown strings fall back to petrol, never fail).
#[derive(Debug, Clone, Copy)]
pub struct FuelProps {
    pub afr: f64,
    pub lhv_j_kg: f64,
    pub rho_kg_l: f64,
    pub gamma: f64,
    pub lambda_full: f64,
    pub mps_limit: f64,
    pub ve_base: f64,
    pub combust_k: f64,
    pub droop: f64,
    pub pow_frac: f64,
    pub tq_frac: f64,
    pub idle_base: f64,
}

pub fn fuel_props(fuel_type: &str) -> FuelProps {
    match fuel_type.trim().to_lowercase().as_str() {
        "diesel" => FuelProps {
            afr: 14.5,
            lhv_j_kg: 42.8e6,
            rho_kg_l: 0.85,
            gamma: 1.35,
            lambda_full: 1.40,
            mps_limit: 10.0,
            ve_base: 0.82,
            combust_k: 0.68,
            droop: 0.32,
            pow_frac: 0.80,
            tq_frac: 0.50,
            idle_base: 600.0,
        },
        _ => FuelProps {
            afr: 14.7,
            lhv_j_kg: 44.0e6,
            rho_kg_l: 0.745,
            gamma: 1.32,
            lambda_full: 0.88,
            mps_limit: 21.0,
            ve_base: 0.95,
            combust_k: 0.62,
            droop: 0.15,
            pow_frac: 0.90,
            tq_frac: 0.55,
            idle_base: 750.0,
        },
    }
}

fn engine_fuel(def: &VehicleDef) -> FuelProps {
    fuel_props(&get_s(&block(def, "engine"), "fuel_type", "petrol"))
}

/// True when this engine is an electric motor (explicit
/// `fuel_type="electric"` only — a legacy combustion block without
/// displacement must fall through to the legacy path, never the motor one).
pub fn is_electric(def: &VehicleDef) -> bool {
    get_s(&block(def, "engine"), "fuel_type", "")
        .trim()
        .to_lowercase()
        == "electric"
}

/// Effective stroke in mm: crankshaft part > engine attr > bore estimate
/// (square-cylinder assumption, within ~15% of real strokes).
pub fn stroke_mm(def: &VehicleDef) -> f64 {
    let crank = block(def, "crankshaft");
    let v = get_f(&crank, "stroke_mm", 0.0);
    if v > 0.0 {
        return v;
    }
    let eng = block(def, "engine");
    let v = get_f(&eng, "stroke_mm", 0.0);
    if v > 0.0 {
        return v;
    }
    let disp_cc = get_f(&eng, "displacement_cc", 2000.0).max(1.0);
    let cyls = get_f(&eng, "cylinders", 4.0).max(1.0) as i32 as f64;
    let v_cyl_m3 = (disp_cc / 1000.0 / cyls) / 1000.0;
    ((4.0 * v_cyl_m3 / std::f64::consts::PI).powf(1.0 / 3.0) * 1000.0).max(20.0)
}

/// Rated redline: explicit rating wins, else piston-speed limit.
pub fn redline_rpm(def: &VehicleDef) -> f64 {
    let eng = block(def, "engine");
    let explicit = get_f(&eng, "redline_rpm", 0.0);
    if explicit >= 1000.0 {
        return explicit;
    }
    let crank = block(def, "crankshaft");
    let fuel = engine_fuel(def);
    let mut mps = get_f(&crank, "max_piston_speed_mps", 0.0);
    if mps <= 0.0 {
        mps = fuel.mps_limit;
    }
    (mps * 30000.0 / stroke_mm(def).max(20.0)).max(1000.0)
}

/// Idle: explicit wins, else fuel base scaled up for few cylinders.
pub fn idle_rpm(def: &VehicleDef) -> f64 {
    let eng = block(def, "engine");
    let explicit = get_f(&eng, "idle_rpm", 0.0);
    if explicit > 0.0 {
        return explicit;
    }
    let fuel = engine_fuel(def);
    let cyls = get_f(&eng, "cylinders", 4.0).max(1.0) as i32;
    // Big multi-cylinder engines idle low and smooth; thumpers need revs.
    let mut idle = fuel.idle_base * (1.0 - 0.03 * (cyls - 4).max(0) as f64);
    if cyls <= 2 {
        idle += 250.0;
    }
    if cyls == 1 {
        idle += 100.0;
    }
    idle
}

/// BTE breakdown: Otto ideal * real-cycle * sub-part modifiers.
pub struct BteInfo {
    pub bte: f64,
    pub otto: f64,
    pub compression_ratio: f64,
}

pub fn brake_thermal_eff(def: &VehicleDef) -> BteInfo {
    let eng = block(def, "engine");
    let fuel = engine_fuel(def);
    let pistons = block(def, "pistons");
    let injectors = block(def, "injectors");
    let crank = block(def, "crankshaft");
    let mut ratio = get_f(&eng, "compression_ratio", 10.0).max(4.0);
    ratio += get_f(&pistons, "compression_delta", 0.0);
    ratio = ratio.max(4.0).min(24.0);
    let otto = 1.0 - ratio.powf(1.0 - fuel.gamma);
    let mut bte = otto * fuel.combust_k;
    bte *= 1.0 + get_f(&injectors, "efficiency_bonus_pct", 0.0) / 100.0;
    bte *= 1.0 + get_f(&pistons, "thermal_bonus_pct", 0.0) / 100.0;
    let friction = (get_f(&crank, "friction_pct", 0.0)
        + get_f(&pistons, "friction_pct", 0.0))
        / 100.0;
    bte *= (1.0 - friction.max(0.0)).max(0.5);
    BteInfo {
        bte: bte.max(0.05).min(0.55),
        otto,
        compression_ratio: ratio,
    }
}

/// VE at an rpm: base * boost * tuning, drooping toward redline.
pub fn volumetric_eff(def: &VehicleDef, rpm: f64) -> f64 {
    let eng = block(def, "engine");
    let fuel = engine_fuel(def);
    let mut ve = fuel.ve_base * get_f(&eng, "volumetric_efficiency", 1.0).max(0.5);
    ve *= get_f(&eng, "boost_ratio", 1.0).max(1.0);
    if rpm > 0.0 {
        let red = redline_rpm(def);
        let tq_rpm = red * fuel.tq_frac;
        if rpm > tq_rpm && red > tq_rpm {
            let frac = ((rpm - tq_rpm) / (red - tq_rpm)).min(1.0);
            ve *= 1.0 - fuel.droop * frac * frac;
        }
    }
    ve.max(0.2)
}

/// Brake mean effective pressure (bar) at an rpm, before friction.
pub fn bmep_bar(def: &VehicleDef, rpm: f64) -> f64 {
    let fuel = engine_fuel(def);
    let bte = brake_thermal_eff(def).bte;
    let energy_per_m3_air =
        RHO_AIR_KG_M3 * fuel.lhv_j_kg / (fuel.afr * fuel.lambda_full);
    energy_per_m3_air * bte * volumetric_eff(def, rpm) / 1e5
}

/// Friction + pumping losses as mean effective pressure (bar).
pub fn friction_mep_bar(rpm: f64) -> f64 {
    0.6 + 0.12 * rpm.max(0.0) / 1000.0
}

/// Net shaft torque (Nm) at an rpm: gas torque minus friction.
pub fn torque_at_rpm(def: &VehicleDef, rpm: f64) -> f64 {
    let disp_m3 = get_f(&block(def, "engine"), "displacement_cc", 0.0) / 1e6;
    if disp_m3 <= 0.0 {
        return 0.0;
    }
    let net_bar = bmep_bar(def, rpm) - friction_mep_bar(rpm);
    (net_bar * 1e5 * disp_m3 / (4.0 * std::f64::consts::PI)).max(0.0)
}

/// One torque-curve sample.
#[derive(Debug, Clone)]
pub struct CurvePoint {
    pub rpm: f64,
    pub torque_nm: f64,
    pub power_kw: f64,
}

/// Torque/power sweep from idle to redline (for dyno + `engine_info`).
pub fn torque_curve(def: &VehicleDef, points: usize) -> Vec<CurvePoint> {
    if is_electric(def) {
        return Vec::new();
    }
    let (lo, hi) = (idle_rpm(def), redline_rpm(def));
    let pts = points.max(2).min(50);
    (0..pts)
        .map(|i| {
            let rpm = lo + (hi - lo) * i as f64 / (pts - 1) as f64;
            let tq = torque_at_rpm(def, rpm);
            CurvePoint {
                rpm: (rpm * 10.0).round() / 10.0,
                torque_nm: (tq * 10.0).round() / 10.0,
                power_kw: ((tq * rpm / 9549.0) * 10.0).round() / 10.0,
            }
        })
        .collect()
}

/// Max fuel delivery (L/h) from the injector part, `None` = adequate.
pub fn injector_cap_l_per_h(def: &VehicleDef) -> Option<f64> {
    let flow = get_f(&block(def, "injectors"), "flow_cc_min", 0.0);
    if flow <= 0.0 {
        return None;
    }
    // Total flow at 85% duty cycle, converted to L/h.
    Some(flow * 60.0 / 1000.0 * 0.85)
}

/// Full engine report. `source` is `sim` (physics), `legacy` (hardcoded
/// fallback) or `electric` (motor ratings). Never fails on bad data.
#[derive(Debug, Clone)]
pub struct EngineSim {
    pub source: String,
    pub power_kw: f64,
    pub power_hp: f64,
    pub torque_nm: f64,
    pub rated_torque_nm: f64,
    pub displacement_cc: f64,
    pub cylinders: i32,
    pub compression_ratio: f64,
    pub idle_rpm: f64,
    pub redline_rpm: f64,
    pub fuel_per_hour_full: f64,
    pub bsfc_gpkwh: f64,
    pub bmep_bar: f64,
    pub bte: f64,
    pub otto_eff: f64,
    pub peak_torque_rpm: f64,
    pub rated_rpm: f64,
    pub fuel_limited: bool,
    pub coolant_load_kw: f64,
    pub stroke_mm: f64,
    pub fuel_type: String,
}

pub fn simulate(def: &VehicleDef) -> EngineSim {
    let eng = block(def, "engine");
    if is_electric(def) {
        let power = get_f(&eng, "power_kw", 35.0).max(0.0);
        return EngineSim {
            source: "electric".to_string(),
            power_kw: power,
            power_hp: power * 1.35962,
            torque_nm: get_f(&eng, "torque_nm", 0.0).max(0.0),
            rated_torque_nm: 0.0,
            displacement_cc: 0.0,
            cylinders: 0,
            compression_ratio: 0.0,
            idle_rpm: get_f(&eng, "idle_rpm", 0.0).max(0.0),
            redline_rpm: get_f(&eng, "redline_rpm", 6000.0).max(1000.0),
            fuel_per_hour_full: get_f(&eng, "fuel_per_hour_full", 10.0).max(0.0),
            bsfc_gpkwh: 0.0,
            bmep_bar: 0.0,
            bte: 0.0,
            otto_eff: 0.0,
            peak_torque_rpm: 0.0,
            rated_rpm: 0.0,
            fuel_limited: false,
            coolant_load_kw: 0.0,
            stroke_mm: 0.0,
            fuel_type: "electric".to_string(),
        };
    }
    let disp_cc = get_f(&eng, "displacement_cc", 0.0);
    if disp_cc <= 0.0 {
        // Legacy fallback: physics needs displacement; hardcoded ratings
        // (or code defaults) keep old/partial data simulating.
        let power = get_f(&eng, "power_kw", 80.0).max(0.0);
        return EngineSim {
            source: "legacy".to_string(),
            power_kw: power,
            power_hp: power * 1.35962,
            torque_nm: get_f(&eng, "torque_nm", 0.0).max(0.0),
            rated_torque_nm: 0.0,
            displacement_cc: 0.0,
            cylinders: get_f(&eng, "cylinders", 0.0).max(0.0) as i32,
            compression_ratio: get_f(&eng, "compression_ratio", 0.0).max(0.0),
            idle_rpm: get_f(&eng, "idle_rpm", 800.0).max(0.0),
            redline_rpm: get_f(&eng, "redline_rpm", 6000.0).max(1000.0),
            fuel_per_hour_full: get_f(&eng, "fuel_per_hour_full", 10.0).max(0.0),
            bsfc_gpkwh: 0.0,
            bmep_bar: 0.0,
            bte: 0.0,
            otto_eff: 0.0,
            peak_torque_rpm: 0.0,
            rated_rpm: 0.0,
            fuel_limited: false,
            coolant_load_kw: 0.0,
            stroke_mm: 0.0,
            fuel_type: get_s(&eng, "fuel_type", "petrol"),
        };
    }
    let fuel = engine_fuel(def);
    let red = redline_rpm(def);
    let idle = idle_rpm(def);
    let tq_rpm = red * fuel.tq_frac;
    let rated_rpm = red * fuel.pow_frac;
    let peak_tq = torque_at_rpm(def, tq_rpm);
    let rated_tq = torque_at_rpm(def, rated_rpm);
    let mut power = rated_tq * rated_rpm / 9549.0;
    let bte_info = brake_thermal_eff(def);
    let bsfc = 3.6e9 / (bte_info.bte * fuel.lhv_j_kg); // g/kWh
    let mut fuel_full = bsfc * power / (fuel.rho_kg_l * 1000.0); // L/h
    let mut limited = false;
    let (mut peak_tq, mut rated_tq) = (peak_tq, rated_tq);
    if let Some(cap) = injector_cap_l_per_h(def) {
        if fuel_full > cap && cap > 0.0 {
            let scale = cap / fuel_full;
            power *= scale;
            peak_tq *= scale;
            rated_tq *= scale;
            fuel_full = cap;
            limited = true;
        }
    }
    // Coolant load at rated power: waste heat share to coolant (kW).
    let fuel_thermal_kw = fuel_full * fuel.rho_kg_l * fuel.lhv_j_kg / 3.6e6;
    let coolant_kw = COOLANT_SHARE * (fuel_thermal_kw - power).max(0.0);
    EngineSim {
        source: "sim".to_string(),
        power_kw: power,
        power_hp: power * 1.35962,
        torque_nm: peak_tq,
        rated_torque_nm: rated_tq,
        displacement_cc: disp_cc,
        cylinders: get_f(&eng, "cylinders", 0.0).max(0.0) as i32,
        compression_ratio: bte_info.compression_ratio,
        idle_rpm: idle,
        redline_rpm: red,
        fuel_per_hour_full: fuel_full,
        bsfc_gpkwh: bsfc,
        bmep_bar: bmep_bar(def, tq_rpm),
        bte: bte_info.bte,
        otto_eff: bte_info.otto,
        peak_torque_rpm: tq_rpm,
        rated_rpm,
        fuel_limited: limited,
        coolant_load_kw: coolant_kw,
        stroke_mm: stroke_mm(def),
        fuel_type: get_s(&eng, "fuel_type", "petrol"),
    }
}

/// Radiator capacity: fitted part wins, else auto-sized stock (1.35x the
/// engine's own rated coolant load, so a stock engine never overheats but a
/// swapped-in monster — or a tiny aftermarket radiator — can).
#[derive(Debug, Clone)]
pub struct CoolingSpec {
    pub rejection_kw: f64,
    pub kw_per_c: f64,
    pub coolant_l: f64,
    pub thermal_mass_kj_c: f64,
}

pub fn cooling_spec(def: &VehicleDef) -> CoolingSpec {
    let sim = simulate(def);
    let rad = block(def, "radiator");
    let mut rejection = get_f(&rad, "rejection_kw", 0.0);
    if rejection <= 0.0 {
        rejection = (sim.coolant_load_kw * 1.35).max(5.0);
    }
    let mut coolant_l = get_f(&rad, "coolant_l", 0.0);
    if coolant_l <= 0.0 {
        coolant_l = 2.2 * (sim.displacement_cc / 1000.0).max(0.5) + 2.0;
    }
    CoolingSpec {
        rejection_kw: rejection,
        kw_per_c: rejection / 50.0, // rated at a 50C coolant-ambient delta
        coolant_l,
        // Coolant ~3.5 kJ/L/C plus ~60 kJ/C of iron.
        thermal_mass_kj_c: coolant_l * 3.5 + 60.0,
    }
}

/// Advance coolant temperature by `dt` seconds.
///
/// Sub-stepped Euler (5 s slices): the game loop ticks small `dt`, but
/// dashboards call `tick(600+)` — one giant step would overshoot equilibrium
/// by hundreds of degrees. Sub-stepping keeps any `dt` stable.
pub fn coolant_step(
    temp_c: f64,
    heat_in_kw: f64,
    def: &VehicleDef,
    dt_s: f64,
    engine_damage: f64,
) -> f64 {
    if !temp_c.is_finite() || !heat_in_kw.is_finite() || !dt_s.is_finite() {
        return if temp_c.is_finite() {
            temp_c
        } else {
            AMBIENT_C
        };
    }
    let spec = cooling_spec(def);
    let clog = 1.0 - 0.5 * engine_damage.max(0.0).min(100.0) / 100.0;
    let mass = spec.thermal_mass_kj_c.max(1.0);
    let heat = heat_in_kw.max(0.0);
    let dt = dt_s.max(0.0);
    let mut temp = temp_c;
    let mut remaining = dt;
    while remaining > 0.0 {
        let h = remaining.min(5.0);
        remaining -= h;
        let flow = if heat > 0.0 && temp < THERMOSTAT_C {
            0.1
        } else {
            1.0
        };
        let rejection = spec.kw_per_c * (temp - AMBIENT_C).max(0.0) * clog * flow;
        temp += (heat - rejection) * h / mass;
        temp = temp.max(AMBIENT_C - 10.0).min(150.0);
    }
    temp
}

/// Steady-state coolant temp at a throttle (thermostat floor applies).
pub fn equilibrium_temp_c(def: &VehicleDef, throttle: f64, engine_damage: f64) -> f64 {
    let sim = simulate(def);
    let spec = cooling_spec(def);
    let t = if throttle.is_finite() {
        throttle.max(0.0).min(1.0)
    } else {
        1.0
    };
    let clog = 1.0 - 0.5 * engine_damage.max(0.0).min(100.0) / 100.0;
    let heat = sim.coolant_load_kw * t;
    if spec.kw_per_c * clog <= 0.0 {
        return 150.0;
    }
    THERMOSTAT_C.max(AMBIENT_C + heat / (spec.kw_per_c * clog))
}

/// Cranking check: fitted starter vs displacement-derived demand.
/// No starter block = stock built-in (adequate).
#[derive(Debug, Clone)]
pub struct StarterSpec {
    pub ok: bool,
    pub required_kw: f64,
    pub fitted_kw: f64,
    pub reason: String,
}

pub fn starter_spec(def: &VehicleDef) -> StarterSpec {
    let sim = simulate(def);
    let st = block(def, "starter");
    let fitted_kw = get_f(&st, "cranking_kw", 0.0);
    if sim.source == "electric" || (fitted_kw <= 0.0 && st.is_empty()) {
        return StarterSpec {
            ok: true,
            required_kw: 0.0,
            fitted_kw: 0.0,
            reason: "stock starter".to_string(),
        };
    }
    let disp_l = sim.displacement_cc.max(0.0) / 1000.0;
    let per_l = if sim.fuel_type == "diesel" {
        0.45
    } else {
        0.28
    };
    let required = disp_l * per_l;
    if fitted_kw <= 0.0 {
        return StarterSpec {
            ok: true,
            required_kw: required,
            fitted_kw: 0.0,
            reason: "stock starter".to_string(),
        };
    }
    let ok = fitted_kw >= required * 0.85;
    StarterSpec {
        ok,
        required_kw: required,
        fitted_kw,
        reason: if ok {
            "adequate".to_string()
        } else {
            format!("undersized: needs {required:.1} kW")
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_sedan_shape_is_sane() {
        // Inline 2.0L petrol (mirrors data/vehicles/sim_sedan/sim_sedan.xml).
        let mut def = VehicleDef::default();
        let mut eng = SpecMap::new();
        eng.insert(
            "displacement_cc".to_string(),
            super::super::vehicle_spec::SpecValue::Float(2000.0),
        );
        eng.insert(
            "cylinders".to_string(),
            super::super::vehicle_spec::SpecValue::Int(4),
        );
        def.blocks.insert("engine".to_string(), eng);
        let sim = simulate(&def);
        assert_eq!(sim.source, "sim");
        assert!(sim.power_kw > 50.0 && sim.power_kw < 250.0);
        assert!(sim.redline_rpm >= 1000.0);
    }
}
