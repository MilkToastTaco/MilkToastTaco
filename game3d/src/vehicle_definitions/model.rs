use std::collections::BTreeMap;
use std::path::PathBuf;

/// Static vehicle data loaded from one `vehicledata.xml` package.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleDefinition {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub category: Option<String>,
    pub model_year: Option<u16>,
    pub description: Option<String>,
    pub dimensions: Option<VehicleDimensions>,
    pub mass: Option<MassProperties>,
    pub engine: Option<EngineDefinition>,
    pub transmission: Option<TransmissionDefinition>,
    pub drivetrain: Option<DrivetrainDefinition>,
    pub performance: Option<VehiclePerformance>,
    pub seats: Option<SeatLayout>,
    pub registration: Option<RegistrationRequirements>,
    pub extensions: Vec<VehicleExtension>,
    pub package: VehiclePackagePaths,
}

/// Vehicle measurements use metres.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleDimensions {
    pub length_m: Option<f32>,
    pub width_m: Option<f32>,
    pub height_m: Option<f32>,
    pub wheelbase_m: Option<f32>,
    pub ground_clearance_m: Option<f32>,
}

/// Vehicle weights use kilograms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MassProperties {
    pub curb_kg: Option<f32>,
    pub gross_vehicle_kg: Option<f32>,
    pub payload_kg: Option<f32>,
}

/// Engine output and operating limits, with power in kW and torque in Nm.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EngineDefinition {
    pub kind: Option<String>,
    pub fuel_type: Option<String>,
    pub aspiration: Option<String>,
    pub displacement_cc: Option<u32>,
    pub cylinders: Option<u8>,
    pub power_kw: Option<f32>,
    pub torque_nm: Option<f32>,
    pub torque_rpm: Option<u32>,
    pub max_rpm: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TransmissionDefinition {
    pub kind: Option<String>,
    pub gears: Option<u8>,
    pub reverse_gears: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DrivetrainDefinition {
    pub layout: Option<String>,
    pub differential: Option<String>,
}

/// Performance ratings use km/h, seconds, and kilograms.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehiclePerformance {
    pub top_speed_kmh: Option<f32>,
    pub acceleration_0_100_s: Option<f32>,
    pub towing_capacity_kg: Option<f32>,
    pub payload_capacity_kg: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeatLayout {
    pub capacity: Option<u8>,
    pub seats: Vec<SeatDefinition>,
}

/// Optional position is local to the vehicle model, in metres.
#[derive(Clone, Debug, PartialEq)]
pub struct SeatDefinition {
    pub id: String,
    pub role: Option<String>,
    pub row: Option<u8>,
    pub position_m: Option<[f32; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RegistrationRequirements {
    pub required: Option<bool>,
    pub road_legal: Option<bool>,
    pub license_class: Option<String>,
    pub inspection_required: Option<bool>,
    pub insurance_required: Option<bool>,
    pub emissions_standard: Option<String>,
}

/// Namespaced key/value data reserved for future vehicle modules.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleExtension {
    pub id: String,
    pub properties: BTreeMap<String, String>,
}

/// Resolved paths for conventional package folders; scripts are never run.
#[derive(Clone, Debug, PartialEq)]
pub struct VehiclePackagePaths {
    pub root: PathBuf,
    pub vehicle_data_file: PathBuf,
    pub assets_dir: Option<PathBuf>,
    pub sounds_dir: Option<PathBuf>,
    pub scripts_dir: Option<PathBuf>,
}
