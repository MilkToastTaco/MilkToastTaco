# Vehicle sim v1

Core lifecycle layer in `game/core/systems/vehicles/`. Standalone-first:
no shop/ownership/economy imports — spawn directly from
`data/vehicle_defs.xml` def ids. Dashboards and the REPL use `vehicle.*`
commands; other systems listen on the bus (`vehicle.spawned`,
`vehicle.damaged`, ...).

v1 scope: spawn/despawn/list, driver inputs (throttle/brake/steering),
engine start/stop, arcade-physics `tick(dt)`, fuel burn + starvation,
weighted part damage + wrecks, repair/refuel, save provider
`vehicle_sim`. Full engine curves / gearboxes / rigid bodies come later —
the 16 subsystem files already exist as pure helpers with stable names so
later work slots in without breaking this API.

## Quick start

```python
from game.core.systems.vehicles import vehicle_system as vs

vs.spawn("sim_sedan", pos=[0, 0, 0])
iid = vs.list_vehicles()[0]["instance_id"]
vs.start_engine(iid)
vs.set_input(iid, throttle=1.0)
vs.tick(5.0)  # call from the game loop; moves + burns fuel + wears parts
print(vs.get_vehicle(iid)["speed_kmh"], vs.get_vehicle(iid)["fuel_pct"])
```

Commands (same shape, for dashboards):

```python
from game.core.command_registry import execute
execute("vehicle.list_defs")
execute("vehicle.spawn", def_id="sim_pickup")
execute("vehicle.start", instance_id="veh_...")
execute("vehicle.input", instance_id="veh_...", throttle=1.0)
execute("vehicle.tick", dt=1.0)
```

## Data (`data/vehicles/`)

One folder per vehicle, plus one shared file — separate from the shop
catalog `data/vehicles.xml` (note: same name, different path — the catalog
is a file, the sim data is a folder):

```
data/vehicles/
  definitions.xml          # shared: <defaults> + <fuel_types> only
  sim_sedan/sim_sedan.xml  # root is a single <vehicle id="sim_sedan" ...>
  sim_pickup/sim_pickup.xml
  sim_tractor/sim_tractor.xml
  sim_hauler/sim_hauler.xml
```

Adding a vehicle = add one folder, e.g. `data/vehicles/volvo_fh5/volvo_fh5.xml`
(vehicle id defaults to the `id` attribute, not the folder name, so renames
stay explicit). The folder also reserves room for future assets (models,
sounds) next to the XML with no extra config.

Each `<vehicle>` carries one child block per subsystem (`physics`, `engine`,
`fuel`, `transmission`, `drivetrain`, `wheels`, `tires`,
`damage_weights`, ...). Missing blocks fall back to code defaults; unknown
tags are ignored. Fuel types live in `definitions.xml` (`<fuel_types>`);
global knobs in `<defaults>` (`tick_wear_per_km`, `fuel_warning_pct`).

The loader (`load_vehicle_defs`) reads the directory layout first; the old
single-file `data/vehicle_defs.xml` is still accepted as a fallback for old
checkouts but is no longer canonical. One corrupt file warns + skips while
the rest still load.

Starter defs: `sim_sedan`, `sim_pickup`, `sim_tractor`, `sim_hauler`.

## Tick model

- Throttle accelerates toward top speed (drag tapers near the top);
  brake decelerates; no input coasts down. v1 has no reverse.
- Steering turns the heading (~45°/s at full lock, scaled by speed).
- Fuel burn = idle trickle + full-load rate × throttle; empty tank cuts
  the engine and shouts `vehicle.fuel_empty`.
- Every km adds `tick_wear_per_km` damage to all tracked parts.
- Destroyed (condition 0) forces the engine off and blocks restart.
- One bad vehicle warns and is skipped — the tick never dies.

## Damage

Parts: engine, transmission, fuel, wheels, body, electrical, suspension.
Overall condition is weight-averaged (`damage_weights` block), so an
engine hit (weight 35) hurts far more than a body hit (weight 10).

## Save

Provider key `vehicle_sim`: list of vehicle dicts. Load is per-vehicle
graceful (corrupt rows warn + skip), fuel clamps to current def capacity,
unknown defs are kept (warn) so a def rename never wipes a save.
