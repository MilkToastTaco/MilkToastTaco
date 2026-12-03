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
    pub economy: Option<VehicleEconomy>,
    pub seats: Option<SeatLayout>,
    pub registration: Option<RegistrationRequirements>,
    pub installed_parts: Vec<InstalledPartReference>,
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

/// Purchase price in the game's base currency, credits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleEconomy {
    pub price_credits: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InstalledPartReference {
    pub part_id: String,
    pub slot: Option<String>,
    pub quantity: u16,
}

/// Physical engine inputs used by the future engine simulation.
///
/// Output values such as power and torque are deliberately not stored here;
/// they will be calculated from engine geometry and installed performance parts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnginePartSpecifications {
    pub layout: Option<String>,
    pub fuel_type: Option<String>,
    pub aspiration: Option<String>,
    pub displacement_cc: Option<u32>,
    pub cylinders: Option<u8>,
    pub bore_mm: Option<f32>,
    pub stroke_mm: Option<f32>,
    pub compression_ratio: Option<f32>,
    pub valves: Option<u8>,
    pub redline_rpm: Option<u32>,
}

/// A globally addressable part owned by one vehicle package.
#[derive(Clone, Debug, PartialEq)]
pub struct VehiclePartDefinition {
    pub schema_version: u32,
    pub id: String,
    /// Free-form so new part categories do not require a code change.
    pub part_type: String,
    pub name: String,
    pub description: Option<String>,
    pub source_vehicle_id: String,
    pub engine_specs: Option<EnginePartSpecifications>,
    pub properties: BTreeMap<String, String>,
    pub required_parts: Vec<String>,
    pub data_file: PathBuf,
}

/// One globally resolved part reference installed on a vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledPartResolution<'a> {
    pub parts: Vec<&'a VehiclePartDefinition>,
    pub missing_part_ids: Vec<String>,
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
