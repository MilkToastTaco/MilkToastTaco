# Game3D vehicle definitions

The new data-driven vehicle foundation lives in
`game3d/src/vehicle_definitions/`. It is deliberately separate from the
playable test vehicles in `game3d/src/vehicle.rs` and `game3d/src/excavator.rs`.
It reads definitions into typed Rust data but does not spawn vehicles, affect
physics, load assets, or execute scripts.

## Vehicle packages

Each vehicle is an immediate child folder of the built-in
`data/vehicles3d/` directory or an installed folder mod's `vehicles/`
directory. It needs a `vehicledata.xml` file to be considered:

```text
data/vehicles3d/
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
The existing root-level `starter.xml` remains the configuration for the
original Kei Truck and is not read by this catalog. Each descriptor is limited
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
- `<installed_parts>` references parts by globally unique ID. Each reference
  can include a `slot` and a positive `quantity` (default `1`).
- `<seats>` holds a rated capacity plus optional individual seat roles, rows,
  and model-local XYZ positions in metres.
- `<registration>` captures road legality, registration, licence, inspection,
  insurance, and emissions requirements.
- `<extensions>` holds namespaced key/value properties for future modules.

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
engine/tire parts, and an engine shared between packages. Optional `assets/`,
`sounds/`, and `scripts/` directories are recorded in package paths when
present. Script discovery/execution and gameplay integration remain future
work.
