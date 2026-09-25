//! Vehicle entity (`vehicle.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle.py`: the runtime
//! instance created by spawn. A plain struct (NOT an ECS entity yet — ECS
//! migration is planned later, same as Python). Static specs live in
//! `data/vehicles/` and are looked up by `def_id`; model year + family are
//! snapshotted onto the instance so def edits never mutate live vehicles.

use serde::{Deserialize, Serialize};

fn f(value: &serde_json::Value, default: f64) -> f64 {
    match value {
        serde_json::Value::Number(n) => n.as_f64().unwrap_or(default),
        serde_json::Value::String(s) => s.trim().parse::<f64>().unwrap_or(default),
        serde_json::Value::Bool(b) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => default,
    }
}

fn clamp01(v: f64) -> f64 {
    v.max(0.0).min(1.0)
}

/// One loaded cargo row (`{"cargo_id":..., "amount":...}`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CargoRow {
    pub cargo_id: String,
    pub amount: f64,
}

/// One simulated vehicle instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vehicle {
    pub instance_id: String,
    pub def_id: String,
    pub name: String,
    pub year: Option<i32>,
    pub family: String,
    pub pos: [f64; 3],
    pub heading_deg: f64,
    pub speed_ms: f64,
    pub throttle: f64,
    pub brake: f64,
    pub steering: f64,
    pub engine_on: bool,
    pub fuel_l: f64,
    pub odometer_km: f64,
    /// Coolant temperature in C (spawns at ambient, integrates in tick).
    pub coolant_temp_c: f64,
    /// Per-part damage 0..100 (see [`super::vehicle_damage`]).
    pub damage: std::collections::HashMap<String, f64>,
    pub cargo: Vec<CargoRow>,
}

impl Vehicle {
    pub fn new(
        instance_id: String,
        def_id: String,
        name: String,
        year: Option<i32>,
        family: String,
        pos: [f64; 3],
        heading_deg: f64,
        fuel_l: f64,
        damage: std::collections::HashMap<String, f64>,
    ) -> Self {
        Self {
            instance_id,
            def_id,
            name,
            year,
            family,
            pos,
            heading_deg,
            speed_ms: 0.0,
            throttle: 0.0,
            brake: 0.0,
            steering: 0.0,
            engine_on: false,
            fuel_l,
            odometer_km: 0.0,
            coolant_temp_c: super::vehicle_engine_sim::AMBIENT_C,
            damage,
            cargo: Vec::new(),
        }
    }

    /// JSON-safe snapshot (used by the save provider + views).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// Rebuild from a snapshot; one corrupt field falls back, never fails
    /// the whole row (mirrors Python `Vehicle.from_dict` grace).
    pub fn from_json(data: &serde_json::Value) -> Result<Self, String> {
        let obj = data
            .as_object()
            .ok_or_else(|| format!("vehicle data must be an object, got {data}"))?;
        let get = |k: &str| obj.get(k).unwrap_or(&serde_json::Value::Null);
        let pos = match get("pos").as_array() {
            Some(a) if a.len() >= 3 => [f(&a[0], 0.0), f(&a[1], 0.0), f(&a[2], 0.0)],
            _ => [0.0, 0.0, 0.0],
        };
        let mut damage = std::collections::HashMap::new();
        if let Some(d) = get("damage").as_object() {
            for (k, v) in d {
                damage.insert(k.clone(), clamp01(f(v, 0.0) / 100.0) * 100.0);
            }
        }
        let mut cargo = Vec::new();
        if let Some(rows) = get("cargo").as_array() {
            for row in rows {
                let cid = row
                    .get("cargo_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let amt = row.get("amount").map(|v| f(v, 0.0)).unwrap_or(0.0);
                if !cid.is_empty() && amt > 0.0 {
                    cargo.push(CargoRow {
                        cargo_id: cid,
                        amount: amt,
                    });
                }
            }
        }
        let year = match get("year") {
            serde_json::Value::Null => None,
            v => {
                let s = if let Some(n) = v.as_i64() {
                    n.to_string()
                } else if let Some(n) = v.as_f64() {
                    n.to_string()
                } else {
                    v.as_str().unwrap_or("").to_string()
                };
                if s.trim().is_empty() {
                    None
                } else {
                    s.trim().parse::<f64>().ok().map(|y| y as i32).filter(|y| {
                        (1886..=2100).contains(y)
                    })
                }
            }
        };
        let steering = get("steering")
            .as_f64()
            .or_else(|| {
                get("steering")
                    .as_str()
                    .and_then(|s| s.parse::<f64>().ok())
            })
            .unwrap_or(0.0)
            .max(-1.0)
            .min(1.0);
        Ok(Self {
            instance_id: get("instance_id").as_str().unwrap_or("").to_string(),
            def_id: get("def_id").as_str().unwrap_or("").to_string(),
            name: get("name").as_str().unwrap_or("").to_string(),
            year,
            family: get("family").as_str().unwrap_or("").to_string(),
            pos,
            heading_deg: f(get("heading_deg"), 0.0),
            speed_ms: f(get("speed_ms"), 0.0),
            throttle: clamp01(f(get("throttle"), 0.0)),
            brake: clamp01(f(get("brake"), 0.0)),
            steering,
            engine_on: get("engine_on").as_bool().unwrap_or(false),
            fuel_l: f(get("fuel_l"), 0.0).max(0.0),
            odometer_km: f(get("odometer_km"), 0.0).max(0.0),
            coolant_temp_c: f(
                get("coolant_temp_c"),
                super::vehicle_engine_sim::AMBIENT_C,
            ),
            damage,
            cargo,
        })
    }
}
