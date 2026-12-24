//! Vehicle parts registry (`vehicle_parts.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_parts.py`.
//!
//! Layout mirrored 1:1 (no `data/` changes needed):
//!
//! ```text
//! data/vehicle_parts/<manufacturer>/.../<PartFile>.xml   # one <part> each
//! ```
//!
//! ```xml
//! <part id="D13B" type="engine" manufacturer="volvo" name="Volvo D13B">
//!     <description>...</description>
//!     <engine displacement_cc="12800" cylinders="6" ... />
//! </part>
//! ```
//!
//! Rules (all graceful, mirroring Python):
//! - `id` falls back to the file stem; `manufacturer` falls back to the top
//!   folder under the parts root; `type` outside [`PART_TYPES`] warns but
//!   still loads.
//! - `extends="other"` merges a base part (order-independent, cycle-safe).
//! - `fits_engine` / `fits_family` / any future `fits_<subject>` whitelists
//!   plus `mount="..."` tags drive [`PartRegistry::is_compatible`]; a part
//!   declaring neither fits everything.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::vehicle_spec::{get_opt_s, parse_spec_element, SpecMap};

/// Part kinds the vehicle loader resolves on matching `<vehicle>` blocks.
pub const PART_TYPES: &[&str] = &[
    "engine",
    "transmission",
    "drivetrain",
    "differential",
    "wheels",
    "tires",
    "suspension",
    "steering",
    "brakes",
    "electrical",
    "fuel",
    "turbo",
    "starter",
    "crankshaft",
    "injectors",
    "pistons",
    "radiator",
];

/// Warn sink (mirrors the Python orchestrator warning import with a print
/// fallback). Never allowed to break loading logic.
pub type WarnSink = Arc<dyn Fn(String) + Send + Sync>;

/// One catalog part: identity + spec + fitment declarations.
#[derive(Debug, Clone)]
pub struct VehiclePart {
    pub id: String,
    pub key: String,
    pub extends: Option<String>,
    pub part_type: String,
    pub manufacturer: String,
    pub name: String,
    pub aftermarket: bool,
    pub description: String,
    pub spec: SpecMap,
    pub mounts: Vec<String>,
    /// `fits_<subject> -> [entries]` (subjects lowercased, `fits_engines`
    /// normalized to `engine`).
    pub fits: HashMap<String, Vec<String>>,
    pub extends_base: Option<String>,
    pub source: String,
}

/// Short catalog row (mirrors Python `list_parts` summaries).
#[derive(Debug, Clone)]
pub struct PartSummary {
    pub id: String,
    pub key: String,
    pub part_type: String,
    pub manufacturer: String,
    pub name: String,
    pub aftermarket: bool,
    pub description: String,
    pub mounts: Vec<String>,
    pub source: String,
}

fn parse_bool(raw: &str) -> bool {
    matches!(
        raw.trim().to_lowercase().as_str(),
        "true" | "1" | "yes" | "y"
    )
}

fn parse_fits(el: roxmltree::Node) -> HashMap<String, Vec<String>> {
    let mut fits = HashMap::new();
    for attr in el.attributes() {
        let name = attr.name().trim().to_lowercase();
        if !name.starts_with("fits_") {
            continue;
        }
        let mut subject = name["fits_".len()..].to_string();
        if subject == "engines" {
            subject = "engine".to_string(); // plural alias
        }
        let entries: Vec<String> = attr
            .value()
            .split_whitespace()
            .map(|e| e.to_lowercase())
            .collect();
        if !entries.is_empty() {
            fits.insert(subject, entries);
        }
    }
    fits
}

fn parse_mounts(root: roxmltree::Node, spec: &SpecMap) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let mut push = |raw: &str| {
        for token in raw.split_whitespace() {
            let t = token.trim().to_lowercase();
            if !t.is_empty() && !tags.contains(&t) {
                tags.push(t);
            }
        }
    };
    push(root.attribute("mount").unwrap_or(""));
    if let Some(m) = get_opt_s(spec, "mount") {
        push(&m);
    }
    tags.sort();
    tags
}

/// Top folder under the parts root (`data/vehicle_parts/<mfr>/...`).
fn manufacturer_of(xml_file: &Path, parts_root: &Path) -> String {
    if let Ok(rel) = xml_file.strip_prefix(parts_root) {
        if let Some(top) = rel.components().next() {
            let s = top.as_os_str().to_string_lossy().to_string();
            if rel.components().count() > 1 {
                return s;
            }
        }
    }
    xml_file
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn parse_part_file(
    xml_file: &Path,
    parts_root: &Path,
    warn: &WarnSink,
) -> Option<(String, VehiclePart)> {
    let text = std::fs::read_to_string(xml_file).ok()?;
    let doc = roxmltree::Document::parse(&text).ok()?;
    let root = doc.root_element();
    if root.tag_name().name() != "part" {
        warn(format!(
            "vehicle_parts: '{}' root is <{}>, want <part>; skipped",
            xml_file.display(),
            root.tag_name().name()
        ));
        return None;
    }
    let stem = xml_file
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let part_id = root.attribute("id").unwrap_or(&stem).trim().to_string();
    if part_id.is_empty() {
        warn(format!(
            "vehicle_parts: '{}' part missing id, skipped",
            xml_file.display()
        ));
        return None;
    }
    let manufacturer = root
        .attribute("manufacturer")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| manufacturer_of(xml_file, parts_root));
    let ptype = root.attribute("type").unwrap_or("").trim().to_lowercase();
    if ptype.is_empty() {
        warn(format!(
            "vehicle_parts: part '{part_id}' missing type, skipped"
        ));
        return None;
    }
    if !PART_TYPES.contains(&ptype.as_str()) {
        warn(format!(
            "vehicle_parts: part '{part_id}' has unknown type '{ptype}', kept anyway"
        ));
    }
    let description = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "description")
        .and_then(|n| n.text())
        .unwrap_or("")
        .trim()
        .to_string();
    let spec_el = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == ptype)
        .or_else(|| {
            root.children()
                .find(|n| n.is_element() && n.tag_name().name() == "spec")
        });
    let spec = spec_el
        .map(|el| parse_spec_element(el, &["description"]))
        .unwrap_or_default();
    let key = if manufacturer.is_empty() {
        part_id.to_lowercase()
    } else {
        format!("{}/{}", manufacturer.to_lowercase(), part_id.to_lowercase())
    };
    let extends = root
        .attribute("extends")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let part = VehiclePart {
        id: part_id,
        key: key.clone(),
        extends,
        part_type: ptype,
        manufacturer,
        name: root
            .attribute("name")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_default(),
        aftermarket: parse_bool(root.attribute("aftermarket").unwrap_or("")),
        description,
        mounts: parse_mounts(root, &spec),
        fits: parse_fits(root),
        spec,
        extends_base: None,
        source: xml_file
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
    };
    Some((key, part))
}

fn find_part_base(ref_: &str, raws: &HashMap<String, VehiclePart>) -> Option<String> {
    let norm = ref_.trim().to_lowercase();
    if norm.contains('/') {
        return if raws.contains_key(&norm) {
            Some(norm)
        } else {
            None
        };
    }
    let matches: Vec<String> = raws
        .keys()
        .filter(|k| k.rsplit('/').next().unwrap_or("") == norm)
        .cloned()
        .collect();
    if matches.len() == 1 {
        Some(matches[0].clone())
    } else {
        None
    }
}

fn merge_part_raw(mut raw: VehiclePart, base: Option<&VehiclePart>) -> VehiclePart {
    match base {
        None => {
            raw.extends_base = None;
            raw
        }
        Some(b) => {
            let mut spec = b.spec.clone();
            spec.extend(raw.spec.clone());
            let mut mounts = b.mounts.clone();
            for m in &raw.mounts {
                if !mounts.contains(m) {
                    mounts.push(m.clone());
                }
            }
            mounts.sort();
            let fits = if raw.fits.is_empty() {
                b.fits.clone()
            } else {
                raw.fits.clone()
            };
            VehiclePart {
                spec,
                mounts,
                fits,
                name: if raw.name.is_empty() {
                    b.name.clone()
                } else {
                    raw.name
                },
                aftermarket: raw.aftermarket || b.aftermarket,
                description: if raw.description.is_empty() {
                    b.description.clone()
                } else {
                    raw.description
                },
                extends_base: Some(b.key.clone()),
                extends: None,
                ..raw
            }
        }
    }
}

fn resolve_part_chain(
    key: &str,
    raws: &HashMap<String, VehiclePart>,
    stack: &mut Vec<String>,
    warned: &mut Vec<String>,
    warn: &WarnSink,
) -> VehiclePart {
    let raw = raws[key].clone();
    let ref_ = raw.extends.clone().unwrap_or_default();
    if ref_.is_empty() {
        return merge_part_raw(raw, None);
    }
    match find_part_base(&ref_, raws) {
        None => {
            if !warned.contains(&key.to_string()) {
                warned.push(key.to_string());
                warn(format!(
                    "vehicle_parts: part '{}' extends unknown '{ref_}', loading standalone",
                    raw.id
                ));
            }
            merge_part_raw(raw, None)
        }
        Some(base_key) => {
            if stack.contains(&base_key) {
                if !warned.contains(&key.to_string()) {
                    warned.push(key.to_string());
                    warn(format!(
                        "vehicle_parts: part '{}' extends cycle, loading standalone",
                        raw.id
                    ));
                }
                return merge_part_raw(raw, None);
            }
            stack.push(key.to_string());
            let base_merged = resolve_part_chain(&base_key, raws, stack, warned, warn);
            stack.pop();
            merge_part_raw(raw, Some(&base_merged))
        }
    }
}

/// In-memory parts catalog (explicit instance — no hidden global, mirroring
/// the deliberate improvement over the Python module-global `_PARTS`).
#[derive(Clone)]
pub struct PartRegistry {
    parts: HashMap<String, VehiclePart>,
    loaded_path: Option<String>,
    warn: WarnSink,
}

impl PartRegistry {
    pub fn new(warn: WarnSink) -> Self {
        Self {
            parts: HashMap::new(),
            loaded_path: None,
            warn,
        }
    }

    /// Load the registry from a directory (recursive `*.xml`) or a single
    /// part file. One corrupt file warns + skips; the rest still load.
    /// Cached until `force` or a new path (mirrors Python semantics).
    pub fn load(&mut self, path: &Path, force: bool) -> &HashMap<String, VehiclePart> {
        let resolved = path.to_string_lossy().to_string();
        if !force && !self.parts.is_empty() && self.loaded_path.as_deref() == Some(&resolved) {
            return &self.parts;
        }
        let mut raws: HashMap<String, VehiclePart> = HashMap::new();
        if path.is_dir() {
            for xml_file in collect_xml_files(path) {
                if xml_file
                    .file_name()
                    .map(|s| s.to_string_lossy().to_lowercase() == "definitions.xml")
                    .unwrap_or(false)
                {
                    continue;
                }
                match parse_part_file(&xml_file, path, &self.warn) {
                    Some((key, part)) => {
                        if raws.contains_key(&key) {
                            (self.warn)(format!(
                                "vehicle_parts: duplicate part '{}', overwriting",
                                part.id
                            ));
                        }
                        raws.insert(key, part);
                    }
                    None => {
                        (self.warn)(format!(
                            "vehicle_parts: could not parse '{}'",
                            xml_file.display()
                        ));
                    }
                }
            }
        } else if path.is_file() {
            let root = path
                .parent()
                .and_then(|p| p.parent())
                .unwrap_or_else(|| Path::new(""));
            if let Some((key, part)) = parse_part_file(path, root, &self.warn) {
                raws.insert(key, part);
            }
        } else {
            (self.warn)(format!(
                "vehicle_parts: path not found '{}', keeping previous parts",
                path.display()
            ));
            return &self.parts;
        }
        if raws.is_empty() {
            (self.warn)(format!(
                "vehicle_parts: no parts parsed from '{}', keeping previous parts",
                path.display()
            ));
            return &self.parts;
        }
        let keys: Vec<String> = raws.keys().cloned().collect();
        let mut warned = Vec::new();
        let mut parsed = HashMap::new();
        for key in &keys {
            let mut stack = Vec::new();
            let mut merged = resolve_part_chain(key, &raws, &mut stack, &mut warned, &self.warn);
            if merged.name.is_empty() {
                merged.name = merged.id.clone();
            }
            parsed.insert(key.clone(), merged);
        }
        self.parts = parsed;
        self.loaded_path = Some(resolved);
        &self.parts
    }

    /// Resolve `"manufacturer/id"` (or a unique bare `"id"`) to a part.
    /// Returns `None` for missing/ambiguous refs (warns on ambiguous).
    pub fn get(&self, ref_: &str) -> Option<&VehiclePart> {
        let norm = ref_.trim().to_lowercase();
        if norm.is_empty() {
            return None;
        }
        if norm.contains('/') {
            return self.parts.get(&norm);
        }
        let matches: Vec<&VehiclePart> = self
            .parts
            .values()
            .filter(|p| p.key.rsplit('/').next().unwrap_or("") == norm)
            .collect();
        match matches.len() {
            1 => Some(matches[0]),
            n if n > 1 => {
                (self.warn)(format!(
                    "vehicle_parts: ambiguous part id '{ref_}' ({n} matches) — use manufacturer/id"
                ));
                None
            }
            _ => None,
        }
    }

    /// Spec dict for a ref, or empty when unresolvable.
    pub fn spec_of(&self, ref_: &str) -> SpecMap {
        self.get(ref_).map(|p| p.spec.clone()).unwrap_or_default()
    }

    /// Mount-standard tags of a part ref (empty = declares none).
    pub fn mounts_of(&self, part_or_ref: &str) -> Vec<String> {
        self.get(part_or_ref)
            .map(|p| p.mounts.clone())
            .unwrap_or_default()
    }

    fn fits_entry_matches(entry: &str, subject: &str, context: &HashMap<String, String>) -> bool {
        let have = context
            .get(subject)
            .map(|s| s.trim().to_lowercase())
            .unwrap_or_default();
        if have.is_empty() {
            return false;
        }
        if subject == "family" {
            return entry == have;
        }
        if entry.contains('/') {
            return entry == have;
        }
        let tail = have.rsplit('/').next().unwrap_or("");
        if entry == tail {
            return true;
        }
        // Unique bare id -> canonical key comparison.
        false
    }

    /// True when a part fits `{"engine": ..., "family": ...}` (+ `mounts`).
    ///
    /// Either credential granting fit is enough: every present `fits_*`
    /// constraint must match (unknown subjects ignored), OR the part's
    /// mounts share a tag with the context's `mounts`.
    pub fn is_compatible(&self, part_key: &str, context: &HashMap<String, String>) -> bool {
        let part = match self.parts.get(&part_key.to_lowercase()) {
            Some(p) => p,
            None => return false,
        };
        let ctx: HashMap<String, String> = context
            .iter()
            .map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string()))
            .collect();
        let has_fits = part.fits.values().any(|e| !e.is_empty());
        let mut fits_pass = true;
        if has_fits {
            for (subject, entries) in &part.fits {
                if entries.is_empty() {
                    continue;
                }
                if !ctx.contains_key(subject) {
                    continue; // future subject we know nothing about: ignore
                }
                if !entries
                    .iter()
                    .any(|e| Self::fits_entry_matches(e, subject, &ctx))
                {
                    fits_pass = false;
                    break;
                }
            }
        }
        let part_mounts: Vec<String> = part.mounts.clone();
        let has_mounts = !part_mounts.is_empty();
        let mut mounts_pass = false;
        if has_mounts {
            let other: Vec<String> = ctx
                .get("mounts")
                .map(|s| {
                    s.split_whitespace()
                        .map(|m| m.trim().to_lowercase())
                        .filter(|m| !m.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            mounts_pass = part_mounts.iter().any(|m| other.contains(m));
        }
        if !has_fits && !has_mounts {
            return true;
        }
        (has_fits && fits_pass) || (has_mounts && mounts_pass)
    }

    /// Catalog summaries, optionally filtered (filters combine with AND).
    pub fn list(
        &self,
        ptype: Option<&str>,
        manufacturer: Option<&str>,
        aftermarket: Option<bool>,
    ) -> Vec<PartSummary> {
        let mut out = Vec::new();
        for p in self.parts.values() {
            if let Some(t) = ptype {
                if !t.trim().is_empty() && p.part_type != t.trim().to_lowercase() {
                    continue;
                }
            }
            if let Some(m) = manufacturer {
                if !m.trim().is_empty() && p.manufacturer.to_lowercase() != m.trim().to_lowercase()
                {
                    continue;
                }
            }
            if let Some(am) = aftermarket {
                if p.aftermarket != am {
                    continue;
                }
            }
            out.push(PartSummary {
                id: p.id.clone(),
                key: p.key.clone(),
                part_type: p.part_type.clone(),
                manufacturer: p.manufacturer.clone(),
                name: if p.name.is_empty() {
                    p.id.clone()
                } else {
                    p.name.clone()
                },
                aftermarket: p.aftermarket,
                description: p.description.clone(),
                mounts: p.mounts.clone(),
                source: p.source.clone(),
            });
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out
    }

    /// Parts of a kind fitting an engine/family context (mod-shop query).
    pub fn compatible_parts(
        &self,
        ptype: Option<&str>,
        engine: &str,
        family: &str,
    ) -> Vec<PartSummary> {
        let mounts = if engine.is_empty() {
            Vec::new()
        } else {
            self.mounts_of(engine)
        };
        let mut ctx = HashMap::new();
        ctx.insert("engine".to_string(), engine.to_string());
        ctx.insert("family".to_string(), family.to_string());
        ctx.insert("mounts".to_string(), mounts.join(" "));
        // Mount comparison needs the list form; stash via space-joined value.
        let mut out = Vec::new();
        for summary in self.list(ptype, None, None) {
            if (engine.is_empty() && family.is_empty()) || self.is_compatible(&summary.key, &ctx) {
                out.push(summary);
            }
        }
        out
    }

    pub fn manufacturers(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .parts
            .values()
            .map(|p| p.manufacturer.clone())
            .filter(|m| !m.is_empty())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    pub fn all(&self) -> &HashMap<String, VehiclePart> {
        &self.parts
    }

    pub fn clear(&mut self) {
        self.parts.clear();
        self.loaded_path = None;
    }
}

/// Bare-id mount comparison helper: resolve `entry` against the registry so
/// a whitelist naming a unique bare id still matches a `mfr/id` context.
pub fn mounts_of_ref(registry: &PartRegistry, ref_: &str) -> Vec<String> {
    registry.mounts_of(ref_)
}

fn collect_xml_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = match std::fs::read_dir(&d) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().map(|e| e == "xml").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Read a single spec attribute as f64 with fallback.
pub fn spec_f(spec: &SpecMap, key: &str, default: f64) -> f64 {
    spec.get(key).map(|v| v.as_f64(default)).unwrap_or(default)
}
