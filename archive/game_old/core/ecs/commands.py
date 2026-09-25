"""
MTT ECS — dashboard commands (`ecs.*`).

All commands operate on the shared default World so dashboards and the
REPL work without threading a World through every call. Game code that
owns its own World should call world methods directly instead.

    from game.core.command_registry import execute
    execute("ecs.spawn_prefab", prefab="townsfolk")
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional

try:
    from game.core.command_registry import command as _command
except ImportError:  # pragma: no cover - fallback for isolated imports
    def _command(*a, **k):
        def _d(fn):
            return fn
        return _d


def _world():
    from game.core.ecs.world import get_default_world
    return get_default_world()


@_command("ecs.spawn", "Create an empty ECS entity", category="dev")
def ecs_spawn() -> int:
    """Create an empty entity on the default world. Returns the entity id."""
    return _world().create_entity()


@_command("ecs.destroy", "Destroy an ECS entity and its components", category="dev")
def ecs_destroy(entity_id: int) -> bool:
    """Destroy an entity. Returns True if it existed."""
    return _world().destroy_entity(int(entity_id))


@_command("ecs.spawn_prefab", "Spawn an XML prefab into the default world", category="player")
def ecs_spawn_prefab(prefab: str, overrides: Optional[Dict[str, Dict[str, Any]]] = None) -> int:
    """Spawn prefab `prefab` with optional per-component field overrides."""
    from game.core.ecs.prefabs import spawn_prefab
    return spawn_prefab(_world(), prefab, overrides=overrides)


@_command("ecs.spawn_archetype", "Spawn an XML archetype into the default world", category="player")
def ecs_spawn_archetype(archetype: str, overrides: Optional[Dict[str, Dict[str, Any]]] = None) -> int:
    """Spawn archetype `archetype` with optional per-component field overrides."""
    from game.core.ecs.prefabs import spawn_archetype
    return spawn_archetype(_world(), archetype, overrides=overrides)


@_command("ecs.add_component", "Add/set a component on an entity", category="dev")
def ecs_add_component(entity_id: int, type: str, fields: Optional[Dict[str, Any]] = None) -> bool:
    """Add component `type` with `fields` dict to an entity. Returns True on success."""
    from game.core.ecs.component import component_from_dict
    world = _world()
    if not world.has_entity(int(entity_id)):
        raise ValueError(f"Entity {entity_id} does not exist")
    inst = component_from_dict(str(type), dict(fields or {}))
    world.add_component(int(entity_id), inst)
    return True


@_command("ecs.remove_component", "Remove a component from an entity", category="dev")
def ecs_remove_component(entity_id: int, type: str) -> bool:
    """Remove component `type` from an entity. Returns True if removed."""
    return _world().remove_component(int(entity_id), str(type))


@_command("ecs.get", "Get all components of an entity as dict", category="player")
def ecs_get(entity_id: int) -> Dict[str, Any]:
    """Return {component type: fields} for one entity (empty if missing)."""
    from game.core.ecs.component import component_to_dict
    comps = _world().get_entity_components(int(entity_id))
    return {k: component_to_dict(v) for k, v in comps.items()}


@_command("ecs.list", "List entity ids on the default world", category="player")
def ecs_list() -> List[int]:
    """Return sorted entity ids on the default world."""
    return _world().entities()


@_command("ecs.query", "Find entities having ALL listed component types", category="player")
def ecs_query(types: List[str]) -> List[int]:
    """Return entity ids having every component type in `types`."""
    if isinstance(types, str):
        types = [t.strip() for t in types.split(",") if t.strip()]
    return _world().query_entities(*list(types or []))


@_command("ecs.prefabs", "List available prefab + archetype names", category="player")
def ecs_prefabs() -> Dict[str, List[str]]:
    """Return {"prefabs": [...], "archetypes": [...]} from the XML registry."""
    from game.core.ecs.prefabs import list_archetypes, list_prefabs
    return {"prefabs": list_prefabs(), "archetypes": list_archetypes()}


__all__ = [
    "ecs_spawn",
    "ecs_destroy",
    "ecs_spawn_prefab",
    "ecs_spawn_archetype",
    "ecs_add_component",
    "ecs_remove_component",
    "ecs_get",
    "ecs_list",
    "ecs_query",
    "ecs_prefabs",
]
