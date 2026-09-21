"""
Save/Load manager for MTT.

Central orchestration for writing and reading save files. Doesn't know
about individual systems — it just calls whatever's registered in
game.core.systems.save_registry, so wiring a new system up for saves is a
one-line register_save_provider() call in that system's own module.

Save files are XML — consistent with the rest of MTT's data files (see
game/core/xml_loader.py and data/items.xml) — stored under saves/ at the
project root (gitignored — saves are local player state, not source).

Save-directory convention (single source of truth):
- saves/ — game saves, owned by this manager (DEFAULT_SAVE_DIR). Only
  `saves/.gitkeep` is tracked; everything else is local player state.
- saves_world1/ — ASCII renderer world cache (terrain/fog/discovery),
  owned by game/core/renderer/Ascii1/*. NOT game saves; do not read or
  write game-save XML there. Also gitignored.

Reading reuses core.xml_loader.load_xml_file() directly, so save files
get the same graceful-fallback / strict-mode / XMLLoadError behavior as
every other XML file in the project. Writing/serialization of the actual
system state uses xml_codec.py.
"""

from __future__ import annotations

import datetime
import os
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import List, Optional

from game.core.systems.save_registry import get_providers
from game.core.systems.xml_codec import value_to_element, element_to_value
from game.core.xml_loader import load_xml_file
from game.core.systems.orchestrator import warning

SAVE_VERSION = 1

# Project root: game/core/systems/save_manager.py -> parents[3] -> MilkToastTaco/
_PROJECT_ROOT = Path(__file__).resolve().parents[3]
DEFAULT_SAVE_DIR = _PROJECT_ROOT / "saves"


def _resolve_save_dir(directory: Optional[str] = None) -> Path:
    save_dir = Path(directory) if directory else DEFAULT_SAVE_DIR
    save_dir.mkdir(parents=True, exist_ok=True)
    cleanup_stale_tmps(save_dir)
    return save_dir


def cleanup_stale_tmps(directory: Optional[str] = None) -> int:
    """Remove leftover `*.xml.tmp` files from crashed/interrupted saves.

    Returns the number of files removed. Never raises (warns instead) so
    normal save/load paths can't break because of cleanup.
    """
    try:
        save_dir = Path(directory) if directory else DEFAULT_SAVE_DIR
        if not save_dir.is_dir():
            return 0
        removed = 0
        for tmp in save_dir.glob("*.xml.tmp"):
            try:
                tmp.unlink()
                removed += 1
            except OSError as e:
                warning(f"Could not remove stale tmp file '{tmp}': {e}")
        if removed:
            warning(f"Cleaned up {removed} stale tmp save file(s) in '{save_dir}'")
        return removed
    except Exception as e:
        warning(f"Stale tmp cleanup failed: {e}")
        return 0


def _atomic_write(tree: ET.ElementTree, file_path: Path) -> None:
    """Write `tree` to `file_path` via tmp + replace (crash-safe).

    On failure the tmp file is removed so no stale `*.xml.tmp` is left
    behind, and the original save (if any) is untouched.
    """
    tmp_path = file_path.with_suffix(".xml.tmp")
    try:
        tree.write(tmp_path, encoding="utf-8", xml_declaration=True)
        os.replace(tmp_path, file_path)
    except Exception:
        try:
            if tmp_path.exists():
                tmp_path.unlink()
        except OSError:
            pass
        raise


def _sanitize_filename(name: str) -> str:
    """Keep save filenames boring and filesystem-safe (alnum, dash, underscore)."""
    cleaned = "".join(c for c in name if c.isalnum() or c in ("-", "_"))
    return cleaned or "save"


def save_game(save_name: str, directory: Optional[str] = None) -> str:
    """
    Save current game state to an XML file.

    Iterates every registered save provider, collects its state, and writes
    one save file containing all of it.

    Args:
        save_name: Name for this save (used as filename, sanitized).
        directory: Optional override for the save directory (mainly for tests).

    Returns:
        The path to the written save file.
    """
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"

    root = ET.Element("save", {
        "version": str(SAVE_VERSION),
        "name": save_name,
        "saved_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    })
    systems_el = ET.SubElement(root, "systems")

    for key, (save_fn, _load_fn) in get_providers().items():
        try:
            state = save_fn()
        except Exception as e:
            warning(f"Failed to save system '{key}': {e}")
            continue

        system_el = value_to_element("system", state)
        system_el.set("key", key)
        systems_el.append(system_el)

    ET.indent(root, space="  ")  # pretty-print (Python 3.9+; project requires 3.11+)
    tree = ET.ElementTree(root)

    # Atomic write via tmp + replace (rollback: tmp removed on failure,
    # existing save untouched).
    _atomic_write(tree, file_path)

    return str(file_path)


def load_game(save_name: str, directory: Optional[str] = None, strict: bool = False) -> bool:
    """
    Load game state from a save file, restoring every registered system.

    Args:
        save_name: Name of the save to load (without .xml extension).
        directory: Optional override for the save directory.
        strict: If True, raise (via load_xml_file's XMLLoadError) on a
            missing file or malformed XML instead of returning False.

    Returns:
        True if the save file was read (individual system restore failures
        are logged as warnings but don't fail the whole load). False if the
        file itself couldn't be found or parsed.
    """
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"

    root = load_xml_file(str(file_path), strict=strict)
    if root is None:
        # load_xml_file already logged a warning; strict=True would have
        # raised XMLLoadError instead of returning None.
        return False

    save_version = root.get("version")
    if save_version != str(SAVE_VERSION):
        warning(
            f"Save '{save_name}' was written with version {save_version}, "
            f"current version is {SAVE_VERSION}. Attempting load anyway "
            f"(no migrations defined yet)."
        )

    systems_el = root.find("systems")
    if systems_el is None:
        warning(f"Save '{save_name}' has no <systems> element, nothing to restore")
        return True

    # Canonical source of truth per system (to_do.md dedupe): saves only
    # ever write the canonical keys, but old saves may contain alias keys.
    # Aliases resolve to the canonical loader so hand-edited/legacy saves
    # still restore. "wallet"/"economy" slices merge via _load_money_slice.
    _LOAD_ALIASES = {"time": "gametime", "bank_cards": "bank"}

    def _resolve_load_fn(key: str):
        providers = get_providers()
        if key in providers:
            return providers[key][1]
        canonical = _LOAD_ALIASES.get(key)
        if canonical and canonical in providers:
            warning(f"Save uses legacy '{key}' section, restoring as '{canonical}'")
            return providers[canonical][1]
        if key in ("wallet", "economy"):
            try:
                from game.core.systems.state import _load_money_slice as _slice
                warning(f"Save uses legacy '{key}' money slice, merging into state")
                return _slice
            except ImportError:
                return None
        return None

    for system_el in systems_el.findall("system"):
        key = system_el.get("key", "")
        load_fn = _resolve_load_fn(key)
        if load_fn is None:
            warning(f"Save contains data for unknown system '{key}', skipping")
            continue

        try:
            state = element_to_value(system_el)
            load_fn(state)
        except Exception as e:
            warning(f"Failed to restore system '{key}': {e}")

    return True


def list_saves(directory: Optional[str] = None) -> List[str]:
    """Return save names (without .xml) available in the save directory, sorted."""
    save_dir = _resolve_save_dir(directory)
    return sorted(p.stem for p in save_dir.glob("*.xml"))


def delete_save(save_name: str, directory: Optional[str] = None) -> bool:
    """Delete a save file. Returns True if it existed and was removed."""
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"
    if file_path.is_file():
        file_path.unlink()
        return True
    return False


# ---------------------------------------------------------------------------
# Dashboard-facing aliases (issue spec naming)
# ---------------------------------------------------------------------------
# The issue describes a standalone save/load API:
#   load_save(save_name) -> dict, save_state(save_name, data), list_saves()
# The manager already provides save_game/load_game/list_saves. These aliases
# keep the issue naming without duplicating logic, and expose a dict-based
# API that Dashboard.py consumes (read without mutating globals).
#
# XML structure (one top-level element per MTT system):
#   <save version="1" name="slot1" saved_at="...">
#     <systems>
#       <system key="players" type="dict"> ... </system>
#       <system key="inventory" type="dict"> ... </system>
#       <system key="vehicles" type="dict|list"> ... </system>
#       <system key="world" type="dict"> ... </system>
#       <system key="construction" ... />
#       <!-- future systems just register via register_save_provider() -->
#     </systems>
#   </save>
# Inside each <system> the value_to_element codec handles type fidelity.


def load_save(save_name: str, directory: Optional[str] = None, strict: bool = False) -> Optional[dict]:
    """
    Dashboard alias: parse XML and return structured dict {key: state}.

    Does NOT restore global providers (unlike load_game). Returns None
    if the file is missing/corrupt (or raises if strict=True).

    Returns:
        dict mapping system key -> plain python state (as produced by
        each provider's save_fn), plus a `_meta` entry for save attrs,
        or None on failure.
    """
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"
    root = load_xml_file(str(file_path), strict=strict)
    if root is None:
        return None
    systems_el = root.find("systems")
    data: dict = {}
    if systems_el is not None:
        for system_el in systems_el.findall("system"):
            key = system_el.get("key", "")
            try:
                data[key] = element_to_value(system_el)
            except Exception as e:
                warning(f"load_save: failed to decode system '{key}': {e}")
                data[key] = {"_error": str(e)}
    # stash meta under _meta so callers can read version/saved_at without collision
    data["_meta"] = {
        "name": root.get("name", save_name),
        "version": root.get("version"),
        "saved_at": root.get("saved_at"),
    }
    return data


def save_state(save_name: str, data: dict, directory: Optional[str] = None) -> str:
    """
    Dashboard alias: write structured dict {key: state} to XML.

    Args:
        save_name: filename without .xml
        data: mapping system key -> plain python state (JSON-like). May
              include an optional `_meta` key which is ignored (meta is
              written from save_name + timestamp/version).
        directory: optional override (for tests).

    Returns:
        Path written as string.
    """
    import datetime as _dt
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"

    # allow callers to pass {systems: {...}} or flat dict
    if isinstance(data, dict) and "systems" in data and isinstance(data["systems"], dict):
        systems_data = {k: v for k, v in data["systems"].items()}
    else:
        systems_data = {k: v for k, v in data.items() if k != "_meta"} if isinstance(data, dict) else {}

    root = ET.Element("save", {
        "version": str(SAVE_VERSION),
        "name": save_name,
        "saved_at": _dt.datetime.now(_dt.timezone.utc).isoformat(),
    })
    systems_el = ET.SubElement(root, "systems")
    for key, state in systems_data.items():
        el = value_to_element("system", state)
        el.set("key", str(key))
        systems_el.append(el)

    ET.indent(root, space="  ")
    tree = ET.ElementTree(root)
    _atomic_write(tree, file_path)
    return str(file_path)
