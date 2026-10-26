# Radio system (Rust)

Rust port of the Python radio layer (`archive/game_old/core/systems/radio.py`,
documented in `archive/docs/python/radio.md`). Lives at
`game/src/gameplay/radio_system/` (see `game/src/systems_rules.md`:
one folder per large system, files prefixed `radio_`):

- `radio_defs.rs` — `data/radio.xml` loader (bands, channels, defaults).
- `radio_device.rs` — runtime entities (devices, transmissions, environment).
- `radio_system.rs` — core lifecycle (`RadioSystem`: create/tune/talk/tick/save).
- `radio_validate.rs` — authoring-time validator (shipped data must be clean).

Reads the same `data/radio.xml` — no `data/` changes needed.

## Quick start

```rust,no_run
use mtt_game::gameplay::radio_system::radio_system::{RadioSystem, RadioConfig};

let mut sys = RadioSystem::new(); // auto-discovers data/radio.xml
sys.create_radio(RadioConfig {
    radio_id: Some("truck".to_string()),
    band: "cb".to_string(),
    channel: Some(19),
    ..Default::default()
}).expect("create truck");
sys.create_radio(RadioConfig {
    radio_id: Some("handheld".to_string()),
    band: "cb".to_string(),
    channel: Some(19),
    pos: [10.0, 0.0, 0.0],
    ..Default::default()
}).expect("create handheld");

sys.talk("truck", "breaker breaker milk toast").expect("talk");
sys.tick(2.0); // ~2.5 words/sec — call this from the game loop
let heard = sys.listen("handheld", true).expect("listen");
// heard["text"]    -> words that arrived
// heard["dropped"] -> true if the signal died mid-message
```

## Speech stream

1. `talk(radio_id, text)` — PTT. First word goes out immediately.
2. `tick(dt)` — more words as `elapsed * words_per_second` advances.
3. `listen(radio_id, consume)` — drain that radio's inbox.
4. `stop_talk(radio_id)` — unkey; listeners that were copying get a dropout.

A radio cannot start a second transmission until the first finishes or is
stopped. Power-off / destroy mid-PTT also cuts listeners.

## Range + quality

Same physics as Python (world units, same as player positions):

```text
range   ~= base_range * sqrt(watts / reference_watts) * antennas
           * height bonus * (1 - weather_penalty) * freq_factor
quality  = max(0, 1 - (distance / range)^2)   # 0 at the edge
```

`range_between(from, to)` returns distance, range, quality, `in_range`,
and `tuned`. `set_environment(weather, noise)` exposes the global modifiers
for a future weather/solar system.

## Devices

`RadioConfig` covers the Python `create_radio` kwargs: `band` / `channel` /
`freq_mhz` / `pos` / `watts` (clamped to the band max) / `antenna` /
`sensitivity` / `squelch` / `powered` / `can_tx` / `can_rx` / `kind`
(`handheld` | `mobile` | `base` | `repeater` — rebroadcast is later) /
`follow_player_id` / `owner_id`.

Player follow needs a position lookup: `sys.set_player_pos(...)` (defaults
to unresolved — follow radios hold their last stored position).
`set_pos` stores an explicit `[x, y, z]` and unhooks follow.

## Bus topics

Emitted through the configurable event sink (`sys.set_events(...)`),
never allowed to break radio logic: `radio.created`, `radio.destroyed`,
`radio.tuned`, `radio.power`, `radio.tx_start`, `radio.word` (one event
**per receiver per word**), `radio.dropout`, `radio.tx_end` (`complete`
true/false).

## Save / load

Provider key `radio` (`RadioSystem::save()` / `load_state()` — ready to
register with the engine save registry when wiring lands). Devices +
environment round-trip; **live speech is ephemeral** (a PTT in progress is
dropped on load). Corrupt rows warn + skip.

## Tests

Inline `#[cfg(test)]` modules in `radio_defs.rs` (XML bands, corrupt-row
grace), `radio_system.rs` (watts clamp, word-by-word timing, out-of-range
silence, mid-message dropout, unkey/power cuts, follow-player,
environment, save/load), `radio_validate.rs` (shipped data is clean, bad
defs caught). Run: `cargo test -p mtt_game radio`.
