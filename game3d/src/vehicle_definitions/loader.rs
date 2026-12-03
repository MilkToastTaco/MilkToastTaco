use super::model::*;
use roxmltree::Node;
use std::collections::BTreeSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub const MAX_VEHICLE_DATA_BYTES: u64 = 1024 * 1024;

/// A best-effort collection of valid vehicle definitions and loader warnings.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VehicleCatalog {
    pub vehicles: Vec<VehicleDefinition>,
    pub warnings: Vec<String>,
}

/// Locate the repository's `data/vehicles3d` directory from common launch locations.
pub fn find_vehicles3d_dir() -> PathBuf {
    let working_directory = std::env::current_dir().ok();
    let executable_directory = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));

    for start in [working_directory, executable_directory]
        .into_iter()
        .flatten()
    {
        for parent in start.ancestors() {
            let candidate = parent.join("data").join("vehicles3d");
            if candidate.is_dir() {
                return candidate;
            }
        }
    }

    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(|root| root.join("data").join("vehicles3d"))
        .unwrap_or_else(|| PathBuf::from("data").join("vehicles3d"))
}

/// Find the data directory and load its vehicle packages without starting gameplay.
pub fn discover_vehicle_catalog() -> VehicleCatalog {
    load_vehicle_catalog(&find_vehicles3d_dir())
}

/// Load immediate child folders containing a regular `vehicledata.xml` file.
///
/// Other files and folders without that descriptor are ignored. Invalid vehicle
/// entries produce warnings and do not prevent other definitions from loading.
pub fn load_vehicle_catalog(root: &Path) -> VehicleCatalog {
    let mut catalog = VehicleCatalog::default();
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) => {
            catalog.warnings.push(format!(
                "Could not scan vehicle data directory '{}': {error}",
                root.display()
            ));
            return catalog;
        }
    };

    let mut vehicle_directories = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => match entry.file_type() {
                Ok(file_type) if file_type.is_dir() => vehicle_directories.push(entry.path()),
                Ok(_) => {}
                Err(error) => catalog.warnings.push(format!(
                    "Could not inspect vehicle package entry '{}': {error}",
                    entry.path().display()
                )),
            },
            Err(error) => catalog.warnings.push(format!(
                "Could not read an entry in '{}': {error}",
                root.display()
            )),
        }
    }
    vehicle_directories.sort();

    let mut loaded_ids = BTreeSet::new();
    for directory in vehicle_directories {
        let data_file = directory.join("vehicledata.xml");
        let metadata = match fs::symlink_metadata(&data_file) {
            Ok(metadata) if metadata.file_type().is_file() => metadata,
            Ok(_) => {
                catalog.warnings.push(format!(
                    "Vehicle descriptor '{}' is not a regular file; skipped.",
                    data_file.display()
                ));
                continue;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Could not inspect vehicle descriptor '{}': {error}",
                    data_file.display()
                ));
                continue;
            }
        };
        if metadata.len() > MAX_VEHICLE_DATA_BYTES {
            catalog.warnings.push(format!(
                "Vehicle descriptor '{}' exceeds the {} byte limit; skipped.",
                data_file.display(),
                MAX_VEHICLE_DATA_BYTES
            ));
            continue;
        }

        let bytes = match fs::read(&data_file) {
            Ok(bytes) => bytes,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Could not read vehicle descriptor '{}': {error}",
                    data_file.display()
                ));
                continue;
            }
        };
        if bytes.len() as u64 > MAX_VEHICLE_DATA_BYTES {
            catalog.warnings.push(format!(
                "Vehicle descriptor '{}' grew beyond the {} byte limit; skipped.",
                data_file.display(),
                MAX_VEHICLE_DATA_BYTES
            ));
            continue;
        }

        let xml = match String::from_utf8(bytes) {
            Ok(xml) => xml,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Vehicle descriptor '{}' is not valid UTF-8: {error}",
                    data_file.display()
                ));
                continue;
            }
        };
        match parse_vehicle_data(&xml, &directory) {
            Ok((vehicle, warnings)) => {
                catalog.warnings.extend(
                    warnings
                        .into_iter()
                        .map(|warning| format!("{}: {warning}", directory.display())),
                );
                if !loaded_ids.insert(vehicle.id.clone()) {
                    catalog.warnings.push(format!(
                        "Duplicate vehicle id '{}' in '{}'; skipped.",
                        vehicle.id,
                        directory.display()
                    ));
                    continue;
                }
                catalog.vehicles.push(vehicle);
            }
            Err(error) => catalog.warnings.push(format!(
                "Vehicle package '{}' skipped: {error}",
                directory.display()
            )),
        }
    }

    catalog
        .vehicles
        .sort_by(|left, right| left.id.cmp(&right.id));
    catalog
}

/// Parse one vehicle descriptor and retain warnings for malformed optional fields.
pub fn parse_vehicle_data(
    xml: &str,
    vehicle_directory: &Path,
) -> Result<(VehicleDefinition, Vec<String>), String> {
    let document = roxmltree::Document::parse(xml)
        .map_err(|error| format!("invalid vehicledata.xml: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name("vehicle") {
        return Err(format!(
            "root is <{}>, expected <vehicle>",
            root.tag_name().name()
        ));
    }

    let mut warnings = Vec::new();
    let id = required_attribute(root, "id")?;
    let name = required_attribute(root, "name")?;
    let schema_version = match root.attribute("schema_version") {
        Some(raw) => match raw.trim().parse::<u32>() {
            Ok(version) if version > 0 => {
                if version > 1 {
                    warnings.push(format!(
                        "schema_version {version} is newer than the loader; known fields will still be read"
                    ));
                }
                version
            }
            _ => {
                warnings.push(format!("invalid schema_version '{raw}'; using version 1"));
                1
            }
        },
        None => 1,
    };

    let supported_sections = [
        "description",
        "dimensions",
        "mass",
        "engine",
        "transmission",
        "drivetrain",
        "performance",
        "seats",
        "registration",
        "extensions",
    ];
    for child in root.children().filter(Node::is_element) {
        let section = child.tag_name().name();
        if !supported_sections.contains(&section) {
            warnings.push(format!("unrecognized <{section}> section was ignored"));
        }
    }

    let dimensions = child(root, "dimensions").map(|node| parse_dimensions(node, &mut warnings));
    let mass = child(root, "mass").map(|node| parse_mass(node, &mut warnings));
    let engine = child(root, "engine").map(|node| parse_engine(node, &mut warnings));
    let transmission =
        child(root, "transmission").map(|node| parse_transmission(node, &mut warnings));
    let drivetrain = child(root, "drivetrain").map(parse_drivetrain);
    let performance = child(root, "performance").map(|node| parse_performance(node, &mut warnings));
    let seats = child(root, "seats").map(|node| parse_seats(node, &mut warnings));
    let registration =
        child(root, "registration").map(|node| parse_registration(node, &mut warnings));
    let extensions = child(root, "extensions")
        .map(|node| parse_extensions(node, &mut warnings))
        .unwrap_or_default();

    let model_year = unsigned_attribute(root, "model_year", "vehicle", &mut warnings);
    let model_year = model_year.and_then(|year| match u16::try_from(year) {
        Ok(year) => Some(year),
        Err(_) => {
            warnings.push("model_year is outside the supported range and was ignored".to_string());
            None
        }
    });

    let package = VehiclePackagePaths {
        root: vehicle_directory.to_path_buf(),
        vehicle_data_file: vehicle_directory.join("vehicledata.xml"),
        assets_dir: existing_package_directory(vehicle_directory, "assets", &mut warnings),
        sounds_dir: existing_package_directory(vehicle_directory, "sounds", &mut warnings),
        scripts_dir: existing_package_directory(vehicle_directory, "scripts", &mut warnings),
    };
    let description = child(root, "description")
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);

    Ok((
        VehicleDefinition {
            schema_version,
            id,
            name,
            manufacturer: string_attribute(root, "manufacturer"),
            model: string_attribute(root, "model"),
            category: string_attribute(root, "category"),
            model_year,
            description,
            dimensions,
            mass,
            engine,
            transmission,
            drivetrain,
            performance,
            seats,
            registration,
            extensions,
            package,
        },
        warnings,
    ))
}

fn required_attribute(node: Node<'_, '_>, name: &str) -> Result<String, String> {
    node.attribute(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("missing required '{name}' attribute"))
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|candidate| candidate.is_element() && candidate.has_tag_name(name))
}

fn string_attribute(node: Node<'_, '_>, name: &str) -> Option<String> {
    node.attribute(name)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn float_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<f32> {
    let raw = node.attribute(name)?;
    match raw.trim().parse::<f32>() {
        Ok(value) if value.is_finite() => Some(value),
        _ => {
            warnings.push(format!("<{section}> has invalid {name}='{raw}'"));
            None
        }
    }
}

fn nonnegative_float_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<f32> {
    let value = float_attribute(node, name, section, warnings)?;
    if value >= 0.0 {
        Some(value)
    } else {
        warnings.push(format!(
            "<{section}> has negative {name}={value}; value ignored"
        ));
        None
    }
}

fn unsigned_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<u32> {
    let raw = node.attribute(name)?;
    match raw.trim().parse::<u32>() {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!("<{section}> has invalid {name}='{raw}'"));
            None
        }
    }
}

fn small_unsigned_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<u8> {
    let value = unsigned_attribute(node, name, section, warnings)?;
    match u8::try_from(value) {
        Ok(value) => Some(value),
        Err(_) => {
            warnings.push(format!(
                "<{section}> {name}={value} is outside the supported range"
            ));
            None
        }
    }
}

fn boolean_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<bool> {
    let raw = node.attribute(name)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => {
            warnings.push(format!(
                "<{section}> has invalid {name}='{raw}' (use true or false)"
            ));
            None
        }
    }
}

fn parse_dimensions(node: Node<'_, '_>, warnings: &mut Vec<String>) -> VehicleDimensions {
    VehicleDimensions {
        length_m: nonnegative_float_attribute(node, "length_m", "dimensions", warnings),
        width_m: nonnegative_float_attribute(node, "width_m", "dimensions", warnings),
        height_m: nonnegative_float_attribute(node, "height_m", "dimensions", warnings),
        wheelbase_m: nonnegative_float_attribute(node, "wheelbase_m", "dimensions", warnings),
        ground_clearance_m: nonnegative_float_attribute(
            node,
            "ground_clearance_m",
            "dimensions",
            warnings,
        ),
    }
}

fn parse_mass(node: Node<'_, '_>, warnings: &mut Vec<String>) -> MassProperties {
    MassProperties {
        curb_kg: nonnegative_float_attribute(node, "curb_kg", "mass", warnings),
        gross_vehicle_kg: nonnegative_float_attribute(node, "gross_vehicle_kg", "mass", warnings),
        payload_kg: nonnegative_float_attribute(node, "payload_kg", "mass", warnings),
    }
}

fn parse_engine(node: Node<'_, '_>, warnings: &mut Vec<String>) -> EngineDefinition {
    EngineDefinition {
        kind: string_attribute(node, "type"),
        fuel_type: string_attribute(node, "fuel_type"),
        aspiration: string_attribute(node, "aspiration"),
        displacement_cc: unsigned_attribute(node, "displacement_cc", "engine", warnings),
        cylinders: small_unsigned_attribute(node, "cylinders", "engine", warnings),
        power_kw: nonnegative_float_attribute(node, "power_kw", "engine", warnings),
        torque_nm: nonnegative_float_attribute(node, "torque_nm", "engine", warnings),
        torque_rpm: unsigned_attribute(node, "torque_rpm", "engine", warnings),
        max_rpm: unsigned_attribute(node, "max_rpm", "engine", warnings),
    }
}

fn parse_transmission(node: Node<'_, '_>, warnings: &mut Vec<String>) -> TransmissionDefinition {
    TransmissionDefinition {
        kind: string_attribute(node, "type"),
        gears: small_unsigned_attribute(node, "gears", "transmission", warnings),
        reverse_gears: small_unsigned_attribute(node, "reverse_gears", "transmission", warnings),
    }
}

fn parse_drivetrain(node: Node<'_, '_>) -> DrivetrainDefinition {
    DrivetrainDefinition {
        layout: string_attribute(node, "layout"),
        differential: string_attribute(node, "differential"),
    }
}

fn parse_performance(node: Node<'_, '_>, warnings: &mut Vec<String>) -> VehiclePerformance {
    VehiclePerformance {
        top_speed_kmh: nonnegative_float_attribute(node, "top_speed_kmh", "performance", warnings),
        acceleration_0_100_s: nonnegative_float_attribute(
            node,
            "acceleration_0_100_s",
            "performance",
            warnings,
        ),
        towing_capacity_kg: nonnegative_float_attribute(
            node,
            "towing_capacity_kg",
            "performance",
            warnings,
        ),
        payload_capacity_kg: nonnegative_float_attribute(
            node,
            "payload_capacity_kg",
            "performance",
            warnings,
        ),
    }
}

fn parse_seats(node: Node<'_, '_>, warnings: &mut Vec<String>) -> SeatLayout {
    let capacity = small_unsigned_attribute(node, "capacity", "seats", warnings);
    let mut seats = Vec::new();
    for seat in node
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("seat"))
    {
        let id = match required_attribute(seat, "id") {
            Ok(id) => id,
            Err(_) => {
                warnings.push("<seats> contains a <seat> without an id; seat ignored".to_string());
                continue;
            }
        };
        let coordinates = ["x_m", "y_m", "z_m"];
        let has_position = coordinates
            .iter()
            .any(|name| seat.attribute(*name).is_some());
        let position_m = if has_position {
            let position = coordinates.map(|name| float_attribute(seat, name, "seat", warnings));
            match position {
                [Some(x), Some(y), Some(z)] => Some([x, y, z]),
                _ => {
                    warnings.push(format!(
                        "<seat id='{id}'> position needs valid x_m, y_m, and z_m"
                    ));
                    None
                }
            }
        } else {
            None
        };
        seats.push(SeatDefinition {
            id,
            role: string_attribute(seat, "role"),
            row: small_unsigned_attribute(seat, "row", "seat", warnings),
            position_m,
        });
    }
    SeatLayout { capacity, seats }
}

fn parse_registration(node: Node<'_, '_>, warnings: &mut Vec<String>) -> RegistrationRequirements {
    RegistrationRequirements {
        required: boolean_attribute(node, "required", "registration", warnings),
        road_legal: boolean_attribute(node, "road_legal", "registration", warnings),
        license_class: string_attribute(node, "license_class"),
        inspection_required: boolean_attribute(
            node,
            "inspection_required",
            "registration",
            warnings,
        ),
        insurance_required: boolean_attribute(node, "insurance_required", "registration", warnings),
        emissions_standard: string_attribute(node, "emissions_standard"),
    }
}

fn parse_extensions(node: Node<'_, '_>, warnings: &mut Vec<String>) -> Vec<VehicleExtension> {
    let mut extensions = Vec::new();
    for extension in node
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("extension"))
    {
        let id = match required_attribute(extension, "id") {
            Ok(id) => id,
            Err(_) => {
                warnings.push("<extensions> contains an <extension> without an id; ignored".into());
                continue;
            }
        };
        let mut properties = std::collections::BTreeMap::new();
        for property in extension
            .children()
            .filter(|child| child.is_element() && child.has_tag_name("property"))
        {
            let Some(name) = string_attribute(property, "name") else {
                warnings.push(format!(
                    "<extension id='{id}'> contains a property without a name; ignored"
                ));
                continue;
            };
            let value = property
                .attribute("value")
                .or_else(|| property.text())
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if properties.insert(name.clone(), value).is_some() {
                warnings.push(format!(
                    "<extension id='{id}'> repeats property '{name}'; later value used"
                ));
            }
        }
        extensions.push(VehicleExtension { id, properties });
    }
    extensions
}

fn existing_package_directory(
    vehicle_directory: &Path,
    name: &str,
    warnings: &mut Vec<String>,
) -> Option<PathBuf> {
    let path = vehicle_directory.join(name);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.file_type().is_dir() => Some(path),
        Ok(metadata) if metadata.file_type().is_symlink() => {
            warnings.push(format!(
                "package folder '{name}' is a symbolic link and was not followed"
            ));
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "mtt-game3d-vehicle-data-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temporary vehicle root");
            Self(path)
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample_vehicle(id: &str) -> String {
        format!(
            r#"<vehicle schema_version="1" id="{id}" name="Test Truck">
                <description>A data-only test vehicle.</description>
                <dimensions length_m="5.2" wheelbase_m="3.1" />
                <mass curb_kg="2100" gross_vehicle_kg="3200" />
                <engine type="inline_six" fuel_type="diesel" displacement_cc="3000"
                    cylinders="6" power_kw="150" torque_nm="500" torque_rpm="1800" />
                <transmission type="automatic" gears="8" />
                <drivetrain layout="4x4" />
                <performance top_speed_kmh="180" towing_capacity_kg="3000" />
                <seats capacity="2">
                    <seat id="driver" role="driver" x_m="-0.35" y_m="0.8" z_m="0.6" />
                    <seat id="passenger" role="passenger" />
                </seats>
                <registration required="true" road_legal="true" license_class="B"
                    inspection_required="false" insurance_required="true"
                    emissions_standard="Euro 6" />
                <extensions>
                    <extension id="future_module">
                        <property name="mode" value="demo" />
                    </extension>
                </extensions>
            </vehicle>"#
        )
    }

    #[test]
    fn discovers_vehicle_folders_and_ignores_folders_without_descriptors() {
        let root = TempDirectory::new();
        fs::create_dir(root.0.join("empty_folder")).expect("empty folder");
        fs::write(root.0.join("starter.xml"), "<vehicle />").expect("legacy root file");
        let package = root.0.join("utility_truck");
        fs::create_dir(&package).expect("vehicle package");
        fs::write(
            package.join("vehicledata.xml"),
            sample_vehicle("utility_truck"),
        )
        .expect("vehicle descriptor");

        let catalog = load_vehicle_catalog(&root.0);

        assert_eq!(catalog.vehicles.len(), 1);
        assert_eq!(catalog.vehicles[0].id, "utility_truck");
        assert!(catalog.warnings.is_empty());
    }

    #[test]
    fn parses_modular_vehicle_specs_and_optional_package_directories() {
        let root = TempDirectory::new();
        let package = root.0.join("utility_truck");
        fs::create_dir(&package).expect("vehicle package");
        for directory in ["assets", "sounds", "scripts"] {
            fs::create_dir(package.join(directory)).expect("package folder");
        }

        let (vehicle, warnings) =
            parse_vehicle_data(&sample_vehicle("utility_truck"), &package).expect("valid vehicle");

        assert!(warnings.is_empty());
        assert_eq!(vehicle.schema_version, 1);
        assert_eq!(vehicle.name, "Test Truck");
        assert_eq!(vehicle.dimensions.as_ref().unwrap().wheelbase_m, Some(3.1));
        assert_eq!(vehicle.mass.as_ref().unwrap().curb_kg, Some(2100.0));
        let engine = vehicle.engine.as_ref().unwrap();
        assert_eq!(engine.power_kw, Some(150.0));
        assert_eq!(engine.torque_nm, Some(500.0));
        assert_eq!(vehicle.seats.as_ref().unwrap().capacity, Some(2));
        assert_eq!(
            vehicle.seats.as_ref().unwrap().seats[0].position_m,
            Some([-0.35, 0.8, 0.6])
        );
        assert_eq!(
            vehicle
                .registration
                .as_ref()
                .unwrap()
                .license_class
                .as_deref(),
            Some("B")
        );
        assert_eq!(
            vehicle.extensions[0]
                .properties
                .get("mode")
                .map(String::as_str),
            Some("demo")
        );
        assert!(vehicle.package.assets_dir.is_some());
        assert!(vehicle.package.sounds_dir.is_some());
        assert!(vehicle.package.scripts_dir.is_some());
    }

    #[test]
    fn invalid_vehicle_does_not_prevent_other_packages_from_loading() {
        let root = TempDirectory::new();
        let invalid = root.0.join("broken");
        fs::create_dir(&invalid).expect("invalid package");
        fs::write(invalid.join("vehicledata.xml"), "<vehicle>").expect("malformed XML");
        let valid = root.0.join("valid");
        fs::create_dir(&valid).expect("valid package");
        fs::write(valid.join("vehicledata.xml"), sample_vehicle("valid"))
            .expect("valid descriptor");

        let catalog = load_vehicle_catalog(&root.0);

        assert_eq!(catalog.vehicles.len(), 1);
        assert_eq!(catalog.vehicles[0].id, "valid");
        assert_eq!(catalog.warnings.len(), 1);
        assert!(catalog.warnings[0].contains("broken"));
    }

    #[test]
    fn loads_the_shipped_example_vehicle_definition() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
            .join("data")
            .join("vehicles3d");

        let catalog = load_vehicle_catalog(&root);
        let vehicle = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "utility_pickup")
            .expect("shipped utility pickup");

        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        assert_eq!(vehicle.engine.as_ref().unwrap().power_kw, Some(150.0));
        assert_eq!(vehicle.seats.as_ref().unwrap().capacity, Some(5));
    }

    #[test]
    fn invalid_optional_values_warn_but_keep_the_vehicle() {
        let xml = sample_vehicle("utility_truck").replace("power_kw=\"150\"", "power_kw=\"NaN\"");
        let (vehicle, warnings) =
            parse_vehicle_data(&xml, Path::new("utility_truck")).expect("valid required fields");

        assert_eq!(vehicle.engine.unwrap().power_kw, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("power_kw"));
    }

    #[test]
    fn rejects_wrong_root_and_missing_identity() {
        assert!(parse_vehicle_data("<cars />", Path::new("car")).is_err());
        assert!(parse_vehicle_data("<vehicle name=\"No ID\" />", Path::new("car")).is_err());
    }
}
