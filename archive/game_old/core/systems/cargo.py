"""MTT Cargo system — what fits in which truck, and how heavy it gets.

Data lives under data/cargo/ (one folder per category, one file per cargo,
plus definitions.xml with the volume kinds). Nothing hardcoded here.

Model (kept simple for the future delivery-job system):
- Cargo classes: "unit" (counted, has dimensions), "bulk_solid" and
  "bulk_liquid" (measured in m3, density converts to weight).
- Volume kinds: flatbed/box take units; tipper takes bulk solids;
  tanker takes bulk liquids (allows="..." in definitions.xml).
- Vehicles declare one <cargo> block: volume kind + capacity_m3 + max_kg
  + bed dims. The limit is whichever binds first (weight or space), and
  units must additionally fit the bed footprint.
- Loaded cargo lives on the Vehicle (persists in vehicle_sim saves) as
  [{"cargo_id":..., "amount":...}] (m3 for bulk, count for units).
- Total cargo weight scales acceleration/braking via physics mass_factor.

Job-system hooks (delivery jobs arrive later, no job code here): loads are
queryable per instance (get_loaded), weights/volumes are computed helpers,
and cargo.loaded / cargo.unloaded bus events carry everything a job ledger
needs (instance, cargo, amount, weight, volume).

Commands: cargo.list, cargo.info, cargo.volumes, vehicle.load,
vehicle.unload, vehicle.cargo.
"""

from __future__ import annotations

import threading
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

# game/core/systems/cargo.py -> parents[3] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[3]
_DEFAULT_DIR = _PROJECT_ROOT / "data" / "cargo"
_DEFINITIONS_XML = _DEFAULT_DIR / "definitions.xml"

# Physical classes a cargo can be (derived from its <bulk>/<unit> child).
CLASSES = ("unit", "bulk_solid", "bulk_liquid")

_lock = threading.RLock()

# cargo_id (lower) -> cargo dict
_CARGO: Dict[str, Dict[str, Any]] = {}
# volume_id (lower) -> volume dict
_VOLUMES: Dict[str, Dict[str, Any]] = {}
_LOADED_PATH: Optional[str] = None


def _ok(**kwargs) -> Dict[str, Any]:
    return {"status": "success", **kwargs}


def _err(message: str, **kwargs) -> Dict[str, Any]:
    return {"status": "error", "message": message, **kwargs}


def _shout(topic: str, payload: Dict[str, Any]) -> None:
    """Bus emit that can never break cargo logic."""
    try:
        _bus_emit(topic, payload, source="cargo")
    except Exception:
        pass


def _f(value: Any, default: float = 0.0) -> float:
    try:
        return float(value)
    except (TypeError, ValueError):
        return float(default)


def _spec(el: Optional[ET.Element]) -> Dict[str, Any]:
    """Attributes as number-or-str dict (same shape as vehicle blocks)."""
    out: Dict[str, Any] = {}
    if el is None:
        return out
    for k, v in (el.attrib or {}).items():
        txt = (v or "").strip()
        try:
            out[k] = int(txt) if txt and "." not in txt else float(txt)
        except (TypeError, ValueError):
            out[k] = txt
    return out


# ---------------------------------------------------------------------------
# Loading (data-driven, graceful)
# ---------------------------------------------------------------------------

def _parse_cargo_el(c: ET.Element, source: str) -> Optional[tuple]:
    """Parse one <cargo> element (None = skip). Exactly one of bulk/unit."""
    cid = (c.get("id") or "").strip()
    if not cid:
        _warn(f"{source}: cargo missing id, skipped")
        return None
    bulk_el, unit_el = c.find("bulk"), c.find("unit")
    has_bulk = bulk_el is not None
    has_unit = unit_el is not None
    if has_bulk == has_unit:  # neither or both
        _warn(f"{source}: cargo '{cid}' needs exactly one of "
              f"<bulk>/<unit>, skipped")
        return None
    desc_el = c.find("description")
    if has_bulk:
        state = (bulk_el.get("state") or "solid").strip().lower()
        if state not in ("solid", "liquid"):
            _warn(f"{source}: cargo '{cid}' has unknown bulk state "
                  f"'{state}', skipped")
            return None
        klass = f"bulk_{state}"
        detail = _spec(bulk_el)
    else:
        klass = "unit"
        detail = _spec(unit_el)
    cargo = {
        "id": cid,
        "name": (c.get("name") or cid).strip(),
        "category": (c.get("category") or "").strip(),
        "class": klass,
        "detail": detail,
        "description": ((desc_el.text or "").strip()
                        if desc_el is not None else ""),
        "source": source,
    }
    return (cid.lower(), cargo)


def load_cargo_types(path: Optional[str] = None, force: bool = False) -> Dict[str, Dict[str, Any]]:
    """Load cargo types + volume kinds. Cached until force=True or new path.

    ``path`` may be the data/cargo/ directory or a single cargo file.
    One corrupt file warns + skips; the rest still load.
    """
    global _LOADED_PATH
    base = Path(path) if path else _DEFAULT_DIR
    resolved = str(base.resolve()) if base.exists() else str(base)
    if not force and _CARGO and _LOADED_PATH == resolved:
        return dict(_CARGO)
    cargo: Dict[str, Dict[str, Any]] = {}
    volumes: Dict[str, Dict[str, Any]] = {}
    if base.is_dir():
        defs_file = base / "definitions.xml"
        if defs_file.exists():
            try:
                root = ET.parse(str(defs_file)).getroot()
                vols_el = root.find("cargo_volumes")
                if vols_el is not None:
                    for vol in vols_el.findall("volume"):
                        vid = (vol.get("id") or "").strip()
                        if not vid:
                            _warn("cargo definitions.xml: volume missing id, skipped")
                            continue
                        allows = [a.strip().lower()
                                  for a in str(vol.get("allows") or "").split()
                                  if a.strip()]
                        bad = [a for a in allows if a not in CLASSES]
                        if bad:
                            _warn(f"cargo definitions.xml: volume '{vid}' allows "
                                  f"unknown classes {bad}, dropped")
                            allows = [a for a in allows if a in CLASSES]
                        volumes[vid.lower()] = {
                            "id": vid,
                            "name": (vol.get("name") or vid).strip(),
                            "allows": allows,
                        }
            except Exception as e:
                _warn(f"cargo: could not parse '{defs_file}': {e}")
        for xml_file in sorted(base.rglob("*.xml")):
            if xml_file.name.lower() == "definitions.xml":
                continue
            try:
                root = ET.parse(str(xml_file)).getroot()
            except Exception as e:
                _warn(f"cargo: could not parse '{xml_file}': {e}")
                continue
            rows = [root] if root.tag == "cargo" else root.findall("cargo")
            if not rows:
                _warn(f"cargo: '{xml_file.name}' has no <cargo>, skipped")
                continue
            for c in rows:
                item = _parse_cargo_el(c, xml_file.name)
                if item is None:
                    continue
                if item[0] in cargo:
                    _warn(f"cargo: duplicate cargo id '{item[1]['id']}', overwriting")
                cargo[item[0]] = item[1]
    elif base.is_file():
        try:
            root = ET.parse(str(base)).getroot()
        except Exception as e:
            _warn(f"cargo: could not parse '{base}': {e}")
            return dict(_CARGO)
        rows = [root] if root.tag == "cargo" else root.findall("cargo")
        for c in rows:
            item = _parse_cargo_el(c, base.name)
            if item is not None:
                cargo[item[0]] = item[1]
    else:
        _warn(f"cargo: path not found '{base}', keeping previous cargo")
        return dict(_CARGO)
    if not cargo:
        _warn(f"cargo: no cargo parsed from '{base}', keeping previous cargo")
        return dict(_CARGO)
    with _lock:
        _CARGO.clear()
        _CARGO.update(cargo)
        _VOLUMES.clear()
        _VOLUMES.update(volumes)
    _LOADED_PATH = resolved
    return dict(_CARGO)


def ensure_cargo_loaded() -> Dict[str, Dict[str, Any]]:
    """Load defaults only when empty (never clobbers a custom path)."""
    if not _CARGO:
        load_cargo_types()
    return dict(_CARGO)


def get_cargo(cargo_id: str) -> Optional[Dict[str, Any]]:
    """One cargo dict (or None). Never raises on bad input."""
    ensure_cargo_loaded()
    if not isinstance(cargo_id, str) or not cargo_id.strip():
        return None
    return _CARGO.get(cargo_id.strip().lower())


def list_cargo(category: Optional[str] = None,
               klass: Optional[str] = None) -> List[Dict[str, Any]]:
    """Catalog summaries, optionally filtered (AND)."""
    ensure_cargo_loaded()
    out = []
    for c in _CARGO.values():
        if category is not None and str(category).strip() != "":
            if c["category"].lower() != str(category).strip().lower():
                continue
        if klass is not None and str(klass).strip() != "":
            if c["class"] != str(klass).strip().lower():
                continue
        out.append({
            "id": c["id"], "name": c["name"], "category": c["category"],
            "class": c["class"], "description": c["description"],
        })
    return sorted(out, key=lambda x: x["id"])


def get_volume(volume_id: str) -> Optional[Dict[str, Any]]:
    """One volume-kind dict (or None)."""
    ensure_cargo_loaded()
    if not isinstance(volume_id, str) or not volume_id.strip():
        return None
    return _VOLUMES.get(volume_id.strip().lower())


def list_volumes() -> List[Dict[str, Any]]:
    """All volume kinds (flatbed/box/tipper/tanker, ...)."""
    ensure_cargo_loaded()
    return sorted(
        [{"id": v["id"], "name": v["name"], "allows": list(v["allows"])}
         for v in _VOLUMES.values()],
        key=lambda x: x["id"])


def reset() -> None:
    """Wipe the registry (reloads lazily on next access)."""
    with _lock:
        _CARGO.clear()
        _VOLUMES.clear()


def _reset_for_tests() -> None:
    """Test isolation: wipe + reload defaults."""
    reset()
    load_cargo_types(force=True)


# ---------------------------------------------------------------------------
# Cargo math (pure: weight/volume per amount)
# ---------------------------------------------------------------------------

def weight_for(cargo_id: str, amount: float) -> float:
    """Weight in kg for an amount (m3 bulk, count units). 0 when unknown."""
    c = get_cargo(cargo_id)
    if c is None:
        return 0.0
    try:
        amt = max(0.0, float(amount))
    except (TypeError, ValueError):
        return 0.0
    if c["class"] == "unit":
        return amt * max(0.0, _f(c["detail"].get("weight_kg", 0.0)))
    return amt * max(0.0, _f(c["detail"].get("density_kg_per_m3", 0.0)))


def volume_for(cargo_id: str, amount: float) -> float:
    """Volume in m3 for an amount (bulk m3 as-is, units L*W*H each)."""
    c = get_cargo(cargo_id)
    if c is None:
        return 0.0
    try:
        amt = max(0.0, float(amount))
    except (TypeError, ValueError):
        return 0.0
    if c["class"] != "unit":
        return amt
    d = c["detail"]
    return amt * max(0.0, _f(d.get("length_m", 0.0))) \
        * max(0.0, _f(d.get("width_m", 0.0))) \
        * max(0.0, _f(d.get("height_m", 0.0)))


def unit_dims(cargo_id: str) -> Optional[Dict[str, float]]:
    """Length/width/height in m for units (None for bulk)."""
    c = get_cargo(cargo_id)
    if c is None or c["class"] != "unit":
        return None
    d = c["detail"]
    return {"length_m": max(0.0, _f(d.get("length_m", 0.0))),
            "width_m": max(0.0, _f(d.get("width_m", 0.0))),
            "height_m": max(0.0, _f(d.get("height_m", 0.0)))}


# ---------------------------------------------------------------------------
# Vehicle capacity (reads the vehicle's <cargo> block)
# ---------------------------------------------------------------------------

def cargo_spec(vehicle_def: Dict[str, Any]) -> Dict[str, Any]:
    """Capacity block of a vehicle def (zeros/None when it hauls nothing)."""
    raw = vehicle_def.get("cargo", {}) if isinstance(vehicle_def, dict) else {}
    if not isinstance(raw, dict):
        raw = {}
    return {
        "volume": str(raw.get("volume") or "").strip().lower() or None,
        "capacity_m3": max(0.0, _f(raw.get("capacity_m3", 0.0))),
        "max_kg": max(0.0, _f(raw.get("max_kg", 0.0))),
        "bed_length_m": max(0.0, _f(raw.get("bed_length_m", 0.0))),
        "bed_width_m": max(0.0, _f(raw.get("bed_width_m", 0.0))),
        "bed_height_m": max(0.0, _f(raw.get("bed_height_m", 0.0))),
    }


def has_capacity(vehicle_def: Dict[str, Any]) -> bool:
    """True when the vehicle can carry anything at all."""
    spec = cargo_spec(vehicle_def)
    return bool(spec["volume"]) and spec["capacity_m3"] > 0 and spec["max_kg"] > 0


def loaded_totals(loaded: List[Dict[str, Any]]) -> Dict[str, float]:
    """Summed weight/volume over a load list (unknown ids count 0)."""
    weight = volume = 0.0
    for row in loaded or []:
        if not isinstance(row, dict):
            continue
        weight += weight_for(row.get("cargo_id", ""), row.get("amount", 0))
        volume += volume_for(row.get("cargo_id", ""), row.get("amount", 0))
    return {"weight_kg": weight, "volume_m3": volume}


def cargo_weight_kg(vehicle_def: Dict[str, Any],
                    loaded: List[Dict[str, Any]]) -> float:
    """Total cargo weight for physics + views."""
    return loaded_totals(loaded)["weight_kg"]


def can_load(vehicle_def: Dict[str, Any], loaded: List[Dict[str, Any]],
             cargo_id: str, amount: float) -> Dict[str, Any]:
    """Check a load without doing it. {ok, reason, weight_kg, volume_m3}."""
    spec = cargo_spec(vehicle_def)
    if not has_capacity(vehicle_def):
        return {"ok": False, "reason": "no cargo capacity", "weight_kg": 0.0,
                "volume_m3": 0.0}
    c = get_cargo(cargo_id)
    if c is None:
        return {"ok": False, "reason": f"unknown cargo '{cargo_id}'",
                "weight_kg": 0.0, "volume_m3": 0.0}
    try:
        amt = float(amount)
    except (TypeError, ValueError):
        return {"ok": False, "reason": "amount must be a number",
                "weight_kg": 0.0, "volume_m3": 0.0}
    if not amt > 0:
        return {"ok": False, "reason": "amount must be > 0",
                "weight_kg": 0.0, "volume_m3": 0.0}
    if c["class"] == "unit" and abs(amt - round(amt)) > 1e-9:
        return {"ok": False, "reason": "units load by whole count",
                "weight_kg": 0.0, "volume_m3": 0.0}
    volume = get_volume(spec["volume"] or "")
    if volume is None:
        return {"ok": False, "reason": f"unknown volume kind "
                                       f"'{spec['volume']}'",
                "weight_kg": 0.0, "volume_m3": 0.0}
    if c["class"] not in volume["allows"]:
        return {"ok": False,
                "reason": f"{volume['name']} takes {volume['allows'] or 'nothing'} "
                          f"(not {c['class']})",
                "weight_kg": 0.0, "volume_m3": 0.0}
    if c["class"] == "unit":
        dims = unit_dims(cargo_id) or {}
        if spec["bed_length_m"] <= 0 or spec["bed_width_m"] <= 0:
            return {"ok": False, "reason": "no bed dimensions for units",
                    "weight_kg": 0.0, "volume_m3": 0.0}
        if dims["length_m"] > spec["bed_length_m"] + 1e-9:
            return {"ok": False,
                    "reason": f"too long ({dims['length_m']}m > "
                              f"{spec['bed_length_m']}m bed)",
                    "weight_kg": 0.0, "volume_m3": 0.0}
        if dims["width_m"] > spec["bed_width_m"] + 1e-9:
            return {"ok": False,
                    "reason": f"too wide ({dims['width_m']}m > "
                              f"{spec['bed_width_m']}m bed)",
                    "weight_kg": 0.0, "volume_m3": 0.0}
        if spec["bed_height_m"] > 0 and dims["height_m"] > spec["bed_height_m"] + 1e-9:
            return {"ok": False,
                    "reason": f"too tall ({dims['height_m']}m > "
                              f"{spec['bed_height_m']}m)",
                    "weight_kg": 0.0, "volume_m3": 0.0}
    add_w, add_v = weight_for(cargo_id, amt), volume_for(cargo_id, amt)
    totals = loaded_totals(loaded)
    if totals["volume_m3"] + add_v > spec["capacity_m3"] + 1e-9:
        return {"ok": False,
                "reason": f"no space ({totals['volume_m3'] + add_v:.1f}m3 > "
                          f"{spec['capacity_m3']:.1f}m3)",
                "weight_kg": add_w, "volume_m3": add_v}
    if totals["weight_kg"] + add_w > spec["max_kg"] + 1e-9:
        return {"ok": False,
                "reason": f"too heavy ({totals['weight_kg'] + add_w:.0f}kg > "
                          f"{spec['max_kg']:.0f}kg)",
                "weight_kg": add_w, "volume_m3": add_v}
    return {"ok": True, "reason": "fits", "weight_kg": add_w, "volume_m3": add_v}


def _rows_of(loaded: List[Dict[str, Any]]) -> List[Dict[str, Any]]:
    """Cleaned copy of a load list (amounts coerced, junk dropped)."""
    out = []
    for row in loaded or []:
        if not isinstance(row, dict):
            continue
        cid = str(row.get("cargo_id", "") or "")
        try:
            amt = float(row.get("amount", 0))
        except (TypeError, ValueError):
            continue
        if cid and amt > 0:
            out.append({"cargo_id": cid, "amount": amt})
    return out


def add_to_load(loaded: List[Dict[str, Any]], cargo_id: str,
                amount: float) -> List[Dict[str, Any]]:
    """Return a new load list with cargo added (merges same-id rows)."""
    rows = _rows_of(loaded)
    for row in rows:
        if row["cargo_id"].lower() == str(cargo_id).strip().lower():
            row["amount"] += float(amount)
            return rows
    rows.append({"cargo_id": str(cargo_id).strip(), "amount": float(amount)})
    return rows


def remove_from_load(loaded: List[Dict[str, Any]], cargo_id: str,
                     amount: float) -> Optional[List[Dict[str, Any]]]:
    """Return a new load list with cargo removed, or None if not enough."""
    rows = _rows_of(loaded)
    want = float(amount)
    have = sum(r["amount"] for r in rows
               if r["cargo_id"].lower() == str(cargo_id).strip().lower())
    if have + 1e-9 < want:
        return None
    left = want
    out = []
    for row in rows:
        if row["cargo_id"].lower() != str(cargo_id).strip().lower():
            out.append(row)
            continue
        if left <= 0:
            out.append(row)
            continue
        take = min(row["amount"], left)
        row["amount"] -= take
        left -= take
        if row["amount"] > 1e-9:
            out.append(row)
    return out


# ---------------------------------------------------------------------------
# Instance ops (vehicle registry touched lazily to avoid import cycles)
# ---------------------------------------------------------------------------

def _vehicle_api():
    from game.core.systems.vehicles import vehicle_system as vs
    return vs


def get_loaded(instance_id: str) -> Optional[List[Dict[str, Any]]]:
    """Load list for an instance (None when unknown). Job-system query."""
    vs = _vehicle_api()
    veh = vs._vehicles.get(str(instance_id))
    if veh is None:
        return None
    return [dict(r) for r in _rows_of(getattr(veh, "cargo", []))]


def load(instance_id: str, cargo_id: str, amount: float) -> Dict[str, Any]:
    """Load cargo onto a vehicle (validates class/space/weight/dims)."""
    vs = _vehicle_api()
    with vs._lock:
        veh = vs._vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        d = vs.get_def(veh.def_id) or {}
        check = can_load(d, getattr(veh, "cargo", []), cargo_id, amount)
        if not check["ok"]:
            return _err(check["reason"], instance_id=veh.instance_id,
                        cargo_id=cargo_id)
        veh.cargo = add_to_load(getattr(veh, "cargo", []), cargo_id, amount)
        view = vs._vehicle_view(veh)
    _shout("cargo.loaded", {"instance_id": veh.instance_id,
                            "def_id": veh.def_id, "cargo_id": str(cargo_id),
                            "amount": float(amount),
                            "weight_kg": round(check["weight_kg"], 1),
                            "volume_m3": round(check["volume_m3"], 2)})
    return _ok(vehicle=view, loaded=view["cargo"],
               weight_kg=round(check["weight_kg"], 1))


def unload(instance_id: str, cargo_id: str, amount: float) -> Dict[str, Any]:
    """Unload cargo (fails when the vehicle doesn't hold that much)."""
    vs = _vehicle_api()
    try:
        amt = float(amount)
    except (TypeError, ValueError):
        return _err("amount must be a number")
    if not amt > 0:
        return _err("amount must be > 0")
    with vs._lock:
        veh = vs._vehicles.get(str(instance_id))
        if veh is None:
            return _err(f"unknown vehicle '{instance_id}'")
        new_load = remove_from_load(getattr(veh, "cargo", []), cargo_id, amt)
        if new_load is None:
            return _err(f"not loaded: '{cargo_id}'", instance_id=veh.instance_id)
        veh.cargo = new_load
        view = vs._vehicle_view(veh)
    _shout("cargo.unloaded", {"instance_id": veh.instance_id,
                              "def_id": veh.def_id, "cargo_id": str(cargo_id),
                              "amount": amt,
                              "weight_kg": round(weight_for(cargo_id, amt), 1),
                              "volume_m3": round(volume_for(cargo_id, amt), 2)})
    return _ok(vehicle=view, loaded=view["cargo"])


# ---------------------------------------------------------------------------
# Commands
# ---------------------------------------------------------------------------

@command("cargo.list", "List cargo types (filter by category/class)", category="player")
def cmd_list(category: str = "", klass: str = "", cls: str = "") -> Dict[str, Any]:
    kinds = list_cargo(category=category or None, klass=(klass or cls) or None)
    return _ok(cargo=kinds, count=len(kinds))


@command("cargo.info", "Show one cargo type + its specs", category="player")
def cmd_info(cargo_id: str) -> Dict[str, Any]:
    c = get_cargo(cargo_id)
    if c is None:
        return _err(f"unknown cargo '{cargo_id}' (see cargo.list)")
    return _ok(cargo={"id": c["id"], "name": c["name"],
                      "category": c["category"], "class": c["class"],
                      "description": c["description"], "spec": dict(c["detail"]),
                      "source": c["source"]})


@command("cargo.volumes", "List cargo volume kinds (flatbed/tipper/...)",
         category="player")
def cmd_volumes() -> Dict[str, Any]:
    volumes = list_volumes()
    return _ok(volumes=volumes, count=len(volumes))


@command("vehicle.load", "Load cargo onto a vehicle (checks class/space/weight/dims)",
         category="player")
def cmd_load(instance_id: str, cargo_id: str, amount: float) -> Dict[str, Any]:
    try:
        amt = float(amount)
    except (TypeError, ValueError):
        return _err("amount must be a number")
    return load(str(instance_id), str(cargo_id), amt)


@command("vehicle.unload", "Unload cargo from a vehicle", category="player")
def cmd_unload(instance_id: str, cargo_id: str, amount: float) -> Dict[str, Any]:
    try:
        amt = float(amount)
    except (TypeError, ValueError):
        return _err("amount must be a number")
    return unload(str(instance_id), str(cargo_id), amt)


@command("vehicle.cargo", "Show what a vehicle carries + capacity", category="player")
def cmd_cargo(instance_id: str) -> Dict[str, Any]:
    vs = _vehicle_api()
    veh = vs._vehicles.get(str(instance_id))
    if veh is None:
        return _err(f"unknown vehicle '{instance_id}'")
    d = vs.get_def(veh.def_id) or {}
    totals = loaded_totals(getattr(veh, "cargo", []))
    return _ok(instance_id=veh.instance_id, loaded=get_loaded(veh.instance_id),
               totals={k: round(v, 2) for k, v in totals.items()},
               capacity=cargo_spec(d))


__all__ = [
    "CLASSES",
    "load_cargo_types", "ensure_cargo_loaded",
    "get_cargo", "list_cargo", "get_volume", "list_volumes",
    "weight_for", "volume_for", "unit_dims",
    "cargo_spec", "has_capacity", "loaded_totals", "cargo_weight_kg",
    "can_load", "add_to_load", "remove_from_load",
    "get_loaded", "load", "unload",
    "reset", "_reset_for_tests",
]
