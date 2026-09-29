# This is Milk Toast Taco itself (`mtt_game`, Bevy 2D).

- Launched from the Launcher (`launcher/`) — the launcher spawns
  `target/{debug,release}/mtt_game(.exe)` with
  `--mode= --profile= --save=` args (accepted, save wiring comes later;
  see `find_game_binary` in `launcher/src/main.rs`).
- Or run directly: `cargo run -p mtt_game`
  (`-- --vehicle <stem>` starts in that catalog vehicle).
- Vehicle choosing: `src/vehicles.rs` builds the roster from the real
  `data/vehicles/` defs (per-vehicle `<arcade>` tuning via
  `systems/gameplay/vehicle_system/vehicle_arcade.rs`, art with Ram
  top-down fallback); `V` or the top-bar `Vehicles` button opens the
  switcher menu (switching keeps position, zeroes speed).
- Top-down driving: `src/drive.rs` (arcade physics, pure + tested),
  `src/scene.rs` (follow camera, truck sprite, ground), `src/overlay.rs`
  (session bar + vehicle menu + speed/hdg/pos/vehicle readout + FPS).
- Map Editor: `src/map_editor.rs` + `src/map_data.rs` + `src/terrain.rs` —
  press `E` (or the top-bar `Editor` button, or launch with `--editor`) to
  pause driving and edit the world in place: roads (Draw clicks append
  points with a live ghost preview, Select drags them, `1`/`2` switch) and
  terrain paint (Paint tool `3`: drag to stamp colour dabs with a
  see-through brush ring, wheel sizes the brush, palette with color
  pickers + per-terrain layer so paint can sit under or over the roads).
  Ground base is grass green (`#4B983B`, editable per map). Panel clicks
  never leak through to the canvas. Saves to `data/maps/*.xml`; closing
  the editor restamps `default.xml` live so you drive what you drew —
  no restart. `Set active` publishes any file to `default.xml`.
- Roads: `src/roads.rs` tiles the 2-lane texture along Catmull-Rom splines
  (pure + tested) and stamps `data/maps/default.xml` when it parses —
  saving the editor map as `default.xml` + restart is the full round trip.
  Missing texture/file = no roads, never a broken game.
- Art lives once at the repo root (`assets/` — 2D, 3D, logos); the game
  keeps no per-crate copy and resolves it at startup.
- Controls: WASD/arrows drive, V vehicles, E map editor, R resets to the
  spawn marker, Esc quits (closes the editor first when open).
  `cargo run -p mtt_game -- --editor` opens straight into the editor.
- The eframe/egui UI era (configurator, systems, detached-renderer
  protocol) is archived under `archive/game_eframe/` — systems get
  re-imagined here as the driving game grows, not ported blindly.
