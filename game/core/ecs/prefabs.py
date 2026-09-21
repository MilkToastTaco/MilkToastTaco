"""
MTT ECS — XML archetypes + prefabs with inheritance.

Data lives in data/ecs_prefabs.xml (XML per project rules):

    <ecs>
      <archetypes>
        <archetype name="actor">
          <component type="Position"><x>0</x><y>0</y><z>0</z></component>
          <component type="Health"><current>100</current><maximum>100</maximum></component>
        </archetype>
        <archetype name="townsfolk" inherits="actor">
          <component type="Name"><value>Villager</value></component>
        </archetype>
      </archetypes>
      <prefabs>
        <prefab name="bob" archetype="townsfolk">
          <component type="Name"><value>Bob</value></component>
        </prefab>
        <prefab name="bob_hurt" inherits="bob">
          <component type="Health"><current>40</current></component>
        </prefab>
      </prefabs>
    </ecs>

Rules:
- `inherits` chains within the same kind (archetype<-archetype, prefab<-prefab)
  and merges parent-first; child fields override parent fields per component.
- `archetype="name"` on a prefab pulls that archetype's components in first,
  then `inherits` parent prefab, then the prefab's own components.
- Component field text is parsed to int/float/bool/list-of-str generically,
  then coerced to the dataclass field type at spawn time (so XML stays simple).
"""

from __future__ import annotations

import os
from copy import deepcopy
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional

from game.core.ecs.component import coerce_value, get_component_type, _field_hints
from game.core.xml_loader import get_child_elements, load_xml_file
from game.core.systems.orchestrator import warning

# Component map: type name -> {field name -> raw parsed value}
CompMap = Dict[str, Dict[str, Any]]


@dataclass
class ArchetypeDef:
    """Named reusable component bundle (no entity created on load)."""
    name: str
    inherits: Optional[str]
    components: CompMap = field(default_factory=dict)


@dataclass
class PrefabDef:
    """Named spawnable template. May pull from an archetype + parent prefab."""
    name: str
    archetype: Optional[str]
    inherits: Optional[str]
    components: CompMap = field(default_factory=dict)


_ARCHETYPES: Dict[str, ArchetypeDef] = {}
_PREFABS: Dict[str, PrefabDef] = {}
_LOADED_PATH: Optional[str] = None


def _parse_primitive(text: str) -> Any:
    """Parse one XML text value to bool/int/float/str (in that order)."""
    t = (text or "").strip()
    if t.lower() in ("true", "false", "yes", "no", "y", "n", "1", "0"):
        # Keep "1"/"0" numeric-safe: only map explicit bool words + true/false.
        if t.lower() in ("true", "false"):
            return t.lower() == "true"
        if t.lower() in ("yes", "y"):
            return True
        if t.lower() in ("no", "n"):
            return False
    try:
        return int(t)
    except ValueError:
        pass
    try:
        return float(t)
    except ValueError:
        pass
    return t


def _parse_component_el(comp_el) -> Optional[tuple[str, Dict[str, Any]]]:
    """Parse <component type="X"><field>value</field>...</component>."""
    ctype = (comp_el.get("type") or "").strip()
    if not ctype:
        warning("ECS prefab: <component> missing type= attribute, skipping")
        return None
    fields: Dict[str, Any] = {}
    for field_el in list(comp_el):
        tag = (field_el.tag or "").strip()
        if not tag:
            continue
        # Nested <item> children mean an explicit list: <tags><item>a</item>...</tags>
        items = field_el.findall("item")
        if items:
            fields[tag] = [_parse_primitive(i.text or "") for i in items]
        elif len(list(field_el)) > 0:
            # Nested struct without <item> (rare): join text children gracefully.
            warning(f"ECS prefab: component '{ctype}' field '{tag}' has nested elements, storing text only")
            fields[tag] = _parse_primitive(field_el.text or "")
        else:
            fields[tag] = _parse_primitive(field_el.text or "")
    return ctype, fields


def _merge_maps(base: CompMap, override: CompMap) -> CompMap:
    """Deep-merge two component maps (override wins per field)."""
    merged = deepcopy(base)
    for ctype, fields in override.items():
        merged.setdefault(ctype, {}).update(deepcopy(fields))
    return merged


def _load_defs_from_root(root) -> tuple[Dict[str, ArchetypeDef], Dict[str, PrefabDef]]:
    """Parse <ecs> root into archetype/prefab dicts (no inheritance resolved yet)."""
    arch: Dict[str, ArchetypeDef] = {}
    prefs: Dict[str, PrefabDef] = {}

    arch_root = root.find("archetypes")
    if arch_root is not None:
        for el in get_child_elements(arch_root, "archetype"):
            name = (el.get("name") or "").strip()
            if not name:
                warning("ECS prefab: <archetype> missing name=, skipping")
                continue
            inherits = (el.get("inherits") or "").strip() or None
            comp_map: CompMap = {}
            for comp_el in get_child_elements(el, "component"):
                parsed = _parse_component_el(comp_el)
                if parsed is None:
                    continue
                ctype, fields = parsed
                comp_map.setdefault(ctype, {}).update(fields)
            if name in arch:
                warning(f"Duplicate archetype '{name}', overwriting previous entry")
            arch[name] = ArchetypeDef(name=name, inherits=inherits, components=comp_map)

    pref_root = root.find("prefabs")
    if pref_root is not None:
        for el in get_child_elements(pref_root, "prefab"):
            name = (el.get("name") or "").strip()
            if not name:
                warning("ECS prefab: <prefab> missing name=, skipping")
                continue
            inherits = (el.get("inherits") or "").strip() or None
            archetype = (el.get("archetype") or "").strip() or None
            comp_map = {}
            for comp_el in get_child_elements(el, "component"):
                parsed = _parse_component_el(comp_el)
                if parsed is None:
                    continue
                ctype, fields = parsed
                comp_map.setdefault(ctype, {}).update(fields)
            if name in prefs:
                warning(f"Duplicate prefab '{name}', overwriting previous entry")
            prefs[name] = PrefabDef(name=name, archetype=archetype, inherits=inherits, components=comp_map)

    return arch, prefs


def _resolve_path(path: str) -> str:
    """Resolve prefab XML path relative to cwd or project root."""
    if os.path.isabs(path) and Path(path).is_file():
        return path
    candidate = Path(path)
    if candidate.is_file():
        return str(candidate)
    project_root = Path(__file__).resolve().parents[3]
    return str(project_root / path)


def load_ecs_defs(path: str = "data/ecs_prefabs.xml", use_cache: bool = True) -> Dict[str, Any]:
    """Load archetype/prefab definitions from XML.

    Returns {"archetypes": {...}, "prefabs": {...}}. Empty dicts on failure
    (with a warning) so the game keeps running without ECS data.
    """
    global _ARCHETYPES, _PREFABS, _LOADED_PATH
    resolved = _resolve_path(path)
    if use_cache and _ARCHETYPES is not None and _LOADED_PATH == resolved and (_ARCHETYPES or _PREFABS):
        return {"archetypes": dict(_ARCHETYPES), "prefabs": dict(_PREFABS)}

    root = load_xml_file(resolved, strict=False)
    if root is None:
        warning(f"Could not load ECS definitions from {resolved}, using empty registry")
        _ARCHETYPES, _PREFABS, _LOADED_PATH = {}, {}, resolved
        return {"archetypes": {}, "prefabs": {}}

    arch, prefs = _load_defs_from_root(root)
    _ARCHETYPES, _PREFABS, _LOADED_PATH = arch, prefs, resolved
    return {"archetypes": dict(arch), "prefabs": dict(prefs)}


def get_archetype(name: str) -> Optional[ArchetypeDef]:
    """Return an ArchetypeDef by name, loading defaults if cache empty."""
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return _ARCHETYPES.get(name)


def get_prefab(name: str) -> Optional[PrefabDef]:
    """Return a PrefabDef by name, loading defaults if cache empty."""
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return _PREFABS.get(name)


def list_archetypes() -> List[str]:
    """Return sorted archetype names."""
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return sorted(_ARCHETYPES.keys())


def list_prefabs() -> List[str]:
    """Return sorted prefab names."""
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return sorted(_PREFABS.keys())


def clear_cache() -> None:
    """Clear cached definitions (useful for tests)."""
    global _ARCHETYPES, _PREFABS, _LOADED_PATH
    _ARCHETYPES = {}
    _PREFABS = {}
    _LOADED_PATH = None


def resolve_archetype(name: str) -> CompMap:
    """Return the fully-inherited component map for an archetype.

    Raises ValueError on unknown names or circular inheritance.
    """
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return _resolve_archetype_recursive(name, seen=[])


def _resolve_archetype_recursive(name: str, seen: List[str]) -> CompMap:
    if name in seen:
        raise ValueError(f"Circular archetype inheritance: {' -> '.join(seen + [name])}")
    arch = _ARCHETYPES.get(name)
    if arch is None:
        raise ValueError(f"Unknown archetype '{name}'")
    merged: CompMap = {}
    if arch.inherits:
        merged = _merge_maps(merged, _resolve_archetype_recursive(arch.inherits, seen + [name]))
    return _merge_maps(merged, arch.components)


def resolve_prefab(name: str) -> CompMap:
    """Return the fully-inherited component map for a prefab.

    Order: archetype first, then parent prefab chain, then own components.
    Raises ValueError on unknown names or circular inheritance.
    """
    if not _ARCHETYPES and not _PREFABS:
        load_ecs_defs()
    return _resolve_prefab_recursive(name, seen=[])


def _resolve_prefab_recursive(name: str, seen: List[str]) -> CompMap:
    if name in seen:
        raise ValueError(f"Circular prefab inheritance: {' -> '.join(seen + [name])}")
    prefab = _PREFABS.get(name)
    if prefab is None:
        raise ValueError(f"Unknown prefab '{name}'")
    merged: CompMap = {}
    if prefab.archetype:
        merged = _merge_maps(merged, _resolve_archetype_recursive(prefab.archetype, []))
    if prefab.inherits:
        merged = _merge_maps(merged, _resolve_prefab_recursive(prefab.inherits, seen + [name]))
    return _merge_maps(merged, prefab.components)


def _instantiate_components(comp_map: CompMap):
    """Build component instances from a resolved map (coerces field types)."""
    from game.core.ecs.component import component_from_dict  # lazy, avoids cycles
    instances = []
    for ctype, fields in comp_map.items():
        cls = get_component_type(ctype)
        if cls is None:
            warning(f"ECS spawn: unknown component type '{ctype}', skipping")
            continue
        # Coerce each raw XML value to the dataclass field type.
        try:
            hints = _field_hints(cls)
        except Exception:
            hints = {}
        coerced = {k: coerce_value(v, hints.get(k)) for k, v in dict(fields).items()}
        try:
            instances.append(component_from_dict(ctype, coerced))
        except Exception as exc:
            warning(f"ECS spawn: failed to build component '{ctype}': {exc}")
    return instances


def _attach_with_rollback(world, comp_map: CompMap, kind: str, name: str) -> int:
    """Create an entity and attach all components; rollback on any failure.

    If any add_component call fails, the fresh entity (and any components
    already attached) is destroyed so callers never see a half-built entity.

    Raises:
        RuntimeError: If attaching any component fails (entity rolled back).
    """
    eid = world.create_entity()
    try:
        for inst in _instantiate_components(comp_map):
            try:
                world.add_component(eid, inst)
            except Exception as exc:
                warning(f"ECS spawn: failed to attach {type(inst).__name__} to {eid}: {exc}")
                raise RuntimeError(f"Failed to spawn {kind} '{name}': could not attach {type(inst).__name__}") from exc
    except Exception:
        # Roll back the partial entity so failed spawns leave no trace.
        try:
            world.destroy_entity(eid)
        except Exception:
            pass
        raise
    return eid


def spawn_prefab(world, prefab_name: str, overrides: Optional[Dict[str, Dict[str, Any]]] = None) -> int:
    """Spawn a prefab into `world` and return the new entity id.

    Args:
        world: World instance to spawn into.
        prefab_name: Name from <prefabs> in the XML.
        overrides: Optional {component type: {field: value}} merged last,
            so callers can tweak per-spawn (e.g. position).

    Raises:
        ValueError: If the prefab name is unknown.
        RuntimeError: If any component fails to attach (entity rolled back).
    """
    comp_map = resolve_prefab(prefab_name)
    if overrides:
        comp_map = _merge_maps(comp_map, deepcopy(overrides))
    return _attach_with_rollback(world, comp_map, "prefab", prefab_name)


def spawn_archetype(world, archetype_name: str, overrides: Optional[Dict[str, Dict[str, Any]]] = None) -> int:
    """Spawn an archetype directly (same as prefab but from <archetypes>).

    Raises:
        ValueError: If the archetype name is unknown.
        RuntimeError: If any component fails to attach (entity rolled back).
    """
    comp_map = resolve_archetype(archetype_name)
    if overrides:
        comp_map = _merge_maps(comp_map, deepcopy(overrides))
    return _attach_with_rollback(world, comp_map, "archetype", archetype_name)


__all__ = [
    "ArchetypeDef",
    "PrefabDef",
    "load_ecs_defs",
    "get_archetype",
    "get_prefab",
    "list_archetypes",
    "list_prefabs",
    "clear_cache",
    "resolve_archetype",
    "resolve_prefab",
    "spawn_prefab",
    "spawn_archetype",
]
