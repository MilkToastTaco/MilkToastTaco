# Vehicle parts system

Every part gets its own XML file in `game/core/systems/vehicles/vehicle_parts.py`.
No engine (or gearbox, tire, ...) stats are hardcoded into vehicle files anymore —
vehicles just reference parts, and the part file is the single source of truth.

## Layout (`data/vehicle_parts/`)

One folder per manufacturer (OEM **or** aftermarket — the loader doesn't care),
sub-tier folders per category, one file per part (the scan is recursive, so
depth never matters):

```
data/vehicle_parts/
  volvo/engines/D13B.xml       # <part id="D13B" type="engine" ...>
  volvo/engines/D17A.xml
  volvo/engines/D12A.xml
  volvo/engines/D16A_B.xml     # NOTE: "D16A/B" can't be a Windows filename —
                               # the slash became an underscore in file + id.
  volvo/transmissions/I-Shift_AT2612.xml
  volvo/differentials/RS1228.xml
  volvo/turbos/TB_K24.xml
  volvo/tires/LongHaul_315.xml
  torqueworks/engines/TW9X.xml        # aftermarket="true" (see below)
  torqueworks/turbos/TW_StormX.xml    # aftermarket universal turbo
  torqueworks/differentials/TW_Locker.xml  # aftermarket, fits some families
  austin/engines/a_series_1275.xml    # player-added OEM parts just work
  dodge/engines/cummins_6_7.xml       # Ram 2500 HD diesel
  dodge/engines/hemi_5_7.xml          # Ram 1500 stock V8
  dodge/engines/pentastar_3_6.xml     # Ram 1500 catalog V6
  dodge/transmissions/8HP70.xml
  dodge/differentials/RAM1500_321.xml
  dodge/tires/RAM_AT.xml
  ford/engines/coyote_5_0.xml         # F-150 stock V8
  ford/engines/ecoboost_3_5.xml       # F-150 catalog twin-turbo V6
  ford/turbos/EB35_TT.xml             # mount F150_EB35
  ford/transmissions/10R80.xml
  ford/differentials/F150_355.xml
  ford/tires/F150_AT.xml
```

Part file shape (spec child is named after the type; generic `<spec>` works too):

```xml
<part id="D13B" type="engine" manufacturer="volvo" name="Volvo D13B">
    <description>12.8L straight-6, the 2012 FH workhorse.</description>
    <!-- Ratings are COMPUTED (see docs/engine_sim.md): physics in, figures out. -->
    <engine displacement_cc="12800" cylinders="6" compression_ratio="17.5"
            fuel_type="diesel" boost_ratio="2.7" mount="FH_T4" />
</part>
```

Rules: `id` required (falls back to file stem); `type` should be one of the
16 subsystem blocks (unknown types warn but still load); `manufacturer`
defaults to the folder name; numbers parse as numbers, rest stays strings.
One corrupt file warns + skips, the rest still load.

## Referencing parts from vehicles

Any subsystem block takes `part="<manufacturer>/<id>"`:

```xml
<engine part="volvo/D13B" />
```

The part's spec is the base; **inline attributes override it**, so a vehicle
can de-tune without forking the file:

```xml
<engine part="acme/BigSix" power_kw="150" />
```

A bare `part="D13B"` resolves when the id is unique across manufacturers
(ambiguous bare ids warn + fall back to inline). A missing part warns and
uses inline attrs + code defaults — old fully-inline vehicles (like the sim
sedan) keep working untouched. A part in the wrong block (engine part in
`<tires>`) warns but still merges. Resolved keys are recorded as
`engine_part`, `transmission_part`, ... on the def for dashboards.

## Aftermarket

`aftermarket="true"` marks parts no stock vehicle uses — e.g. the
TorqueWorks TW9X crate engine. They live in the same catalog (same
`vehicle.list_parts` / `vehicle.part_info`), ready for the future mod shop
where players buy and fit them. Any manufacturer folder can mix OEM and
aftermarket files; TorqueWorks just happens to be aftermarket-only.

## Engine stats

`engine_spec()` reports simulator-derived figures (same keys as always,
so dashboards keep working):

| field | example (2020 FH, R-Sport) | used by |
|---|---|---|
| `power_kw` / `power_hp` (derived) | 464 / 631 | sim + dashboards |
| `torque_nm` (peak) | 3072 | dashboards, dyno |
| `displacement_cc` / `cylinders` / `compression_ratio` | 17000 / 6 / 18.3 | sim inputs |
| `idle_rpm` / `redline_rpm` (derived unless overridden) | 564 / 2054 | sim, dyno tach |
| `fuel_per_hour_full` (BSFC-derived) | 101.6 | sim burn |
| extras: `bsfc_gpkwh` / `bmep_bar` / `bte` / `rated_rpm` / `engine_source` | 186 / 23.4 / 0.45 / sim | dyno, mod shop |

Full model (Otto efficiency, torque curve, thermal, starter gate):
`docs/engine_sim.md`.

## Engine internals (`starter`, `crankshaft`, `injectors`, `pistons`) + `radiator`

One engine, many builds. These five part kinds slot into their own
vehicle blocks and feed the simulator — the same engine part makes
different power, revs, economy and coolant load depending on what's
bolted to it:

```xml
<!-- 2012 FH: full stock assembly (neutral vs sim defaults) -->
<engine part="volvo/D13B" />
<starter part="volvo/ST_FH_Stock" />
<crankshaft part="volvo/CR_FH_Stock" />
<injectors part="volvo/INJ_FH_Stock" />
<pistons part="volvo/PIS_FH_Stock" />
<radiator part="volvo/RAD_FH_Stock" />
```

- `crankshaft`: `stroke_mm` (override), `max_piston_speed_mps`
  (redline), `friction_pct` (loss, negative = coatings).
- `pistons`: `compression_delta`, `thermal_bonus_pct`, `friction_pct`.
- `injectors`: `efficiency_bonus_pct` (BTE), `flow_cc_min` (delivery
  ceiling — undersized injectors cap power, reported as `fuel_limited`).
- `starter`: `cranking_kw` (~0.45 kW per diesel litre; weak starters
  refuse to crank at `vehicle.start`).
- `radiator`: `rejection_kw` (omit = auto-sized stock, never overheats),
  `coolant_l` (thermal inertia).

Fitment is the generic system: `fits_engine` whitelists and/or `mount`
standards (e.g. `FH_T4`), universal when absent. The 2020 FH wears OEM
R-Sport internals (D17A-whitelist-only, no mount tag — can't leak onto a
D13B); TorqueWorks sells universal aftermarket upgrades (mod-shop stock:
`vehicle.compatible_parts def_id="..." ptype="injectors"`). Missing
blocks mean stock built-in, so old vehicles simulate untouched.

## Turbos / superchargers (`type="turbo"`, `vehicle_turbo.py`)

One part kind covers both (`kind="turbo"|"supercharger"`). A fitted turbo
is a booster on the engine's rated figures:

```xml
<part id="TB_K24" type="turbo" manufacturer="volvo" name="Volvo TB-K24 Turbo"
      fits_engine="volvo/D13B volvo/D17A">
    <turbo kind="turbo" power_boost_pct="12" torque_boost_pct="15"
           fuel_penalty_pct="5" redline_shift_rpm="0" />
</part>
```

- `power_boost_pct` scales acceleration (`physics.step(power_scale)`) and the
  reported `power_kw`; `torque_boost_pct` scales reported torque.
- `fuel_penalty_pct` scales the whole fuel-burn rate (boost is thirsty).
- `redline_shift_rpm` is carried for dashboards; curves use it later.
- v1 arcade mapping: top speed stays drag-limited. The boosted 2012 FH
  (sim 376.5 kW + 12% = 421.7 kW) vs the NA 2020 flagship (sim 464 kW
  with R-Sport internals) makes a nice demo pair.

## Compatibility (`fits_*`, enforced at load)

Any part kind can declare fitment — the system is generic, not turbo-only:

- `fits_engine="volvo/D13B volvo/D17A"` — whitelist of engine part refs
  (plural `fits_engines` alias accepted; bare ids resolve when unique).
- `fits_family="volvo_fh sim_hauler"` — whitelist of vehicle families.
- No `fits_*` = universal fit. All present constraints must pass (AND).
  Unknown `fits_*` subjects are ignored so future context kinds never break
  old parts — add `fits_axle="..."` tomorrow with zero loader changes.

The vehicle loader enforces it: an incompatible part warns and is dropped
(empty spec, code defaults), so a typo'd `part=` can never silently build a
franken-truck. Query it any time:

- `is_compatible("volvo/tb_k24", {"engine": "volvo/d13b", "family": "volvo_fh"})`
- `compatible_parts("turbo", engine="volvo/d12a", family="sim_sedan")`
  (the mod-shop query — TB_K24 excluded, universal StormX kept)
- `vehicle.compatible_parts def_id="2012_volvo_fh"` (defaults to turbos)

### Mount standards (scales past whitelists)

`fits_engine` whitelists don't scale: engine #200 would force an edit to
every turbo file. Mount tags fix that — either credential grants fit:

```xml
<!-- on the engine's <engine> spec child and/or the <part> attribute -->
<engine ... mount="FH_T4" />
<part id="TB_K24" type="turbo" ... mount="FH_T4" fits_engine="volvo/D13B volvo/D17A">
```

- A part declaring mounts fits when the counterpart (e.g. the engine)
  shares at least one tag; a part declaring neither fits nor mounts is
  universal. Either credential suffices, so a new `mount="FH_T4"` engine
  fits the old turbo with zero turbo edits.
- Mounts merge (union) across `extends=` chains.
- Full rules + authoring steps: `docs/vehicle_authoring.md`.

## Inheritance (`extends=`)

Parts merge like vehicles: `<part id="D13C" extends="volvo/D13B">` inherits
spec, fits and description, overriding per-attribute:

```xml
<part id="D13C" type="engine" manufacturer="volvo" name="Volvo D13C" extends="volvo/D13B">
    <engine power_kw="405" torque_nm="2800" />
</part>
```

`type` stays required; `manufacturer` defaults to the file's folder (not
inherited); `aftermarket` inherits when set on the base. Chains and
`part="none"` semantics mirror vehicles (see `docs/vehicle_authoring.md`).
Missing targets and cycles load standalone (warn) and fail validation.

## Commands

- `vehicle.list_parts` (filters: `ptype=`/`type=`, `manufacturer=`, `aftermarket=`)
- `vehicle.part_info part="volvo/D17A"`
- `vehicle.compatible_parts def_id="2012_volvo_fh" ptype="turbo"`
- `vehicle.compatible_parts def_id="2012_volvo_fh" ptype="injectors"`
  (mod-shop query works for every part kind, internals included)
- `vehicle.engine_info def_id="2012_volvo_fh"` (sim report: ratings,
  torque curve, cooling, starter, fitted sub-parts)

```python
from game.core.systems.vehicles import vehicle_parts as vp
vp.list_parts(ptype="engine")
vp.get_part("volvo/D13B")["spec"]["displacement_cc"]  # 12800
```
