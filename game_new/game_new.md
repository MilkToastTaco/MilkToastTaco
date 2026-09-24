# This is the **New** Rust game instance of Milk Toast Taco.

- Launched from the Launcher (`launcher/`) — the launcher spawns
  `game_new/target/{debug,release}/game_new(.exe)` with
  `--mode= --profile= --save=` args (see `find_game_binary`).
- egui UI (`game_new/src/main.rs`, same chrome style as the launcher).
- Game menu (after save select) — currently one working entry:
  **Vehicle Configurator**: pick a vehicle from the lineup
  (`VehicleSystem::list_defs`), view specs, select option parts per
  subsystem block (`compatible_parts`), `Spawn test` preview.
  Selections are preview-only for now (no economy/save wiring yet).
