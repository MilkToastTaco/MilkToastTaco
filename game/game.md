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
- Placeholder roads: `src/roads.rs` tiles the 2-lane texture along a
  hardcoded Catmull-Rom oval (pure + tested; predefined roads replace it).
- Art lives once at the repo root (`assets/` — 2D, 3D, logos); the game
  keeps no per-crate copy and resolves it at startup.
- Controls: WASD/arrows drive, V vehicles, R resets to the spawn marker,
  Esc quits.
- The eframe/egui UI era (configurator, systems, detached-renderer
  protocol) is archived under `archive/game_eframe/` — systems get
  re-imagined here as the driving game grows, not ported blindly.
