# Lighting + shadows (`game/src/lighting.rs`, clock in `game/src/day_cycle.rs`)

Real-time 2D lighting via [`bevy_firefly`](https://crates.io/crates/bevy_firefly)
(`0.19`, tracks Bevy `0.19` 1:1 — see `Cargo.toml` workspace deps).
`LightingPlugin` is registered in `game/src/lib.rs::run()` after the scene
(needs the follow camera) and after `DayCyclePlugin` (owns the clock) —
Egui ordering is irrelevant, the window draws in
`EguiPrimaryContextPass` like the overlay.

## The clock is its own system

`game/src/day_cycle.rs` (`DayCyclePlugin`, `TimeOfDay` resource) owns
time of day: 24-hour wrap, auto-cycle + speed, `clock_label`, ticking paused
while the Map Editor is open. `lighting` only reads `TimeOfDay` to place the
sun — it owns no time. The full calendar sim under
`game/systems/gameplay/game_time_system/` is dormant (not compiled into the
game); when it gets wired into the Bevy app, the bridge is one system copying
its calendar hour into `TimeOfDay` — lighting follows with zero changes.

## What you get in game

- **Day/night cycle** (`DayNightCycle` resource: `time_hours` 0–24, `auto_cycle`,
  `speed` game-hours per real second, default full day ≈ 6 min from 10:00).
  Each frame the camera's `FireflyConfig` ambient brightness + tint follows the
  clock (white noon → ember dawn/dusk band → deep-blue night floor at `0.10`
  so unlit areas stay readable), and a cool moon fill trails the camera.
  The cycle pauses while the Map Editor is open.
- **Per-vehicle headlight cone** — origin ahead of the bumper along travel
  (`headlight_forward_px`, default `120`), lateral offset (`headlight_side_px`,
  `+` = left), throw (`headlight_radius_px`, default `1000`) and spread
  (`headlight_inner_deg`/`headlight_outer_deg`, defaults `42`/`88`), all from
  the def's `<arcade>` block (see `docs/vehicle_authoring.md`; the Ram 2500
  states an explicit mount as the example). Auto mode lights the cone at night,
  manual `On`/`Off` override in the window. Switching rigs re-mounts the cone
  the same frame (throw + spread update live, not just at spawn).
- **Walker lantern + flashlight** — a tight subtle warm pool around the
  player on foot (130px, dim by design) plus a hand-held flashlight cone
  facing travel, a touch softer than car headlights. The cone casts shadows;
  both sleep while driving. Switches are per-player (`PlayerLights` on the
  player entity): pad `Y` cycles your own (headlights while driving,
  flashlight on foot — Auto → On → Off); the `L` window sets everyone's at
  once (mixed states show `(mixed)`).
- **Darkness slider** — `darkness` 0–100% governs the *whole* night: ambient
  floor (`night_floor_for`: 0% = bright 0.5 night, 100% = 0.0) *and* the moon
  wash (`moon_wash_for`: full 0.55 at 0%, zero at 100%). Default 80% lands
  the classic 0.10 floor with a faint 0.11 moon remnant. At 100% the world
  outside your headlights/flashlight/lantern is true black — the slider
  readout shows live `ambient` + `moon` numbers so the effect is checkable
  without eyeballing it. Noon is always full-bright regardless.
- **Soft dynamic shadows** — `Occluder2d` tags (auto-attached once, so
  editor-stamped props join in): each prop reads its own `occluder_radius`
  from `data/props.xml` (trees cast trunk circles, bushes/decals/cones cast
  none), body rectangle on the truck, small circle on the walker.
  `z_sorting` is on, so tree shadows never swallow the truck roof. There are
  deliberately no fake blob shadows under vehicles/the player — night
  occluders carry the depth.
- **Lighting window (`L`)** — clock slider, auto-cycle toggle + speed, headlight
  + flashlight Auto/On/Off applied to ALL players at once, darkness slider,
  midnight shortcut (`N` jumps to `00:00` and opens the window),
  plus a readout line (`ambient · cone throw · spread · mount`). Hints in the
  status bar mention `L`. Keyboard players use this window (pads get `Y`).

## Tuning knobs (`lighting.rs` top, clock knobs in `day_cycle.rs`)

`DEFAULT_DAY_SPEED`, `DEFAULT_START_HOUR` (10:00, in `day_cycle.rs`),
`DEFAULT_DARKNESS` (`0.8`),
`HEADLIGHT_COLOR`/`HEADLIGHT_INTENSITY` (warm halogen — throw/spread stay
per-vehicle), `LANTERN_RADIUS`/`LANTERN_INTENSITY` (subtle 0.7 glow),
`FLASHLIGHT_*` (1.9 cone, 560px throw, 30°/60° spread, 25px ahead),
`MOON_RADIUS`/`MOON_INTENSITY`.
Pure clock math (`wrap_time`, `clock_label` in `day_cycle`; `sun_elevation`,
`daylight_factor`, `night_floor_for`, `moon_wash_for`,
`ambient_brightness_for`, `ambient_color_for`, `is_night`, `mode_wanted`,
`headlight_origin` in `lighting`) is unit-tested (`day_cycle_tests` +
`lighting_tests`, 12 tests) — no window needed.

## Firefly notes for future work

- `FireflyConfig` panics on multiple cameras — the ensure-system only inserts
  when missing, and the game runs one `Camera2d`.
- Cone direction: Firefly aims `angle` around entity UP, hence
  `rotation = heading - PI/2` (covered by `headlight_cone_points_along_heading`).
- Street lamps / building lights: spawn more `PointLight2d`s (radius +
  warm color, `cast_shadows: false` for cheap ones) — no plugin changes needed.
- Normal maps (`NormalMode::TopDown` + `LightHeight`) are available in Firefly
  but unwired — needs per-sprite normal art first.
