//! Game-independent local mod discovery, manifest parsing, and MML runtime.
//!
//! Mods are kept in the user's Milk Toast Taco data directory. This library
//! reads `moddata.xml` from folders and ZIP archives without extraction.
//! Its optional MML runtime reads scripts only when explicitly asked and
//! exposes no game-facing APIs unless the host registers them.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

pub mod mml;
pub mod non_native;

const MOD_MANIFEST: &str = "moddata.xml";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MODS_STATE_FILE: &str = "mods_state.xml";
const MAX_MODS_STATE_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug)]
pub struct ModManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub required_mtt_version: String,
    pub release_date: String,
    pub license: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ModInstallSource {
    Folder,
    Zip,
}

impl ModInstallSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Folder => "Folder",
            Self::Zip => "ZIP",
        }
    }
}

#[derive(Clone, Debug)]
pub struct InstalledMod {
    pub manifest: ModManifest,
    pub location: PathBuf,
    pub source: ModInstallSource,
    /// From `mods_state.xml`; missing entries default to enabled.
    pub enabled: bool,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct ModStateKey {
    source: ModInstallSource,
    file_name: String,
}

/// Resolve the per-user mod directory.
///
/// On Windows, this uses `%APPDATA%` (Roaming), falling back to the standard
/// Roaming path under `%USERPROFILE%` when the variable is unavailable.
pub fn mods_dir() -> io::Result<PathBuf> {
    Ok(user_data_dir()?.join("mods"))
}

fn user_data_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let data_root = std::env::var_os("APPDATA").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .map(|home| home.join("AppData").join("Roaming"))
    });

    #[cfg(not(windows))]
    let data_root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .map(|home| home.join(".local").join("share"))
        });

    data_root
        .map(|root| root.join("MilkToastTaco"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "user data directory is unavailable",
            )
        })
}

/// Scan direct child folders and ZIP files, skipping invalid entries with a warning.
///
/// Folder mods are recognized by a direct-child `moddata.xml`; ZIP files are
/// inspected in place. Invalid or unreadable mods are reported individually
/// and do not prevent other entries from being discovered.
pub fn scan_mods(mods_dir: &Path) -> (Vec<InstalledMod>, Vec<String>) {
    let mut mods = Vec::new();
    let (enabled_map, mut warnings) = load_enabled_map(mods_dir);
    if let Err(error) = fs::create_dir_all(mods_dir) {
        warnings.push(format!(
            "cannot create mods directory '{}': {error}",
            mods_dir.display()
        ));
        return (mods, warnings);
    }

    let entries = match fs::read_dir(mods_dir) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!(
                "cannot list mods directory '{}': {error}",
                mods_dir.display()
            ));
            return (mods, warnings);
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!("cannot read a mods directory entry: {error}"));
                continue;
            }
        };
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }

        if path.is_dir() {
            let manifest_path = path.join(MOD_MANIFEST);
            if !manifest_path.is_file() {
                continue;
            }
            match read_manifest_file(&manifest_path, &file_name) {
                Ok(manifest) => {
                    let enabled = enabled_map
                        .get(&mod_state_key(ModInstallSource::Folder, &path))
                        .copied()
                        .unwrap_or(true);
                    mods.push(InstalledMod {
                        manifest,
                        location: path,
                        source: ModInstallSource::Folder,
                        enabled,
                    });
                }
                Err(error) => warnings.push(format!("'{file_name}': {error}, skipped")),
            }
        } else if path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("zip"))
        {
            let fallback_id = path
                .file_stem()
                .unwrap_or_else(|| std::ffi::OsStr::new(&file_name))
                .to_string_lossy();
            match read_zip_manifest(&path, &fallback_id) {
                Ok(Some(manifest)) => {
                    let enabled = enabled_map
                        .get(&mod_state_key(ModInstallSource::Zip, &path))
                        .copied()
                        .unwrap_or(true);
                    mods.push(InstalledMod {
                        manifest,
                        location: path,
                        source: ModInstallSource::Zip,
                        enabled,
                    });
                }
                Ok(None) => {}
                Err(error) => warnings.push(format!("'{file_name}': {error}, skipped")),
            }
        }
    }

    mods.sort_by(|a, b| {
        a.manifest
            .name
            .to_lowercase()
            .cmp(&b.manifest.name.to_lowercase())
            .then_with(|| a.manifest.id.cmp(&b.manifest.id))
    });
    (mods, warnings)
}

/// Persist one mod's enabled state. Mods not listed in the state file default to enabled.
pub fn set_mod_enabled(
    mods_dir: &Path,
    installed_mod: &InstalledMod,
    enabled: bool,
) -> Result<(), String> {
    let (key, _) = validate_mod_location(mods_dir, installed_mod)?;
    let (mut enabled_map, warnings) = load_enabled_map(mods_dir);
    if !warnings.is_empty() {
        return Err(format!("cannot update mod state: {}", warnings.join("; ")));
    }
    if enabled {
        enabled_map.remove(&key);
    } else {
        enabled_map.insert(key, false);
    }
    save_enabled_map(mods_dir, &enabled_map).map_err(|error| error.to_string())
}

/// Move an installed mod to the operating system's Recycle Bin / trash.
pub fn uninstall_mod(mods_dir: &Path, installed_mod: &InstalledMod) -> Result<(), String> {
    let (key, location) = validate_mod_location(mods_dir, installed_mod)?;
    let (mut enabled_map, warnings) = load_enabled_map(mods_dir);
    if !warnings.is_empty() {
        return Err(format!(
            "cannot uninstall mod because its saved state could not be read: {}",
            warnings.join("; ")
        ));
    }
    enabled_map.remove(&key);
    trash::delete(&location)
        .map_err(|error| format!("could not move mod to Recycle Bin: {error}"))?;
    save_enabled_map(mods_dir, &enabled_map).map_err(|error| {
        format!(
            "mod was moved to the Recycle Bin, but its saved state could not be updated: {error}"
        )
    })
}

fn validate_mod_location(
    mods_dir: &Path,
    installed_mod: &InstalledMod,
) -> Result<(ModStateKey, PathBuf), String> {
    fs::create_dir_all(mods_dir).map_err(|error| {
        format!(
            "cannot access mods directory '{}': {error}",
            mods_dir.display()
        )
    })?;
    let metadata = fs::symlink_metadata(&installed_mod.location).map_err(|error| {
        format!(
            "cannot inspect mod '{}': {error}",
            installed_mod.location.display()
        )
    })?;
    if metadata.file_type().is_symlink() {
        return Err("symbolic-link mods cannot be changed or uninstalled".to_string());
    }
    match installed_mod.source {
        ModInstallSource::Folder if !metadata.file_type().is_dir() => {
            return Err("folder mod is no longer a directory".to_string())
        }
        ModInstallSource::Zip
            if !metadata.file_type().is_file()
                || !installed_mod.location.extension().is_some_and(|extension| {
                    extension.to_string_lossy().eq_ignore_ascii_case("zip")
                }) =>
        {
            return Err("ZIP mod is no longer a ZIP file".to_string())
        }
        _ => {}
    }

    let mods_root = fs::canonicalize(mods_dir)
        .map_err(|error| format!("cannot resolve mods directory: {error}"))?;
    let location = fs::canonicalize(&installed_mod.location)
        .map_err(|error| format!("cannot resolve mod path: {error}"))?;
    if location.parent() != Some(mods_root.as_path()) {
        return Err("mod must be a direct child of the mods directory".to_string());
    }
    let key = mod_state_key(installed_mod.source, &installed_mod.location);
    Ok((key, location))
}

fn mod_state_key(source: ModInstallSource, path: &Path) -> ModStateKey {
    ModStateKey {
        source,
        file_name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

fn load_enabled_map(mods_dir: &Path) -> (BTreeMap<ModStateKey, bool>, Vec<String>) {
    let state_path = mods_dir.join(MODS_STATE_FILE);
    let mut enabled_map = BTreeMap::new();
    let mut warnings = Vec::new();
    let metadata = match fs::symlink_metadata(&state_path) {
        Ok(metadata) if metadata.file_type().is_file() => metadata,
        Ok(_) => {
            warnings.push(format!(
                "mod state file '{}' is not a regular file; all mods default to enabled",
                state_path.display()
            ));
            return (enabled_map, warnings);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return (enabled_map, warnings),
        Err(error) => {
            warnings.push(format!(
                "cannot inspect mod state file '{}': {error}",
                state_path.display()
            ));
            return (enabled_map, warnings);
        }
    };
    if metadata.len() > MAX_MODS_STATE_BYTES {
        warnings.push(format!(
            "mod state file '{}' exceeds the {} byte limit; all mods default to enabled",
            state_path.display(),
            MAX_MODS_STATE_BYTES
        ));
        return (enabled_map, warnings);
    }
    let mut bytes = Vec::new();
    match fs::File::open(&state_path)
        .and_then(|file| file.take(MAX_MODS_STATE_BYTES + 1).read_to_end(&mut bytes))
    {
        Ok(_) if bytes.len() as u64 <= MAX_MODS_STATE_BYTES => {}
        Ok(_) => {
            warnings.push(format!(
                "mod state file '{}' grew beyond the {} byte limit; all mods default to enabled",
                state_path.display(),
                MAX_MODS_STATE_BYTES
            ));
            return (enabled_map, warnings);
        }
        Err(error) => {
            warnings.push(format!(
                "cannot read mod state file '{}': {error}",
                state_path.display()
            ));
            return (enabled_map, warnings);
        }
    }
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) => {
            warnings.push(format!(
                "mod state file '{}' is not valid UTF-8: {error}",
                state_path.display()
            ));
            return (enabled_map, warnings);
        }
    };
    let document = match roxmltree::Document::parse(text) {
        Ok(document) => document,
        Err(error) => {
            warnings.push(format!(
                "mod state file '{}' has invalid XML: {error}",
                state_path.display()
            ));
            return (enabled_map, warnings);
        }
    };
    let root = document.root_element();
    if root.tag_name().name() != "mods" {
        warnings.push(format!(
            "mod state file '{}' has an unexpected root element",
            state_path.display()
        ));
        return (enabled_map, warnings);
    }
    for node in root.children().filter(|node| node.is_element()) {
        if node.tag_name().name() != "mod" {
            continue;
        }
        let source = match node.attribute("source") {
            Some("folder") => ModInstallSource::Folder,
            Some("zip") => ModInstallSource::Zip,
            _ => {
                warnings.push("mod state entry has an unknown source; ignored".to_string());
                continue;
            }
        };
        let Some(file_name) = node.attribute("file").filter(|name| {
            !name.is_empty()
                && !name.contains('/')
                && !name.contains('\\')
                && *name != "."
                && *name != ".."
        }) else {
            warnings.push("mod state entry has an invalid file name; ignored".to_string());
            continue;
        };
        match node.attribute("enabled") {
            Some("false") => {
                enabled_map.insert(
                    ModStateKey {
                        source,
                        file_name: file_name.to_string(),
                    },
                    false,
                );
            }
            Some("true") => {
                enabled_map.remove(&ModStateKey {
                    source,
                    file_name: file_name.to_string(),
                });
            }
            _ => warnings.push("mod state entry has an invalid enabled value; ignored".to_string()),
        }
    }
    (enabled_map, warnings)
}

fn save_enabled_map(mods_dir: &Path, enabled_map: &BTreeMap<ModStateKey, bool>) -> io::Result<()> {
    fs::create_dir_all(mods_dir)?;
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!-- Missing mod entries default to enabled. -->\n<mods>\n");
    for (key, enabled) in enabled_map {
        xml.push_str(&format!(
            "    <mod source=\"{}\" file=\"{}\" enabled=\"{}\" />\n",
            match key.source {
                ModInstallSource::Folder => "folder",
                ModInstallSource::Zip => "zip",
            },
            xml_escape(&key.file_name),
            enabled
        ));
    }
    xml.push_str("</mods>\n");
    let tmp = mods_dir.join(format!("{MODS_STATE_FILE}.{}.tmp", std::process::id()));
    let destination = mods_dir.join(MODS_STATE_FILE);
    fs::write(&tmp, xml)?;
    match fs::rename(&tmp, &destination) {
        Ok(()) => Ok(()),
        Err(_) => {
            let result = fs::copy(&tmp, &destination).map(|_| ());
            let _ = fs::remove_file(&tmp);
            result
        }
    }
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn read_manifest_file(path: &Path, fallback_id: &str) -> Result<ModManifest, String> {
    let file =
        fs::File::open(path).map_err(|error| format!("cannot read {MOD_MANIFEST}: {error}"))?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {MOD_MANIFEST}: {error}"))?;
    decode_manifest(&bytes, fallback_id)
}

fn read_zip_manifest(path: &Path, fallback_id: &str) -> Result<Option<ModManifest>, String> {
    let file = fs::File::open(path).map_err(|error| format!("cannot open ZIP: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("invalid ZIP archive: {error}"))?;
    let mut candidates = Vec::new();
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("cannot inspect ZIP entry: {error}"))?;
        let name = entry.name().replace('\\', "/");
        if !entry.is_dir() && name.rsplit('/').next() == Some(MOD_MANIFEST) {
            candidates.push((index, name));
        }
    }

    let selected = match candidates.iter().find(|(_, name)| name == MOD_MANIFEST) {
        Some(candidate) => candidate,
        None if candidates.len() == 1 => &candidates[0],
        None if candidates.len() > 1 => {
            return Err("multiple moddata.xml files found in ZIP".to_string())
        }
        None => return Ok(None),
    };

    let entry = archive
        .by_index(selected.0)
        .map_err(|error| format!("cannot read {MOD_MANIFEST} from ZIP: {error}"))?;
    let mut bytes = Vec::new();
    entry
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read {MOD_MANIFEST} from ZIP: {error}"))?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("{MOD_MANIFEST} exceeds the 1 MiB size limit"));
    }
    decode_manifest(&bytes, fallback_id).map(Some)
}

fn decode_manifest(bytes: &[u8], fallback_id: &str) -> Result<ModManifest, String> {
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(format!("{MOD_MANIFEST} exceeds the 1 MiB size limit"));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|error| format!("{MOD_MANIFEST} is not valid UTF-8: {error}"))?;
    let document = roxmltree::Document::parse(text)
        .map_err(|error| format!("invalid {MOD_MANIFEST} XML: {error}"))?;
    let root = document.root_element();
    let field = |names: &[&str]| manifest_field(root, names).unwrap_or_default();

    let id = field(&["id", "mod_id"]);
    let id = if id.is_empty() {
        fallback_id.to_string()
    } else {
        id
    };
    let name = field(&["name"]);
    Ok(ModManifest {
        id: id.clone(),
        name: if name.is_empty() { id } else { name },
        version: with_default(field(&["version"]), "Unknown"),
        author: with_default(field(&["author"]), "Unknown"),
        description: field(&["description"]),
        required_mtt_version: field(&["required_mtt_version", "required_mtt", "mtt_version"]),
        release_date: field(&["release_date", "released", "date"]),
        license: field(&["license", "licence"]),
    })
}

fn with_default(value: String, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

fn manifest_field(root: roxmltree::Node<'_, '_>, names: &[&str]) -> Option<String> {
    for name in names {
        if let Some(value) = root
            .attribute(*name)
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            return Some(value.to_string());
        }
    }
    root.children()
        .find(|child| {
            child.is_element()
                && names
                    .iter()
                    .any(|name| child.tag_name().name().eq_ignore_ascii_case(name))
        })
        .and_then(|child| child.text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "mtt-mods-{label}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn scans_folder_mods_and_creates_mods_directory() {
        let root = temp_dir("folder");
        let mod_dir = root.join("mods");
        let folder = mod_dir.join("folder_mod");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join(MOD_MANIFEST),
            "<moddata id=\"folder_mod\" name=\"Folder Mod\" version=\"1.2\" author=\"Taco\"/>",
        )
        .unwrap();

        let (mods, warnings) = scan_mods(&mod_dir);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].manifest.name, "Folder Mod");
        assert_eq!(mods[0].manifest.author, "Taco");
        assert_eq!(mods[0].source, ModInstallSource::Folder);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn persists_mod_enable_state_for_folder_and_zip_mods() {
        let root = temp_dir("state");
        fs::create_dir_all(&root).unwrap();
        let folder = root.join("folder&mod");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join(MOD_MANIFEST),
            "<moddata id=\"folder_mod\" name=\"Folder Mod\"/>",
        )
        .unwrap();

        let zip_path = root.join("archive.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file(MOD_MANIFEST, SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(b"<moddata id=\"archive\" name=\"Archive Mod\"/>")
            .unwrap();
        archive.finish().unwrap();

        let (mods, warnings) = scan_mods(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        let folder_mod = mods
            .iter()
            .find(|installed_mod| installed_mod.source == ModInstallSource::Folder)
            .unwrap();
        let zip_mod = mods
            .iter()
            .find(|installed_mod| installed_mod.source == ModInstallSource::Zip)
            .unwrap();
        assert!(folder_mod.enabled);
        assert!(zip_mod.enabled);
        set_mod_enabled(&root, folder_mod, false).unwrap();
        set_mod_enabled(&root, zip_mod, false).unwrap();

        let (mods, warnings) = scan_mods(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            mods.iter()
                .filter(|installed_mod| !installed_mod.enabled)
                .count(),
            2
        );
        let zip_mod = mods
            .iter()
            .find(|installed_mod| installed_mod.source == ModInstallSource::Zip)
            .unwrap();
        set_mod_enabled(&root, zip_mod, true).unwrap();
        let (mods, warnings) = scan_mods(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(
            mods.iter()
                .filter(|installed_mod| !installed_mod.enabled)
                .count(),
            1
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn scans_zip_mod_with_nested_manifest_without_extracting() {
        let root = temp_dir("zip");
        fs::create_dir_all(&root).unwrap();
        let archive_path = root.join("archive_mod.zip");
        let file = fs::File::create(&archive_path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file("archive_mod/moddata.xml", SimpleFileOptions::default())
            .unwrap();
        archive
            .write_all(b"<moddata><name>Archive Mod</name><version>2.0</version></moddata>")
            .unwrap();
        archive.finish().unwrap();

        let (mods, warnings) = scan_mods(&root);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mods.len(), 1);
        assert_eq!(mods[0].manifest.id, "archive_mod");
        assert_eq!(mods[0].manifest.name, "Archive Mod");
        assert_eq!(mods[0].source, ModInstallSource::Zip);
        assert!(!root.join("archive_mod").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn skips_invalid_manifest_and_warns() {
        let root = temp_dir("invalid");
        let folder = root.join("broken");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(MOD_MANIFEST), "<moddata>").unwrap();

        let (mods, warnings) = scan_mods(&root);
        assert!(mods.is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("invalid moddata.xml XML"));
        let _ = fs::remove_dir_all(root);
    }
}
