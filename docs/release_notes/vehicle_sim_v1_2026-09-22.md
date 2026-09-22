# Vehicle Sim v1 — 22/09/2026

Core lifecycle implementation for the vehicle system (`game/core/systems/vehicles/`).
Scope per agreement: core lifecycle + data, new XML, standalone-first.

## Added

- `data/vehicles/` directory layout (replaces the single `data/vehicle_defs.xml`,
  which is removed; loader still reads it as a fallback for old checkouts):
  `definitions.xml` (shared `<defaults>` + `<fuel_types>`) + one folder per
  vehicle (`sim_sedan/sim_sedan.xml`, `sim_pickup/`, `sim_tractor/`, `sim_hauler/`).
  Separate from the shop catalog `data/vehicles.xml`. Adding a vehicle = add one
  folder, e.g. `data/vehicles/volvo_fh5/volvo_fh5.xml`; folders reserve room for
  future assets (models/sounds). One corrupt file warns + skips, rest still load.
- `vehicle.py`: `Vehicle` dataclass (pos/heading/speed, inputs, engine/fuel,
  odometer, per-part damage) with graceful `to_dict`/`from_dict`.
- 14 subsystem helper modules (all pure, data-driven, commented):
  engine, fuel, damage (weighted condition), physics (arcade step), controller
  (input clamp + steer), transmission, drivetrain, differential, wheels, tires,
  suspension, steering, brakes, electrical.
- `vehicle_system.py`: dir-aware def loader (cached, graceful; accepts a directory,
  a single `<vehicle>` file, or a definitions file + sibling folders),
  spawn/despawn/get/list, set_input/start/stop, `tick(dt)` (move + fuel + wear +
  starvation + wrecks), damage/repair/refuel, bus emits, save provider
  `vehicle_sim`, 13 `vehicle.*` commands. Each def records its `source` file.
- `data/bus_events.xml`: `vehicle.spawned/despawned/fuel_empty/damaged/destroyed/repaired`.
- `game/core/tests/test_vehicle_sim.py`: 23 tests (defs, spawn, inputs, tick,
  fuel starvation, damage weighting, wrecks, repair, refuel, save roundtrip +
  corrupt-row grace, commands end-to-end, directory layout: files-on-disk,
  dir reload, single-file load, corrupt-file skip).
- `docs/vehicle_sim.md`: system doc.

## Bus / commands / save

- Bus: vehicle.spawned, vehicle.despawned, vehicle.fuel_empty, vehicle.damaged,
  vehicle.destroyed, vehicle.repaired (warn-only validated).
- Commands: vehicle.list_defs, vehicle.spawn/despawn/get/list/input/start/stop/
  tick/damage/repair/refuel/reset.
- Save key `vehicle_sim`, per-vehicle load grace.

## Verified

- 23/23 new tests pass; full suite 209 passed, no regressions.
- Standalone: no shop/ownership/economy imports; ECS migration planned later.

## 22/09/2026 update — per-vehicle folders

- Migrated `data/vehicle_defs.xml` -> `data/vehicles/definitions.xml +
  <vehicle>/<vehicle>.xml` per request; old file removed (loader fallback kept).
- `docs/vehicle_sim.md` Data section rewritten for the new layout.

## 22/09/2026 update — model years + multi-model families

- `<vehicle year="...">` (optional, 1886–2100; invalid loads as `None`).
- One family folder holds several model files, e.g.
  `data/vehicles/volvo_fh/2012_volvo_fh.xml` + `2020_volvo_fh.xml`; loader
  groups by folder (`family`), `list_defs` gains `family=`/`category=` filters
  and `year`/`family` fields, new `vehicle.list_families` + `list_families()`.
- `Vehicle` snapshots `year` + `family` at spawn (persisted in saves; pre-year
  saves load fine and backfill from the def).
- Data: years added to the 4 sim defs (1998/2008/2015/2019) + new `volvo_fh`
  example family (2012 vs 2020 specs).
- Tests: 6 new year/family tests (29 vehicle tests pass, 215 suite pass).

## 22/09/2026 update — vehicle parts system

- New `game/core/systems/vehicles/vehicle_parts.py`: parts registry over
  `data/vehicle_parts/<manufacturer>/<Part>.xml` (one `<part>` per file, any
  of the 11 subsystem types, `aftermarket="true"` flag, per-file corrupt
  grace, bare-id lookup when unique). Commands `vehicle.list_parts`
  (type/manufacturer/aftermarket filters) + `vehicle.part_info`.
- Vehicles reference parts via `part="manufacturer/id"` on any subsystem
  block (part spec = base, inline attrs override); missing parts warn +
  fall back to inline; fully-inline vehicles untouched. Resolved keys stored
  as `engine_part` etc. on the def.
- `engine_spec()` gains part-driven fields: displacement_cc, cylinders,
  compression_ratio, torque_nm, power_hp (derived).
- Data: volvo D12A/D13B/D17A/D16A_B engines (slash impossible in Windows
  filenames, so `D16A_B.xml`), I-Shift AT2612 transmission, LongHaul_315
  tires, aftermarket TorqueWorks TW9X (referenced by nothing stock, ready
  for the mod shop). Both FH models now carry zero inline engine stats
  (`<engine part="volvo/D13B"/>` / `"volvo/D17A"`, same numbers as before).
- Tests: `test_vehicle_parts.py`, 19 tests (registry, aftermarket, ref
  resolution, inline override, missing-part fallback, FH fuel burn from part
  rate, commands). 234 suite pass, no regressions.
- Docs: new `docs/vehicle_parts.md`; design-doc parts bullet marked implemented.

## 22/09/2026 update — sub-tiers, turbos, diffs, fitment

- `data/vehicle_parts/<manufacturer>/<category>/` sub-tiers (engines,
  transmissions, differentials, turbos, tires); loader scans recursively
  (flat files still load). Player-added `austin/` + `dodge/` engines kept
  and moved into `engines/` untouched.
- New `turbo` part kind + `vehicle_turbo.py`: power/torque_boost_pct scale
  effective figures and tick acceleration, fuel_penalty_pct scales burn,
  redline_shift_rpm carried. 2012 FH runs D13B + TB_K24 (380.8 kW);
  2020 FH stays NA (390 kW). Both FHs now reference I-Shift + RS1228 too.
- Generic `fits_*` compatibility: fits_engine/fits_engines whitelists,
  fits_family whitelists, universal when absent, AND-combined, unknown
  subjects ignored (future-proof). Enforced at vehicle load (incompatible
  part warns + drops to defaults); queryable via compatible_parts() +
  `vehicle.compatible_parts` command.
- Seeds: volvo TB_K24 (fits D13B/D17A), TorqueWorks StormX (universal
  aftermarket), volvo RS1228 (universal), TorqueWorks Locker (aftermarket,
  fits volvo_fh/sim_hauler families).
- Tests: 13 new (sub-tier sources, boost math, boosted tick, fuel penalty,
  view fields, fitment matrix, load-time drop, queries, commands).
  247 suite pass, no regressions. `docs/vehicle_parts.md` extended.

## 22/09/2026 update — futureproofing (validator, extends, mounts)

- **Validator**: new `vehicle_validate.py` (unknown attrs/blocks per schema,
  bad/ambiguous part refs, duplicate ids, implausible values, missing-block
  warnings, stock-aftermarket refs, load-dropping fitment as errors) +
  `vehicle.validate` command + `test_vehicle_data.py` auto-test: every file
  added from now on is validated with zero errors/warnings enforced.
- **Inheritance**: `<vehicle extends="...">` / `<part extends="...">`
  (chains, per-attribute merge, `part="none"` block opt-out, cycle/missing
  safe standalone loads). 2020 FH is now a pure delta on the 2012.
- **Mount standards**: `mount="FH_T4"` tags on engines + turbos; either
  credential (fits whitelist OR shared mount) grants fit, so new engines
  fit old turbos with zero turbo edits. `mounts_of()` API, mounts in
  `list_parts`, enforced at load + validated.
- **Docs**: new `docs/vehicle_authoring.md` (5-step vehicle, 3-step part,
  conventions, inheritance, fitment, error table).
- Tests: 14 new (extends matrix, part extends, validator flags, mounts
  matrix incl. the zero-turbo-edit case). 264 suite pass. (Also fixed a
  real find en route: a duplicated test class name silently dropping 4
  tests — names must stay unique.)

## Next (not in v1)

- Reverse gear, per-wheel brakes/temps, gearbox shift logic, torque curves,
  tire surfaces/wear, suspension geometry, electrics (battery drain/lights).
- `spawn_owned()` wiring to shop/ownership + optional ECS components.
- `data/vehicle_parts/` shared-parts split.
