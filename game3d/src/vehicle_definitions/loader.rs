use super::model::*;
use bevy::prelude::Resource;
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

pub const MAX_VEHICLE_DATA_BYTES: u64 = 1024 * 1024;

/// A best-effort collection of valid vehicle definitions and loader warnings.
#[derive(Resource, Clone, Debug, Default, PartialEq)]
pub struct VehicleCatalog {
    pub vehicles: Vec<VehicleDefinition>,
    /// Parts are indexed by globally unique IDs so vehicles can share them.
    pub parts: BTreeMap<String, VehiclePartDefinition>,
    pub warnings: Vec<String>,
}

impl VehicleCatalog {
    /// Resolve a vehicle's installed part references without failing on missing IDs.
    pub fn resolve_installed_parts<'a>(
        &'a self,
        vehicle: &'a VehicleDefinition,
    ) -> InstalledPartResolution<'a> {
        let mut resolution = InstalledPartResolution {
            parts: Vec::new(),
            missing_part_ids: Vec::new(),
        };
        for reference in &vehicle.installed_parts {
            if let Some(part) = self.parts.get(&reference.part_id) {
                resolution.parts.push(part);
            } else {
                resolution.missing_part_ids.push(reference.part_id.clone());
            }
        }
        resolution
    }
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

/// Load built-in vehicle packages and recognized folder mods without starting gameplay.
pub fn discover_vehicle_catalog() -> VehicleCatalog {
    let data_root = find_vehicles3d_dir();
    match mtt_modding::mods_dir() {
        Ok(mods_root) => load_vehicle_catalog_with_mods(&data_root, &mods_root),
        Err(error) => {
            let mut catalog = load_vehicle_catalog(&data_root);
            catalog.warnings.push(format!(
                "Could not locate the user mods directory; mod vehicles were not scanned: {error}"
            ));
            catalog
        }
    }
}

/// Load vehicle folders and their globally addressable parts.
///
/// Other files and folders without that descriptor are ignored. Invalid vehicle
/// entries or parts produce warnings and do not prevent other definitions from loading.
pub fn load_vehicle_catalog(root: &Path) -> VehicleCatalog {
    load_vehicle_catalog_from_roots(&[root.to_path_buf()])
}

fn load_vehicle_catalog_with_mods(data_root: &Path, mods_root: &Path) -> VehicleCatalog {
    let (mods, mod_warnings) = mtt_modding::scan_mods(mods_root);
    let mut roots = vec![data_root.to_path_buf()];
    let mut warnings = mod_warnings
        .into_iter()
        .map(|warning| format!("Mod discovery: {warning}"))
        .collect::<Vec<_>>();

    for installed_mod in mods {
        if !installed_mod.enabled || installed_mod.source != mtt_modding::ModInstallSource::Folder {
            continue;
        }
        let vehicles_directory = installed_mod.location.join("vehicles");
        match fs::symlink_metadata(&vehicles_directory) {
            Ok(metadata) if metadata.file_type().is_dir() => roots.push(vehicles_directory),
            Ok(metadata) if metadata.file_type().is_symlink() => warnings.push(format!(
                "Mod '{}' vehicles folder is a symbolic link; skipped.",
                installed_mod.manifest.name
            )),
            Ok(_) => warnings.push(format!(
                "Mod '{}' vehicles path is not a directory; skipped.",
                installed_mod.manifest.name
            )),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => warnings.push(format!(
                "Could not inspect the vehicles folder for mod '{}': {error}",
                installed_mod.manifest.name
            )),
        }
    }

    let mut catalog = load_vehicle_catalog_from_roots(&roots);
    catalog.warnings.extend(warnings);
    catalog
}

fn load_vehicle_catalog_from_roots(roots: &[PathBuf]) -> VehicleCatalog {
    let mut catalog = VehicleCatalog::default();
    let mut loaded_ids = BTreeSet::new();
    for root in roots {
        let entries = match fs::read_dir(root) {
            Ok(entries) => entries,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Could not scan vehicle data directory '{}': {error}",
                    root.display()
                ));
                continue;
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
            let xml = match read_limited_xml(&data_file, &metadata) {
                Ok(xml) => xml,
                Err(error) => {
                    catalog.warnings.push(format!(
                        "Vehicle descriptor '{}' skipped: {error}",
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
                    let vehicle_id = vehicle.id.clone();
                    catalog.vehicles.push(vehicle);
                    load_vehicle_parts(&directory, &vehicle_id, &mut catalog);
                }
                Err(error) => catalog.warnings.push(format!(
                    "Vehicle package '{}' skipped: {error}",
                    directory.display()
                )),
            }
        }
    }

    catalog
        .vehicles
        .sort_by(|left, right| left.id.cmp(&right.id));
    append_missing_part_warnings(&mut catalog);
    catalog
}

fn read_limited_xml(path: &Path, metadata: &fs::Metadata) -> Result<String, String> {
    if metadata.len() > MAX_VEHICLE_DATA_BYTES {
        return Err(format!(
            "file exceeds the {} byte limit",
            MAX_VEHICLE_DATA_BYTES
        ));
    }
    let mut file = fs::File::open(path)
        .map_err(|error| error.to_string())?
        .take(MAX_VEHICLE_DATA_BYTES + 1);
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > MAX_VEHICLE_DATA_BYTES {
        return Err(format!(
            "file grew beyond the {} byte limit",
            MAX_VEHICLE_DATA_BYTES
        ));
    }
    String::from_utf8(bytes).map_err(|error| format!("file is not valid UTF-8: {error}"))
}

fn load_vehicle_parts(
    vehicle_directory: &Path,
    source_vehicle_id: &str,
    catalog: &mut VehicleCatalog,
) {
    let parts_directory = vehicle_directory.join("parts");
    match fs::symlink_metadata(&parts_directory) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(metadata) if metadata.file_type().is_symlink() => {
            catalog.warnings.push(format!(
                "Vehicle '{}' parts folder is a symbolic link; parts were not followed.",
                source_vehicle_id
            ));
            return;
        }
        Ok(_) => {
            catalog.warnings.push(format!(
                "Vehicle '{}' parts path is not a directory; parts were skipped.",
                source_vehicle_id
            ));
            return;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            catalog.warnings.push(format!(
                "Could not inspect parts folder for vehicle '{}': {error}",
                source_vehicle_id
            ));
            return;
        }
    };

    let entries = match fs::read_dir(&parts_directory) {
        Ok(entries) => entries,
        Err(error) => {
            catalog.warnings.push(format!(
                "Could not scan parts folder '{}': {error}",
                parts_directory.display()
            ));
            return;
        }
    };
    let mut part_files = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                let path = entry.path();
                if !path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("xml"))
                {
                    continue;
                }
                match entry.file_type() {
                    Ok(file_type) if file_type.is_file() => part_files.push(path),
                    Ok(file_type) if file_type.is_symlink() => catalog.warnings.push(format!(
                        "Part file '{}' is a symbolic link; skipped.",
                        path.display()
                    )),
                    Ok(_) => {}
                    Err(error) => catalog.warnings.push(format!(
                        "Could not inspect part file '{}': {error}",
                        path.display()
                    )),
                }
            }
            Err(error) => catalog.warnings.push(format!(
                "Could not read an entry in parts folder '{}': {error}",
                parts_directory.display()
            )),
        }
    }
    part_files.sort();

    for part_file in part_files {
        let metadata = match fs::symlink_metadata(&part_file) {
            Ok(metadata) if metadata.file_type().is_file() => metadata,
            Ok(_) => continue,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Could not inspect part file '{}': {error}",
                    part_file.display()
                ));
                continue;
            }
        };
        let xml = match read_limited_xml(&part_file, &metadata) {
            Ok(xml) => xml,
            Err(error) => {
                catalog.warnings.push(format!(
                    "Part file '{}' skipped: {error}",
                    part_file.display()
                ));
                continue;
            }
        };
        match parse_vehicle_part_data(&xml, source_vehicle_id, &part_file) {
            Ok((part, warnings)) => {
                catalog.warnings.extend(
                    warnings
                        .into_iter()
                        .map(|warning| format!("{}: {warning}", part_file.display())),
                );
                if catalog.parts.contains_key(&part.id) {
                    catalog.warnings.push(format!(
                        "Duplicate part id '{}' in '{}'; the first definition is kept.",
                        part.id,
                        part_file.display()
                    ));
                    continue;
                }
                catalog.parts.insert(part.id.clone(), part);
            }
            Err(error) => catalog.warnings.push(format!(
                "Part file '{}' skipped: {error}",
                part_file.display()
            )),
        }
    }
}

fn append_missing_part_warnings(catalog: &mut VehicleCatalog) {
    let mut missing = Vec::new();
    for vehicle in &catalog.vehicles {
        let resolution = catalog.resolve_installed_parts(vehicle);
        for part_id in resolution.missing_part_ids {
            missing.push(format!(
                "Vehicle '{}' references missing part id '{}'.",
                vehicle.id, part_id
            ));
        }
    }
    for part in catalog.parts.values() {
        for required_id in &part.required_parts {
            if !catalog.parts.contains_key(required_id) {
                missing.push(format!(
                    "Part '{}' from vehicle '{}' requires missing part id '{}'.",
                    part.id, part.source_vehicle_id, required_id
                ));
            }
        }
    }
    catalog.warnings.extend(missing);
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
        "economy",
        "fuel",
        "seats",
        "registration",
        "runtime",
        "installed_parts",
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
    let economy = child(root, "economy").map(|node| parse_economy(node, &mut warnings));
    let fuel_capacity_liters = child(root, "fuel").and_then(|node| {
        let capacity = float_attribute(node, "capacity_l", "fuel", &mut warnings)?;
        if (0.01..=1_000_000.0).contains(&capacity) {
            Some(capacity)
        } else {
            warnings.push(format!(
                "<fuel> has invalid capacity_l={capacity}; tank ignored"
            ));
            None
        }
    });
    let fuel_type = child(root, "fuel").and_then(|node| {
        let raw = node.attribute("type")?.trim();
        let fuel_type = raw.to_ascii_lowercase();
        if !fuel_type.is_empty()
            && fuel_type.len() <= 64
            && fuel_type.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_-".contains(&byte)
            })
        {
            Some(fuel_type)
        } else {
            warnings.push(format!("invalid fuel type '{raw}'; fuel type ignored"));
            None
        }
    });
    let fuel_usage_l_per_100km = child(root, "fuel").and_then(|node| {
        let usage = nonnegative_float_attribute(node, "usage_l_per_100km", "fuel", &mut warnings)?;
        if usage <= 1_000_000.0 {
            Some(usage)
        } else {
            warnings.push(format!(
                "<fuel> has invalid usage_l_per_100km={usage}; usage ignored"
            ));
            None
        }
    });
    let seats = child(root, "seats").map(|node| parse_seats(node, &mut warnings));
    let registration =
        child(root, "registration").map(|node| parse_registration(node, &mut warnings));
    let runtime = child(root, "runtime").map(|node| parse_runtime(node, &mut warnings));
    let installed_parts = child(root, "installed_parts")
        .map(|node| parse_installed_parts(node, &mut warnings))
        .unwrap_or_default();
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
            economy,
            fuel_capacity_liters,
            fuel_type,
            fuel_usage_l_per_100km,
            seats,
            registration,
            runtime,
            installed_parts,
            extensions,
            package,
        },
        warnings,
    ))
}

fn bounded_runtime_float(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    default: f32,
    min: f32,
    max: f32,
    warnings: &mut Vec<String>,
) -> f32 {
    let Some(raw) = node.attribute(name) else {
        return default;
    };
    match raw.trim().parse::<f32>() {
        Ok(value) if value.is_finite() && (min..=max).contains(&value) => value,
        _ => {
            warnings.push(format!(
                "<{section}> has invalid {name}='{raw}'; using {default}"
            ));
            default
        }
    }
}

fn runtime_float(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    default: f32,
    warnings: &mut Vec<String>,
) -> f32 {
    let Some(raw) = node.attribute(name) else {
        return default;
    };
    match raw.trim().parse::<f32>() {
        Ok(value) if value.is_finite() => value,
        _ => {
            warnings.push(format!(
                "<{section}> has invalid {name}='{raw}'; using {default}"
            ));
            default
        }
    }
}

fn parse_runtime(node: Node<'_, '_>, warnings: &mut Vec<String>) -> VehicleRuntimeDefinition {
    let mut runtime = VehicleRuntimeDefinition {
        vehicle_type: string_attribute(node, "type").unwrap_or_default(),
        ..VehicleRuntimeDefinition::default()
    };
    for section in node.children().filter(Node::is_element) {
        if !["model", "handling", "suspension", "chassis"].contains(&section.tag_name().name()) {
            warnings.push(format!(
                "unrecognized <{}> section in <runtime> was ignored",
                section.tag_name().name()
            ));
        }
    }
    if let Some(model) = child(node, "model") {
        runtime.model.asset = string_attribute(model, "asset").unwrap_or_default();
        runtime.model.wheelbase_m = bounded_runtime_float(
            model,
            "wheelbase_m",
            "runtime model",
            runtime.model.wheelbase_m,
            0.1,
            20.0,
            warnings,
        );
        runtime.model.track_m = bounded_runtime_float(
            model,
            "track_m",
            "runtime model",
            runtime.model.track_m,
            0.1,
            10.0,
            warnings,
        );
        runtime.model.wheel_radius_m = bounded_runtime_float(
            model,
            "wheel_radius_m",
            "runtime model",
            runtime.model.wheel_radius_m,
            0.05,
            3.0,
            warnings,
        );
        runtime.model.model_wheel_radius_m = bounded_runtime_float(
            model,
            "model_wheel_radius_m",
            "runtime model",
            runtime.model.model_wheel_radius_m,
            0.05,
            3.0,
            warnings,
        );
        runtime.model.wheel_center_y_m = runtime_float(
            model,
            "wheel_center_y_m",
            "runtime model",
            runtime.model.wheel_center_y_m,
            warnings,
        );
        runtime.model.front_axle_z_m = runtime_float(
            model,
            "front_axle_z_m",
            "runtime model",
            runtime.model.front_axle_z_m,
            warnings,
        );
        runtime.model.rear_axle_z_m = runtime_float(
            model,
            "rear_axle_z_m",
            "runtime model",
            runtime.model.rear_axle_z_m,
            warnings,
        );
        runtime.model.spawn_offset_x_m = runtime_float(
            model,
            "spawn_offset_x_m",
            "runtime model",
            runtime.model.spawn_offset_x_m,
            warnings,
        );
        runtime.model.rotation_y_degrees = runtime_float(
            model,
            "rotation_y_degrees",
            "runtime model",
            runtime.model.rotation_y_degrees,
            warnings,
        );
        if let Some(axis) = string_attribute(model, "wheel_spin_axis") {
            if ["x", "y", "z"].contains(&axis.as_str()) {
                runtime.model.wheel_spin_axis = axis;
            } else {
                warnings.push(format!(
                    "<runtime model> has invalid wheel_spin_axis='{axis}'; using y"
                ));
            }
        }
        if let Some(nodes) = child(model, "wheel_nodes") {
            for (index, key) in ["front_left", "front_right", "rear_left", "rear_right"]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = string_attribute(nodes, key) {
                    runtime.model.wheel_nodes[index] = value;
                }
            }
        }
        if let Some(nodes) = child(model, "rim_nodes") {
            for (index, key) in ["front_left", "front_right", "rear_left", "rear_right"]
                .into_iter()
                .enumerate()
            {
                runtime.model.rim_nodes[index] = string_attribute(nodes, key);
            }
        }
    }
    if let Some(handling) = child(node, "handling") {
        let fields = &mut runtime.handling;
        fields.acceleration_m_s2 = bounded_runtime_float(
            handling,
            "acceleration_m_s2",
            "handling",
            fields.acceleration_m_s2,
            0.1,
            50.0,
            warnings,
        );
        fields.braking_m_s2 = bounded_runtime_float(
            handling,
            "braking_m_s2",
            "handling",
            fields.braking_m_s2,
            0.1,
            80.0,
            warnings,
        );
        fields.reverse_speed_m_s = bounded_runtime_float(
            handling,
            "reverse_speed_m_s",
            "handling",
            fields.reverse_speed_m_s,
            0.1,
            40.0,
            warnings,
        );
        fields.top_speed_m_s = bounded_runtime_float(
            handling,
            "top_speed_m_s",
            "handling",
            fields.top_speed_m_s,
            0.1,
            100.0,
            warnings,
        );
        fields.steering_angle_degrees = bounded_runtime_float(
            handling,
            "steering_angle_degrees",
            "handling",
            fields.steering_angle_degrees,
            1.0,
            60.0,
            warnings,
        );
        fields.steering_rate_degrees_s = bounded_runtime_float(
            handling,
            "steering_rate_degrees_s",
            "handling",
            fields.steering_rate_degrees_s,
            1.0,
            720.0,
            warnings,
        );
        fields.steering_center_rate_degrees_s = bounded_runtime_float(
            handling,
            "steering_center_rate_degrees_s",
            "handling",
            fields.steering_center_rate_degrees_s,
            1.0,
            720.0,
            warnings,
        );
        fields.steering_center_speed_m_s = bounded_runtime_float(
            handling,
            "steering_center_speed_m_s",
            "handling",
            fields.steering_center_speed_m_s,
            0.1,
            100.0,
            warnings,
        );
        fields.tyre_grip = bounded_runtime_float(
            handling,
            "tyre_grip",
            "handling",
            fields.tyre_grip,
            0.1,
            5.0,
            warnings,
        );
        fields.wheel_spin_mass_fraction = bounded_runtime_float(
            handling,
            "wheel_spin_mass_fraction",
            "handling",
            fields.wheel_spin_mass_fraction,
            0.01,
            5.0,
            warnings,
        );
        fields.wheel_spin_decay_s = bounded_runtime_float(
            handling,
            "wheel_spin_decay_s",
            "handling",
            fields.wheel_spin_decay_s,
            0.1,
            60.0,
            warnings,
        );
    }
    if let Some(suspension) = child(node, "suspension") {
        let fields = &mut runtime.suspension;
        fields.rest_height_m = bounded_runtime_float(
            suspension,
            "rest_height_m",
            "suspension",
            fields.rest_height_m,
            0.1,
            5.0,
            warnings,
        );
        fields.travel_m = bounded_runtime_float(
            suspension,
            "travel_m",
            "suspension",
            fields.travel_m,
            0.05,
            2.0,
            warnings,
        );
        fields.spring_frequency_hz = bounded_runtime_float(
            suspension,
            "spring_frequency_hz",
            "suspension",
            fields.spring_frequency_hz,
            0.1,
            20.0,
            warnings,
        );
        fields.damping_ratio = bounded_runtime_float(
            suspension,
            "damping_ratio",
            "suspension",
            fields.damping_ratio,
            0.01,
            5.0,
            warnings,
        );
    }
    if let Some(chassis) = child(node, "chassis") {
        let fields = &mut runtime.chassis;
        if chassis.attribute("mass_kg").is_some() {
            fields.mass_kg = Some(bounded_runtime_float(
                chassis, "mass_kg", "chassis", 1200.0, 1.0, 100000.0, warnings,
            ));
        }
        fields.collider_width_m = bounded_runtime_float(
            chassis,
            "collider_width_m",
            "chassis",
            fields.collider_width_m,
            0.1,
            20.0,
            warnings,
        );
        fields.collider_height_m = bounded_runtime_float(
            chassis,
            "collider_height_m",
            "chassis",
            fields.collider_height_m,
            0.1,
            20.0,
            warnings,
        );
        fields.collider_length_m = bounded_runtime_float(
            chassis,
            "collider_length_m",
            "chassis",
            fields.collider_length_m,
            0.1,
            50.0,
            warnings,
        );
        fields.angular_damping = bounded_runtime_float(
            chassis,
            "angular_damping",
            "chassis",
            fields.angular_damping,
            0.0,
            20.0,
            warnings,
        );
        fields.linear_damping = bounded_runtime_float(
            chassis,
            "linear_damping",
            "chassis",
            fields.linear_damping,
            0.0,
            20.0,
            warnings,
        );
    }
    runtime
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

fn nonnegative_f64_attribute(
    node: Node<'_, '_>,
    name: &str,
    section: &str,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    let raw = node.attribute(name)?;
    match raw.trim().parse::<f64>() {
        Ok(value) if value.is_finite() && value >= 0.0 => Some(value),
        _ => {
            warnings.push(format!(
                "<{section}> has invalid nonnegative {name}='{raw}'"
            ));
            None
        }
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

fn parse_economy(node: Node<'_, '_>, warnings: &mut Vec<String>) -> VehicleEconomy {
    VehicleEconomy {
        price_credits: nonnegative_f64_attribute(node, "price", "economy", warnings),
    }
}

fn parse_installed_parts(
    node: Node<'_, '_>,
    warnings: &mut Vec<String>,
) -> Vec<InstalledPartReference> {
    let mut parts = Vec::new();
    for part in node
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("part"))
    {
        let part_id = match required_attribute(part, "id") {
            Ok(id) => id,
            Err(_) => {
                warnings.push("<installed_parts> contains a <part> without an id; ignored".into());
                continue;
            }
        };
        let quantity = match part.attribute("quantity") {
            Some(raw) => match raw.trim().parse::<u16>() {
                Ok(quantity) if quantity > 0 => quantity,
                _ => {
                    warnings.push(format!(
                        "<part id='{part_id}'> has invalid quantity='{raw}'; using 1"
                    ));
                    1
                }
            },
            None => 1,
        };
        parts.push(InstalledPartReference {
            part_id,
            slot: string_attribute(part, "slot"),
            quantity,
        });
    }
    parts
}

fn parse_engine_specs(node: Node<'_, '_>, warnings: &mut Vec<String>) -> EnginePartSpecifications {
    EnginePartSpecifications {
        layout: string_attribute(node, "layout"),
        fuel_type: string_attribute(node, "fuel_type"),
        aspiration: string_attribute(node, "aspiration"),
        displacement_cc: unsigned_attribute(node, "displacement_cc", "engine_specs", warnings),
        cylinders: small_unsigned_attribute(node, "cylinders", "engine_specs", warnings),
        bore_mm: nonnegative_float_attribute(node, "bore_mm", "engine_specs", warnings),
        stroke_mm: nonnegative_float_attribute(node, "stroke_mm", "engine_specs", warnings),
        compression_ratio: nonnegative_float_attribute(
            node,
            "compression_ratio",
            "engine_specs",
            warnings,
        ),
        valves: small_unsigned_attribute(node, "valves", "engine_specs", warnings),
        redline_rpm: unsigned_attribute(node, "redline_rpm", "engine_specs", warnings),
    }
}

/// Parse one part; its owner is only metadata, so any vehicle can reference it.
pub fn parse_vehicle_part_data(
    xml: &str,
    source_vehicle_id: &str,
    data_file: &Path,
) -> Result<(VehiclePartDefinition, Vec<String>), String> {
    let document =
        roxmltree::Document::parse(xml).map_err(|error| format!("invalid part XML: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name("part") {
        return Err(format!(
            "root is <{}>, expected <part>",
            root.tag_name().name()
        ));
    }

    let id = required_attribute(root, "id")?;
    let part_type = required_attribute(root, "type")?;
    let name = required_attribute(root, "name")?;
    let mut warnings = Vec::new();
    let schema_version = match root.attribute("schema_version") {
        Some(raw) => match raw.trim().parse::<u32>() {
            Ok(version) if version > 0 => version,
            _ => {
                warnings.push(format!("invalid schema_version '{raw}'; using version 1"));
                1
            }
        },
        None => 1,
    };
    if schema_version > 1 {
        warnings.push(format!(
            "schema_version {schema_version} is newer than the loader; known fields will still be read"
        ));
    }

    let supported_sections = ["description", "engine_specs", "properties", "requires"];
    for child in root.children().filter(Node::is_element) {
        let section = child.tag_name().name();
        if !supported_sections.contains(&section) {
            warnings.push(format!("unrecognized <{section}> section was ignored"));
        }
    }

    let engine_specs =
        child(root, "engine_specs").map(|node| parse_engine_specs(node, &mut warnings));
    if part_type.eq_ignore_ascii_case("engine") && engine_specs.is_none() {
        warnings.push("engine part has no <engine_specs> section".to_string());
    }
    let description = child(root, "description")
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);

    Ok((
        VehiclePartDefinition {
            schema_version,
            id,
            part_type,
            name,
            description,
            source_vehicle_id: source_vehicle_id.to_string(),
            engine_specs,
            properties: child(root, "properties")
                .map(|node| parse_part_properties(node, &mut warnings))
                .unwrap_or_default(),
            required_parts: child(root, "requires")
                .map(|node| parse_required_parts(node, &mut warnings))
                .unwrap_or_default(),
            data_file: data_file.to_path_buf(),
        },
        warnings,
    ))
}

fn parse_part_properties(
    node: Node<'_, '_>,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, String> {
    let mut properties = BTreeMap::new();
    for property in node
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("property"))
    {
        let Some(name) = string_attribute(property, "name") else {
            warnings.push("<properties> contains a <property> without a name; ignored".into());
            continue;
        };
        let value = property
            .attribute("value")
            .or_else(|| property.text())
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if properties.insert(name.clone(), value).is_some() {
            warnings.push(format!("<properties> repeats '{name}'; later value used"));
        }
    }
    properties
}

fn parse_required_parts(node: Node<'_, '_>, warnings: &mut Vec<String>) -> Vec<String> {
    let mut required = Vec::new();
    for part in node
        .children()
        .filter(|child| child.is_element() && child.has_tag_name("part"))
    {
        match required_attribute(part, "id") {
            Ok(id) => required.push(id),
            Err(_) => warnings.push("<requires> contains a <part> without an id; ignored".into()),
        }
    }
    required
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
                <economy price="27500.5" />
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
        assert_eq!(
            vehicle.economy.as_ref().unwrap().price_credits,
            Some(27500.5)
        );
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
    fn fuel_capacity_is_optional_and_invalid_values_warn_without_dropping_the_vehicle() {
        let base = sample_vehicle("tank_test");
        let parse = |fuel: &str| {
            parse_vehicle_data(
                &base.replace("</vehicle>", &format!("{fuel}</vehicle>")),
                Path::new("tank_test"),
            )
            .unwrap()
        };
        let (vehicle, warnings) = parse(r#"<fuel capacity_l="87" />"#);
        assert_eq!(vehicle.fuel_capacity_liters, Some(87.0));
        assert_eq!(vehicle.fuel_type, None);
        assert!(warnings.is_empty());
        let (vehicle, warnings) = parse(r#"<fuel capacity_l="87" type="Diesel" />"#);
        assert_eq!(vehicle.fuel_capacity_liters, Some(87.0));
        assert_eq!(vehicle.fuel_type.as_deref(), Some("diesel"));
        assert!(warnings.is_empty());
        for capacity in ["0", "-1", "NaN", "1000001"] {
            let (vehicle, warnings) = parse(&format!(r#"<fuel capacity_l="{capacity}" />"#));
            assert_eq!(vehicle.fuel_capacity_liters, None);
            assert!(!warnings.is_empty());
        }
        assert_eq!(parse("").0.fuel_capacity_liters, None);
    }

    #[test]
    fn fuel_usage_accepts_nonnegative_rates_and_ignores_invalid_values() {
        let base = sample_vehicle("fuel_usage_test");
        let parse = |usage: &str| {
            parse_vehicle_data(
                &base.replace(
                    "</vehicle>",
                    &format!(r#"<fuel usage_l_per_100km="{usage}" /></vehicle>"#),
                ),
                Path::new("fuel_usage_test"),
            )
            .unwrap()
        };

        let (vehicle, warnings) = parse("12.8");
        assert_eq!(vehicle.fuel_usage_l_per_100km, Some(12.8));
        assert!(warnings.is_empty());

        for usage in ["-1", "NaN", "1000001"] {
            let (vehicle, warnings) = parse(usage);
            assert_eq!(vehicle.fuel_usage_l_per_100km, None);
            assert!(!warnings.is_empty());
        }
    }

    #[test]
    fn parses_runtime_tuning_and_keeps_vehicle_when_an_optional_value_is_invalid() {
        let xml = sample_vehicle("runtime_truck").replace(
            "</vehicle>",
            r#"<runtime type="wheeled">
                <model asset="3D/vehicles/test.glb" wheelbase_m="3.2" track_m="1.7"
                    wheel_radius_m="0.4" wheel_spin_axis="x">
                    <wheel_nodes front_left="tfl" front_right="tfr"
                        rear_left="trl" rear_right="trr" />
                </model>
                <handling acceleration_m_s2="8.5" tyre_grip="NaN" />
                <suspension rest_height_m="1.1" travel_m="0.45"
                    spring_frequency_hz="3.5" damping_ratio="0.9" />
                <chassis collider_width_m="1.9" collider_height_m="0.7"
                    collider_length_m="4.2" />
            </runtime></vehicle>"#,
        );

        let (vehicle, warnings) =
            parse_vehicle_data(&xml, Path::new("runtime_truck")).expect("valid vehicle");
        let runtime = vehicle.runtime.expect("runtime definition");

        assert_eq!(runtime.vehicle_type, "wheeled");
        assert_eq!(runtime.model.asset, "3D/vehicles/test.glb");
        assert_eq!(runtime.model.wheelbase_m, 3.2);
        assert_eq!(runtime.model.wheel_nodes[0], "tfl");
        assert_eq!(runtime.model.wheel_spin_axis, "x");
        assert_eq!(runtime.handling.acceleration_m_s2, 8.5);
        assert_eq!(runtime.handling.tyre_grip, 1.2);
        assert_eq!(runtime.suspension.rest_height_m, 1.1);
        assert_eq!(runtime.suspension.travel_m, 0.45);
        assert_eq!(runtime.chassis.collider_length_m, 4.2);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("tyre_grip"));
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
        let police_vehicle = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "ford_f150_police")
            .expect("shipped police F-150");

        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        assert_eq!(
            police_vehicle.runtime.as_ref().unwrap().model.asset,
            "3D/vehicles/mtt_thunclejr_ford_f150_police_variant.glb"
        );
        assert_eq!(
            vehicle.economy.as_ref().unwrap().price_credits,
            Some(32000.0)
        );
        let engine = catalog
            .parts
            .get("mtt.utility_pickup.engine.diesel_i6")
            .expect("pickup engine part");
        assert_eq!(
            engine.engine_specs.as_ref().unwrap().displacement_cc,
            Some(3000)
        );
        assert_eq!(vehicle.seats.as_ref().unwrap().capacity, Some(5));
        assert_eq!(vehicle.installed_parts[1].quantity, 4);

        let suv = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "utility_suv")
            .expect("shared-engine SUV");
        let resolved_suv_parts = catalog.resolve_installed_parts(suv);
        assert_eq!(resolved_suv_parts.parts.len(), 1);
        assert_eq!(
            resolved_suv_parts.parts[0].source_vehicle_id,
            "utility_pickup"
        );
        assert!(!suv.package.root.join("parts").exists());
    }

    #[test]
    fn loads_built_in_and_recognized_folder_mod_vehicles_with_builtin_precedence() {
        let data_root = TempDirectory::new();
        let mods_root = TempDirectory::new();
        let built_in = data_root.0.join("built_in");
        fs::create_dir(&built_in).expect("built-in vehicle package");
        fs::write(
            built_in.join("vehicledata.xml"),
            sample_vehicle("shared_vehicle").replace("Test Truck", "Built-in Vehicle"),
        )
        .expect("built-in vehicle descriptor");

        let mod_root = mods_root.0.join("sample_mod");
        let mod_vehicles = mod_root.join("vehicles");
        let mod_package = mod_vehicles.join("mod_vehicle");
        fs::create_dir_all(&mod_package).expect("mod vehicle package");
        fs::write(
            mod_root.join("moddata.xml"),
            "<moddata><id>sample_mod</id><name>Sample Mod</name></moddata>",
        )
        .expect("valid mod manifest");
        fs::write(
            mod_package.join("vehicledata.xml"),
            sample_vehicle("mod_vehicle"),
        )
        .expect("mod vehicle descriptor");
        let duplicate = mod_vehicles.join("duplicate");
        fs::create_dir(&duplicate).expect("duplicate vehicle package");
        fs::write(
            duplicate.join("vehicledata.xml"),
            sample_vehicle("shared_vehicle").replace("Test Truck", "Mod Override"),
        )
        .expect("duplicate mod descriptor");

        let unrecognized_mod = mods_root.0.join("unrecognized_mod");
        let unrecognized_vehicle = unrecognized_mod.join("vehicles").join("ignored_vehicle");
        fs::create_dir_all(&unrecognized_vehicle).expect("unrecognized mod vehicle package");
        fs::write(
            unrecognized_vehicle.join("vehicledata.xml"),
            sample_vehicle("ignored_vehicle"),
        )
        .expect("unrecognized vehicle descriptor");

        let catalog = load_vehicle_catalog_with_mods(&data_root.0, &mods_root.0);

        assert_eq!(
            catalog
                .vehicles
                .iter()
                .map(|vehicle| vehicle.id.as_str())
                .collect::<Vec<_>>(),
            vec!["mod_vehicle", "shared_vehicle"]
        );
        let built_in_vehicle = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "shared_vehicle")
            .expect("built-in vehicle retained");
        assert_eq!(built_in_vehicle.name, "Built-in Vehicle");
        assert!(catalog
            .warnings
            .iter()
            .any(|warning| { warning.contains("Duplicate vehicle id 'shared_vehicle'") }));
        assert!(!catalog
            .vehicles
            .iter()
            .any(|vehicle| vehicle.id == "ignored_vehicle"));

        let (installed_mods, warnings) = mtt_modding::scan_mods(&mods_root.0);
        assert!(warnings.is_empty(), "{warnings:?}");
        mtt_modding::set_mod_enabled(&mods_root.0, &installed_mods[0], false)
            .expect("disable sample mod");
        let catalog = load_vehicle_catalog_with_mods(&data_root.0, &mods_root.0);
        assert_eq!(
            catalog
                .vehicles
                .iter()
                .map(|vehicle| vehicle.id.as_str())
                .collect::<Vec<_>>(),
            vec!["shared_vehicle"]
        );
    }

    #[test]
    fn invalid_optional_values_warn_but_keep_the_vehicle() {
        let xml = sample_vehicle("utility_truck").replace("price=\"27500.5\"", "price=\"NaN\"");
        let (vehicle, warnings) =
            parse_vehicle_data(&xml, Path::new("utility_truck")).expect("valid required fields");

        assert_eq!(vehicle.economy.unwrap().price_credits, None);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("price"));
    }

    #[test]
    fn parses_engine_geometry_and_arbitrary_part_types() {
        let engine_xml = r#"<part schema_version="1" id="shared.diesel_i6"
                type="engine" name="Shared Diesel Inline Six">
            <engine_specs layout="inline_six" fuel_type="diesel" aspiration="turbocharged"
                displacement_cc="3000" cylinders="6" bore_mm="95.0" stroke_mm="105.0"
                compression_ratio="17.5" valves="24" redline_rpm="4200" />
            <properties><property name="cooling" value="liquid" /></properties>
            <requires><part id="shared.engine_mount" /></requires>
        </part>"#;
        let (engine, engine_warnings) =
            parse_vehicle_part_data(engine_xml, "utility_pickup", Path::new("parts/engine.xml"))
                .expect("valid engine part");

        assert!(engine_warnings.is_empty());
        assert_eq!(engine.part_type, "engine");
        assert_eq!(engine.source_vehicle_id, "utility_pickup");
        let specs = engine.engine_specs.as_ref().unwrap();
        assert_eq!(specs.displacement_cc, Some(3000));
        assert_eq!(specs.cylinders, Some(6));
        assert_eq!(specs.bore_mm, Some(95.0));
        assert_eq!(specs.stroke_mm, Some(105.0));
        assert_eq!(specs.compression_ratio, Some(17.5));
        assert_eq!(specs.valves, Some(24));
        assert_eq!(specs.redline_rpm, Some(4200));
        assert_eq!(
            engine.required_parts,
            vec!["shared.engine_mount".to_string()]
        );
        assert_eq!(
            engine.properties.get("cooling").map(String::as_str),
            Some("liquid")
        );

        let tire_xml = r#"<part id="shared.all_terrain_tire" type="tire" name="All-terrain Tire">
            <properties><property name="diameter_in" value="32" /></properties>
        </part>"#;
        let (tire, warnings) =
            parse_vehicle_part_data(tire_xml, "utility_pickup", Path::new("parts/tire.xml"))
                .expect("valid arbitrary part type");
        assert!(warnings.is_empty());
        assert_eq!(tire.part_type, "tire");
        assert!(tire.engine_specs.is_none());
        assert_eq!(
            tire.properties.get("diameter_in").map(String::as_str),
            Some("32")
        );
    }

    #[test]
    fn resolves_parts_across_vehicle_packages_and_warns_on_missing_dependencies() {
        let root = TempDirectory::new();
        let owner = root.0.join("engine_owner");
        let consumer = root.0.join("parts_consumer");
        fs::create_dir_all(owner.join("parts")).expect("owner parts folder");
        fs::create_dir(&consumer).expect("consumer vehicle package");
        fs::write(
            owner.join("vehicledata.xml"),
            sample_vehicle("engine_owner"),
        )
        .expect("owner vehicle descriptor");
        fs::write(
            owner.join("parts").join("diesel_i6.xml"),
            r#"<part id="shared.diesel_i6" type="engine" name="Shared Diesel I6">
                <engine_specs displacement_cc="3000" cylinders="6" />
                <requires><part id="missing.engine_mount" /></requires>
            </part>"#,
        )
        .expect("shared engine part");
        let consumer_xml = sample_vehicle("parts_consumer").replace(
            "</vehicle>",
            r#"<installed_parts>
                <part id="shared.diesel_i6" slot="engine" />
                <part id="missing.part" slot="tire" quantity="4" />
            </installed_parts></vehicle>"#,
        );
        fs::write(consumer.join("vehicledata.xml"), consumer_xml)
            .expect("consumer vehicle descriptor");

        let catalog = load_vehicle_catalog(&root.0);
        let consumer_vehicle = catalog
            .vehicles
            .iter()
            .find(|vehicle| vehicle.id == "parts_consumer")
            .expect("consumer vehicle");
        let resolution = catalog.resolve_installed_parts(consumer_vehicle);

        assert!(!consumer.join("parts").exists());
        assert_eq!(resolution.parts.len(), 1);
        assert_eq!(resolution.parts[0].source_vehicle_id, "engine_owner");
        assert_eq!(
            resolution.missing_part_ids,
            vec!["missing.part".to_string()]
        );
        assert_eq!(consumer_vehicle.installed_parts[1].quantity, 4);
        assert!(catalog.warnings.iter().any(|warning| {
            warning.contains("Vehicle 'parts_consumer' references missing part id 'missing.part'")
        }));
        assert!(catalog.warnings.iter().any(|warning| {
            warning.contains("requires missing part id 'missing.engine_mount'")
        }));
    }

    #[test]
    fn duplicate_global_part_ids_keep_the_first_sorted_definition() {
        let root = TempDirectory::new();
        for (vehicle_id, folder_name, part_name) in [
            ("first_owner", "a_first", "First Definition"),
            ("second_owner", "b_second", "Second Definition"),
        ] {
            let package = root.0.join(folder_name);
            fs::create_dir_all(package.join("parts")).expect("parts folder");
            fs::write(package.join("vehicledata.xml"), sample_vehicle(vehicle_id))
                .expect("vehicle descriptor");
            fs::write(
                package.join("parts").join("part.xml"),
                format!(r#"<part id="shared.accessory" type="accessory" name="{part_name}" />"#),
            )
            .expect("part definition");
        }

        let catalog = load_vehicle_catalog(&root.0);

        let part = catalog.parts.get("shared.accessory").expect("shared part");
        assert_eq!(part.source_vehicle_id, "first_owner");
        assert_eq!(part.name, "First Definition");
        assert!(catalog
            .warnings
            .iter()
            .any(|warning| { warning.contains("Duplicate part id 'shared.accessory'") }));
    }

    #[test]
    fn rejects_wrong_root_and_missing_identity() {
        assert!(parse_vehicle_data("<cars />", Path::new("car")).is_err());
        assert!(parse_vehicle_data("<vehicle name=\"No ID\" />", Path::new("car")).is_err());
    }
}
