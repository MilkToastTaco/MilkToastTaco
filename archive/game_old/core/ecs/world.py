"""
MTT ECS — World (entity + component storage, queries, systems, save/load).

The World is the single owner of ECS state. Entities are plain ints;
components are dataclass instances stored per type:

    world = World()
    eid = world.create_entity()
    world.add_component(eid, Position(x=1, y=2, z=3))
    world.query(Position, Velocity)  # -> [(eid, (pos, vel)), ...]

A process-wide default World backs the `ecs.*` dashboard commands and
the "ecs" save provider so dashboards work without threading a World
through every call. Tests should use `World()` directly or
`reset_default_world()` for isolation.

Save shape (JSON-safe, also XML-codec safe via save_manager):
    {"next_id": 7, "entities": {"3": {"Position": {"x": 1.0, ...}}, ...}}
Unknown component types on load are skipped with a warning (forward compat).
"""

from __future__ import annotations

from typing import Any, Dict, List, Optional, Tuple, Type

from game.core.ecs.component import (
    component_from_dict,
    component_to_dict,
    get_component_type,
)
from game.core.ecs.system import System


class World:
    """Container for entities, components, and systems."""

    def __init__(self) -> None:
        # All live entity ids.
        self._entities: set[int] = set()
        # type name -> {entity id -> component instance}
        self._components: Dict[str, Dict[int, Any]] = {}
        # Ordered logic systems (sorted by priority on update/add).
        self._systems: List[System] = []
        # Monotonic id source (never reused, survives save/load).
        self._next_id: int = 1

    # -- entities ------------------------------------------------------
    def create_entity(self) -> int:
        """Create a new entity and return its id."""
        eid = self._next_id
        self._next_id += 1
        self._entities.add(eid)
        return eid

    def destroy_entity(self, entity_id: int) -> bool:
        """Remove an entity and all its components. Returns True if it existed."""
        try:
            eid = int(entity_id)
        except (TypeError, ValueError):
            return False
        if eid not in self._entities:
            return False
        self._entities.discard(eid)
        for store in self._components.values():
            store.pop(eid, None)
        return True

    def has_entity(self, entity_id: int) -> bool:
        """Return True if the entity exists."""
        try:
            return int(entity_id) in self._entities
        except (TypeError, ValueError):
            return False

    @property
    def entity_count(self) -> int:
        """Number of live entities."""
        return len(self._entities)

    def entities(self) -> List[int]:
        """Return sorted list of live entity ids."""
        return sorted(self._entities)

    def clear(self) -> None:
        """Remove all entities, components, and reset the id counter."""
        self._entities.clear()
        self._components.clear()
        self._next_id = 1

    # -- components ----------------------------------------------------
    @staticmethod
    def _type_name(comp_or_type: Any) -> str:
        """Normalize a component instance/class/string to its registry name."""
        if isinstance(comp_or_type, str):
            return comp_or_type.strip()
        if isinstance(comp_or_type, type):
            return comp_or_type.__name__
        return type(comp_or_type).__name__

    def add_component(self, entity_id: int, component: Any) -> Any:
        """Attach a component instance to an entity (overwrites same type).

        Raises:
            TypeError: If the entity id cannot be coerced to int, or the
                component is None.
            KeyError: If no live entity has this id (backwards compatible).
        """
        if component is None:
            raise TypeError("add_component requires a component instance, got None")
        try:
            eid = int(entity_id)
        except (TypeError, ValueError) as exc:
            raise TypeError(f"Invalid entity id {entity_id!r}: must be int-coercible") from exc
        if eid not in self._entities:
            raise KeyError(f"Entity {eid} does not exist")
        key = self._type_name(component)
        if get_component_type(key) is None:
            # Auto-register ad-hoc component classes so tests/mods that
            # forget the decorator still work (with a warning).
            try:
                from game.core.ecs.component import register_component as _reg
                from game.core.systems.orchestrator import warning as _warn
                _warn(f"Component '{key}' was not registered; auto-registering")
                _reg(type(component))
            except Exception:
                pass
        store = self._components.setdefault(key, {})
        store[eid] = component
        return component

    def remove_component(self, entity_id: int, comp_type: Any) -> bool:
        """Remove one component type from an entity. Returns True if removed."""
        try:
            eid = int(entity_id)
        except (TypeError, ValueError):
            return False
        key = self._type_name(comp_type)
        store = self._components.get(key)
        if store is None or eid not in store:
            return False
        del store[eid]
        return True

    def get_component(self, entity_id: int, comp_type: Any) -> Optional[Any]:
        """Return the component instance, or None if entity/type missing."""
        try:
            eid = int(entity_id)
        except (TypeError, ValueError):
            return None
        store = self._components.get(self._type_name(comp_type))
        if store is None:
            return None
        return store.get(eid)

    def has_component(self, entity_id: int, comp_type: Any) -> bool:
        """Return True if the entity has this component type."""
        return self.get_component(entity_id, comp_type) is not None

    def get_entity_components(self, entity_id: int) -> Dict[str, Any]:
        """Return {type name -> instance} for one entity (empty if missing)."""
        try:
            eid = int(entity_id)
        except (TypeError, ValueError):
            return {}
        if eid not in self._entities:
            return {}
        result: Dict[str, Any] = {}
        for key, store in self._components.items():
            if eid in store:
                result[key] = store[eid]
        return result

    # -- queries -------------------------------------------------------
    def _resolve_query_types(self, types: Tuple[Any, ...]) -> List[str]:
        """Normalize query args (classes or names) to registry type names."""
        names: List[str] = []
        for t in types:
            if isinstance(t, str):
                names.append(t.strip())
            elif isinstance(t, type):
                names.append(t.__name__)
            else:
                names.append(type(t).__name__)
        return names

    def query(self, *comp_types: Any) -> List[Tuple[int, Tuple[Any, ...]]]:
        """Return [(entity id, (comp, ...)), ...] for entities with ALL given types.

        Accepts component classes or registered type-name strings.
        Empty result (never an error) when no entity matches.
        """
        names = self._resolve_query_types(comp_types)
        if not names:
            return []
        stores = [self._components.get(n, {}) for n in names]
        # Start from the smallest store for fewer membership checks.
        smallest = min(range(len(stores)), key=lambda i: len(stores[i]))
        result: List[Tuple[int, Tuple[Any, ...]]] = []
        for eid in stores[smallest]:
            if eid not in self._entities:
                continue
            comps = []
            ok = True
            for s in stores:
                c = s.get(eid)
                if c is None:
                    ok = False
                    break
                comps.append(c)
            if ok:
                result.append((eid, tuple(comps)))
        result.sort(key=lambda item: item[0])
        return result

    def query_by_name(self, *type_names: str) -> List[Tuple[int, Tuple[Any, ...]]]:
        """String-name alias for query() (used by XML-driven / dashboard code)."""
        return self.query(*type_names)

    def query_entities(self, *comp_types: Any) -> List[int]:
        """Return just entity ids matching ALL given component types."""
        return [eid for eid, _comps in self.query(*comp_types)]

    # -- systems -------------------------------------------------------
    def add_system(self, system: System) -> System:
        """Register a logic system (kept sorted by priority, low first)."""
        if not isinstance(system, System):
            raise TypeError(f"add_system expects a System, got {type(system).__name__}")
        if system not in self._systems:
            self._systems.append(system)
        self._systems.sort(key=lambda s: (s.priority, s.name))
        return system

    def remove_system(self, system_or_name: Any) -> bool:
        """Remove a system by instance or name. Returns True if removed."""
        for s in list(self._systems):
            if s is system_or_name or getattr(s, "name", None) == system_or_name:
                self._systems.remove(s)
                return True
        return False

    def list_systems(self) -> List[System]:
        """Return systems in execution order."""
        return list(self._systems)

    def update(self, dt: float = 0.0) -> None:
        """Run all enabled systems in priority order. One bad system can't kill the tick."""
        for system in list(self._systems):
            if not getattr(system, "enabled", True):
                continue
            try:
                system.update(self, float(dt))
            except Exception as exc:
                try:
                    from game.core.systems.orchestrator import warning as _warn
                    _warn(f"ECS system '{system.name}' failed: {exc}")
                except Exception:
                    pass

    # -- save / load ---------------------------------------------------
    def to_dict(self) -> Dict[str, Any]:
        """Return JSON-safe snapshot {next_id, entities: {id: {type: fields}}}.

        Components that fail to serialize warn (with entity + type) and are
        skipped — never a silent bare-except drop.
        """
        try:
            from game.core.systems.orchestrator import warning as _warn
        except ImportError:
            def _warn(msg): print(msg)
        entities: Dict[str, Any] = {}
        for eid in sorted(self._entities):
            comp_map: Dict[str, Any] = {}
            for key, store in self._components.items():
                if eid in store:
                    try:
                        comp_map[key] = component_to_dict(store[eid])
                    except Exception as exc:
                        _warn(f"ECS save: dropping unserializable '{key}' on entity {eid}: {exc}")
                        continue
            entities[str(eid)] = comp_map
        return {"next_id": self._next_id, "entities": entities}

    def from_dict(self, data: Any) -> None:
        """Replace world contents from a to_dict() snapshot (graceful on bad data)."""
        from game.core.systems.orchestrator import warning as _warn  # lazy, avoids cycles

        if not isinstance(data, dict):
            _warn(f"ECS load: expected dict, got {type(data).__name__}")
            return
        raw_entities = data.get("entities", {})
        if not isinstance(raw_entities, dict):
            _warn("ECS load: 'entities' is not a dict, starting empty")
            raw_entities = {}
        self._entities.clear()
        self._components.clear()
        max_id = 0
        for eid_text, comp_map in raw_entities.items():
            try:
                eid = int(eid_text)
            except (TypeError, ValueError):
                _warn(f"ECS load: skipping invalid entity id {eid_text!r}")
                continue
            if not isinstance(comp_map, dict):
                _warn(f"ECS load: entity {eid} has non-dict components, skipping")
                continue
            self._entities.add(eid)
            max_id = max(max_id, eid)
            for type_name, fields in comp_map.items():
                if get_component_type(str(type_name)) is None:
                    _warn(f"ECS load: unknown component '{type_name}' on entity {eid}, skipping")
                    continue
                if not isinstance(fields, dict):
                    _warn(f"ECS load: component '{type_name}' on entity {eid} is not a dict, skipping")
                    continue
                try:
                    inst = component_from_dict(str(type_name), dict(fields))
                except Exception as exc:
                    _warn(f"ECS load: failed to build '{type_name}' on entity {eid}: {exc}")
                    continue
                self._components.setdefault(str(type_name), {})[eid] = inst
        try:
            saved_next = int(data.get("next_id", max_id + 1))
        except (TypeError, ValueError):
            saved_next = max_id + 1
        self._next_id = max(saved_next, max_id + 1)


# -- process-wide default world (commands + save provider) --------------

_DEFAULT_WORLD: Optional[World] = None


def get_default_world() -> World:
    """Return the shared default World, creating it on first use."""
    global _DEFAULT_WORLD
    if _DEFAULT_WORLD is None:
        _DEFAULT_WORLD = World()
    return _DEFAULT_WORLD


def reset_default_world() -> World:
    """Replace the shared default World with a fresh one (tests use this)."""
    global _DEFAULT_WORLD
    _DEFAULT_WORLD = World()
    return _DEFAULT_WORLD


def _save_ecs() -> Dict[str, Any]:
    """Save provider: snapshot the default world."""
    return get_default_world().to_dict()


def _load_ecs(state: Any) -> None:
    """Load provider: restore the default world from a snapshot."""
    get_default_world().from_dict(state)


# Register with the save system (best-effort so unit imports never crash).
try:
    from game.core.systems.save_registry import register_save_provider as _reg
    _reg("ecs", _save_ecs, _load_ecs)
except Exception:
    pass


__all__ = [
    "World",
    "System",
    "get_default_world",
    "reset_default_world",
]
