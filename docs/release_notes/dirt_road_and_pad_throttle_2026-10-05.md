# Dirt roads + RT/LT-only pad throttle — 05/10/2026

Two small playtest items in `mtt_game`.

## Dirty road surface

- New third road kind `Dirt` (`type="dirt"`, `"dirty"` also parses) for the
  new `2lane_narrow_dirty_road1_no_center_lines.png` (201×1460, same narrow
  full-bleed shape as gravel → zero band offset, same stamp path).
- Wired end to end: `RoadKind::Dirt` in `map_data` (old maps/typos still
  fall back to sealed), texture/size/offset/handle arms in `roads.rs`,
  startup loading, Map Editor surface picker ("Dirty") + brown gizmo line,
  `type="dirt"` round-trips through map save/load.
- Missing dirt file = dirt roads stamp nothing (same lenient rule as the
  other surfaces — decor never breaks the game).

## Pads drive on triggers only

- Stick-Y up/down and D-pad-Y no longer touch the throttle on gamepads —
  `RT`/`LT` alone work the pedals in both input paths (keyboard WASD/arrows
  unchanged, walking on stick-Y unchanged). Stick still steers, D-pad-X
  still steers.

## Verified

- `cargo test -p mtt_game --lib`: 205 pass (3 new: dirt art-exists, dirt
  band-centering/paths, dirt kind parsing), 3 fail — all 3 pre-existing at
  HEAD (2 stale density-8 road asserts, 1 headless asset-load env flake).
- `cargo clippy -p mtt_game --lib`: zero new warnings.
- Needs in-engine passes (no display/sticks here): dirt look on a real road,
  trigger-only throttle feel per pad.
