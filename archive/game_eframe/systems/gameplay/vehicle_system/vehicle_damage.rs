//! Vehicle damage helper (`vehicle_damage.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_damage.py`: per-part
//! 0..100 damage + weighted overall condition.
//!
//! Design-doc rule: parts have weights, so a blown engine tanks the overall
//! condition while a busted fender (body) barely moves it.

use std::collections::HashMap;

use super::vehicle_defs::VehicleDef;
use super::vehicle_spec::get_f;

/// Part ids tracked per vehicle in v1.
pub const PARTS: &[&str] = &[
    "engine",
    "transmission",
    "fuel",
    "wheels",
    "body",
    "electrical",
    "suspension",
];

/// Fallback weights (normalized at runtime anyway).
fn fallback_weights() -> HashMap<String, f64> {
    [
        ("engine", 35.0),
        ("transmission", 15.0),
        ("fuel", 15.0),
        ("wheels", 10.0),
        ("body", 10.0),
        ("electrical", 8.0),
        ("suspension", 7.0),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), *v))
    .collect()
}

/// Weight per part from the def (falls back gracefully).
pub fn damage_weights(def: &VehicleDef) -> HashMap<String, f64> {
    let mut out = HashMap::new();
    let fb = fallback_weights();
    for part in PARTS {
        let w = get_f(&def.damage_weights, part, fb[*part]).max(0.0);
        out.insert(part.to_string(), w);
    }
    if out.values().sum::<f64>() <= 0.0 {
        return fb;
    }
    out
}

/// Fresh undamaged damage table.
pub fn blank_damage() -> HashMap<String, f64> {
    PARTS.iter().map(|p| (p.to_string(), 0.0)).collect()
}

/// Add damage to one part, clamped 0..100. Unknown parts are stored too.
pub fn apply_damage(damage: &mut HashMap<String, f64>, part: &str, amount: f64) {
    let key = {
        let t = part.trim().to_lowercase();
        if t.is_empty() {
            "body".to_string()
        } else {
            t
        }
    };
    let delta = if amount.is_finite() { amount } else { 0.0 };
    let current = damage.get(&key).copied().unwrap_or(0.0);
    damage.insert(key, (current + delta).max(0.0).min(100.0));
}

/// Overall health 0..100 (100 = pristine). Weighted by part weights.
pub fn overall_condition(damage: &HashMap<String, f64>, def: &VehicleDef) -> f64 {
    let weights = damage_weights(def);
    let total_w: f64 = weights.values().sum::<f64>().max(1.0);
    let mut dent = 0.0;
    for (part, w) in &weights {
        let d = damage.get(part).copied().unwrap_or(0.0);
        dent += d.max(0.0).min(100.0) * w;
    }
    (100.0 - dent / total_w).max(0.0).min(100.0)
}

/// True when condition hits 0 (wreck — engine forced off).
pub fn is_destroyed(damage: &HashMap<String, f64>, def: &VehicleDef) -> bool {
    overall_condition(damage, def) <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_hit_hurts_more_than_fender() {
        let def = VehicleDef::default();
        let mut a = blank_damage();
        let mut b = blank_damage();
        apply_damage(&mut a, "engine", 50.0);
        apply_damage(&mut b, "body", 50.0);
        assert!(overall_condition(&a, &def) < overall_condition(&b, &def));
    }
}
