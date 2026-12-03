# Game3D vehicle definitions

The new data-driven vehicle foundation lives in
`game3d/src/vehicle_definitions/`. It is deliberately separate from the
playable test vehicles in `game3d/src/vehicle.rs` and `game3d/src/excavator.rs`.
It reads definitions into typed Rust data but does not spawn vehicles, affect
physics, load assets, or execute scripts.

## Vehicle packages

Each vehicle is an immediate child folder of `data/vehicles3d/` and needs a
`vehicledata.xml` file to be considered:

```text
data/vehicles3d/
  utility_pickup/
    vehicledata.xml
    assets/        (optional)
    sounds/        (optional)
    scripts/       (optional; not executed)
```

Folders without `vehicledata.xml` and loose files at the root are ignored.
The existing root-level `starter.xml` remains the configuration for the
original Kei Truck and is not read by this catalog. Each descriptor is limited
to 1 MiB. A bad package is reported as a warning and skipped without blocking
other valid vehicles.

Call `vehicle_definitions::discover_vehicle_catalog()` to find the repository
data folder and load all packages, or `load_vehicle_catalog(path)` to supply a
specific directory. The returned catalog contains valid `VehicleDefinition`
values plus warnings. `parse_vehicle_data(xml, vehicle_folder)` is available
for validating a single descriptor.

## Descriptor format

The root is `<vehicle>` with required `id` and `name` attributes. Optional
fields include manufacturer, model, category, model year, and a description.
Typed sections are independently optional:

- `<dimensions>` uses metres; `<mass>` uses kilograms.
- `<engine>` records engine type, fuel, displacement, cylinders, power in kW,
  torque in Nm, and operating RPM values.
- `<transmission>` and `<drivetrain>` describe the gear set and driven layout.
- `<performance>` records top speed in km/h, 0–100 km/h time in seconds,
  towing and payload capacities in kilograms.
- `<seats>` holds a rated capacity plus optional individual seat roles, rows,
  and model-local XYZ positions in metres.
- `<registration>` captures road legality, registration, licence, inspection,
  insurance, and emissions requirements.
- `<extensions>` holds namespaced key/value properties for future modules.

The shipped `data/vehicles3d/utility_pickup/vehicledata.xml` demonstrates these
sections. Optional `assets/`, `sounds/`, and `scripts/` directories are
recorded in the package paths when present. Script discovery/execution and all
gameplay integration remain future work.
