"""MTT vehicle data validator — catches authoring mistakes before they sim.

The loader is deliberately graceful (typos fall back to defaults), which is
exactly wrong when you are adding vehicle #200 by hand: a misspelled
``powre_kw`` silently builds a 80 kW truck. This module is the strict twin:
it scans every file under data/vehicles/ + data/vehicle_parts/ and reports
errors (broken) vs warnings (smells). ``test_vehicle_data.py`` runs it over
the real tree and fails on any issue, so every added file is auto-tested.

Checks:
- duplicate vehicle ids / part keys (case-insensitive)
- unknown attributes per block (typo catcher; see KNOWN_ATTRS)
- unknown <vehicle> / <part> attributes (fits_* allowed on parts)
- unresolvable part="mfr/id" refs, parts in the wrong block
- stock vehicles referencing aftermarket parts
- fits_engine entries pointing at non-engine parts, fits_family at
  unknown families
- implausible values (non-positive mass/speed, negative fuel/power,
  gears < 1, bad years)
- missing blocks (warnings only — trailers legitimately lack engines)
- fitted parts the loader would drop for incompatibility (errors)

Usage: vehicle.validate command, or validate_all() from Python.
"""

from __future__ import annotations

import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any, Dict, List, Optional

from game.core.command_registry import command

try:
    from game.core.systems.orchestrator import warning as _warn
except ImportError:  # pragma: no cover - orchestrator always present in-repo
    def _warn(msg):  # type: ignore[no-redef]
        print(f"WARNING: {msg}")

from .vehicle_parts import PART_TYPES, get_part, is_compatible

# vehicle_validate.py -> parents[4] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[4]
_VEHICLES_DIR = _PROJECT_ROOT / "data" / "vehicles"
_PARTS_DIR = _PROJECT_ROOT / "data" / "vehicle_parts"

# Every block the loader resolves, plus damage tuning. "part" is always
# legal (the reference itself); anything else unknown is a probable typo.
KNOWN_ATTRS: Dict[str, set] = {
    "physics": {"mass_kg", "top_speed_kmh", "accel_ms2", "brake_ms2", "drag", "part"},
    "engine": {"power_kw", "torque_nm", "displacement_cc", "cylinders",
               "compression_ratio", "idle_rpm", "redline_rpm",
               "fuel_per_hour_full", "fuel_type", "mount", "part",
               # Engine simulator physics inputs (see vehicle_engine_sim.py).
               "bore_mm", "stroke_mm", "boost_ratio",
               "volumetric_efficiency"},
    "fuel": {"capacity_l", "capacity_kwh", "type", "usage_l_per_100km",
             "usage_kwh_per_100km", "part"},
    "transmission": {"type", "gears", "part"},
    "drivetrain": {"layout", "efficiency", "part"},
    "differential": {"type", "ratio", "part"},
    "wheels": {"count", "radius_m", "part"},
    "tires": {"kind", "grip", "part"},
    "suspension": {"type", "part"},
    "steering": {"ratio", "part"},
    "brakes": {"abs", "bias_front", "part"},
    "electrical": {"battery_ah", "voltage", "part"},
    "turbo": {"kind", "power_boost_pct", "torque_boost_pct",
              "fuel_penalty_pct", "redline_shift_rpm", "mount", "part"},
    # Engine sub-component parts (see vehicle_engine_sim.py for schemas).
    "starter": {"cranking_kw", "weight_kg", "mount", "part"},
    "crankshaft": {"stroke_mm", "max_piston_speed_mps", "friction_pct",
                   "weight_kg", "mount", "part"},
    "injectors": {"flow_cc_min", "efficiency_bonus_pct", "mount", "part"},
    "pistons": {"compression_delta", "thermal_bonus_pct", "friction_pct",
                "mount", "part"},
    "radiator": {"rejection_kw", "coolant_l", "weight_kg", "mount", "part"},
    "cargo": {"volume", "capacity_m3", "max_kg", "bed_length_m",
              "bed_width_m", "bed_height_m"},
    "damage_weights": {"engine", "transmission", "fuel", "wheels",
                       "body", "electrical", "suspension"},
    # Meta blocks (economy/insurance/compliance): owned + validated by the
    # Rust vehicle system (game_new). The Python loader ignores them
    # gracefully (it only looks up known block names); they are allowlisted
    # here so shared data/ files don't fail test_vehicle_data.py. No Python
    # gameplay reads these — see docs/vehicle_authoring.md.
    "economy": {"price", "version", "depreciation",
                "upkeep_per_km", "tax_class"},
    "insurance": {"type", "insured_value", "deductible", "premium_year"},
    "compliance": {"roadworthy", "emissions", "seats",
                   "max_tow_kg", "needs_license"},
}

CARGO_CLASSES = ("unit", "bulk_solid", "bulk_liquid")

VEHICLE_ATTRS = {"id", "name", "category", "year", "extends"}
PART_ATTRS = {"id", "type", "manufacturer", "name", "aftermarket", "mount", "extends"}

# Blocks whose absence is only a warning (trailers etc. legitimately lack them).
OPTIONAL_BLOCKS = ("engine", "fuel", "transmission", "turbo", "differential",
                   "suspension", "steering", "brakes", "electrical",
                   "drivetrain", "wheels", "tires")


def _issue(severity: str, source: str, check: str, message: str,
           vid: str = "") -> Dict[str, str]:
    return {"severity": severity, "file": source, "id": vid,
            "check": check, "message": message}


def _num(el: ET.Element, attr: str) -> Optional[float]:
    try:
        return float((el.get(attr) or "").strip())
    except (TypeError, ValueError, AttributeError):
        return None


def _validate_vehicle_el(v: ET.Element, source: str, family: str,
                         seen_ids: Dict[str, str],
                         all_ids: set,
                         extends_map: Dict[str, str],
                         issues: List[Dict[str, str]]) -> None:
    vid = (v.get("id") or "").strip()
    if not vid:
        issues.append(_issue("error", source, "vehicle-id",
                             "vehicle missing id, skipped"))
        return
    key = vid.lower()
    if key in seen_ids:
        issues.append(_issue("error", source, "duplicate-id",
                             f"duplicate vehicle id '{vid}' "
                             f"(also in {seen_ids[key]})", vid))
    else:
        seen_ids[key] = source
    extends = (v.get("extends") or "").strip()
    if extends:
        if extends.lower() not in all_ids:
            issues.append(_issue("error", source, "extends",
                                 f"extends unknown vehicle '{extends}'", vid))
        else:
            extends_map[key] = extends.lower()
    for attr in (v.attrib or {}):
        if attr not in VEHICLE_ATTRS:
            issues.append(_issue("error", source, "vehicle-attr",
                                 f"unknown vehicle attribute '{attr}'", vid))
    year_raw = v.get("year")
    if year_raw is not None and str(year_raw).strip() != "":
        try:
            year = int(float(str(year_raw).strip()))
            if not 1886 <= year <= 2100:
                issues.append(_issue("error", source, "year",
                                     f"implausible year '{year_raw}'", vid))
        except (TypeError, ValueError):
            issues.append(_issue("error", source, "year",
                                 f"invalid year '{year_raw}'", vid))
    known_blocks = set(KNOWN_ATTRS)
    for child in list(v):
        tag = (child.tag or "").strip()
        if tag == "description":
            continue
        if tag not in known_blocks:
            issues.append(_issue("error", source, "block",
                                 f"unknown block <{tag}>", vid))
            continue
        for attr in (child.attrib or {}):
            if attr not in KNOWN_ATTRS[tag]:
                issues.append(_issue("error", source, "attr",
                                     f"<{tag}> has unknown attribute '{attr}' "
                                     f"(typo?)", vid))
        for sub in list(child):
            issues.append(_issue("error", source, "nested",
                                 f"<{tag}> contains unexpected <{sub.tag}> "
                                 f"(use attributes, not children)", vid))
    # Value plausibility (only when the block exists).
    phys = v.find("physics")
    if phys is not None:
        for attr in ("mass_kg", "top_speed_kmh", "accel_ms2", "brake_ms2"):
            val = _num(phys, attr)
            if val is not None and val <= 0:
                issues.append(_issue("error", source, "value",
                                     f"<physics> {attr} must be > 0 "
                                     f"(got '{phys.get(attr)}')", vid))
    fuel = v.find("fuel")
    if fuel is not None:
        for attr in ("capacity_l", "capacity_kwh"):
            val = _num(fuel, attr)
            if val is not None and val < 0:
                issues.append(_issue("error", source, "value",
                                     f"<fuel> {attr} must be >= 0", vid))
    eng = v.find("engine")
    if eng is not None:
        for attr in ("power_kw", "torque_nm", "displacement_cc",
                     "fuel_per_hour_full"):
            val = _num(eng, attr)
            if val is not None and val < 0:
                issues.append(_issue("error", source, "value",
                                     f"<engine> {attr} must be >= 0", vid))
        val = _num(eng, "cylinders")
        if val is not None and (val < 1 or val > 16):
            issues.append(_issue("error", source, "value",
                                 f"<engine> cylinders implausible "
                                 f"('{eng.get('cylinders')}')", vid))
        for attr in ("boost_ratio", "volumetric_efficiency"):
            val = _num(eng, attr)
            if val is not None and val <= 0:
                issues.append(_issue("error", source, "value",
                                     f"<engine> {attr} must be > 0", vid))
        # Legacy hardcoded ratings without physics inputs: the simulator
        # falls back to them, but the engine should be retuned (see
        # docs/engine_sim.md). A part ref counts as physics (the part
        # file carries the inputs and is checked separately).
        _eng_ref = (eng.get("part") or "").strip().lower()
        _has_ref = bool(_eng_ref) and _eng_ref not in ("none", "off", "-", "no")
        _has_legacy = any((eng.get(a) or "").strip() != ""
                          for a in ("power_kw", "torque_nm", "fuel_per_hour_full"))
        _has_physics = (eng.get("displacement_cc") or "").strip() != ""
        if _has_legacy and not _has_physics and not _has_ref:
            issues.append(_issue("warning", source, "legacy-engine",
                                 "<engine> uses hardcoded power/torque "
                                 "without displacement_cc (simulator "
                                 "fallback — add physics inputs)", vid))
    trans = v.find("transmission")
    if trans is not None:
        val = _num(trans, "gears")
        if val is not None and (val < 1 or val > 24):
            issues.append(_issue("error", source, "value",
                                 f"<transmission> gears implausible "
                                 f"('{trans.get('gears')}')", vid))
    cap = v.find("cargo")
    if cap is not None:
        from game.core.systems.cargo import get_volume
        vol = (cap.get("volume") or "").strip()
        if vol and get_volume(vol) is None:
            issues.append(_issue("error", source, "cargo-volume",
                                 f"<cargo> volume '{vol}' matches no "
                                 f"cargo volume kind", vid))
        for attr in ("capacity_m3", "max_kg"):
            val = _num(cap, attr)
            if val is not None and val <= 0:
                issues.append(_issue("error", source, "value",
                                     f"<cargo> {attr} must be > 0", vid))
        for attr in ("bed_length_m", "bed_width_m", "bed_height_m"):
            val = _num(cap, attr)
            if val is not None and val < 0:
                issues.append(_issue("error", source, "value",
                                     f"<cargo> {attr} must be >= 0", vid))
    # Part refs: resolvable? right kind? compatible (else loader drops it)?
    # part="none" (also off/-/no) explicitly clears an inherited ref.
    for block in [b for b in KNOWN_ATTRS if b != "damage_weights"]:
        el = v.find(block)
        if el is None:
            if block in ("physics",):
                issues.append(_issue("warning", source, "missing-block",
                                     f"no <{block}> block (code defaults apply)",
                                     vid))
            elif block in OPTIONAL_BLOCKS:
                pass  # silence: most vehicles skip most optionals
            continue
        ref = (el.get("part") or "").strip()
        if not ref or ref.lower() in ("none", "off", "-", "no"):
            continue
        part = get_part(ref)
        if part is None:
            issues.append(_issue("error", source, "part-ref",
                                 f"<{block}> references unknown part "
                                 f"'{ref}'", vid))
            continue
        if part["type"] != block:
            issues.append(_issue("warning", source, "part-kind",
                                 f"<{block}> holds '{ref}' (a {part['type']})",
                                 vid))
        if part["aftermarket"]:
            issues.append(_issue("warning", source, "aftermarket-stock",
                                 f"stock vehicle references aftermarket part "
                                 f"'{ref}'", vid))
    # Fitment: would the loader keep every fitted part? (Same context the
    # loader builds: engine part + family + the engine's mount tags.)
    context = None
    for block in [b for b in KNOWN_ATTRS if b != "damage_weights"]:
        el = v.find(block)
        if el is None or not (el.get("part") or "").strip():
            continue
        if (el.get("part") or "").strip().lower() in ("none", "off", "-", "no"):
            continue  # inherited-ref clearing keyword (see above)
        if context is None:
            from game.core.systems.vehicles.vehicle_parts import mounts_of
            eng_el = v.find("engine")
            eng_ref = (eng_el.get("part") or "").strip() if eng_el is not None else ""
            eng_part = get_part(eng_ref) if eng_ref else None
            context = {"engine": eng_part["key"] if eng_part else "",
                       "family": family,
                       "mounts": mounts_of(eng_part) if eng_part else []}
        if not is_compatible((el.get("part") or "").strip(), context):
            issues.append(_issue("error", source, "fitment",
                                 f"<{block}> part '{(el.get('part') or '').strip()}' "
                                 f"does not fit (loader would drop it)", vid))


def _part_key_guess(root: ET.Element) -> str:
    """Registry key guess for extends resolution (mfr may be folder-derived)."""
    pid = (root.get("id") or "").strip().lower()
    mfr = (root.get("manufacturer") or "").strip().lower()
    return f"{mfr}/{pid}" if mfr else pid


def _check_extends_cycles(extends_map: Dict[str, str],
                          seen: Dict[str, str],
                          issues: List[Dict[str, str]], kind: str) -> None:
    """Flag every member of an extends cycle (loader would load them standalone)."""
    reported: set = set()
    for start in extends_map:
        slow, fast = start, start
        while True:
            slow = extends_map.get(slow, "")
            fast = extends_map.get(extends_map.get(fast, ""), "")
            if not slow or not fast:
                break
            if slow == fast:
                # Collect the cycle members for one clear message.
                members = [start]
                nxt = extends_map.get(start, "")
                while nxt and nxt != start and nxt not in members:
                    members.append(nxt)
                    nxt = extends_map.get(nxt, "")
                members.append(start)
                label = " -> ".join(members)
                if label not in reported:
                    reported.add(label)
                    issues.append(_issue(
                        "error", seen.get(start, ""), "extends",
                        f"{kind} extends cycle: {label}",
                        seen.get(start, "")))
                break


def _validate_part_el(root: ET.Element, source: str, seen_keys: Dict[str, str],
                      families: set, all_keys: set,
                      extends_map: Dict[str, str],
                      issues: List[Dict[str, str]]) -> None:
    pid = (root.get("id") or "").strip()
    if not pid:
        issues.append(_issue("error", source, "part-id",
                             "part missing id, skipped"))
        return
    mfr = (root.get("manufacturer") or "").strip()
    key = f"{mfr}/{pid}".lower() if mfr else pid.lower()
    if key in seen_keys:
        issues.append(_issue("error", source, "duplicate-id",
                             f"duplicate part key '{key}' "
                             f"(also in {seen_keys[key]})", pid))
    else:
        seen_keys[key] = source
    extends = (root.get("extends") or "").strip()
    if extends:
        norm = extends.lower()
        target = (norm if norm in all_keys
                  else next((k for k in all_keys if k.split("/")[-1] == norm), ""))
        if not target:
            issues.append(_issue("error", source, "extends",
                                 f"extends unknown part '{extends}'", pid))
        else:
            extends_map[key] = target
    for attr in (root.attrib or {}):
        low = attr.strip().lower()
        if low in PART_ATTRS or low.startswith("fits_"):
            continue
        issues.append(_issue("error", source, "part-attr",
                             f"unknown part attribute '{attr}'", pid))
    ptype = (root.get("type") or "").strip().lower()
    if not ptype:
        issues.append(_issue("error", source, "part-type",
                             "part missing type", pid))
        return
    if ptype not in PART_TYPES:
        issues.append(_issue("warning", source, "part-type",
                             f"unknown part type '{ptype}'", pid))
    spec_el = root.find(ptype) if root.find(ptype) is not None else root.find("spec")
    if spec_el is None:
        issues.append(_issue("warning", source, "part-spec",
                             f"no <{ptype}> (or <spec>) child — empty spec",
                             pid))
    elif ptype in KNOWN_ATTRS:
        for attr in (spec_el.attrib or {}):
            if attr not in KNOWN_ATTRS[ptype]:
                issues.append(_issue("error", source, "attr",
                                     f"<{ptype}> has unknown attribute "
                                     f"'{attr}' (typo?)", pid))
        if ptype == "engine":
            _has_legacy = any((spec_el.get(a) or "").strip() != ""
                              for a in ("power_kw", "torque_nm",
                                        "fuel_per_hour_full"))
            _has_physics = (spec_el.get("displacement_cc") or "").strip() != ""
            if _has_legacy and not _has_physics:
                issues.append(_issue("warning", source, "legacy-engine",
                                     "<engine> uses hardcoded power/torque "
                                     "without displacement_cc (simulator "
                                     "fallback — add physics inputs)", pid))
    # fits_* entries must point at real things.
    for attr, raw in (root.attrib or {}).items():
        low = attr.strip().lower()
        if not low.startswith("fits_"):
            continue
        subject = low[len("fits_"):]
        if subject == "engines":
            subject = "engine"
        for entry in str(raw or "").split():
            entry = entry.strip()
            if not entry:
                continue
            if subject == "family":
                if entry.lower() not in families:
                    issues.append(_issue("warning", source, "fits",
                                         f"fits_family '{entry}' matches no "
                                         f"vehicle family (yet?)", pid))
            elif subject == "engine":
                target = get_part(entry)
                if target is None:
                    issues.append(_issue("error", source, "fits",
                                         f"fits_engine '{entry}' matches no part",
                                         pid))
                elif target["type"] != "engine":
                    issues.append(_issue("error", source, "fits",
                                         f"fits_engine '{entry}' is a "
                                         f"{target['type']}, not an engine",
                                         pid))
            # Future fits_<subject> kinds: validated when the loader
            # learns their context (validator must not block new kinds).


def _validate_cargo_el(c: ET.Element, source: str,
                       seen_cargo: Dict[str, str],
                       issues: List[Dict[str, str]]) -> None:
    cid = (c.get("id") or "").strip()
    if not cid:
        issues.append(_issue("error", source, "cargo-id",
                             "cargo missing id, skipped"))
        return
    key = cid.lower()
    if key in seen_cargo:
        issues.append(_issue("error", source, "duplicate-id",
                             f"duplicate cargo id '{cid}' "
                             f"(also in {seen_cargo[key]})", cid))
    else:
        seen_cargo[key] = source
    for attr in (c.attrib or {}):
        if attr not in ("id", "name", "category"):
            issues.append(_issue("error", source, "cargo-attr",
                                 f"unknown cargo attribute '{attr}'", cid))
    bulk_el, unit_el = c.find("bulk"), c.find("unit")
    if (bulk_el is not None) == (unit_el is not None):
        issues.append(_issue("error", source, "cargo-form",
                             "cargo needs exactly one of <bulk>/<unit>", cid))
        return
    for child in list(c):
        tag = (child.tag or "").strip()
        if tag in ("description", "bulk", "unit"):
            continue
        issues.append(_issue("error", source, "cargo-block",
                             f"unknown block <{tag}>", cid))
    if bulk_el is not None:
        for attr in (bulk_el.attrib or {}):
            if attr not in ("state", "density_kg_per_m3"):
                issues.append(_issue("error", source, "attr",
                                     f"<bulk> has unknown attribute '{attr}'",
                                     cid))
        state = (bulk_el.get("state") or "solid").strip().lower()
        if state not in ("solid", "liquid"):
            issues.append(_issue("error", source, "value",
                                 f"<bulk> state must be solid|liquid", cid))
        val = _num(bulk_el, "density_kg_per_m3")
        if val is not None and val <= 0:
            issues.append(_issue("error", source, "value",
                                 "<bulk> density_kg_per_m3 must be > 0", cid))
    else:
        for attr in (unit_el.attrib or {}):
            if attr not in ("weight_kg", "length_m", "width_m", "height_m"):
                issues.append(_issue("error", source, "attr",
                                     f"<unit> has unknown attribute '{attr}'",
                                     cid))
        for attr in ("weight_kg", "length_m", "width_m", "height_m"):
            val = _num(unit_el, attr)
            if val is not None and val <= 0:
                issues.append(_issue("error", source, "value",
                                     f"<unit> {attr} must be > 0", cid))


def validate_all(vehicles_dir: Optional[str] = None,
                 parts_dir: Optional[str] = None,
                 cargo_dir: Optional[str] = None) -> Dict[str, Any]:
    """Validate the whole data tree. Never raises; returns issues by severity.

    Loads the live registries first (refs resolve against real data), then
    re-scans every file structurally. ``{"clean": bool, "errors": [...],
    "warnings": [...], "vehicles": n, "parts": n, "cargos": n}``.
    """
    from .vehicle_parts import ensure_parts_loaded
    from . import vehicle_system as _vs
    from game.core.systems.cargo import ensure_cargo_loaded
    ensure_parts_loaded()
    ensure_cargo_loaded()
    _vs.load_vehicle_defs(force=True)
    veh_dir = Path(vehicles_dir) if vehicles_dir else _VEHICLES_DIR
    prt_dir = Path(parts_dir) if parts_dir else _PARTS_DIR
    cargo_base = Path(cargo_dir) if cargo_dir else _PROJECT_ROOT / "data" / "cargo"
    issues: List[Dict[str, str]] = []
    seen_vehicles: Dict[str, str] = {}
    seen_parts: Dict[str, str] = {}
    families: set = set()
    vehicle_files = sorted(veh_dir.glob("*/*.xml")) if veh_dir.is_dir() else []
    # Pass 1: families (folders) + all rows, so fits_family and extends can
    # resolve forward refs regardless of file order.
    rows: List[tuple] = []
    for xml_file in vehicle_files:
        if xml_file.name.lower() == "definitions.xml":
            continue
        families.add(xml_file.parent.name.lower())
        try:
            root = ET.parse(str(xml_file)).getroot()
        except Exception as e:
            issues.append(_issue("error", xml_file.name, "xml",
                                 f"could not parse: {e}"))
            continue
        found = [root] if root.tag == "vehicle" else root.findall("vehicle")
        if not found:
            issues.append(_issue("error", xml_file.name, "xml",
                                 "no <vehicle> found"))
            continue
        for v in found:
            rows.append((v, xml_file.name, xml_file.parent.name))
    all_vehicle_ids = {(v.get("id") or "").strip().lower()
                       for v, _, _ in rows if (v.get("id") or "").strip()}
    extends_map: Dict[str, str] = {}
    for v, source, family in rows:
        _validate_vehicle_el(v, source, family, seen_vehicles,
                             all_vehicle_ids, extends_map, issues)
    _check_extends_cycles(extends_map, seen_vehicles, issues, "vehicle")
    part_rows: List[tuple] = []
    part_files = sorted(prt_dir.rglob("*.xml")) if prt_dir.is_dir() else []
    for xml_file in part_files:
        if xml_file.name.lower() == "definitions.xml":
            continue
        try:
            root = ET.parse(str(xml_file)).getroot()
        except Exception as e:
            issues.append(_issue("error", xml_file.name, "xml",
                                 f"could not parse: {e}"))
            continue
        if root.tag != "part":
            issues.append(_issue("error", xml_file.name, "xml",
                                 f"root is <{root.tag}>, want <part>"))
            continue
        part_rows.append((root, xml_file.name))
    all_part_keys = {_part_key_guess(r) for r, _ in part_rows}
    part_extends: Dict[str, str] = {}
    for root, source in part_rows:
        _validate_part_el(root, source, seen_parts, families, all_part_keys,
                          part_extends, issues)
    _check_extends_cycles(part_extends, seen_parts, issues, "part")
    seen_cargo: Dict[str, str] = {}
    cargo_files: List[Path] = []
    if cargo_base.is_dir():
        defs = cargo_base / "definitions.xml"
        if defs.exists():
            try:
                root = ET.parse(str(defs)).getroot()
                vols_el = root.find("cargo_volumes")
                seen_vols: set = set()
                if vols_el is not None:
                    for vol in vols_el.findall("volume"):
                        vid = (vol.get("id") or "").strip()
                        if not vid:
                            issues.append(_issue("error", defs.name, "volume",
                                                 "volume missing id"))
                            continue
                        if vid.lower() in seen_vols:
                            issues.append(_issue("error", defs.name, "volume",
                                                 f"duplicate volume '{vid}'"))
                        else:
                            seen_vols.add(vid.lower())
                        allows = [a.strip().lower()
                                  for a in str(vol.get("allows") or "").split()
                                  if a.strip()]
                        for a in allows:
                            if a not in CARGO_CLASSES:
                                issues.append(_issue("error", defs.name, "volume",
                                                     f"volume '{vid}' allows "
                                                     f"unknown class '{a}'"))
                        if not allows:
                            issues.append(_issue("warning", defs.name, "volume",
                                                 f"volume '{vid}' allows "
                                                 f"nothing"))
            except Exception as e:
                issues.append(_issue("error", defs.name, "xml",
                                     f"could not parse: {e}"))
        cargo_files = sorted(cargo_base.rglob("*.xml"))
        for xml_file in cargo_files:
            if xml_file.name.lower() == "definitions.xml":
                continue
            try:
                root = ET.parse(str(xml_file)).getroot()
            except Exception as e:
                issues.append(_issue("error", xml_file.name, "xml",
                                     f"could not parse: {e}"))
                continue
            rows = [root] if root.tag == "cargo" else root.findall("cargo")
            if not rows:
                issues.append(_issue("error", xml_file.name, "xml",
                                     "no <cargo> found"))
                continue
            for row in rows:
                _validate_cargo_el(row, xml_file.name, seen_cargo, issues)
    errors = [i for i in issues if i["severity"] == "error"]
    warnings = [i for i in issues if i["severity"] == "warning"]
    return {"clean": not errors and not warnings,
            "errors": errors, "warnings": warnings,
            "vehicles": len(seen_vehicles), "parts": len(seen_parts),
            "cargos": len(seen_cargo),
            "files": len(vehicle_files) + len(part_files) + len(cargo_files)}


@command("vehicle.validate", "Validate all vehicle + part data files", category="dev")
def cmd_validate() -> Dict[str, Any]:
    """Run the data validator. Status is always success (the validation ran);
    check `clean`, `error_count`, `warning_count` for the verdict."""
    try:
        result = validate_all()
    except Exception as e:
        return {"status": "error", "message": f"validator failed: {e}"}
    summary = [(i["file"], i["id"], i["check"], i["message"])
               for i in result["errors"] + result["warnings"]]
    return {"status": "success", "clean": result["clean"],
            "error_count": len(result["errors"]),
            "warning_count": len(result["warnings"]),
            "vehicles": result["vehicles"], "parts": result["parts"],
            "files": result["files"], "issues": summary}


__all__ = ["KNOWN_ATTRS", "VEHICLE_ATTRS", "PART_ATTRS",
           "validate_all", "cmd_validate"]
