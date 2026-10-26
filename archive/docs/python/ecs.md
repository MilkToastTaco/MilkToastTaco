# ECS (Entity Component System)

Standalone game-object layer in `game/core/ecs/`. New gameplay objects go here
instead of new per-system global dicts. Existing systems (`player_manager`,
`state`, ...) are **not** migrated yet — they work unchanged.

## Quick start

```python
from game.core.ecs import World, Position, Velocity, spawn_prefab

world = World()
eid = world.create_entity()
world.add_component(eid, Position(x=1, y=0, z=3))
world.query(Position)  # [(eid, (pos,))]

spawn_prefab(world, "bob")  # from data/ecs_prefabs.xml
```

## Layout

- `component.py` — `register_component` decorator + type registry + dict converters.
- `components.py` — built-ins: `Name`, `Position`, `Velocity`, `Health`, `Tags`, `Description`.
- `system.py` — `System` base (`name`, `priority`, `required`, `enabled`, `update(world, dt)`).
- `world.py` — `World` (entities, components, queries, systems, save/load) + default-world singleton.
- `prefabs.py` — XML archetypes/prefabs with inheritance + `spawn_prefab` / `spawn_archetype`.
- `commands.py` — `ecs.*` dashboard commands on the default world.

## Custom components

```python
from dataclasses import dataclass
from game.core.ecs import register_component

@register_component
@dataclass
class Money:
    balance: float = 0.0
```

No central list — registration by import is enough. XML/save/commands resolve by name.

## Custom systems

```python
from game.core.ecs import System

class MovementSystem(System):
    priority = 10
    required = ("Position", "Velocity")
    def update(self, world, dt):
        for _eid, (pos, vel) in world.query_by_name(*self.required):
            pos.x += vel.x * dt
            pos.y += vel.y * dt
            pos.z += vel.z * dt

world.add_system(MovementSystem())
world.update(dt=0.016)
```

Systems run by ascending `priority`. One failing system logs a warning, never kills the tick.

## XML prefabs + archetypes (`data/ecs_prefabs.xml`)

```xml
<ecs>
  <archetypes>
    <archetype name="actor">
      <component type="Position"><x>0</x><y>0</y><z>0</z></component>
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
```

Resolution order for a prefab: `archetype` → parent prefab (`inherits`) → own components.
Child fields override parent fields per component; lists (e.g. `Tags`) replace wholesale.
Field text parses as bool → int → float → string, then coerces to the dataclass field type.

API: `load_ecs_defs()`, `list_prefabs()`, `list_archetypes()`, `resolve_prefab(name)`,
`resolve_archetype(name)`, `spawn_prefab(world, name, overrides=None)`,
`spawn_archetype(world, name, overrides=None)`.

## Queries

```python
world.query(Position, Velocity)        # classes
world.query_by_name("Position")        # strings (XML/dashboard friendly)
world.query_entities(Position)         # just ids
```

All require EVERY listed type. Empty list when nothing matches — never an error.

## Save / load

`World.to_dict()` / `World.from_dict()` round-trip plain data. The default world is
registered under save key `"ecs"`, so `save_manager.save_game()` / `load_game()`
include ECS automatically. Unknown component types on load are skipped with a warning.

## Dashboard commands (`ecs.*`)

`ecs.spawn`, `ecs.destroy`, `ecs.spawn_prefab`, `ecs.spawn_archetype`,
`ecs.add_component`, `ecs.remove_component`, `ecs.get`, `ecs.list`, `ecs.query`,
`ecs.prefabs` — all on the shared default world (`get_default_world()`).
Game code owning its own `World` should call methods directly.

## Migration plan (later)

Legacy systems stay as-is for now. When migrating (e.g. `player_manager`):
keep the old function signatures as thin adapters over a `World` + components,
so callers and saves keep working while storage moves to ECS.
