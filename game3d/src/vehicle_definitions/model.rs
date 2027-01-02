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
    pub fuel_capacity_liters: Option<f32>,
    pub fuel_type: Option<String>,
    pub fuel_usage_l_per_100km: Option<f32>,
    pub seats: Option<SeatLayout>,
    pub registration: Option<RegistrationRequirements>,
    pub runtime: Option<VehicleRuntimeDefinition>,
    pub installed_parts: Vec<InstalledPartReference>,
    pub extensions: Vec<VehicleExtension>,
    pub package: VehiclePackagePaths,
}

/// Optional gameplay configuration consumed by a registered runtime handler.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleRuntimeDefinition {
    pub vehicle_type: String,
    pub model: VehicleModelDefinition,
    pub handling: VehicleHandlingDefinition,
    pub suspension: VehicleSuspensionDefinition,
    pub chassis: VehicleChassisDefinition,
}

/// Rendered model and wheel-node layout for a runtime vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleModelDefinition {
    pub asset: String,
    pub wheelbase_m: f32,
    pub track_m: f32,
    pub wheel_radius_m: f32,
    pub model_wheel_radius_m: f32,
    pub wheel_center_y_m: f32,
    pub front_axle_z_m: f32,
    pub rear_axle_z_m: f32,
    pub spawn_offset_x_m: f32,
    pub rotation_y_degrees: f32,
    pub wheel_spin_axis: String,
    pub wheel_nodes: [String; 4],
    pub rim_nodes: [Option<String>; 4],
}

impl Default for VehicleModelDefinition {
    fn default() -> Self {
        Self {
            asset: String::new(),
            wheelbase_m: 2.7,
            track_m: 1.6,
            wheel_radius_m: 0.38,
            model_wheel_radius_m: 0.38,
            wheel_center_y_m: 0.0,
            front_axle_z_m: 1.35,
            rear_axle_z_m: -1.35,
            spawn_offset_x_m: 4.0,
            rotation_y_degrees: 180.0,
            wheel_spin_axis: "y".to_string(),
            wheel_nodes: [
                "wheel_fl".to_string(),
                "wheel_fr".to_string(),
                "wheel_rl".to_string(),
                "wheel_rr".to_string(),
            ],
            rim_nodes: [None, None, None, None],
        }
    }
}

/// Engine-independent controls and grip tuning for a wheeled vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleHandlingDefinition {
    pub acceleration_m_s2: f32,
    pub braking_m_s2: f32,
    pub reverse_speed_m_s: f32,
    pub top_speed_m_s: f32,
    pub steering_angle_degrees: f32,
    pub steering_rate_degrees_s: f32,
    pub steering_center_rate_degrees_s: f32,
    pub steering_center_speed_m_s: f32,
    pub tyre_grip: f32,
    pub wheel_spin_mass_fraction: f32,
    pub wheel_spin_decay_s: f32,
}

impl Default for VehicleHandlingDefinition {
    fn default() -> Self {
        Self {
            acceleration_m_s2: 7.0,
            braking_m_s2: 12.0,
            reverse_speed_m_s: 7.0,
            top_speed_m_s: 25.0,
            steering_angle_degrees: 32.0,
            steering_rate_degrees_s: 90.0,
            steering_center_rate_degrees_s: 90.0,
            steering_center_speed_m_s: 10.0,
            tyre_grip: 1.2,
            wheel_spin_mass_fraction: 0.1,
            wheel_spin_decay_s: 6.0,
        }
    }
}

/// Raycast-suspension tuning for a wheeled vehicle.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleSuspensionDefinition {
    pub rest_height_m: f32,
    pub travel_m: f32,
    pub spring_frequency_hz: f32,
    pub damping_ratio: f32,
}

impl Default for VehicleSuspensionDefinition {
    fn default() -> Self {
        Self {
            rest_height_m: 0.85,
            travel_m: 0.35,
            spring_frequency_hz: 3.0,
            damping_ratio: 0.8,
        }
    }
}

/// Chassis collision shape and damping, separate from its rendered model.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleChassisDefinition {
    pub mass_kg: Option<f32>,
    pub collider_width_m: f32,
    pub collider_height_m: f32,
    pub collider_length_m: f32,
    pub angular_damping: f32,
    pub linear_damping: f32,
}

impl Default for VehicleChassisDefinition {
    fn default() -> Self {
        Self {
            mass_kg: None,
            collider_width_m: 1.85,
            collider_height_m: 0.65,
            collider_length_m: 3.7,
            angular_damping: 0.8,
            linear_damping: 0.03,
        }
    }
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
