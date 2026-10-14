# Radio system v1 (Rust) — 2026-09-25

Rust gameplay port of the Python radio layer
(`archive/game_old/core/systems/radio.py`): `game/systems/gameplay/radio_system/`
(`radio_defs.rs`, `radio_device.rs`, `radio_system.rs`, `radio_validate.rs`),
wired into `gameplay/mod.rs`. Reads the same `data/radio.xml` — no `data/`
changes needed.

## What

- **Defs** (`radio_defs.rs`): bands/channels/defaults loader — explicit
  `<channel>` rows overlay `<channel_plan>` fills (UHF 1–80 gain tags),
  corrupt rows warn + skip, missing file warns and keeps previous defs.
- **System** (`radio_system.rs`): explicit-instance `RadioSystem` (no hidden
  global) — create/destroy/get/list, tune, power, watts (band-max clamp),
  pos/attach, environment, PTT `talk` (first word at key-down) + `tick(dt)`
  word drip + `listen` + `stop_talk`, per-word signal re-check with
  per-receiver dropout cuts, interference from other live transmitters,
  `range_between`, `save()`/`load_state()` under key `"radio"` (live speech
  ephemeral, corrupt rows warn + skip).
- **Sinks**: injectable warn + event (`radio.created`/`destroyed`/`tuned`/
  `power`/`tx_start`/`word`/`dropout`/`tx_end`, never breaks TX) + player-pos
  lookup for `follow_player_id`.
- **Validate** (`radio_validate.rs`): authoring checks + shipped-data-clean test.
- Deliberate deltas vs Python: `RadioConfig` builder instead of 13 positional
  args; no `radio.*` commands / ECS tick shim yet (no registry/ECS in
  `mtt_game` — call `RadioSystem` directly / `tick` from the game loop).

## Verification

- `cargo test -p mtt_game`: 93 pass (82 lib + 3 bin + 8 doc), 11 new radio
  tests — real XML bands (CB 40 ch / UHF 80 ch, ch 19 @ 27.185 MHz), watts
  clamp, word-by-word timing, out-of-range silence, mover-only dropout,
  unkey/power cuts, follow-player, storm-kills-range, save/load round-trip.
- `cargo clippy -p mtt_game`: no new warnings (one `module-name` lint shared
  with the pre-existing `vehicle_system` pattern).

Docs: `docs/radio_rust.md` (Python system stays documented in `docs/radio.md`).
