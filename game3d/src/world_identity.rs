//! Resolve the profile-scoped world selected in the Launcher.

use std::fs;
use std::path::PathBuf;

use bevy::prelude::Resource;

const WORLD_INFO_FILE: &str = "world_info.xml";

/// Identity and storage root for the world currently running in Game3D.
#[derive(Clone, Debug, Resource)]
pub(crate) struct WorldIdentity {
    pub(crate) display_name: String,
    pub(crate) directory: PathBuf,
}

/// Resolve the app-data root that contains worlds for one Launcher profile.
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

pub(crate) fn load_world(profile_id: u8, id: &str) -> Result<WorldIdentity, String> {
    if !valid_world_id(id) {
        return Err("world id contains invalid characters".to_string());
    }
    let directory = profile_worlds_root(profile_id)?.join(id);
    let metadata_path = directory.join(WORLD_INFO_FILE);
    let text = fs::read_to_string(&metadata_path)
        .map_err(|error| format!("could not read {}: {error}", metadata_path.display()))?;
    let document = roxmltree::Document::parse(&text)
        .map_err(|error| format!("could not parse {}: {error}", metadata_path.display()))?;
    let root = document.root_element();
    if !root.has_tag_name("world_info") || root.attribute("id") != Some(id) {
        return Err(format!(
            "{} has invalid world metadata",
            metadata_path.display()
        ));
    }
    let display_name = root
        .attribute("name")
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .ok_or_else(|| format!("{} has no world name", metadata_path.display()))?
        .to_string();
    Ok(WorldIdentity {
        display_name,
        directory,
    })
}

pub(crate) fn profile_id_from_args(args: &[String]) -> Result<u8, String> {
    let mut profile_id = None;
    for argument in args {
        let Some(value) = argument.strip_prefix("--profile-id=") else {
            continue;
        };
        if profile_id.is_some() {
            return Err("specify --profile-id only once".to_string());
        }
        let parsed = value
            .parse::<u8>()
            .map_err(|_| "--profile-id must be a whole number from 1 to 20".to_string())?;
        if !(1..=20).contains(&parsed) {
            return Err("--profile-id must be a whole number from 1 to 20".to_string());
        }
        profile_id = Some(parsed);
    }
    Ok(profile_id.unwrap_or(1))
}

pub(crate) fn world_id_from_args(args: &[String]) -> Result<Option<String>, String> {
    let mut world_id = None;
    for argument in args {
        let Some(value) = argument.strip_prefix("--world-id=") else {
            continue;
        };
        if world_id.is_some() {
            return Err("specify --world-id only once".to_string());
        }
        if !valid_world_id(value) {
            return Err("--world-id contains invalid characters".to_string());
        }
        world_id = Some(value.to_string());
    }
    Ok(world_id)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_and_world_arguments_are_validated() {
        assert_eq!(profile_id_from_args(&["game".into()]).unwrap(), 1);
        assert_eq!(
            profile_id_from_args(&["game".into(), "--profile-id=20".into()]).unwrap(),
            20
        );
        assert!(profile_id_from_args(&["game".into(), "--profile-id=21".into()]).is_err());
        assert_eq!(
            world_id_from_args(&["game".into(), "--world-id=world_0001".into()]).unwrap(),
            Some("world_0001".into())
        );
        assert_eq!(
            world_id_from_args(&["game".into(), "--world-id=Pine Forest".into()]).unwrap(),
            Some("Pine Forest".into())
        );
        assert!(world_id_from_args(&["game".into(), "--world-id=../outside".into()]).is_err());
        assert!(
            world_id_from_args(&[
                "game".into(),
                "--world-id=world_0001".into(),
                "--world-id=world_0002".into()
            ])
            .is_err()
        );
    }
}
