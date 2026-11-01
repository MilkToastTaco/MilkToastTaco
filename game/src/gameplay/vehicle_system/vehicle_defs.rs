//! Vehicle definitions loader (`vehicle_defs.rs`).
//!
//! Rust port of the XML-loading half of
//! `game/core/systems/vehicles/vehicle_system.py`.
//!
//! Layout mirrored 1:1 (no `data/` changes needed):
//!
//! ```text
//! data/vehicles/definitions.xml        # shared <defaults> + <fuel_types>
//! data/vehicles/<family>/<model>.xml   # one <vehicle> per file
//! ```
//!
//! Semantics ported faithfully:
//! - `extends="other_id"` merges a base model (order-independent,
//!   cycle-safe; child-stated attributes win per-attribute).
//! - `part="manufacturer/id"` on any subsystem block resolves against the
//!   [`PartRegistry`](super::vehicle_parts::PartRegistry); inline attributes
//!   override the part spec. `part="none"` (plus `off`/`-`/`no`) clears an
//!   inherited fitted part. Unknown refs warn + fall back to inline stats.
//! - Fitted parts whose `fits_*` whitelists reject the vehicle are dropped
//!   (warn + empty spec so the sim falls back to code defaults).
//! - One corrupt file warns and is skipped — it never kills the whole load.

use std::collections::HashMap;
use std::path::Path;

use super::vehicle_parts::{PartRegistry, WarnSink};
use super::vehicle_spec::{SpecMap, clamp, get_f, get_s, parse_spec_element};

/// Subsystem blocks that may carry `part="manufacturer/id"`.
/// (`damage_weights` never resolves — pure vehicle tuning.)
pub const PART_BLOCKS: &[&str] = &[
    "physics",
    "engine",
    "fuel",
    "transmission",
    "drivetrain",
    "differential",
    "wheels",
    "tires",
    "suspension",
    "steering",
    "brakes",
    "electrical",
    "turbo",
    "starter",
    "crankshaft",
    "injectors",
    "pistons",
    "radiator",
];

/// Values that explicitly clear an inherited `part="..."` ref.
const CLEAR_PART_REFS: &[&str] = &["none", "off", "-", "no"];

/// Meta blocks: economy / insurance / compliance. Unlike [`PART_BLOCKS`]
/// these never resolve `part="..."` refs — they are plain vehicle data for
/// future shop, ownership and legal systems. The sim loads them today so
/// they are validated and dashboard-visible, but no gameplay reads them yet.
pub const META_BLOCKS: &[&str] = &["economy", "insurance", "compliance"];

/// Arcade top-down tuning blocks (`<arcade>` + `<drive>` alias). Plain
/// vehicle data like [`META_BLOCKS`]: never resolve `part="..."` refs.
/// Merged into a single `blocks["arcade"]` entry (`<arcade>` wins
/// per-attribute, `<drive>` fills gaps, child wins through `extends`).
/// See `vehicle_arcade.rs` for semantics + `<physics>` derivation fallback.
pub const ARCADE_BLOCKS: &[&str] = &["arcade", "drive"];

/// Insurance cover classes (`<insurance type="...">`). Stored as `u8` in
/// [`InsuranceSpec::ins_type`]; use [`insurance_label`] for the display name.
pub const INSURANCE_DRIVER: u8 = 1;
pub const INSURANCE_COMMERCIAL: u8 = 2;
pub const INSURANCE_INDUSTRIAL: u8 = 3;
pub const INSURANCE_LEISURE: u8 = 4;
pub const INSURANCE_MILITARY_EMERGENCY: u8 = 5;
pub const INSURANCE_AGRICULTURE: u8 = 6;

/// Display name for an insurance `type` id (1-6). Unknown ids report as
/// "Unknown" — the loader warns and falls back to Driver (1) instead.
pub fn insurance_label(ins_type: u8) -> &'static str {
    match ins_type {
        INSURANCE_DRIVER => "Driver",
        INSURANCE_COMMERCIAL => "Commercial",
        INSURANCE_INDUSTRIAL => "Industrial",
        INSURANCE_LEISURE => "Leisure",
        INSURANCE_MILITARY_EMERGENCY => "Military/Emergency",
        INSURANCE_AGRICULTURE => "Agriculture",
        _ => "Unknown",
    }
}

/// Economy data (`<economy .../>`): shop/ownership future-proofing.
/// Loaded + validated today; no gameplay system reads these yet.
#[derive(Debug, Clone)]
pub struct EconomySpec {
    /// Sticker price in base currency credits (>= 0, 0 = not for sale/unknown).
    pub price: f64,
    /// Vehicle revision count: how many updates this model has had (>= 1).
    pub version: u32,
    /// Value depreciation speed, 0-100 (0 = holds value, 100 = drops fastest).
    /// A future economy system will use this for resale curves.
    pub depreciation: f64,
    /// Expected service cost per driven km (>= 0, future upkeep system).
    pub upkeep_per_km: f64,
    /// Tax band label (e.g. "A"/"B"/"C", "" = unrated, future tax system).
    pub tax_class: String,
}

impl Default for EconomySpec {
    fn default() -> Self {
        Self {
            price: 0.0,
            version: 1,
            depreciation: 50.0,
            upkeep_per_km: 0.0,
            tax_class: String::new(),
        }
    }
}

/// Insurance data (`<insurance .../>`): cover class + valuation.
/// Loaded + validated today; no gameplay system reads these yet.
#[derive(Debug, Clone)]
pub struct InsuranceSpec {
    /// Cover class 1-6 (see `INSURANCE_*`; invalid falls back to 1 = Driver).
    pub ins_type: u8,
    /// Average insured-for value in credits (>= 0, often ~= price).
    pub insured_value: f64,
    /// Excess paid by the driver on a claim (>= 0).
    pub deductible: f64,
    /// Yearly premium estimate in credits (>= 0, future billing).
    pub premium_year: f64,
}

impl Default for InsuranceSpec {
    fn default() -> Self {
        Self {
            ins_type: INSURANCE_DRIVER,
            insured_value: 0.0,
            deductible: 0.0,
            premium_year: 0.0,
        }
    }
}

/// Compliance data (`<compliance .../>`): legal road status + extras.
/// Loaded + validated today; no gameplay system reads these yet.
#[derive(Debug, Clone)]
pub struct ComplianceSpec {
    /// True when the vehicle, in stock form, is road worthy.
    pub roadworthy: bool,
    /// Emissions standard label (e.g. "Euro6", "EPA", "Zero" for EVs).
    pub emissions: String,
    /// Rated seating capacity (0 = unstated).
    pub seats: u32,
    /// Rated towing capacity in kg (0 = not rated).
    pub max_tow_kg: f64,
    /// Driver licence class required (e.g. "B", "C", "" = standard).
    pub needs_license: String,
}

impl Default for ComplianceSpec {
    fn default() -> Self {
        Self {
            roadworthy: true,
            emissions: String::new(),
            seats: 0,
            max_tow_kg: 0.0,
            needs_license: String::new(),
        }
    }
}

/// One loaded vehicle definition (static specs; live state lives in
/// [`Vehicle`](super::vehicle::Vehicle)).
#[derive(Debug, Clone, Default)]
pub struct VehicleDef {
    pub id: String,
    pub name: String,
    pub category: String,
    pub year: Option<i32>,
    pub family: String,
    pub description: String,
    pub extends_base: Option<String>,
    /// Resolved subsystem specs (part base + inline overrides merged).
    pub blocks: HashMap<String, SpecMap>,
    /// `block -> part key` for blocks fitted from the catalog.
    pub part_keys: HashMap<String, Option<String>>,
    pub cargo: SpecMap,
    pub damage_weights: SpecMap,
    /// Shop/ownership future-proofing (`<economy .../>`). No gameplay yet.
    pub economy: EconomySpec,
    /// Cover class + valuation (`<insurance .../>`). No gameplay yet.
    pub insurance: InsuranceSpec,
    /// Legal road status + extras (`<compliance .../>`). No gameplay yet.
    pub compliance: ComplianceSpec,
    /// Optional independently moving vehicle art/components.
    pub articulated_parts: Vec<VehiclePartDef>,
    /// Preview art reference (`image="..."` on `<vehicle>`; "" = none).
    /// Either a path relative to `assets/2D/vehicles_full/`, a root-relative
    /// `assets/` path, or a bare stem. Merged through `extends` (child wins,
    /// like name/category).
    pub image: String,
    pub source: String,
}

impl VehicleDef {
    /// One subsystem spec block (`{}` when absent).
    pub fn block(&self, name: &str) -> SpecMap {
        self.blocks.get(name).cloned().unwrap_or_default()
    }

    /// Part key fitted on a block (`None` = inline/code defaults).
    pub fn part_key(&self, name: &str) -> Option<String> {
        self.part_keys.get(name).cloned().flatten()
    }
}

/// One reusable sprite part mounted to a vehicle body. Coordinates and
/// dimensions are in the vehicle's displayed pixel space; pivot coordinates
/// are normalized within the part image.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VehiclePartDef {
    pub id: String,
    pub image: String,
    pub mount_x: f32,
    pub mount_y: f32,
    pub size_x: f32,
    pub size_y: f32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub control: String,
    pub rotation_speed_deg_s: f32,
    pub muzzle_x: f32,
    pub muzzle_y: f32,
    pub projectile_image: String,
    pub projectile_speed: f32,
    pub projectile_damage: f32,
    pub fire_interval_s: f32,
}

/// Global tick knobs from `<defaults>` (mirrors Python `_DEFAULTS`).
#[derive(Debug, Clone)]
pub struct VehicleDefaults {
    pub tick_wear_per_km: f64,
    pub fuel_warning_pct: f64,
}

impl Default for VehicleDefaults {
    fn default() -> Self {
        Self {
            tick_wear_per_km: 0.05,
            fuel_warning_pct: 15.0,
        }
    }
}

/// Raw phase-1 vehicle (inline dicts, `extends` unresolved).
#[derive(Debug, Clone)]
struct RawVehicle {
    id: String,
    extends: Option<String>,
    name: Option<String>,
    category: Option<String>,
    year_raw: Option<String>,
    family: String,
    description: Option<String>,
    image: Option<String>,
    blocks: HashMap<String, SpecMap>,
    cargo: SpecMap,
    damage_weights: SpecMap,
    /// Raw `<economy>` attrs (merged through `extends`, typed in `def_from_merged`).
    economy: SpecMap,
    /// Raw `<insurance>` attrs (merged through `extends`, typed in `def_from_merged`).
    insurance: SpecMap,
    /// Raw `<compliance>` attrs (merged through `extends`, typed in `def_from_merged`).
    compliance: SpecMap,
    articulated_parts: Vec<VehiclePartDef>,
    source: String,
}

// ---------------------------------------------------------------------------
// Meta blocks (economy / insurance / compliance): graceful typed parsing.
// Missing keys fall back silently (validator nudges authors); present but
// garbage values warn + fall back so one typo never kills the whole load.
// ---------------------------------------------------------------------------

/// Number lookup with fallback: missing key -> `default` silently, garbage
/// text -> warn + `default` (mirrors the loader's graceful philosophy).
fn num_or_warn(
    map: &SpecMap,
    key: &str,
    default: f64,
    block: &str,
    source: &str,
    vid: &str,
    warn: &WarnSink,
) -> f64 {
    match map.get(key) {
        None => default,
        Some(v) => match v {
            super::vehicle_spec::SpecValue::Int(i) => *i as f64,
            super::vehicle_spec::SpecValue::Float(f) => *f,
            super::vehicle_spec::SpecValue::Text(s) => match s.trim().parse::<f64>() {
                Ok(f) => f,
                Err(_) => {
                    warn(format!(
                        "{source}: vehicle '{vid}' <{block}> has invalid {key} '{s}', using {default}"
                    ));
                    default
                }
            },
        },
    }
}

/// Strict-ish bool: true/false/1/0/yes/no/on/off (case-insensitive).
/// Garbage warns + falls back to `default`.
fn bool_or_warn(
    map: &SpecMap,
    key: &str,
    default: bool,
    block: &str,
    source: &str,
    vid: &str,
    warn: &WarnSink,
) -> bool {
    match map.get(key) {
        None => default,
        Some(v) => {
            let t = v.as_str().trim().to_lowercase();
            match t.as_str() {
                "true" | "1" | "yes" | "y" | "on" => true,
                "false" | "0" | "no" | "n" | "off" => false,
                _ => {
                    warn(format!(
                        "{source}: vehicle '{vid}' <{block}> has invalid {key} '{t}', using {default}"
                    ));
                    default
                }
            }
        }
    }
}

/// Build the typed [`EconomySpec`] from a merged raw map (clamped, warned).
fn parse_economy(map: &SpecMap, source: &str, vid: &str, warn: &WarnSink) -> EconomySpec {
    // price: sticker price in credits (>= 0, negatives clamp with a warn).
    let price = num_or_warn(map, "price", 0.0, "economy", source, vid, warn).max(0.0);
    // version: revision count (>= 1, fractions round down, min 1).
    let version_raw = num_or_warn(map, "version", 1.0, "economy", source, vid, warn);
    let version = (version_raw.floor() as i64).max(1) as u32;
    if version_raw < 1.0 {
        warn(format!(
            "{source}: vehicle '{vid}' <economy> has version '{version_raw}', using 1"
        ));
    }
    // depreciation: 0-100 speed of value loss (clamped into range).
    let depreciation = clamp(
        num_or_warn(map, "depreciation", 50.0, "economy", source, vid, warn),
        0.0,
        100.0,
    );
    // upkeep_per_km: service cost per km (>= 0).
    let upkeep_per_km =
        num_or_warn(map, "upkeep_per_km", 0.0, "economy", source, vid, warn).max(0.0);
    // tax_class: free-form band label ("" = unrated).
    let tax_class = get_s(map, "tax_class", "");
    EconomySpec {
        price,
        version,
        depreciation,
        upkeep_per_km,
        tax_class,
    }
}

/// Build the typed [`InsuranceSpec`] from a merged raw map (clamped, warned).
fn parse_insurance(map: &SpecMap, source: &str, vid: &str, warn: &WarnSink) -> InsuranceSpec {
    // type: cover class 1-6 (invalid falls back to 1 = Driver with a warn).
    let raw_type = num_or_warn(map, "type", 1.0, "insurance", source, vid, warn);
    let ins_type = raw_type.floor() as i64;
    let ins_type = if (1..=6).contains(&ins_type) {
        ins_type as u8
    } else {
        warn(format!(
            "{source}: vehicle '{vid}' <insurance> has invalid type '{raw_type}', using 1 (Driver)"
        ));
        INSURANCE_DRIVER
    };
    // insured_value: average insured-for value in credits (>= 0).
    let insured_value =
        num_or_warn(map, "insured_value", 0.0, "insurance", source, vid, warn).max(0.0);
    // deductible: driver excess on a claim (>= 0).
    let deductible =
        num_or_warn(map, "deductible", 0.0, "insurance", source, vid, warn).max(0.0);
    // premium_year: yearly premium estimate in credits (>= 0).
    let premium_year =
        num_or_warn(map, "premium_year", 0.0, "insurance", source, vid, warn).max(0.0);
    InsuranceSpec {
        ins_type,
        insured_value,
        deductible,
        premium_year,
    }
}

/// Build the typed [`ComplianceSpec`] from a merged raw map (clamped, warned).
fn parse_compliance(map: &SpecMap, source: &str, vid: &str, warn: &WarnSink) -> ComplianceSpec {
    // roadworthy: stock-form road legality (defaults true for old files).
    let roadworthy = bool_or_warn(map, "roadworthy", true, "compliance", source, vid, warn);
    // emissions: standard label such as Euro6/EPA/Zero ("" = unstated).
    let emissions = get_s(map, "emissions", "");
    // seats: rated capacity (0 = unstated, negatives clamp with a warn).
    let seats_raw = num_or_warn(map, "seats", 0.0, "compliance", source, vid, warn);
    let seats = (seats_raw.floor() as i64).max(0) as u32;
    // max_tow_kg: rated towing capacity (0 = not rated).
    let max_tow_kg =
        num_or_warn(map, "max_tow_kg", 0.0, "compliance", source, vid, warn).max(0.0);
    // needs_license: licence class required ("" = standard car licence).
    let needs_license = get_s(map, "needs_license", "");
    ComplianceSpec {
        roadworthy,
        emissions,
        seats,
        max_tow_kg,
        needs_license,
    }
}

fn parse_year(raw: Option<&str>, source: &str, vid: &str, warn: &WarnSink) -> Option<i32> {    let text = raw.unwrap_or("").trim();
    if text.is_empty() {
        return None;
    }
    let year: i32 = match text.parse::<f64>() {
        Ok(v) => v as i32,
        Err(_) => {
            warn(format!(
                "{source}: vehicle '{vid}' has invalid year '{text}', ignored"
            ));
            return None;
        }
    };
    if !(1886..=2100).contains(&year) {
        warn(format!(
            "{source}: vehicle '{vid}' has implausible year '{text}', ignored"
        ));
        return None;
    }
    Some(year)
}

fn parse_raw_vehicle_el(
    el: roxmltree::Node,
    source: &str,
    family: &str,
    warn: &WarnSink,
) -> Option<(String, RawVehicle)> {
    let vid = el.attribute("id").unwrap_or("").trim().to_string();
    if vid.is_empty() {
        warn(format!("{source}: vehicle missing id, skipped"));
        return None;
    }
    let mut blocks = HashMap::new();
    for b in PART_BLOCKS {
        let spec = el
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == *b)
            .map(|n| parse_spec_element(n, &["description"]))
            .unwrap_or_default();
        blocks.insert(b.to_string(), spec);
    }
    // Arcade top-down tuning: `<drive>` alias merged first, `<arcade>`
    // wins per-attribute. Stored as plain `blocks["arcade"]` (no part
    // refs); empty when neither block is stated (callers derive from
    // `<physics>` instead — see vehicle_arcade.rs).
    {
        let mut arcade = el
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "drive")
            .map(|n| parse_spec_element(n, &["description"]))
            .unwrap_or_default();
        let over = el
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "arcade")
            .map(|n| parse_spec_element(n, &["description"]))
            .unwrap_or_default();
        arcade.extend(over);
        blocks.insert("arcade".to_string(), arcade);
    }
    // Meta blocks (economy / insurance / compliance): plain data, no part
    // refs, merged through `extends` like cargo below.
    let mut meta = HashMap::new();
    for b in META_BLOCKS {
        let spec = el
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == *b)
            .map(|n| parse_spec_element(n, &["description"]))
            .unwrap_or_default();
        meta.insert(b.to_string(), spec);
    }
    let description = el
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "description")
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let articulated_parts = el
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "articulated_parts")
        .map(|parts| {
            parts
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() == "part")
                .filter_map(|part| {
                    let id = part.attribute("id").unwrap_or("").trim().to_string();
                    let image = part.attribute("image").unwrap_or("").trim().to_string();
                    if id.is_empty() || image.is_empty() {
                        warn(format!(
                            "{source}: vehicle '{vid}' has an articulated part without id/image, skipped"
                        ));
                        return None;
                    }
                    let number = |name: &str, default: f32| {
                        part.attribute(name)
                            .and_then(|value| value.parse::<f32>().ok())
                            .filter(|value| value.is_finite())
                            .unwrap_or(default)
                    };
                    let size_x = number("size_x", 0.0);
                    let size_y = number("size_y", 0.0);
                    if size_x <= 0.0 || size_y <= 0.0 {
                        warn(format!(
                            "{source}: vehicle '{vid}' articulated part '{id}' has invalid size, skipped"
                        ));
                        return None;
                    }
                    Some(VehiclePartDef {
                        id,
                        image,
                        mount_x: number("mount_x", 0.0),
                        mount_y: number("mount_y", 0.0),
                        size_x,
                        size_y,
                        pivot_x: number("pivot_x", 0.5).clamp(0.0, 1.0),
                        pivot_y: number("pivot_y", 0.5).clamp(0.0, 1.0),
                        control: part.attribute("control").unwrap_or("").trim().to_string(),
                        rotation_speed_deg_s: number("rotation_speed_deg_s", 120.0)
                            .clamp(1.0, 1080.0),
                        muzzle_x: number("muzzle_x", 0.0),
                        muzzle_y: number("muzzle_y", 0.0),
                        projectile_image: part
                            .attribute("projectile_image")
                            .unwrap_or("")
                            .trim()
                            .to_string(),
                        projectile_speed: number("projectile_speed", 0.0).max(0.0),
                        projectile_damage: number("projectile_damage", 0.0).max(0.0),
                        fire_interval_s: number("fire_interval_s", 1.0).clamp(0.02, 30.0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let opt = |name: &str| {
        el.attribute(name)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    Some((
        vid.to_lowercase(),
        RawVehicle {
            id: vid,
            extends: opt("extends"),
            name: opt("name"),
            category: opt("category"),
            year_raw: opt("year"),
            family: family.trim().to_string(),
            description,
            image: opt("image"),
            blocks,
            cargo: el
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "cargo")
                .map(|n| parse_spec_element(n, &["description"]))
                .unwrap_or_default(),
            damage_weights: el
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "damage_weights")
                .map(|n| parse_spec_element(n, &["description"]))
                .unwrap_or_default(),
            economy: meta.remove("economy").unwrap_or_default(),
            insurance: meta.remove("insurance").unwrap_or_default(),
            compliance: meta.remove("compliance").unwrap_or_default(),
            articulated_parts,
            source: source.to_string(),
        },
    ))
}

fn merged_raw(raw: &RawVehicle, base: Option<&RawVehicle>) -> RawVehicle {
    match base {
        None => raw.clone(),
        Some(b) => {
            let mut blocks = HashMap::new();
            for name in PART_BLOCKS {
                let child = raw.blocks.get(*name).cloned().unwrap_or_default();
                let cleared = child
                    .get("part")
                    .map(|v| CLEAR_PART_REFS.contains(&v.as_str().trim().to_lowercase().as_str()))
                    .unwrap_or(false);
                let merged = if cleared {
                    let mut m = child;
                    m.remove("part");
                    m
                } else {
                    let mut m = b.blocks.get(*name).cloned().unwrap_or_default();
                    m.extend(child);
                    m
                };
                blocks.insert(name.to_string(), merged);
            }
            // Arcade tuning merges per-attribute like cargo: a facelift
            // tweaks one knob (e.g. turn_rate) while inheriting the rest.
            // (`blocks["arcade"]` already holds `<drive>`+`<arcade>` merged
            // per file — see parse_raw_vehicle_el.)
            let mut arcade_merged = b.blocks.get("arcade").cloned().unwrap_or_default();
            arcade_merged.extend(raw.blocks.get("arcade").cloned().unwrap_or_default());
            blocks.insert("arcade".to_string(), arcade_merged);
            let mut damage = b.damage_weights.clone();
            damage.extend(raw.damage_weights.clone());
            let mut cargo = b.cargo.clone();
            cargo.extend(raw.cargo.clone());
            // Meta blocks merge per-attribute like cargo: a child tweaks one
            // number (e.g. facelift price) while inheriting the rest.
            let mut economy = b.economy.clone();
            economy.extend(raw.economy.clone());
            let mut insurance = b.insurance.clone();
            insurance.extend(raw.insurance.clone());
            let mut compliance = b.compliance.clone();
            compliance.extend(raw.compliance.clone());
            RawVehicle {
                id: raw.id.clone(),
                extends: None,
                name: raw.name.clone().or_else(|| b.name.clone()),
                category: raw.category.clone().or_else(|| b.category.clone()),
                year_raw: raw.year_raw.clone().or_else(|| b.year_raw.clone()),
                family: raw.family.clone(),
                description: raw
                    .description
                    .clone()
                    .or_else(|| b.description.clone()),
                image: raw.image.clone().or_else(|| b.image.clone()),
                blocks,
                cargo,
                damage_weights: damage,
                economy,
                insurance,
                compliance,
                articulated_parts: if raw.articulated_parts.is_empty() {
                    b.articulated_parts.clone()
                } else {
                    raw.articulated_parts.clone()
                },
                source: raw.source.clone(),
            }
        }
    }
}

fn resolve_raw_chain(
    key: &str,
    raws: &HashMap<String, RawVehicle>,
    stack: &mut Vec<String>,
    warned: &mut Vec<String>,
    warn: &WarnSink,
) -> RawVehicle {
    let raw = raws[key].clone();
    let base_id = raw
        .extends
        .clone()
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if base_id.is_empty() {
        return merged_raw(&raw, None);
    }
    if !raws.contains_key(&base_id) {
        if !warned.contains(&key.to_string()) {
            warned.push(key.to_string());
            warn(format!(
                "{}: vehicle '{}' extends unknown '{}', loading standalone",
                raw.source,
                raw.id,
                raw.extends.clone().unwrap_or_default()
            ));
        }
        return merged_raw(&raw, None);
    }
    if stack.contains(&base_id) {
        if !warned.contains(&key.to_string()) {
            warned.push(key.to_string());
            warn(format!(
                "{}: vehicle '{}' extends cycle, loading standalone",
                raw.source, raw.id
            ));
        }
        return merged_raw(&raw, None);
    }
    stack.push(key.to_string());
    let base_merged = resolve_raw_chain(&base_id, raws, stack, warned, warn);
    stack.pop();
    merged_raw(&raw, Some(&base_merged))
}

/// Resolve `part="mfr/id"` inside one parsed block dict.
/// Returns `(merged_spec, part_key_or_None)`.
fn resolve_part_dict(
    inline: &SpecMap,
    block: &str,
    source: &str,
    vid: &str,
    parts: &PartRegistry,
    warn: &WarnSink,
) -> (SpecMap, Option<String>) {
    let mut inline = inline.clone();
    let ref_ = inline
        .remove("part")
        .map(|v| v.as_str())
        .unwrap_or_default();
    if ref_.trim().is_empty() {
        return (inline, None);
    }
    if CLEAR_PART_REFS.contains(&ref_.trim().to_lowercase().as_str()) {
        return (inline, None);
    }
    let part = match parts.get(&ref_) {
        Some(p) => p.clone(),
        None => {
            warn(format!(
                "{source}: vehicle '{vid}' references unknown part '{ref_}', using inline {block} stats"
            ));
            return (inline, None);
        }
    };
    if part.part_type != block {
        warn(format!(
            "{source}: vehicle '{vid}' puts part '{ref_}' (a {}) in <{block}>, kept anyway",
            part.part_type
        ));
    }
    let mut merged = part.spec.clone();
    merged.extend(inline);
    (merged, Some(part.key))
}

fn enforce_fitment(def: &mut VehicleDef, parts: &PartRegistry, warn: &WarnSink) {
    let engine_mounts = def
        .part_key("engine")
        .map(|e| parts.mounts_of(&e))
        .unwrap_or_default();
    let engine = def.part_key("engine").unwrap_or_default();
    for block in PART_BLOCKS {
        let part_key = match def.part_key(block) {
            Some(k) => k,
            None => continue,
        };
        let mut ctx = HashMap::new();
        ctx.insert("engine".to_string(), engine.clone());
        ctx.insert("family".to_string(), def.family.clone());
        ctx.insert("mounts".to_string(), engine_mounts.join(" "));
        if !parts.is_compatible(&part_key, &ctx) {
            warn(format!(
                "{}: vehicle '{}' drops {block} part '{part_key}' (does not fit engine '{engine}' / family '{}')",
                def.source, def.id, def.family
            ));
            def.blocks.insert(block.to_string(), SpecMap::new());
            def.part_keys.insert(block.to_string(), None);
        }
    }
}

fn def_from_merged(
    m: &RawVehicle,
    extends_base: Option<String>,
    parts: &PartRegistry,
    warn: &WarnSink,
) -> VehicleDef {
    let mut def = VehicleDef {
        id: m.id.clone(),
        name: m.name.clone().unwrap_or_else(|| m.id.clone()),
        category: m.category.clone().unwrap_or_default(),
        year: parse_year(m.year_raw.as_deref(), &m.source, &m.id, warn),
        family: m.family.clone(),
        description: m.description.clone().unwrap_or_default(),
        image: m.image.clone().unwrap_or_default(),
        extends_base,
        cargo: m.cargo.clone(),
        damage_weights: m.damage_weights.clone(),
        economy: parse_economy(&m.economy, &m.source, &m.id, warn),
        insurance: parse_insurance(&m.insurance, &m.source, &m.id, warn),
        compliance: parse_compliance(&m.compliance, &m.source, &m.id, warn),
        articulated_parts: m.articulated_parts.clone(),
        source: m.source.clone(),
        ..Default::default()
    };
    for block in PART_BLOCKS {
        let inline = m.blocks.get(*block).cloned().unwrap_or_default();
        let (spec, key) = resolve_part_dict(&inline, block, &m.source, &m.id, parts, warn);
        def.blocks.insert(block.to_string(), spec);
        def.part_keys.insert(block.to_string(), key);
    }
    // Arcade tuning: plain data, no part refs — copy the merged
    // `<drive>`+`<arcade>` map straight through (empty = derive from
    // `<physics>` at use time; see vehicle_arcade.rs).
    def.blocks.insert(
        "arcade".to_string(),
        m.blocks.get("arcade").cloned().unwrap_or_default(),
    );
    // Keep the `<drive>` alias visible too so dashboards can echo the
    // author's original spelling when only the alias was stated.
    def.blocks.insert(
        "drive".to_string(),
        m.blocks.get("drive").cloned().unwrap_or_default(),
    );
    enforce_fitment(&mut def, parts, warn);
    def
}

fn finalize_raws(
    raws: &HashMap<String, RawVehicle>,
    parts: &PartRegistry,
    warn: &WarnSink,
) -> HashMap<String, VehicleDef> {
    let mut parsed = HashMap::new();
    let mut warned = Vec::new();
    for key in raws.keys() {
        let mut stack = Vec::new();
        let merged = resolve_raw_chain(key, raws, &mut stack, &mut warned, warn);
        // Remember the chain head for dashboards.
        let mut chain: Vec<String> = Vec::new();
        let mut cursor: Option<String> = Some(key.clone());
        let mut seen = vec![key.clone()];
        while let Some(c) = cursor {
            let ext = raws
                .get(&c)
                .and_then(|r| r.extends.clone())
                .unwrap_or_default()
                .trim()
                .to_lowercase();
            if ext.is_empty() || !raws.contains_key(&ext) || seen.contains(&ext) {
                break;
            }
            chain.push(raws[&ext].id.clone());
            seen.push(ext.clone());
            cursor = Some(ext);
        }
        let def = def_from_merged(
            &merged,
            chain.into_iter().next(),
            parts,
            warn,
        );
        if parsed.contains_key(key) {
            warn(format!(
                "vehicle_system: duplicate vehicle '{}', overwriting",
                def.id
            ));
        }
        parsed.insert(key.clone(), def);
    }
    parsed
}

fn apply_shared_defs(
    root: roxmltree::Node,
    source: &str,
    defaults: &mut VehicleDefaults,
    fuel_types: &mut HashMap<String, String>,
    warn: &WarnSink,
) {
    let _ = warn;
    let _ = source;
    if let Some(d) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "defaults")
    {
        defaults.tick_wear_per_km = d
            .attribute("tick_wear_per_km")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.05)
            .max(0.0);
        defaults.fuel_warning_pct = d
            .attribute("fuel_warning_pct")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(15.0)
            .max(0.0);
    }
    if let Some(fuels) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "fuel_types")
    {
        fuel_types.clear();
        for f in fuels
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "fuel")
        {
            let fid = f.attribute("id").unwrap_or("").trim().to_lowercase();
            if !fid.is_empty() {
                let label = f
                    .attribute("label")
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| fid.clone());
                fuel_types.insert(fid, label);
            }
        }
    }
}

/// Loaded defs store (explicit instance — no hidden global).
pub struct VehicleDefs {
    pub defs: HashMap<String, VehicleDef>,
    pub defaults: VehicleDefaults,
    pub fuel_types: HashMap<String, String>,
    pub loaded_path: Option<String>,
    warn: WarnSink,
}

impl VehicleDefs {
    pub fn new(warn: WarnSink) -> Self {
        Self {
            defs: HashMap::new(),
            defaults: VehicleDefaults::default(),
            fuel_types: HashMap::new(),
            loaded_path: None,
            warn,
        }
    }

    /// Load defs from a directory (`definitions.xml` + `*/*.xml`), a single
    /// XML file, or fall back gracefully. Cached until `force` or a new path.
    /// `parts` resolves `part="..."` refs (its own load is never forced here,
    /// mirroring Python's `ensure_parts_loaded`).
    pub fn load(&mut self, path: &Path, parts: &PartRegistry, force: bool) -> usize {
        let resolved = path.to_string_lossy().to_string();
        if !force && !self.defs.is_empty() && self.loaded_path.as_deref() == Some(&resolved) {
            return self.defs.len();
        }
        let mut raws: HashMap<String, RawVehicle> = HashMap::new();
        let mut loaded = false;
        if path.is_dir() {
            let defs_file = path.join("definitions.xml");
            if defs_file.exists() {
                match std::fs::read_to_string(&defs_file) {
                    Ok(text) => match roxmltree::Document::parse(&text) {
                        Ok(doc) => apply_shared_defs(
                            doc.root_element(),
                            "definitions.xml",
                            &mut self.defaults,
                            &mut self.fuel_types,
                            &self.warn,
                        ),
                        Err(e) => (self.warn)(format!(
                            "vehicle_system: could not parse '{defs_file}': {e}",
                            defs_file = defs_file.display()
                        )),
                    },
                    Err(e) => (self.warn)(format!(
                        "vehicle_system: could not parse '{defs_file}': {e}",
                        defs_file = defs_file.display()
                    )),
                }
            }
            let mut files: Vec<std::path::PathBuf> = Vec::new();
            if let Ok(families) = std::fs::read_dir(path) {
                for fam in families.flatten() {
                    let fpath = fam.path();
                    if !fpath.is_dir() {
                        continue;
                    }
                    if let Ok(models) = std::fs::read_dir(&fpath) {
                        for model in models.flatten() {
                            let mpath = model.path();
                            if mpath.extension().map(|e| e == "xml").unwrap_or(false) {
                                files.push(mpath);
                            }
                        }
                    }
                }
            }
            files.sort();
            for xml_file in files {
                let text = match std::fs::read_to_string(&xml_file) {
                    Ok(t) => t,
                    Err(e) => {
                        (self.warn)(format!(
                            "vehicle_system: could not parse '{}': {e}",
                            xml_file.display()
                        ));
                        continue;
                    }
                };
                let doc = match roxmltree::Document::parse(&text) {
                    Ok(d) => d,
                    Err(e) => {
                        (self.warn)(format!(
                            "vehicle_system: could not parse '{}': {e}",
                            xml_file.display()
                        ));
                        continue;
                    }
                };
                let root = doc.root_element();
                let rows: Vec<roxmltree::Node> = if root.tag_name().name() == "vehicle" {
                    vec![root]
                } else {
                    root.children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "vehicle")
                        .collect()
                };
                if rows.is_empty() {
                    (self.warn)(format!(
                        "vehicle_system: '{}' has no <vehicle>, skipped",
                        xml_file.display()
                    ));
                    continue;
                }
                let file_name = xml_file
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let family = xml_file
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                for v in rows {
                    match parse_raw_vehicle_el(v, &file_name, &family, &self.warn) {
                        Some((key, raw)) => {
                            if raws.contains_key(&key) {
                                (self.warn)(format!(
                                    "vehicle_system: duplicate vehicle '{}', overwriting",
                                    raw.id
                                ));
                            }
                            raws.insert(key, raw);
                        }
                        None => continue,
                    }
                }
            }
            if !raws.is_empty() {
                loaded = true;
            }
        } else if path.is_file() {
            let text = match std::fs::read_to_string(path) {
                Ok(t) => t,
                Err(e) => {
                    (self.warn)(format!(
                        "vehicle_system: could not parse '{}': {e}",
                        path.display()
                    ));
                    return self.defs.len();
                }
            };
            let doc = match roxmltree::Document::parse(&text) {
                Ok(d) => d,
                Err(e) => {
                    (self.warn)(format!(
                        "vehicle_system: could not parse '{}': {e}",
                        path.display()
                    ));
                    return self.defs.len();
                }
            };
            let root = doc.root_element();
            let file_name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            match root.tag_name().name() {
                "vehicle" => {
                    let family = if path
                        .parent()
                        .and_then(|p| p.file_name())
                        .map(|s| s.to_string_lossy() == "vehicles")
                        .unwrap_or(true)
                    {
                        String::new()
                    } else {
                        path.parent()
                            .and_then(|p| p.file_name())
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_default()
                    };
                    if let Some((key, raw)) =
                        parse_raw_vehicle_el(root, &file_name, &family, &self.warn)
                    {
                        raws.insert(key, raw);
                        loaded = true;
                    }
                }
                "vehicle_defs" | "vehicle_definitions" | "vehicles" => {
                    apply_shared_defs(
                        root,
                        &file_name,
                        &mut self.defaults,
                        &mut self.fuel_types,
                        &self.warn,
                    );
                    for v in root
                        .children()
                        .filter(|n| n.is_element() && n.tag_name().name() == "vehicle")
                    {
                        if let Some((key, raw)) =
                            parse_raw_vehicle_el(v, &file_name, "", &self.warn)
                        {
                            if raws.contains_key(&key) {
                                (self.warn)(format!(
                                    "vehicle_system: duplicate vehicle '{}', overwriting",
                                    raw.id
                                ));
                            }
                            raws.insert(key, raw);
                        }
                    }
                    if !raws.is_empty() {
                        loaded = true;
                    }
                }
                other => {
                    (self.warn)(format!(
                        "vehicle_system: '{}' has unexpected root <{other}>, skipped",
                        path.display()
                    ));
                    return self.defs.len();
                }
            }
        } else {
            (self.warn)(format!(
                "vehicle_system: defs not found '{}', keeping previous defs",
                path.display()
            ));
            return self.defs.len();
        }
        if !loaded || raws.is_empty() {
            (self.warn)(format!(
                "vehicle_system: no vehicles parsed from '{}', keeping previous defs",
                path.display()
            ));
            return self.defs.len();
        }
        let parsed = finalize_raws(&raws, parts, &self.warn);
        if parsed.is_empty() {
            return self.defs.len();
        }
        self.defs = parsed;
        self.loaded_path = Some(resolved);
        self.defs.len()
    }

    pub fn get(&self, def_id: &str) -> Option<&VehicleDef> {
        self.defs.get(def_id.trim().to_lowercase().as_str())
    }

    pub fn clear(&mut self) {
        self.defs.clear();
        self.loaded_path = None;
    }

    /// Clamp helper re-export for sibling modules.
    pub fn clamp01(v: f64) -> f64 {
        clamp(v, 0.0, 1.0)
    }
}

/// Dashboard summaries (`id/name/category/year/family` + key specs).
/// Callers fill computed columns (mass, power, fuel) via the subsystem
/// helpers to avoid a dependency cycle.
pub fn def_families(defs: &HashMap<String, VehicleDef>) -> Vec<FamilyRow> {
    let mut groups: HashMap<String, Vec<&VehicleDef>> = HashMap::new();
    for d in defs.values() {
        groups.entry(d.family.clone()).or_default().push(d);
    }
    let mut out: Vec<FamilyRow> = groups
        .into_iter()
        .map(|(family, members)| {
            let mut ids: Vec<String> = members.iter().map(|m| m.id.clone()).collect();
            ids.sort();
            let mut years: Vec<i32> =
                members.iter().filter_map(|m| m.year).collect();
            years.sort();
            FamilyRow {
                family,
                count: ids.len(),
                models: ids,
                years,
            }
        })
        .collect();
    out.sort_by(|a, b| a.family.cmp(&b.family));
    out
}

#[derive(Debug, Clone)]
pub struct FamilyRow {
    pub family: String,
    pub models: Vec<String>,
    pub count: usize,
    pub years: Vec<i32>,
}

/// Numeric-or-string accessor used across subsystem helpers.
pub fn block_f(def: &VehicleDef, block: &str, key: &str, default: f64) -> f64 {
    def.blocks
        .get(block)
        .map(|m| get_f(m, key, default))
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn quiet_warn() -> (WarnSink, Arc<Mutex<Vec<String>>>) {
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let capture = seen.clone();
        let sink: WarnSink = Arc::new(move |msg: String| {
            capture.lock().expect("warn lock").push(msg);
        });
        (sink, seen)
    }

    fn def_from_xml(xml: &str) -> (VehicleDef, Vec<String>) {
        let (warn, seen) = quiet_warn();
        let doc = roxmltree::Document::parse(xml).expect("test xml parses");
        let (key, raw) =
            parse_raw_vehicle_el(doc.root_element(), "test.xml", "testfam", &warn)
                .expect("test vehicle parses");
        assert_eq!(key, "test_car");
        let merged = merged_raw(&raw, None);
        let parts = PartRegistry::new(warn.clone());
        let def = def_from_merged(&merged, None, &parts, &warn);
        let warnings = seen.lock().expect("warn lock").clone();
        (def, warnings)
    }

    const FULL_META: &str = r#"<vehicle id="test_car" name="Test Car" category="cars" year="2020">
        <description>Meta test.</description>
        <physics mass_kg="1200" top_speed_kmh="180" accel_ms2="6.0" brake_ms2="10.0" drag="0.35" />
        <economy price="18000" version="3" depreciation="25" upkeep_per_km="0.09" tax_class="B" />
        <insurance type="2" insured_value="16000" deductible="500" premium_year="900" />
        <compliance roadworthy="true" emissions="Euro6" seats="5" max_tow_kg="1200" needs_license="B" />
    </vehicle>"#;

    #[test]
    fn parses_all_meta_blocks() {
        let (def, warnings) = def_from_xml(FULL_META);
        assert!(warnings.is_empty(), "unexpected warns: {warnings:?}");
        assert_eq!(def.economy.price, 18_000.0);
        assert_eq!(def.economy.version, 3);
        assert_eq!(def.economy.depreciation, 25.0);
        assert_eq!(def.economy.upkeep_per_km, 0.09);
        assert_eq!(def.economy.tax_class, "B");
        assert_eq!(def.insurance.ins_type, 2);
        assert_eq!(insurance_label(2), "Commercial");
        assert_eq!(def.insurance.insured_value, 16_000.0);
        assert_eq!(def.insurance.deductible, 500.0);
        assert_eq!(def.insurance.premium_year, 900.0);
        assert!(def.compliance.roadworthy);
        assert_eq!(def.compliance.emissions, "Euro6");
        assert_eq!(def.compliance.seats, 5);
        assert_eq!(def.compliance.max_tow_kg, 1200.0);
        assert_eq!(def.compliance.needs_license, "B");
    }

    #[test]
    fn missing_meta_blocks_fall_back_to_defaults() {
        let (def, _) = def_from_xml(
            r#"<vehicle id="test_car" name="T" category="cars"><physics mass_kg="1000" /></vehicle>"#,
        );
        assert_eq!(def.economy.price, 0.0);
        assert_eq!(def.economy.version, 1);
        assert_eq!(def.economy.depreciation, 50.0);
        assert_eq!(def.insurance.ins_type, INSURANCE_DRIVER);
        assert_eq!(def.insurance.insured_value, 0.0);
        assert!(def.compliance.roadworthy);
        assert_eq!(def.compliance.seats, 0);
    }

    #[test]
    fn image_attr_parses_and_inherits_through_extends() {
        let (warn, _) = quiet_warn();
        let base_xml = r#"<vehicle id="base_car" name="Base" category="cars" image="toyota/base_stock.png" />"#;
        let child_xml = r#"<vehicle id="child_car" extends="base_car" name="Child" category="cars" />"#;
        let own_xml = r#"<vehicle id="own_car" extends="base_car" name="Own" category="cars" image="hummer/own.png" />"#;
        let plain_xml = r#"<vehicle id="test_car" name="Plain" category="cars" />"#;
        let parse = |xml: &str, source: &str| {
            let doc = roxmltree::Document::parse(xml).expect("parses");
            parse_raw_vehicle_el(doc.root_element(), source, "fam", &warn).expect("raw")
        };
        let (_, base_raw) = parse(base_xml, "base.xml");
        let (_, child_raw) = parse(child_xml, "child.xml");
        let (_, own_raw) = parse(own_xml, "own.xml");
        let parts = PartRegistry::new(warn.clone());
        // No image stated -> empty string (UI falls back to matching/placeholder).
        let (plain, _) = def_from_xml(plain_xml);
        assert_eq!(plain.image, "");
        // Child without image inherits the base ref; child-stated wins.
        let merged = merged_raw(&child_raw, Some(&base_raw));
        let child = def_from_merged(&merged, Some("base_car".to_string()), &parts, &warn);
        assert_eq!(child.image, "toyota/base_stock.png");
        let merged_own = merged_raw(&own_raw, Some(&base_raw));
        let own = def_from_merged(&merged_own, Some("base_car".to_string()), &parts, &warn);
        assert_eq!(own.image, "hummer/own.png");
    }

    #[test]
    fn articulated_parts_parse_and_inherit_as_a_vehicle_set() {
        let (warn, _) = quiet_warn();
        let parse = |xml: &str| {
            let doc = roxmltree::Document::parse(xml).expect("parses");
            parse_raw_vehicle_el(doc.root_element(), "parts.xml", "tank", &warn).expect("raw")
        };
        let (_, base) = parse(
            r#"<vehicle id="test_car"><articulated_parts>
                <part id="turret" image="turret.png" mount_x="12" mount_y="4"
                      size_x="100" size_y="50" pivot_x="0.7" pivot_y="0.5"
                      control="right_stick" rotation_speed_deg_s="90"
                      muzzle_x="-40" projectile_image="shell.png"
                      projectile_speed="600" projectile_damage="100"
                      fire_interval_s="1.25" />
            </articulated_parts></vehicle>"#,
        );
        let (_, inherited) = parse(r#"<vehicle id="test_car" extends="base_car" />"#);
        let merged = merged_raw(&inherited, Some(&base));
        let registry = PartRegistry::new(warn.clone());
        let def = def_from_merged(&merged, Some("base_car".to_string()), &registry, &warn);
        let turret = def.articulated_parts.first().expect("turret part");
        assert_eq!(turret.id, "turret");
        assert_eq!(turret.image, "turret.png");
        assert_eq!(turret.mount_x, 12.0);
        assert_eq!(turret.mount_y, 4.0);
        assert_eq!(turret.pivot_x, 0.7);
        assert_eq!(turret.control, "right_stick");
        assert_eq!(turret.projectile_image, "shell.png");
        assert_eq!(turret.fire_interval_s, 1.25);
    }

    #[test]
    fn invalid_values_warn_and_clamp() {
        let (def, warnings) = def_from_xml(
            r#"<vehicle id="test_car" name="T" category="cars">
                <economy price="-5" version="0" depreciation="150" />
                <insurance type="9" insured_value="-1" />
                <compliance roadworthy="maybe" max_tow_kg="-10" />
            </vehicle>"#,
        );
        assert_eq!(def.economy.price, 0.0);
        assert_eq!(def.economy.version, 1);
        assert_eq!(def.economy.depreciation, 100.0);
        assert_eq!(def.insurance.ins_type, INSURANCE_DRIVER);
        assert_eq!(def.insurance.insured_value, 0.0);
        assert!(def.compliance.roadworthy);
        assert_eq!(def.compliance.max_tow_kg, 0.0);
        assert!(!warnings.is_empty(), "expected loader warnings");
    }

    #[test]
    fn insurance_labels_cover_all_six_classes() {
        assert_eq!(insurance_label(1), "Driver");
        assert_eq!(insurance_label(2), "Commercial");
        assert_eq!(insurance_label(3), "Industrial");
        assert_eq!(insurance_label(4), "Leisure");
        assert_eq!(insurance_label(5), "Military/Emergency");
        assert_eq!(insurance_label(6), "Agriculture");
        assert_eq!(insurance_label(99), "Unknown");
    }

    #[test]
    fn roadworthy_accepts_common_bool_spellings() {
        for (raw, want) in [
            ("true", true),
            ("false", false),
            ("1", true),
            ("0", false),
            ("yes", true),
            ("no", false),
            ("on", true),
            ("off", false),
        ] {
            let xml = format!(
                r#"<vehicle id="test_car" name="T" category="cars"><compliance roadworthy="{raw}" /></vehicle>"#
            );
            let (def, _) = def_from_xml(&xml);
            assert_eq!(def.compliance.roadworthy, want, "input {raw}");
        }
    }

    #[test]
    fn extends_merges_meta_per_attribute() {
        let (warn, _) = quiet_warn();
        let base_xml = r#"<vehicle id="base_car" name="Base" category="cars">
            <economy price="20000" version="1" depreciation="40" upkeep_per_km="0.1" tax_class="C" />
            <insurance type="1" insured_value="18000" deductible="500" premium_year="800" />
            <compliance roadworthy="true" emissions="Euro5" seats="5" max_tow_kg="1000" needs_license="B" />
        </vehicle>"#;
        let child_xml = r#"<vehicle id="child_car" extends="base_car" name="Child" category="cars">
            <economy price="22000" version="2" />
            <insurance type="2" />
        </vehicle>"#;
        let base_doc = roxmltree::Document::parse(base_xml).expect("base parses");
        let child_doc = roxmltree::Document::parse(child_xml).expect("child parses");
        let (_, base_raw) =
            parse_raw_vehicle_el(base_doc.root_element(), "base.xml", "fam", &warn)
                .expect("base raw");
        let (_, child_raw) =
            parse_raw_vehicle_el(child_doc.root_element(), "child.xml", "fam", &warn)
                .expect("child raw");
        let merged = merged_raw(&child_raw, Some(&base_raw));
        let parts = PartRegistry::new(warn.clone());
        let def = def_from_merged(&merged, Some("base_car".to_string()), &parts, &warn);
        // Child-stated wins; the rest inherits from the base.
        assert_eq!(def.economy.price, 22_000.0);
        assert_eq!(def.economy.version, 2);
        assert_eq!(def.economy.depreciation, 40.0);
        assert_eq!(def.economy.tax_class, "C");
        assert_eq!(def.insurance.ins_type, 2);
        assert_eq!(def.insurance.insured_value, 18_000.0);
        assert!(def.compliance.roadworthy);
        assert_eq!(def.compliance.seats, 5);
    }
}
