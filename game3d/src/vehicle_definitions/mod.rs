//! Data-only definitions for the future modular Game3D vehicle system.
//!
//! This catalog is intentionally separate from `crate::vehicle`, which owns
//! the currently playable test vehicles. Loading definitions does not spawn
//! entities, load assets, or execute vehicle scripts.

mod loader;
mod model;

pub use loader::{
    discover_vehicle_catalog, find_vehicles3d_dir, load_vehicle_catalog, parse_vehicle_data,
    VehicleCatalog, MAX_VEHICLE_DATA_BYTES,
};
pub use model::{
    DrivetrainDefinition, EngineDefinition, MassProperties, RegistrationRequirements,
    SeatDefinition, SeatLayout, TransmissionDefinition, VehicleDefinition, VehicleDimensions,
    VehicleExtension, VehiclePackagePaths, VehiclePerformance,
};
