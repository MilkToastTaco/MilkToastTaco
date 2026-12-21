//! Profile-scoped Game3D world catalog.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const WORLD_INFO_FILE: &str = "world_info.xml";
const MAX_WORLD_NAME_LENGTH: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorldEntry {
    pub(crate) id: String,
    pub(crate) display_name: String,
}

pub(crate) fn profile_worlds_root(profile_id: u8) -> Result<PathBuf, String> {
    if !(1..=20).contains(&profile_id) {
        return Err(format!(
            "profile id {profile_id} is outside the supported range 1–20"
        ));
    }

    #[cfg(windows)]
    let data_root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "APPDATA is not set; Game3D worlds cannot be located".to_string())?;

    #[cfg(not(windows))]
    let data_root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .ok_or_else(|| "no user data directory is available for Game3D worlds".to_string())?;

    Ok(data_root
        .join("MilkToastTaco")
        .join("worlds")
        .join(format!("profile_{profile_id}")))
}

pub(crate) fn list_worlds(profile_id: u8) -> Result<Vec<WorldEntry>, String> {
    list_worlds_in(&profile_worlds_root(profile_id)?)
}

pub(crate) fn list_worlds_in(root: &Path) -> Result<Vec<WorldEntry>, String> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let entries = fs::read_dir(root)
        .map_err(|error| format!("could not list worlds in {}: {error}", root.display()))?;
    let mut worlds = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read world listing: {error}"))?;
        let directory = entry.path();
        if !directory.is_dir() {
            continue;
        }
        let Some(id) = directory.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !valid_world_id(id) {
            log_world_warning(&format!(
                "Skipping world folder with invalid id: {}",
                directory.display()
            ));
            continue;
        }
        match read_world_entry(&directory, id) {
            Ok(world) => worlds.push(world),
            Err(error) => log_world_warning(&error),
        }
    }
    worlds.sort_by(|left, right| {
        left.display_name
            .to_lowercase()
            .cmp(&right.display_name.to_lowercase())
    });
    Ok(worlds)
}

pub(crate) fn load_world(profile_id: u8, id: &str) -> Result<WorldEntry, String> {
    if !valid_world_id(id) {
        return Err("world id contains invalid characters".to_string());
    }
    read_world_entry(&profile_worlds_root(profile_id)?.join(id), id)
}

pub(crate) fn create_world(profile_id: u8, name: &str) -> Result<WorldEntry, String> {
    create_world_in(&profile_worlds_root(profile_id)?, name)
}

pub(crate) fn create_world_in(root: &Path, name: &str) -> Result<WorldEntry, String> {
    let clean_name = validate_world_name(name)?;
    fs::create_dir_all(root).map_err(|error| {
        format!(
            "could not create worlds directory {}: {error}",
            root.display()
        )
    })?;
    if world_name_exists(root, &clean_name)? {
        return Err(format!(
            "a world named '{clean_name}' already exists for this profile"
        ));
    }

    let id = clean_name.clone();
    let directory = root.join(&id);
    fs::create_dir(&directory).map_err(|error| {
        if error.kind() == std::io::ErrorKind::AlreadyExists {
            format!("a world folder named '{clean_name}' already exists")
        } else {
            format!(
                "could not create world folder {}: {error}",
                directory.display()
            )
        }
    })?;
    let created = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <world_info id=\"{id}\" name=\"{clean_name}\" created=\"{created}\" version=\"1\" />\n"
    );
    if let Err(error) = fs::write(directory.join(WORLD_INFO_FILE), xml) {
        if let Err(cleanup) = fs::remove_dir(&directory) {
            return Err(format!(
                "could not write world metadata: {error}; could not remove empty world folder: {cleanup}"
            ));
        }
        return Err(format!("could not write world metadata: {error}"));
    }
    Ok(WorldEntry {
        id,
        display_name: clean_name,
    })
}

pub(crate) fn delete_world(profile_id: u8, id: &str) -> Result<(), String> {
    delete_world_in(&profile_worlds_root(profile_id)?, id)
}

pub(crate) fn delete_world_in(root: &Path, id: &str) -> Result<(), String> {
    if !valid_world_id(id) {
        return Err("world id contains invalid characters".to_string());
    }
    let directory = root.join(id);
    read_world_entry(&directory, id)?;
    fs::remove_dir_all(&directory)
        .map_err(|error| format!("could not delete world '{}': {error}", directory.display()))
}

fn world_name_exists(root: &Path, name: &str) -> Result<bool, String> {
    if list_worlds_in(root)?
        .iter()
        .any(|world| world.display_name.eq_ignore_ascii_case(name))
    {
        return Ok(true);
    }

    let entries = fs::read_dir(root)
        .map_err(|error| format!("could not list worlds in {}: {error}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read world listing: {error}"))?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|folder_name| folder_name.eq_ignore_ascii_case(name))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_world_entry(directory: &Path, id: &str) -> Result<WorldEntry, String> {
    let metadata_path = directory.join(WORLD_INFO_FILE);
    let text = fs::read_to_string(&metadata_path)
        .map_err(|error| format!("skipping {}: {error}", metadata_path.display()))?;
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| format!("skipping {}: {error}", metadata_path.display()))?;
    let root = document.root_element();
    if !root.has_tag_name("world_info") || root.attribute("id") != Some(id) {
        return Err(format!(
            "skipping {}: invalid world metadata",
            metadata_path.display()
        ));
    }
    let display_name = root
        .attribute("name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            format!(
                "skipping {}: world name is missing",
                metadata_path.display()
            )
        })?
        .to_string();
    Ok(WorldEntry {
        id: id.to_string(),
        display_name,
    })
}

fn validate_world_name(name: &str) -> Result<String, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("world name cannot be empty".to_string());
    }
    if clean.chars().count() > MAX_WORLD_NAME_LENGTH {
        return Err(format!(
            "world name cannot be longer than {MAX_WORLD_NAME_LENGTH} characters"
        ));
    }
    if !clean.chars().all(|character| {
        character.is_ascii_alphanumeric()
            || character == ' '
            || character == '_'
            || character == '-'
    }) {
        return Err("use only letters, numbers, spaces, hyphens, or underscores".to_string());
    }
    let uppercase = clean.to_ascii_uppercase();
    if matches!(uppercase.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"]
            .iter()
            .any(|prefix| (1..=9).any(|number| uppercase == format!("{prefix}{number}")))
    {
        return Err("world name is reserved by Windows".to_string());
    }
    Ok(clean.to_string())
}

fn valid_world_id(id: &str) -> bool {
    !id.is_empty()
        && id.trim() == id
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "_- .".contains(character))
        && id != "."
        && id != ".."
}

fn log_world_warning(message: &str) {
    if let Err(error) = mtt_logging::record("Launcher", "Warning", "world", message) {
        eprintln!("{message}; could not write log.md: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_root(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "mtt-launcher-worlds-{label}-{}-{nonce}",
            std::process::id()
        ))
    }

    #[test]
    fn worlds_are_created_listed_and_sorted() {
        let root = test_root("catalog");
        let first = create_world_in(&root, "Farm Forest").unwrap();
        let second = create_world_in(&root, "Desert").unwrap();

        assert_eq!(first.id, "Farm Forest");
        assert!(root.join("Farm Forest").is_dir());
        assert_eq!(first.display_name, "Farm Forest");
        assert_eq!(list_worlds_in(&root).unwrap(), vec![second, first]);
        assert!(create_world_in(&root, "farm forest")
            .unwrap_err()
            .contains("already exists"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deleting_a_world_removes_only_its_validated_folder() {
        let root = test_root("delete");
        let first = create_world_in(&root, "Farm Forest").unwrap();
        let second = create_world_in(&root, "Desert").unwrap();
        fs::write(root.join(&first.id).join("world.xml"), "<world />").unwrap();

        delete_world_in(&root, &first.id).unwrap();

        assert!(!root.join(&first.id).exists());
        assert!(root.join(&second.id).is_dir());
        assert_eq!(list_worlds_in(&root).unwrap(), vec![second]);
        assert!(delete_world_in(&root, "../outside").is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn existing_id_named_worlds_remain_listable_and_deletable() {
        let root = test_root("legacy");
        let directory = root.join("world_0001");
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join(WORLD_INFO_FILE),
            r#"<world_info id="world_0001" name="Old Farm" created="0" version="1" />"#,
        )
        .unwrap();

        let world = read_world_entry(&directory, "world_0001").unwrap();
        assert_eq!(world.display_name, "Old Farm");
        assert!(create_world_in(&root, "old farm")
            .unwrap_err()
            .contains("already exists"));
        delete_world_in(&root, "world_0001").unwrap();
        assert!(!directory.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn listing_skips_corrupt_metadata_and_world_names_are_path_safe() {
        let root = test_root("corrupt");
        create_world_in(&root, "Valid World").unwrap();
        fs::create_dir_all(root.join("broken")).unwrap();
        fs::write(root.join("broken").join(WORLD_INFO_FILE), "not xml").unwrap();

        assert_eq!(list_worlds_in(&root).unwrap().len(), 1);
        assert!(create_world_in(&root, "../outside").is_err());
        assert!(create_world_in(&root, "CON").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
