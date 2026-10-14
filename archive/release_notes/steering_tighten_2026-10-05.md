# Steering tighten pass (~20% smaller circles) — 05/10/2026

Corners needed 3-point turns. Every derived turning circle in `mtt_game` is
now ~20% tighter (radius × 0.8); explicitly authored XML is untouched.

## How (one knob, every path)

New `TURN_TIGHTEN = 1.25` + `tighten_lock_deg` (`atan(tan(lock) × 1.25)`) in
`game/systems/gameplay/vehicle_system/vehicle_arcade.rs`, applied to all
*derived* locks — never to stated `max_steer_angle_deg`:

- `DriveParams::default` / `ArcadeSpec::default`: 38° → ~44.3° lock
  (~134 px → ~108 px circle). Drive mirrors the data helper exactly, so the
  two defaults can't drift.
- Mass heuristic (`steering_for`): 30° → ~35.8° … 40° → ~46.4° by class.
- Legacy `turn_rate` migration: `LEGACY_TURN_TIGHTEN` composed to
  `1.15 × 1.25` — migrated rigs (Ram 2500 included: ~155 px → ~124 px) get
  the full 20% with zero XML edits.
- Fully authored rigs (explicit lock + wheelbase) drive exactly as authored.

Rack wind/unwind speeds, grip, and high-speed fade are untouched — only the
lock grew, so turn-in feel is the same with more of it. The geometry test
now pins `100 < radius < 120` (was `< 160`) so the win can't regress
silently.

## Verified

- `cargo test -p mtt_game --lib`: 203 pass, 3 fail — all 3 pre-existing at
  HEAD (2 stale density-8 road asserts, 1 headless asset-load env flake).
  `vehicle_validate` still reports zero issues on the real `data/` tree.
- `cargo clippy -p mtt_game --lib`: zero new warnings.
- Needs your in-engine feel pass (no display here): corners should now go
  round in one sweep; if the top end feels too darty with the extra lock,
  `high_speed_fade` is the next knob (untouched on purpose).
