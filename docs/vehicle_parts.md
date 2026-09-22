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
    <engine displacement_cc="12800" cylinders="6" compression_ratio="17.5"
            power_kw="340" torque_nm="2500" idle_rpm="600"
            redline_rpm="2100" fuel_per_hour_full="36.0" fuel_type="diesel" />
</part>
```

Rules: `id` required (falls back to file stem); `type` should be one of the
11 subsystem blocks (unknown types warn but still load); `manufacturer`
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

`engine_spec()` now carries the part-driven fields alongside the sim ones:

| field | example (D17A) | used by |
|---|---|---|
| `power_kw` / `power_hp` (derived) | 390 / 530 | sim + dashboards |
| `torque_nm` | 3000 | dashboards, future curves |
| `displacement_cc` | 17000 | dashboards, mod shop |
| `cylinders` | 6 | dashboards |
| `compression_ratio` | 18.0 | dashboards |
| `idle_rpm` / `redline_rpm` / `fuel_per_hour_full` | 550 / 2100 / 37.0 | sim |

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
- v1 arcade mapping: top speed stays drag-limited. The 2012 FH (D13B + 12%
  boost = 380.8 kW) vs the NA 2020 FH (390 kW) makes a nice demo pair.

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

```python
from game.core.systems.vehicles import vehicle_parts as vp
vp.list_parts(ptype="engine")
vp.get_part("volvo/D13B")["spec"]["displacement_cc"]  # 12800
```
