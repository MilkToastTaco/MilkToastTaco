//! Data-only definitions for the future modular Game3D vehicle system.
//!
//! This catalog is intentionally separate from `crate::vehicle`, which owns
//! the currently playable test vehicles. Loading definitions does not spawn
//! entities, load assets, or execute vehicle scripts.

use bevy::prelude::{App, Plugin};

mod loader;
mod model;

pub use loader::{
    discover_vehicle_catalog, find_vehicles3d_dir, load_vehicle_catalog, parse_vehicle_data,
    parse_vehicle_part_data, VehicleCatalog, MAX_VEHICLE_DATA_BYTES,
};
pub use model::{
    EnginePartSpecifications, InstalledPartReference, InstalledPartResolution, MassProperties,
    RegistrationRequirements, SeatDefinition, SeatLayout, VehicleChassisDefinition,
    VehicleDefinition, VehicleDimensions, VehicleEconomy, VehicleExtension,
    VehicleHandlingDefinition, VehicleModelDefinition, VehiclePackagePaths, VehiclePartDefinition,
    VehicleRuntimeDefinition, VehicleSuspensionDefinition,
};

/// Loads built-in and installed folder-mod definitions into a startup resource.
pub struct VehicleDefinitionsPlugin;

impl Plugin for VehicleDefinitionsPlugin {
    fn build(&self, app: &mut App) {
        let catalog = discover_vehicle_catalog();
        crate::logging::note(
            "vehicle definitions",
            &format!(
                "Loaded {} vehicle definitions and {} parts",
                catalog.vehicles.len(),
                catalog.parts.len()
            ),
        );
        for warning in &catalog.warnings {
            crate::logging::warning("vehicle definitions", warning);
        }
        app.insert_resource(catalog);
    }
}
