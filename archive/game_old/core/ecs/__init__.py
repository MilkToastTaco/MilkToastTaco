"""
MTT Entity Component System (ECS) — standalone game-object layer.

New code should build gameplay objects here instead of adding more
per-system global dicts. Existing systems (player_manager, state, ...)
are intentionally NOT migrated yet — they keep working unchanged and
will be bridged over in a later step.

Quick start:
    from game.core.ecs import World, Position, Velocity, spawn_prefab

    world = World()
    eid = world.create_entity()
    world.add_component(eid, Position(x=1, y=0, z=3))
    world.query(Position)  # -> [(eid, (pos,))]

    spawn_prefab(world, "townsfolk")  # from data/ecs_prefabs.xml
"""

from __future__ import annotations

# Import built-ins first so the component registry is populated.
from game.core.ecs.component import (
    COMPONENT_REGISTRY,
    coerce_value,
    component_from_dict,
    component_to_dict,
    get_component_type,
    list_component_types,
    register_component,
)
from game.core.ecs.components import (
    Description,
    Health,
    Name,
    Position,
    Tags,
    Velocity,
)
from game.core.ecs.system import System
from game.core.ecs.world import World, get_default_world, reset_default_world
from game.core.ecs.prefabs import (
    ArchetypeDef,
    PrefabDef,
    clear_cache as clear_prefab_cache,
    get_archetype,
    get_prefab,
    list_archetypes,
    list_prefabs,
    load_ecs_defs,
    resolve_archetype,
    resolve_prefab,
    spawn_archetype,
    spawn_prefab,
)

__all__ = [
    "COMPONENT_REGISTRY",
    "register_component",
    "get_component_type",
    "list_component_types",
    "component_to_dict",
    "component_from_dict",
    "coerce_value",
    "Name",
    "Position",
    "Velocity",
    "Health",
    "Tags",
    "Description",
    "System",
    "World",
    "get_default_world",
    "reset_default_world",
    "ArchetypeDef",
    "PrefabDef",
    "load_ecs_defs",
    "get_archetype",
    "get_prefab",
    "list_archetypes",
    "list_prefabs",
    "clear_prefab_cache",
    "resolve_archetype",
    "resolve_prefab",
    "spawn_prefab",
    "spawn_archetype",
]
