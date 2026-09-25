"""MTT Vehicle Parts registry — every part gets its own XML file.

Layout (mirrors data/vehicles/ family folders):

    data/vehicle_parts/<manufacturer>/<PartFile>.xml, e.g.
    data/vehicle_parts/volvo/D13B.xml
    data/vehicle_parts/torqueworks/TW9X.xml   # aftermarket, fits anything

One file = one part, grouped in sub-tier folders (depth never matters):

    data/vehicle_parts/volvo/engines/D13B.xml
    data/vehicle_parts/volvo/turbos/TB_K24.xml
    data/vehicle_parts/torqueworks/engines/TW9X.xml   # aftermarket

Root is always <part>:

    <part id="D13B" type="engine" manufacturer="volvo" name="Volvo D13B">
        <description>...</description>
        <engine displacement_cc="12800" cylinders="6" compression_ratio="17.5"
                power_kw="340" torque_nm="2500" idle_rpm="600"
                redline_rpm="2100" fuel_per_hour_full="36.0" fuel_type="diesel" />
    </part>

Rules (all graceful, nothing ever raises on bad data):
- ``id`` is required (falls back to the file stem, e.g. D13B.xml -> D13B).
- ``type`` is one of PART_TYPES (unknown types warn but still load, so new
  part kinds never need a code change first).
- ``manufacturer`` defaults to the top folder name when omitted
  (data/vehicle_parts/<manufacturer>/... at any depth).
- ``aftermarket="true"`` marks parts no stock vehicle uses (future mod shop
  stock). OEM files simply omit it.
- The spec child is the element named after the type (<engine .../>);
  a generic <spec .../> child is accepted too. Attributes are numbers
  where they parse, strings otherwise (same shape as vehicle blocks).

Fitment (compatibility) is declared on the part itself and works for every
part kind, present and future:

    <part id="TB_K24" type="turbo" manufacturer="volvo" ... fits_engine="volvo/D13B volvo/D17A">
    <part id="TW_Locker" type="differential" ... fits_family="volvo_fh sim_hauler">

- ``fits_<block>="..."`` whitelists part refs of that block kind
  (``fits_engine`` matches the vehicle's engine part; a ``fits_engines``
  plural alias is accepted too). Space-separated; bare ids resolve when unique.
- ``fits_family="..."`` whitelists vehicle families (folder names).
- A part with no fits_* fits everything (universal). All present fits_*
  constraints must pass (AND). Unknown fits_* subjects are ignored so new
  context kinds never break old parts. See is_compatible().

Vehicles reference parts with ``part="<manufacturer>/<id>"`` on any
subsystem block, e.g. ``<engine part="volvo/D13B" />``. Inline attributes
on the block override the part's spec, so a vehicle can de-tune without
forking the part file. A bare ``part="D13B"`` also works when the id is
unique across manufacturers (ambiguous bare ids warn + resolve to None).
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

# game/core/systems/vehicles/vehicle_parts.py -> parents[4] -> repo root
_PROJECT_ROOT = Path(__file__).resolve().parents[4]
_DEFAULT_DIR = _PROJECT_ROOT / "data" / "vehicle_parts"

# Part kinds the vehicle loader resolves on matching <vehicle> blocks.
# (Deliberately the same names as the vehicle subsystem blocks; "turbo"
# covers turbos and superchargers — see vehicle_turbo.py and the part's
# kind="turbo"|"supercharger" attribute. The engine internals — starter,
# crankshaft, injectors, pistons — and the radiator feed the engine
# simulator (see vehicle_engine_sim.py); they fit engines via the same
# generic fits_engine/fits_family/mount system as every other part.)
PART_TYPES = (
    "engine", "transmission", "drivetrain", "differential", "wheels",
    "tires", "suspension", "steering", "brakes", "electrical", "fuel",
    "turbo",
    "starter", "crankshaft", "injectors", "pistons", "radiator",
)

_lock = threading.RLock()

# key "manufacturer/id" (lower) -> part dict
_PARTS: Dict[str, Dict[str, Any]] = {}
_LOADED_PATH: Optional[str] = None


def _ok(**kwargs) -> Dict[str, Any]:
    return {"status": "success", **kwargs}


def _err(message: str, **kwargs) -> Dict[str, Any]:
    return {"status": "error", "message": message, **kwargs}


def _parse_bool(raw: Any) -> bool:
    return str(raw or "").strip().lower() in ("true", "1", "yes", "y")


def _parse_spec_block(el: Optional[ET.Element]) -> Dict[str, Any]:
    """Attributes (then <key>value</key> children) as number-or-str dict."""
    out: Dict[str, Any] = {}
    if el is None:
        return out
    for k, v in (el.attrib or {}).items():
        txt = (v or "").strip()
        try:
            out[k] = int(txt) if txt and "." not in txt else float(txt)
        except (TypeError, ValueError):
            out[k] = txt
    for child in list(el):
        tag = (child.tag or "").strip()
        if not tag or tag in ("description",):
            continue
        txt = (child.text or "").strip()
        try:
            out[tag] = int(txt) if txt and "." not in txt else float(txt)
        except (TypeError, ValueError):
            out[tag] = txt
    return out


def _manufacturer_of(xml_file: Path) -> str:
    """Top folder under the parts root: data/vehicle_parts/<mfr>/... at any depth."""
    try:
        rel = xml_file.relative_to(_DEFAULT_DIR)
        return rel.parts[0] if len(rel.parts) > 1 else ""
    except ValueError:
        # Custom path outside the default tree: nearest folder wins.
        return xml_file.parent.name or ""


def _parse_fits(root: ET.Element) -> Dict[str, List[str]]:
    """Collect fits_* whitelists: {subject: [norm entries]}.

    ``fits_engine="volvo/D13B ..."`` (plural ``fits_engines`` accepted),
    ``fits_family="volvo_fh ..."``, and any future ``fits_<subject>``.
    """
    fits: Dict[str, List[str]] = {}
    for attr, raw in (root.attrib or {}).items():
        name = (attr or "").strip().lower()
        if not name.startswith("fits_"):
            continue
        subject = name[len("fits_"):]
        if subject == "engines":  # plural alias for the engine block
            subject = "engine"
        entries = [e.strip().lower() for e in str(raw or "").split() if e.strip()]
        if entries:
            fits[subject] = entries
    return fits


def _parse_mounts(root: ET.Element, spec: Dict[str, Any]) -> List[str]:
    """Mount-standard tags: union of the <part mount="..."> attribute and a
    mount="..." attribute on the spec child. Lowercased, sorted, deduped."""
    tags: set = set()
    for raw in (root.get("mount"), spec.get("mount")):
        for token in str(raw or "").split():
            token = token.strip().lower()
            if token:
                tags.add(token)
    return sorted(tags)


def _parse_part_file(xml_file: Path) -> Optional[tuple]:
    """Parse one part file into a (key, RAW part_dict) pair (None = skip).

    Raw: extends unresolved, spec/fits as parsed. _finalize_part_raws merges
    extends chains once every file is parsed (order never matters).
    """
    try:
        root = ET.parse(str(xml_file)).getroot()
    except Exception as e:
        _warn(f"vehicle_parts: could not parse '{xml_file}': {e}")
        return None
    if root.tag != "part":
        _warn(f"vehicle_parts: '{xml_file.name}' root is <{root.tag}>, want <part>; skipped")
        return None
    part_id = (root.get("id") or xml_file.stem).strip()
    if not part_id:
        _warn(f"vehicle_parts: '{xml_file.name}' part missing id, skipped")
        return None
    manufacturer = (root.get("manufacturer") or _manufacturer_of(xml_file)).strip()
    ptype = (root.get("type") or "").strip().lower()
    if not ptype:
        _warn(f"vehicle_parts: part '{part_id}' missing type, skipped")
        return None
    if ptype not in PART_TYPES:
        _warn(f"vehicle_parts: part '{part_id}' has unknown type '{ptype}', kept anyway")
    desc_el = root.find("description")
    desc_text = ((desc_el.text or "").strip() if desc_el is not None else "")
    # Spec child: prefer <type>, accept generic <spec> (never the description).
    spec_el = root.find(ptype) if root.find(ptype) is not None else root.find("spec")
    spec = _parse_spec_block(spec_el)
    part = {
        "id": part_id,
        "key": f"{manufacturer}/{part_id}".lower() if manufacturer else part_id.lower(),
        "extends": (root.get("extends") or "").strip() or None,
        "type": ptype,
        "manufacturer": manufacturer,
        "name": (root.get("name") or "").strip() or None,
        "aftermarket": _parse_bool(root.get("aftermarket")),
        "description": desc_text or None,
        "spec": spec,
        "mounts": _parse_mounts(root, spec),
        "fits": _parse_fits(root),
        "source": xml_file.name,
    }
    return (part["key"], part)


def _find_part_base(ref: str, raws: Dict[str, Dict[str, Any]]) -> Optional[str]:
    """Resolve an extends="..." ref to a raw key (exact or unique bare id)."""
    norm = ref.strip().lower()
    if "/" in norm:
        return norm if norm in raws else None
    matches = [k for k in raws if k.split("/")[-1] == norm]
    return matches[0] if len(matches) == 1 else None


def _merge_part_raw(raw: Dict[str, Any],
                    base: Optional[Dict[str, Any]]) -> Dict[str, Any]:
    """Overlay a raw part onto its merged base (child-stated wins)."""
    if base is None:
        out = dict(raw)
        out["spec"] = dict(raw["spec"])
        out["fits"] = {s: list(e) for s, e in raw["fits"].items()}
        return out
    spec = dict(base["spec"])
    spec.update(raw["spec"])
    return {
        "id": raw["id"],
        "key": raw["key"],
        "extends": None,
        "type": raw["type"],
        "manufacturer": raw["manufacturer"],
        "name": raw["name"] if raw["name"] is not None else base["name"],
        "aftermarket": raw["aftermarket"] or base["aftermarket"],
        "description": raw["description"] if raw["description"] is not None else base["description"],
        "spec": spec,
        "mounts": sorted(set(base.get("mounts", [])) | set(raw.get("mounts", []))),
        "fits": dict(raw["fits"]) if raw["fits"] else {s: list(e) for s, e in base["fits"].items()},
        "source": raw["source"],
        "extends_base": base["key"],
    }


def _resolve_part_chain(key: str, raws: Dict[str, Dict[str, Any]],
                        stack: List[str], warned: set) -> Dict[str, Any]:
    """Recursively merge a raw part over its extends chain (cycle-safe)."""
    raw = raws[key]
    ref = raw["extends"]
    if not ref:
        merged = _merge_part_raw(raw, None)
        merged["extends_base"] = None
        return merged
    base_key = _find_part_base(ref, raws)
    if base_key is None:
        if key not in warned:
            warned.add(key)
            _warn(f"vehicle_parts: part '{raw['id']}' extends unknown "
                  f"'{ref}', loading standalone")
        merged = _merge_part_raw(raw, None)
        merged["extends_base"] = None
        return merged
    if base_key in stack:
        if key not in warned:
            warned.add(key)
            _warn(f"vehicle_parts: part '{raw['id']}' extends cycle, "
                  f"loading standalone")
        merged = _merge_part_raw(raw, None)
        merged["extends_base"] = None
        return merged
    base_merged = _resolve_part_chain(base_key, raws, stack + [key], warned)
    return _merge_part_raw(raw, base_merged)


def _finalize_part_raws(raws: Dict[str, Dict[str, Any]],
                        parsed: Dict[str, Dict[str, Any]]) -> bool:
    """Merge extends chains into final part dicts (names/descriptions filled)."""
    if not raws:
        return False
    warned: set = set()
    ok = False
    for key in raws:
        merged = _resolve_part_chain(key, raws, [], warned)
        if merged["name"] is None:
            merged["name"] = merged["id"]
        if merged["description"] is None:
            merged["description"] = ""
        if merged["extends_base"] is None:
            merged.pop("extends_base", None)
        parsed[key] = merged
        ok = True
    return ok


def load_vehicle_parts(path: Optional[str] = None, force: bool = False) -> Dict[str, Dict[str, Any]]:
    """Load the parts registry. Cached until force=True or a new path.

    ``path`` may be a manufacturer directory (expects */*.xml) or a single
    part file. One corrupt file warns + skips; the rest still load.
    """
    global _LOADED_PATH
    base = Path(path) if path else _DEFAULT_DIR
    resolved = str(base.resolve()) if base.exists() else str(base)
    if not force and _PARTS and _LOADED_PATH == resolved:
        return dict(_PARTS)
    raws: Dict[str, Dict[str, Any]] = {}
    if base.is_dir():
        # Recursive: manufacturer/sub-tier depth never matters
        # (volvo/engines/D13B.xml and volvo/D13B.xml both load).
        # definitions.xml-style shared files are ignored (none in v1).
        for xml_file in sorted(base.rglob("*.xml")):
            if xml_file.name.lower() == "definitions.xml":
                continue
            item = _parse_part_file(xml_file)
            if item is None:
                continue
            if item[0] in raws:
                _warn(f"vehicle_parts: duplicate part '{item[0]}', overwriting")
            raws[item[0]] = item[1]
    elif base.is_file():
        item = _parse_part_file(base)
        if item is not None:
            raws[item[0]] = item[1]
    else:
        _warn(f"vehicle_parts: path not found '{base}', keeping previous parts")
        return dict(_PARTS)
    parsed: Dict[str, Dict[str, Any]] = {}
    if not _finalize_part_raws(raws, parsed):
        _warn(f"vehicle_parts: no parts parsed from '{base}', keeping previous parts")
        return dict(_PARTS)
    with _lock:
        _PARTS.clear()
        _PARTS.update(parsed)
    _LOADED_PATH = resolved
    return dict(_PARTS)


def ensure_parts_loaded() -> Dict[str, Dict[str, Any]]:
    """Load default parts only when the registry is empty (never clobbers).

    The vehicle loader calls this (not load_vehicle_parts): tests or the
    future mod shop may point the registry at a custom path, and a vehicle
    reload must not silently switch it back to defaults.
    """
    if not _PARTS:
        load_vehicle_parts()
    return dict(_PARTS)


def get_part(ref: Any) -> Optional[Dict[str, Any]]:
    """Resolve ``"manufacturer/id"`` (or a unique bare ``"id"``) to a part.

    Returns None for missing/ambiguous refs (warns on ambiguous bare ids).
    Never raises on bad input.
    """
    ensure_parts_loaded()
    if not isinstance(ref, str) or not ref.strip():
        return None
    norm = ref.strip().lower()
    if "/" in norm:
        return _PARTS.get(norm)
    matches = [p for k, p in _PARTS.items() if k.split("/")[-1] == norm]
    if len(matches) == 1:
        return matches[0]
    if len(matches) > 1:
        _warn(f"vehicle_parts: ambiguous part id '{ref}' "
              f"({len(matches)} matches) — use manufacturer/id")
    return None


def list_parts(ptype: Optional[str] = None, manufacturer: Optional[str] = None,
               aftermarket: Optional[bool] = None) -> List[Dict[str, Any]]:
    """Catalog summaries, optionally filtered (all filters combine with AND)."""
    ensure_parts_loaded()
    out = []
    for p in _PARTS.values():
        if ptype is not None and str(ptype).strip() != "":
            if p["type"] != str(ptype).strip().lower():
                continue
        if manufacturer is not None and str(manufacturer).strip() != "":
            if p["manufacturer"].lower() != str(manufacturer).strip().lower():
                continue
        if aftermarket is not None:
            if bool(p["aftermarket"]) is not bool(aftermarket):
                continue
        out.append({
            "id": p["id"],
            "key": p["key"],
            "type": p["type"],
            "manufacturer": p["manufacturer"],
            "name": p["name"],
            "aftermarket": p["aftermarket"],
            "description": p["description"],
            "mounts": mounts_of(p),
            "source": p["source"],
        })
    return sorted(out, key=lambda x: x["key"])


def get_part_spec(ref: Any) -> Dict[str, Any]:
    """Convenience: the spec dict for a ref, or {} when unresolvable."""
    part = get_part(ref)
    if part is None:
        return {}
    spec = part.get("spec", {})
    return dict(spec) if isinstance(spec, dict) else {}


def _fits_entry_matches(entry: str, subject: str, context: Dict[str, str]) -> bool:
    """True when one fits_* entry matches the context value for a subject."""
    have = (context.get(subject) or "").strip().lower()
    if not have:
        return False
    if subject == "family":
        return entry == have  # families are plain names, not part refs
    # Part-ref subjects: accept "mfr/id" or a unique bare "id".
    if "/" in entry:
        return entry == have
    tail = have.split("/")[-1]
    if entry == tail:
        return True
    candidate = get_part(entry)  # unique bare id -> canonical key
    return candidate is not None and candidate["key"] == have


def mounts_of(part_or_ref: Any) -> List[str]:
    """Mount-standard tags of a part (empty = declares none). Never raises."""
    part = part_or_ref if isinstance(part_or_ref, dict) else get_part(part_or_ref)
    if not isinstance(part, dict):
        return []
    mounts = part.get("mounts", [])
    return sorted({str(m).strip().lower() for m in mounts if str(m).strip()})


def is_compatible(part_or_ref: Any, context: Dict[str, Any]) -> bool:
    """True when a part fits a context like {"engine": "volvo/d13b", "family": "volvo_fh"}.

    Two independent credentials; EITHER one granting fit is enough:
    - fits_* whitelists: every present constraint must match (unknown
      subjects are ignored so future context kinds never break old parts).
    - mount tags: the part's mounts must share at least one tag with the
      context's "mounts" (the counterpart's tags, e.g. the engine's).
    A part declaring neither fits everything (universal). This is what
    makes mounts scale: a new engine declaring ``FH_T4`` fits the old
    ``fits_engine``-listed turbo via mounts alone — no whitelist edits.
    Never raises (bad input = incompatible).
    """
    part = part_or_ref if isinstance(part_or_ref, dict) else get_part(part_or_ref)
    if not isinstance(part, dict):
        return False
    ctx = {str(k).strip().lower(): context[k]
           for k in (context or {}) if isinstance(context, dict)}
    str_ctx = {k: (str(v).strip() if v is not None else "")
               for k, v in ctx.items() if not isinstance(v, list)}
    fits = part.get("fits", {})
    has_fits = isinstance(fits, dict) and any(
        isinstance(e, list) and e for e in fits.values())
    fits_pass = True
    if has_fits:
        for subject, entries in fits.items():
            subject = str(subject).strip().lower()
            if not isinstance(entries, list) or not entries:
                continue
            if subject not in str_ctx:
                continue  # future subject we know nothing about: ignore
            if not any(_fits_entry_matches(str(e), subject, str_ctx) for e in entries):
                fits_pass = False
                break
    part_mounts = set(mounts_of(part))
    has_mounts = bool(part_mounts)
    mounts_pass = False
    if has_mounts:
        other = set()
        for m in ctx.get("mounts", []) or []:
            m = str(m).strip().lower()
            if m:
                other.add(m)
        mounts_pass = bool(part_mounts & other)
    if not has_fits and not has_mounts:
        return True
    return (has_fits and fits_pass) or (has_mounts and mounts_pass)


def compatible_parts(ptype: Optional[str] = None, engine: Optional[str] = None,
                     family: Optional[str] = None,
                     manufacturer: Optional[str] = None,
                     aftermarket: Optional[bool] = None) -> List[Dict[str, Any]]:
    """Parts of a kind that fit an engine/family context (the mod-shop query).

    Fitment filters combine with the catalog filters (AND). The engine's own
    mount tags feed the mount half of the check automatically.
    """
    ctx = {"engine": engine or "", "family": family or "",
           "mounts": mounts_of(engine) if engine else []}
    out = []
    for summary in list_parts(ptype=ptype, manufacturer=manufacturer,
                              aftermarket=aftermarket):
        part = _PARTS.get(summary["key"])
        if part is None:
            continue
        if (engine or family) and not is_compatible(part, ctx):
            continue
        out.append(summary)
    return out


def list_manufacturers() -> List[str]:
    """Sorted manufacturer names present in the registry."""
    ensure_parts_loaded()
    return sorted({p["manufacturer"] for p in _PARTS.values() if p["manufacturer"]})


def reset() -> None:
    """Wipe the registry (defs reload lazily on next access)."""
    with _lock:
        _PARTS.clear()


def _reset_for_tests() -> None:
    """Test isolation: wipe + reload defaults so tests see real data files."""
    reset()
    load_vehicle_parts(force=True)


@command("vehicle.list_parts", "List part catalog (filter by type/manufacturer)", category="player")
def cmd_list_parts(ptype: str = "", type: str = "", manufacturer: str = "",
                   aftermarket: Any = None) -> Dict[str, Any]:
    kind = (ptype or type or "").strip() or None
    mfr = (manufacturer or "").strip() or None
    am: Optional[bool] = None
    if aftermarket is not None and str(aftermarket).strip() != "":
        am = _parse_bool(aftermarket) if isinstance(aftermarket, str) else bool(aftermarket)
    parts = list_parts(ptype=kind, manufacturer=mfr, aftermarket=am)
    return _ok(parts=parts, count=len(parts))


@command("vehicle.part_info", "Show one part + its spec by manufacturer/id", category="player")
def cmd_part_info(part: str) -> Dict[str, Any]:
    found = get_part(part)
    if found is None:
        return _err(f"unknown part '{part}' (try manufacturer/id, see vehicle.list_parts)")
    return _ok(part={
        "id": found["id"], "key": found["key"], "type": found["type"],
        "manufacturer": found["manufacturer"], "name": found["name"],
        "aftermarket": found["aftermarket"], "description": found["description"],
        "spec": dict(found["spec"]), "source": found["source"],
    })


__all__ = [
    "PART_TYPES",
    "load_vehicle_parts", "ensure_parts_loaded",
    "get_part", "get_part_spec", "list_parts", "list_manufacturers",
    "mounts_of", "is_compatible", "compatible_parts",
    "reset", "_reset_for_tests",
]
