# MTT Save System (Rust)

Central save system for Milk Toast Taco (`game/systems/engine/engine_save_*.rs`).
Every future MTT system persists through here — systems never touch disk directly.

Rust port of the Python save stack (`archive/game_old/core/systems/save_manager.py`,
`save_registry.py`, `xml_codec.py`) with the same on-disk format and the same
robustness contract, plus ID-free closure registration and injectable warnings.

## Files

- `engine_save_codec.rs` — JSON-like `serde_json::Value` <-> XML rows
  (`<system key="..." type="dict|list|int|float|str|bool|null">`,
  `<entry key="...">`, `<item>`). Same `type=`-attributed format as Python's
  `xml_codec.py`, so old saves decode.
- `engine_save_registry.rs` — provider registry. `SaveProvider` trait (or
  `FnProvider` closures): `key()`, `modes()`, `save()`, `load()`.
  Mode filtering (`career`/`multiplayer`/`military`/`all`), legacy aliases
  (`time` -> `gametime`, `bank_cards` -> `bank`), warn-and-continue grace.
- `engine_save_manager.rs` — the one place that reads/writes save files,
  plus best-effort event-bus hooks.

## Layout (shared byte-compatibly with the launcher)

```text
saves/profile_<1..20>/game_saves/game_save_<1..10>/save.xml
```

`save.xml` keeps the launcher's exact header attributes (`slot`, `name`,
`created`, `profile` — the launcher only reads those, so it keeps working
unchanged) and adds `version` + `saved_at` plus `<systems>` rows:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!-- Milk Toast Taco career save: profile #1 slot 1. -->
<save slot="1" name="FunnysGame" created="1790216283" profile="1" version="1" saved_at="...">
  <systems>
    <system key="vehicle_sim" type="dict"> ... </system>
  </systems>
</save>
```

## Quick start

```rust
use mtt_game::engine::engine_save_manager::SaveManager;
use mtt_game::engine::engine_save_registry::SaveRegistry;
use std::path::PathBuf;

// 1. Each system registers once, in its own module:
let mut registry = SaveRegistry::new();
registry.register_fns(
    "vehicle_sim",
    || Ok(vehicle_system.save()),          // snapshot current state
    |state| { vehicle_system.load_state(state); Ok(()) }, // restore
    vec![],                                // empty = every mode
).unwrap();

// 2. The manager does all disk I/O:
let manager = SaveManager::new(PathBuf::from("saves"));
manager.save(1, 1, "MySave", &registry, Some("career")).unwrap();
let report = manager.load(1, 1, &registry).unwrap();
assert_eq!(report.systems_restored, 1);
```

With event-bus hooks (emits `save.game_saved` / `save.game_loaded` /
`save.auto_save` — the topics already defined in `data/bus_events.xml`):

```rust
use mtt_game::engine::engine_event_bus::EventBus;
let bus = EventBus::new();
manager.save_with_bus(1, 1, "MySave", &registry, Some("career"), &bus).unwrap();
manager.load_with_bus(1, 1, &registry, Some("career"), &bus).unwrap();
manager.auto_save_with_bus(1, 2, "Auto", &registry, Some("career"), &bus).unwrap();
```

Other useful calls: `list_saves(profile)`, `save_info(profile, slot)`,
`delete(profile, slot)`, `peek(profile, slot)` (read states without touching
live systems), `list_profiles()`, `cleanup_stale_tmps()`.

## Robustness contract

- **Atomic writes** — every save goes to `save.xml.tmp` then renames over the
  original; a crash mid-write never leaves a half-written save. Leftover
  `*.xml.tmp` files are cleaned on every save-dir resolve.
- **Per-system grace** — one failing `save()` warns + skips that system; one
  corrupt/unknown `<system>` row warns + skips that row; one failing `load()`
  warns + continues. A single bad system never fails a save or load.
- **Forward compatible** — unknown sections warn + skip, so old builds can
  still load saves written by newer builds. Legacy aliases (`time`,
  `bank_cards`) resolve to their canonical loaders.
- **Version tolerant** — a `version=` mismatch warns but the load is still
  attempted (no migrations defined yet).
- **Folder slot is canonical** — a mismatched `slot=` attribute is ignored in
  favour of the `game_save_<N>` folder (same as the launcher).
- **Bus hooks never fail saves** — emit errors warn instead.
- **No panics on bad input** — out-of-range ids, missing files, and corrupt
  XML are `Err` / `exists: false`.

## Adding a new system (checklist)

1. Give the system `save() -> serde_json::Value` and
   `load_state(&Value)` methods with per-row grace (warn + skip corrupt rows,
   like `VehicleSystem::load_state`).
2. Call `registry.register_fns("my_key", save_fn, load_fn, vec![])` once at
   startup (or implement `SaveProvider` for fancier cases). Pick `modes` if
   the system is mode-specific (default `[]` = all modes).
3. That's it — the manager picks it up automatically. No manager edits needed.

## Tests

23 tests across the three modules (`cargo test -p mtt_game engine_save`):
codec round-trips, escaping, corrupt-row errors, mode filtering, alias
resolution, save/load round-trips, launcher header compatibility, atomic
writes, stale-tmp cleanup, list/info/delete lifecycle, and bus emissions.
