//! Expandable named-save support for Game3D.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bevy::prelude::*;
use bevy::window::WindowCloseRequested;
use bevy_egui::egui;
use mtt_game::engine::engine_save_codec::{system_element_to_pair, value_to_xml};
use serde_json::Value;

const SAVE_VERSION: u32 = 1;
const MAX_SAVE_NAME_LENGTH: usize = 32;
const WORLD_STATE_SAVE_NAME: &str = "world_state";

#[derive(Resource, Default)]
struct AutoSaveTimer {
    elapsed: f32,
}

type SaveFn = Arc<dyn Fn(&World) -> Result<Value, String> + Send + Sync>;
type LoadFn = Arc<dyn Fn(&mut World, &Value) -> Result<(), String> + Send + Sync>;

#[derive(Clone)]
struct SaveProvider {
    save: SaveFn,
    load: LoadFn,
}

/// Registry for world-state providers. New systems register their own
/// snapshot/restore functions without changing the file manager.
#[derive(Resource, Clone, Default)]
pub struct Game3dSaveRegistry {
    providers: BTreeMap<String, SaveProvider>,
}

impl Game3dSaveRegistry {
    /// Add one system's save and load callbacks under a stable section key.
    pub fn register(
        &mut self,
        key: impl Into<String>,
        save: impl Fn(&World) -> Result<Value, String> + Send + Sync + 'static,
        load: impl Fn(&mut World, &Value) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<(), String> {
        let key = key.into();
        if key.is_empty()
            || !key
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || "_-.".contains(character))
        {
            return Err(format!("invalid save provider key '{key}'"));
        }
        if self.providers.contains_key(&key) {
            return Err(format!("save provider '{key}' is already registered"));
        }
        self.providers.insert(
            key,
            SaveProvider {
                save: Arc::new(save),
                load: Arc::new(load),
            },
        );
        Ok(())
    }

    fn collect_states(&self, world: &World) -> Result<BTreeMap<String, Value>, String> {
        let mut states = BTreeMap::new();
        for (key, provider) in &self.providers {
            let state = (provider.save)(world)
                .map_err(|error| format!("could not save system '{key}': {error}"))?;
            states.insert(key.clone(), state);
        }
        Ok(states)
    }

    fn restore_states(&self, world: &mut World, states: &BTreeMap<String, Value>) -> RestoreReport {
        let mut report = RestoreReport::default();
        for (key, state) in states {
            let Some(provider) = self.providers.get(key) else {
                report.warnings.push(format!(
                    "save contains data for unknown system '{key}', skipping"
                ));
                continue;
            };
            match (provider.load)(world, state) {
                Ok(()) => report.restored += 1,
                Err(error) => report
                    .warnings
                    .push(format!("could not restore system '{key}': {error}")),
            }
        }
        report
    }
}

/// Metadata used by the configuration menu's discovered-save list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveInfo {
    /// The safe file stem used when loading, without the `.sav` suffix.
    pub file_name: String,
    /// Display name stored in the save header, or the file stem if unreadable.
    pub display_name: String,
}

/// Save root and file operations for named Game3D saves.
#[derive(Resource, Clone, Debug)]
pub struct Game3dSaveManager {
    root: Option<PathBuf>,
    root_error: Option<String>,
}

impl Game3dSaveManager {
    /// Resolve the platform's user-data directory without creating it.
    pub fn from_environment() -> Self {
        match default_save_root() {
            Ok(root) => Self {
                root: Some(root),
                root_error: None,
            },
            Err(error) => Self {
                root: None,
                root_error: Some(error),
            },
        }
    }

    /// Construct a manager rooted at a specific directory (also useful in tests).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: Some(root.into()),
            root_error: None,
        }
    }

    fn root(&self) -> Result<&Path, String> {
        self.root.as_deref().ok_or_else(|| {
            self.root_error
                .clone()
                .unwrap_or_else(|| "Game3D save directory is unavailable".to_string())
        })
    }

    /// List every `.sav` file in the save directory, including unreadable ones.
    pub fn list_saves(&self) -> Result<Vec<SaveInfo>, String> {
        let root = self.root()?;
        if !root.exists() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(root)
            .map_err(|error| format!("could not list {}: {error}", root.display()))?;
        let mut saves = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| format!("could not read save listing: {error}"))?;
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("sav"))
            {
                continue;
            }
            let Some(stem) = path.file_stem() else {
                continue;
            };
            let file_name = stem.to_string_lossy().into_owned();
            let display_name = fs::read_to_string(&path)
                .ok()
                .and_then(|document| {
                    let parsed = roxmltree::Document::parse(&document).ok()?;
                    parsed.root_element().attribute("name").map(str::to_string)
                })
                .unwrap_or_else(|| file_name.clone());
            saves.push(SaveInfo {
                file_name,
                display_name,
            });
        }
        saves.sort_by(|left, right| {
            left.display_name
                .to_lowercase()
                .cmp(&right.display_name.to_lowercase())
        });
        Ok(saves)
    }

    /// Save all registered systems to `<name>.sav`.
    ///
    /// Existing names require `overwrite` so the UI can make replacements
    /// explicit; the temporary-file rename keeps the prior save intact if a
    /// write fails.
    pub fn save_game(
        &self,
        name: &str,
        overwrite: bool,
        registry: &Game3dSaveRegistry,
        world: &World,
    ) -> Result<PathBuf, String> {
        let clean_name = validate_save_name(name)?;
        let root = self.root()?;
        fs::create_dir_all(root)
            .map_err(|error| format!("could not create {}: {error}", root.display()))?;
        let existing_path = find_existing_save(root, &clean_name)?;
        if existing_path.is_some() && !overwrite {
            return Err(format!(
                "a save named '{clean_name}' already exists; confirm overwrite to replace it"
            ));
        }
        let path = existing_path.unwrap_or_else(|| root.join(format!("{clean_name}.sav")));
        let states = registry.collect_states(world)?;
        let xml = serialize_save(&clean_name, &states);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temporary = root.join(format!(
            ".{clean_name}.{}.{}.tmp",
            std::process::id(),
            stamp
        ));
        if let Err(error) = fs::write(&temporary, xml.as_bytes()) {
            return Err(format!("could not write temporary save: {error}"));
        }
        if let Err(error) = fs::rename(&temporary, &path) {
            let _ = fs::remove_file(&temporary);
            return Err(format!("could not publish save: {error}"));
        }
        Ok(path)
    }

    /// Save this world's complete player and career state to one fixed file.
    pub fn save_world(
        &self,
        registry: &Game3dSaveRegistry,
        world: &World,
    ) -> Result<PathBuf, String> {
        self.save_game(WORLD_STATE_SAVE_NAME, true, registry, world)
    }

    fn save_exists(&self, name: &str) -> Result<bool, String> {
        let clean_name = validate_save_name(name)?;
        Ok(find_existing_save(self.root()?, &clean_name)?.is_some())
    }

    /// Restore a named save. Unknown or invalid individual systems are skipped
    /// with warnings so one future/old provider cannot block other systems.
    pub fn load_game(
        &self,
        file_name: &str,
        registry: &Game3dSaveRegistry,
        world: &mut World,
    ) -> Result<GameLoadReport, String> {
        let clean_name = validate_save_name(file_name)?;
        let root = self.root()?;
        let path = find_existing_save(root, &clean_name)?
            .ok_or_else(|| format!("save '{clean_name}' was not found"))?;
        let text = fs::read_to_string(&path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        let parsed = parse_save(&text)?;
        let report = registry.restore_states(world, &parsed.states);
        for warning in &report.warnings {
            crate::logging::warning("save", warning);
        }
        Ok(GameLoadReport {
            display_name: parsed.name,
            restored_systems: report.restored,
            warnings: report.warnings,
        })
    }

    /// Load the world's unified game-state file, returning `None` for a new world.
    pub fn load_world(
        &self,
        registry: &Game3dSaveRegistry,
        world: &mut World,
    ) -> Result<Option<GameLoadReport>, String> {
        if !self.save_exists(WORLD_STATE_SAVE_NAME)? {
            return Ok(None);
        }
        self.load_game(WORLD_STATE_SAVE_NAME, registry, world)
            .map(Some)
    }
}

fn find_existing_save(root: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    if !root.exists() {
        return Ok(None);
    }
    let entries = fs::read_dir(root)
        .map_err(|error| format!("could not list {}: {error}", root.display()))?;
    let mut found = None;
    for entry in entries {
        let path = entry
            .map_err(|error| format!("could not read save listing: {error}"))?
            .path();
        let is_save = path.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sav"));
        let stem_matches = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .is_some_and(|stem| stem.eq_ignore_ascii_case(name));
        if is_save && stem_matches {
            if found.is_some() {
                return Err(format!(
                    "multiple save files match '{name}' when ignoring letter case"
                ));
            }
            found = Some(path);
        }
    }
    Ok(found)
}

fn default_save_root() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let data_root = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "APPDATA is not set; Game3D saves cannot be located".to_string())?;

    #[cfg(not(windows))]
    let data_root = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
        })
        .ok_or_else(|| "no user data directory is available for Game3D saves".to_string())?;

    Ok(data_root.join("MilkToastTaco").join("saves3d"))
}

/// Accept only portable, path-safe save names and reject Windows device names.
pub fn validate_save_name(name: &str) -> Result<String, String> {
    let clean = name.trim();
    if clean.is_empty() {
        return Err("save name cannot be empty".to_string());
    }
    if clean.chars().count() > MAX_SAVE_NAME_LENGTH {
        return Err(format!(
            "save name cannot be longer than {MAX_SAVE_NAME_LENGTH} characters"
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
        return Err("that name is reserved by Windows".to_string());
    }
    Ok(clean.to_string())
}

#[derive(Default)]
struct RestoreReport {
    restored: usize,
    warnings: Vec<String>,
}

/// Result summary returned after restoring a save.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameLoadReport {
    pub display_name: String,
    pub restored_systems: usize,
    pub warnings: Vec<String>,
}

struct ParsedSave {
    name: String,
    states: BTreeMap<String, Value>,
}

fn serialize_save(name: &str, states: &BTreeMap<String, Value>) -> String {
    let saved_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<game3d_save name=\"{}\" version=\"{SAVE_VERSION}\" saved_at=\"{saved_at}\">\n  <systems>\n",
        mtt_game::engine::engine_save_codec::xml_escape(name)
    );
    for (key, state) in states {
        for (index, line) in value_to_xml("system", Some(key), state).lines().enumerate() {
            if index == 0 {
                xml.push_str("    ");
            } else {
                xml.push_str("\n    ");
            }
            xml.push_str(line);
        }
        xml.push('\n');
    }
    xml.push_str("  </systems>\n</game3d_save>\n");
    xml
}

fn parse_save(text: &str) -> Result<ParsedSave, String> {
    let document = roxmltree::Document::parse(text)
        .map_err(|error| format!("save file is not valid XML: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name("game3d_save") {
        return Err("save file has an unexpected root element".to_string());
    }
    let name = root.attribute("name").unwrap_or("Unknown save").to_string();
    let version = root
        .attribute("version")
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or_default();
    if version != SAVE_VERSION {
        crate::logging::warning(
            "save",
            &format!("save uses format version {version}; current version is {SAVE_VERSION}"),
        );
    }
    let mut states = BTreeMap::new();
    if let Some(systems) = root
        .children()
        .find(|child| child.is_element() && child.has_tag_name("systems"))
    {
        for node in systems
            .children()
            .filter(|child| child.is_element() && child.has_tag_name("system"))
        {
            match system_element_to_pair(node) {
                Ok((key, state)) => {
                    states.insert(key, state);
                }
                Err(error) => crate::logging::warning("save", &error),
            }
        }
    }
    Ok(ParsedSave { name, states })
}

#[derive(Resource, Default)]
pub(crate) struct SaveGameMenu {
    pending: Option<WorldSaveOperation>,
    status: Option<(bool, String)>,
}

enum WorldSaveOperation {
    Save,
    ReturnToLauncher,
}

impl SaveGameMenu {
    pub(crate) fn draw(
        &mut self,
        ui: &mut egui::Ui,
        identity: Option<&crate::world_identity::WorldIdentity>,
    ) {
        ui.heading("World");
        if let Some(identity) = identity {
            ui.label(format!("Current world: {}", identity.display_name));
        } else {
            ui.label("World progress is stored together with its terrain.");
        }
        ui.label("Worlds save automatically every minute and when you close the game.");
        ui.separator();
        if ui.button("Save world now").clicked() {
            self.pending = Some(WorldSaveOperation::Save);
        }
        if identity.is_some() && ui.button("Return to Launcher").clicked() {
            self.pending = Some(WorldSaveOperation::ReturnToLauncher);
        }
        if let Some((success, message)) = &self.status {
            let color = if *success {
                egui::Color32::LIGHT_GREEN
            } else {
                egui::Color32::LIGHT_RED
            };
            ui.colored_label(color, message);
        }
    }
}

/// Register built-in Game3D state providers and world save lifecycle systems.
pub(crate) struct SaveSystemPlugin;

impl Plugin for SaveSystemPlugin {
    fn build(&self, app: &mut App) {
        let mut registry = Game3dSaveRegistry::default();
        let providers: [(&str, SaveFn, LoadFn); 13] = [
            (
                "companies",
                Arc::new(crate::companies::save_state),
                Arc::new(crate::companies::load_state),
            ),
            (
                "fuel_bowser",
                Arc::new(crate::fuel_bowser::save_state),
                Arc::new(crate::fuel_bowser::load_state),
            ),
            (
                "inventory",
                Arc::new(crate::inventory::save_state),
                Arc::new(crate::inventory::load_state),
            ),
            (
                "jobs",
                Arc::new(crate::jobs::save_state),
                Arc::new(crate::jobs::load_state),
            ),
            (
                "multiplayer",
                Arc::new(crate::multiplayer::save_state),
                Arc::new(crate::multiplayer::load_state),
            ),
            (
                "ownership",
                Arc::new(crate::ownership::save_state),
                Arc::new(crate::ownership::load_state),
            ),
            (
                "player",
                Arc::new(crate::player::save_state),
                Arc::new(crate::player::load_state),
            ),
            (
                "player_stats",
                Arc::new(crate::player_stats::save_state),
                Arc::new(crate::player_stats::load_state),
            ),
            ("time", Arc::new(save_time), Arc::new(load_time)),
            (
                "vehicle",
                Arc::new(crate::vehicle::save_state),
                Arc::new(crate::vehicle::load_state),
            ),
            (
                "trailers",
                Arc::new(crate::trailer::save_state),
                Arc::new(crate::trailer::load_state),
            ),
            (
                "wires",
                Arc::new(crate::wires::save_state),
                Arc::new(crate::wires::load_state),
            ),
            (
                "wallet",
                Arc::new(crate::wallet::save_state),
                Arc::new(crate::wallet::load_state),
            ),
        ];
        for (key, save, load) in providers {
            if let Err(error) = registry.register(
                key,
                move |world| save(world),
                move |world, state| load(world, state),
            ) {
                crate::logging::warning("save", &error);
            }
        }

        let manager = if let Some(identity) = app
            .world()
            .get_resource::<crate::world_identity::WorldIdentity>()
        {
            Game3dSaveManager::new(identity.directory.clone())
        } else {
            let mut manager = Game3dSaveManager::from_environment();
            if let Some(settings) = app
                .world()
                .get_resource::<crate::world_terrain::WorldTerrainSettings>()
                .filter(|settings| settings.enabled)
            {
                if let Some(root) = &mut manager.root {
                    *root = root.join(world_save_folder(settings));
                }
            }
            manager
        };
        app.insert_resource(registry)
            .insert_resource(manager)
            .init_resource::<SaveGameMenu>()
            .init_resource::<AutoSaveTimer>()
            .add_systems(PostStartup, load_world_state)
            .add_systems(
                Update,
                (
                    process_save_operation,
                    autosave_world_state,
                    save_world_on_exit,
                ),
            );
    }
}

fn world_save_folder(settings: &crate::world_terrain::WorldTerrainSettings) -> String {
    if settings.procedural
        && crate::world_terrain::default_world_dir().is_ok_and(|dir| dir == settings.world_dir)
        && settings.center == crate::world_chunks::ChunkCoord::new(0, 0)
    {
        return "expandable_world".to_string();
    }
    let path = if settings.world_dir.is_absolute() {
        settings.world_dir.clone()
    } else {
        std::env::current_dir()
            .unwrap_or_default()
            .join(&settings.world_dir)
    };
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in path.to_string_lossy().as_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    format!(
        "world_{hash:016x}_{}_{}",
        settings.center.x, settings.center.z
    )
}

fn save_time(world: &World) -> Result<Value, String> {
    let clock = world
        .get_resource::<crate::game_time::GameTime>()
        .ok_or_else(|| "world clock is not initialized".to_string())?;
    Ok(serde_json::json!({
        "hours": clock.hours,
        "running": clock.running,
        "day_length_seconds": clock.day_length_seconds,
        "total_days": clock.total_days,
    }))
}

fn load_time(world: &mut World, state: &Value) -> Result<(), String> {
    let mut clock = world
        .get_resource_mut::<crate::game_time::GameTime>()
        .ok_or_else(|| "world clock is not initialized".to_string())?;
    crate::game_time::normalize_saved_time(&mut clock, state);
    Ok(())
}

fn load_world_state(world: &mut World) {
    if world
        .get_resource::<crate::multiplayer::MultiplayerSession>()
        .is_some_and(|session| session.is_client())
    {
        return;
    }
    let manager = world.resource::<Game3dSaveManager>().clone();
    let registry = world.resource::<Game3dSaveRegistry>().clone();
    match manager.load_world(&registry, world) {
        Ok(Some(report)) if !report.warnings.is_empty() => {
            for warning in report.warnings {
                crate::logging::warning("save", &warning);
            }
        }
        Ok(_) => {}
        Err(error) => crate::logging::warning("save", &error),
    }
}

fn process_save_operation(world: &mut World) {
    if world
        .get_resource::<crate::multiplayer::MultiplayerSession>()
        .is_some_and(|session| session.is_client())
    {
        if let Some(mut menu) = world.get_resource_mut::<SaveGameMenu>() {
            menu.pending = None;
        }
        return;
    }
    let operation = world
        .get_resource_mut::<SaveGameMenu>()
        .and_then(|mut menu| menu.pending.take());
    let Some(operation) = operation else {
        return;
    };

    let manager = world.resource::<Game3dSaveManager>().clone();
    match operation {
        WorldSaveOperation::Save => {
            let registry = world.resource::<Game3dSaveRegistry>().clone();
            let result = manager.save_world(&registry, world);
            let mut menu = world.resource_mut::<SaveGameMenu>();
            match result {
                Ok(_) => {
                    menu.status = Some((true, "World saved.".to_string()));
                }
                Err(error) => menu.status = Some((false, error)),
            }
        }
        WorldSaveOperation::ReturnToLauncher => {
            if world
                .get_resource::<crate::world_identity::WorldIdentity>()
                .is_some()
            {
                let registry = world.resource::<Game3dSaveRegistry>().clone();
                match manager.save_world(&registry, world) {
                    Ok(_) => {
                        world.write_message(AppExit::Success);
                    }
                    Err(error) => {
                        world.resource_mut::<SaveGameMenu>().status = Some((false, error));
                    }
                }
            }
        }
    }
}

fn autosave_world_state(world: &mut World) {
    if world
        .get_resource::<crate::multiplayer::MultiplayerSession>()
        .is_some_and(|session| session.is_client())
    {
        return;
    }
    let delta_secs = world.resource::<Time>().delta_secs();
    let configuration = *world.resource::<crate::configuration::GameConfiguration>();
    let should_save = {
        let mut timer = world.resource_mut::<AutoSaveTimer>();
        autosave_due(&mut timer.elapsed, delta_secs, &configuration)
    };
    if !should_save {
        return;
    }

    let manager = world.resource::<Game3dSaveManager>().clone();
    let registry = world.resource::<Game3dSaveRegistry>().clone();
    match manager.save_world(&registry, world) {
        Ok(_) => {
            let mut notifications =
                world.resource_mut::<crate::notifications::NotificationCenter>();
            notify_autosave_success(&configuration, &mut notifications);
        }
        Err(error) => crate::logging::warning("save", &error),
    }
}

fn autosave_due(
    elapsed: &mut f32,
    delta_secs: f32,
    configuration: &crate::configuration::GameConfiguration,
) -> bool {
    if !configuration.auto_save_enabled {
        *elapsed = 0.0;
        return false;
    }

    *elapsed += delta_secs;
    if *elapsed < configuration.auto_save_interval_seconds as f32 {
        return false;
    }
    *elapsed = 0.0;
    true
}

fn notify_autosave_success(
    configuration: &crate::configuration::GameConfiguration,
    notifications: &mut crate::notifications::NotificationCenter,
) {
    if configuration.auto_save_notifications_enabled {
        notifications.notify_with_level(
            crate::notifications::NotificationLevel::Success,
            "World auto-saved.",
        );
    }
}

fn save_world_on_exit(
    mut close_requests: MessageReader<WindowCloseRequested>,
    mut app_exits: MessageReader<AppExit>,
    multiplayer: Option<Res<crate::multiplayer::MultiplayerSession>>,
    manager: Res<Game3dSaveManager>,
    registry: Res<Game3dSaveRegistry>,
    world: &World,
) {
    if multiplayer
        .as_ref()
        .is_some_and(|session| session.is_client())
    {
        return;
    }
    let closing_window = close_requests.read().next().is_some();
    let exiting_app = app_exits.read().next().is_some();
    if !closing_window && !exiting_app {
        return;
    }
    if let Err(error) = manager.save_world(&registry, world) {
        crate::logging::error("save", &format!("could not save world on exit: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periodic_autosave_uses_configured_interval_and_can_be_disabled() {
        let mut configuration = crate::configuration::GameConfiguration {
            auto_save_interval_seconds: 15,
            ..default()
        };
        let mut elapsed = 0.0;

        assert!(!autosave_due(&mut elapsed, 14.0, &configuration));
        assert!(autosave_due(&mut elapsed, 1.0, &configuration));

        configuration.auto_save_enabled = false;
        elapsed = 14.0;
        assert!(!autosave_due(&mut elapsed, 30.0, &configuration));
        assert_eq!(elapsed, 0.0);

        configuration.auto_save_enabled = true;
        assert!(!autosave_due(&mut elapsed, 14.0, &configuration));
        assert!(autosave_due(&mut elapsed, 1.0, &configuration));
    }

    #[test]
    fn autosave_notification_respects_configuration() {
        let configuration = crate::configuration::GameConfiguration::default();
        let mut notifications = crate::notifications::NotificationCenter::default();

        notify_autosave_success(&configuration, &mut notifications);
        assert!(notifications.contains_message("World auto-saved."));

        let configuration = crate::configuration::GameConfiguration {
            auto_save_notifications_enabled: false,
            ..configuration
        };
        let mut notifications = crate::notifications::NotificationCenter::default();
        notify_autosave_success(&configuration, &mut notifications);
        assert!(!notifications.contains_message("World auto-saved."));
    }

    #[test]
    fn custom_world_save_folders_separate_origins_and_world_directories() {
        let settings = crate::world_terrain::WorldTerrainSettings {
            enabled: true,
            world_dir: PathBuf::from("first-world"),
            center: crate::world_chunks::ChunkCoord::new(0, 0),
            ..default()
        };
        let mut other = settings.clone();
        other.center = crate::world_chunks::ChunkCoord::new(1, 0);
        assert_ne!(world_save_folder(&settings), world_save_folder(&other));
        other.center = settings.center;
        other.world_dir = PathBuf::from("second-world");
        assert_ne!(world_save_folder(&settings), world_save_folder(&other));
    }
    use crate::game_time::GameTime;

    #[derive(Resource, Default)]
    struct Counter(i64);

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("mtt-game3d-{label}-{}-{nonce}", std::process::id()))
    }

    fn counter_registry() -> Game3dSaveRegistry {
        let mut registry = Game3dSaveRegistry::default();
        registry
            .register(
                "counter",
                |world| {
                    Ok(serde_json::json!(
                        world.get_resource::<Counter>().ok_or("counter missing")?.0
                    ))
                },
                |world, state| {
                    world
                        .get_resource_mut::<Counter>()
                        .ok_or("counter missing")?
                        .0 = state.as_i64().ok_or("counter state is not an integer")?;
                    Ok(())
                },
            )
            .unwrap();
        registry
    }

    #[test]
    fn time_provider_round_trips_calendar_and_loads_legacy_clock_state() {
        let mut world = World::new();
        world.insert_resource(GameTime {
            hours: 18.5,
            running: false,
            day_length_seconds: 900.0,
            total_days: 391,
        });

        let saved = save_time(&world).unwrap();
        assert_eq!(saved["total_days"], 391);
        world.insert_resource(GameTime::default());
        load_time(&mut world, &saved).unwrap();
        let restored = *world.resource::<GameTime>();
        assert_eq!(restored.total_days, 391);
        assert_eq!(restored.hours, 18.5);
        assert!(!restored.running);
        assert_eq!(restored.day_length_seconds, 900.0);
        load_time(&mut world, &serde_json::json!({"hours": 8.0})).unwrap();
        assert_eq!(world.resource::<GameTime>().total_days, 0);
        assert_eq!(
            world.resource::<GameTime>().date_time().date_label(),
            "Year 1, Month 1, Day 1"
        );
    }

    #[test]
    fn save_names_reject_paths_and_reserved_device_names() {
        assert_eq!(validate_save_name("  My Save_2  ").unwrap(), "My Save_2");
        assert!(validate_save_name("../save").is_err());
        assert!(validate_save_name("CON").is_err());
        assert!(validate_save_name("Save!").is_err());
        assert!(validate_save_name("").is_err());
    }

    #[test]
    fn provider_keys_are_unique_and_unknown_save_sections_are_skipped() {
        let mut registry = counter_registry();
        assert!(registry
            .register("counter", |_| Ok(Value::Null), |_, _| Ok(()))
            .is_err());
        assert!(registry
            .register("bad/key", |_| Ok(Value::Null), |_, _| Ok(()))
            .is_err());

        let mut world = World::new();
        world.insert_resource(Counter(0));
        let states = BTreeMap::from([
            ("counter".to_string(), Value::from(9)),
            ("future_system".to_string(), Value::Null),
        ]);
        let report = registry.restore_states(&mut world, &states);

        assert_eq!(world.resource::<Counter>().0, 9);
        assert_eq!(report.restored, 1);
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("future_system"));
    }

    #[test]
    fn named_saves_round_trip_and_are_discovered() {
        let root = temp_dir("roundtrip");
        let manager = Game3dSaveManager::new(&root);
        let registry = counter_registry();
        let mut world = World::new();
        world.insert_resource(Counter(42));

        assert!(!manager.save_exists("First Save").unwrap());
        manager
            .save_game("First Save", false, &registry, &world)
            .unwrap();
        assert!(manager.save_exists("first save").unwrap());
        let path = root.join("First Save.sav");
        assert!(path.is_file());
        assert_eq!(manager.list_saves().unwrap()[0].display_name, "First Save");
        world.resource_mut::<Counter>().0 = 0;
        let report = manager
            .load_game("First Save", &registry, &mut world)
            .unwrap();

        assert_eq!(world.resource::<Counter>().0, 42);
        assert_eq!(report.restored_systems, 1);
        assert!(manager
            .save_game("First Save", false, &registry, &world)
            .is_err());
        manager
            .save_game("First Save", true, &registry, &world)
            .unwrap();

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unified_world_state_round_trips_without_named_save_selection() {
        let root = temp_dir("world-state");
        let manager = Game3dSaveManager::new(&root);
        let registry = counter_registry();
        let mut world = World::new();
        world.insert_resource(Counter(42));

        assert!(manager.load_world(&registry, &mut world).unwrap().is_none());
        manager.save_world(&registry, &world).unwrap();
        assert!(root.join("world_state.sav").is_file());
        world.resource_mut::<Counter>().0 = 0;
        let report = manager.load_world(&registry, &mut world).unwrap().unwrap();

        assert_eq!(world.resource::<Counter>().0, 42);
        assert_eq!(report.restored_systems, 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uppercase_save_extensions_are_discovered_and_loaded() {
        let root = temp_dir("uppercase");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("First Save.SAV"),
            serialize_save(
                "First Save",
                &BTreeMap::from([("counter".to_string(), Value::from(7))]),
            ),
        )
        .unwrap();
        let manager = Game3dSaveManager::new(&root);
        let registry = counter_registry();
        let mut world = World::new();
        world.insert_resource(Counter(0));

        let saves = manager.list_saves().unwrap();
        assert_eq!(saves.len(), 1);
        manager
            .load_game("First Save", &registry, &mut world)
            .unwrap();

        assert_eq!(world.resource::<Counter>().0, 7);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn corrupt_save_is_still_discovered_and_reports_an_error_on_load() {
        let root = temp_dir("corrupt");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("Broken.sav"), "<not-a-save").unwrap();
        let manager = Game3dSaveManager::new(&root);

        let saves = manager.list_saves().unwrap();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].file_name, "Broken");
        assert!(manager
            .load_game("Broken", &Game3dSaveRegistry::default(), &mut World::new())
            .is_err());

        fs::remove_dir_all(root).unwrap();
    }
}
