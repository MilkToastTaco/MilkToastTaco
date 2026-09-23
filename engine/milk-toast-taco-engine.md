⚠️⚠️⚠️ **CURRENTLY SOFT DEPRECATED** No further development as of now. May be revisted in future ⚠️⚠️⚠️


# THE MILK TOAST TACO ENGINE! (V0.3 design doc - Bevy + PyBevy)

> V0.1 (below) proposed: Rust + PyO3, Python owns windowing/input, Rust owns
> rendering/physics, Rapier eventually, F11 world editor.
> V0.2 kept that direction but made it Python-owned with optional Rust acceleration.
> V0.3 (current) pivots to **Bevy game engine + PyBevy integration** for a more
> robust foundation. Bevy provides ECS, rendering, physics, and asset pipeline
> out-of-the-box, while PyBevy bridges Python game logic to Bevy ECS.
> Nothing below removes working functionality (per `ai_instructions.md`).

## Why the shift to Bevy? (23/09/2026)

The custom wgpu renderer approach (V0.2) would require building substantial
engine infrastructure from scratch:
- Scene graph/hierarchy system
- Asset loading pipeline (GLTF, textures, materials)
- Material system (PBR, shaders, lighting)
- Lighting system (directional, point, spot, shadows)
- Camera system with multiple projections
- Post-processing pipeline (bloom, SSAO, etc.)
- Physics integration
- UI system

**Bevy provides all of this battle-tested and production-ready**, allowing us
to focus on game logic rather than engine infrastructure. Additionally, PyBevy
offers a clean Python↔Rust bridge that's more performant and type-safe than
JSON file handoff.

The shift represents moving from "build an engine" to "use an engine and build
a game on top of it" — a more pragmatic approach that leverages the Bevy
community's work while keeping MTT's unique game logic in Python.

## 1. What MTT already has (survey, Sep 2026)

The repo is **not** an empty field waiting for an engine — it's a working,
data-driven simulation core with stable decoupling patterns. The engine must
treat these as its ABI, not replace them:

- **Command registry** (`game/core/command_registry.py`): the single
  dashboard↔systems bridge. `@command("system.verb")` + `execute()` /
  `list_commands()`, auto-discovers any new file under `game/core/` or
  `engine/`. All dashboards (pywebview `CommandBridgeMixin` in
  `game/core/renderer/bridge.py`, Textual V5, XMB) and tools (vehicle dyno)
  already go through it. Golden rule from `tools/vehicle_dyno.py`: *never
  import system internals, never read XML directly — go through
  `execute()` + bus*.
- **Central bus** (`game/core/bus.py`): pub/sub with `*`/`**` wildcards,
  priorities, `post()`/`drain()` deferred delivery, sticky events, 256-entry
  history + replay, XML defs in `data/bus_events.xml` (warn-only validation),
  ECS `attach_world` + `WorldBusSystem`, optional output bridge. Wallet/state
  and player_manager already emit (`economy.balance_changed`,
  `player.add/move/remove`); vehicles emit `vehicle.*`; cargo emits
  `cargo.loaded/unloaded`.
- **Universal output** (`game/core/output.py`): one import for every system to
  reach the player. Ring buffer (512), poll (`get_output`) + push
  (`subscribe`), level/channel/source routing, file log for warnings/errors.
  `orchestrator.warning/inform_player` route through it.
- **ECS** (`game/core/ecs/`): `World` (entities/components/queries/systems,
  `to_dict`/`from_dict`), component registry, XML prefabs + archetypes with
  inheritance, `ecs.*` commands, `ecs` save provider.
- **Saves** (`game/core/systems/save_manager.py` + `save_registry.py` +
  `xml_codec.py`): atomic tmp+replace writes, per-provider graceful failure,
  canonical keys (`state`/`gametime`/`bank`/`ecs`/`vehicle_sim`/…), legacy
  alias resolution (`time`→`gametime`, `wallet`/`economy` slices), per-item
  load grace. Convention: `saves/` = game saves, `saves_world1/` = ASCII
  renderer cache only.
- **Data-first systems**: everything loads from `data/` XML (graceful +
  warn, never crash): items, vehicles (`data/vehicles/<family>/<model>.xml`
  + `definitions.xml`, `extends=` inheritance, year/family), vehicle parts
  (`data/vehicle_parts/<mfr>/<category>/`, turbos/diffs/fitment/mounts,
  `vehicle_validate.py` enforces zero-issues), cargo (`data/cargo/` types +
  volumes), radio, bus events, ECS prefabs, banks, jobs, NPCs, properties.
- **Sim systems with `tick()`**: vehicles (14 subsystem helpers +
  `vehicle_system.py` orchestrator: spawn/tick/fuel/damage/save, 13+
  `vehicle.*` commands), cargo mass-factor hooks, radio word-by-word `tick()`
  with dropout, `gametime_manager` (scales, sleep, `time.*` commands),
  police/phone/bank/finance/inventory/player_ownership/license_plates.
- **Renderers/frontends (all Python-owned windows)**: `main.py` launcher TUI
  (questionary/rich, subprocess launches, `main_config.xml` onboarding);
  Ascii1 pygame renderer; dashboard_v2 pywebview XMB; dashboard_v5 Textual
  prompt; `torsion/` Panda3D + DearPyGui wrapper (`App`/`Scene`/`Renderer`,
  headless backend for tests); `game/core/renderer/3d/mtt_3d.py`;
  `tools/vehicle_dyno.html` pywebview frontend.
- **Conventions** (`ai_instructions.md`): prefer XML for game data (CSV where
  needed), never hardcode data, modularity + graceful errors, backwards
  compatible APIs, comment code, completion log + release notes under
  `docs/release_notes/`, major features get `docs/*.md`.

Implication: the engine's job is **loop + scene + providers (render/input/
physics/audio)**, not systems, data, commands, bus, saves, or UI. Those stay
Python and stay stable.

## 2. V0.3 proposal: Bevy-based engine with PyBevy integration

**Major shift from V0.2:** Instead of building a custom engine with optional
Rust acceleration, we adopt **Bevy** as the foundation and use **PyBevy** to
bridge Python game logic to Bevy's ECS. This eliminates the need to build
rendering, physics, asset loading, and other engine features from scratch.

Key changes from V0.2:
- **Bevy ECS is authoritative**, not Python ECS
- **PyBevy provides direct Python↔Rust bridge** instead of JSON file handoff
- **Custom wgpu renderer is obsolete** - replaced by Bevy's renderer
- **Single ECS system** - no competing Python/Bevy ECS implementations
- **Hot reload support** via PyBevy for rapid Python iteration

```
+----------------------------------------------------------+
| MTT Engine (Python package under engine/)                |
|  Loop (fixed-step tick) -> bus.drain + World.update +    |
|  system ticks (vehicle/radio/gametime/...)               |
|  Scene snapshot (ECS query, JSON-like dicts only)        |
|  Providers: Render / Input / Physics / Audio / Asset     |
|  Python ref implementations first; Rust impls optional   |
+---- execute()/list_commands() ---- bus ---- output ------+
| Systems (unchanged): vehicles/cargo/radio/ECS/state/...  |
| Data (unchanged): data/**/*.xml via xml_loader           |
| Saves (unchanged): save_manager + providers              |
+----------------------------------------------------------+
| Frontends (unchanged, Python windows): launcher, Ascii1, |
| dashboard_v2/v5, XMB, torsion/Panda3D, dyno, headless    |
+----------------------------------------------------------+
```

### 2.1 Non-goals / hard rules

1. **No new overlapping systems.** New capability close to an existing one
   goes *into* the existing system (per `ai_instructions.md`).
2. **Engine never imports a frontend toolkit** (pygame/pywebview/Qt/Panda3D)
   directly — only through a `RendererProvider`/`InputProvider` interface.
   Same for systems: engine calls them via `command_registry.execute()` and
   listens via `bus.subscribe()`, never via private imports (dyno golden
   rule, generalized).
3. **XML stays the data contract.** Engine reads data only through
   `xml_loader` (+ existing validators); no binary formats, no hardcoded
   specs.
4. **Backwards compatible.** Existing `*.` commands, bus topics, save keys,
   and `output` polling keep working. New engine commands are additive
   (`engine.*`, `world.*`, `scene.*`).
5. **Graceful everywhere.** One bad provider/system/listener warns and
   continues — never kills the tick (mirrors `World.update`, bus `_deliver`,
   save per-provider try/except).
6. **Headless-first.** Everything must run with a `NullRenderer` +
   scripted input (tests, CI, dyno `--smoke` pattern) before any windowed
   backend lands.

### 2.2 Package layout (Bevy + PyBevy integration)

`pyproject.toml` already ships `engine*` and `command_registry` already scans
`engine/`, so Bevy integration is auto-visible to every dashboard with zero
registry edits:

```
engine/
  milk-toast-taco-engine.md   # this doc
  mtt_engine/                 # Python bridge layer to Bevy
    __init__.py
    bevy_bridge.py   # PyBevy integration: Python ↔ Bevy ECS bridge
    commands.py      # @command engine.* / bevy.* wrappers
    compatibility.py # Python ECS compatibility layer during migration
    save_hook.py     # Save provider integration with Bevy scenes
  native/            # Bevy + PyBevy Rust application
    Cargo.toml       # bevy + pybevy dependencies
    src/
      lib.rs         # PyO3 module (if needed for custom functions)
      main.rs        # Bevy app with PyBevyPlugin
      components.rs  # Bevy components with #[derive(PyComponent)]
      systems.rs     # Bevy systems (rendering, physics, input)
  archive/
    wgpu_renderer/  # OBSOLETE: custom wgpu renderer (moved from native/src/bin/mtt_cube.rs)
    # Note: The wgpu cube demo (mtt_cube.rs) was a good proof of concept but is
    # now superseded by Bevy's renderer. Preserved in archive for reference.
```

Why `engine/native/` for Bevy? Keeps the Rust Bevy app as a separate
compilable unit that can be built with `cargo run --manifest-path
engine/native`. The Bevy app is the "game client" that players run, while
`engine/mtt_engine/` provides the Python bridge layer.

### 2.3 The tick (Bevy + Python systems integration)

The game loop is driven by Bevy's `App::run()`, with Python systems integrated
via PyBevy:

1. **Bevy Schedule**: Bevy runs its own systems (rendering, physics, input)
   according to its schedule (Startup, Update, FixedUpdate, etc.)
2. **Python Systems via PyBevy**: PyBevy plugin calls Python systems at
   designated points in the Bevy schedule (e.g., `with_update_system("game_logic")`)
3. **Time**: Bevy's `Time` resource advances; Python systems read time via
  bridge or keep separate `gametime_manager` for game logic time
4. **Game Logic**: Python systems (vehicles, economy, AI, cargo) run via
  PyBevy, operating on Bevy ECS entities through the bridge
5. **Bus**: Python systems continue using `bus.post()`/`bus.drain()` as before;
  Bevy systems can emit events that Python listens to via bridge
6. **Rendering**: Bevy's rendering pipeline handles presentation automatically
   based on entity transforms and components
7. **Input**: Bevy's input system captures keyboard/mouse/gamepad; Python
  receives normalized input events via bridge

Bevy handles fixed timestep for physics (via `FixedUpdate`), while rendering
runs as fast as possible. Python systems can run at appropriate frequencies
(e.g., game logic at 10-20 Hz, physics at 60 Hz).

### 2.4 Bevy + PyBevy integration (replaces provider model)

Instead of custom provider interfaces, we leverage Bevy's built-in systems
and PyBevy for Python integration:

- **Rendering**: Bevy's built-in PBR renderer with 2D/3D support, lighting,
  shadows, post-processing. No custom renderer needed. Bevy handles
  windowing via winit, rendering via its own pipeline.
- **Physics**: Use Bevy's physics integration (via `bevy_rapier3d` or similar)
  or implement custom physics as Bevy systems. Python sends physics intents
  (throttle, steering, forces) via bridge; Bevy handles integration.
- **Input**: Bevy's input system captures keyboard, mouse, gamepad input.
  Python receives normalized input events via PyBevy bridge for game logic.
- **Audio**: Bevy has audio support; can integrate with existing Python
  radio system via bridge or migrate to Bevy audio over time.
- **Assets**: Bevy's asset pipeline with GLTF support replaces custom asset
  loading. Python can still access XML data via existing `xml_loader` for
  game logic that depends on it.
- **Python Bridge**: PyBevy provides the integration layer:
  - `#[derive(PyComponent)]` on Rust components makes them accessible from Python
  - Python systems can query and mutate Bevy entities directly
  - Hot reload support for rapid iteration
  - Type-safe component access via generated Python wrappers

### 2.5 Scene & world model (Bevy ECS as source of truth)

- **Source of truth**: Bevy ECS is the authoritative entity/component storage.
  Bevy entities and components hold the actual game state. Python systems
  operate on Bevy entities via PyBevy bridge.
- **Python Compatibility Layer**: During migration, maintain Python ECS
  compatibility so existing systems continue working. Python ECS commands
  (`ecs.spawn`, `ecs.query`, etc.) are re-implemented to call Bevy via bridge.
- **Spawning/Editing**: Continue using command-based approach
  (`ecs.spawn_prefab`, `vehicle.spawn`, `cargo.load`) but these commands now
  operate on Bevy entities. F11 world-editor can be implemented as egui overlay
  in Bevy or as dashboard panel during transition.
- **Saves**: Use Bevy's scene serialization (via `bevy_reflect`) for
  entity/component state. Python save providers continue to work for
  non-ECS data (economy, player state, etc.). Bridge coordinates save/load
  between Bevy scenes and Python save system.

### 2.6 Commands / bus topics (additive only)

- Commands: `engine.start/stop/pause/step/tick/status`,
  `engine.set_timescale`, `world.list/spawn/move/delete`,
  `scene.snapshot/inspect` (all `@command`, `player` vs `dev` categories
  per registry rules).
- Bus: reuse `ecs.tick`, `game.tick` (wire `gametime_manager` → `game.tick`
  per to_do.md while here), `vehicle.*`, `cargo.*`, `economy.*`,
  `player.*`; new `engine.started/stopped/paused/tick`,
  `scene.updated` (throttled — never per-entity spam).

### 2.7 Phased roadmap (Bevy migration)

- **Phase 0 — Bevy + PyBevy proof of concept**: Set up basic Bevy app with
  PyBevy plugin in `engine/native/`. Define core Bevy components
  (Position, Velocity, Transform) with `#[derive(PyComponent)]`. Create simple
  Python system that modifies Bevy entities. Verify hot reload works.
  Replace wgpu cube demo with basic Bevy equivalent.
- **Phase 1 — Python bridge layer**: Implement `engine/mtt_engine/bevy_bridge.py`
  with PyBevy integration. Create compatibility layer for existing Python ECS
  commands to call Bevy instead of local World. Update game systems to work
  with Bevy entities via the bridge.
- **Phase 2 — Game systems migration**: Migrate core game systems (vehicles,
  economy, cargo, AI) to use Bevy ECS via PyBevy bridge. Implement component
  mapping from Python dataclasses to Bevy components. Update save/load to use
  Bevy's scene serialization.
- **Phase 3 — Full Bevy integration**: Move rendering completely to Bevy
  (PBR, lighting, shadows). Integrate Bevy physics or keep Rapier via Bevy.
  Remove custom wgpu renderer. Consolidate asset loading into Bevy's pipeline.
  Remove Python ECS World (now just passthrough).
- **Phase 4 — Cleanup and optimization**: Remove legacy Python ECS code.
  Optimize PyBevy bridge for performance. Add egui UI overlay for debugging.
  Implement in-game console and editor tools.
- **Explicitly later**: audio engine, networking/multiplayer (see
  `docs/Multiplayer_system.md` + `ideas/multiplayer-company-system.md`),
  animal system (`ideas/animal-system.md`).

### 2.8 Testing & acceptance

- **Bevy + PyBevy integration test**: Basic Bevy app with PyBevy plugin
  that can spawn entities via Python, run a few ticks, and verify entities
  exist in Bevy world. Test hot reload functionality.
- **Python bridge test**: Verify Python commands (`ecs.spawn`, `vehicle.spawn`)
  correctly create Bevy entities with expected components. Test component
  mapping between Python dataclasses and Bevy components.
- **Game systems integration test**: Run existing game systems (vehicles,
  economy) against Bevy entities via bridge. Verify save/load round-trips
  work with Bevy scene serialization.
- **Performance guard**: Benchmark PyBevy bridge overhead vs previous
  JSON handoff. Ensure tick time stays within budget as systems migrate.
- **Follow repo gates**: Full suite green (`game/core/tests` + `tests/`),
  validator zero-issues on data, release note + completion-log entry.

### 2.9 Decisions (23/09/2026, Bevy architecture)

1. **Engine Foundation**: Bevy game engine instead of custom wgpu renderer.
  Bevy provides ECS, rendering, physics, asset pipeline out-of-the-box.
2. **Integration**: PyBevy for Python ↔ Bevy ECS bridge instead of JSON
  file handoff. Direct PyO3 calls for performance and type safety.
3. **Authoritative ECS**: Bevy ECS is the single source of truth, not
  competing Python ECS. Python systems operate on Bevy entities via bridge.
4. **Migration Strategy**: Phased approach starting with proof of concept,
  then bridge layer, then systems migration, then full integration.
5. **Game Logic in Python**: Keep Python for game logic (vehicles, economy,
  AI, cargo) while Bevy handles rendering, physics, input, and low-level systems.
6. **Hot Reload**: Leverage PyBevy's hot reload for rapid Python iteration
  during development.

### 2.4b Movement authority — updated for Bevy integration

With Bevy ECS as authoritative, movement integration is handled by Bevy systems:

- **Bevy owns movement integration**: Bevy physics (via Rapier or custom)
  handles position updates at 60 Hz (FixedUpdate). Python sends movement
  intents (throttle, steering, brake) via PyBevy bridge.
- **Python sends intents, not positions**: Python game logic computes
  high-level decisions (e.g., "accelerate to 50 km/h", "turn left") and sends
  these as intents to Bevy. Bevy's physics system handles the actual
  position integration.
- **No double handling**: Exactly one integrator (Bevy) owns position updates.
  Python never directly modifies entity positions; it only sends intents.
- **Frequency separation**: Python game logic runs at lower frequency
  (10-20 Hz) for economy, AI, decisions; Bevy physics runs at 60 Hz for
  smooth movement integration.

if Python integrates positions AND Rust integrates
positions, that's double handling plus an FFI copy every tick. So the rule
is: **exactly one integrator owns position at a time — never both.**

- **Now (Phase 0/1): Python owns movement.** `vehicle_physics.step` /
  `move_pos` in `game/core/systems/vehicles/vehicle_physics.py` is tested,
  data-driven (XML specs, mass/fuel/damage factors), and cheap — a few
  hundred movers is microseconds of Python. Rust gets *render-only scene
  diffs* (`[{id, pos, rot, ...}]` for changed entities), never re-integrates.
  Copy cost stays tiny because we send diffs, not the full world.
- **Later (Phase 3, only if profiling says so): Rust owns movement.**
  Python stops integrating and instead sends *intents*
  (`throttle/steer/brake` via `vehicle.input`) + static specs once; Rapier
  integrates and returns transforms. Authority moves wholesale — it is
  never split per-frame.
- **The split that avoids duplication long-term:** Python = low-frequency
  game logic (decisions, economy, damage, cargo, 10–20 Hz) → intents;
  Rust = high-frequency integration (60 Hz transforms) → scene diffs.
  Each layer owns a different frequency/abstraction, so nothing is computed
  twice.

Net: Bevy handling movement integration is the right call because it provides
battle-tested physics, efficient parallel processing, and seamless integration
with rendering. Python focuses on game logic decisions while Bevy handles the
low-level physics integration.

### 2.10 Direction (23/09/2026): Bevy-based engine with PyBevy integration

Decided: **Bevy game engine** is MTT's future foundation, replacing the custom
wgpu renderer. This leverages Bevy's battle-tested ECS, rendering, physics,
and asset pipeline instead of building from scratch.

- **Bevy Engine (Rust) owns:** ECS (authoritative), rendering (PBR, lighting,
  shadows), physics (via Bevy integration or Rapier), input handling, cameras,
  asset loading (GLTF support), window management (winit). The thing a *player*
  runs.
- **Python owns:** game logic systems (vehicles, economy, AI, cargo), XML data,
  saves, and high-level game rules. Python systems call into Bevy ECS via
  **PyBevy** bridge.
- **PyBevy Integration:** Direct PyO3 bridge between Python and Bevy ECS.
  Rust components marked with `#[derive(PyComponent)]` are accessible from
  Python. Python systems can query and mutate Bevy entities directly.
  Supports hot reload for rapid iteration.
- **Architecture:** Single authoritative ECS (Bevy), not two competing systems.
  Python game logic talks to Bevy ECS via PyBevy, not to a separate Python ECS.
- **Existing Dashboards:** ASCII/pygame, V2 pywebview, V5 prompt, XMB, dyno
  remain as **reference/dev tools**, kept working and green in CI, but no new
  features. The player experience is the Bevy client.
- **Custom wgpu Renderer:** The current `mtt_cube` wgpu renderer is **obsolete**
  and will be removed. Bevy's renderer is more capable, better maintained,
  and includes features we'd need to build anyway (lighting, shadows, PBR,
  asset pipeline).

#### Why Bevy over custom wgpu?

Building a full engine from raw wgpu would require implementing:
- Scene graph/hierarchy
- Asset loading pipeline
- Material system (PBR, shaders)
- Lighting system (directional, point, spot lights)
- Shadow mapping
- Camera system with multiple projections
- Post-processing (bloom, SSAO, etc.)
- Input handling across platforms
- Physics integration
- UI system

Bevy provides all of this out-of-the-box, battle-tested by a large community,
with excellent documentation and active development. We can focus on game logic
rather than engine infrastructure.

#### Migration Strategy

**Phase 1: Foundation (Proof of Concept)**
- Set up basic Bevy app with PyBevy plugin
- Define core Bevy components (Position, Velocity, Transform, etc.) with
  `#[derive(PyComponent)]`
- Create simple Python system that modifies Bevy entities
- Replace wgpu cube demo with basic Bevy equivalent
- Verify PyBevy hot reload works

**Phase 2: Bridge Python Game Systems**
- Modify Python ECS commands to call Bevy instead of local World
- Create compatibility layer: Python dataclass → Bevy component mapping
- Update game systems (vehicles, economy, etc.) to work with Bevy entities
- Keep Python component registry for backward compatibility during transition

**Phase 3: Full Integration**
- Move rendering completely to Bevy
- Integrate Bevy physics or keep Rapier via Bevy
- Replace custom component registry with Bevy reflection
- Migrate save/load to use Bevy's scene serialization
- Keep Python for game logic, economy, AI systems

**Phase 4: Cleanup**
- Remove custom wgpu renderer (`mtt_cube`)
- Remove Python ECS World (now just a passthrough/compatibility layer)
- Consolidate asset loading into Bevy's asset pipeline
- Remove JSON file handoff (replaced by direct PyO3 calls)

#### Benefits of Bevy + PyBevy Approach

- **Single ECS:** No confusion about which system is authoritative
- **Type Safety:** Rust components with Python wrappers maintain type safety
- **Performance:** Direct PyO3 calls vs JSON file polling
- **Hot Reload:** Edit Python code, press F5, see changes immediately
- **Asset Pipeline:** Bevy's GLTF support vs building custom loaders
- **Community:** Large ecosystem, plugins, and documentation
- **Future-Proof:** Active development, modern rendering features
- **Less Maintenance:** Leverage Bevy vs maintaining custom engine code

---
---

# THE MILK TOAST TACO ENGINE! (V0.1 design doc)

- Rust based engine for Milk Toast Taco
- **PyO3** - Rust uses PyO3 to expose functions to Python as if they were native Python modules!
- Windowing managed by python (Python passes rust window handle) Then python can manage input etc, and just feed information to Rust (Which will handle proformance critical stuff like *rendering* and *physics*)
- Rapier Physics (eventually, not at first)



- Should be VERY easy to use on the python side, but still very powerfull for milk toast tacos needs.
and very EXTENDABLE (and modular)


### Misc Ideas: (Eventually)
- `F11` in-game to open **World Editor**!
