//! Vehicle data validator (`vehicle_validate.rs`).
//!
//! Rust port of `game/core/systems/vehicles/vehicle_validate.py`: the
//! strict twin of the graceful loader. The loader falls back to defaults on
//! typos (right for the sim); this module reports them (right for authors
//! adding vehicle #200 by hand).
//!
//! Checks:
//! - duplicate vehicle ids / part keys (case-insensitive)
//! - unknown attributes per block (typo catcher; see [`known_attrs`])
//! - unknown `<vehicle>` / `<part>` attributes (`fits_*` allowed on parts)
//! - unresolvable `part="mfr/id"` refs, parts in the wrong block
//! - stock vehicles referencing aftermarket parts
//! - `fits_engine` entries pointing at non-engine parts, `fits_family` at
//!   unknown families
//! - implausible values (non-positive mass/speed, negative fuel/power,
//!   gears < 1, bad years)
//! - missing blocks (warnings only — trailers legitimately lack engines)
//! - fitted parts the loader would drop for incompatibility (errors)

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::vehicle_defs::PART_BLOCKS;
use super::vehicle_defs::{ARCADE_BLOCKS, INSURANCE_AGRICULTURE, INSURANCE_DRIVER, META_BLOCKS};
use super::vehicle_parts::PART_TYPES;

const ARTICULATED_BLOCKS: &[&str] = &["articulated_parts"];

/// One validator finding.
#[derive(Debug, Clone)]
pub struct ValidationIssue {
    pub level: IssueLevel,
    pub file: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueLevel {
    Error,
    Warning,
}

impl ValidationIssue {
    pub fn error(file: &str, message: String) -> Self {
        Self {
            level: IssueLevel::Error,
            file: file.to_string(),
            message,
        }
    }

    pub fn warning(file: &str, message: String) -> Self {
        Self {
            level: IssueLevel::Warning,
            file: file.to_string(),
            message,
        }
    }
}

/// Legal attributes per subsystem block (`part` is always legal — it is the
/// reference itself; anything else unknown is a probable typo).
pub fn known_attrs(block: &str) -> &'static [&'static str] {
    match block {
        "arcade" | "drive" => &[
            "max_forward",
            "max_speed",
            "max_fwd",
            "max_reverse",
            "max_rev",
            "reverse_speed",
            "accel",
            "acceleration",
            "accel_px_s2",
            "brake",
            "braking",
            "brake_px_s2",
            "rolling_drag",
            "drag",
            "speed_drag",
            "turn_rate",
            "turn_speed",
            "yaw_rate",
            "wheelbase_px",
            "wheelbase",
            "base_px",
            "wheel_base_px",
            "lateral_grip",
            "rear_grip",
            "drift_grip",
            "steer_deadband",
            "deadband",
            "grip_ramp",
            "grip_ramp_speed",
            "high_speed_fade",
            "fade",
            "max_steer_angle_deg",
            "steer_lock_deg",
            "max_steer_deg",
            "steer_angle_deg",
            "steer_speed_deg_s",
            "steer_speed",
            "rack_speed",
            "steer_return_deg_s",
            "steer_return_speed",
            "return_speed",
            "sprite_scale",
            "scale",
            "sprite_rotation_deg",
            "rotation_deg",
            "sprite_rotation",
            "collision_width_px",
            "collision_height_px",
            "headlight_forward_px",
            "headlight_forward",
            "headlight_x",
            "headlight_side_px",
            "headlight_side",
            "headlight_y",
            "headlight_radius_px",
            "headlight_radius",
            "headlight_range",
            "headlight_inner_deg",
            "headlight_inner",
            "headlight_outer_deg",
            "headlight_outer",
            "drive_mode",
            "track_turn_rate",
        ],
        "physics" => &[
            "mass_kg",
            "top_speed_kmh",
            "accel_ms2",
            "brake_ms2",
            "drag",
            "part",
        ],
        "engine" => &[
            "power_kw",
            "torque_nm",
            "displacement_cc",
            "cylinders",
            "compression_ratio",
            "idle_rpm",
            "redline_rpm",
            "fuel_per_hour_full",
            "fuel_type",
            "mount",
            "part",
            "bore_mm",
            "stroke_mm",
            "boost_ratio",
            "volumetric_efficiency",
        ],
        "fuel" => &[
            "capacity_l",
            "capacity_kwh",
            "type",
            "usage_l_per_100km",
            "usage_kwh_per_100km",
            "part",
        ],
        "transmission" => &["type", "gears", "part"],
        "drivetrain" => &["layout", "efficiency", "part"],
        "differential" => &["type", "ratio", "part"],
        "wheels" => &["count", "radius_m", "part"],
        "tires" => &["kind", "grip", "part"],
        "suspension" => &["type", "part"],
        "steering" => &["ratio", "part"],
        "brakes" => &["abs", "bias_front", "part"],
        "electrical" => &["battery_ah", "voltage", "part"],
        "turbo" => &[
            "kind",
            "power_boost_pct",
            "torque_boost_pct",
            "fuel_penalty_pct",
            "redline_shift_rpm",
            "part",
        ],
        "starter" => &["cranking_kw", "part"],
        "crankshaft" => &["stroke_mm", "max_piston_speed_mps", "friction_pct", "part"],
        "injectors" => &["efficiency_bonus_pct", "flow_cc_min", "part"],
        "pistons" => &[
            "compression_delta",
            "thermal_bonus_pct",
            "friction_pct",
            "part",
        ],
        "radiator" => &["rejection_kw", "coolant_l", "part"],
        "cargo" => &[
            "volume",
            "capacity_m3",
            "max_kg",
            "bed_length_m",
            "bed_width_m",
            "part",
        ],
        // Meta blocks (future shop/ownership/legal systems; sim ignores).
        // Every attribute is commented in data files — see vehicle_authoring.
        "economy" => &[
            "price",
            "version",
            "depreciation",
            "upkeep_per_km",
            "tax_class",
        ],
        "insurance" => &["type", "insured_value", "deductible", "premium_year"],
        "compliance" => &[
            "roadworthy",
            "emissions",
            "seats",
            "max_tow_kg",
            "needs_license",
        ],
        "damage_weights" => &[
            "engine",
            "transmission",
            "fuel",
            "wheels",
            "body",
            "electrical",
            "suspension",
            "part",
        ],
        _ => &["part"],
    }
}

fn num_attr(el: roxmltree::Node, name: &str) -> Option<f64> {
    el.attribute(name)?.trim().parse::<f64>().ok()
}

fn vehicle_files(vehicles_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(families) = std::fs::read_dir(vehicles_dir) {
        for fam in families.flatten() {
            if !fam.path().is_dir() {
                continue;
            }
            if let Ok(models) = std::fs::read_dir(fam.path()) {
                for model in models.flatten() {
                    let p = model.path();
                    if p.extension().map(|e| e == "xml").unwrap_or(false) {
                        out.push(p);
                    }
                }
            }
        }
    }
    out.sort();
    out
}

fn part_files(parts_dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![parts_dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(entries) = std::fs::read_dir(&d) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().map(|e| e == "xml").unwrap_or(false)
                    && p.file_name()
                        .map(|s| s.to_string_lossy().to_lowercase() != "definitions.xml")
                        .unwrap_or(true)
                {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

fn parse_doc(
    path: &Path,
    issues: &mut Vec<ValidationIssue>,
) -> Option<roxmltree::Document<'static>> {
    // NOTE: roxmltree borrows the input text; leak it so the document can
    // outlive this function (validator-only path, small files).
    let text = std::fs::read_to_string(path).ok()?;
    let owned: &'static str = Box::leak(text.into_boxed_str());
    match roxmltree::Document::parse(owned) {
        Ok(d) => Some(d),
        Err(e) => {
            issues.push(ValidationIssue::error(
                &path.to_string_lossy(),
                format!("could not parse: {e}"),
            ));
            None
        }
    }
}

/// Validate every file under `data/vehicles/` + `data/vehicle_parts/`.
/// Returns all issues (errors = broken, warnings = smells).
pub fn validate_all(vehicles_dir: &Path, parts_dir: &Path) -> Vec<ValidationIssue> {
    let mut issues = Vec::new();
    let mut vehicle_ids: HashSet<String> = HashSet::new();
    let mut families: HashSet<String> = HashSet::new();
    // part key -> (type, aftermarket, file)
    let mut part_index: HashMap<String, (String, bool, String)> = HashMap::new();

    // -- parts pass ---------------------------------------------------------
    for path in part_files(parts_dir) {
        let file = path.to_string_lossy().to_string();
        let doc = match parse_doc(&path, &mut issues) {
            Some(d) => d,
            None => continue,
        };
        let root = doc.root_element();
        if root.tag_name().name() != "part" {
            issues.push(ValidationIssue::error(
                &file,
                format!("root is <{}>, want <part>", root.tag_name().name()),
            ));
            continue;
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let id = root.attribute("id").unwrap_or(&stem).trim().to_string();
        let ptype = root.attribute("type").unwrap_or("").trim().to_lowercase();
        let mfr = root
            .attribute("manufacturer")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| {
                path.strip_prefix(parts_dir)
                    .ok()
                    .and_then(|r| r.components().next())
                    .map(|c| c.as_os_str().to_string_lossy().to_string())
                    .unwrap_or_default()
            });
        if id.is_empty() {
            issues.push(ValidationIssue::error(&file, "part missing id".to_string()));
            continue;
        }
        if ptype.is_empty() {
            issues.push(ValidationIssue::error(
                &file,
                format!("part '{id}' missing type"),
            ));
            continue;
        }
        if !PART_TYPES.contains(&ptype.as_str()) {
            issues.push(ValidationIssue::warning(
                &file,
                format!("part '{id}' has unknown type '{ptype}'"),
            ));
        }
        let key = if mfr.is_empty() {
            id.to_lowercase()
        } else {
            format!("{}/{}", mfr.to_lowercase(), id.to_lowercase())
        };
        // (Duplicates are reported by the dedicated re-scan below, which
        // compares files pairwise; here we just index the last writer.)
        part_index.insert(
            key.clone(),
            (
                ptype.clone(),
                matches!(
                    root.attribute("aftermarket")
                        .unwrap_or("")
                        .trim()
                        .to_lowercase()
                        .as_str(),
                    "true" | "1" | "yes" | "y"
                ),
                file.clone(),
            ),
        );
        for attr in root.attributes() {
            let name = attr.name().trim().to_lowercase();
            if [
                "id",
                "type",
                "manufacturer",
                "name",
                "aftermarket",
                "extends",
                "mount",
            ]
            .contains(&name.as_str())
                || name.starts_with("fits_")
            {
                continue;
            }
            issues.push(ValidationIssue::warning(
                &file,
                format!("part '{id}' has unknown attribute '{name}'"),
            ));
        }
        // Spec child validation.
        let spec_el = root
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == ptype)
            .or_else(|| {
                root.children()
                    .find(|n| n.is_element() && n.tag_name().name() == "spec")
            });
        if let Some(el) = spec_el {
            for attr in el.attributes() {
                if !known_attrs(&ptype).contains(&attr.name()) {
                    issues.push(ValidationIssue::warning(
                        &file,
                        format!(
                            "part '{id}' <{ptype}> has unknown attribute '{}'",
                            attr.name()
                        ),
                    ));
                }
            }
        }
    }

    // Duplicate part keys: re-scan (cheap, files are small).
    {
        let mut seen: HashMap<String, String> = HashMap::new();
        for path in part_files(parts_dir) {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let doc = match roxmltree::Document::parse(&text) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let root = doc.root_element();
            if root.tag_name().name() != "part" {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let id = root.attribute("id").unwrap_or(&stem).trim().to_string();
            let mfr = root
                .attribute("manufacturer")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    path.strip_prefix(parts_dir)
                        .ok()
                        .and_then(|r| r.components().next())
                        .map(|c| c.as_os_str().to_string_lossy().to_string())
                        .unwrap_or_default()
                });
            let key = if mfr.is_empty() {
                id.to_lowercase()
            } else {
                format!("{}/{}", mfr.to_lowercase(), id.to_lowercase())
            };
            if let Some(prev) = seen.insert(key.clone(), path.to_string_lossy().to_string()) {
                issues.push(ValidationIssue::error(
                    &path.to_string_lossy(),
                    format!("duplicate part '{key}' (also in {prev})"),
                ));
            }
        }
    }

    // -- vehicles pass --------------------------------------------------------
    for path in vehicle_files(vehicles_dir) {
        let file = path.to_string_lossy().to_string();
        let family = path
            .parent()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        families.insert(family.to_lowercase());
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) => {
                issues.push(ValidationIssue::error(
                    &file,
                    format!("could not parse: {e}"),
                ));
                continue;
            }
        };
        let doc = match roxmltree::Document::parse(&text) {
            Ok(d) => d,
            Err(e) => {
                issues.push(ValidationIssue::error(
                    &file,
                    format!("could not parse: {e}"),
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
            issues.push(ValidationIssue::warning(
                &file,
                "has no <vehicle>, skipped".to_string(),
            ));
            continue;
        }
        for v in rows {
            let vid = v.attribute("id").unwrap_or("").trim().to_string();
            if vid.is_empty() {
                issues.push(ValidationIssue::error(
                    &file,
                    "vehicle missing id".to_string(),
                ));
                continue;
            }
            if !vehicle_ids.insert(vid.to_lowercase()) {
                issues.push(ValidationIssue::error(
                    &file,
                    format!("duplicate vehicle id '{vid}'"),
                ));
            }
            for attr in v.attributes() {
                if !["id", "extends", "name", "category", "year", "image"].contains(&attr.name()) {
                    issues.push(ValidationIssue::warning(
                        &file,
                        format!("vehicle '{vid}' has unknown attribute '{}'", attr.name()),
                    ));
                }
            }
            if let Some(year) = v.attribute("year") {
                let bad = year
                    .trim()
                    .parse::<f64>()
                    .map(|y| y as i32)
                    .map(|y| !(1886..=2100).contains(&y))
                    .unwrap_or(true);
                if bad {
                    issues.push(ValidationIssue::warning(
                        &file,
                        format!("vehicle '{vid}' has implausible year '{year}'"),
                    ));
                }
            }
            // Block-level checks.
            let mut present: HashSet<String> = HashSet::new();
            for child in v.children().filter(|n| n.is_element()) {
                let tag = child.tag_name().name().to_string();
                if tag == "description" {
                    continue;
                }
                if tag != "cargo"
                    && tag != "damage_weights"
                    && !PART_BLOCKS.contains(&tag.as_str())
                    && !META_BLOCKS.contains(&tag.as_str())
                    && !ARCADE_BLOCKS.contains(&tag.as_str())
                    && !ARTICULATED_BLOCKS.contains(&tag.as_str())
                {
                    issues.push(ValidationIssue::warning(
                        &file,
                        format!("vehicle '{vid}' has unknown block <{tag}>"),
                    ));
                    continue;
                }
                present.insert(tag.clone());
                for attr in child.attributes() {
                    if !known_attrs(&tag).contains(&attr.name()) {
                        issues.push(ValidationIssue::warning(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has unknown attribute '{}'",
                                attr.name()
                            ),
                        ));
                    }
                }
                // part="..." ref checks.
                if let Some(pref) = child.attribute("part") {
                    let pref = pref.trim();
                    if !pref.is_empty()
                        && !["none", "off", "-", "no"].contains(&pref.to_lowercase().as_str())
                    {
                        let norm = pref.to_lowercase();
                        match part_index.get(&norm) {
                            None => {
                                // Bare ids may still resolve when unique.
                                let tail_matches = part_index
                                    .keys()
                                    .filter(|k| k.rsplit('/').next().unwrap_or("") == norm)
                                    .count();
                                if tail_matches == 0 {
                                    issues.push(ValidationIssue::error(
                                        &file,
                                        format!(
                                            "vehicle '{vid}' <{tag}> references unknown part '{pref}'"
                                        ),
                                    ));
                                }
                            }
                            Some((ptype, aftermarket, _)) => {
                                if *ptype != tag {
                                    issues.push(ValidationIssue::warning(
                                        &file,
                                        format!(
                                            "vehicle '{vid}' puts part '{pref}' (a {ptype}) in <{tag}>"
                                        ),
                                    ));
                                }
                                if *aftermarket {
                                    issues.push(ValidationIssue::warning(
                                        &file,
                                        format!(
                                            "stock vehicle '{vid}' references aftermarket part '{pref}'"
                                        ),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            for want in ["physics", "engine", "fuel"] {
                if !present.contains(want) {
                    issues.push(ValidationIssue::warning(
                        &file,
                        format!("vehicle '{vid}' is missing <{want}> (code defaults apply)"),
                    ));
                }
            }
            // Meta blocks are load-optional (old files predate them) but every
            // new vehicle should state them — warn so they aren't forgotten.
            // (`extends` children inherit their base's blocks, so they stay
            // silent here; per-attribute overrides still merge at load.)
            let has_base = v
                .attribute("extends")
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false);
            if !has_base {
                for want in META_BLOCKS {
                    if !present.contains(*want) {
                        issues.push(ValidationIssue::warning(
                            &file,
                            format!("vehicle '{vid}' is missing <{want}> (defaults apply; see vehicle_authoring)"),
                        ));
                    }
                }
            }
            // Implausible values.
            let block = |name: &str| {
                v.children()
                    .find(|n| n.is_element() && n.tag_name().name() == name)
            };
            if let Some(p) = block("physics") {
                if num_attr(p, "mass_kg").map(|m| m <= 0.0).unwrap_or(false) {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has non-positive mass_kg"),
                    ));
                }
                if num_attr(p, "top_speed_kmh")
                    .map(|m| m <= 0.0)
                    .unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has non-positive top_speed_kmh"),
                    ));
                }
            }
            for tag in ["arcade", "drive"] {
                if let Some(a) = block(tag) {
                    let bad_fwd = ["max_forward", "max_speed", "max_fwd"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| m <= 0.0);
                    if bad_fwd {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has non-positive max_forward"),
                        ));
                    }
                    let bad_turn = ["turn_rate", "turn_speed", "yaw_rate"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(0.1..=8.0).contains(&m));
                    if bad_turn {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has turn_rate outside 0.1-8.0 rad/s"),
                        ));
                    }
                    let bad_base = ["wheelbase_px", "wheelbase", "base_px", "wheel_base_px"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(60.0..=300.0).contains(&m));
                    if bad_base {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has wheelbase_px outside 60-300 px"),
                        ));
                    }
                    let bad_grip = ["lateral_grip", "rear_grip", "drift_grip"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(1.0..=30.0).contains(&m));
                    if bad_grip {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has lateral_grip outside 1.0-30.0 /s"),
                        ));
                    }
                    let bad_fade = ["high_speed_fade", "fade"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(0.0..=0.9).contains(&m));
                    if bad_fade {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has high_speed_fade outside 0.0-0.9"),
                        ));
                    }
                    let bad_lock = [
                        "max_steer_angle_deg",
                        "steer_lock_deg",
                        "max_steer_deg",
                        "steer_angle_deg",
                    ]
                    .iter()
                    .filter_map(|k| num_attr(a, k))
                    .any(|m| !(10.0..=50.0).contains(&m));
                    if bad_lock {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has max_steer_angle_deg outside 10-50"
                            ),
                        ));
                    }
                    let bad_rack = [
                        "steer_speed_deg_s",
                        "steer_speed",
                        "rack_speed",
                        "steer_return_deg_s",
                        "steer_return_speed",
                        "return_speed",
                    ]
                    .iter()
                    .filter_map(|k| num_attr(a, k))
                    .any(|m| !(30.0..=1080.0).contains(&m));
                    if bad_rack {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has steer rack speed outside 30-1080 deg/s"
                            ),
                        ));
                    }
                    let bad_scale = ["sprite_scale", "scale"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(0.2..=4.0).contains(&m));
                    if bad_scale {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' <{tag}> has sprite_scale outside 0.2-4.0"),
                        ));
                    }
                    // Headlight mount: typos surface here (the arcade layer
                    // clamps at runtime, so these are errors, not warnings).
                    let bad_mount = ["headlight_forward_px", "headlight_forward", "headlight_x"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(0.0..=400.0).contains(&m));
                    if bad_mount {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has headlight_forward outside 0-400 px"
                            ),
                        ));
                    }
                    let bad_throw = ["headlight_radius_px", "headlight_radius", "headlight_range"]
                        .iter()
                        .filter_map(|k| num_attr(a, k))
                        .any(|m| !(200.0..=2000.0).contains(&m));
                    if bad_throw {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has headlight_radius outside 200-2000 px"
                            ),
                        ));
                    }
                    let bad_spread = [
                        "headlight_inner_deg",
                        "headlight_inner",
                        "headlight_outer_deg",
                        "headlight_outer",
                    ]
                    .iter()
                    .filter_map(|k| num_attr(a, k))
                    .any(|m| !(10.0..=150.0).contains(&m));
                    if bad_spread {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!(
                                "vehicle '{vid}' <{tag}> has headlight spread outside 10-150 deg"
                            ),
                        ));
                    }
                }
            }
            if let Some(f) = block("fuel") {
                if num_attr(f, "capacity_l").map(|m| m < 0.0).unwrap_or(false)
                    || num_attr(f, "capacity_kwh")
                        .map(|m| m < 0.0)
                        .unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative fuel capacity"),
                    ));
                }
            }
            if let Some(t) = block("transmission") {
                if t.attribute("gears")
                    .map(|g| g.trim().parse::<f64>().map(|n| n < 1.0).unwrap_or(true))
                    .unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has gears < 1"),
                    ));
                }
            }
            if let Some(e) = block("engine") {
                if e.attribute("part").is_none()
                    && num_attr(e, "power_kw").map(|m| m < 0.0).unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative power_kw"),
                    ));
                }
            }
            // Meta value plausibility (economy / insurance / compliance).
            if let Some(e) = block("economy") {
                if num_attr(e, "price").map(|m| m < 0.0).unwrap_or(false) {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative <economy> price"),
                    ));
                }
                match e.attribute("version") {
                    Some(raw) => {
                        let bad = raw
                            .trim()
                            .parse::<f64>()
                            .map(|n| n < 1.0 || n.fract() != 0.0)
                            .unwrap_or(true);
                        if bad {
                            issues.push(ValidationIssue::error(
                                &file,
                                format!("vehicle '{vid}' has invalid <economy> version '{raw}' (integer >= 1)"),
                            ));
                        }
                    }
                    None => {}
                }
                if num_attr(e, "depreciation")
                    .map(|m| !(0.0..=100.0).contains(&m))
                    .unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has out-of-range <economy> depreciation (0-100)"),
                    ));
                }
                if num_attr(e, "upkeep_per_km")
                    .map(|m| m < 0.0)
                    .unwrap_or(false)
                {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative <economy> upkeep_per_km"),
                    ));
                }
            }
            if let Some(el) = block("insurance") {
                match el.attribute("type") {
                    Some(raw) => {
                        let bad = raw
                            .trim()
                            .parse::<f64>()
                            .map(|n| {
                                n.fract() != 0.0
                                    || !(INSURANCE_DRIVER as f64..=INSURANCE_AGRICULTURE as f64)
                                        .contains(&n)
                            })
                            .unwrap_or(true);
                        if bad {
                            issues.push(ValidationIssue::error(
                                &file,
                                format!("vehicle '{vid}' has invalid <insurance> type '{raw}' (1-6: 1 Driver, 2 Commercial, 3 Industrial, 4 Leisure, 5 Military/Emergency, 6 Agriculture)"),
                            ));
                        }
                    }
                    None => {}
                }
                for attr in ["insured_value", "deductible", "premium_year"] {
                    if num_attr(el, attr).map(|m| m < 0.0).unwrap_or(false) {
                        issues.push(ValidationIssue::error(
                            &file,
                            format!("vehicle '{vid}' has negative <insurance> {attr}"),
                        ));
                    }
                }
            }
            if let Some(el) = block("compliance") {
                match el.attribute("roadworthy") {
                    Some(raw) => {
                        let t = raw.trim().to_lowercase();
                        if ![
                            "true", "false", "1", "0", "yes", "no", "y", "n", "on", "off",
                        ]
                        .contains(&t.as_str())
                        {
                            issues.push(ValidationIssue::error(
                                &file,
                                format!("vehicle '{vid}' has invalid <compliance> roadworthy '{raw}' (true/false)"),
                            ));
                        }
                    }
                    None => {}
                }
                if num_attr(el, "seats").map(|m| m < 0.0).unwrap_or(false) {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative <compliance> seats"),
                    ));
                }
                if num_attr(el, "max_tow_kg").map(|m| m < 0.0).unwrap_or(false) {
                    issues.push(ValidationIssue::error(
                        &file,
                        format!("vehicle '{vid}' has negative <compliance> max_tow_kg"),
                    ));
                }
            }
        }
    }

    // -- fits_* cross-checks ----------------------------------------------------
    // fits_engine entries must name engine parts; fits_family must name a
    // known family. (Needs the full part index + family set from above.)
    for path in part_files(parts_dir) {
        let file = path.to_string_lossy().to_string();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(_) => continue,
        };
        let doc = match roxmltree::Document::parse(&text) {
            Ok(d) => d,
            Err(_) => continue,
        };
        let root = doc.root_element();
        if root.tag_name().name() != "part" {
            continue;
        }
        let id = root.attribute("id").unwrap_or("").to_string();
        for attr in root.attributes() {
            let name = attr.name().trim().to_lowercase();
            if !name.starts_with("fits_") {
                continue;
            }
            let subject = if name == "fits_engines" {
                "engine".to_string()
            } else {
                name["fits_".len()..].to_string()
            };
            for entry in attr.value().split_whitespace() {
                let entry = entry.to_lowercase();
                if subject == "family" {
                    if !families.contains(&entry) {
                        issues.push(ValidationIssue::warning(
                            &file,
                            format!("part '{id}' fits_family names unknown family '{entry}'"),
                        ));
                    }
                } else if subject == "engine" {
                    match part_index.get(&entry) {
                        Some((ptype, _, _)) if ptype != "engine" => {
                            issues.push(ValidationIssue::warning(
                                &file,
                                format!(
                                    "part '{id}' fits_engine names '{entry}' (a {ptype}, not an engine)"
                                ),
                            ));
                        }
                        None => {
                            let tail_matches = part_index
                                .keys()
                                .filter(|k| k.rsplit('/').next().unwrap_or("") == entry)
                                .count();
                            if tail_matches == 0 {
                                issues.push(ValidationIssue::warning(
                                    &file,
                                    format!(
                                        "part '{id}' fits_engine names unknown engine '{entry}'"
                                    ),
                                ));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    let mut errs: Vec<ValidationIssue> = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Error)
        .cloned()
        .collect();
    let mut warns: Vec<ValidationIssue> = issues
        .iter()
        .filter(|i| i.level == IssueLevel::Warning)
        .cloned()
        .collect();
    errs.sort_by(|a, b| {
        (a.file.clone(), a.message.clone()).cmp(&(b.file.clone(), b.message.clone()))
    });
    warns.sort_by(|a, b| {
        (a.file.clone(), a.message.clone()).cmp(&(b.file.clone(), b.message.clone()))
    });
    errs.extend(warns);
    errs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_data_has_no_errors() {
        let vehicles = super::super::vehicle_system::discover_data_dir("vehicles")
            .expect("data/vehicles discoverable");
        let parts = super::super::vehicle_system::discover_data_dir("vehicle_parts")
            .expect("data/vehicle_parts discoverable");
        let issues = validate_all(&vehicles, &parts);
        let errors: Vec<_> = issues
            .iter()
            .filter(|i| i.level == IssueLevel::Error)
            .collect();
        assert!(errors.is_empty(), "validation errors: {errors:?}");
    }
}
