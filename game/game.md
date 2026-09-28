# This is Milk Toast Taco itself (`mtt_game`, Bevy 2D).

- Launched from the Launcher (`launcher/`) — the launcher spawns
  `target/{debug,release}/mtt_game(.exe)` with
  `--mode= --profile= --save=` args (accepted, save wiring comes later;
  see `find_game_binary` in `launcher/src/main.rs`).
- Or run directly: `cargo run -p mtt_game`
  (`-- --vehicle <stem>` test-drives other truck art from
  `game/assets/vehicles/`).
- Top-down driving: `src/drive.rs` (arcade physics, pure + tested),
  `src/scene.rs` (follow camera, truck sprite, ground), `src/overlay.rs`
  (minimal MTT readout: speed/hdg/pos + FPS).
- Controls: WASD/arrows drive, R resets to the spawn marker, Esc quits.
- The eframe/egui UI era (configurator, systems, detached-renderer
  protocol) is archived under `archive/game_eframe/` — systems get
  re-imagined here as the driving game grows, not ported blindly.
