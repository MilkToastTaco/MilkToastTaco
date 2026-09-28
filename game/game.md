# This is Milk Toast Taco itself (`mtt_game`, Bevy 2D).

- Launched from the Launcher (`launcher/`) — the launcher spawns
  `target/{debug,release}/mtt_game(.exe)` with
  `--mode= --profile= --save=` args (accepted, save wiring comes later;
  see `find_game_binary` in `launcher/src/main.rs`).
- Or run directly: `cargo run -p mtt_game`
  (`-- --vehicle <stem>` test-drives other truck art from the root
  `assets/2D/vehicles_full/`).
- Top-down driving: `src/drive.rs` (arcade physics, pure + tested),
  `src/scene.rs` (follow camera, truck sprite, ground), `src/overlay.rs`
  (minimal MTT readout: speed/hdg/pos + FPS).
- Art lives once at the repo root (`assets/` — 2D, 3D, logos); the game
  keeps no per-crate copy and resolves it at startup.
- Controls: WASD/arrows drive, R resets to the spawn marker, Esc quits.
- The eframe/egui UI era (configurator, systems, detached-renderer
  protocol) is archived under `archive/game_eframe/` — systems get
  re-imagined here as the driving game grows, not ported blindly.
