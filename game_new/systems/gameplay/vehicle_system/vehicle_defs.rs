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
use super::vehicle_spec::{SpecMap, clamp, get_f, parse_spec_element};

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
    blocks: HashMap<String, SpecMap>,
    cargo: SpecMap,
    damage_weights: SpecMap,
    source: String,
}

fn parse_year(raw: Option<&str>, source: &str, vid: &str, warn: &WarnSink) -> Option<i32> {
    let text = raw.unwrap_or("").trim();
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
    let description = el
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "description")
        .and_then(|n| n.text())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
            let mut damage = b.damage_weights.clone();
            damage.extend(raw.damage_weights.clone());
            let mut cargo = b.cargo.clone();
            cargo.extend(raw.cargo.clone());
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
                blocks,
                cargo,
                damage_weights: damage,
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
        extends_base,
        cargo: m.cargo.clone(),
        damage_weights: m.damage_weights.clone(),
        source: m.source.clone(),
        ..Default::default()
    };
    for block in PART_BLOCKS {
        let inline = m.blocks.get(*block).cloned().unwrap_or_default();
        let (spec, key) = resolve_part_dict(&inline, block, &m.source, &m.id, parts, warn);
        def.blocks.insert(block.to_string(), spec);
        def.part_keys.insert(block.to_string(), key);
    }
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
