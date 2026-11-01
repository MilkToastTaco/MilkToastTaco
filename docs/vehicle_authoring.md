# Vehicle authoring guide

How to add vehicles and parts without reading any Python. If you only read
one vehicle doc, make it this one.

## Add a vehicle in 5 steps (example: 2012 Volvo FH)

1. **Pick the family folder** (the vehicle line) — `data/vehicles/volvo_fh/`.
   New line? Create `data/vehicles/<family>/` (lowercase, underscores).
2. **Add one file per model year**: `2012_volvo_fh.xml` with root
   `<vehicle id="2012_volvo_fh" name="Volvo FH 2012" category="trucks" year="2012">`.
   The `id` is the permanent key — **never rename it** (saves reference it).
3. **Fill subsystem blocks** (all optional, all override-able):
   `physics`, `engine`, `fuel`, `transmission`, `drivetrain`, `differential`,
   `wheels`, `tires`, `suspension`, `steering`, `brakes`, `electrical`,
   `turbo`, `starter`, `crankshaft`, `injectors`, `pistons`, `radiator`,
   `damage_weights`, plus `arcade` (top-down driving feel — see below).
   Copy the closest sibling model and change
   what differs (or use `extends=` — see below).
4. **Reference parts, don't paste stats**: `<engine part="volvo/D13B" />`
   instead of inline numbers. Inline attributes still work and override the
   part (handy for de-tunes). `VehicleSystem::compatible_parts` queries fitment.
5. **Validate**: run `cargo test -p mtt_game`. The vehicle-system tests
   validate the shipped data tree and its references.

## Add a part in 3 steps (example: Volvo D13B)

1. **Pick the manufacturer folder** — `data/vehicle_parts/volvo/`. New maker?
   Create `data/vehicle_parts/<manufacturer>/` (OEM and aftermarket live
   side by side; aftermarket files just add `aftermarket="true"`).
2. **Pick the category sub-folder** — `engines/`, `transmissions/`,
   `differentials/`, `turbos/`, `tires/`, ... (new category? make a folder;
   the scan is recursive). One file per part: `D13B.xml`.
3. **Write one `<part>`**: id (permanent — never rename), `type` (must match
   the vehicle block it slots into), `manufacturer`, `name`, optional
   `fits_engine="..."` / `fits_family="..."` whitelists, and one spec child
   named after the type (`<engine .../>`). No `fits_*` = fits everything.

```xml
<part id="D13B" type="engine" manufacturer="volvo" name="Volvo D13B">
    <description>12.8L straight-6, the 2012 FH workhorse.</description>
    <!-- Ratings are COMPUTED (see ../archive/docs/python/engine_sim.md): physics in, figures out. -->
    <engine displacement_cc="12800" cylinders="6" compression_ratio="17.5"
            fuel_type="diesel" boost_ratio="2.7" />
</part>
```

Engines also take `volumetric_efficiency`, `bore_mm`/`stroke_mm`, and
explicit `idle_rpm`/`redline_rpm` overrides (valvetrain-limited mills).
Engine internals are their own parts (`starter`, `crankshaft`,
`injectors`, `pistons`, `radiator` — same 3 steps, spec child named
after the type) fitted as vehicle blocks; missing blocks mean stock
built-in. `VehicleSystem::engine_info` shows the computed result.

## Fitment in depth (`fits_*` + mounts)

Two credentials, either grants fit (`is_compatible`):

- **Whitelists** for the special and the few: `fits_engine="volvo/D13B ..."`
  (plural `fits_engines` works), `fits_family="volvo_fh ..."`. No `fits_*`
  = universal. Future `fits_<subject>` kinds are ignored by old code, so
  invent them freely.
- **Mount standards** for the many: `mount="FH_T4"` on both the engine spec
  and the turbo (attribute and/or spec child — unioned). A new engine
  declaring the standard fits every old turbo on that standard with zero
  turbo edits. This is the default for shared hardware; whitelists are for
  exceptions.
- The loader enforces fitment (bad fit warns + part dropped to defaults);
  the validator reports it as an error before it ever sims.

## Conventions (the rules that keep 500 files sane)

- **ids are forever**: vehicles `id`, parts `id` — renames orphan saves and
  break `part=` refs. Get it right on creation.
- **Family = folder**: `data/vehicles/<family>/` groups model years;
  `VehicleSystem::list_defs(Some("volvo_fh"), None)` lists one line.
- **Years**: `year="2012"` (1886–2100); omit when unknown, never guess.
- **Slashes never in filenames** (Windows): `D16A/B` became `D16A_B.xml`.
- **One model, one file**: `volvo_fh/2012_volvo_fh.xml` + `2020_volvo_fh.xml`,
  never two `<vehicle>` roots in one file (wrappers load, but don't).
- **Aftermarket means unreferenced**: no stock vehicle may point at an
  `aftermarket="true"` part (validator warns) — that's mod-shop stock.

## Inheritance (`extends=`)

A model year that differs slightly from its sibling states only the delta:

```xml
<vehicle id="2020_volvo_fh" extends="2012_volvo_fh" name="Volvo FH 2020" year="2020">
    <description>Facelift FH: more power, cleaner burn, bigger tank.</description>
    <engine part="volvo/D17A" />
    <fuel capacity_l="500" type="diesel" usage_l_per_100km="26.0" />
</vehicle>
```

Everything not stated (physics, gearbox, diff, damage weights, ...) inherits
from the base; stated attributes/blocks override per-attribute. Chains
allowed (`2024` extends `2020` extends `2012`); cycles and missing targets
are validator errors. Parts support `extends=` the same way (specs merge).

## Preview art (`image=` + `game/assets/2D/vehicles_full/`)

The Vehicle Configurator shows a preview per vehicle — hero image in the
showcase plus a thumbnail in the lineup. Resolution order per vehicle:

1. **Explicit `image="..."`** on `<vehicle>` (inherits through `extends=`,
   child wins): a path relative to `game/assets/2D/vehicles_full/`
   (`image="toyota/toyota_hilux_1983_dualcab_stock1.png"`), a root-relative
   asset path (`image="2D/vehicle_parts/military/hull.png"`), or a bare
   stem to search for (`image="hummer_h3_2006_stock"`).
2. **Filename auto-match**: first PNG whose stem contains the def id, so
   `<vehicle id="hummer_h3_2006" ...>` finds
   `hummer/hummer_h3_2006_stock.png` with no attribute at all.
3. **Placeholder**: `no_image_placeholder_image1.png` — vehicles without
   art show this (with a caption) instead of breaking the layout.

So: drop a PNG in the right family folder and most vehicles need no XML
change; use `image=` only to pin an exact variant (e.g. which Troopy spec
photo represents the def).

## Arcade top-down tuning (`<arcade>` — the freeroam driving feel)

The Bevy game (`mtt_game`) drives every `data/vehicles/` def top-down, so
each vehicle also carries one optional `<arcade>` block with the driving
physics (units are arcade pixels; full semantics in `game/src/drive.rs`,
resolution + `<physics>` derivation fallback in
`game/src/gameplay/vehicle_system/vehicle_arcade.rs`).
`<drive>` is accepted as an alias (`<arcade>` wins per-attribute); the
block merges through `extends=` like everything else.

Steering is a physical rack, not a switch: the road-wheel angle ramps
toward `input × lock` at wind-on speed and unwinds (spring-assisted,
faster) toward center on release, and yaw follows the live wheel angle
through the kinematic bicycle model (`speed / wheelbase × tan(angle)`) —
so turn-in and centering glide through 0° → 5° → … → lock instead of
snapping, the turning radius stays constant per lock (no spinning on the
center), and the body arcs around the rear axle with a visible slip
angle. Grip builds with pace (`grip_ramp`: responsive when crawling)
then fades near the top (`high_speed_fade`: calm at a gallop), while
`lateral_grip` sets how fast slides regrip.

```xml
<arcade max_forward="491" max_reverse="162" accel="484" brake="496"
        rolling_drag="60" speed_drag="1.8" wheelbase_px="200"
        lateral_grip="9" steer_deadband="40" grip_ramp="156"
        high_speed_fade="0.35" max_steer_angle_deg="30"
        steer_speed_deg_s="150" steer_return_deg_s="225"
        sprite_scale="1.15" sprite_rotation_deg="-180" />
```

Legacy `turn_rate` (max yaw, rad/s) still parses: when `wheelbase_px`
is unstated the game migrates it as
`wheelbase = max_forward * tan(lock) / (turn_rate * LEGACY_TURN_TIGHTEN)`,
so old files keep their top-speed yaw with proper low-speed geometry —
plus the global tighten (see below), which is why the Ram 2500's circle
shrank ~20% with zero XML edits.

Global steering tighten (`TURN_TIGHTEN = 1.25` in `vehicle_arcade.rs`):
every *derived* lock passes through `tighten_lock_deg` (`atan(tan(lock) ×
1.25)` — 38° → ~44.3°, 30° → ~35.8°), so default, heuristic, and migrated
circles all land ~20% smaller and intersections stop needing 3-point turns.
Stated `max_steer_angle_deg` / `wheelbase_px` are never scaled (authored
data wins) — to tighten one specific rig, state a bigger lock or shorter
wheelbase yourself.

| attr | meaning | rules |
|---|---|---|
| `max_forward` / `max_speed` / `max_fwd` | Top forward speed, px/s | `> 0` |
| `max_reverse` / `max_rev` / `reverse_speed` | Top reverse speed, px/s (applied negated) | `> 0` |
| `accel` / `acceleration` | Throttle acceleration, px/s². Unstated = derived from **rated engine power (boost included) over mass** (`PTW_REF_KW_PER_KG` in `vehicle_arcade.rs`, calibrated so the Sim Sedan keeps its historic launch) — a big mill in a heavy truck out-pulls a moped engine in a light car | `> 0` |
| `max_steer_angle_deg` / `steer_lock_deg` / `max_steer_deg` / `steer_angle_deg` | Road-wheel angle at full lock, degrees | `10`–`50` |
| `steer_speed_deg_s` / `steer_speed` / `rack_speed` | Rack wind-on speed (toward more lock), °/s | `30`–`720` |
| `steer_return_deg_s` / `steer_return_speed` / `return_speed` | Rack unwind speed (toward center, spring-assisted), °/s | `30`–`1080` |
| `brake` / `braking` | Braking against current motion, px/s² | `> 0` |
| `rolling_drag` / `drag` | Constant coast-down, px/s² | `>= 0` |
| `speed_drag` | Speed-proportional coast-down, 1/s | `>= 0` |
| `wheelbase_px` / `wheelbase` | Front-to-rear axle distance, px (turn radius = wheelbase / tan(lock)) | `60`–`300` |
| `lateral_grip` / `rear_grip` / `drift_grip` | Body-velocity chase rate, 1/s (low = drifty tail) | `1.0`–`30.0` |
| `turn_rate` / `turn_speed` / `yaw_rate` | Legacy max yaw, rad/s — migrates to wheelbase when `wheelbase_px` is unstated | `0.1`–`8.0` |
| `steer_deadband` / `deadband` | No steering below this pace, px/s | `>= 0` |
| `grip_ramp` / `grip_ramp_speed` | Pace where steering reaches full bite, px/s (lower = twitchier at parking speeds) | `1`–`1000` |
| `high_speed_fade` / `fade` | Fraction of turn lost at top speed (high-speed stability) | `0.0`–`0.9` |
| `sprite_scale` / `scale` | Art size multiplier over the 180×80 base | `0.2`–`4.0` |
| `sprite_rotation_deg` / `rotation_deg` | Art yaw offset (`-180` = nose-at-minus-X art like the Ram top-down) | free number |
| `headlight_forward_px` / `headlight_forward` / `headlight_x` | Night headlight cone origin ahead of the vehicle center, px (bumper-ish — long-nose rigs state more; the Ram 2500 states `125`) | `0`–`400` (default `120`) |
| `headlight_side_px` / `headlight_side` / `headlight_y` | Cone origin lateral offset, px (`+` = left of travel) | `-150`–`150` (default `0`) |
| `headlight_radius_px` / `headlight_radius` / `headlight_range` | Cone throw, px | `200`–`2000` (default `1000`) |
| `headlight_inner_deg` / `headlight_inner` | Cone hot-core spread, degrees | `10`–`120` (default `42`) |
| `headlight_outer_deg` / `headlight_outer` | Cone falloff-edge spread, degrees | `20`–`150` (default `88`) |

Arcade vehicle speeds are stored in px/s and displayed at `0.30 km/h` per
px/s. For example, `max_forward="500"` gives a displayed cap of 150 km/h.
When arcade speed is omitted, the cap is derived directly from
`physics.top_speed_kmh`. Configuration applies shared multipliers to vehicle
speed, acceleration, steering, grip, and braking. Arcade acceleration is
scaled for a more progressive launch before those settings are applied.

The **Advanced** driving model (Configuration → Vehicle Handling) is the
realistic one. It adds:

- **Tyre-force limits** — the cornering force is capped by what the tyres
  can hold, so the car cannot turn harder than physics allows.
- **Load transfer** — braking loads the front axle (more steering bite, a
  lighter rear that steps the tail out) and pulling away loads the rear.
- **Yaw inertia** — the yaw rate chases its target with a time constant
  taken from the vehicle's mass, so a loaded truck takes longer to swap
  ends than a runabout.
- **Surfaces** — the grip and rolling resistance under the tyres come from
  `data/surfaces.xml` (sealed / gravel / dirt / off-road). See
  `docs/surfaces.md`.
- **Driver assists** — traction control, stability assist and ABS from
  Configuration.

Omit the whole block (or any attribute) and the game derives sensible
values from `<physics>` (`mass_kg`, `top_speed_kmh`, `accel_ms2`,
`brake_ms2`) — light + powerful reads zippy, heavy reads barge-like — so
old files drive fine with zero edits. Stated art resolves under `assets/`
(with ordinary vehicle art under `2D/vehicles_full/`); anything missing
falls back to the Ram 2500
top-down (`ram/ram_2500_2025_stock_topdown.png`), badged as `ram art` in
the in-game vehicle menu so gaps are visible, not silent.

## Articulated vehicle parts

Vehicle art can be split into a body image and independently moving parts.
The optional `<articulated_parts>` block supports multiple named sprites;
each part's normalized `pivot_x` / `pivot_y` is the point that rotates, and
`mount_x` / `mount_y` positions that pivot relative to the vehicle center.
Sizes, mounts, and muzzle offsets use displayed pixels and scale with the
vehicle's `sprite_scale`.

```xml
<articulated_parts>
    <part id="turret" image="2D/vehicle_parts/military/turret.png"
          mount_x="47" mount_y="11" size_x="184" size_y="62"
          pivot_x="0.74" pivot_y="0.5" control="right_stick"
          rotation_speed_deg_s="120" muzzle_x="-137" muzzle_y="0"
          projectile_image="2D/world/objects/misc/bullet1.png"
          projectile_speed="600" projectile_damage="100"
          fire_interval_s="1.25" />
</articulated_parts>
```

`control="right_stick"` makes a gamepad's right stick aim the part in world
space (Q/E rotate it on keyboard). When projectile settings are supplied,
gamepad A / keyboard Space fires from the configured muzzle; shells use the
existing projectile collision and impact behavior. Parts are per-player,
follow their vehicle's body, and are hidden while the player is on foot.

For tracked rigs, set `drive_mode="tracked"` and `track_turn_rate` in the
`<arcade>` block. Gamepad left-stick Y drives both tracks forward/reverse,
left-stick X steers, and LT / RT add throttle to the left / right track.
The resulting differential can pivot the vehicle in place. Keyboard WASD
continues to drive and steer tracked rigs.

## Economy, insurance & compliance blocks (future-proof)

Every vehicle also carries three meta blocks for future shop, ownership
and legal systems. The Rust sim **loads and validates them today** (see
`list_defs` / configurator) but **no gameplay reads them yet** — they exist
so the data is ready when those systems land. All three merge through
`extends=` per-attribute, so a facelift states only its delta.

```xml
<economy price="38000" version="2" depreciation="45" upkeep_per_km="0.11" tax_class="C" />
<insurance type="1" insured_value="35000" deductible="600" premium_year="1100" />
<compliance roadworthy="true" emissions="EPA" seats="5" max_tow_kg="4500" needs_license="B" />
```

### `<economy>` — shop / ownership data

| attr | meaning | rules |
|---|---|---|
| `price` | Sticker price in base currency credits | `>= 0` (`0` = not for sale / unknown) |
| `version` | Revision count — how many updates this model has had | integer `>= 1` |
| `depreciation` | Value-loss speed, `0`–`100` (`0` holds value, `100` drops fastest). A future economy system will drive resale curves off this | clamped `0`–`100` |
| `upkeep_per_km` | Expected service cost per driven km in credits (future upkeep system) | `>= 0` |
| `tax_class` | Tax band label like `A`/`B`/`C` (future tax system) | free text, empty = unrated |

### `<insurance>` — cover class + valuation

| attr | meaning | rules |
|---|---|---|
| `type` | Cover class: `1` Driver (private), `2` Commercial, `3` Industrial, `4` Leisure, `5` Military/Emergency, `6` Agriculture | integer `1`–`6` (invalid falls back to `1` with a warning) |
| `insured_value` | Average insured-for value in credits (often ~= `price`; classics may agree above it) | `>= 0` |
| `deductible` | Driver excess paid on a claim | `>= 0` |
| `premium_year` | Yearly premium estimate in credits (future billing) | `>= 0` |

### `<compliance>` — legal road status

| attr | meaning | rules |
|---|---|---|
| `roadworthy` | Road legal in **stock** form (`false` for field-only tractors, off-road UTVs…) | `true`/`false` (also `1`/`0`, `yes`/`no`, `on`/`off`) |
| `emissions` | Emissions standard label (`Euro5`/`Euro6`, `EPA`, `Zero` for pure EVs, `Pre-Euro` for pre-1992) | free text, empty = unstated |
| `seats` | Rated seating capacity | `>= 0` (`0` = unstated) |
| `max_tow_kg` | Rated towing capacity in kg | `>= 0` (`0` = not rated) |
| `needs_license` | Licence class required (`B` car, `C` truck) | free text, empty = standard |

## Cargo (legacy Python system)

The Python load/unload system is not ported. The Rust vehicle sim currently
exposes `VehicleSystem::set_cargo_weight` for payload weight supplied by an
external system; it has no cargo catalog or load/unload commands. The
historical cargo authoring guide is [archived](../archive/docs/python/cargo.md).

## Common validator errors (and the fix)

| error | meaning | fix |
|---|---|---|
| `attr: <engine> has unknown attribute 'powre_kw'` | typo | correct the spelling (see `KNOWN_ATTRS` in `game/src/gameplay/vehicle_system/vehicle_validate.rs`) |
| `part-ref: references unknown part 'volvo/D31B'` | typo'd ref or missing file | fix ref or add the part file |
| `duplicate-id` | id taken | pick a unique id |
| `fitment: ... does not fit (loader would drop it)` | turbo/diff whitelist rejects it | fit a compatible part or widen `fits_*` |
| `aftermarket-stock` | stock truck points at mod-shop part | drop the ref or un-flag the part |
| `value: <physics> mass_kg must be > 0` | nonsense number | fix the number |
