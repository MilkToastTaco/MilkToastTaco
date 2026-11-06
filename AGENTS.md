# AGENTS.md — Milk Toast Taco

Guidance for AI agents (and humans with a terminal) working in this repository.

**Read `ai_instructions.md` before doing any work here.** It is the project's
standing rules document — the rules below are a summary, not a replacement.
Significant milestones should also be logged in its Completion Log.

## What this project is

Milk Toast Taco (MTT) is a source-available simulation game inspired by the
systems complexity of Dwarf Fortress and the moddability culture of Farming
Simulator. The project is mid-way through a **major Rust rewrite** — some
things are broken, moved or missing on purpose. Windows is the primary
development platform.

Read `LICENSE.md` before using or redistributing anything from this repo.

## Workspace layout

Rust workspace (see the heavily commented `Cargo.toml`):

| Crate | Package | What it is |
| --- | --- | --- |
| `launcher/` | `mtt_launcher` | Main entry point (eframe/egui). Profile/save select, plugins browser; spawns the game. **Default workspace member** — bare `cargo run` runs this. |
| `game/` | `mtt_game` | The game itself: Bevy 2D top-down world (driving, walking, multiplayer, map editor, lighting, police, wallet...) with a minimal egui overlay via `bevy_egui`. |
| `game3d/` | `mtt_game3d` | Experimental 3D renderer (Bevy 3D). Development **paused** — treat as a working playground, don't refactor for fun. |
| `logging/` | `mtt_logging` | Shared logging. |

Other important directories:

- `data/` — game data. XML-first. Vehicles (`data/vehicles/`), vehicle parts
  (`data/vehicle_parts/`), cargo, maps (`data/maps/`, `data/maps3d/`), plugins, banks, props, surfaces, items, radio, bus event definitions, etc.
- `assets/` — the single art source at repo root (2D rigs, 3D props, logos).
  The game resolves it by walking up from the CWD; there is no `game/assets/` anymore.
- `docs/` — one `.md` per system. Patch notes live in `docs/patch_notes/`.
- `archive/` — the old Python-era code and the archived eframe/egui game.
  **Do not build on it** — reference only (read it when porting old behaviour).
- `saves/` — player saves, one profile = one save (`saves/profile_<id>/save.xml`,
  plus `autosave.xml`). Player data; never commit changes to it.
- `ideas/`, `FEATURE_IDEAS.md`, `to_do.md` — roadmap material.
- `.kiro/`, `target/`, `logs/`, `main_config.xml` — build/config/local state.

## Build & run

```text
cargo build --workspace        # build everything
cargo run                      # launcher (spawns the game)
cargo run -p mtt_game          # 2D game alone
cargo run -p mtt_game3d        # 3D demo

cargo test -p mtt_game --lib   # main game test suite
cargo test -p mtt_launcher     # launcher tests
cargo test -p mtt_game3d       # 3D tests
cargo test --workspace         # everything
cargo clippy --workspace       # no new warnings on touched code
cargo fmt                      # keep formatting clean
```

Gotchas:

- Local debug builds may need `CARGO_PROFILE_DEV_DEBUG=0` — Bevy's debug PDBs
  exceed the MSVC PDB limit (`LNK1318`) on some machines.
- Bevy is pinned to `=0.19.0` and `bevy_egui 0.42` in `Cargo.toml` — don't bump
  them casually; shared dependency versions live in
  `[workspace.dependencies]` and members reference them with `workspace = true`.
- A few launcher tests require a Python bridge that has not existed since the
  rewrite; a small number of "bridge env" failures there can be pre-existing.
  Check against a clean HEAD before assuming you broke something.

## House rules (from `ai_instructions.md`)

- Don't remove working functionality without a reason; keep APIs backwards
  compatible where practical.
- **XML is the data format.** Data should almost never be hardcoded — load from
  `data/` (XML preferred over CSV, which is only allowed where necessary).
- Loaders must be **lenient**: a corrupt/missing entry warns and is skipped,
  never crashes the game.
- Prioritise **modularity**. Avoid creating overlapping systems — extend an
  existing system if the addition is small, otherwise make a new one. Handle
  errors gracefully.
- Comment code with brief explanations of what things do and how systems operate.
- Data flows through the central event bus (`data/bus_events.xml`, see
  `docs/bus.md`) and the save-provider registry (`docs/save_system.md`) —
  wire new systems into both where appropriate.
- Woody egui/Bevy house rules agents have tripped on before:
  - All egui context access goes in `EguiPrimaryContextPass` (drawing a panel
    from `Update` drops textures and can crash before frame one).
  - Never spawn a light per event (muzzle flash, impacts...) — use standing
    pooled lights and re-kick them; fresh lights race the visibility pipeline.
  - Run the game at least once (a headful smoke test) after touching Bevy
    systems — unit tests can't catch parameter-clash panics like B0002.

## When work is complete

1. Verify: targeted `cargo test`/`cargo check` green, no new clippy warnings,
   formatting clean.
2. If edits pass tests, **commit them**.
3. Write (or append to today's) **player-facing patch note** in
   `docs/patch_notes/DD_MM_YYYY.md` (day-first UK date, one file per date,
   numbered sequentially). Follow
   `docs/patch_notes/patch_notes_instructions.md` exactly: no file paths, code
   names, module names or test counts — players read these in the Launcher.
   Never create anything under `docs/release_notes/`.
4. For major features, add system documentation under `docs/` and update the
   relevant existing docs, plus `to_do.md` checkboxes where applicable.
5. Append to the Completion Log in `ai_instructions.md` (format
   `TIME/DD/MM/YYYY - notes`; never remove old entries).

## Expectations & etiquette

- The project is maintained by one person; changes may be reviewed in-engine
  before committing ("awaiting user go-ahead" is a normal state).
- Keep the tone of player-facing text cheerful and plain-English, matching the
  existing patch notes.
- Version/build metadata lives in `version.xml`; the launcher reads
  `main_config.xml` and writes user settings to `APPDATA` (`settings.xml`,
  leniently parsed with JSON migration).
