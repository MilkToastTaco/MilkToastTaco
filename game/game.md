# This is Milk Toast Taco itself (`mtt_game`, Bevy 2D).





## Legacy Game2D Notice — v0.2.0

Starting with Milk Toast Taco v0.2.0, the legacy `game2d/` implementation is no longer supported as a playable game.

The `game2d/` directory will remain in the repository because certain components and systems are still used by the newer `game3d/` implementation.

However, significant changes to shared infrastructure, including the `data/` directory, dependencies, resources and other internal systems, mean that the original Game2D implementation may no longer compile or function correctly.

There are no guarantees that Game2D will remain playable in future releases.

**Development priority has shifted entirely to `game3d/`.**

The legacy Game2D source code is retained for compatibility with existing systems, reference and historical purposes.






- Launched from the Launcher (`launcher/`) — the launcher spawns
  `target/{debug,release}/mtt_game(.exe)` with
  `--mode= --profile=` args. The selected profile's wallet is loaded and
  saved; one profile = one save (see `docs/profiles_and_saves.md`).
- Or run directly: `cargo run -p mtt_game`
  (`-- --vehicle <stem>` starts in that catalog vehicle).
- Vehicle choosing: `src/vehicles.rs` builds the roster from the real
  `data/vehicles/` defs (per-vehicle `<arcade>` tuning via
  `src/gameplay/vehicle_system/vehicle_arcade.rs`, art with Ram
  top-down fallback); `V` or the top-bar `Vehicles` button opens the
  switcher menu (switching keeps position, zeroes speed).
- Top-down driving: `src/drive.rs` (bicycle physics, pure + tested),
  `src/scene.rs` (follow camera, truck sprite, ground), `src/overlay.rs`
  (session bar + vehicle menu + speed/hdg/pos/vehicle readout + FPS).
- Walking mode: `src/walk.rs` (foot physics, faces travel, pure + tested)
  + `src/avatar.rs` (Driving/Walking mode). `E` hops out (car must be
  nearly stopped) and back in (must stand within ~150px of the car); the
  walker sprite is `assets/2D/characters/cute_little_player_guy_small1.png`
  and the camera follows whoever owns the input.
- Unified input: `src/input.rs` — keyboard (WASD/arrows, `E`) plus gamepad
  (left stick steers/walks, triggers + stick-Y pedals, `A`/South hops
  in/out). Menus stay keyboard-only for now.
- Inventory: `src/gameplay/inventory_system/` (weight-based sack, no
  fixed slots — pure + tested, loads real `data/items.xml`) + `src/inventory.rs`
  (50 KG player sack, spawns with 2x bread loaf + 1x water bottle); `Tab` or
  the top-bar `Inventory` button opens the sack window (weight bar + carried
  stacks with −1 buttons + demo pickup list with weight-checked +1 buttons).
- Map Editor: `src/map_editor.rs` + `src/map_data.rs` + `src/terrain.rs` —
  press `P` (or the top-bar `Editor` button, or launch with `--editor`) to
  pause driving and edit the world in place: roads (Draw clicks append
  points with a live ghost preview, Select drags them, `1`/`2` switch) and
  terrain paint (Paint tool `3`: drag to stamp colour dabs with a
  see-through brush ring, wheel sizes the brush, palette with color
  pickers + per-terrain layer so paint can sit under or over the roads).
  Ground base is grass green (`#4B983B`, editable per map). Panel clicks
  never leak through to the canvas. Saves to `data/maps/*.xml`; closing
  the editor restamps `default.xml` live so you drive what you drew —
  no restart. `Set active` publishes any file to `default.xml`.
- Props: `src/props.rs` + `data/props.xml` (one `<prop>` row per placeable:
  art under `assets/`, display size, `circle`/`rect` collider + offsets,
  `blocks="vehicle,walk"` mask, shadow radius, Z). Trees block, bushes are
  soft, cones nudge, arrows are paint; new props are one PNG + one XML row.
  Editor Props tool (`4`) picks from the live catalog; unknown map kinds are
  kept but skipped at stamp time.
- Collision: `src/collision.rs` (`CollisionPlugin`) — push-out + slide:
  static prop colliders stop the truck (oriented box) and the walker (disc),
  and the parked car stops feet. Rebuilt on every base restamp so driving
  collides with what it sees; editor previews never block. Pure math +
  tested (`circle`/`OBB`/`SAT`).
- Roads: `src/roads.rs` tiles the 2-lane texture along Catmull-Rom splines
  (pure + tested) and stamps `data/maps/default.xml` when it parses —
  saving the editor map as `default.xml` + restart is the full round trip.
  Missing texture/file = no roads, never a broken game.
- Art lives once at the repo root (`assets/` — 2D, 3D, logos); the game
  keeps no per-crate copy and resolves it at startup.
- Day clock: `src/day_cycle.rs` (`DayCyclePlugin`, `TimeOfDay` resource —
  24h wrap, auto-cycle + speed, paused in the editor). Lighting reads it;
  the dormant calendar sim can feed it later with one bridge system.
- Event bus: `src/bus.rs` (`EventBusPlugin` + shared `BusResource`) over
  `src/engine/engine_event_bus.rs` — one pub/sub pipe every system
  shouts/listen through (`emit` now, `post` for end-of-frame, drained in
  `Last`). Gameplay sims plug their `EventSink`s in with
  `bus_sink_for(&bus.0, "source")`, so new features connect without
  importing (or breaking) old ones — see `docs/bus.md` for the
  add-only evolution rules (`data/bus_events.xml`).
- Lighting + shadows: `src/lighting.rs` (`LightingPlugin`, real-time 2D
  lights via `bevy_firefly`) — auto day/night cycle (ambient brightness +
  tint, moon fill trailing the camera), per-vehicle headlight cone
  (`<arcade headlight_*>` mount: origin ahead of the bumper, throw +
  spread per rig; see `docs/vehicle_authoring.md`), walker lantern + hand-held
  flashlight cone on foot at night (own Auto/On/Off toggle), muzzle-flash pop
  per gunshot (toggle), on-foot line-of-sight vision glow with Off/Night/
  On-foot-dim/Always-dim policy (trees block view like they block light),
  Darkness slider
  for how black nights get, and soft dynamic shadows from tree/truck/walker
  occluders.
  `L` opens the lighting window (clock slider, cycle speed, Auto/On/Off
  headlights), `N` jumps to midnight; the cycle pauses while the editor
  is open.
- Couch multiplayer: `src/players.rs` (`PlayersPlugin`, `PlayersRoster`) —
  press `M` (or the top-bar `Players` button) for the lobby: 1–4 players,
  each pointed at the keyboard (one assignable slot, anyone can claim it)
  or their own gamepad. Every player owns a car + walker + hop in/out on
  their own controller (floating nametags in P2 blue / P3 green / P4 pink,
  P1 stays white; trucks keep real paint). Bodies (`DriveState`/`WalkState`/
  `AvatarMode`/`PlayerInventory`/`PlayerStatus`) live on the player entities,
  so all systems are per-player by construction — solo is just a 1-roster.
  `Tab` sacks are per-player (picker row in the window); couch cars bump
  each other. Details + next steps (per-player garages): see
  `docs/multiplayer.md` + `docs/player_status.md`.
- Controls: WASD/arrows (or pad stick/`RT`/`LT`/D-pad-X) drive/walk — pads
  drive on triggers only (stick-Y never throttles), E (or pad `X`) hop
  in/out, V vehicles, Tab inventory, P map editor, L lighting
  (sets everyone's switches), N midnight, M multiplayer lobby, pad `Y`
  toggles your lights (headlights driving, flashlight on foot), R resets to
  the spawn marker, Esc quits (closes the editor first when open).
  `cargo run -p mtt_game -- --editor` opens straight into the editor.
- Roads: sealed, gravel, and dirt surfaces (`type="dirt"`/`"dirty"` in map
  files, "Dirty" in the editor surface picker); missing art stamps nothing,
  never a broken game.
- The eframe/egui UI era (configurator, systems, detached-renderer
  protocol) is archived under `archive/game_eframe/` — systems get
  re-imagined here as the driving game grows, not ported blindly.
