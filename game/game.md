# This is the Rust game instance of Milk Toast Taco (`mtt_game`).

- Launched from the Launcher (`launcher/`) — the launcher spawns
  `game/target/{debug,release}/mtt_game(.exe)` with
  `--mode= --profile= --save=` args (see `find_game_binary`).
- egui UI (`game/src/main.rs`, same chrome style as the launcher).
- Fullscreen by default (F11 or the session-bar button toggles;
  `--windowed` starts windowed). No console window on Windows
  (`windows_subsystem`, like a proper game exe).
- Game menu (after save select) — currently one working entry:
  **Vehicle Configurator**: pick a vehicle from the lineup
  (`VehicleSystem::list_defs`), view specs, select option parts per
  subsystem block (`compatible_parts`), `Spawn test` preview.
  Selections are preview-only for now (no economy/save wiring yet).
