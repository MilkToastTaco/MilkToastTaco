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
- saves/profile_<N>/ — per-profile folders, SHARED with the Rust launcher
  (see launcher/src/main.rs). `profile.xml` and `active_profile.xml` use
  the exact format the launcher reads/writes; this manager only adds
  optional extra attributes (last_played, playtime_s) which the launcher
  ignores. Mode saves live here too: career.xml, multiplayer.xml,
  military.xml (+ `<mode>_<slot>.xml` auto-saves).
- saves_world1/ — ASCII renderer world cache (terrain/fog/discovery),
  owned by game/core/renderer/Ascii1/*. NOT game saves; do not read or
  write game-save XML there. Also gitignored.

Two save APIs coexist:
- Legacy flat saves: saves/<name>.xml (save_game("slot1") with no
  profile/mode arguments). Unchanged behavior for existing callers.
- Profile+mode saves: saves/profile_<N>/<mode>.xml, with only the
  providers registered for that mode. Use save_profile()/load_profile(),
  or save_game(mode=...)/load_game(mode=...) which delegate to them.

Reading reuses core.xml_loader.load_xml_file() directly, so save files
get the same graceful-fallback / strict-mode / XMLLoadError behavior as
every other XML file in the project. Writing/serialization of the actual
system state uses xml_codec.py.
"""

from __future__ import annotations

import datetime
import os
import shutil
import time
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Dict, List, Optional

from game.core.systems.save_registry import get_providers
from game.core.systems.xml_codec import value_to_element, element_to_value
from game.core.xml_loader import load_xml_file
from game.core.systems.orchestrator import warning

SAVE_VERSION = 1

# Project root: game/core/systems/save_manager.py -> parents[3] -> MilkToastTaco/
_PROJECT_ROOT = Path(__file__).resolve().parents[3]
DEFAULT_SAVE_DIR = _PROJECT_ROOT / "saves"

# Profile+mode layout (shared with the Rust launcher — see module docstring).
MAX_PROFILES = 20
VALID_MODES = ("career", "multiplayer", "military")
DEFAULT_MODE = "career"
ACTIVE_PROFILE_FILE = "active_profile.xml"
PROFILE_FILE = "profile.xml"
DEFAULT_PROFILE_NAME = "Player 1"


def _resolve_save_dir(directory: Optional[str] = None) -> Path:
    save_dir = Path(directory) if directory else DEFAULT_SAVE_DIR
    save_dir.mkdir(parents=True, exist_ok=True)
    cleanup_stale_tmps(save_dir)
    return save_dir


def cleanup_stale_tmps(directory: Optional[str] = None) -> int:
    """Remove leftover `*.xml.tmp` files from crashed/interrupted saves.

    Scans the save dir recursively so per-profile saves
    (saves/profile_<N>/*.xml.tmp) are covered too.

    Returns the number of files removed. Never raises (warns instead) so
    normal save/load paths can't break because of cleanup.
    """
    try:
        save_dir = Path(directory) if directory else DEFAULT_SAVE_DIR
        if not save_dir.is_dir():
            return 0
        removed = 0
        for tmp in save_dir.rglob("*.xml.tmp"):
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


def _now_iso() -> str:
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def _emit(topic: str, payload: dict, source: str = "save_manager") -> None:
    """Emit a bus event best-effort: never raises, warns on failure.

    The bus import is lazy so the save system works even when the bus
    (or its command-registry hook) is unavailable.
    """
    try:
        from game.core.bus import emit as _bus_emit
        # Drop None values: bus field validation is warn-only, and optional
        # fields (profile/slot/...) are cleaner omitted than null.
        _bus_emit(topic, {k: v for k, v in dict(payload).items() if v is not None},
                  source=source)
    except Exception as e:
        warning(f"save event '{topic}' not emitted: {e}")


def _collect_provider_states(mode: Optional[str] = None) -> ET.Element:
    """Collect state from registered providers into a <systems> element.

    Args:
        mode: None/"all" collects every provider (legacy behavior);
            otherwise only providers registered for that mode.
    """
    systems_el = ET.Element("systems")
    for key, (save_fn, _load_fn) in get_providers(mode).items():
        try:
            state = save_fn()
        except Exception as e:
            warning(f"Failed to save system '{key}': {e}")
            continue

        system_el = value_to_element("system", state)
        system_el.set("key", key)
        systems_el.append(system_el)
    return systems_el


def _write_save_file(
    file_path: Path,
    name: str,
    systems_el: ET.Element,
    extra_attrs: Optional[dict] = None,
) -> str:
    """Write one save file atomically (tmp + replace). Returns path str."""
    attrs = {
        "version": str(SAVE_VERSION),
        "name": name,
        "saved_at": _now_iso(),
    }
    if extra_attrs:
        attrs.update({k: str(v) for k, v in extra_attrs.items()})
    root = ET.Element("save", attrs)
    root.append(systems_el)

    ET.indent(root, space="  ")  # pretty-print (Python 3.9+; project requires 3.11+)
    tree = ET.ElementTree(root)

    # Atomic write via tmp + replace (rollback: tmp removed on failure,
    # existing save untouched).
    _atomic_write(tree, file_path)
    return str(file_path)


def _restore_systems(root: ET.Element, save_label: str) -> None:
    """Restore every registered system from a parsed <save> root.

    Unknown sections warn + skip; per-system failures warn + continue.
    Canonical source of truth per system (to_do.md dedupe): saves only
    ever write the canonical keys, but old saves may contain alias keys.
    Aliases resolve to the canonical loader so hand-edited/legacy saves
    still restore. "wallet"/"economy" slices merge via _load_money_slice.
    """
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

    systems_el = root.find("systems")
    if systems_el is None:
        warning(f"Save '{save_label}' has no <systems> element, nothing to restore")
        return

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


def save_game(
    save_name: str = DEFAULT_MODE,
    directory: Optional[str] = None,
    *,
    profile: Optional[str] = None,
    mode: Optional[str] = None,
    playtime_seconds: float = 0.0,
) -> str:
    """
    Save current game state to an XML file.

    Legacy usage (unchanged): ``save_game("slot1")`` writes
    ``saves/slot1.xml`` with every registered provider.

    Profile+mode usage: pass ``mode=`` (and optionally ``profile=``) to
    write ``saves/profile_<N>/<mode>.xml`` with only that mode's
    providers — e.g. ``save_game(mode="career")`` or
    ``save_game("career", profile="profile_1")``. When ``profile`` is
    given but ``mode`` is not, ``save_name`` is treated as the mode and
    must be a valid mode name.

    Args:
        save_name: Legacy slot name, or the mode when profile=/mode= used.
        directory: Optional override for the save directory (mainly for tests).
        profile: Profile dir ("profile_1", 1, ...) or display name.
            None + mode given resolves to the active profile.
        mode: One of career/multiplayer/military. None means legacy save.
        playtime_seconds: Session playtime to credit to the profile.

    Returns:
        The path to the written save file.
    """
    if profile is None and mode is None:
        return save_game_legacy(save_name, directory=directory)
    if mode is None:
        mode = save_name  # save_game("career", profile=...) style
    return save_profile(mode=mode, profile=profile, directory=directory,
                        playtime_seconds=playtime_seconds)


def save_game_legacy(save_name: str, directory: Optional[str] = None) -> str:
    """
    Save current game state to a flat saves/<name>.xml file.

    Iterates every registered save provider, collects its state, and writes
    one save file containing all of it. This is the pre-profiles behavior,
    kept for backward compatibility (existing single-file saves).

    Args:
        save_name: Name for this save (used as filename, sanitized).
        directory: Optional override for the save directory (mainly for tests).

    Returns:
        The path to the written save file.
    """
    save_dir = _resolve_save_dir(directory)
    file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"
    systems_el = _collect_provider_states()
    path = _write_save_file(file_path, save_name, systems_el)
    _emit("save.game_saved", {
        "profile": None,
        "mode": "legacy",
        "path": path,
        "timestamp": _now_iso(),
    })
    return path


def load_game(
    save_name: str = DEFAULT_MODE,
    directory: Optional[str] = None,
    strict: bool = False,
    *,
    profile: Optional[str] = None,
    mode: Optional[str] = None,
    playtime_seconds: float = 0.0,
) -> bool:
    """
    Load game state from a save file, restoring every registered system.

    Legacy usage (unchanged): ``load_game("slot1")`` reads
    ``saves/slot1.xml``.

    Profile+mode usage: pass ``mode=`` (and optionally ``profile=``) to
    read ``saves/profile_<N>/<mode>.xml`` — e.g.
    ``load_game(mode="career")``. When ``profile`` is given but ``mode``
    is not, ``save_name`` is treated as the mode.

    Args:
        save_name: Legacy slot name, or the mode when profile=/mode= used.
        directory: Optional override for the save directory.
        strict: If True, raise (via load_xml_file's XMLLoadError) on a
            missing file or malformed XML instead of returning False.
        profile: Profile dir ("profile_1", 1, ...) or display name.
            None + mode given resolves to the active profile.
        mode: One of career/multiplayer/military. None means legacy load.
        playtime_seconds: Session playtime to credit to the profile.

    Returns:
        True if the save file was read (individual system restore failures
        are logged as warnings but don't fail the whole load). False if the
        file itself couldn't be found or parsed.
    """
    if profile is None and mode is None:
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
        _restore_systems(root, save_name)
        return True
    if mode is None:
        mode = save_name  # load_game("career", profile=...) style
    return load_profile(mode=mode, profile=profile, directory=directory,
                        strict=strict, playtime_seconds=playtime_seconds)


def list_saves(directory: Optional[str] = None, *, profile: Optional[str] = None) -> List[str]:
    """Return save names (without .xml) available in the save directory, sorted.

    Legacy usage (unchanged): ``list_saves()`` lists flat ``saves/*.xml``
    files. Pass ``profile=`` to list that profile's mode/slot files
    (e.g. ["career", "career_autosave_1"]) instead.
    """
    save_dir = _resolve_save_dir(directory)
    if profile is not None:
        prof_dir = _resolve_profile_dir(profile, save_dir)
        if not prof_dir.is_dir():
            return []
        out = sorted(
            p.stem for p in prof_dir.glob("*.xml")
            if p.name != PROFILE_FILE
        )
        return out
    return sorted(p.stem for p in save_dir.glob("*.xml"))


def delete_save(
    save_name: str = DEFAULT_MODE,
    directory: Optional[str] = None,
    *,
    profile: Optional[str] = None,
    mode: Optional[str] = None,
    slot: Optional[str] = None,
) -> bool:
    """Delete a save file. Returns True if it existed and was removed.

    Legacy usage (unchanged): ``delete_save("slot1")`` removes
    ``saves/slot1.xml``. Pass ``profile=``/``mode=`` to delete a
    profile-mode file instead: ``delete_save(profile="profile_1",
    mode="career")`` (``save_name`` is used as the mode when ``mode=``
    is omitted but ``profile=``/``slot=`` is given).
    """
    save_dir = _resolve_save_dir(directory)
    if profile is None and mode is None and slot is None:
        file_path = save_dir / f"{_sanitize_filename(save_name)}.xml"
        if file_path.is_file():
            file_path.unlink()
            return True
        return False
    eff_mode = mode if mode is not None else save_name
    prof_dirname = _resolve_profile_dirname(profile) if profile is not None else None
    base = save_dir
    if prof_dirname is None:
        active = get_active_profile(directory=directory)
        if active is None:
            return False
        prof_dirname = active
    file_path = base / prof_dirname / _mode_filename(eff_mode, slot)
    if file_path.is_file():
        file_path.unlink()
        return True
    return False


# ---------------------------------------------------------------------------
# Profiles + game modes (shared layout with the Rust launcher)
# ---------------------------------------------------------------------------
# Profiles live in saves/profile_<N>/ (1..MAX_PROFILES). profile.xml keeps
# the launcher's exact format (<profile id name created />) plus optional
# last_played / playtime_s attributes the launcher ignores. The active
# profile pointer (saves/active_profile.xml) is byte-compatible with the
# launcher's reader/writer. Each profile holds one save per game mode:
# career.xml, multiplayer.xml, military.xml (+ <mode>_<slot>.xml auto-saves).


def _base_dir(directory: Optional[str] = None) -> Path:
    """Resolve (and create) the saves base dir without tmp cleanup side effects."""
    save_dir = Path(directory) if directory else DEFAULT_SAVE_DIR
    save_dir.mkdir(parents=True, exist_ok=True)
    return save_dir


def _validate_mode(mode: str) -> str:
    """Normalize + validate a game mode name. Raises ValueError when unknown."""
    m = str(mode).strip().lower() if mode is not None else ""
    if m not in VALID_MODES:
        raise ValueError(
            f"Unknown game mode '{mode}'. Valid modes: {list(VALID_MODES)}"
        )
    return m


def _mode_filename(mode: str, slot: Optional[str] = None) -> str:
    """File name for a mode save: <mode>.xml or <mode>_<slot>.xml."""
    m = _validate_mode(mode)
    if slot is None:
        return f"{m}.xml"
    s = _sanitize_filename(str(slot))
    return f"{m}_{s}.xml"


def _parse_profile_xml(path: Path) -> Optional[dict]:
    """Parse a profile.xml file. Returns None when missing/unreadable."""
    try:
        root = load_xml_file(str(path), strict=False)
        if root is None or root.tag != "profile":
            return None
        pid = int(root.get("id", "0") or 0)
        name = root.get("name", "") or ""
        def _num(key: str, default: int = 0) -> int:
            try:
                return int(float(root.get(key, str(default)) or default))
            except (TypeError, ValueError):
                return default
        return {
            "id": pid,
            "name": name,
            "created": _num("created"),
            "last_played": _num("last_played", _num("created")),
            "playtime_s": _num("playtime_s"),
        }
    except Exception as e:
        warning(f"Could not parse profile file '{path}': {e}")
        return None


def _write_profile_xml(prof_dir: Path, pid: int, name: str,
                       created: int, last_played: int, playtime_s: int) -> None:
    """Write profile.xml in the launcher-compatible format."""
    from xml.sax.saxutils import escape as _escape
    prof_dir.mkdir(parents=True, exist_ok=True)
    safe_name = _escape(name, {'"': "&quot;"})
    content = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        f'<!-- Milk Toast Taco profile #{pid} — future game saves live in this folder too. -->\n'
        f'<profile id="{pid}" name="{safe_name}" '
        f'created="{int(created)}" last_played="{int(last_played)}" '
        f'playtime_s="{int(playtime_s)}" />\n'
    )
    tmp = prof_dir / (PROFILE_FILE + ".tmp")
    try:
        tmp.write_text(content, encoding="utf-8")
        os.replace(tmp, prof_dir / PROFILE_FILE)
    except Exception:
        try:
            if tmp.exists():
                tmp.unlink()
        except OSError:
            pass
        raise


def _profile_id_from_dirname(dirname: str) -> Optional[int]:
    """Extract N from 'profile_N' (case-insensitive). None when not matching."""
    d = str(dirname).strip().lower()
    if not d.startswith("profile_"):
        return None
    try:
        n = int(d[len("profile_"):])
    except ValueError:
        return None
    return n if 1 <= n <= MAX_PROFILES else None


def _resolve_profile_dirname(profile) -> str:
    """Normalize a profile reference to its 'profile_N' dirname.

    Accepts ints (1), numeric strings ("1"), dirnames ("profile_1"), or
    display names ("FunnyTom777 (Dev)" — resolved by scanning profile.xml
    files in the default save dir). Raises ValueError when unresolvable.
    """
    if isinstance(profile, int):
        if 1 <= profile <= MAX_PROFILES:
            return f"profile_{profile}"
        raise ValueError(f"Profile id out of range 1..{MAX_PROFILES}: {profile}")
    text = str(profile).strip()
    if text.isdigit():
        n = int(text)
        if 1 <= n <= MAX_PROFILES:
            return f"profile_{n}"
        raise ValueError(f"Profile id out of range 1..{MAX_PROFILES}: {profile}")
    lowered = text.lower()
    if lowered.startswith("profile_"):
        if _profile_id_from_dirname(text) is not None:
            return lowered
        raise ValueError(f"Invalid profile '{profile}' (expected profile_1..profile_{MAX_PROFILES})")
    # Display-name lookup in the default save dir.
    base = _base_dir()
    for dirname in list_profiles():
        meta = _parse_profile_xml(base / dirname / PROFILE_FILE)
        if meta and str(meta.get("name", "")).strip().lower() == lowered:
            return dirname
    raise ValueError(f"Unknown profile '{profile}' (no matching profile_N folder or display name)")


def _resolve_profile_dir(profile, base: Path) -> Path:
    """Resolve a profile reference to its directory Path under `base`."""
    if isinstance(profile, int) or str(profile).strip().lower().startswith("profile_") \
            or str(profile).strip().isdigit():
        return base / _resolve_profile_dirname(profile)
    # Display-name lookup under the given base dir (tests use overrides).
    lowered = str(profile).strip().lower()
    for child in sorted(base.glob("profile_*")):
        if not child.is_dir():
            continue
        meta = _parse_profile_xml(child / PROFILE_FILE)
        if meta and str(meta.get("name", "")).strip().lower() == lowered:
            return child
    raise ValueError(f"Unknown profile '{profile}'")


def _sanitize_profile_name(name: str) -> str:
    """Validate a profile display name. Returns the stripped name."""
    text = str(name).strip() if name is not None else ""
    if not text:
        raise ValueError("Profile name must not be empty")
    if len(text) > 48:
        raise ValueError("Profile name must be 48 characters or fewer")
    if "/" in text or "\\" in text or ".." in text:
        raise ValueError("Profile name must not contain path separators")
    if _profile_id_from_dirname(text) is not None or text.strip().isdigit():
        raise ValueError(f"Profile name '{text}' is ambiguous with profile_N ids, pick another name")
    return text


def list_profiles(directory: Optional[str] = None) -> List[str]:
    """Return profile dirnames (e.g. ["profile_1"]) present, sorted by id."""
    base = _base_dir(directory)
    found = []
    for child in base.glob("profile_*"):
        if not child.is_dir():
            continue
        if _profile_id_from_dirname(child.name) is None:
            continue
        if not (child / PROFILE_FILE).is_file():
            continue
        found.append((int(child.name.split("_")[1]), child.name))
    found.sort()
    return [d for _, d in found]


def get_profile_metadata(profile: str, directory: Optional[str] = None) -> dict:
    """Return metadata for one profile: id, name, times + per-mode save info.

    Raises ValueError when the profile does not exist.
    """
    base = _base_dir(directory)
    try:
        dirname = _resolve_profile_dir(profile, base).name
    except ValueError:
        raise ValueError(f"Profile '{profile}' does not exist")
    meta = _parse_profile_xml(base / dirname / PROFILE_FILE)
    if meta is None:
        raise ValueError(f"Profile '{profile}' does not exist")
    modes = {}
    for m in VALID_MODES:
        modes[m] = get_save_info(dirname, m, directory=directory)
    return {
        "profile": dirname,
        "id": meta["id"],
        "name": meta["name"],
        "created": meta["created"],
        "last_played": meta["last_played"],
        "playtime_s": meta["playtime_s"],
        "modes": modes,
    }


def get_active_profile(directory: Optional[str] = None) -> Optional[str]:
    """Return the active profile dirname (e.g. "profile_1") or None.

    Mirrors the launcher fallback: a missing/invalid pointer resolves to
    the first existing profile; None only when no profiles exist at all.
    """
    base = _base_dir(directory)
    try:
        root = load_xml_file(str(base / ACTIVE_PROFILE_FILE), strict=False)
        if root is not None and root.tag == "active_profile":
            pid = int(root.get("id", "0") or 0)
            if 1 <= pid <= MAX_PROFILES:
                dirname = f"profile_{pid}"
                if (base / dirname / PROFILE_FILE).is_file():
                    return dirname
    except Exception as e:
        warning(f"Could not read active profile: {e}")
    profiles = list_profiles(directory=directory)
    return profiles[0] if profiles else None


def set_active_profile(profile: str, directory: Optional[str] = None) -> bool:
    """Set the active profile pointer (launcher-compatible format).

    Emits save.profile_switched. Raises ValueError when the profile
    does not exist. Returns True on success.
    """
    base = _base_dir(directory)
    try:
        dirname = _resolve_profile_dir(profile, base).name
    except ValueError:
        # Fall back to default-dir display-name resolution for nicer errors.
        dirname = _resolve_profile_dirname(profile)
    pid = _profile_id_from_dirname(dirname)
    if pid is None or not (base / dirname / PROFILE_FILE).is_file():
        raise ValueError(f"Profile '{profile}' does not exist")
    old = None
    try:
        root = load_xml_file(str(base / ACTIVE_PROFILE_FILE), strict=False)
        if root is not None and root.tag == "active_profile":
            old_id = int(root.get("id", "0") or 0)
            if 1 <= old_id <= MAX_PROFILES:
                old = f"profile_{old_id}"
    except Exception:
        old = None
    content = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!-- Milk Toast Taco launcher state: selected profile 1-20. -->\n'
        f'<active_profile id="{pid}" />\n'
    )
    (base / ACTIVE_PROFILE_FILE).write_text(content, encoding="utf-8")
    _emit("save.profile_switched", {"old_profile": old, "new_profile": dirname})
    return True


def create_profile(profile_name: str, directory: Optional[str] = None) -> str:
    """Create a new profile folder with the next free id (1..MAX_PROFILES).

    The display name is stored in profile.xml's name attribute (bridging
    numeric launcher ids <-> human names). When no active profile is set,
    the new profile becomes active.

    Emits save.profile_created. Returns the profile dirname (e.g.
    "profile_3") — a truthy string. Raises ValueError on invalid/duplicate
    names, RuntimeError when all 20 slots are taken.
    """
    name = _sanitize_profile_name(profile_name)
    base = _resolve_save_dir(directory)
    lowered = name.lower()
    for dirname in list_profiles(directory=directory):
        meta = _parse_profile_xml(base / dirname / PROFILE_FILE)
        if meta and str(meta.get("name", "")).strip().lower() == lowered:
            raise ValueError(f"A profile named '{name}' already exists ({dirname})")
    used = {_profile_id_from_dirname(d) for d in list_profiles(directory=directory)}
    free = next((n for n in range(1, MAX_PROFILES + 1) if n not in used), None)
    if free is None:
        raise RuntimeError(f"All {MAX_PROFILES} profile slots are taken")
    dirname = f"profile_{free}"
    now = int(time.time())
    _write_profile_xml(base / dirname, free, name, now, now, 0)
    if get_active_profile(directory=directory) is None:
        set_active_profile(dirname, directory=directory)
    _emit("save.profile_created", {
        "profile": dirname,
        "name": name,
        "timestamp": _now_iso(),
    })
    return dirname


def delete_profile(profile: str, directory: Optional[str] = None) -> bool:
    """Delete a whole profile folder (profile.xml + its mode saves).

    If the deleted profile was active, the pointer falls back to the first
    remaining profile (or is removed when none remain). Emits
    save.profile_deleted. Returns True if the profile existed.
    """
    base = _base_dir(directory)
    try:
        dirname = _resolve_profile_dir(profile, base).name
    except ValueError:
        return False
    target = base / dirname
    if not target.is_dir():
        return False
    shutil.rmtree(target, ignore_errors=True)
    remaining = list_profiles(directory=directory)
    active_path = base / ACTIVE_PROFILE_FILE
    try:
        if remaining:
            set_active_profile(remaining[0], directory=directory)
        elif active_path.is_file():
            active_path.unlink()
    except Exception as e:
        warning(f"Could not fix active profile after deleting '{dirname}': {e}")
    _emit("save.profile_deleted", {"profile": dirname})
    return True


def _touch_profile(prof_dir: Path, playtime_seconds: float = 0.0) -> None:
    """Update a profile's last_played/playtime_s (best-effort, never raises)."""
    try:
        meta = _parse_profile_xml(prof_dir / PROFILE_FILE)
        if meta is None:
            return
        now = int(time.time())
        try:
            extra = max(0, int(float(playtime_seconds or 0.0)))
        except (TypeError, ValueError):
            extra = 0
        _write_profile_xml(prof_dir, meta["id"], meta["name"], meta["created"],
                           now, meta["playtime_s"] + extra)
    except Exception as e:
        warning(f"Could not touch profile '{prof_dir}': {e}")


def _ensure_save_profile(base: Path, profile: Optional[str]) -> Path:
    """Resolve the profile dir for a SAVE, auto-creating profile_1 if needed."""
    if profile is not None:
        try:
            prof_dir = _resolve_profile_dir(profile, base)
        except ValueError:
            raise
        if not (prof_dir / PROFILE_FILE).is_file():
            raise ValueError(f"Profile '{profile}' does not exist")
        return prof_dir
    active = get_active_profile(directory=str(base))
    if active is not None:
        return base / active
    # No profiles at all (fresh dir/tests): create the default one.
    now = int(time.time())
    prof_dir = base / "profile_1"
    _write_profile_xml(prof_dir, 1, DEFAULT_PROFILE_NAME, now, now, 0)
    set_active_profile("profile_1", directory=str(base))
    return prof_dir


def save_profile(
    mode: str = DEFAULT_MODE,
    profile: Optional[str] = None,
    directory: Optional[str] = None,
    playtime_seconds: float = 0.0,
) -> str:
    """Save one game mode into a profile: saves/profile_<N>/<mode>.xml.

    Only providers registered for that mode (plus ["all"] providers) are
    included. Emits save.game_saved and touches the profile metadata.

    Args:
        mode: One of career/multiplayer/military.
        profile: Profile dir/id/display name. None uses the active profile
            (auto-creating profile_1 when none exists).
        directory: Optional override for the save directory (tests).
        playtime_seconds: Session playtime to credit to the profile.

    Returns:
        The path to the written save file.
    """
    m = _validate_mode(mode)
    base = _resolve_save_dir(directory)
    prof_dir = _ensure_save_profile(base, profile)
    file_path = prof_dir / f"{m}.xml"
    systems_el = _collect_provider_states(m)
    path = _write_save_file(file_path, m, systems_el, extra_attrs={
        "profile": prof_dir.name, "mode": m,
    })
    _touch_profile(prof_dir, playtime_seconds)
    _emit("save.game_saved", {
        "profile": prof_dir.name,
        "mode": m,
        "path": path,
        "timestamp": _now_iso(),
    })
    return path


def load_profile(
    mode: str = DEFAULT_MODE,
    profile: Optional[str] = None,
    directory: Optional[str] = None,
    strict: bool = False,
    playtime_seconds: float = 0.0,
) -> bool:
    """Load one game mode from a profile: saves/profile_<N>/<mode>.xml.

    Restores every registered system from the file (loaders resolve by
    system key, so files written before mode filtering still restore).
    Emits save.game_loaded and touches the profile metadata.

    Returns False when the profile/mode file is missing or unparsable
    (raises in strict mode instead).
    """
    m = _validate_mode(mode)
    base = _resolve_save_dir(directory)
    if profile is not None:
        try:
            prof_dir = _resolve_profile_dir(profile, base)
        except ValueError as e:
            if strict:
                raise
            warning(str(e))
            _emit("save.game_loaded", {"profile": str(profile), "mode": m, "success": False})
            return False
    else:
        active = get_active_profile(directory=str(base))
        if active is None:
            if strict:
                from game.core.xml_loader import XMLLoadError
                raise XMLLoadError("No profiles exist, nothing to load")
            warning("No profiles exist, nothing to load")
            _emit("save.game_loaded", {"profile": None, "mode": m, "success": False})
            return False
        prof_dir = base / active
    file_path = prof_dir / f"{m}.xml"
    root = load_xml_file(str(file_path), strict=strict)
    if root is None:
        _emit("save.game_loaded", {"profile": prof_dir.name, "mode": m, "success": False})
        return False
    save_version = root.get("version")
    if save_version != str(SAVE_VERSION):
        warning(
            f"Save '{prof_dir.name}/{m}' was written with version {save_version}, "
            f"current version is {SAVE_VERSION}. Attempting load anyway "
            f"(no migrations defined yet)."
        )
    _restore_systems(root, f"{prof_dir.name}/{m}")
    _touch_profile(prof_dir, playtime_seconds)
    _emit("save.game_loaded", {"profile": prof_dir.name, "mode": m, "success": True})
    return True


def get_save_info(
    profile: str,
    mode: str = DEFAULT_MODE,
    directory: Optional[str] = None,
    slot: Optional[str] = None,
) -> dict:
    """Describe a profile-mode save without restoring it.

    Returns a dict with exists, profile, mode, slot, path, name, version,
    saved_at, systems (keys present), size_bytes. ``exists`` is False when
    the file is missing (other fields still present, values None/empty).
    """
    m = _validate_mode(mode)
    base = _base_dir(directory)
    try:
        prof_dir = _resolve_profile_dir(profile, base)
        dirname = prof_dir.name
    except ValueError:
        dirname = str(profile)
        prof_dir = base / dirname
    filename = _mode_filename(m, slot)
    file_path = prof_dir / filename
    info: dict = {
        "exists": False,
        "profile": dirname,
        "mode": m,
        "slot": slot,
        "path": str(file_path),
        "name": None,
        "version": None,
        "saved_at": None,
        "systems": [],
        "size_bytes": 0,
    }
    if not file_path.is_file():
        return info
    try:
        info["size_bytes"] = file_path.stat().st_size
    except OSError:
        pass
    root = load_xml_file(str(file_path), strict=False)
    if root is None:
        return info
    info.update({
        "exists": True,
        "name": root.get("name", file_path.stem),
        "version": root.get("version"),
        "saved_at": root.get("saved_at"),
    })
    systems_el = root.find("systems")
    if systems_el is not None:
        info["systems"] = sorted(
            el.get("key", "") for el in systems_el.findall("system") if el.get("key")
        )
    return info


def auto_save(
    profile: Optional[str] = None,
    mode: str = DEFAULT_MODE,
    slot: str = "autosave_1",
    directory: Optional[str] = None,
) -> str:
    """Write a per-profile auto-save slot: <profile>/<mode>_<slot>.xml.

    Emits save.auto_save (not save.game_saved). Returns the path written.
    """
    m = _validate_mode(mode)
    base = _resolve_save_dir(directory)
    prof_dir = _ensure_save_profile(base, profile)
    filename = _mode_filename(m, slot)
    systems_el = _collect_provider_states(m)
    path = _write_save_file(prof_dir / filename, filename[:-4], systems_el,
                            extra_attrs={"profile": prof_dir.name, "mode": m})
    _touch_profile(prof_dir)
    _emit("save.auto_save", {
        "profile": prof_dir.name,
        "mode": m,
        "slot": _sanitize_filename(str(slot)),
        "path": path,
        "timestamp": _now_iso(),
    })
    return path


def migrate_legacy_save(
    save_name: str,
    profile: Optional[str] = None,
    mode: str = DEFAULT_MODE,
    directory: Optional[str] = None,
    delete_source: bool = False,
) -> str:
    """Convert a flat saves/<name>.xml save into saves/profile_<N>/<mode>.xml.

    Reads the legacy file without touching live systems, then writes it
    into the profile with profile/mode attributes. Emits save.game_saved
    with a migrated_from field. Raises FileNotFoundError when the legacy
    file is missing/corrupt. Returns the new path.
    """
    m = _validate_mode(mode)
    base = _resolve_save_dir(directory)
    data = load_save(save_name, directory=directory)
    if data is None:
        raise FileNotFoundError(f"Legacy save '{save_name}' not found or corrupt")
    meta = data.pop("_meta", {})
    prof_dir = _ensure_save_profile(base, profile)
    file_path = prof_dir / f"{m}.xml"
    systems_el = ET.Element("systems")
    for key, state in data.items():
        el = value_to_element("system", state)
        el.set("key", str(key))
        systems_el.append(el)
    # Preserve the original saved_at when available.
    path = _write_save_file(file_path, m, systems_el, extra_attrs={
        "profile": prof_dir.name, "mode": m,
    })
    if meta.get("saved_at"):
        try:
            tree = ET.parse(path)
            tree.getroot().set("saved_at", str(meta["saved_at"]))
            ET.indent(tree.getroot(), space="  ")
            _atomic_write(tree, file_path)
        except Exception as e:
            warning(f"Could not preserve saved_at during migration: {e}")
    _touch_profile(prof_dir)
    if delete_source:
        delete_save(save_name, directory=directory)
    _emit("save.game_saved", {
        "profile": prof_dir.name,
        "mode": m,
        "path": path,
        "timestamp": _now_iso(),
        "migrated_from": save_name,
    })
    return path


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
