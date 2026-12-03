//! Data-only definitions for the future modular Game3D vehicle system.
//!
//! This catalog is intentionally separate from `crate::vehicle`, which owns
//! the currently playable test vehicles. Loading definitions does not spawn
//! entities, load assets, or execute vehicle scripts.

mod loader;
mod model;

pub use loader::{
    MAX_VEHICLE_DATA_BYTES, VehicleCatalog, discover_vehicle_catalog, find_vehicles3d_dir,
    load_vehicle_catalog, parse_vehicle_data, parse_vehicle_part_data,
};
pub use model::{
    EnginePartSpecifications, InstalledPartReference, InstalledPartResolution, MassProperties,
    RegistrationRequirements, SeatDefinition, SeatLayout, VehicleDefinition, VehicleDimensions,
    VehicleEconomy, VehicleExtension, VehiclePackagePaths, VehiclePartDefinition,
};
