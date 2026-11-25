# MTT Save System (Rust)

Central save system for Milk Toast Taco (`game/src/engine/engine_save_*.rs`).
Every future MTT system persists through here — systems never touch disk directly.

Rust port of the Python save stack (`archive/game_old/core/systems/save_manager.py`,
`save_registry.py`, `xml_codec.py`) with the same robustness contract, plus
ID-free closure registration and injectable warnings.

The experimental 3D game has a separate named-save manager and provider
registry. Its `.sav` files and current provider list are documented in
[game3d_save_system.md](game3d_save_system.md); they are not profile saves and
are not read by the 2D manager.

**One profile = one save.** There are no save slots: a profile folder holds
exactly one save, so "which save?" never comes up (see
[profiles_and_saves.md](profiles_and_saves.md) for the player-facing side).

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

## Layout (shared with the launcher)

```text
saves/profile_<1..20>/save.xml        <- the profile's save
saves/profile_<1..20>/autosave.xml    <- the game's own auto-save backup
```

`save.xml` keeps the launcher's header attributes (`name`, `created`,
`profile` — the launcher only reads those) and adds `version` + `saved_at`
plus `<systems>` rows:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!-- Milk Toast Taco save: profile #1. -->
<save name="FunnysGame" created="1790216283" profile="1" version="1" saved_at="...">
  <systems>
    <system key="vehicle_sim" type="dict"> ... </system>
  </systems>
</save>
```

`created` is the profile's creation date and is **preserved** across saves —
only the first write sets it.

`autosave.xml` is written by the game on its own schedule. It sits next to
the player's save instead of replacing it, so a mid-session auto-save can
never clobber the player's progress (and a restore tool can use it as a
fallback).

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
manager.save(1, "MySave", &registry, Some("career")).unwrap();
let report = manager.load(1, &registry).unwrap();
assert_eq!(report.systems_restored, 1);
```

With event-bus hooks (emits `save.game_saved` / `save.game_loaded` /
`save.auto_save` — the topics already defined in `data/bus_events.xml`):

```rust
use mtt_game::engine::engine_event_bus::EventBus;
let bus = EventBus::new();
manager.save_with_bus(1, "MySave", &registry, Some("career"), &bus).unwrap();
manager.load_with_bus(1, &registry, Some("career"), &bus).unwrap();
manager.auto_save_with_bus(1, "Auto", &registry, Some("career"), &bus).unwrap();
```

Other useful calls: `save_info(profile)` (metadata without restoring),
`delete(profile)` (drop the save), `delete_profile(profile)` (drop the whole
profile folder), `peek(profile)` (read states without touching live
systems), `list_profiles()`, `cleanup_stale_tmps()`,
`migrate_legacy_save(profile)`.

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
- **Unknown attributes are ignored** — an old `slot=` attribute on a save
  file is simply not read.
- **Bus hooks never fail saves** — emit errors warn instead.
- **No panics on bad input** — out-of-range ids, missing files, and corrupt
  XML are `Err` / `exists: false`.

## Legacy migration

The old layout kept up to ten save slots per profile:

```text
saves/profile_<id>/game_saves/game_save_<1..10>/save.xml
```

`SaveManager::migrate_legacy_save(profile)` folds that into the new
one-save-per-profile shape: the lowest-numbered slot that holds a save
wins (so the player's progress is kept), the header is rewritten without
the old `slot=` attribute, the `<systems>` rows are kept verbatim, and the
legacy folder is removed so the two layouts can never drift apart. It runs
automatically before the first save/load of a profile; the launcher does the
same thing on startup (`migrate_legacy_save_in` in `launcher/src/main.rs`).

## Adding a new system (checklist)

1. Give the system `save() -> serde_json::Value` and
   `load_state(&Value)` methods with per-row grace (warn + skip corrupt rows,
   like `VehicleSystem::load_state`).
2. Call `registry.register_fns("my_key", save_fn, load_fn, vec![])` once at
   startup (or implement `SaveProvider` for fancier cases). Pick `modes` if
   the system is mode-specific (default `[]` = all modes).
3. That's it — the manager picks it up automatically. No manager edits needed.

## Tests

Tests across the three modules (`cargo test -p mtt_game engine_save`):
codec round-trips, escaping, corrupt-row errors, mode filtering, alias
resolution, save/load round-trips, launcher header compatibility, atomic
writes, stale-tmp cleanup, info/delete lifecycle, created-stamp stability,
auto-save separation, legacy-slot migration, and bus emissions.
