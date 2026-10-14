# Save system v1 (Rust) — 2026-09-25

Central Rust save system for MTT: `game/systems/engine/engine_save_codec.rs`,
`engine_save_registry.rs`, `engine_save_manager.rs`, wired into `engine/mod.rs`.

## What

- **Codec** (`engine_save_codec.rs`): port of Python's `xml_codec.py` —
  `serde_json::Value` <-> `type=`-attributed `<system>`/`<entry>`/`<item>` XML
  rows, XML escaping, graceful decode errors (unknown `type=`, bad numbers,
  missing `key=` are all `Err` for warn-and-skip, never panics).
- **Registry** (`engine_save_registry.rs`): port of `save_registry.py` —
  `SaveProvider` trait + `FnProvider` closures, mode filtering
  (`career`/`multiplayer`/`military`/`all`, typos fail fast at registration),
  legacy aliases (`time` -> `gametime`, `bank_cards` -> `bank`), one bad
  provider warns + skips without failing the batch.
- **Manager** (`engine_save_manager.rs`): port of `save_manager.py` —
  `saves/profile_<id>/game_saves/game_save_<slot>/save.xml` paths shared
  byte-compatibly with the launcher (header `slot`/`name`/`created`/`profile`
  untouched, plus `version`/`saved_at` and `<systems>` rows), atomic
  tmp+rename writes, stale `*.xml.tmp` cleanup, version-tolerant loads,
  folder-slot-canonical parsing, `save`/`load`/`peek`/`list_saves`/
  `save_info`/`delete`/`list_profiles`, and best-effort `save.game_saved` /
  `save.game_loaded` / `save.auto_save` bus hooks (topics already in
  `data/bus_events.xml`; emit failures warn, never fail the save).

## Verification

- `cargo build -p mtt_game`: clean.
- `cargo test -p mtt_game`: 80 pass (71 lib + 3 bin + 6 doc), 23 new
  `engine_save` tests — codec round-trips, mode filtering, alias resolution,
  save/load round-trips, launcher header compat, atomic writes, tmp cleanup,
  list/info/delete lifecycle, bus emissions.
- `cargo clippy -p mtt_game`: no new warnings (remaining 33 are pre-existing
  vehicle-system/main.rs lints).

## Notes for future systems

- Register with `registry.register_fns("my_key", save_fn, load_fn, vec![])`
  once at startup; the manager picks it up with zero manager edits.
- `VehicleSystem::save()` / `load_state()` already return/accept
  `serde_json::Value` — ready to register as `"vehicle_sim"` when wiring lands.
- No launcher changes needed: it only reads `slot`/`name`/`created`, all
  preserved.

Docs: `docs/save_system.md`.
