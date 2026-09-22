# Vehicle parts system

Every part gets its own XML file in `game/core/systems/vehicles/vehicle_parts.py`.
No engine (or gearbox, tire, ...) stats are hardcoded into vehicle files anymore —
vehicles just reference parts, and the part file is the single source of truth.

## Layout (`data/vehicle_parts/`)

One folder per manufacturer (OEM **or** aftermarket — the loader doesn't care),
one file per part:

```
data/vehicle_parts/
  volvo/D13B.xml          # <part id="D13B" type="engine" manufacturer="volvo" ...>
  volvo/D17A.xml
  volvo/D12A.xml
  volvo/D16A_B.xml        # NOTE: "D16A/B" can't be a Windows filename —
                          # the slash became an underscore in file + id.
  volvo/I-Shift_AT2612.xml
  volvo/LongHaul_315.xml
  torqueworks/TW9X.xml    # aftermarket="true" (see below)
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

## Commands

- `vehicle.list_parts` (filters: `ptype=`/`type=`, `manufacturer=`, `aftermarket=`)
- `vehicle.part_info part="volvo/D17A"`

```python
from game.core.systems.vehicles import vehicle_parts as vp
vp.list_parts(ptype="engine")
vp.get_part("volvo/D13B")["spec"]["displacement_cc"]  # 12800
```
