//! Discovery and metadata conversion for Farming Simulator mod packages.
//!
//! Converted manifests are cached separately from native mods. Discovery does
//! not extract packages or load or run any of the files it finds.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::{user_data_dir, ModInstallSource, MAX_MANIFEST_BYTES};

const MANIFEST: &str = "modDesc.xml";

#[derive(Clone, Debug)]
pub struct FarmingSimulatorMod {
    pub id: String,
    pub title: String,
    pub author: String,
    pub version: String,
    pub description: String,
    pub descriptor_version: Option<String>,
    pub store_items: Vec<String>,
    pub has_vehicle: bool,
    pub has_scripts: bool,
    pub location: PathBuf,
    pub source: ModInstallSource,
}

/// Resolve the separate per-user Farming Simulator mods directory.
pub fn fs_mods_dir() -> io::Result<PathBuf> {
    Ok(user_data_dir()?.join("fs_mods"))
}

/// Resolve the directory that stores generated MTT manifests and future
/// converted files beside the source Farming Simulator packages.
pub fn fs_moddata_dir() -> io::Result<PathBuf> {
    Ok(user_data_dir()?.join("fs_moddata"))
}

/// Inspect direct child folders and ZIPs, refresh converted metadata when its
/// source descriptor changes, and return an independent inventory and warnings.
/// Neither archives nor scripts are extracted or executed.
pub fn scan_fs_mods(directory: &Path) -> (Vec<FarmingSimulatorMod>, Vec<String>) {
    let mut mods = Vec::new();
    let mut warnings = Vec::new();
    if let Err(error) = fs::create_dir_all(directory) {
        warnings.push(format!(
            "cannot create FS mods directory '{}': {error}",
            directory.display()
        ));
        return (mods, warnings);
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!(
                "cannot list FS mods directory '{}': {error}",
                directory.display()
            ));
            return (mods, warnings);
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!("cannot read an FS mods directory entry: {error}"));
                continue;
            }
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let result = if path.is_dir() {
            scan_folder(&path, &name)
        } else if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            let id = path.file_stem().unwrap_or_default().to_string_lossy();
            scan_zip(&path, &id)
        } else {
            continue;
        };
        match result {
            Ok((entry, entry_warnings, source_manifest)) => {
                warnings.extend(entry_warnings.into_iter().map(|w| format!("'{name}': {w}")));
                let cache_root = directory.parent().unwrap_or(directory).join("fs_moddata");
                if let Err(error) = ensure_converted_moddata(&entry, &source_manifest, &cache_root)
                {
                    warnings.push(format!(
                        "'{name}': could not update converted metadata: {error}"
                    ));
                }
                mods.push(entry);
            }
            Err(error) => warnings.push(format!("'{name}': {error}, skipped")),
        }
    }
    mods.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    (mods, warnings)
}

type ScanResult = Result<(FarmingSimulatorMod, Vec<String>, Vec<u8>), String>;

fn scan_folder(path: &Path, id: &str) -> ScanResult {
    let mut manifests = Vec::new();
    for entry in fs::read_dir(path).map_err(|e| format!("cannot list folder: {e}"))? {
        let entry = entry.map_err(|e| format!("cannot read folder entry: {e}"))?;
        if entry
            .file_name()
            .to_string_lossy()
            .eq_ignore_ascii_case(MANIFEST)
        {
            manifests.push(entry.path());
        }
    }
    let manifest = match manifests.as_slice() {
        [] => return Err(format!("{MANIFEST} not found")),
        [manifest] => manifest,
        _ => return Err(format!("multiple {MANIFEST} files found")),
    };
    let root = path
        .canonicalize()
        .map_err(|e| format!("cannot resolve folder: {e}"))?;
    let read = |name: &str| -> Result<Vec<u8>, String> {
        let relative = safe_relative_path(name)?;
        let file_path = root.join(relative);
        let resolved = file_path
            .canonicalize()
            .map_err(|e| format!("cannot read '{name}': {e}"))?;
        if !resolved.starts_with(&root) {
            return Err(format!("'{name}' points outside the mod folder"));
        }
        let file = fs::File::open(resolved).map_err(|e| format!("cannot read '{name}': {e}"))?;
        read_limited(file, name)
    };
    let manifest_name = manifest.file_name().unwrap_or_default().to_string_lossy();
    let bytes = read(&manifest_name)?;
    let (entry, warnings) = parse_mod(&bytes, id, path, ModInstallSource::Folder, read)?;
    Ok((entry, warnings, bytes))
}

fn scan_zip(path: &Path, id: &str) -> ScanResult {
    let file = fs::File::open(path).map_err(|e| format!("cannot open ZIP: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("invalid ZIP archive: {e}"))?;
    let mut candidates = Vec::new();
    let mut entries = HashMap::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|e| format!("cannot inspect ZIP entry: {e}"))?;
        let name = entry.name().replace('\\', "/");
        if !entry.is_dir() {
            entries
                .entry(name.clone())
                .and_modify(|previous| *previous = None)
                .or_insert(Some(index));
        }
        if !entry.is_dir()
            && name
                .rsplit('/')
                .next()
                .is_some_and(|part| part.eq_ignore_ascii_case(MANIFEST))
        {
            candidates.push(name);
        }
    }
    let roots: Vec<_> = candidates
        .iter()
        .filter(|name| !name.contains('/'))
        .collect();
    let manifest = match (roots.as_slice(), candidates.as_slice()) {
        ([root], _) => (*root).clone(),
        ([], []) => return Err(format!("{MANIFEST} not found in ZIP")),
        ([], [only]) => only.clone(),
        _ => return Err(format!("multiple {MANIFEST} files found in ZIP")),
    };
    safe_relative_path(&manifest)?;
    let prefix = manifest.rsplit_once('/').map_or("", |(prefix, _)| prefix);
    let mut read = |name: &str| -> Result<Vec<u8>, String> {
        let name = safe_relative_path(name)?;
        let archive_name = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let index = entries
            .get(&archive_name)
            .ok_or_else(|| format!("cannot find '{name}' in ZIP"))?
            .ok_or_else(|| format!("multiple '{name}' entries found in ZIP"))?;
        let entry = archive
            .by_index(index)
            .map_err(|e| format!("cannot read '{name}' from ZIP: {e}"))?;
        read_limited(entry, &name)
    };
    // The manifest name is relative to the selected package root.
    let manifest_name = manifest.rsplit('/').next().unwrap_or(MANIFEST);
    let bytes = read(manifest_name)?;
    let (entry, warnings) = parse_mod(&bytes, id, path, ModInstallSource::Zip, read)?;
    Ok((entry, warnings, bytes))
}

fn safe_relative_path(name: &str) -> Result<String, String> {
    let normal = name.replace('\\', "/");
    if normal.is_empty()
        || normal.starts_with('/')
        || normal
            .split('/')
            .any(|part| part == ".." || part.contains(':'))
    {
        return Err(format!("unsafe mod path '{name}'"));
    }
    let path = normal
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/");
    if path.is_empty() {
        return Err(format!("unsafe mod path '{name}'"));
    }
    Ok(path)
}

fn read_limited(reader: impl Read, name: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read '{name}': {e}"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("'{name}' exceeds the 1 MiB size limit"));
    }
    Ok(bytes)
}

/// Keep generated manifests only while both the source bytes and generated
/// output match this conversion; the source snapshot is the cache validator.
fn ensure_converted_moddata(
    fs_mod: &FarmingSimulatorMod,
    source_manifest: &[u8],
    cache_root: &Path,
) -> Result<PathBuf, String> {
    let cache_name = cache_component(&fs_mod.id);
    let cache_dir = cache_root.join(cache_name);
    fs::create_dir_all(&cache_dir)
        .map_err(|error| format!("cannot create '{}': {error}", cache_dir.display()))?;
    let manifest_path = cache_dir.join("moddata.xml");
    let source_path = cache_dir.join("source_modDesc.xml");
    let converted = convert_manifest(fs_mod);
    if converted.len() as u64 > MAX_MANIFEST_BYTES {
        return Err("converted moddata.xml exceeds the 1 MiB size limit".to_string());
    }
    let source_matches = match read_cached_file(&source_path) {
        Ok(Some(existing)) => existing == source_manifest,
        Ok(None) => false,
        Err(error) => {
            return Err(format!("cannot read '{}': {error}", source_path.display()));
        }
    };
    let output_matches = match read_cached_file(&manifest_path) {
        Ok(Some(existing)) => existing == converted.as_bytes(),
        Ok(None) => false,
        Err(error) => {
            return Err(format!(
                "cannot read '{}': {error}",
                manifest_path.display()
            ));
        }
    };
    if source_matches && output_matches {
        return Ok(manifest_path);
    }

    fs::write(&manifest_path, converted)
        .map_err(|error| format!("cannot write '{}': {error}", manifest_path.display()))?;
    fs::write(&source_path, source_manifest)
        .map_err(|error| format!("cannot write '{}': {error}", source_path.display()))?;
    Ok(manifest_path)
}

fn read_cached_file(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

fn cache_component(id: &str) -> String {
    let mut component: String = id
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
                character
            } else {
                '_'
            }
        })
        .collect();
    while component.ends_with('.') || component.ends_with(' ') {
        component.pop();
    }
    if component.is_empty() || component == "." || component == ".." {
        component = "mod".to_string();
    }
    if component != id || component.len() > 120 {
        component.truncate(100);
        component.push('-');
        component.push_str(&format!("{:016x}", stable_name_hash(id.as_bytes())));
    }
    let dos_base = component.split('.').next().unwrap_or_default();
    if ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|reserved| dos_base.eq_ignore_ascii_case(reserved))
        || (dos_base.len() == 4
            && (dos_base[..3].eq_ignore_ascii_case("COM")
                || dos_base[..3].eq_ignore_ascii_case("LPT"))
            && matches!(dos_base.as_bytes()[3], b'1'..=b'9'))
    {
        component.insert(0, '_');
    }
    component
}

fn stable_name_hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    })
}

fn convert_manifest(fs_mod: &FarmingSimulatorMod) -> String {
    let mtt_id = format!("fs_{}", cache_component(&fs_mod.id));
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<moddata id=\"{}\" name=\"{}\" version=\"{}\" author=\"{}\" description=\"{}\" source=\"farming_simulator\" source_id=\"{}\"{} />\n",
        xml_attribute(&mtt_id),
        xml_attribute(&fs_mod.title),
        xml_attribute(&fs_mod.version),
        xml_attribute(&fs_mod.author),
        xml_attribute(&fs_mod.description),
        xml_attribute(&fs_mod.id),
        fs_mod
            .descriptor_version
            .as_deref()
            .map(|version| format!(" source_desc_version=\"{}\"", xml_attribute(version)))
            .unwrap_or_default(),
    )
}

fn xml_attribute(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        escaped.push_str(match character {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&apos;",
            '\n' => "&#10;",
            '\r' => "&#13;",
            '\t' => "&#9;",
            _ => {
                escaped.push(character);
                continue;
            }
        });
    }
    escaped
}

fn parse_mod(
    bytes: &[u8],
    id: &str,
    path: &Path,
    source: ModInstallSource,
    mut read: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(FarmingSimulatorMod, Vec<String>), String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{MANIFEST} is not UTF-8: {e}"))?;
    let doc =
        roxmltree::Document::parse(text).map_err(|e| format!("invalid {MANIFEST} XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "modDesc" {
        return Err(format!("invalid {MANIFEST} root element"));
    }
    let child = |name: &str| root.children().find(|node| node.has_tag_name(name));
    let text_field = |name: &str| {
        child(name)
            .and_then(|node| node.text())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_default()
            .to_string()
    };
    let localized = |name: &str| {
        child(name)
            .and_then(|node| {
                let value = |child: roxmltree::Node<'_, '_>| {
                    child
                        .text()
                        .map(str::trim)
                        .filter(|text| !text.is_empty())
                        .map(str::to_string)
                };
                node.children()
                    .find(|child| child.has_tag_name("en"))
                    .and_then(value)
                    .or_else(|| {
                        node.children()
                            .filter(|child| child.is_element())
                            .find_map(value)
                    })
                    .or_else(|| value(node))
            })
            .unwrap_or_default()
    };
    let store_items: Vec<_> = child("storeItems")
        .into_iter()
        .flat_map(|node| {
            node.children()
                .filter(|child| child.has_tag_name("storeItem"))
        })
        .filter_map(|node| node.attribute("xmlFilename"))
        .filter(|name| !name.trim().is_empty())
        .map(str::to_string)
        .collect();
    let custom_script = |node: roxmltree::Node<'_, '_>| {
        node.attribute("filename").is_some_and(|name| {
            !name.starts_with('$') && name.to_ascii_lowercase().ends_with(".lua")
        })
    };
    let has_scripts = ["extraSourceFiles", "specializations", "vehicleTypes"]
        .iter()
        .filter_map(|name| child(name))
        .any(|group| {
            group
                .children()
                .filter(|node| node.is_element())
                .any(custom_script)
        });

    let mut warnings = Vec::new();
    let mut has_vehicle = false;
    for name in &store_items {
        let result = read(name).and_then(|bytes| {
            let text =
                std::str::from_utf8(&bytes).map_err(|e| format!("'{name}' is not UTF-8: {e}"))?;
            let doc = roxmltree::Document::parse(text)
                .map_err(|e| format!("invalid '{name}' XML: {e}"))?;
            Ok(doc.root_element().has_tag_name("vehicle"))
        });
        match result {
            Ok(is_vehicle) => has_vehicle |= is_vehicle,
            Err(error) => warnings.push(format!("{error}; could not identify store item")),
        }
    }
    let title = localized("title");
    Ok((
        FarmingSimulatorMod {
            id: id.to_string(),
            title: if title.is_empty() {
                id.to_string()
            } else {
                title
            },
            author: text_field("author"),
            version: text_field("version"),
            description: localized("description"),
            descriptor_version: root.attribute("descVersion").map(str::to_string),
            store_items,
            has_vehicle,
            has_scripts,
            location: path.to_path_buf(),
            source,
        },
        warnings,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "mtt-fs-{label}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = ZipWriter::new(fs::File::create(path).unwrap());
        for (name, contents) in files {
            zip.start_file(*name, SimpleFileOptions::default()).unwrap();
            zip.write_all(contents.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn scans_mixed_script_and_vehicle_zip_without_extracting() {
        let root = temp_dir("mixed");
        let mods_dir = root.join("fs_mods");
        fs::create_dir_all(&mods_dir).unwrap();
        write_zip(
            &mods_dir.join("mixed.zip"),
            &[
                (
                    "package\\modDesc.xml",
                    r#"<modDesc descVersion="79"><author>A &amp; "B"</author><version>1.0</version><title><de>Deutsch</de><en>Mixed &amp; Mod</en></title><description><en>Line 1&#10;Line &amp; 2</en></description><storeItems><storeItem xmlFilename="./vehicle.xml"/></storeItems><extraSourceFiles><sourceFile filename="scripts/main.lua"/></extraSourceFiles></modDesc>"#,
                ),
                ("package/vehicle.xml", "<vehicle/>"),
            ],
        );
        let (mods, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].title, "Mixed & Mod");
        assert_eq!(mods[0].descriptor_version.as_deref(), Some("79"));
        assert!(mods[0].has_vehicle && mods[0].has_scripts);
        assert_eq!(mods[0].source, ModInstallSource::Zip);
        assert!(!mods_dir.join("package").exists());
        let converted_path = root.join("fs_moddata").join("mixed").join("moddata.xml");
        let converted_xml = fs::read_to_string(&converted_path).unwrap();
        assert!(converted_xml.contains("id=\"fs_mixed\""));
        assert!(converted_xml.contains("name=\"Mixed &amp; Mod\""));
        assert!(converted_xml.contains("author=\"A &amp; &quot;B&quot;\""));
        assert!(converted_xml.contains("description=\"Line 1&#10;Line &amp; 2\""));
        assert!(converted_path.ends_with("fs_moddata/mixed/moddata.xml"));
        let source_snapshot = converted_path.with_file_name("source_modDesc.xml");
        assert_eq!(
            fs::read(source_snapshot).unwrap(),
            br#"<modDesc descVersion="79"><author>A &amp; "B"</author><version>1.0</version><title><de>Deutsch</de><en>Mixed &amp; Mod</en></title><description><en>Line 1&#10;Line &amp; 2</en></description><storeItems><storeItem xmlFilename="./vehicle.xml"/></storeItems><extraSourceFiles><sourceFile filename="scripts/main.lua"/></extraSourceFiles></modDesc>"#
        );
        let (converted, converted_warnings) = crate::scan_mods(&root.join("fs_moddata"));
        assert!(converted_warnings.is_empty(), "{converted_warnings:?}");
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].manifest.name, "Mixed & Mod");
        assert_eq!(converted[0].manifest.author, "A & \"B\"");
        assert_eq!(converted[0].manifest.description, "Line 1\nLine & 2");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_source_descriptor_refreshes_the_cached_manifest() {
        let root = temp_dir("refresh");
        let mods_dir = root.join("fs_mods");
        fs::create_dir_all(&mods_dir).unwrap();
        let archive = mods_dir.join("example_mod.zip");
        write_zip(
            &archive,
            &[(
                "modDesc.xml",
                r#"<modDesc><title><en>Old Name</en></title><author>Author</author><version>1</version></modDesc>"#,
            )],
        );
        let (_, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        let converted_path = root
            .join("fs_moddata")
            .join("example_mod")
            .join("moddata.xml");
        let original = fs::read(&converted_path).unwrap();

        write_zip(
            &archive,
            &[(
                "modDesc.xml",
                r#"<modDesc><title><en>New Name</en></title><author>Author</author><version>1</version></modDesc>"#,
            )],
        );
        let (_, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        let refreshed = fs::read(&converted_path).unwrap();
        assert_ne!(original, refreshed);
        assert!(String::from_utf8_lossy(&refreshed).contains("name=\"New Name\""));
        let (converted, warnings) = crate::scan_mods(&root.join("fs_moddata"));
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(converted[0].manifest.name, "New Name");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn repairs_modified_cached_output_even_when_source_is_unchanged() {
        let root = temp_dir("repair");
        let mods_dir = root.join("fs_mods");
        fs::create_dir_all(mods_dir.join("example_mod")).unwrap();
        fs::write(
            mods_dir.join("example_mod").join("modDesc.xml"),
            r#"<modDesc><title><en>Example</en></title></modDesc>"#,
        )
        .unwrap();
        let (_, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        let converted_path = root
            .join("fs_moddata")
            .join("example_mod")
            .join("moddata.xml");
        fs::write(&converted_path, "<not-moddata/>").unwrap();
        let (_, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(
            fs::read_to_string(root.join("fs_moddata/example_mod/moddata.xml"))
                .unwrap()
                .contains("name=\"Example\"")
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn distinguishes_vehicles_scripts_and_other_store_items() {
        let root = temp_dir("types");
        let mods_dir = root.join("fs_mods");
        for (name, manifest, item) in [
            (
                "vehicle",
                r#"<modDesc><storeItems><storeItem xmlFilename="item.xml"/></storeItems><vehicleTypes><type filename="$dataS/scripts/Vehicle.lua"/></vehicleTypes></modDesc>"#,
                "<vehicle/>",
            ),
            (
                "script",
                r#"<modDesc><title><en> </en><de>Script Mod</de></title><specializations><specialization filename="scripts/special.lua"/></specializations></modDesc>"#,
                "",
            ),
            (
                "placeable",
                r#"<modDesc><storeItems><storeItem xmlFilename="item.xml"/></storeItems></modDesc>"#,
                "<placeable/>",
            ),
        ] {
            let folder = mods_dir.join(name);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("moddesc.xml"), manifest).unwrap();
            if !item.is_empty() {
                fs::write(folder.join("item.xml"), item).unwrap();
            }
        }
        let (mods, warnings) = scan_fs_mods(&mods_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        let vehicle = mods.iter().find(|m| m.id == "vehicle").unwrap();
        assert!(vehicle.has_vehicle && !vehicle.has_scripts);
        let script = mods.iter().find(|m| m.id == "script").unwrap();
        assert!(script.has_scripts && !script.has_vehicle);
        assert_eq!(script.title, "Script Mod");
        let placeable = mods.iter().find(|m| m.id == "placeable").unwrap();
        assert!(!placeable.has_vehicle && !placeable.has_scripts);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn warns_and_continues_for_invalid_and_unreadable_entries() {
        let root = temp_dir("invalid");
        let mods_dir = root.join("fs_mods");
        fs::create_dir_all(&mods_dir).unwrap();
        write_zip(
            &mods_dir.join("broken.zip"),
            &[("modDesc.xml", "<modDesc>")],
        );
        write_zip(
            &mods_dir.join("ambiguous.zip"),
            &[
                ("a/modDesc.xml", "<modDesc/>"),
                ("b/modDesc.xml", "<modDesc/>"),
            ],
        );
        write_zip(
            &mods_dir.join("missing.zip"),
            &[(
                "modDesc.xml",
                r#"<modDesc><storeItems><storeItem xmlFilename="../outside.xml"/><storeItem xmlFilename="missing.xml"/></storeItems></modDesc>"#,
            )],
        );
        write_zip(
            &mods_dir.join("valid.zip"),
            &[("modDesc.xml", "<modDesc/>")],
        );
        write_zip(
            &mods_dir.join("missing_manifest.zip"),
            &[("other.xml", "<other/>")],
        );
        let (mods, warnings) = scan_fs_mods(&mods_dir);
        assert_eq!(mods.len(), 2);
        assert_eq!(warnings.len(), 5, "{warnings:?}");
        assert!(warnings.iter().any(|w| w.contains("unsafe mod path")));
        assert!(warnings.iter().any(|w| w.contains("missing.xml")));
        assert!(warnings.iter().any(|w| w.contains("multiple modDesc.xml")));
        assert!(warnings
            .iter()
            .any(|w| w.contains("invalid modDesc.xml XML")));
        assert!(warnings.iter().any(|w| w.contains("not found in ZIP")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_oversized_manifest_without_affecting_other_mods() {
        let root = temp_dir("large");
        let folder = root.join("fs_mods").join("large");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("modDesc.xml"),
            vec![b' '; MAX_MANIFEST_BYTES as usize + 1],
        )
        .unwrap();
        let (mods, warnings) = scan_fs_mods(&root.join("fs_mods"));
        assert!(mods.is_empty());
        assert!(warnings.iter().any(|w| w.contains("1 MiB")));
        fs::remove_dir_all(root).unwrap();
    }
}
