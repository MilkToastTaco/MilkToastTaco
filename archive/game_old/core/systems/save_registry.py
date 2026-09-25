"""
Save/Load registry for MTT.

Systems register a (save_fn, load_fn) pair under a unique key. The save
manager (manager.py) iterates this registry and never imports individual
systems directly — mirrors the @command decorator pattern used by the dev
console command registry (see docs/dashboard_plan.md). Adding save support
to a new system (bank, career, weather, ...) never requires editing the
save manager itself.

Mode support: providers may declare which game modes they belong to
("career", "multiplayer", "military"). The default is ["all"] (every
mode). ``get_providers(mode=...)`` filters accordingly so each mode's
save file only contains its own systems.
"""

from __future__ import annotations

from typing import Any, Callable, Dict, List, Optional, Tuple

# key -> (save_fn, load_fn)
# save_fn: () -> JSON-serializable state
# load_fn: (state) -> None, restores the system from that state
_PROVIDERS: Dict[str, Tuple[Callable[[], Any], Callable[[Any], None]]] = {}

# Game modes known to the save system. "all" is a wildcard meaning every mode.
ALL_MODES: Tuple[str, ...] = ("career", "multiplayer", "military")
ALL_MARKER = "all"

# key -> normalized list of modes (e.g. ["all"] or ["career", "military"])
_PROVIDER_MODES: Dict[str, List[str]] = {}


def _normalize_modes(modes: Optional[List[str]]) -> List[str]:
    """Normalize a modes argument to a lowercase list; ["all"] when empty/None."""
    if not modes:
        return [ALL_MARKER]
    seen: List[str] = []
    for m in modes:
        m = str(m).strip().lower()
        if not m or m in seen:
            continue
        if m != ALL_MARKER and m not in ALL_MODES:
            raise ValueError(
                f"Unknown save mode '{m}'. Valid modes: {list(ALL_MODES)} + ['{ALL_MARKER}']"
            )
        seen.append(m)
    return seen or [ALL_MARKER]


def register_save_provider(
    key: str,
    save_fn: Callable[[], Any],
    load_fn: Callable[[Any], None],
    modes: Optional[List[str]] = None,
) -> None:
    """
    Register a system's save/load functions.

    Args:
        key: Unique key this system's data is stored under in the save file.
        save_fn: Zero-arg callable returning JSON-serializable state.
        load_fn: One-arg callable that restores state from what save_fn produced.
        modes: Which game modes include this provider (e.g. ["career"]).
            Defaults to ["all"] (every mode). Pass a subset to make a
            system mode-specific without touching the save manager.
    """
    if key in _PROVIDERS:
        try:
            from game.core.systems.orchestrator import warning
            warning(f"Save provider '{key}' registered twice, overwriting previous registration")
        except ImportError:
            pass
    _PROVIDERS[key] = (save_fn, load_fn)
    _PROVIDER_MODES[key] = _normalize_modes(modes)


def register_mode_provider(
    mode: str,
    providers: Dict[str, Tuple[Callable[[], Any], Callable[[Any], None]]],
) -> None:
    """
    Bulk-register providers for one game mode.

    Args:
        mode: One of career/multiplayer/military.
        providers: Mapping key -> (save_fn, load_fn) registered for that mode.
    """
    m = str(mode).strip().lower()
    if m not in ALL_MODES:
        raise ValueError(f"Unknown save mode '{mode}'. Valid modes: {list(ALL_MODES)}")
    for key, fns in providers.items():
        save_fn, load_fn = fns
        register_save_provider(key, save_fn, load_fn, modes=[m])


def get_providers(mode: Optional[str] = None) -> Dict[str, Tuple[Callable[[], Any], Callable[[Any], None]]]:
    """Return providers, optionally filtered to one game mode.

    Args:
        mode: None/"all" returns everything (legacy behavior); otherwise
            only providers registered for that mode (plus ["all"] providers).
    """
    if mode is None or str(mode).strip().lower() in ("", ALL_MARKER):
        return dict(_PROVIDERS)
    m = str(mode).strip().lower()
    if m not in ALL_MODES:
        raise ValueError(f"Unknown save mode '{mode}'. Valid modes: {list(ALL_MODES)}")
    out: Dict[str, Tuple[Callable[[], Any], Callable[[Any], None]]] = {}
    for key, fns in _PROVIDERS.items():
        allowed = _PROVIDER_MODES.get(key, [ALL_MARKER])
        if ALL_MARKER in allowed or m in allowed:
            out[key] = fns
    return out


def get_provider_modes(key: str) -> List[str]:
    """Return the mode list for one provider (["all"] when unregistered/legacy)."""
    return list(_PROVIDER_MODES.get(key, [ALL_MARKER]))


def providers_for_mode(mode: str) -> List[str]:
    """Return sorted provider keys included in one game mode."""
    return sorted(get_providers(mode).keys())


def get_all_modes() -> List[str]:
    """Return the known game modes."""
    return list(ALL_MODES)


def unregister_all() -> None:
    """Clear the registry. Useful for test isolation."""
    _PROVIDERS.clear()
    _PROVIDER_MODES.clear()
