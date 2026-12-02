//! Game-independent local mod discovery, manifest parsing, and MML runtime.
//!
//! Mods are kept in the user's Milk Toast Taco data directory. This library
//! reads `moddata.xml` from folders and ZIP archives without extraction.
//! Its optional MML runtime reads scripts only when explicitly asked and
//! exposes no game-facing APIs unless the host registers them.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use zip::ZipArchive;

pub mod mml;
pub mod non_native;

const MOD_MANIFEST: &str = "moddata.xml";
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    let mut warnings = Vec::new();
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
                Ok(manifest) => mods.push(InstalledMod {
                    manifest,
                    location: path,
                    source: ModInstallSource::Folder,
                }),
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
                Ok(Some(manifest)) => mods.push(InstalledMod {
                    manifest,
                    location: path,
                    source: ModInstallSource::Zip,
                }),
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
