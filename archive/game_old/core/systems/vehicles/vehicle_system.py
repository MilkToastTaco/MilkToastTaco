"""MTT Vehicle Sim v1 — core lifecycle (spawn/tick/damage/save).

Standalone manager over the subsystem helpers in this package. Nothing here
imports the shop/ownership/economy (standalone-first per v1 scope); a later
pass can add ``spawn_owned()`` wiring without touching this logic.

Data lives under data/vehicles/ — one folder per vehicle plus a shared
definitions.xml (do not hardcode specs here). Adding a vehicle = add one
folder (see data/vehicles/sim_sedan/sim_sedan.xml); no Python changes.

Bus topics (warn-only validated, see data/bus_events.xml):
  vehicle.spawned / vehicle.despawned / vehicle.fuel_empty /
  vehicle.damaged / vehicle.destroyed / vehicle.repaired /
  vehicle.overheated

Commands (autodiscovered via @command):
  vehicle.list_defs, vehicle.list_families, vehicle.compatible_parts,
  vehicle.engine_info, vehicle.spawn, vehicle.despawn, vehicle.get,
  vehicle.list, vehicle.input, vehicle.start, vehicle.stop, vehicle.tick,
  vehicle.damage, vehicle.repair, vehicle.refuel, vehicle.reset

Save provider key: "vehicle_sim" (per-vehicle grace on load).
"""

from __future__ import annotations

import threading
import uuid
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any, Dict, List, Optional

from game.core.command_registry import command

try:
    from game.core.systems.orchestrator import warning as _warn
except ImportError:  # pragma: no cover - orchestrator always present in-repo
    def _warn(msg):  # type: ignore[no-redef]
        print(f"WARNING: {msg}")

try:
    from game.core.bus import emit as _bus_emit
except ImportError:  # pragma: no cover
    def _bus_emit(*a, **k):  # type: ignore[no-redef]
        return None

from .vehicle import Vehicle
from .vehicle_parts import ensure_parts_loaded, get_part, is_compatible
from .vehicle_controller import clamp_inputs, heading_after_steer
from .vehicle_damage import apply_damage, blank_damage, damage_weights, is_destroyed, overall_condition
from .vehicle_engine import fuel_rate_l_per_h
from .vehicle_engine_sim import (
    AMBIENT_C as _AMBIENT_C,
    COOLANT_SHARE as _COOLANT_SHARE,
    OVERHEAT_C as _OVERHEAT_C,
    coolant_step as _coolant_step,
    fuel_props as _fuel_props,
)
from .vehicle_fuel import consume, fuel_pct, fuel_spec, is_starved, refuel
from .vehicle_physics import move_pos, physics_spec, step

# game/core/systems/vehicles/vehicle_system.py -> parents[4] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[4]
_DEFAULT_DIR = _PROJECT_ROOT / "data" / "vehicles"
_DEFINITIONS_XML = _DEFAULT_DIR / "definitions.xml"
# Legacy single-file layout (v1 early draft). Still readable as a fallback
# so old checkouts keep working, but no longer written by us.
_LEGACY_XML = _PROJECT_ROOT / "data" / "vehicle_defs.xml"

_lock = threading.RLock()

# def_id (lower) -> full def dict (spec blocks as nested dicts)
_DEFS: Dict[str, Dict[str, Any]] = {}
_DEFAULTS: Dict[str, float] = {"tick_wear_per_km": 0.05, "fuel_warning_pct": 15.0}
_FUEL_TYPES: Dict[str, str] = {}
_LOADED_PATH: Optional[str] = None

# instance_id -> Vehicle (live sim state)
_vehicles: Dict[str, Vehicle] = {}


def _shout(topic: str, payload: Dict[str, Any]) -> None:
    """Bus emit that can never break sim logic."""
    try:
        _bus_emit(topic, payload, source="vehicle_system")
    except Exception:
        pass


def _ok(**kwargs) -> Dict[str, Any]:
    return {"status": "success", **kwargs}


def _err(message: str, **kwargs) -> Dict[str, Any]:
    return {"status": "error", "message": message, **kwargs}


def _f(text: Any, default: float) -> float:
    try:
        return float(text)
    except (TypeError, ValueError):
        return float(default)


# ---------------------------------------------------------------------------
# XML loading (data-driven, graceful)
# ---------------------------------------------------------------------------

def _parse_spec_block(el: Optional[ET.Element]) -> Dict[str, Any]:
    """Turn an XML element's attributes into a {key: number-or-str} dict."""
    out: Dict[str, Any] = {}
    if el is None:
        return out
    for k, v in (el.attrib or {}).items():
        txt = (v or "").strip()
        try:
            out[k] = int(txt) if txt and "." not in txt else float(txt)
        except (TypeError, ValueError):
            out[k] = txt
    # Also accept <key>value</key> children (same shape, future-proof).
    for child in list(el):
        tag = (child.tag or "").strip()
        if not tag or tag == "description":
            continue
        txt = ((child.text or "").strip())
        try:
            out[tag] = int(txt) if txt and "." not in txt else float(txt)
        except (TypeError, ValueError):
            out[tag] = txt
    return out


def _parse_year(raw: Any, source: str, vid: str) -> Optional[int]:
    """Coerce a year attribute; None when missing, warn + None when invalid."""
    if raw is None or str(raw).strip() == "":
        return None
    try:
        year = int(float(str(raw).strip()))
    except (TypeError, ValueError):
        _warn(f"{source}: vehicle '{vid}' has invalid year '{raw}', ignored")
        return None
    if not 1886 <= year <= 2100:
        _warn(f"{source}: vehicle '{vid}' has implausible year '{raw}', ignored")
        return None
    return year


# Subsystem blocks that may carry part="manufacturer/id" (resolved against
# the vehicle_parts registry; see vehicle_parts.py). damage_weights never
# resolves (it is pure vehicle tuning, not a swappable part). The engine
# internals (starter/crankshaft/injectors/pistons) and radiator feed the
# engine simulator (see vehicle_engine_sim.py) — same ref mechanics.
_PART_BLOCKS = (
    "physics", "engine", "fuel", "transmission", "drivetrain",
    "differential", "wheels", "tires", "suspension", "steering",
    "brakes", "electrical", "turbo",
    "starter", "crankshaft", "injectors", "pistons", "radiator",
)


# Values that explicitly clear an inherited part="..." ref (e.g. an NA
# variant extending a boosted base): <engine part="none" .../>.
_CLEAR_PART_REFS = ("none", "off", "-", "no")


def _resolve_part_dict(inline: Dict[str, Any], block: str,
                       source: str, vid: str) -> tuple:
    """Resolve part="mfr/id" inside an already-parsed block dict.

    Returns (merged_spec, part_key_or_None). The part's spec is the base;
    inline attributes override it (de-tune without forking). A missing part
    warns and falls back to inline attrs + code defaults.
    """
    inline = dict(inline)
    ref = inline.pop("part", None)
    if ref is None or str(ref).strip() == "":
        return (inline, None)
    if str(ref).strip().lower() in _CLEAR_PART_REFS:
        return (inline, None)
    part = get_part(ref)
    if part is None:
        _warn(f"{source}: vehicle '{vid}' references unknown part '{ref}', "
              f"using inline {block} stats")
        return (inline, None)
    if part["type"] != block:
        _warn(f"{source}: vehicle '{vid}' puts part '{ref}' (a {part['type']}) "
              f"in <{block}>, kept anyway")
    merged = dict(part["spec"])
    merged.update(inline)
    return (merged, part["key"])


def _parse_raw_vehicle_el(v: ET.Element, source: str, family: str = "") -> Optional[tuple]:
    """Phase 1: parse one <vehicle> into raw inline dicts (no part resolution).

    ``extends="other_id"`` names a base model; merging happens in phase 2
    (_finalize_raws) once every file is parsed, so order never matters.
    """
    vid = (v.get("id") or "").strip()
    if not vid:
        _warn(f"{source}: vehicle missing id, skipped")
        return None
    desc_el = v.find("description")
    raw = {
        "id": vid,
        "extends": (v.get("extends") or "").strip() or None,
        "name": (v.get("name") or "").strip() or None,
        "category": (v.get("category") or "").strip() or None,
        "year_raw": (v.get("year") or "").strip() or None,
        "family": str(family or "").strip(),
        "description": ((desc_el.text or "").strip()
                        if desc_el is not None and (desc_el.text or "").strip()
                        else None),
        "blocks": {b: _parse_spec_block(v.find(b)) for b in _PART_BLOCKS},
        # Cargo capacity is vehicle structure, not a swappable part (no
        # part="..." resolution; bed-swap parts arrive with trailers).
        "cargo": _parse_spec_block(v.find("cargo")),
        "damage_weights": _parse_spec_block(v.find("damage_weights")),
        "source": source,
    }
    return (vid.lower(), raw)


def _merged_raw(raw: Dict[str, Any], base: Optional[Dict[str, Any]]) -> Dict[str, Any]:
    """Overlay a raw vehicle onto its merged base (child-stated wins).

    Scalars (name/category/year/description) inherit when unstated; blocks
    and damage weights merge per-attribute so a child tweaks one number
    while keeping the base's part refs and everything else.
    """
    if base is None:
        out = dict(raw)
        out["blocks"] = {b: dict(raw["blocks"][b]) for b in _PART_BLOCKS}
        out["cargo"] = dict(raw.get("cargo", {}))
        out["damage_weights"] = dict(raw["damage_weights"])
        return out
    blocks = {}
    for b in _PART_BLOCKS:
        child_block = raw["blocks"].get(b, {})
        if str(child_block.get("part", "")).strip().lower() in _CLEAR_PART_REFS:
            # Opting out of an inherited fitted part: the base block is
            # ignored entirely, only the child's own stated attrs survive
            # (usually none -> {}). (base is never None here.)
            merged = {k: v for k, v in child_block.items() if k != "part"}
        else:
            merged = dict(base["blocks"].get(b, {}))
            merged.update(child_block)
        blocks[b] = merged
    damage = dict(base.get("damage_weights", {}))
    damage.update(raw.get("damage_weights", {}))
    cargo_cap = dict(base.get("cargo", {}))
    cargo_cap.update(raw.get("cargo", {}))
    return {
        "id": raw["id"],
        "extends": None,  # consumed
        "name": raw["name"] if raw["name"] is not None else base["name"],
        "category": raw["category"] if raw["category"] is not None else base["category"],
        "year_raw": raw["year_raw"] if raw["year_raw"] is not None else base["year_raw"],
        "family": raw["family"],
        "description": raw["description"] if raw["description"] is not None else base["description"],
        "blocks": blocks,
        "cargo": cargo_cap,
        "damage_weights": damage,
        "source": raw["source"],
    }


def _resolve_raw_chain(key: str, raws: Dict[str, Dict[str, Any]],
                       stack: List[str], warned: set) -> Dict[str, Any]:
    """Recursively merge a raw vehicle over its extends chain (cycle-safe)."""
    raw = raws[key]
    base_id = (raw["extends"] or "").strip().lower() if raw["extends"] else ""
    if not base_id:
        return _merged_raw(raw, None)
    if base_id not in raws:
        if key not in warned:
            warned.add(key)
            _warn(f"{raw['source']}: vehicle '{raw['id']}' extends unknown "
                  f"'{raw['extends']}', loading standalone")
        return _merged_raw(raw, None)
    if base_id in stack:
        if key not in warned:
            warned.add(key)
            _warn(f"{raw['source']}: vehicle '{raw['id']}' extends cycle, "
                  f"loading standalone")
        return _merged_raw(raw, None)
    base_merged = _resolve_raw_chain(base_id, raws, stack + [key], warned)
    return _merged_raw(raw, base_merged)


def _def_from_merged(m: Dict[str, Any]) -> Dict[str, Any]:
    """Phase 2b: merged raw -> final def (part resolution + fitment)."""
    vid, source = m["id"], m["source"]
    def_dict: Dict[str, Any] = {
        "id": vid,
        "name": m["name"] or vid,
        "category": m["category"] or "",
        "year": _parse_year(m["year_raw"], source, vid),
        "family": m["family"],
        "description": m["description"] or "",
        "cargo": dict(m.get("cargo", {})),
        "damage_weights": dict(m["damage_weights"]),
        "source": source,
    }
    if m.get("extends_base"):
        def_dict["extends_base"] = m["extends_base"]
    for block in _PART_BLOCKS:
        spec, part_key = _resolve_part_dict(m["blocks"].get(block, {}),
                                            block, source, vid)
        def_dict[block] = spec
        def_dict[block + "_part"] = part_key
    _enforce_fitment(def_dict, source)
    return def_dict


def _finalize_raws(raws: Dict[str, Dict[str, Any]],
                   parsed: Dict[str, Dict[str, Any]]) -> bool:
    """Phase 2: merge extends chains, resolve parts, enforce fitment."""
    if not raws:
        return False
    ensure_parts_loaded()
    warned: set = set()
    ok = False
    for key in raws:
        merged = _resolve_raw_chain(key, raws, [], warned)
        # Remember the chain for dashboards (list_defs omits it; kept here).
        chain: List[str] = []
        cursor: Optional[str] = key
        seen_chain = {key}
        while cursor and raws[cursor].get("extends"):
            parent = (raws[cursor]["extends"] or "").strip().lower()
            if not parent or parent not in raws or parent in seen_chain:
                break
            chain.append(raws[parent]["id"])
            seen_chain.add(parent)
            cursor = parent
        merged["extends_base"] = chain[0] if chain else None
        def_dict = _def_from_merged(merged)
        if key in parsed:
            _warn(f"vehicle_system: duplicate vehicle '{def_dict['id']}', overwriting")
        parsed[key] = def_dict
        ok = True
    return ok


def _enforce_fitment(def_dict: Dict[str, Any], source: str) -> None:
    """Drop fitted parts whose fits_* whitelists reject this vehicle.

    Generic across all part kinds (turbos today, tires/diffs/gearboxes
    tomorrow): any resolved part carrying fits_* is checked against the
    vehicle's engine part + family. Incompatible parts warn and are
    replaced by an empty (inline-less) spec so the sim falls back to code
    defaults. Never raises.
    """
    vid = def_dict.get("id", "?")
    try:
        from .vehicle_parts import mounts_of as _mounts_of
        engine_mounts = _mounts_of(def_dict.get("engine_part") or "")
    except Exception:
        engine_mounts = []
    context = {
        "engine": def_dict.get("engine_part") or "",
        "family": def_dict.get("family") or "",
        "mounts": engine_mounts,
    }
    for block in _PART_BLOCKS:
        part_key = def_dict.get(block + "_part")
        if not part_key:
            continue
        try:
            ok = is_compatible(part_key, context)
        except Exception as e:
            _warn(f"{source}: vehicle '{vid}' fitment check failed: {e}")
            continue
        if not ok:
            _warn(f"{source}: vehicle '{vid}' drops {block} part '{part_key}' "
                  f"(does not fit engine '{context['engine']}' / "
                  f"family '{context['family']}')")
            def_dict[block] = {}
            def_dict[block + "_part"] = None


def _apply_shared_defs(root: ET.Element, source: str) -> None:
    """Apply <defaults> + <fuel_types> from a definitions-style root."""
    global _DEFAULTS, _FUEL_TYPES
    defaults_el = root.find("defaults")
    if defaults_el is not None:
        _DEFAULTS = {
            "tick_wear_per_km": max(0.0, _f(defaults_el.get("tick_wear_per_km", "0.05"), 0.05)),
            "fuel_warning_pct": max(0.0, _f(defaults_el.get("fuel_warning_pct", "15"), 15.0)),
        }
    fuels_el = root.find("fuel_types")
    if fuels_el is not None:
        _FUEL_TYPES = {}
        for f in fuels_el.findall("fuel"):
            fid = (f.get("id") or "").strip().lower()
            if fid:
                _FUEL_TYPES[fid] = (f.get("label") or fid).strip()


def _load_dir_layout(veh_dir: Path, parsed: Dict[str, Dict[str, Any]]) -> bool:
    """Load data/vehicles/ layout: definitions.xml + one file per vehicle.

    Returns True if at least one vehicle parsed. One corrupt file warns
    and is skipped — it never kills the whole load.
    """
    # Shared defs first (optional file; code fallbacks cover a missing one).
    defs_file = veh_dir / "definitions.xml"
    if defs_file.exists():
        try:
            _apply_shared_defs(ET.parse(str(defs_file)).getroot(), "definitions.xml")
        except Exception as e:
            _warn(f"vehicle_system: could not parse '{defs_file}': {e}")
    # Phase 1: parse every file raw (extends targets may live in any file).
    # Phase 2 (_finalize_raws): merge extends chains, resolve parts.
    raws: Dict[str, Dict[str, Any]] = {}
    # One family folder, one or more model files:
    # data/vehicles/<family>/<model>.xml, e.g.
    # data/vehicles/volvo_fh/2012_volvo_fh.xml + 2020_volvo_fh.xml.
    # Sorted for deterministic load order; subfolders group future assets
    # (models, sounds) next to the XML without extra config.
    for xml_file in sorted(veh_dir.glob("*/*.xml")):
        try:
            root = ET.parse(str(xml_file)).getroot()
        except Exception as e:
            _warn(f"vehicle_system: could not parse '{xml_file}': {e}")
            continue
        # Vehicle files root at <vehicle>; tolerate a wrapper file holding
        # several <vehicle> rows (same shape as the legacy single file).
        rows = [root] if root.tag == "vehicle" else root.findall("vehicle")
        if not rows:
            _warn(f"vehicle_system: '{xml_file}' has no <vehicle>, skipped")
            continue
        family = xml_file.parent.name  # folder = vehicle line, not the id
        for v in rows:
            item = _parse_raw_vehicle_el(v, xml_file.name, family=family)
            if item is None:
                continue
            key, raw = item
            if key in raws:
                _warn(f"vehicle_system: duplicate vehicle '{raw['id']}', overwriting")
            raws[key] = raw
    return _finalize_raws(raws, parsed)


def _load_legacy_file(xml_path: Path, parsed: Dict[str, Dict[str, Any]]) -> bool:
    """Load the old single-file layout (data/vehicle_defs.xml). Fallback only."""
    try:
        root = ET.parse(str(xml_path)).getroot()
    except Exception as e:
        _warn(f"vehicle_system: could not parse '{xml_path}': {e}")
        return False
    _apply_shared_defs(root, xml_path.name)
    raws: Dict[str, Dict[str, Any]] = {}
    for v in root.findall("vehicle"):
        item = _parse_raw_vehicle_el(v, xml_path.name)
        if item is None:
            continue
        key, raw = item
        if key in raws:
            _warn(f"vehicle_system: duplicate vehicle '{raw['id']}', overwriting")
        raws[key] = raw
    return _finalize_raws(raws, parsed)


def load_vehicle_defs(path: Optional[str] = None, force: bool = False) -> Dict[str, Dict[str, Any]]:
    """Load vehicle defs (directory layout first, legacy file as fallback).

    ``path`` may be a directory (expects definitions.xml + */*.xml),
    a single XML file, or None (defaults to data/vehicles/). Cached until
    force=True or a new path.
    """
    global _LOADED_PATH
    base = Path(path) if path else _DEFAULT_DIR
    resolved = str(base.resolve()) if base.exists() else str(base)
    if not force and _DEFS and _LOADED_PATH == resolved:
        return dict(_DEFS)
    parsed: Dict[str, Dict[str, Any]] = {}
    loaded_from = ""
    if base.is_dir():
        if _load_dir_layout(base, parsed):
            loaded_from = resolved
        elif _LEGACY_XML.exists() and _load_legacy_file(_LEGACY_XML, parsed):
            # New dir exists but holds no vehicles (e.g. partial checkout):
            # fall back to the legacy file rather than running empty.
            loaded_from = str(_LEGACY_XML)
    elif base.is_file():
        try:
            root = ET.parse(str(base)).getroot()
        except Exception as e:
            _warn(f"vehicle_system: could not parse '{base}': {e}")
            return dict(_DEFS)
        if root.tag == "vehicle":
            # Single model file: family = its folder (unless it's the
            # shared folder itself, which holds no families). Note: an
            # extends="..." here can only resolve within this file.
            family = base.parent.name if base.parent.name != "vehicles" else ""
            item = _parse_raw_vehicle_el(root, base.name, family=family)
            if item is not None:
                if _finalize_raws({item[0]: item[1]}, parsed):
                    loaded_from = resolved
        elif root.tag in ("vehicle_defs", "vehicle_definitions", "vehicles"):
            _apply_shared_defs(root, base.name)
            raws: Dict[str, Dict[str, Any]] = {}
            for v in root.findall("vehicle"):
                item = _parse_raw_vehicle_el(v, base.name)
                if item is None:
                    continue
                if item[0] in raws:
                    _warn(f"vehicle_system: duplicate vehicle '{item[1]['id']}', overwriting")
                raws[item[0]] = item[1]
            if _finalize_raws(raws, parsed):
                loaded_from = resolved
        else:
            # Maybe a definitions.xml was passed directly: apply shared defs,
            # then scan the sibling vehicle folders.
            _apply_shared_defs(root, base.name)
            if _load_dir_layout(base.parent, parsed):
                loaded_from = resolved
    else:
        _warn(f"vehicle_system: defs not found '{base}', keeping previous defs")
        return dict(_DEFS)
    if not parsed:
        _warn(f"vehicle_system: no vehicles parsed from '{base}', keeping previous defs")
        return dict(_DEFS)
    _DEFS.clear()
    _DEFS.update(parsed)
    _LOADED_PATH = loaded_from or resolved
    return dict(_DEFS)


def _ensure_defs() -> None:
    if not _DEFS:
        load_vehicle_defs()


def get_def(def_id: str) -> Optional[Dict[str, Any]]:
    """Return one def dict (or None). Never raises on bad input."""
    _ensure_defs()
    if not isinstance(def_id, str) or not def_id.strip():
        return None
    return _DEFS.get(def_id.strip().lower())


def list_defs(family: Optional[str] = None,
              category: Optional[str] = None) -> List[Dict[str, Any]]:
    """Summaries for dashboards: id/name/category/year/family + key specs.

    Optional filters: ``family="volvo_fh"`` lists one line's model years,
    ``category="trucks"`` lists one class. Both combine with AND.
    """
    _ensure_defs()
    out = []
    for d in _DEFS.values():
        if family is not None and str(family).strip() != "":
            if str(d.get("family", "")).lower() != str(family).strip().lower():
                continue
        if category is not None and str(category).strip() != "":
            if str(d.get("category", "")).lower() != str(category).strip().lower():
                continue
        phys = physics_spec(d)
        try:
            from .vehicle_turbo import effective_power_kw
            power_kw = round(effective_power_kw(d), 1)
        except Exception:
            power_kw = 0.0
        out.append({
            "id": d["id"],
            "name": d["name"],
            "category": d["category"],
            "year": d.get("year"),
            "family": d.get("family", ""),
            "description": d["description"],
            "mass_kg": phys["mass_kg"],
            "top_speed_kmh": round(phys["top_speed_ms"] * 3.6, 1),
            "fuel_capacity": fuel_spec(d)["capacity"],
            "fuel_unit": fuel_spec(d)["unit"],
            "fuel_type": fuel_spec(d)["type"],
            "power_kw": power_kw,
            "engine_part": d.get("engine_part"),
            "turbo_part": d.get("turbo_part"),
            "cargo_volume": (d.get("cargo") or {}).get("volume"),
            "cargo_capacity_m3": (d.get("cargo") or {}).get("capacity_m3"),
            "cargo_max_kg": (d.get("cargo") or {}).get("max_kg"),
        })
    # Newest model years read naturally; unyearly defs sort with year 0.
    return sorted(out, key=lambda x: (x["family"], x["year"] or 0, x["id"]))


def list_families() -> List[Dict[str, Any]]:
    """One row per vehicle line: family + its model-year def ids."""
    _ensure_defs()
    groups: Dict[str, List[Dict[str, Any]]] = {}
    for d in _DEFS.values():
        fam = str(d.get("family", "") or "")
        groups.setdefault(fam, []).append(d)
    out = []
    for fam, members in groups.items():
        ids = sorted(m["id"] for m in members)
        years = sorted(m["year"] for m in members if m.get("year") is not None)
        out.append({"family": fam, "models": ids, "count": len(ids), "years": years})
    return sorted(out, key=lambda x: x["family"])


def get_defaults() -> Dict[str, float]:
    _ensure_defs()
    return dict(_DEFAULTS)


# ---------------------------------------------------------------------------
# Spawn / despawn / lookup
# ---------------------------------------------------------------------------

def _alloc_instance_id() -> str:
    while True:
        iid = "veh_" + uuid.uuid4().hex[:8]
        if iid not in _vehicles:
            return iid


def _coerce_pos(pos: Any) -> List[float]:
    if pos is None:
        return [0.0, 0.0, 0.0]
    try:
        return [float(pos[0]), float(pos[1]), float(pos[2])]
    except (TypeError, ValueError, IndexError):
        raise ValueError("pos must be a sequence of 3 numbers")


def spawn(def_id: str, pos: Any = None, heading_deg: float = 0.0) -> Dict[str, Any]:
    """Spawn a vehicle from a def id. Full tank, engine off, undamaged."""
    _ensure_defs()
    if not isinstance(def_id, str) or not def_id.strip():
        return _err("def_id required (see vehicle.list_defs)")
    d = get_def(def_id)
    if d is None:
        return _err(f"unknown vehicle '{def_id}'")
    try:
        position = _coerce_pos(pos)
        heading = float(heading_deg) % 360.0
    except (TypeError, ValueError) as e:
        return _err(str(e))
    with _lock:
        iid = _alloc_instance_id()
        veh = Vehicle(
            instance_id=iid,
            def_id=d["id"],
            name=d["name"],
            year=d.get("year"),
            family=str(d.get("family", "") or ""),
            pos=position,
            heading_deg=heading,
            fuel_l=fuel_spec(d)["capacity"],
            damage=blank_damage(),
        )
        _vehicles[iid] = veh
    _shout("vehicle.spawned", {"instance_id": iid, "def_id": d["id"]})
    return _ok(vehicle=_vehicle_view(veh))


def despawn(instance_id: str) -> Dict[str, Any]:
    """Remove a vehicle from the sim."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        del _vehicles[veh.instance_id]
    _shout("vehicle.despawned", {"instance_id": veh.instance_id, "def_id": veh.def_id})
    return _ok(instance_id=veh.instance_id)


def get_vehicle(instance_id: str) -> Optional[Dict[str, Any]]:
    """Return one vehicle's full view dict (or None)."""
    veh = _vehicles.get(str(instance_id))
    return _vehicle_view(veh) if veh else None


def list_vehicles() -> List[Dict[str, Any]]:
    """Return full view dicts for all live vehicles."""
    return [_vehicle_view(v) for v in _vehicles.values()]


def _vehicle_view(veh: Vehicle) -> Dict[str, Any]:
    """Enrich a Vehicle with computed fields (condition, fuel %, gear)."""
    d = get_def(veh.def_id) or {}
    spec_fuel = fuel_spec(d)
    phys = physics_spec(d)
    try:
        from .vehicle_transmission import estimate_gear
        gear = estimate_gear(veh.speed_ms, d, phys["top_speed_ms"])
    except Exception:
        gear = 1
    data = veh.to_dict()
    # Backfill from the def so pre-year saves still report correctly.
    if data.get("year") is None and d.get("year") is not None:
        data["year"] = d["year"]
    if not data.get("family") and d.get("family"):
        data["family"] = d["family"]
    try:
        from .vehicle_turbo import effective_power_kw, effective_torque_nm, turbo_spec
        data["power_kw"] = round(effective_power_kw(d), 1)
        data["torque_nm"] = round(effective_torque_nm(d), 1)
        data["power_boost_pct"] = turbo_spec(d)["power_boost_pct"]
    except Exception:
        data["power_kw"] = 0.0
        data["torque_nm"] = 0.0
        data["power_boost_pct"] = 0.0
    # Engine simulator live state: throttle-based rpm estimate + coolant.
    try:
        from .vehicle_engine import engine_spec as _eng_spec
        _espec = _eng_spec(d)
        if veh.engine_on:
            data["rpm"] = round(_espec["idle_rpm"] + (_espec["redline_rpm"] -
                              _espec["idle_rpm"]) * max(0.0, min(1.0, veh.throttle)), 0)
        else:
            data["rpm"] = 0.0
        data["idle_rpm"] = _espec["idle_rpm"]
        data["redline_rpm"] = _espec["redline_rpm"]
        data["engine_source"] = _espec.get("engine_source", "sim")
        data["bsfc_gpkwh"] = round(_espec.get("bsfc_gpkwh", 0.0), 1)
    except Exception:
        data["rpm"] = 0.0
        data["idle_rpm"] = 0.0
        data["redline_rpm"] = 0.0
        data["engine_source"] = "unknown"
        data["bsfc_gpkwh"] = 0.0
    try:
        _temp = float(getattr(veh, "coolant_temp_c", _AMBIENT_C))
    except (TypeError, ValueError):
        _temp = _AMBIENT_C
    data["coolant_temp_c"] = round(_temp, 1)
    if _temp >= _OVERHEAT_C:
        data["coolant_state"] = "overheat"
    elif _temp >= 110.0:
        data["coolant_state"] = "hot"
    elif _temp >= 95.0:
        data["coolant_state"] = "warm"
    else:
        data["coolant_state"] = "ok"
    try:
        from game.core.systems.cargo import cargo_spec, loaded_totals
        totals = loaded_totals(getattr(veh, "cargo", []))
        data["cargo"] = [dict(r) for r in (getattr(veh, "cargo", []) or [])]
        data["cargo_kg"] = round(totals["weight_kg"], 1)
        data["cargo_m3"] = round(totals["volume_m3"], 2)
        data["total_mass_kg"] = round(
            physics_spec(d)["mass_kg"] + totals["weight_kg"], 1)
        data["cargo_capacity"] = cargo_spec(d)
    except Exception:
        data["cargo"] = []
        data["cargo_kg"] = 0.0
        data["cargo_m3"] = 0.0
        data["total_mass_kg"] = 0.0
        data["cargo_capacity"] = {}
    data["condition"] = round(overall_condition(veh.damage, d), 2)
    data["fuel_pct"] = round(fuel_pct(veh.fuel_l, spec_fuel["capacity"]), 2)
    data["fuel_capacity"] = spec_fuel["capacity"]
    data["fuel_unit"] = spec_fuel["unit"]
    data["speed_kmh"] = round(veh.speed_ms * 3.6, 2)
    data["gear"] = gear
    data["destroyed"] = is_destroyed(veh.damage, d)
    return data


# ---------------------------------------------------------------------------
# Inputs / engine controls
# ---------------------------------------------------------------------------

def set_input(instance_id: str, throttle: Any = None, brake: Any = None,
              steering: Any = None) -> Dict[str, Any]:
    """Set driver inputs (None = leave unchanged). Values are clamped."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        if throttle is not None:
            veh.throttle = clamp_inputs(throttle, 0, 0)["throttle"]
        if brake is not None:
            veh.brake = clamp_inputs(0, brake, 0)["brake"]
        if steering is not None:
            veh.steering = clamp_inputs(0, 0, steering)["steering"]
        return _ok(vehicle=_vehicle_view(veh))


def start_engine(instance_id: str) -> Dict[str, Any]:
    """Crank the engine (fails when starved, destroyed, or under-started).

    An undersized fitted starter (cranking_kw below what the
    displacement needs — see vehicle_engine_sim.starter_spec) refuses to
    turn the engine over. No starter block means the stock built-in,
    which always cranks.
    """
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = get_def(veh.def_id) or {}
        if is_destroyed(veh.damage, d):
            return _err("vehicle is destroyed", instance_id=veh.instance_id)
        if is_starved(veh.fuel_l):
            return _err("tank is empty — refuel first", instance_id=veh.instance_id)
        try:
            from .vehicle_engine_sim import starter_spec as _starter_spec
            crank = _starter_spec(d)
        except Exception:
            crank = {"ok": True}
        if not crank.get("ok", True):
            return _err(f"starter motor too weak ({crank.get('reason', 'undersized')})",
                         instance_id=veh.instance_id)
        veh.engine_on = True
        return _ok(vehicle=_vehicle_view(veh))


def stop_engine(instance_id: str) -> Dict[str, Any]:
    """Cut the engine (speed coasts down; inputs stay as-is)."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        veh.engine_on = False
        veh.throttle = 0.0
        return _ok(vehicle=_vehicle_view(veh))


# ---------------------------------------------------------------------------
# Damage / repair / refuel
# ---------------------------------------------------------------------------

def damage_vehicle(instance_id: str, part: str = "body", amount: float = 10.0) -> Dict[str, Any]:
    """Apply part damage (0..100 clamped). Wrecks kill the engine."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = get_def(veh.def_id) or {}
        try:
            delta = float(amount)
        except (TypeError, ValueError):
            return _err("amount must be a number")
        apply_damage(veh.damage, part or "body", delta)
        condition = overall_condition(veh.damage, d)
        destroyed = is_destroyed(veh.damage, d)
        if destroyed and veh.engine_on:
            veh.engine_on = False
    _shout("vehicle.damaged", {
        "instance_id": veh.instance_id, "part": str(part or "body"),
        "condition": round(condition, 2), "destroyed": destroyed,
    })
    if destroyed:
        _shout("vehicle.destroyed", {"instance_id": veh.instance_id, "def_id": veh.def_id})
    return _ok(vehicle=_vehicle_view(veh))


def repair_vehicle(instance_id: str, part: Optional[str] = None) -> Dict[str, Any]:
    """Repair one part (or all when part is None/empty)."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        if part is None or not str(part).strip():
            for p in list(veh.damage.keys()):
                veh.damage[p] = 0.0
            repaired = "all"
        else:
            veh.damage[str(part).strip().lower()] = 0.0
            repaired = str(part).strip().lower()
    _shout("vehicle.repaired", {"instance_id": veh.instance_id, "part": repaired})
    return _ok(vehicle=_vehicle_view(veh), repaired=repaired)


def refuel_vehicle(instance_id: str, amount_l: Optional[float] = None) -> Dict[str, Any]:
    """Refuel (default = fill to full). Amounts clamp to capacity."""
    with _lock:
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = get_def(veh.def_id) or {}
        cap = fuel_spec(d)["capacity"]
        try:
            amount = cap - veh.fuel_l if amount_l is None else float(amount_l)
        except (TypeError, ValueError):
            return _err("amount_l must be a number")
        veh.fuel_l = refuel(veh.fuel_l, amount, cap)
        return _ok(vehicle=_vehicle_view(veh), added_l=round(max(0.0, amount), 2))


# ---------------------------------------------------------------------------
# Tick — advance the whole sim by dt seconds
# ---------------------------------------------------------------------------

def tick(dt: float = 1.0) -> Dict[str, Any]:
    """Advance all vehicles by dt seconds (safe every game tick).

    Per vehicle: physics step -> fuel burn -> odometer + wear -> starvation
    and wreck handling. One bad vehicle warns and is skipped (never kills
    the whole tick).
    """
    try:
        dt_f = max(0.0, float(dt))
    except (TypeError, ValueError):
        return _err("dt must be a number")
    moved = 0
    distance_total_m = 0.0
    with _lock:
        for veh in list(_vehicles.values()):
            try:
                d = get_def(veh.def_id) or {}
                if is_destroyed(veh.damage, d):
                    veh.engine_on = False
                    veh.throttle = 0.0
                    continue
                # Starvation check BEFORE burn: an empty tank kills the crank.
                if veh.engine_on and is_starved(veh.fuel_l):
                    veh.engine_on = False
                    veh.throttle = 0.0
                    _shout("vehicle.fuel_empty", {"instance_id": veh.instance_id})
                    continue
                running = veh.engine_on and not is_starved(veh.fuel_l)
                # Turbo boost: scales accel (1.0 = NA). Computed per tick
                # from the def so a part swap applies on the next tick.
                from .vehicle_turbo import fuel_penalty_pct as _tb_penalty
                from .vehicle_turbo import power_scale as _tb_scale
                try:
                    scale = _tb_scale(d) if running else 1.0
                    penalty = _tb_penalty(d) if running else 0.0
                except Exception:
                    scale, penalty = 1.0, 0.0
                # Cargo weight: heavier pulls and stops slower
                # (mass_factor = curb / total, 1.0 = empty).
                try:
                    from game.core.systems.cargo import cargo_weight_kg as _cargo_kg
                    curb = physics_spec(d)["mass_kg"]
                    mass_factor = curb / max(curb, curb + _cargo_kg(
                        d, getattr(veh, "cargo", [])))
                except Exception:
                    mass_factor = 1.0
                new_speed, dist_m = step(
                    veh.speed_ms, veh.throttle if running else 0.0,
                    veh.brake, running, d, dt_f, power_scale=scale,
                    mass_factor=mass_factor,
                )
                veh.speed_ms = new_speed
                if dist_m > 0:
                    veh.pos = list(move_pos(tuple(veh.pos), veh.heading_deg, dist_m))
                    veh.odometer_km += dist_m / 1000.0
                    distance_total_m += dist_m
                    moved += 1
                    # Light per-km wear across all tracked parts.
                    wear = _DEFAULTS["tick_wear_per_km"] * (dist_m / 1000.0)
                    if wear > 0:
                        for p in list(veh.damage.keys()):
                            veh.damage[p] = max(0.0, min(100.0, veh.damage[p] + wear))
                # Steering needs speed (see controller helper).
                veh.heading_deg = heading_after_steer(
                    veh.heading_deg, veh.steering, veh.speed_ms, dt_f)
                # Fuel burn AFTER movement (this tick's throttle, plus
                # turbo thirst).
                if running:
                    rate = fuel_rate_l_per_h(d, veh.throttle, True,
                                             fuel_penalty_pct=penalty)
                    veh.fuel_l = consume(veh.fuel_l, rate, dt_f)
                    if is_starved(veh.fuel_l):
                        veh.engine_on = False
                        veh.throttle = 0.0
                        _shout("vehicle.fuel_empty", {"instance_id": veh.instance_id})
                # Coolant thermal integration (engine simulator model):
                # waste heat = fuel thermal - brake power, ~32% to
                # coolant; the radiator rejects it (see cooling_spec).
                # Sustained overheat cooks the engine block.
                try:
                    from .vehicle_turbo import effective_power_kw as _eff_kw
                    _rated_kw = _eff_kw(d)
                except Exception:
                    _rated_kw = 0.0
                try:
                    _eng = d.get("engine", {}) if isinstance(d, dict) else {}
                    _fuel = _fuel_props((_eng.get("fuel_type", "petrol")
                                         if isinstance(_eng, dict) else "petrol"))
                    _burn_rate = fuel_rate_l_per_h(
                        d, veh.throttle if running else 0.0, running,
                        fuel_penalty_pct=penalty if running else 0.0)
                    _thermal_kw = (_burn_rate / 3600.0 * _fuel["rho_kg_L"] *
                                   _fuel["lhv_J_kg"] / 1000.0)
                    _brake_kw = _rated_kw * (veh.throttle if running else 0.0)
                    _heat_kw = _COOLANT_SHARE * max(0.0, _thermal_kw - _brake_kw)
                    _prev_temp = veh.coolant_temp_c
                    veh.coolant_temp_c = _coolant_step(
                        veh.coolant_temp_c, _heat_kw, d, dt_f,
                        engine_damage=veh.damage.get("engine", 0.0))
                    if veh.coolant_temp_c >= _OVERHEAT_C:
                        if _prev_temp < _OVERHEAT_C:
                            _shout("vehicle.overheated", {
                                "instance_id": veh.instance_id,
                                "coolant_temp_c": round(veh.coolant_temp_c, 1),
                            })
                        # ~9 damage points per minute of sustained overheat.
                        veh.damage["engine"] = max(
                            0.0, min(100.0, veh.damage.get("engine", 0.0) +
                                     0.15 * dt_f))
                        if is_destroyed(veh.damage, d) and veh.engine_on:
                            veh.engine_on = False
                            veh.throttle = 0.0
                            _shout("vehicle.destroyed", {
                                "instance_id": veh.instance_id,
                                "def_id": veh.def_id})
                except Exception as e:
                    _warn(f"vehicle_system thermal step failed for "
                          f"{veh.instance_id}: {e}")
            except Exception as e:
                _warn(f"vehicle_system tick failed for {veh.instance_id}: {e}")
                continue
    return _ok(moved=moved, distance_m=round(distance_total_m, 3),
               live=len(_vehicles), dt=dt_f)


def reset() -> None:
    """Wipe live vehicles. Def XML cache stays loaded."""
    with _lock:
        _vehicles.clear()


def _reset_for_tests() -> None:
    """Test isolation: runtime + reload XML so tests see the real data files."""
    from .vehicle_parts import _reset_for_tests as _reset_parts_for_tests
    _reset_parts_for_tests()
    try:
        from game.core.systems.cargo import _reset_for_tests as _reset_cargo
        _reset_cargo()
    except ImportError:
        pass
    reset()
    load_vehicle_defs(force=True)


# ---------------------------------------------------------------------------
# Save / load (provider key "vehicle_sim"; live inputs persist as-is)
# ---------------------------------------------------------------------------

def _save_vehicle_sim() -> Dict[str, Any]:
    with _lock:
        return {"vehicles": [v.to_dict() for v in _vehicles.values()]}


def _load_vehicle_sim(state: Any) -> None:
    if not isinstance(state, dict):
        _warn(f"vehicle_sim load: expected dict, got {type(state).__name__}")
        return
    _ensure_defs()
    rows = state.get("vehicles", [])
    if not isinstance(rows, list):
        _warn("vehicle_sim load: vehicles is not a list, skipped")
        return
    reset()
    for row in rows:
        if not isinstance(row, dict):
            _warn("vehicle_sim load: skipping corrupt vehicle row")
            continue
        try:
            veh = Vehicle.from_dict(row)
        except Exception as e:
            _warn(f"vehicle_sim load: skipping corrupt vehicle: {e}")
            continue
        if not veh.instance_id:
            _warn("vehicle_sim load: skipping vehicle with no instance_id")
            continue
        if veh.instance_id in _vehicles:
            _warn(f"vehicle_sim load: duplicate instance '{veh.instance_id}', skipped")
            continue
        if get_def(veh.def_id) is None:
            _warn(f"vehicle_sim load: unknown def '{veh.def_id}', kept anyway")
        # Clamp fuel to the CURRENT def capacity (defs may have changed).
        d = get_def(veh.def_id)
        if d is not None:
            veh.fuel_l = max(0.0, min(veh.fuel_l, fuel_spec(d)["capacity"]))
        _vehicles[veh.instance_id] = veh


try:
    from game.core.systems.save_registry import register_save_provider as _reg
    _reg("vehicle_sim", _save_vehicle_sim, _load_vehicle_sim)
except Exception:
    pass


# ---------------------------------------------------------------------------
# Dashboard / REPL commands
# ---------------------------------------------------------------------------

@command("vehicle.list_defs", "List drivable vehicle defs (data/vehicles/, filter by family/category)", category="player")
def cmd_list_defs(family: str = "", category: str = "") -> Dict[str, Any]:
    defs = list_defs(family=family or None, category=category or None)
    return _ok(defs=defs, count=len(defs))


@command("vehicle.list_families", "List vehicle lines and their model years", category="player")
def cmd_list_families() -> Dict[str, Any]:
    families = list_families()
    return _ok(families=families, count=len(families))


@command("vehicle.compatible_parts", "List parts of a kind fitting a vehicle (mod-shop query)", category="player")
def cmd_compatible_parts(def_id: str = "", instance_id: str = "",
                         ptype: str = "turbo", type: str = "") -> Dict[str, Any]:
    """What fits? Resolves the def via instance_id or def_id, then filters
    the catalog by the generic fits_* system (engine part + family context)."""
    d: Optional[Dict[str, Any]] = None
    if instance_id and str(instance_id).strip():
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = get_def(veh.def_id)
    elif def_id and str(def_id).strip():
        d = get_def(str(def_id))
    if d is None:
        return _err("provide def_id or instance_id (see vehicle.list_defs)")
    kind = (ptype or type or "turbo").strip().lower() or "turbo"
    try:
        from .vehicle_parts import compatible_parts as _compat
        parts = _compat(kind, engine=d.get("engine_part") or "",
                        family=d.get("family") or "")
    except Exception as e:
        return _err(f"compatibility query failed: {e}")
    return _ok(def_id=d["id"], ptype=kind, parts=parts, count=len(parts))


@command("vehicle.spawn", "Spawn a vehicle by def id (full tank, engine off)", category="player")
def cmd_spawn(def_id: str, pos: Any = None, heading_deg: float = 0.0) -> Dict[str, Any]:
    return spawn(def_id, pos=pos, heading_deg=heading_deg)


SUB_PART_BLOCKS = ("starter", "crankshaft", "injectors", "pistons", "radiator")


@command("vehicle.engine_info", "Full engine simulator report + fitted sub-parts", category="player")
def cmd_engine_info(def_id: str = "", instance_id: str = "") -> Dict[str, Any]:
    """Simulator report for a def (or a live instance): ratings, RPM and
    fuel figures, torque curve, coolant/starter state, and which
    sub-component parts are fitted (the mod-shop view of one engine)."""
    from .vehicle_engine import engine_sim_report
    from .vehicle_turbo import effective_power_kw, effective_torque_nm
    d: Optional[Dict[str, Any]] = None
    live: Optional[Dict[str, Any]] = None
    if instance_id and str(instance_id).strip():
        veh = _vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = get_def(veh.def_id)
        live = _vehicle_view(veh)
    elif def_id and str(def_id).strip():
        d = get_def(str(def_id))
    if d is None:
        return _err("provide def_id or instance_id (see vehicle.list_defs)")
    try:
        report = engine_sim_report(d)
    except Exception as e:
        return _err(f"engine sim failed: {e}")
    try:
        report["effective_power_kw"] = round(effective_power_kw(d), 1)
        report["effective_torque_nm"] = round(effective_torque_nm(d), 1)
    except Exception:
        report["effective_power_kw"] = report.get("power_kw", 0.0)
        report["effective_torque_nm"] = report.get("torque_nm", 0.0)
    fitted = {}
    for block in SUB_PART_BLOCKS:
        fitted[block] = d.get(block + "_part")
    report["fitted_sub_parts"] = fitted
    report["def_id"] = d["id"]
    if live is not None:
        report["live"] = {"instance_id": live["instance_id"],
                          "rpm": live.get("rpm", 0.0),
                          "coolant_temp_c": live.get("coolant_temp_c", 0.0),
                          "coolant_state": live.get("coolant_state", "ok"),
                          "engine_on": live.get("engine_on", False)}
    return _ok(engine=report)


@command("vehicle.despawn", "Remove a spawned vehicle", category="dev")
def cmd_despawn(instance_id: str) -> Dict[str, Any]:
    return despawn(instance_id)


@command("vehicle.get", "Get one vehicle's state", category="player")
def cmd_get(instance_id: str) -> Dict[str, Any]:
    data = get_vehicle(instance_id)
    if data is None:
        return _err(f"unknown vehicle '{instance_id}'")
    return _ok(vehicle=data)


@command("vehicle.list", "List all live vehicles", category="player")
def cmd_list() -> Dict[str, Any]:
    vehicles = list_vehicles()
    return _ok(vehicles=vehicles, count=len(vehicles))


@command("vehicle.input", "Set throttle/brake/steering (clamped)", category="player")
def cmd_input(instance_id: str, throttle: Any = None, brake: Any = None,
              steering: Any = None) -> Dict[str, Any]:
    return set_input(instance_id, throttle=throttle, brake=brake, steering=steering)


@command("vehicle.start", "Start a vehicle's engine", category="player")
def cmd_start(instance_id: str) -> Dict[str, Any]:
    return start_engine(instance_id)


@command("vehicle.stop", "Stop a vehicle's engine", category="player")
def cmd_stop(instance_id: str) -> Dict[str, Any]:
    return stop_engine(instance_id)


@command("vehicle.tick", "Advance the vehicle sim by dt seconds", category="player")
def cmd_tick(dt: float = 1.0) -> Dict[str, Any]:
    return tick(dt)


@command("vehicle.damage", "Damage a vehicle part (0..100)", category="player")
def cmd_damage(instance_id: str, part: str = "body", amount: float = 10.0) -> Dict[str, Any]:
    return damage_vehicle(instance_id, part=part, amount=amount)


@command("vehicle.repair", "Repair one part (or all when omitted)", category="player")
def cmd_repair(instance_id: str, part: str = "") -> Dict[str, Any]:
    return repair_vehicle(instance_id, part=part or None)


@command("vehicle.refuel", "Refuel (default fills to full)", category="player")
def cmd_refuel(instance_id: str, amount_l: Any = None) -> Dict[str, Any]:
    return refuel_vehicle(instance_id, amount_l=amount_l)


@command("vehicle.reset", "Despawn all vehicles (dev)", category="dev")
def cmd_reset() -> Dict[str, Any]:
    reset()
    return _ok()


__all__ = [
    "load_vehicle_defs", "get_def", "list_defs", "list_families", "get_defaults",
    "spawn", "despawn", "get_vehicle", "list_vehicles",
    "set_input", "start_engine", "stop_engine",
    "damage_vehicle", "repair_vehicle", "refuel_vehicle",
    "tick", "reset",
    "_save_vehicle_sim", "_load_vehicle_sim",
    "_reset_for_tests",
]
