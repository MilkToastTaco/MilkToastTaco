# Pad controls v1.3 (steer fix + X/Y) — 05/10/2026

Playtest fixes for gamepad driving in `mtt_game`.

## Steering was mirrored

Stick-right turned the car left. Root cause: raw `LeftStickX` (positive =
right) fed straight into `DriveInput.steer` (positive = LEFT, matching the
keyboard's left key). Fix: pad steering is negated in both input paths
(per-source `drive_input_for` + legacy `drive_input`), so stick-right and
D-pad-right steer right like `D`/`→`. Bonus: the D-pad's X axis now steers
too (before it only worked the pedals via `dpad.y`).

## `X` = hop in/out, `Y` = lights

- Enter/exit moved from pad `A`/South to pad **`X`/West** (keyboard `E`
  unchanged), in both the per-player and legacy edge triggers.
- New pad **`Y`**/North per-player light toggle (`light_toggle_pressed`):
  driving cycles YOUR headlight switch, on foot cycles YOUR flashlight
  switch (Auto → On → Off, `cycle_light_mode`, unit-tested).
- Switches are per-player (`PlayerLights` component on the player entity,
  Auto/Auto default = historic night behavior; spawned with every lobby
  joiner). Headlight cones, lanterns, and flashlights now read their
  owner's switch; the `L` window sets everyone's at once (shows `(mixed)`
  when players disagree). Keyboard players keep using `L`.

## Verified

- `cargo test -p mtt_game --lib`: 203 pass (1 new: Y-cycle), 3 fail — all
  3 pre-existing at HEAD (2 stale density-8 road asserts, 1 headless
  asset-load env flake).
- `cargo clippy -p mtt_game --lib`: zero new warnings.
- Pad paths can't run headless (no sticks here), so this one ESPECIALLY
  needs your in-engine pass: stick directions both ways, D-pad steering,
  X hop in/out, Y cycling headlights then flashlight after hopping out.
