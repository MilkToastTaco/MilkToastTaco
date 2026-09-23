# THE MILK TOAST TACO ENGINE! (V0.2 design doc)

> V0.1 (below) proposed: Rust + PyO3, Python owns windowing/input, Rust owns
> rendering/physics, Rapier eventually, F11 world editor.
> V0.2 keeps all of that as the long-term direction, but grounds it in what
> MTT *already is* so the engine slots in without rewrites. Nothing below
> removes working functionality (per `ai_instructions.md`).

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

## 2. V0.2 proposal: Python-owned engine, Rust-optional acceleration

Keep the V0.1 spirit (Rust where it counts) but invert the risk: **Phase 0/1
are pure Python and already useful; Rust arrives as an optional PyO3
accelerator behind identical Python APIs.** No flag day, no rewrite, game
runs with or without the compiled extension.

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

### 2.2 Package layout (fits autodiscovery + packaging)

`pyproject.toml` already ships `engine*` and `command_registry` already scans
`engine/`, so new engine code is auto-visible to every dashboard with zero
registry edits:

```
engine/
  milk-toast-taco-engine.md   # this doc
  mtt_engine/                 # NEW: pure-Python reference engine
    __init__.py
    loop.py        # Engine class: fixed-step tick, start/stop/pause/step
    scene.py       # Scene snapshot build/query (ECS + vehicle/cargo views)
    providers.py   # Renderer/Input/Physics/Audio ABCs + Null impls
    render_pygame.py   # later: wraps Ascii1-style pygame present
    render_torsion.py  # later: wraps torsion.App/Scene
    physics_py.py  # kinematic step (delegates to vehicle_physics.step now)
    physics_rapier.py  # later: PyO3/Rapier behind same PhysicsProvider
    assets.py      # XML/data access via xml_loader (no direct ET in engine)
    commands.py    # @command engine.* / world.* / scene.* (thin wrappers)
    save_hook.py   # ONE save provider ("engine": tick, timescale, scene ref)
  native/          # later: Rust crate (PyO3), optional build, same API
```

Why `engine/mtt_engine/` and not `game/core/engine/`? Keeps the engine a
separate shippable layer with its own tests (`engine/mtt_engine/tests/` or
reuse `game/core/tests/` conventions), while `command_registry` picks up its
`@command`s automatically either way.

### 2.3 The tick (fixed-step, matches existing `tick()` systems)

Single canonical loop — `Engine.tick(dt)` and `Engine.run()`:

1. **Input**: `InputProvider.poll()` → normalized actions → `execute()`
   calls (e.g. `vehicle.input`) — never direct system calls.
2. **Time**: advance `gametime_manager` by `dt * timescale`.
3. **Systems**: `World.update(dt)` (ECS + `WorldBusSystem` → `ecs.tick`),
   then `vehicle.tick`, `radio.tick()` (speech/dropout), cargo upkeep —
   each wrapped so one failure warns + continues.
4. **Bus**: `bus.drain()` delivers deferred `post()`s FIFO (bounded per
   tick so `ecs.tick` + `**` bridges can't flood dashboards; default output
   bridge stays narrow, e.g. `player.**`, per to_do.md).
5. **Scene**: rebuild/diff snapshot (ECS `Position`-like query + vehicle
   transforms + cargo/radio state as plain dicts) → hand to renderer.
6. **Present**: `RendererProvider.present(scene_diff)`; `output.get_output()`
   continues to serve text dashboards independently.

`dt` clamping + accumulator (fixed step, e.g. 60 Hz sim, render-as-fast-as
possible or locked) so physics stays deterministic. `engine.pause/step/run`
+ `engine.tick` commands expose this to dashboards and tests.

### 2.4 Providers (the only place Rust ever plugs in)

```python
class RendererProvider:  # present(scene_diff) — pygame/torsion/null
class InputProvider:     # poll() -> [actions] — pygame/pywebview/Qt/scripted
class PhysicsProvider:   # step(body, dt) -> transform — kinematic now, Rapier later
class AudioProvider:     # play/bus hooks — stub (radio speech stays Python tick())
class AssetProvider:     # load_xml/def lookup — thin over xml_loader + caches
```

- **Rendering**: Python owns the window in every phase (matches V0.1:
  "Python passes Rust window handle" — deferred: V0.2 Rust gets *scene
  data*, not a window handle). Backends: `Null` (tests) → `Pygame`
  (Ascii1 path) → `Torsion` (Panda3D path). Rust render, if ever, is just
  another `RendererProvider`.
- **Physics**: `physics_py` delegates to the existing
  `vehicle_physics.step` / `move_pos` kinematic model *today*. `Rapier`
  arrives later as `physics_rapier` implementing the same
  `step(body, dt)` signature — systems never know which is active.
  Vehicle sim stays authoritative for game state; physics only moves
  transforms.
- **Native fast paths (only if profiling says so)**: spatial hash/query,
  math (vec/mat), bus wildcard match, XML hot loops — each a PyO3 module
  with a pure-Python fallback selected at import (`try: from mtt_native
  import ... except ImportError: <python impl>`). Never a hard dependency.

### 2.5 Scene & world model

- **Source of truth stays where it is**: ECS `World` (entities/components),
  `vehicle_system._vehicles`, `state.players`, `gametime`. Engine keeps
  *no* duplicate game state — `scene.py` builds a read-only snapshot
  (plain JSON-like dicts: `{id, pos, rot, vel, kind, label, ...}`) each tick
  for renderers. Diffed before present to keep pywebview/Panda3D cheap.
- **Spawning/editing go through commands**: `ecs.spawn_prefab`,
  `vehicle.spawn`, `cargo.load`, etc. The F11 world-editor idea lands first
  as dev commands (`world.spawn/list/move/delete`, `scene.inspect`) + a
  dashboard overlay panel — native editor window only if the overlay proves
  the workflow.
- **Saves**: one new provider `engine` storing `{tick, timescale, paused,
  scene_ref}` — everything else reuses existing providers. Load order:
  systems first, engine snapshot last.

### 2.6 Commands / bus topics (additive only)

- Commands: `engine.start/stop/pause/step/tick/status`,
  `engine.set_timescale`, `world.list/spawn/move/delete`,
  `scene.snapshot/inspect` (all `@command`, `player` vs `dev` categories
  per registry rules).
- Bus: reuse `ecs.tick`, `game.tick` (wire `gametime_manager` → `game.tick`
  per to_do.md while here), `vehicle.*`, `cargo.*`, `economy.*`,
  `player.*`; new `engine.started/stopped/paused/tick`,
  `scene.updated` (throttled — never per-entity spam).

### 2.7 Phased roadmap

- **Phase 0 — Ref engine skeleton (pure Python, no deps)**: `mtt_engine`
  with `Engine` + Null providers + `engine.*`/`world.*`/`scene.*` commands
  + `engine` save provider + headless tests (spawn → tick → snapshot →
  save/load round-trip). Uses only `execute()`/`bus`/`output`/`xml_loader`.
  Doc: `docs/engine.md`. Release note. *This is the next PR.*
- **Phase 1 — Plug real backends**: `render_pygame` (Ascii1 present path),
  `render_torsion` (wrap `torsion.App`), scripted + pygame input, wire
  `game.tick` emitter + bridge rate guard (clears two to_do.md bus items).
  Dyno-style `--smoke` headless check for the loop.
- **Phase 2 — PyO3 accel (optional)**: `engine/native` Rust crate, math +
  spatial hash behind Python-fallback imports; criterion/pytest benchmarks
  proving the win before any system depends on it.
- **Phase 3 — Rapier + richer render**: `physics_rapier` behind
  `PhysicsProvider`; Rust render experiment only if Phase 2 is clean.
  F11 editor overlay graduates from dashboard panel if used.
- **Explicitly later**: audio engine, networking/multiplayer (see
  `docs/Multiplayer_system.md` + `ideas/multiplayer-company-system.md`),
  animal system (`ideas/animal-system.md`).

### 2.8 Testing & acceptance

- Headless loop test: `Engine(NullRenderer)` spawn prefab + vehicle →
  `tick(N)` → `scene.snapshot` contains them → `save_game`/`load_game`
  round-trips → bus `history("engine.**")` shows ticks. No window, no Rust.
- Provider contract tests: each provider passes the same suite (null +
  real), failures warn-not-crash.
- Perf guard: tick budget assertion (e.g. empty-scene tick < X ms) so
  regressions show up before anyone reaches for Rust.
- Follow repo gates: full suite green (`game/core/tests` + `tests/`),
  validator zero-issues on data, release note + completion-log entry.

### 2.9 Decisions (22/09/2026, from your answers)

1. Location: `engine/mtt_engine/` — engine stays untied from the game.
2. Tick: fixed-step 60 Hz sim + free render (my call, revisit if needed).
3. F11 editor: simplest first — dev commands + dashboard overlay, native later.
4. Rust priority: my call — math/spatial-hash fast paths first, Rapier only
   on measured need (see 2.4b).

### 2.4b Movement authority — why Python integrates for now (no double handling)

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

Net: Python-handling-movement is the right call today because the gameplay
complexity (not raw math) dominates, and the FFI round-trip would cost more
than it saves at MTT's entity counts. We move authority to Rust in one clean
cut later, if/when thousands of bodies or real collisions demand it.

### 2.10 Direction (23/09/2026): Rust 3D client is the way forward

Decided: the Rust 3D engine is MTT's future frontend. Python dashboards
(ASCII/pygame, V2 pywebview, V5 prompt, XMB, dyno) are **reference, not
roadmap** — kept working and green in CI for context, but no new features.

- **Rust "game client" owns:** window (winit, already), input (camera-grade
  today, gameplay intents next), in-game UI/HUD, render, camera. The thing a
  *player* runs. Next UI step: **egui** overlay in `mtt_cube` (fps, entity
  count, selected entity, later a command console).
- **Python owns:** sim systems, XML data, saves, and the protocol
  (`command_registry` / `bus` / `output` / scene snapshots) — plus the dev
  dashboards as maintained reference tools.
- **Between them (two-way protocol):** scene snapshots flow Rust-ward
  (JSON file now, mmap binary later — same helper API), commands/intents
  flow Python-ward (to build: an input queue the Rust client writes,
  e.g. `vehicle.input`-style intents, alongside the scene file).
- **Launcher:** `main.py` has a "Launch 3D engine (Rust)" entry (demo cube
  + scene view with sample data on first run; auto `cargo run` fallback).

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
