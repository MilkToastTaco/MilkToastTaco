# Game3D vehicle definitions

Game3D's vehicle catalog is the source of truth for both vehicle package data
and playable vehicle runtime configuration. Definitions live in
`game3d/src/vehicle_definitions/`; the runtime consumes their model, handling,
suspension, and chassis settings when spawning and simulating catalog vehicles.
The existing Kei Truck and excavator remain on their separate legacy paths.

## Vehicle packages

Each vehicle is an immediate child folder of the built-in
`data/vehicles3d/` directory or an installed folder mod's `vehicles/`
directory. It needs a `vehicledata.xml` file to be considered:

```text
data/vehicles3d/
  ford_f150/
    vehicledata.xml
  chevy_1995_pickup/
    vehicledata.xml
  utility_pickup/
    vehicledata.xml
    parts/           (optional; XML part definitions)
    assets/        (optional)
    sounds/        (optional)
    scripts/       (optional; not executed)
  utility_suv/
    vehicledata.xml
```

An installed folder mod can use the same package layout:

```text
my_mod/
  moddata.xml
  vehicles/
    custom_van/
      vehicledata.xml
```

The game scans the built-in directory and recognized installed folder mods at
startup. A mod must have a valid `moddata.xml` manifest and be a folder mod;
vehicle definitions inside ZIP mods are not read. Folders without
`vehicledata.xml` and loose files at the root are ignored.
The root-level `starter.xml` remains the configuration for the original Kei
Truck and excavator and is not read by this catalog. Each descriptor is limited
to 1 MiB. Part XML files have the same size limit. A bad package or part is
reported as a warning and skipped without blocking other valid entries.

Call `vehicle_definitions::discover_vehicle_catalog()` to find the repository
data folder and load built-in and mod folder packages, or
`load_vehicle_catalog(path)` to supply one specific directory. The returned
`VehicleCatalog` is also inserted as a Game3D resource when the game starts.
Built-in definitions are loaded first; duplicate vehicle IDs from mods are
skipped with a warning, preserving the existing first-definition-wins rule.
`parse_vehicle_data(xml, vehicle_folder)` is available for validating a
single descriptor.

## Descriptor format

The root is `<vehicle>` with required `id` and `name` attributes. Optional
fields include manufacturer, model, category, model year, and a description.
Typed sections are independently optional:

- `<dimensions>` uses metres; `<mass>` uses kilograms.
- `<economy price="...">` stores the purchase price in base-currency credits.
- `<fuel capacity_l="..." type="..." usage_l_per_100km="...">` configures a
  liquid fuel tank, its required fuel type, and its driving consumption. New
  tanks with a valid fuel type start full; consumption is based on distance
  travelled. Fuel mechanics are enabled only when the model has both
  `fuel_filler_point` and `fuel_filler`
  nodes. A tank without a usage rate still needs its configured fuel type to
  drive, but does not burn fuel until a rate is provided.
- `<installed_parts>` references parts by globally unique ID. Each reference
  can include a `slot` and a positive `quantity` (default `1`).
- `<seats>` holds a rated capacity plus optional individual seat roles, rows,
  and model-local XYZ positions in metres.
- `<registration>` captures road legality, registration, licence, inspection,
  insurance, and emissions requirements.
- `<runtime>` opts a definition into gameplay. Its `type` selects a runtime
  handler; `wheeled` is currently the only supported type. Unknown or absent
  runtime data remains catalogued but cannot be spawned.
- `<extensions>` holds namespaced key/value properties for future modules.

### Wheeled runtime

The `<runtime type="wheeled">` section groups data by responsibility:

- `<model>` names the GLB asset, wheelbase, track, tyre radius, authored wheel
  locations, spawn offset, model orientation, wheel nodes, optional rim nodes,
  and wheel spin axis.
- `<handling>` controls acceleration, braking, reverse and forward speed,
  steering lock/rates, tyre grip, and wheel-spin response.
- `<suspension>` controls ride height, travel, spring frequency, and damping.
- `<chassis>` controls the collision box and rigid-body damping. Vehicle mass
  comes from `<mass curb_kg="...">`, unless `<chassis mass_kg="...">` sets a
  separate simulation mass.

Invalid optional numeric values warn and use the field's default; other valid
fields and the vehicle remain available. A package can therefore be tuned
without changing the runtime code. The Ford F-150 and 1995 Chevrolet pickup packages use this runtime. Their
models expose their tires and rims as separate named nodes; XML maps the wheel
and rim nodes rather than relying on a per-model spawn branch. The Chevrolet
definition also demonstrates a three-seat single cab.

When a tanked vehicle drops below 2% fuel, its available acceleration and speed
decrease proportionally with the remaining fuel. An empty tank prevents the
engine from applying drive power; use a compatible fuel bowser at the model's
filler to refuel it.

The Vehicles menu and `vehicle.spawn_vehicle` command can spawn multiple
instances of each supported catalog vehicle. Every instance stores its own
stable ID and the stable multiplayer player ID of its owner. Instance
transforms, velocities, definition IDs, and ownership are saved with the world.
This establishes saved ownership but does not yet replicate vehicle gameplay
over LAN.

## Parts

Parts are XML files placed directly in a vehicle package's optional `parts/`
folder. Their IDs are indexed across all valid vehicle packages, so a vehicle
can reuse a part declared by another package without having a `parts/` folder
of its own. Duplicate IDs keep the first definition in sorted package/file
order and add a warning.

```xml
<part schema_version="1"
      id="mtt.utility_pickup.engine.diesel_i6"
      type="engine"
      name="3.0L Turbo Diesel Inline Six">
    <engine_specs layout="inline_six"
                  fuel_type="diesel"
                  aspiration="turbocharged"
                  displacement_cc="3000"
                  cylinders="6"
                  bore_mm="95"
                  stroke_mm="105"
                  compression_ratio="17.5"
                  valves="24"
                  redline_rpm="4500" />
</part>
```

`type` is a free-form value, so new categories such as tires, wheels,
transmissions, turbos, and superchargers do not require changes to the loader.
Engine parts can use `<engine_specs>` for physical inputs. Power and torque
are intentionally not authored there; a future simulation can calculate them.
Other part types can store arbitrary `<property name="..." value="..."/>`
values inside `<properties>`. Optional `<requires>` lists other globally
addressed part IDs.

Missing installed or required parts are retained or skipped from the resolved
results as appropriate, and produce catalog warnings instead of preventing
other packages from loading. Use `VehicleCatalog::resolve_installed_parts()`
to resolve a vehicle's installed references.

The shipped `utility_pickup` and `utility_suv` examples demonstrate prices,
engine/tire parts, and an engine shared between packages; they remain
catalog-only until they have a supported runtime section. Optional `assets/`,
`sounds/`, and `scripts/` directories are recorded in package paths when
present. Scripts are not executed.
