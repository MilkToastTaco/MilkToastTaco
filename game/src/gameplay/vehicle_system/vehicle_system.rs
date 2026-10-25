//! MTT vehicle system — core lifecycle (`vehicle_system.rs`).
//!
//! Rust port of the orchestration half of
//! `game/core/systems/vehicles/vehicle_system.py`:
//! spawn/tick/damage/save over the subsystem helpers in this package.
//!
//! Standalone manager: nothing here imports shop/ownership/economy
//! (standalone-first per v1 scope).
//!
//! Data lives under `data/vehicles/` + `data/vehicle_parts/` — one folder
//! per vehicle family plus a shared `definitions.xml`; adding a vehicle =
//! adding files, no code changes.
//!
//! Bus topics (emitted through the configurable [`VehicleSystem::events`]
//! sink, never allowed to break sim logic):
//! `vehicle.spawned` / `vehicle.despawned` / `vehicle.fuel_empty` /
//! `vehicle.damaged` / `vehicle.destroyed` / `vehicle.repaired` /
//! `vehicle.overheated`.
//!
//! ## Deliberate improvements over the Python version
//!
//! - **Explicit instance, no hidden global.** Python keeps module-global
//!   `_DEFS` / `_vehicles` (`_reset_for_tests` needed for isolation). Here
//!   [`VehicleSystem`] owns its registries + live vehicles; tests just build
//!   a fresh one.
//! - **Injectable warn + event sinks.** Python imports the orchestrator/bus
//!   with fallbacks. Here both are constructor-configurable closures
//!   (defaults: `eprintln!` / drop on the floor).
//! - **Injectable cargo weight.** Python reaches into `game.core.systems.cargo`
//!   mid-tick. Here [`VehicleSystem::set_cargo_weight`] supplies the
//!   `curb -> extra-kg` lookup; the default (no cargo system ported yet)
//!   assumes unladen, which keeps every data file simulating unchanged.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use super::vehicle::CargoRow;
use super::vehicle::{self, Vehicle};
use super::vehicle_controller as controller;
use super::vehicle_damage as damage;
use super::vehicle_defs::{FamilyRow, VehicleDef, VehicleDefs, def_families, insurance_label};
use super::vehicle_engine as engine;
use super::vehicle_engine_sim as engine_sim;
use super::vehicle_fuel as fuel;
use super::vehicle_parts::{PartRegistry, PartSummary, WarnSink};
use super::vehicle_physics as physics;
use super::vehicle_transmission as transmission;
use super::vehicle_turbo as turbo;

/// Event sink: `(topic, payload)`. Must never panic the sim (shouting is
/// wrapped so a failing sink is dropped silently, mirroring Python).
pub type EventSink = Arc<dyn Fn(&str, serde_json::Value) + Send + Sync>;

/// Extra cargo mass in kg for a vehicle (curb mass + this = total mass).
/// Wire the real cargo system here when it gets ported; default is unladen.
pub type CargoWeightFn = Arc<dyn Fn(&VehicleDef, &[CargoRow]) -> f64 + Send + Sync>;

/// Engine sub-component blocks shown by `engine_info` (the mod-shop view).
pub const SUB_PART_BLOCKS: &[&str] =
    &["starter", "crankshaft", "injectors", "pistons", "radiator"];

/// Outcome of [`VehicleSystem::tick`].
#[derive(Debug, Clone)]
pub struct TickReport {
    pub moved: usize,
    pub distance_m: f64,
    pub live: usize,
    pub dt: f64,
}

/// The vehicle sim: def/part registries + live vehicles.
pub struct VehicleSystem {
    parts: PartRegistry,
    defs: VehicleDefs,
    vehicles: HashMap<String, Vehicle>,
    next_id: u64,
    warn: WarnSink,
    events: EventSink,
    cargo_weight_kg: CargoWeightFn,
    vehicles_dir: Option<PathBuf>,
    parts_dir: Option<PathBuf>,
}

impl VehicleSystem {
    /// Build + load from auto-discovered `data/` dirs (walks up from the
    /// current directory; falls back to the compile-time manifest path).
    /// Missing dirs warn — the system still constructs (empty).
    pub fn new() -> Self {
        let warn: WarnSink = Arc::new(|msg: String| eprintln!("WARNING: {msg}"));
        let events: EventSink = Arc::new(|_, _| {});
        Self::with_dirs(
            discover_data_dir("vehicles"),
            discover_data_dir("vehicle_parts"),
            warn,
            events,
        )
    }

    /// Build + load from explicit dirs (`None` = skip that registry).
    pub fn with_dirs(
        vehicles_dir: Option<PathBuf>,
        parts_dir: Option<PathBuf>,
        warn: WarnSink,
        events: EventSink,
    ) -> Self {
        let mut sys = Self {
            parts: PartRegistry::new(warn.clone()),
            defs: VehicleDefs::new(warn.clone()),
            vehicles: HashMap::new(),
            next_id: 1,
            warn,
            events,
            cargo_weight_kg: Arc::new(|_, _| 0.0),
            vehicles_dir,
            parts_dir,
        };
        sys.reload_defaults();
        sys
    }

    fn shout(&self, topic: &str, payload: serde_json::Value) {
        // A failing sink must never break sim logic.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.events)(topic, payload);
        }));
    }

    fn warn(&self, msg: String) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.warn)(msg);
        }));
    }

    /// Override the event sink (e.g. wire the engine event bus or a test vec).
    pub fn set_events(&mut self, sink: EventSink) {
        self.events = sink;
    }

    /// Override the cargo-weight lookup (defaults to unladen).
    pub fn set_cargo_weight(&mut self, f: CargoWeightFn) {
        self.cargo_weight_kg = f;
    }

    /// (Re)load both registries from the configured dirs.
    pub fn reload_defaults(&mut self) {
        if let Some(dir) = self.parts_dir.clone() {
            self.parts.load(&dir, true);
        }
        if let Some(dir) = self.vehicles_dir.clone() {
            self.defs.load(&dir, &self.parts, true);
        }
    }

    /// Load defs from any dir/file path (mirrors Python `load_vehicle_defs`).
    pub fn load_defs(&mut self, path: &Path, force: bool) -> usize {
        self.defs.load(path, &self.parts, force)
    }

    /// Load parts from any dir/file path.
    pub fn load_parts(&mut self, path: &Path, force: bool) -> usize {
        self.parts.load(path, force).len()
    }

    pub fn def(&self, def_id: &str) -> Option<&VehicleDef> {
        self.defs.get(def_id)
    }

    pub fn part(&self, ref_: &str) -> Option<&super::vehicle_parts::VehiclePart> {
        self.parts.get(ref_)
    }

    // -- dashboards --------------------------------------------------------

    /// Summaries for dashboards: id/name/category/year/family + key specs.
    pub fn list_defs(
        &self,
        family: Option<&str>,
        category: Option<&str>,
    ) -> Vec<serde_json::Value> {
        let mut defs: Vec<&VehicleDef> = self.defs.defs.values().collect();
        defs.retain(|d| {
            if let Some(f) = family {
                if !f.trim().is_empty() && d.family.to_lowercase() != f.trim().to_lowercase() {
                    return false;
                }
            }
            if let Some(c) = category {
                if !c.trim().is_empty() && d.category.to_lowercase() != c.trim().to_lowercase() {
                    return false;
                }
            }
            true
        });
        defs.sort_by(|a, b| {
            (a.family.clone(), a.year.unwrap_or(0), a.id.clone()).cmp(&(
                b.family.clone(),
                b.year.unwrap_or(0),
                b.id.clone(),
            ))
        });
        defs.iter().map(|d| self.def_summary(d)).collect()
    }

    fn def_summary(&self, d: &VehicleDef) -> serde_json::Value {
        let phys = physics::physics_spec(d);
        let fuel_spec = fuel::fuel_spec(d);
        let cargo = &d.cargo;
        let num = |m: &super::vehicle_spec::SpecMap, k: &str| {
            m.get(k).map(|v| {
                match v {
                    super::vehicle_spec::SpecValue::Int(i) => json!(*i),
                    super::vehicle_spec::SpecValue::Float(f) => json!(*f),
                    super::vehicle_spec::SpecValue::Text(s) => json!(s),
                }
            })
        };
        json!({
            "id": d.id,
            "name": d.name,
            "category": d.category,
            "year": d.year,
            "family": d.family,
            "description": d.description,
            // Preview art ref (`image="..."` on `<vehicle>`; "" = none).
            // The configurator resolves it against
            // `game/assets/2D/vehicles_full/`, falling back to filename
            // matching and finally the placeholder.
            "image": d.image,
            "mass_kg": phys.mass_kg,
            "top_speed_kmh": (phys.top_speed_ms * 3.6 * 10.0).round() / 10.0,
            "fuel_capacity": fuel_spec.capacity,
            "fuel_unit": fuel_spec.unit,
            "fuel_type": fuel_spec.fuel_type,
            "power_kw": (turbo::effective_power_kw(d) * 10.0).round() / 10.0,
            "engine_part": d.part_key("engine"),
            "turbo_part": d.part_key("turbo"),
            "cargo_volume": num(cargo, "volume"),
            "cargo_capacity_m3": num(cargo, "capacity_m3"),
            "cargo_max_kg": num(cargo, "max_kg"),
            // Meta blocks (economy / insurance / compliance): loaded for
            // future shop + ownership + legal systems; shown here so the
            // configurator and dashboards can already display them.
            "price": d.economy.price,
            "version": d.economy.version,
            "depreciation": d.economy.depreciation,
            "upkeep_per_km": d.economy.upkeep_per_km,
            "tax_class": d.economy.tax_class,
            "insurance_type": d.insurance.ins_type,
            "insurance_label": insurance_label(d.insurance.ins_type),
            "insured_value": d.insurance.insured_value,
            "deductible": d.insurance.deductible,
            "premium_year": d.insurance.premium_year,
            "roadworthy": d.compliance.roadworthy,
            "emissions": d.compliance.emissions,
            "seats": d.compliance.seats,
            "max_tow_kg": d.compliance.max_tow_kg,
            "needs_license": d.compliance.needs_license,
        })
    }

    /// One row per vehicle line: family + its model-year def ids.
    pub fn list_families(&self) -> Vec<FamilyRow> {
        def_families(&self.defs.defs)
    }

    /// Parts of a kind fitting a vehicle (mod-shop query).
    pub fn compatible_parts(
        &self,
        def_id: Option<&str>,
        instance_id: Option<&str>,
        ptype: &str,
    ) -> Result<Vec<PartSummary>, String> {
        let d = self.resolve_def(def_id, instance_id)?;
        let kind = if ptype.trim().is_empty() {
            "turbo"
        } else {
            ptype.trim()
        };
        Ok(self.parts.compatible_parts(
            Some(&kind.to_lowercase()),
            &d.part_key("engine").unwrap_or_default(),
            &d.family,
        ))
    }

    /// Full engine simulator report + fitted sub-parts.
    pub fn engine_info(
        &self,
        def_id: Option<&str>,
        instance_id: Option<&str>,
    ) -> Result<serde_json::Value, String> {
        let d = self.resolve_def(def_id, instance_id)?.clone();
        let sim = engine_sim::simulate(&d);
        let cool = engine_sim::cooling_spec(&d);
        let starter = engine_sim::starter_spec(&d);
        let eq = engine_sim::equilibrium_temp_c(&d, 1.0, 0.0);
        let curve = engine_sim::torque_curve(&d, 12);
        let mut fitted = serde_json::Map::new();
        for block in SUB_PART_BLOCKS {
            fitted.insert(
                block.to_string(),
                d.part_key(block)
                    .map(serde_json::Value::String)
                    .unwrap_or(serde_json::Value::Null),
            );
        }
        let mut report = json!({
            "source": sim.source,
            "power_kw": sim.power_kw,
            "power_hp": sim.power_hp,
            "torque_nm": sim.torque_nm,
            "rated_torque_nm": sim.rated_torque_nm,
            "displacement_cc": sim.displacement_cc,
            "cylinders": sim.cylinders,
            "compression_ratio": sim.compression_ratio,
            "idle_rpm": sim.idle_rpm,
            "redline_rpm": sim.redline_rpm,
            "fuel_per_hour_full": sim.fuel_per_hour_full,
            "bsfc_gpkwh": sim.bsfc_gpkwh,
            "bmep_bar": sim.bmep_bar,
            "bte": sim.bte,
            "otto_eff": sim.otto_eff,
            "peak_torque_rpm": sim.peak_torque_rpm,
            "rated_rpm": sim.rated_rpm,
            "fuel_limited": sim.fuel_limited,
            "coolant_load_kw": sim.coolant_load_kw,
            "stroke_mm": sim.stroke_mm,
            "fuel_type": sim.fuel_type,
            "effective_power_kw": (turbo::effective_power_kw(&d) * 10.0).round() / 10.0,
            "effective_torque_nm": (turbo::effective_torque_nm(&d) * 10.0).round() / 10.0,
            "cooling": {
                "rejection_kw": cool.rejection_kw,
                "kw_per_c": cool.kw_per_c,
                "coolant_l": cool.coolant_l,
                "thermal_mass_kj_c": cool.thermal_mass_kj_c,
            },
            "starter": {
                "ok": starter.ok,
                "required_kw": starter.required_kw,
                "fitted_kw": starter.fitted_kw,
                "reason": starter.reason,
            },
            "equilibrium_temp_c": eq,
            "curve": curve.iter().map(|p| json!({
                "rpm": p.rpm, "torque_nm": p.torque_nm, "power_kw": p.power_kw
            })).collect::<Vec<_>>(),
            "fitted_sub_parts": fitted,
            "def_id": d.id,
        });
        if let Some(iid) = instance_id.and_then(|s| {
            if s.trim().is_empty() {
                None
            } else {
                Some(s)
            }
        }) {
            if let Some(veh) = self.vehicles.get(iid) {
                let live = self.vehicle_view(veh);
                report["live"] = json!({
                    "instance_id": live["instance_id"],
                    "rpm": live["rpm"],
                    "coolant_temp_c": live["coolant_temp_c"],
                    "coolant_state": live["coolant_state"],
                    "engine_on": live["engine_on"],
                });
            }
        }
        Ok(report)
    }

    fn resolve_def(
        &self,
        def_id: Option<&str>,
        instance_id: Option<&str>,
    ) -> Result<&VehicleDef, String> {
        if let Some(iid) = instance_id {
            if !iid.trim().is_empty() {
                let veh = self
                    .vehicles
                    .get(iid)
                    .ok_or_else(|| format!("unknown vehicle '{iid}'"))?;
                return self
                    .defs
                    .get(&veh.def_id)
                    .ok_or_else(|| format!("unknown vehicle '{iid}'"));
            }
        }
        if let Some(did) = def_id {
            if !did.trim().is_empty() {
                return self
                    .defs
                    .get(did)
                    .ok_or_else(|| format!("unknown vehicle '{did}'"));
            }
        }
        Err("provide def_id or instance_id (see list_defs)".to_string())
    }

    // -- spawn / despawn / lookup ------------------------------------------

    fn alloc_instance_id(&mut self) -> String {
        loop {
            let iid = format!("veh_{:08x}", self.next_id);
            self.next_id += 1;
            if !self.vehicles.contains_key(&iid) {
                return iid;
            }
        }
    }

    /// Spawn a vehicle from a def id. Full tank, engine off, undamaged.
    pub fn spawn(
        &mut self,
        def_id: &str,
        pos: Option<[f64; 3]>,
        heading_deg: f64,
    ) -> Result<serde_json::Value, String> {
        if def_id.trim().is_empty() {
            return Err("def_id required (see list_defs)".to_string());
        }
        let d = self
            .defs
            .get(def_id)
            .cloned()
            .ok_or_else(|| format!("unknown vehicle '{def_id}'"))?;
        let position = pos.unwrap_or([0.0, 0.0, 0.0]);
        if !position.iter().all(|v| v.is_finite()) || !heading_deg.is_finite() {
            return Err("pos must be 3 numbers".to_string());
        }
        let heading = heading_deg % 360.0;
        let iid = self.alloc_instance_id();
        let veh = Vehicle::new(
            iid.clone(),
            d.id.clone(),
            d.name.clone(),
            d.year,
            d.family.clone(),
            position,
            heading,
            fuel::fuel_spec(&d).capacity,
            damage::blank_damage(),
        );
        self.vehicles.insert(iid.clone(), veh);
        self.shout(
            "vehicle.spawned",
            json!({"instance_id": iid, "def_id": d.id}),
        );
        Ok(self.vehicle_view(self.vehicles.get(&iid).expect("just spawned")))
    }

    /// Remove a vehicle from the sim.
    pub fn despawn(&mut self, instance_id: &str) -> Result<String, String> {
        let veh = self
            .vehicles
            .remove(instance_id)
            .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
        self.shout(
            "vehicle.despawned",
            json!({"instance_id": veh.instance_id, "def_id": veh.def_id}),
        );
        Ok(veh.instance_id)
    }

    /// One vehicle's full view dict (or `None`).
    pub fn get(&self, instance_id: &str) -> Option<serde_json::Value> {
        self.vehicles.get(instance_id).map(|v| self.vehicle_view(v))
    }

    /// Full view dicts for all live vehicles.
    pub fn list(&self) -> Vec<serde_json::Value> {
        self.vehicles.values().map(|v| self.vehicle_view(v)).collect()
    }

    /// Enrich a Vehicle with computed fields (condition, fuel %, gear...).
    pub fn vehicle_view(&self, veh: &Vehicle) -> serde_json::Value {
        let blank = VehicleDef {
            id: veh.def_id.clone(),
            name: veh.name.clone(),
            ..Default::default()
        };
        let d = self.defs.get(&veh.def_id).unwrap_or(&blank);
        let spec_fuel = fuel::fuel_spec(d);
        let phys = physics::physics_spec(d);
        let gear = transmission::estimate_gear(veh.speed_ms, d, phys.top_speed_ms);
        let espec = engine::engine_spec(d);
        let rpm = if veh.engine_on {
            espec.idle_rpm
                + (espec.redline_rpm - espec.idle_rpm)
                    * veh.throttle.max(0.0).min(1.0)
        } else {
            0.0
        };
        let coolant_state = if veh.coolant_temp_c >= engine_sim::OVERHEAT_C {
            "overheat"
        } else if veh.coolant_temp_c >= 110.0 {
            "hot"
        } else if veh.coolant_temp_c >= 95.0 {
            "warm"
        } else {
            "ok"
        };
        let extra_kg = (self.cargo_weight_kg)(d, &veh.cargo).max(0.0);
        let mut v = veh.to_json();
        // `Map::insert` takes owned keys; this keeps the view code readable.
        fn put(obj: &mut serde_json::Map<String, serde_json::Value>, k: &str, val: serde_json::Value) {
            obj.insert(k.to_string(), val);
        }
        if let Some(obj) = v.as_object_mut() {
            // Backfill from the def so pre-year saves still report correctly.
            if obj
                .get("year")
                .map(|y| y.is_null())
                .unwrap_or(true)
                && d.year.is_some()
            {
                put(obj, "year", json!(d.year));
            }
            if obj
                .get("family")
                .and_then(|f| f.as_str())
                .map(|f| f.is_empty())
                .unwrap_or(true)
                && !d.family.is_empty()
            {
                put(obj, "family", json!(d.family));
            }
            put(obj, 
                "power_kw",
                json!((turbo::effective_power_kw(d) * 10.0).round() / 10.0),
            );
            put(obj, 
                "torque_nm",
                json!((turbo::effective_torque_nm(d) * 10.0).round() / 10.0),
            );
            put(obj, 
                "power_boost_pct",
                json!(turbo::turbo_spec(d).power_boost_pct),
            );
            put(obj, "rpm", json!(rpm.round()));
            put(obj, "idle_rpm", json!(espec.idle_rpm));
            put(obj, "redline_rpm", json!(espec.redline_rpm));
            put(obj, "engine_source", json!(espec.engine_source));
            put(obj, 
                "bsfc_gpkwh",
                json!((espec.bsfc_gpkwh * 10.0).round() / 10.0),
            );
            put(obj, 
                "coolant_temp_c",
                json!((veh.coolant_temp_c * 10.0).round() / 10.0),
            );
            put(obj, "coolant_state", json!(coolant_state));
            put(obj, "cargo", json!(veh.cargo));
            put(obj, "cargo_kg", json!(extra_kg));
            put(obj, 
                "total_mass_kg",
                json!(((phys.mass_kg + extra_kg) * 10.0).round() / 10.0),
            );
            put(obj, 
                "condition",
                json!((damage::overall_condition(&veh.damage, d) * 100.0).round() / 100.0),
            );
            put(obj,
                "fuel_pct",
                json!((fuel::fuel_pct(veh.fuel_l, spec_fuel.capacity) * 100.0).round() / 100.0),
            );
            put(obj, "fuel_capacity", json!(spec_fuel.capacity));
            put(obj, "fuel_unit", json!(spec_fuel.unit));
            put(obj, 
                "speed_kmh",
                json!((veh.speed_ms * 3.6 * 100.0).round() / 100.0),
            );
            put(obj, "gear", json!(gear));
            put(obj, 
                "destroyed",
                json!(damage::is_destroyed(&veh.damage, d)),
            );
            // Static meta facts from the def (price/insurance/roadworthy):
            // snapshots stay valid even if data files change mid-save.
            put(obj, "price", json!(d.economy.price));
            put(obj, "version", json!(d.economy.version));
            put(obj, "depreciation", json!(d.economy.depreciation));
            put(obj, "insurance_type", json!(d.insurance.ins_type));
            put(obj, "insurance_label", json!(insurance_label(d.insurance.ins_type)));
            put(obj, "insured_value", json!(d.insurance.insured_value));
            put(obj, "roadworthy", json!(d.compliance.roadworthy));
        }
        v
    }

    // -- inputs / engine controls -------------------------------------------

    /// Set driver inputs (`None` = leave unchanged). Values are clamped.
    pub fn set_input(
        &mut self,
        instance_id: &str,
        throttle: Option<f64>,
        brake: Option<f64>,
        steering: Option<f64>,
    ) -> Result<serde_json::Value, String> {
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            if let Some(t) = throttle {
                veh.throttle = controller::clamp_inputs(t, 0.0, 0.0).throttle;
            }
            if let Some(b) = brake {
                veh.brake = controller::clamp_inputs(0.0, b, 0.0).brake;
            }
            if let Some(s) = steering {
                veh.steering = controller::clamp_inputs(0.0, 0.0, s).steering;
            }
        }
        let veh = self
            .vehicles
            .get(instance_id)
            .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
        Ok(self.vehicle_view(veh))
    }

    /// Crank the engine (fails when starved, destroyed, or under-started).
    pub fn start_engine(&mut self, instance_id: &str) -> Result<serde_json::Value, String> {
        // Resolve the def first (immutable borrow ends before mutation).
        let (def_id, destroyed, starved, crank) = {
            let veh = self
                .vehicles
                .get(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            let blank = VehicleDef {
                id: veh.def_id.clone(),
                ..Default::default()
            };
            let d = self.defs.get(&veh.def_id).unwrap_or(&blank);
            (
                veh.def_id.clone(),
                damage::is_destroyed(&veh.damage, d),
                fuel::is_starved(veh.fuel_l),
                engine_sim::starter_spec(d),
            )
        };
        let _ = def_id;
        if destroyed {
            return Err("vehicle is destroyed".to_string());
        }
        if starved {
            return Err("tank is empty — refuel first".to_string());
        }
        if !crank.ok {
            return Err(format!("starter motor too weak ({})", crank.reason));
        }
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            veh.engine_on = true;
        }
        let veh = self
            .vehicles
            .get(instance_id)
            .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
        Ok(self.vehicle_view(veh))
    }

    /// Cut the engine (speed coasts down; inputs stay as-is).
    pub fn stop_engine(&mut self, instance_id: &str) -> Result<serde_json::Value, String> {
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            veh.engine_on = false;
            veh.throttle = 0.0;
        }
        let veh = self
            .vehicles
            .get(instance_id)
            .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
        Ok(self.vehicle_view(veh))
    }

    // -- damage / repair / refuel --------------------------------------------

    /// Apply part damage (0..100 clamped). Wrecks kill the engine.
    pub fn damage_vehicle(
        &mut self,
        instance_id: &str,
        part: &str,
        amount: f64,
    ) -> Result<serde_json::Value, String> {
        if !amount.is_finite() {
            return Err("amount must be a number".to_string());
        }
        let part_name = if part.trim().is_empty() {
            "body".to_string()
        } else {
            part.to_string()
        };
        let (condition, destroyed, iid, def_id);
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            damage::apply_damage(&mut veh.damage, &part_name, amount);
            // Clone the small fields needed below so the borrow can end.
            let def = self
                .defs
                .get(&veh.def_id)
                .cloned()
                .unwrap_or_else(|| VehicleDef {
                    id: veh.def_id.clone(),
                    ..Default::default()
                });
            condition = damage::overall_condition(&veh.damage, &def);
            destroyed = damage::is_destroyed(&veh.damage, &def);
            if destroyed && veh.engine_on {
                veh.engine_on = false;
            }
            iid = veh.instance_id.clone();
            def_id = veh.def_id.clone();
        }
        self.shout(
            "vehicle.damaged",
            json!({
                "instance_id": iid,
                "part": part_name.to_lowercase(),
                "condition": (condition * 100.0).round() / 100.0,
                "destroyed": destroyed,
            }),
        );
        if destroyed {
            self.shout("vehicle.destroyed", json!({"instance_id": iid, "def_id": def_id}));
        }
        Ok(self.vehicle_view(self.vehicles.get(instance_id).expect("checked")))
    }

    /// Repair one part (or all when `part` is `None`/empty).
    pub fn repair_vehicle(
        &mut self,
        instance_id: &str,
        part: Option<&str>,
    ) -> Result<(serde_json::Value, String), String> {
        let repaired;
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            match part {
                Some(p) if !p.trim().is_empty() => {
                    let key = p.trim().to_lowercase();
                    veh.damage.insert(key.clone(), 0.0);
                    repaired = key;
                }
                _ => {
                    for v in veh.damage.values_mut() {
                        *v = 0.0;
                    }
                    repaired = "all".to_string();
                }
            }
        }
        let iid = self.vehicles.get(instance_id).expect("checked").instance_id.clone();
        self.shout(
            "vehicle.repaired",
            json!({"instance_id": iid, "part": repaired}),
        );
        let view = self.vehicle_view(self.vehicles.get(instance_id).expect("checked"));
        Ok((view, repaired))
    }

    /// Refuel (`None` = fill to full). Amounts clamp to capacity.
    pub fn refuel_vehicle(
        &mut self,
        instance_id: &str,
        amount_l: Option<f64>,
    ) -> Result<(serde_json::Value, f64), String> {
        // Resolve the def capacity first (clone the ids we need, then end
        // the borrow before mutating).
        let (def_id, fuel_now) = {
            let veh = self
                .vehicles
                .get(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            (veh.def_id.clone(), veh.fuel_l)
        };
        let blank = VehicleDef {
            id: def_id,
            ..Default::default()
        };
        let cap = match self.defs.get(&blank.id) {
            Some(d) => fuel::fuel_spec(d).capacity,
            None => fuel::fuel_spec(&blank).capacity,
        };
        let amount = match amount_l {
            None => cap - fuel_now,
            Some(a) => {
                if !a.is_finite() {
                    return Err("amount_l must be a number".to_string());
                }
                a
            }
        };
        {
            let veh = self
                .vehicles
                .get_mut(instance_id)
                .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
            veh.fuel_l = fuel::refuel(veh.fuel_l, amount, cap);
        }
        let veh = self
            .vehicles
            .get(instance_id)
            .ok_or_else(|| format!("unknown vehicle '{instance_id}'"))?;
        let view = self.vehicle_view(veh);
        Ok((view, (amount.max(0.0) * 100.0).round() / 100.0))
    }

    // -- tick ------------------------------------------------------------------

    /// Advance all vehicles by `dt` seconds (safe every game tick).
    ///
    /// Per vehicle: physics step -> fuel burn -> odometer + wear ->
    /// starvation and wreck handling. One bad vehicle warns and is skipped
    /// (never kills the whole tick).
    pub fn tick(&mut self, dt: f64) -> Result<TickReport, String> {
        if !dt.is_finite() {
            return Err("dt must be a number".to_string());
        }
        let dt_f = dt.max(0.0);
        let mut moved = 0usize;
        let mut distance_total_m = 0.0f64;
        let ids: Vec<String> = self.vehicles.keys().cloned().collect();
        for iid in ids {
            let result = self.tick_one(&iid, dt_f);
            match result {
                Ok(Some(dist_m)) => {
                    if dist_m > 0.0 {
                        moved += 1;
                        distance_total_m += dist_m;
                    }
                }
                Ok(None) => {}
                Err(e) => self.warn(format!("vehicle_system tick failed for {iid}: {e}")),
            }
        }
        Ok(TickReport {
            moved,
            distance_m: (distance_total_m * 1000.0).round() / 1000.0,
            live: self.vehicles.len(),
            dt: dt_f,
        })
    }

    /// Tick one vehicle. `Ok(Some(m))` = moved m metres, `Ok(None)` =
    /// skipped (destroyed/starved, engine cut), `Err` = warn + skip.
    ///
    /// Events are queued during mutation and shouted after the borrow ends
    /// (a sink must never observe a half-mutated vehicle).
    fn tick_one(&mut self, iid: &str, dt_f: f64) -> Result<Option<f64>, String> {
        // Snapshot the def (clone) so the vehicle borrow below is exclusive.
        let def = {
            let veh = self
                .vehicles
                .get(iid)
                .ok_or_else(|| "gone mid-tick".to_string())?;
            self.defs
                .get(&veh.def_id)
                .cloned()
                .unwrap_or_else(|| VehicleDef {
                    id: veh.def_id.clone(),
                    ..Default::default()
                })
        };
        let wear_per_km = self.defs.defaults.tick_wear_per_km;
        let mut starved_cut = false;
        // Wreck / starvation gates (mirror Python order: destroyed first,
        // then starvation BEFORE burn — either skips the whole tick).
        {
            let veh = self.vehicles.get_mut(iid).ok_or("gone mid-tick")?;
            if damage::is_destroyed(&veh.damage, &def) {
                veh.engine_on = false;
                veh.throttle = 0.0;
                return Ok(None);
            }
            if veh.engine_on && fuel::is_starved(veh.fuel_l) {
                veh.engine_on = false;
                veh.throttle = 0.0;
                starved_cut = true;
            }
        }
        if starved_cut {
            self.shout("vehicle.fuel_empty", json!({"instance_id": iid}));
            return Ok(None);
        }
        let veh = self.vehicles.get(iid).ok_or("gone mid-tick")?;
        let running = veh.engine_on && !fuel::is_starved(veh.fuel_l);
        let scale = if running {
            turbo::power_scale(&def)
        } else {
            1.0
        };
        let penalty = if running {
            turbo::fuel_penalty_pct(&def)
        } else {
            0.0
        };
        let curb = physics::physics_spec(&def).mass_kg;
        let extra = (self.cargo_weight_kg)(&def, &veh.cargo).max(0.0);
        let mass_factor = curb / (curb + extra).max(curb.max(1.0));
        let (speed, throttle, brake) = (veh.speed_ms, veh.throttle, veh.brake);
        let (new_speed, dist_m) = physics::step(
            speed,
            if running { throttle } else { 0.0 },
            brake,
            running,
            &def,
            dt_f,
            scale,
            mass_factor,
        );
        let mut travelled = 0.0;
        let mut pending: Vec<(&str, serde_json::Value)> = Vec::new();
        {
            let veh = self.vehicles.get_mut(iid).ok_or("gone mid-tick")?;
            veh.speed_ms = new_speed;
            if dist_m > 0.0 {
                veh.pos = physics::move_pos(veh.pos, veh.heading_deg, dist_m);
                veh.odometer_km += dist_m / 1000.0;
                travelled = dist_m;
                let wear = wear_per_km * (dist_m / 1000.0);
                if wear > 0.0 {
                    for v in veh.damage.values_mut() {
                        *v = (*v + wear).max(0.0).min(100.0);
                    }
                }
            }
            veh.heading_deg = controller::heading_after_steer(
                veh.heading_deg,
                veh.steering,
                veh.speed_ms,
                dt_f,
            );
            if running {
                let rate =
                    engine::fuel_rate_l_per_h(&def, veh.throttle, true, penalty);
                veh.fuel_l = fuel::consume(veh.fuel_l, rate, dt_f);
                if fuel::is_starved(veh.fuel_l) {
                    veh.engine_on = false;
                    veh.throttle = 0.0;
                    pending.push(("vehicle.fuel_empty", json!({"instance_id": iid})));
                }
            }
            // Coolant thermal integration: waste heat = fuel thermal - brake
            // power, ~32% to coolant; the radiator rejects it.
            let rated_kw = turbo::effective_power_kw(&def);
            let eng_block = def.block("engine");
            let fuel_type = eng_block
                .get("fuel_type")
                .map(|v| v.as_str())
                .unwrap_or_else(|| "petrol".to_string());
            let fuel_props = engine_sim::fuel_props(&fuel_type);
            let burn_rate = engine::fuel_rate_l_per_h(
                &def,
                if running { veh.throttle } else { 0.0 },
                running,
                if running { penalty } else { 0.0 },
            );
            let thermal_kw =
                burn_rate / 3600.0 * fuel_props.rho_kg_l * fuel_props.lhv_j_kg / 1000.0;
            let brake_kw = rated_kw * if running { veh.throttle } else { 0.0 };
            let heat_kw =
                engine_sim::COOLANT_SHARE * (thermal_kw - brake_kw).max(0.0);
            let prev_temp = veh.coolant_temp_c;
            let engine_damage = veh.damage.get("engine").copied().unwrap_or(0.0);
            veh.coolant_temp_c =
                engine_sim::coolant_step(veh.coolant_temp_c, heat_kw, &def, dt_f, engine_damage);
            if veh.coolant_temp_c >= engine_sim::OVERHEAT_C {
                let temp_now = (veh.coolant_temp_c * 10.0).round() / 10.0;
                if prev_temp < engine_sim::OVERHEAT_C {
                    pending.push((
                        "vehicle.overheated",
                        json!({
                            "instance_id": iid,
                            "coolant_temp_c": temp_now,
                        }),
                    ));
                }
                // ~9 damage points per minute of sustained overheat.
                let entry = veh.damage.entry("engine".to_string()).or_insert(0.0);
                *entry = (*entry + 0.15 * dt_f).max(0.0).min(100.0);
                if damage::is_destroyed(&veh.damage, &def) && veh.engine_on {
                    veh.engine_on = false;
                    veh.throttle = 0.0;
                    pending.push((
                        "vehicle.destroyed",
                        json!({"instance_id": iid, "def_id": veh.def_id.clone()}),
                    ));
                }
            }
        }
        for (topic, payload) in pending {
            self.shout(topic, payload);
        }
        Ok(Some(travelled))
    }

    /// Wipe live vehicles. Def/part caches stay loaded.
    pub fn reset(&mut self) {
        self.vehicles.clear();
    }

    // -- save / load -----------------------------------------------------------

    /// Save provider snapshot (`"vehicle_sim"`: live inputs persist as-is).
    pub fn save(&self) -> serde_json::Value {
        json!({
            "vehicles": self.vehicles.values().map(|v| v.to_json()).collect::<Vec<_>>(),
        })
    }

    /// Load a provider snapshot (per-vehicle grace: corrupt rows warn + skip;
    /// fuel clamps to the CURRENT def capacity).
    pub fn load_state(&mut self, state: &serde_json::Value) {
        let obj = match state.as_object() {
            Some(o) => o,
            None => {
                self.warn(format!(
                    "vehicle_sim load: expected object, got {state}"
                ));
                return;
            }
        };
        let rows = match obj.get("vehicles").and_then(|v| v.as_array()) {
            Some(r) => r.clone(),
            None => {
                self.warn("vehicle_sim load: vehicles is not a list, skipped".to_string());
                return;
            }
        };
        self.reset();
        for row in &rows {
            if !row.is_object() {
                self.warn("vehicle_sim load: skipping corrupt vehicle row".to_string());
                continue;
            }
            let mut veh = match vehicle::Vehicle::from_json(row) {
                Ok(v) => v,
                Err(e) => {
                    self.warn(format!("vehicle_sim load: skipping corrupt vehicle: {e}"));
                    continue;
                }
            };
            if veh.instance_id.is_empty() {
                self.warn("vehicle_sim load: skipping vehicle with no instance_id".to_string());
                continue;
            }
            if self.vehicles.contains_key(&veh.instance_id) {
                self.warn(format!(
                    "vehicle_sim load: duplicate instance '{}', skipped",
                    veh.instance_id
                ));
                continue;
            }
            if self.defs.get(&veh.def_id).is_none() {
                self.warn(format!(
                    "vehicle_sim load: unknown def '{}', kept anyway",
                    veh.def_id
                ));
            }
            if let Some(d) = self.defs.get(&veh.def_id) {
                veh.fuel_l = veh
                    .fuel_l
                    .max(0.0)
                    .min(fuel::fuel_spec(d).capacity);
            }
            self.vehicles.insert(veh.instance_id.clone(), veh);
        }
        // Keep the id allocator ahead of loaded `veh_xxxxxxxx` ids.
        let mut max_seen = 0u64;
        for id in self.vehicles.keys() {
            if let Some(hex) = id.strip_prefix("veh_") {
                if let Ok(n) = u64::from_str_radix(hex, 16) {
                    max_seen = max_seen.max(n);
                }
            }
        }
        self.next_id = self.next_id.max(max_seen + 1);
    }

    pub fn vehicle_count(&self) -> usize {
        self.vehicles.len()
    }

    pub fn def_count(&self) -> usize {
        self.defs.defs.len()
    }

    pub fn part_count(&self) -> usize {
        self.parts.all().len()
    }
}

impl Default for VehicleSystem {
    fn default() -> Self {
        Self::new()
    }
}

/// Locate a `data/<kind>/` dir: walk up from the current directory, then
/// try the compile-time manifest sibling (`game/../data/<kind>`).
pub fn discover_data_dir(kind: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        let mut d = cwd;
        for _ in 0..8 {
            candidates.push(d.join("data").join(kind));
            match d.parent() {
                Some(p) => d = p.to_path_buf(),
                None => break,
            }
        }
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("data").join(kind));
    candidates.into_iter().find(|p| p.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system() -> VehicleSystem {
        VehicleSystem::new()
    }

    #[test]
    fn loads_real_data_defs_and_parts() {
        let sys = system();
        assert!(
            sys.def_count() >= 8,
            "expected real data defs, got {}",
            sys.def_count()
        );
        assert!(sys.part_count() > 10, "expected parts, got {}", sys.part_count());
        let ids: Vec<String> = sys
            .list_defs(None, None)
            .iter()
            .filter_map(|d| d.get("id")?.as_str().map(|s| s.to_string()))
            .collect();
        for want in [
            "sim_sedan",
            "2012_volvo_fh",
            "2020_volvo_fh",
            "2018_ford_f150",
            "2018_dodge_ram_1500",
            "2006_hummer_h3",
            "1983_toyota_hilux_dualcab",
            "1983_toyota_hilux_spacecab",
            "2004_toyota_landcruiser_singlecab",
            "2004_toyota_landcruiser_troopcarrier",
            "2004_toyota_landcruiser_troopcarrier_offroad",
            "2004_toyota_landcruiser_troopcarrier_extreme",
            "1993_suzuki_carry",
        ] {
            assert!(ids.contains(&want.to_string()), "missing {want}: {ids:?}");
        }
    }

    #[test]
    fn spawn_tick_save_roundtrip() {
        let mut sys = system();
        let v = sys.spawn("sim_sedan", None, 0.0).expect("spawn");
        let iid = v["instance_id"].as_str().unwrap().to_string();
        assert_eq!(v["family"], json!("sim_sedan"));
        sys.start_engine(&iid).expect("start");
        sys.set_input(&iid, Some(1.0), None, None).expect("input");
        let rep = sys.tick(10.0).expect("tick");
        assert_eq!(rep.moved, 1);
        assert!(rep.distance_m > 0.0);
        let after = sys.get(&iid).expect("get");
        assert!(after["speed_kmh"].as_f64().unwrap() > 0.0);
        assert!(after["fuel_l"].as_f64().unwrap() < after["fuel_capacity"].as_f64().unwrap());
        // Save / load round-trip.
        let snap = sys.save();
        let mut sys2 = system();
        sys2.load_state(&snap);
        assert_eq!(sys2.vehicle_count(), 1);
        assert!(sys2.get(&iid).is_some());
    }

    #[test]
    fn new_art_rigs_spawn_and_report_sane_power() {
        let mut sys = system();
        for (id, min_kw, max_kw) in [
            ("2006_hummer_h3", 100.0, 220.0),
            ("1983_toyota_hilux_dualcab", 40.0, 120.0),
            ("1983_toyota_hilux_spacecab", 40.0, 120.0),
            ("2004_toyota_landcruiser_singlecab", 60.0, 160.0),
            ("2004_toyota_landcruiser_troopcarrier", 60.0, 160.0),
            (
                "2004_toyota_landcruiser_troopcarrier_offroad",
                60.0,
                160.0,
            ),
            (
                "2004_toyota_landcruiser_troopcarrier_extreme",
                80.0,
                220.0,
            ),
            ("1993_suzuki_carry", 15.0, 60.0),
            ("2025_gmc_sierra_denali_3500_hd", 250.0, 450.0),
            ("2018_mack_anthem", 250.0, 450.0),
        ] {
            let v = sys
                .spawn(id, None, 0.0)
                .unwrap_or_else(|e| panic!("spawn {id}: {e}"));
            let power = v["power_kw"].as_f64().expect("power_kw");
            assert!(
                (min_kw..=max_kw).contains(&power),
                "{id} power {power} kW outside {min_kw}-{max_kw}"
            );
            let iid = v["instance_id"].as_str().unwrap().to_string();
            sys.start_engine(&iid)
                .unwrap_or_else(|e| panic!("crank {id}: {e}"));
            sys.despawn(&iid).expect("despawn");
        }
    }

    #[test]
    fn fh_extends_chain_resolves() {
        let sys = system();
        let d2020 = sys.def("2020_volvo_fh").expect("2020 fh");
        // Inherits gearbox/diff from the 2012 base.
        assert_eq!(
            d2020.part_key("transmission").as_deref(),
            Some("volvo/i-shift_at2612")
        );
        // Opted out of the inherited turbo.
        assert_eq!(d2020.part_key("turbo"), None);
        // Own engine.
        assert_eq!(
            d2020.part_key("engine").as_deref(),
            Some("volvo/d17a")
        );
    }
}
