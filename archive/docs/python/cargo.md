# Cargo system

What fits in which truck, and how heavy it gets. Core in
`game/core/systems/cargo.py`, data under `data/cargo/`, vehicles declare
one `<cargo>` block. It is currently independent from the 2D delivery-job
loop, but every load is queryable and evented for later cargo-aware jobs.

## Quick start

```python
from game.core.systems.vehicles import vehicle_system as vs
from game.core.systems import cargo

iid = vs.spawn("sim_hauler")["vehicle"]["instance_id"]
cargo.load(iid, "gravel", 5)   # 5 m3 x 1600 kg = 8 t aboard
cargo.load(iid, "diesel", 5)   # error: Tipper takes ['bulk_solid']
vs.tick(10.0)                  # heavier pulls slower (mass_factor)
cargo.unload(iid, "gravel", 5)
```

Commands: `cargo.list`, `cargo.info`, `cargo.volumes`,
`vehicle.load` / `vehicle.unload` / `vehicle.cargo`.

## Data (`data/cargo/`)

```
data/cargo/
  definitions.xml            # volume kinds + their allowed classes
  materials/steel.xml        # <cargo id="steel_beams" ...><unit .../></cargo>
  materials/lumber.xml
  materials/gravel.xml       # <bulk state="solid" density_kg_per_m3="1600" />
  materials/concrete.xml
  agricultural/wheat.xml, corn.xml, potatoes.xml
  liquids/diesel.xml, milk.xml   # state="liquid"
  special/machinery.xml      # big unit (3 x 2 m — needs a long bed)
  special/livestock.xml      # cattle, counted per head
```

One file per cargo, root is `<cargo id name category>` with exactly one
of `<bulk>` (measured in m3, `density_kg_per_m3` converts to weight) or
`<unit>` (counted, `weight_kg` + `length/width/height_m` each). Category is
the folder; physical class derives from the child (`bulk_solid`,
`bulk_liquid`, `unit`).

Volume kinds (`definitions.xml`, `allows="..."`): `flatbed`/`box` take
units; `tipper` takes loose solids; `tanker` takes liquids. New kinds
(e.g. a livestock trailer) just add a line.

## Vehicle capacity (`<cargo>` block)

```xml
<cargo volume="tipper" capacity_m3="15" max_kg="15000"
       bed_length_m="5.0" bed_width_m="2.4" />
```

The limit is whichever binds first: total volume vs `capacity_m3`, total
weight vs `max_kg` (heavy gravel binds on weight, light wheat on space).
Units must additionally fit the bed footprint (length + width; height when
`bed_height_m > 0`, 0 = open bed). No `<cargo>` block = hauls nothing
(cars, tractors). The block merges through `extends=` like any other.

Current fits: pickup = small flatbed, hauler = tipper, 2012 FH = big
flatbed, 2020 FH = tanker (refit over the inherited flatbed line).

## Weight → physics (v1 arcade mapping)

`mass_factor = curb / (curb + cargo)` scales acceleration AND braking in
`physics.step` (1.0 empty). A wheat-full hauler (~2.4x mass) pulls and
stops noticeably lazier; top speed stays drag-limited. Views report
`cargo_kg`, `cargo_m3`, `total_mass_kg`; loads persist in `vehicle_sim`
saves (graceful per-row, like everything else).

## Delivery jobs (future cargo integration)

The 2D delivery system currently generates abstract pickup-to-dropoff jobs
from map locations and pays by straight-line map distance. It does not yet
load or unload physical cargo. The cargo hooks are ready for that next step:
`get_loaded(instance)`
for the ledger, `weight_for`/`volume_for` for payouts, and
`cargo.loaded` / `cargo.unloaded` bus events carrying instance, cargo,
amount, weight and volume. A cargo-aware job can pick a load and destination,
call `load()`, drive, `unload()` at the marker, and pay per kg·km. Trailer
support lands the same way (a `<cargo>` block on a towed vehicle + combined
mass).
