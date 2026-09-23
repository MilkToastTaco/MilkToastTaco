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
   `damage_weights`. Copy the closest sibling model and change
   what differs (or use `extends=` — see below).
4. **Reference parts, don't paste stats**: `<engine part="volvo/D13B" />`
   instead of inline numbers. Inline attributes still work and override the
   part (handy for de-tunes). `vehicle.compatible_parts` tells you what fits.
5. **Validate**: run `vehicle.validate` (dev command) or
   `pytest game/core/tests/test_vehicle_data.py`. Zero errors AND zero
   warnings required — the suite enforces this on every file, including yours.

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
    <!-- Ratings are COMPUTED (see docs/engine_sim.md): physics in, figures out. -->
    <engine displacement_cc="12800" cylinders="6" compression_ratio="17.5"
            fuel_type="diesel" boost_ratio="2.7" />
</part>
```

Engines also take `volumetric_efficiency`, `bore_mm`/`stroke_mm`, and
explicit `idle_rpm`/`redline_rpm` overrides (valvetrain-limited mills).
Engine internals are their own parts (`starter`, `crankshaft`,
`injectors`, `pistons`, `radiator` — same 3 steps, spec child named
after the type) fitted as vehicle blocks; missing blocks mean stock
built-in. `vehicle.engine_info` shows the computed result.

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
  `vehicle.list_defs family="volvo_fh"` lists one line.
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

## Add cargo in 3 steps

1. **Cargo type**: `data/cargo/<category>/<name>.xml`, root
   `<cargo id name category>` with exactly one `<bulk state density>` (m3,
   no dimensions) or `<unit weight length width height>` (counted).
2. **Capacity on the vehicle**: `<cargo volume="tipper" capacity_m3="15"
   max_kg="15000" bed_length_m="5.0" bed_width_m="2.4" />` — volume kind
   from `definitions.xml` decides the allowed classes; weight and space
   bind independently; units must fit the bed.
3. **Validate + test-load**: `vehicle.validate`, then
   `vehicle.load`/`vehicle.cargo` on a spawn. Full rules: `docs/cargo.md`.

## Common validator errors (and the fix)

| error | meaning | fix |
|---|---|---|
| `attr: <engine> has unknown attribute 'powre_kw'` | typo | correct the spelling (see `KNOWN_ATTRS` in `vehicle_validate.py`) |
| `part-ref: references unknown part 'volvo/D31B'` | typo'd ref or missing file | fix ref or add the part file |
| `duplicate-id` | id taken | pick a unique id |
| `fitment: ... does not fit (loader would drop it)` | turbo/diff whitelist rejects it | fit a compatible part or widen `fits_*` |
| `aftermarket-stock` | stock truck points at mod-shop part | drop the ref or un-flag the part |
| `value: <physics> mass_kg must be > 0` | nonsense number | fix the number |
