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

## Next (not in v1)

- Reverse gear, per-wheel brakes/temps, gearbox shift logic, torque curves,
  tire surfaces/wear, suspension geometry, electrics (battery drain/lights).
- `spawn_owned()` wiring to shop/ownership + optional ECS components.
- `data/vehicle_parts/` shared-parts split.
