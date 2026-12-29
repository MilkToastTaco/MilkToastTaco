use eframe::egui;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

// Python backend bridge (JSONL stdio). Allowed dead code until the
// launcher UI actually opens a BackendBridge connection.
#[allow(dead_code)]
mod bridge;
// Patch notes loader (docs/patch_notes/DD_MM_YYYY.md -> formatted UI).
mod patch_notes;
// Plugin system backend (data/plugins/<official|community>/*/plugin.xml).
mod plugins;
// Shared theme catalog plus the Launcher-specific egui adapter.
mod theme_ui;
// Shared, game-independent mod discovery (per-user folders and ZIP archives).
use mtt_modding as modding;
mod tools;
mod worlds;

const MAX_PROFILES: usize = 20;
const MAX_PROFILE_NAME_LEN: usize = 32;
// One profile = one save. The profile folder holds exactly one save file
// (saves/profile_<id>/save.xml) — there are no save slots to pick from, so
// "which save?" never comes up in the launcher.
const PROFILE_SAVE_FILE_NAME: &str = "save.xml";
// The old slot layout (saves/profile_<id>/game_saves/game_save_<N>/save.xml).
// Only read by the one-time migration below.
const LEGACY_GAME_SAVES_DIR_NAME: &str = "game_saves";
const LEGACY_GAME_SAVE_PREFIX: &str = "game_save_";
// Per-profile folders: saves/profile_1/ ... saves/profile_20/, each with profile.xml.
// Active selection lives outside those folders so future game saves can use them freely.
const LEGACY_PROFILES_REL_PATH: &str = "saves/configuration/launcher_profiles.xml";
const ACTIVE_PROFILE_REL_PATH: &str = "saves/active_profile.xml";
const PROFILE_FILE_NAME: &str = "profile.xml";

/// Flags that keep the Windows terminal attached (e.g. `mtt_launcher --dev`).
/// Checked before the GUI starts so there is no extra parsing dependency.
fn console_flag_present(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter().any(|a| {
        matches!(
            a.as_str(),
            "--dev" | "-d" | "--console" | "--show-console" | "--terminal"
        )
    })
}

#[cfg(windows)]
fn detach_windows_console_unless_dev() {
    if console_flag_present(std::env::args()) {
        return;
    }
    // SAFETY: FreeConsole takes no args and is always safe to call; it fails
    // harmlessly (returns 0) when there is no console to detach from.
    unsafe {
        FreeConsole();
    }
}

#[cfg(not(windows))]
fn detach_windows_console_unless_dev() {}

#[cfg(windows)]
extern "system" {
    fn FreeConsole() -> i32;
}

fn prepare_child_process(command: &mut Command) {
    #[cfg(windows)]
    if !console_flag_present(std::env::args()) {
        // FreeConsole invalidates inherited console handles; do not pass them
        // to children unless the launcher kept its developer console.
        use std::process::Stdio;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn main() -> eframe::Result<()> {
    if let Err(error) = mtt_logging::init_tracing("Launcher") {
        let detail = format!("Could not initialize diagnostic logging: {error}");
        if let Err(write_error) = mtt_logging::record("Launcher", "Error", "startup", &detail) {
            eprintln!("{detail}; could not write log.md: {write_error}");
        }
    }
    // On Windows the launcher is a console-subsystem exe, so double-clicking
    // it would pop a terminal. Detach right away unless the user asked for
    // a terminal with --dev (or aliases below). FreeConsole() is used instead
    // of hiding the window so launching from an existing terminal leaves that
    // terminal visible and just detaches the GUI from it.
    detach_windows_console_unless_dev();
    // Fixed-size, non-resizable / non-maximizable window.
    // Width slimmed ~15%: 720 -> 612. Height unchanged.
    let window_size = [612.0, 580.0];
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window_size)
            .with_min_inner_size(window_size)
            .with_max_inner_size(window_size)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_maximized(false)
            .with_title("Milk Toast Taco - Launcher"),
        ..Default::default()
    };

    eframe::run_native(
        "Milk Toast Taco",
        options,
        Box::new(|cc| Box::new(LauncherApp::new(cc))),
    )
}

#[derive(PartialEq)]
enum ActiveView {
    Home,
    ModRepo,
    Plugins,
    Tools,
    Options,
    PatchNotes,
}

/// Plugin Browser tab: Official (ships with the game) vs Community
/// (third-party downloads — empty until the browser gains downloads).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum PluginBrowserTab {
    #[default]
    Official,
    Community,
}

impl PluginBrowserTab {
    fn label(self) -> &'static str {
        match self {
            PluginBrowserTab::Official => "Official",
            PluginBrowserTab::Community => "Community",
        }
    }
}

#[derive(Clone, Debug)]
struct LauncherProfile {
    id: u8, // 1..=20
    name: String,
    /// Seconds since Unix epoch at creation (0 = unknown, e.g. migrated).
    created_unix: u64,
    /// The profile's one save (None = nothing saved into it yet).
    save: Option<ProfileSaveInfo>,
}

/// What the launcher knows about a profile's single save file.
#[derive(Clone, Debug)]
struct ProfileSaveInfo {
    /// Display name stored in the save (falls back to the profile name).
    name: String,
    /// Seconds since Unix epoch (0 = unknown).
    created_unix: u64,
    /// Save file size in bytes (0 = empty).
    size_bytes: u64,
    /// True when the file exists but its header can't be read.
    unreadable: bool,
}

struct LauncherApp {
    active_view: ActiveView,
    status_message: String,
    status_details: Option<String>,
    // --- Game options (backed by main_config.xml) ---
    has_numpad: bool,
    mods_enabled: bool,
    multiplayer_enabled: bool,
    controller_enabled: bool,
    send_crash_reports: bool,
    graphics_mode: GraphicsMode,
    simulation_mode: SimulationMode,
    automatic_updates: bool,
    ford_early_warning: bool,
    rubberduck_anticheat: bool,
    offline_mode: bool,
    third_party_mod_repos: bool,
    automatic_save_backups: bool,
    options_error: String,
    logo_texture: Option<egui::TextureHandle>,
    // --- Profiles (one profile = one save) ---
    profiles: Vec<LauncherProfile>,
    active_profile_id: Option<u8>,
    show_profile_menu: bool,
    new_profile_name: String,
    profile_error: String,
    /// Profile currently being renamed in the profile menu (None = not renaming).
    renaming_profile_id: Option<u8>,
    rename_profile_name: String,
    show_game3d_world_menu: bool,
    show_game3d_multiplayer_menu: bool,
    game3d_world_profile_id: Option<u8>,
    game3d_multiplayer_profile_id: Option<u8>,
    game3d_worlds: Vec<worlds::WorldEntry>,
    game3d_lan_games: Vec<mtt_multiplayer::DiscoveredGame>,
    game3d_lan_scan: Option<Receiver<Result<Vec<mtt_multiplayer::DiscoveredGame>, String>>>,
    game3d_lan_scan_running: bool,
    game3d_lan_status: String,
    pending_world_delete: Option<worlds::WorldEntry>,
    new_game3d_world_name: String,
    game3d_world_error: String,
    // --- Shared Launcher + Game3D theme selection ---
    theme_catalog: mtt_theme::ThemeCatalog,
    show_theme_menu: bool,
    theme_error: String,
    // --- Patch notes (docs/patch_notes/DD_MM_YYYY.md, newest first) ---
    patch_notes: Vec<patch_notes::PatchNote>,
    patch_notes_error: String,
    patch_notes_dir: String,
    // --- Plugins (data/plugins/<official|community>/*/plugin.xml) ---
    plugins: Vec<plugins::PluginInfo>,
    plugins_warnings: Vec<String>,
    show_plugin_browser: bool,
    plugin_browser_tab: PluginBrowserTab,
    plugin_search: String,
    // --- Local MTT mods (%APPDATA%/MilkToastTaco/mods/) ---
    installed_mods: Vec<modding::InstalledMod>,
    mods_warnings: Vec<String>,
    mods_directory: String,
    show_mod_repo_window: bool,
    mod_repo_search: String,
    pending_mod_uninstall: Option<modding::InstalledMod>,
    fs_mods: Vec<modding::non_native::FarmingSimulatorMod>,
    fs_mods_warnings: Vec<String>,
    fs_mods_directory: String,
    show_vehicle_creator: bool,
    vehicle_creator: tools::VehicleCreatorState,
    show_vector_art: bool,
    vector_art: tools::VectorArtState,
}

impl Default for LauncherApp {
    fn default() -> Self {
        Self {
            active_view: ActiveView::Home,
            status_message: "Ready to launch!".to_string(),
            status_details: None,
            has_numpad: true,
            mods_enabled: true,
            multiplayer_enabled: true,
            controller_enabled: true,
            send_crash_reports: true,
            graphics_mode: GraphicsMode::High,
            simulation_mode: SimulationMode::High,
            automatic_updates: true,
            ford_early_warning: false,
            rubberduck_anticheat: false,
            offline_mode: false,
            third_party_mod_repos: false,
            automatic_save_backups: true,
            options_error: String::new(),
            logo_texture: None,
            profiles: Vec::new(),
            active_profile_id: None,
            show_profile_menu: false,
            new_profile_name: String::new(),
            profile_error: String::new(),
            renaming_profile_id: None,
            rename_profile_name: String::new(),
            show_game3d_world_menu: false,
            show_game3d_multiplayer_menu: false,
            game3d_world_profile_id: None,
            game3d_multiplayer_profile_id: None,
            game3d_worlds: Vec::new(),
            game3d_lan_games: Vec::new(),
            game3d_lan_scan: None,
            game3d_lan_scan_running: false,
            game3d_lan_status: "Search your local network for hosted worlds.".to_string(),
            pending_world_delete: None,
            new_game3d_world_name: String::new(),
            game3d_world_error: String::new(),
            theme_catalog: mtt_theme::ThemeCatalog::default(),
            show_theme_menu: false,
            theme_error: String::new(),
            patch_notes: Vec::new(),
            patch_notes_error: String::new(),
            patch_notes_dir: String::new(),
            plugins: Vec::new(),
            plugins_warnings: Vec::new(),
            show_plugin_browser: false,
            plugin_browser_tab: PluginBrowserTab::Official,
            plugin_search: String::new(),
            installed_mods: Vec::new(),
            mods_warnings: Vec::new(),
            mods_directory: String::new(),
            show_mod_repo_window: false,
            mod_repo_search: String::new(),
            pending_mod_uninstall: None,
            fs_mods: Vec::new(),
            fs_mods_warnings: Vec::new(),
            fs_mods_directory: String::new(),
            show_vehicle_creator: false,
            vehicle_creator: tools::VehicleCreatorState::default(),
            show_vector_art: false,
            vector_art: tools::VectorArtState::default(),
        }
    }
}

impl LauncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::default();
        app.logo_texture = load_logo_texture(&cc.egui_ctx);
        match mtt_theme::ThemeCatalog::load() {
            Ok(catalog) => app.theme_catalog = catalog,
            Err(error) => app.theme_error = error,
        }
        let (profiles, active_id) = load_launcher_profiles();
        app.profiles = profiles;
        app.active_profile_id = active_id;
        // If the saved active id no longer exists, clear it.
        if let Some(id) = app.active_profile_id {
            if !app.profiles.iter().any(|p| p.id == id) {
                app.active_profile_id = None;
            }
        }
        app.refresh_patch_notes();
        // Load real options from main_config.xml (falls back to defaults
        // above when the file is missing/corrupt — same as the old Python
        // launcher's load_main_config behaviour).
        let config = load_main_config();
        app.has_numpad = config.has_numpad;
        app.mods_enabled = config.mods_enabled;
        app.multiplayer_enabled = config.multiplayer_enabled;
        app.controller_enabled = config.controller_enabled;
        app.send_crash_reports = config.send_crash_reports;
        app.graphics_mode = config.graphics_mode;
        app.simulation_mode = config.simulation_mode;
        app.automatic_updates = config.automatic_updates;
        app.ford_early_warning = config.ford_early_warning;
        app.rubberduck_anticheat = config.rubberduck_anticheat;
        app.offline_mode = config.offline_mode;
        app.third_party_mod_repos = config.third_party_mod_repos;
        app.automatic_save_backups = config.automatic_save_backups;
        app.refresh_plugins();
        app.refresh_mods();
        app
    }

    // --- Plugins (data/plugins/<official|community>/*/plugin.xml) ---

    /// (Re)scan installed plugins + state into the cached view model.
    /// Never fails visibly: problems land in `plugins_warnings`/status.
    fn refresh_plugins(&mut self) {
        let root = game_root();
        let (list, warnings) = plugins::scan_plugins(&root);
        self.plugins = list;
        self.plugins_warnings = warnings;
    }

    /// Flip one plugin's enabled flag, persist, and rescan state.
    fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        match plugins::set_plugin_enabled(&game_root(), id, enabled) {
            Ok(_) => {
                if let Some(p) = self.plugins.iter_mut().find(|p| p.manifest.id == id) {
                    p.enabled = enabled;
                }
                self.status_message = format!(
                    "Plugin '{}' {}.",
                    id,
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            Err(e) => {
                self.status_message = format!("Failed to save plugin state: {}", e);
            }
        }
    }

    fn plugin_enabled_count(&self) -> usize {
        self.plugins.iter().filter(|p| p.enabled).count()
    }

    /// Case-insensitive search across id/name/author/description.
    fn plugin_matches_search(plugin: &plugins::PluginInfo, needle: &str) -> bool {
        if needle.is_empty() {
            return true;
        }
        let hay = format!(
            "{} {} {} {}",
            plugin.manifest.id,
            plugin.manifest.name,
            plugin.manifest.author,
            plugin.manifest.description
        )
        .to_lowercase();
        hay.contains(needle)
    }

    /// Scan locally installed mods and keep per-entry problems visible.
    fn refresh_mods(&mut self) {
        match modding::mods_dir() {
            Ok(directory) => {
                let (mods, warnings) = modding::scan_mods(&directory);
                self.installed_mods = mods;
                self.mods_warnings = warnings;
                self.mods_directory = directory.display().to_string();
            }
            Err(error) => {
                self.installed_mods.clear();
                self.mods_warnings = vec![format!("cannot locate user mods directory: {error}")];
                self.mods_directory.clear();
            }
        }
        match modding::non_native::fs_mods_dir() {
            Ok(directory) => {
                let (mods, warnings) = modding::non_native::scan_fs_mods(&directory);
                self.fs_mods = mods;
                self.fs_mods_warnings = warnings;
                self.fs_mods_directory = directory.display().to_string();
            }
            Err(error) => {
                self.fs_mods.clear();
                self.fs_mods_warnings = vec![format!("cannot locate FS mods directory: {error}")];
                self.fs_mods_directory.clear();
            }
        }
    }

    fn set_installed_mod_enabled(&mut self, installed_mod: &modding::InstalledMod, enabled: bool) {
        let directory = match modding::mods_dir() {
            Ok(directory) => directory,
            Err(error) => {
                self.status_message = format!("Could not locate the MTT mods folder: {error}");
                return;
            }
        };
        match modding::set_mod_enabled(&directory, installed_mod, enabled) {
            Ok(()) => {
                self.refresh_mods();
                self.status_message = format!(
                    "Mod '{}' {}.",
                    installed_mod.manifest.name,
                    if enabled { "enabled" } else { "disabled" }
                );
            }
            Err(error) => {
                self.status_message = format!(
                    "Could not {} mod '{}': {error}",
                    if enabled { "enable" } else { "disable" },
                    installed_mod.manifest.name
                );
            }
        }
    }

    fn uninstall_installed_mod(&mut self, installed_mod: &modding::InstalledMod) {
        let directory = match modding::mods_dir() {
            Ok(directory) => directory,
            Err(error) => {
                self.status_message = format!("Could not locate the MTT mods folder: {error}");
                return;
            }
        };
        match modding::uninstall_mod(&directory, installed_mod) {
            Ok(()) => {
                self.refresh_mods();
                self.status_message = format!(
                    "Mod '{}' was moved to the Recycle Bin.",
                    installed_mod.manifest.name
                );
            }
            Err(error) => {
                self.refresh_mods();
                self.status_message = format!(
                    "Could not uninstall mod '{}': {error}",
                    installed_mod.manifest.name
                );
            }
        }
    }

    fn open_mods_folder(&mut self) {
        let directory = match modding::mods_dir() {
            Ok(directory) => directory,
            Err(error) => {
                self.status_message = format!("Could not locate the MTT mods folder: {error}");
                return;
            }
        };
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.status_message = format!("Could not create the MTT mods folder: {error}");
            return;
        }
        #[cfg(target_os = "windows")]
        let mut command = Command::new("explorer");
        #[cfg(target_os = "macos")]
        let mut command = Command::new("open");
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut command = Command::new("xdg-open");
        command.arg(&directory);
        prepare_child_process(&mut command);
        let result = command.spawn();
        match result {
            Ok(_) => self.status_message = "Opened the MTT mods folder.".to_string(),
            Err(error) => {
                self.status_message = format!(
                    "Could not open MTT mods folder '{}': {error}",
                    directory.display()
                );
            }
        }
    }

    /// Persist the current in-memory options to main_config.xml.
    /// Other keys (onboarding_run, main_profile_username) are preserved.
    /// Offline mode wins: it forces automatic updates + multiplayer off.
    fn save_options(&mut self) {
        if self.offline_mode {
            self.automatic_updates = false;
            self.multiplayer_enabled = false;
        }
        let config = MainConfig {
            has_numpad: self.has_numpad,
            mods_enabled: self.mods_enabled,
            multiplayer_enabled: self.multiplayer_enabled,
            controller_enabled: self.controller_enabled,
            send_crash_reports: self.send_crash_reports,
            graphics_mode: self.graphics_mode,
            simulation_mode: self.simulation_mode,
            automatic_updates: self.automatic_updates,
            ford_early_warning: self.ford_early_warning,
            rubberduck_anticheat: self.rubberduck_anticheat,
            offline_mode: self.offline_mode,
            third_party_mod_repos: self.third_party_mod_repos,
            automatic_save_backups: self.automatic_save_backups,
            ..load_main_config()
        };
        match save_main_config(&config) {
            Ok(_) => {
                self.options_error.clear();
            }
            Err(e) => {
                self.options_error =
                    format!("Failed to save {}: {}", main_config_path().display(), e);
            }
        }
    }

    /// Re-read main_config.xml from disk into the Options UI.
    fn reload_options(&mut self) {
        let config = load_main_config();
        self.has_numpad = config.has_numpad;
        self.mods_enabled = config.mods_enabled;
        self.multiplayer_enabled = config.multiplayer_enabled;
        self.controller_enabled = config.controller_enabled;
        self.send_crash_reports = config.send_crash_reports;
        self.graphics_mode = config.graphics_mode;
        self.simulation_mode = config.simulation_mode;
        self.automatic_updates = config.automatic_updates;
        self.ford_early_warning = config.ford_early_warning;
        self.rubberduck_anticheat = config.rubberduck_anticheat;
        self.offline_mode = config.offline_mode;
        self.third_party_mod_repos = config.third_party_mod_repos;
        self.automatic_save_backups = config.automatic_save_backups;
        self.options_error.clear();
    }

    /// (Re)load patch notes from docs/patch_notes/ into the cached view model.
    fn refresh_patch_notes(&mut self) {
        let dir = patch_notes::resolve_dir(&game_root());
        self.patch_notes_dir = dir.display().to_string();
        let (notes, error) = patch_notes::load_patch_notes(&dir);
        self.patch_notes = notes;
        self.patch_notes_error = error.unwrap_or_default();
    }

    /// Open the editor or converter, building the toolkit through Cargo if needed.
    fn launch_modding_toolkit(&mut self, open_converter: bool) {
        let root = game_root();
        let toolkit_binary = find_modding_toolkit_binary(&root);
        let mut command = if let Some(executable) = toolkit_binary.as_ref() {
            Command::new(executable)
        } else {
            let manifest = root.join("Cargo.toml");
            if !manifest.is_file() {
                self.status_message = format!(
                    "Could not find the Modding Toolkit executable or workspace manifest at '{}'.",
                    manifest.display()
                );
                return;
            }
            let mut command = Command::new("cargo");
            command
                .arg("run")
                .arg("--manifest-path")
                .arg(manifest)
                .args(["-p", "mtt_modding_toolkit", "--bin", "mmt", "--"]);
            command
        };
        if open_converter {
            command.arg("--fs-converter");
        }
        command.current_dir(&root);
        prepare_child_process(&mut command);
        match command.spawn() {
            Ok(_) => {
                self.status_message = if open_converter {
                    "MTT Mod Converter launched.".to_string()
                } else {
                    "Mod Editor launched.".to_string()
                };
            }
            Err(error) => {
                let program = toolkit_binary
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "cargo".to_string());
                self.status_details = Some(format!(
                    "Executable: {}\nWorking directory: {}\nError: {}",
                    toolkit_binary
                        .as_deref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "cargo".to_string()),
                    root.display(),
                    error
                ));
                self.status_message = format!("Could not launch {program}: {error}");
            }
        }
    }

    fn open_game3d_world_menu(&mut self) {
        let Some(profile_id) = self.active_profile_id else {
            self.status_message =
                "Create or select a player profile before launching Game3D.".to_string();
            return;
        };
        self.game3d_world_profile_id = Some(profile_id);
        self.new_game3d_world_name.clear();
        self.game3d_world_error.clear();
        self.refresh_game3d_worlds();
        self.show_game3d_world_menu = true;
    }

    fn refresh_game3d_worlds(&mut self) {
        let Some(profile_id) = self.game3d_world_profile_id else {
            return;
        };
        match worlds::list_worlds(profile_id) {
            Ok(entries) => {
                self.game3d_worlds = entries;
                self.game3d_world_error.clear();
            }
            Err(error) => {
                self.game3d_worlds.clear();
                self.game3d_world_error = error;
            }
        }
    }

    /// Spawn the experimental 3D game in the selected Launcher profile world.
    fn launch_experimental_3d(&mut self, world_id: &str) {
        let Some(profile_id) = self.game3d_world_profile_id else {
            self.game3d_world_error = "Select a Launcher profile first.".to_string();
            return;
        };
        let Some(profile_name) = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| profile.name.clone())
        else {
            self.game3d_world_error = "The selected Launcher profile is unavailable.".to_string();
            return;
        };
        if let Err(error) = mtt_multiplayer::validate_player_name(&profile_name) {
            self.game3d_world_error = error;
            return;
        }
        let world = match worlds::load_world(profile_id, world_id) {
            Ok(world) => world,
            Err(error) => {
                self.game3d_world_error = error;
                self.refresh_game3d_worlds();
                return;
            }
        };
        let root = game_root();
        let Some(game_exe) = find_game3d_binary(&root) else {
            let manifest = root.join("game3d").join("Cargo.toml");
            self.status_details = Some(format!(
                "Could not find the Game3D executable beside the launcher or in a Cargo target directory.\nBuild it with: cargo build --manifest-path \"{}\"",
                manifest.display()
            ));
            self.status_message =
                "Could not launch Play 3D (Experimental): the game has not been built.".to_string();
            self.game3d_world_error = self.status_message.clone();
            return;
        };

        let mut command = Command::new(&game_exe);
        command.arg(format!("--profile-id={profile_id}"));
        command.arg(format!("--player-name={profile_name}"));
        command.arg(format!("--world-id={}", world.id));
        // Game3D resolves maps and assets from the repository root.
        command.current_dir(&root);
        prepare_child_process(&mut command);

        match command.spawn() {
            Ok(_) => {
                self.status_message = format!("Launching Game3D world '{}'...", world.display_name);
                self.status_details = None;
                self.show_game3d_world_menu = false;
            }
            Err(error) => {
                self.status_details = Some(format!(
                    "Executable: {}\nWorking directory: {}\nError: {}",
                    game_exe.display(),
                    root.display(),
                    error
                ));
                let program = game_exe
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| game_exe.display().to_string());
                self.status_message = format!("Failed to launch {program}: {error}");
                self.game3d_world_error = self.status_message.clone();
            }
        }
    }

    fn render_game3d_world_menu(&mut self, ctx: &egui::Context) {
        if !self.show_game3d_world_menu {
            self.pending_world_delete = None;
            return;
        }
        let Some(profile_id) = self.game3d_world_profile_id else {
            self.show_game3d_world_menu = false;
            self.pending_world_delete = None;
            return;
        };
        let profile_name = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| format!("Profile #{profile_id}"));
        let worlds = self.game3d_worlds.clone();
        let world_error = self.game3d_world_error.clone();
        let world_name = &mut self.new_game3d_world_name;
        let mut open = true;
        let mut close_requested = false;
        let mut refresh = false;
        let mut selected_world = None;
        let mut delete_requested = None;
        let mut create_name = None;

        egui::Window::new("Choose a Game3D World")
            .id("mtt_game3d_world_picker".into())
            .collapsible(false)
            .resizable(false)
            .default_width(430.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!("Worlds for profile #{profile_id} — {profile_name}"));
                ui.horizontal(|ui| {
                    if ui.button("Refresh").clicked() {
                        refresh = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_requested = true;
                        }
                    });
                });
                ui.separator();
                if worlds.is_empty() {
                    ui.label("No worlds yet. Create one below to get started.");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .show(ui, |ui| {
                            for world in &worlds {
                                ui.horizontal(|ui| {
                                    ui.label(&world.display_name);
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("Play").clicked() {
                                                selected_world = Some(world.id.clone());
                                            }
                                            if ui
                                                .button(
                                                    egui::RichText::new("Delete").color(
                                                        egui::Color32::from_rgb(255, 115, 115),
                                                    ),
                                                )
                                                .clicked()
                                            {
                                                delete_requested = Some(world.clone());
                                            }
                                        },
                                    );
                                });
                                ui.separator();
                            }
                        });
                }
                ui.add_space(8.0);
                ui.heading("Create a World");
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(world_name)
                            .hint_text("World name")
                            .desired_width(220.0),
                    );
                    if ui.button("Create and Play").clicked() {
                        create_name = Some(world_name.trim().to_string());
                    }
                });
                ui.weak("Terrain and game progress are stored together in each world.");
                if !world_error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &world_error);
                }
            });

        self.show_game3d_world_menu = open && !close_requested;
        if !self.show_game3d_world_menu {
            self.pending_world_delete = None;
            return;
        }
        if refresh {
            self.refresh_game3d_worlds();
        }
        if let Some(world_id) = selected_world {
            self.launch_experimental_3d(&world_id);
        } else if let Some(name) = create_name {
            match worlds::create_world(profile_id, &name) {
                Ok(world) => self.launch_experimental_3d(&world.id),
                Err(error) => self.game3d_world_error = error,
            }
        }
        if let Some(world) = delete_requested {
            self.pending_world_delete = Some(world);
        }
        self.render_world_delete_confirmation(ctx, profile_id);
    }

    fn render_world_delete_confirmation(&mut self, ctx: &egui::Context, profile_id: u8) {
        let Some(world) = self.pending_world_delete.clone() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        egui::Window::new("Delete world?")
            .id("mtt_game3d_world_delete_confirmation".into())
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Are you sure you want to delete '{}'?",
                    world.display_name
                ));
                ui.label("This permanently deletes the world and all of its saved progress.");
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("No").clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(
                            egui::RichText::new("Yes, Delete")
                                .color(egui::Color32::from_rgb(255, 115, 115)),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if confirm {
            self.pending_world_delete = None;
            match worlds::delete_world(profile_id, &world.id) {
                Ok(()) => self.refresh_game3d_worlds(),
                Err(error) => self.game3d_world_error = error,
            }
        } else if cancel || !open {
            self.pending_world_delete = None;
        }
    }

    fn active_profile_name(&self) -> Option<String> {
        self.active_profile_id.and_then(|id| {
            self.profiles
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.name.clone())
        })
    }

    fn open_game3d_multiplayer_menu(&mut self) {
        let Some(profile_id) = self.active_profile_id else {
            self.status_message =
                "Create or select a player profile before joining a Game3D LAN world.".to_string();
            return;
        };
        self.game3d_multiplayer_profile_id = Some(profile_id);
        self.game3d_lan_games.clear();
        self.game3d_lan_status = "Search your local network for hosted worlds.".to_string();
        self.show_game3d_multiplayer_menu = true;
        self.refresh_game3d_lan_games();
    }

    fn refresh_game3d_lan_games(&mut self) {
        if self.game3d_lan_scan_running {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        self.game3d_lan_scan = Some(receiver);
        self.game3d_lan_scan_running = true;
        self.game3d_lan_status = "Searching the local network…".to_string();
        match std::thread::Builder::new()
            .name("mtt-lan-browser".to_string())
            .spawn(move || {
                let result = mtt_multiplayer::discover_lan(Duration::from_secs(2));
                let _ = sender.send(result);
            }) {
            Ok(_) => {}
            Err(error) => {
                self.game3d_lan_scan_running = false;
                self.game3d_lan_scan = None;
                self.game3d_lan_status = format!("Could not start LAN discovery: {error}");
            }
        }
    }

    fn poll_game3d_lan_scan(&mut self) {
        let result = self.game3d_lan_scan.as_ref().map(Receiver::try_recv);
        match result {
            Some(Ok(Ok(games))) => {
                self.game3d_lan_scan_running = false;
                self.game3d_lan_status = if games.is_empty() {
                    "No hosted worlds found on your local network.".to_string()
                } else {
                    format!("Found {} hosted world(s).", games.len())
                };
                self.game3d_lan_games = games;
                self.game3d_lan_scan = None;
            }
            Some(Ok(Err(error))) => {
                self.game3d_lan_scan_running = false;
                self.game3d_lan_status = format!("LAN discovery failed: {error}");
                self.game3d_lan_games.clear();
                self.game3d_lan_scan = None;
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.game3d_lan_scan_running = false;
                self.game3d_lan_status =
                    "LAN discovery stopped before returning results.".to_string();
                self.game3d_lan_games.clear();
                self.game3d_lan_scan = None;
            }
            Some(Err(TryRecvError::Empty)) | None => {}
        }
    }

    fn launch_game3d_multiplayer(&mut self, address: SocketAddr, game_name: &str) {
        let Some(profile_id) = self.game3d_multiplayer_profile_id else {
            self.game3d_lan_status = "Select a Launcher profile first.".to_string();
            return;
        };
        let Some(profile_name) = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| profile.name.clone())
        else {
            self.game3d_lan_status = "The selected Launcher profile is unavailable.".to_string();
            return;
        };
        if let Err(error) = mtt_multiplayer::validate_player_name(&profile_name) {
            self.game3d_lan_status = error;
            return;
        }
        let root = game_root();
        let Some(game_exe) = find_game3d_binary(&root) else {
            let manifest = root.join("game3d").join("Cargo.toml");
            self.status_details = Some(format!(
                "Could not find the Game3D executable beside the launcher or in a Cargo target directory.\nBuild it with: cargo build --manifest-path \"{}\"",
                manifest.display()
            ));
            self.status_message =
                "Could not launch Play 3D (Multiplayer): the game has not been built.".to_string();
            self.game3d_lan_status = self.status_message.clone();
            return;
        };

        let mut command = Command::new(&game_exe);
        command.arg(format!("--profile-id={profile_id}"));
        command.arg(format!("--player-name={profile_name}"));
        command.arg(format!("--mp-join={address}"));
        command.current_dir(&root);
        prepare_child_process(&mut command);

        match command.spawn() {
            Ok(_) => {
                self.status_message = format!("Joining Game3D LAN world '{game_name}'...");
                self.status_details = None;
                self.show_game3d_multiplayer_menu = false;
            }
            Err(error) => {
                self.status_details = Some(format!(
                    "Executable: {}\nWorking directory: {}\nError: {}",
                    game_exe.display(),
                    root.display(),
                    error
                ));
                let program = game_exe
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| game_exe.display().to_string());
                self.status_message = format!("Failed to launch {program}: {error}");
                self.game3d_lan_status = self.status_message.clone();
            }
        }
    }

    fn render_game3d_multiplayer_menu(&mut self, ctx: &egui::Context) {
        self.poll_game3d_lan_scan();
        if !self.show_game3d_multiplayer_menu {
            return;
        }
        let Some(profile_id) = self.game3d_multiplayer_profile_id else {
            self.show_game3d_multiplayer_menu = false;
            return;
        };
        let profile_name = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .map(|profile| profile.name.clone())
            .unwrap_or_else(|| format!("Profile #{profile_id}"));
        let games = self.game3d_lan_games.clone();
        let status = self.game3d_lan_status.clone();
        let mut open = true;
        let mut close_requested = false;
        let mut refresh = false;
        let mut selected_game = None;

        egui::Window::new("Play 3D (Multiplayer)")
            .id("mtt_game3d_multiplayer_browser".into())
            .collapsible(false)
            .resizable(false)
            .default_width(500.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!("Joining as {profile_name}"));
                ui.horizontal(|ui| {
                    if ui.button("Refresh").clicked() {
                        refresh = true;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Close").clicked() {
                            close_requested = true;
                        }
                    });
                });
                ui.separator();
                if !games.is_empty() {
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            for game in &games {
                                let advertisement = &game.advertisement;
                                ui.group(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                egui::RichText::new(&advertisement.game_name)
                                                    .strong(),
                                            );
                                            ui.label(format!(
                                                "Host: {} · World: {}",
                                                advertisement.host_name, advertisement.world_name
                                            ));
                                            ui.label(format!(
                                                "Players: {} / {} · {}",
                                                advertisement.current_players,
                                                advertisement.max_players,
                                                game.address
                                            ));
                                        });
                                        let compatible = advertisement.protocol_version
                                            == mtt_multiplayer::PROTOCOL_VERSION;
                                        let has_room = advertisement.current_players
                                            < advertisement.max_players;
                                        let button = if compatible {
                                            "Join"
                                        } else {
                                            "Incompatible version"
                                        };
                                        if ui
                                            .add_enabled(
                                                compatible && has_room,
                                                egui::Button::new(button),
                                            )
                                            .clicked()
                                        {
                                            selected_game = Some((
                                                game.address,
                                                advertisement.game_name.clone(),
                                            ));
                                        }
                                        if !has_room {
                                            ui.weak("Full");
                                        }
                                    });
                                });
                                ui.add_space(6.0);
                            }
                        });
                }
                ui.weak(
                    "LAN games are visible only on the same local network. The host stores the world save.",
                );
                ui.weak(&status);
            });

        self.show_game3d_multiplayer_menu = open && !close_requested;
        if refresh {
            self.refresh_game3d_lan_games();
        }
        if let Some((address, game_name)) = selected_game {
            self.launch_game3d_multiplayer(address, &game_name);
        }
    }

    fn profile_button_label(&self) -> String {
        match self.active_profile_name() {
            Some(name) => format!("👤 {} ▾", name),
            None => "👤 Profiles ▾".to_string(),
        }
    }

    /// Reload installed themes and their shared selection from the user folder.
    fn refresh_themes(&mut self) {
        match self.theme_catalog.refresh() {
            Ok(()) => self.theme_error.clear(),
            Err(error) => self.theme_error = error,
        }
    }

    /// Save a valid installed theme selection for both applications.
    fn select_theme(&mut self, id: &str) {
        match self.theme_catalog.select_theme(id) {
            Ok(()) => {
                self.theme_error.clear();
                self.status_message = format!(
                    "Theme '{}' is active in the Launcher and selected for the next Game3D launch.",
                    self.theme_catalog.active_theme().name
                );
            }
            Err(error) => self.theme_error = error,
        }
    }

    /// Open the per-user XML theme install folder in the platform file browser.
    fn open_themes_folder(&mut self) {
        if self.theme_catalog.themes_directory().as_os_str().is_empty() {
            self.refresh_themes();
        }
        let directory = self.theme_catalog.themes_directory().to_path_buf();
        if directory.as_os_str().is_empty() {
            self.status_message =
                format!("Could not locate the themes folder: {}", self.theme_error);
            return;
        }
        #[cfg(target_os = "windows")]
        let mut command = Command::new("explorer");
        #[cfg(target_os = "macos")]
        let mut command = Command::new("open");
        #[cfg(all(unix, not(target_os = "macos")))]
        let mut command = Command::new("xdg-open");
        command.arg(&directory);
        prepare_child_process(&mut command);
        match command.spawn() {
            Ok(_) => self.status_message = "Opened the themes folder.".to_string(),
            Err(error) => {
                self.status_message = format!(
                    "Could not open themes folder '{}': {error}",
                    directory.display()
                );
            }
        }
    }

    fn next_free_profile_id(&self) -> Option<u8> {
        for id in 1..=MAX_PROFILES as u8 {
            if !self.profiles.iter().any(|p| p.id == id) {
                return Some(id);
            }
        }
        None
    }

    fn persist_new_profile(&mut self, profile: &LauncherProfile) {
        if let Err(e) = save_profile_file(profile) {
            self.profile_error = format!("Failed to save profile #{}: {}", profile.id, e);
            return;
        }
        self.persist_active();
    }

    fn persist_active(&mut self) {
        if let Err(e) = save_active_profile(self.active_profile_id) {
            self.profile_error = format!("Failed to save active profile: {}", e);
        }
    }

    fn create_profile(&mut self) {
        self.profile_error.clear();
        let name = self.new_profile_name.trim().to_string();
        if name.is_empty() {
            self.profile_error = "Please enter a name for the new profile.".to_string();
            return;
        }
        if name.len() > MAX_PROFILE_NAME_LEN {
            self.profile_error = format!(
                "Profile name is too long (max {} characters).",
                MAX_PROFILE_NAME_LEN
            );
            return;
        }
        if self.profiles.len() >= MAX_PROFILES {
            self.profile_error = format!(
                "Profile limit reached (max {} profiles). Delete one first.",
                MAX_PROFILES
            );
            return;
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name))
        {
            self.profile_error = "A profile with that name already exists.".to_string();
            return;
        }
        let Some(id) = self.next_free_profile_id() else {
            self.profile_error = format!(
                "Profile limit reached (max {} profiles). Delete one first.",
                MAX_PROFILES
            );
            return;
        };
        let profile = LauncherProfile {
            id,
            name,
            created_unix: now_unix_secs(),
            save: None,
        };
        self.profiles.push(profile.clone());
        self.profiles.sort_by_key(|p| p.id);
        // Auto-select the first profile ever created.
        if self.active_profile_id.is_none() {
            self.active_profile_id = Some(id);
        }
        self.new_profile_name.clear();
        self.status_message = format!("Profile #{} created.", id);
        self.persist_new_profile(&profile);
        // A profile IS a save: give it its save file right away so the
        // player can jump straight into the game.
        if let Err(e) = create_profile_save(id, &profile.name, profile.created_unix) {
            self.profile_error = format!("Failed to create the save for profile #{}: {}", id, e);
        }
        self.refresh_profile_saves();
    }

    fn select_profile(&mut self, id: u8) {
        self.active_profile_id = Some(id);
        self.profile_error.clear();
        self.persist_active();
        self.refresh_profile_saves();
    }

    fn delete_profile(&mut self, id: u8) {
        if let Err(e) = delete_profile_dir(id) {
            self.profile_error = format!("Failed to delete profile #{}: {}", id, e);
            return;
        }
        self.profiles.retain(|p| p.id != id);
        if self.active_profile_id == Some(id) {
            self.active_profile_id = self.profiles.first().map(|p| p.id);
        }
        self.profile_error.clear();
        self.persist_active();
        self.refresh_profile_saves();
    }

    /// Rename a profile. The save stays in the same folder, so the progress
    /// is untouched — only the display name changes.
    fn rename_profile(&mut self, id: u8, new_name: &str) {
        self.profile_error.clear();
        let name = new_name.trim().to_string();
        if name.is_empty() {
            self.profile_error = "Please enter a name for the profile.".to_string();
            return;
        }
        if name.len() > MAX_PROFILE_NAME_LEN {
            self.profile_error = format!(
                "Profile name is too long (max {} characters).",
                MAX_PROFILE_NAME_LEN
            );
            return;
        }
        if self
            .profiles
            .iter()
            .any(|p| p.id != id && p.name.eq_ignore_ascii_case(&name))
        {
            self.profile_error = "A profile with that name already exists.".to_string();
            return;
        }
        let Some(profile) = self.profiles.iter_mut().find(|p| p.id == id) else {
            self.profile_error = "That profile no longer exists.".to_string();
            return;
        };
        profile.name = name.clone();
        let profile = profile.clone();
        if let Err(e) = save_profile_file(&profile) {
            self.profile_error = format!("Failed to rename profile #{}: {}", id, e);
            return;
        }
        // Keep the save's display name in step with the profile name.
        if let Err(e) = rename_profile_save(id, &name) {
            self.profile_error = format!("Failed to rename the save for profile #{}: {}", id, e);
        }
        self.status_message = format!("Profile #{} renamed to {}.", id, name);
        self.renaming_profile_id = None;
        self.rename_profile_name.clear();
        self.refresh_profile_saves();
    }

    // --- Profiles are saves (saves/profile_<id>/save.xml) ---

    /// Re-read every profile's save file from disk (after a create/rename).
    fn refresh_profile_saves(&mut self) {
        for profile in self.profiles.iter_mut() {
            profile.save = read_profile_save(profile.id);
        }
    }
}

// ---------------------------------------------------------------------------
// Profiles persistence: per-profile folders + active pointer.
//   saves/profile_1/profile.xml ... saves/profile_20/profile.xml
//   saves/active_profile.xml  (which profile the launcher has selected)
//
// profile.xml format:
// <?xml version="1.0" encoding="UTF-8"?>
// <profile id="1" name="Player1" created="1234567890" />
// Future game saves for a profile live inside its own saves/profile_N/ folder.
// ---------------------------------------------------------------------------

/// Folder for one profile: <game_root>/saves/profile_<id>/
fn profile_dir(id: u8) -> PathBuf {
    // Always the root-level saves/ folder (repo root), never launcher/saves/.
    game_root().join(format!("saves/profile_{}", id))
}

fn profile_file(id: u8) -> PathBuf {
    profile_dir(id).join(PROFILE_FILE_NAME)
}

fn active_profile_path() -> PathBuf {
    game_root().join(ACTIVE_PROFILE_REL_PATH)
}

/// Locate the game root (the dir containing main_config.xml + saves/ + launcher/).
fn game_root() -> PathBuf {
    let executable = std::env::current_exe().ok();
    let current_directory = std::env::current_dir().ok();
    game_root_from(
        executable.as_deref(),
        current_directory.as_deref(),
        Path::new(env!("CARGO_MANIFEST_DIR")),
    )
}

fn game_root_from(
    executable: Option<&Path>,
    current_directory: Option<&Path>,
    manifest_directory: &Path,
) -> PathBuf {
    // Prefer the install/workspace containing the running launcher. The
    // process working directory can belong to another project or shell.
    if let Some(executable) = executable {
        if let Some(dir) = executable.parent() {
            if let Some(root) = find_game_root(dir) {
                return root;
            }
        }
    }
    if let Some(current_directory) = current_directory {
        if let Some(root) = find_game_root(current_directory) {
            return root;
        }
    }
    // Compile-time fallback: CARGO_MANIFEST_DIR is <root>/launcher.
    if let Some(parent) = manifest_directory.parent() {
        return parent.to_path_buf();
    }
    PathBuf::from(".")
}

fn find_game_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        // Strong marker: root-level main_config.xml.
        if cur.join("main_config.xml").is_file() {
            return Some(cur);
        }
        // Secondary marker: dir with both saves/ and launcher/.
        if cur.join("saves").is_dir() && cur.join("launcher").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

#[cfg(windows)]
const MMT_EXECUTABLE_NAME: &str = "mmt.exe";
#[cfg(not(windows))]
const MMT_EXECUTABLE_NAME: &str = "mmt";

fn find_modding_toolkit_binary(root: &Path) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let cargo_target_dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    find_modding_toolkit_binary_in(root, executable.as_deref(), cargo_target_dir.as_deref())
}

fn find_modding_toolkit_binary_in(
    root: &Path,
    current_executable: Option<&Path>,
    cargo_target_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut target_dirs = Vec::new();
    if let Some(target_dir) = cargo_target_dir {
        target_dirs.push(if target_dir.is_absolute() {
            target_dir.to_path_buf()
        } else {
            root.join(target_dir)
        });
    }
    target_dirs.extend([
        root.join("target"),
        root.join("modding_toolkit").join("target"),
        root.join("launcher").join("target"),
    ]);

    if let Some(executable) = current_executable {
        if let Some(executable_dir) = executable.parent() {
            let adjacent = executable_dir.join(MMT_EXECUTABLE_NAME);
            if adjacent.is_file() {
                return Some(adjacent);
            }
            if let Some(target_dir) = executable_dir.parent() {
                target_dirs.push(target_dir.to_path_buf());
            }
        }
    }

    for target_dir in target_dirs {
        for profile in ["debug", "release"] {
            let candidate = target_dir.join(profile).join(MMT_EXECUTABLE_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(windows)]
const GAME3D_EXECUTABLE_NAME: &str = "mtt_game3d.exe";
#[cfg(not(windows))]
const GAME3D_EXECUTABLE_NAME: &str = "mtt_game3d";

fn find_game3d_binary(root: &Path) -> Option<PathBuf> {
    let executable = std::env::current_exe().ok();
    let cargo_target_dir = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from);
    find_game3d_binary_in(root, executable.as_deref(), cargo_target_dir.as_deref())
}

fn find_game3d_binary_in(
    root: &Path,
    current_executable: Option<&Path>,
    cargo_target_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut target_dirs = Vec::new();
    if let Some(target_dir) = cargo_target_dir {
        target_dirs.push(if target_dir.is_absolute() {
            target_dir.to_path_buf()
        } else {
            root.join(target_dir)
        });
    }
    target_dirs.extend([
        root.join("target"),
        root.join("game3d").join("target"),
        root.join("launcher").join("target"),
    ]);

    if let Some(executable) = current_executable {
        if let Some(executable_dir) = executable.parent() {
            let adjacent = executable_dir.join(GAME3D_EXECUTABLE_NAME);
            if adjacent.is_file() {
                return Some(adjacent);
            }
            if let Some(target_dir) = executable_dir.parent() {
                target_dirs.push(target_dir.to_path_buf());
            }
        }
    }

    for target_dir in target_dirs {
        for profile in ["debug", "release"] {
            let candidate = target_dir.join(profile).join(GAME3D_EXECUTABLE_NAME);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[cfg(test)]
mod release_bundle_tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn child_process_starts_after_console_detachment() {
        const CHILD_MARKER: &str = "MTT_TEST_DETACHED_CONSOLE_CHILD";
        if std::env::var_os(CHILD_MARKER).is_some() {
            extern "system" {
                fn AllocConsole() -> i32;
            }
            // Isolate console changes in this test process, not the test runner.
            unsafe {
                FreeConsole();
                assert_ne!(AllocConsole(), 0, "allocate a test console");
                assert_ne!(FreeConsole(), 0, "detach the test console");
            }
            let mut command = Command::new("cmd.exe");
            command.args(["/c", "exit", "0"]);
            prepare_child_process(&mut command);
            assert!(command.status().expect("spawn child").success());
            return;
        }

        let output = Command::new(std::env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "release_bundle_tests::child_process_starts_after_console_detachment",
            ])
            .env(CHILD_MARKER, "1")
            .output()
            .expect("start isolated test process");
        assert!(
            output.status.success(),
            "isolated test failed: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn finds_game3d_binary_in_a_custom_cargo_target_directory() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mtt-launcher-game3d-target-{}-{nonce}",
            std::process::id()
        ));
        let custom_target = root.join("custom-target");
        let expected = custom_target.join("debug").join(GAME3D_EXECUTABLE_NAME);
        std::fs::create_dir_all(expected.parent().unwrap()).expect("target directory");
        std::fs::write(&expected, []).expect("fake Game3D executable");

        assert_eq!(
            find_game3d_binary_in(&root, None, Some(&custom_target)),
            Some(expected)
        );

        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn finds_game3d_binary_in_its_crate_target_directory() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mtt-launcher-game3d-crate-target-{}-{nonce}",
            std::process::id()
        ));
        let expected = root
            .join("game3d")
            .join("target")
            .join("release")
            .join(GAME3D_EXECUTABLE_NAME);
        std::fs::create_dir_all(expected.parent().unwrap()).expect("crate target directory");
        std::fs::write(&expected, []).expect("fake Game3D executable");

        assert_eq!(find_game3d_binary_in(&root, None, None), Some(expected));

        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn finds_game3d_binary_next_to_the_launcher_in_a_release_bundle() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "mtt-launcher-game3d-bundle-{}-{nonce}",
            std::process::id()
        ));
        let launcher_dir = root.join("installed");
        let launcher = launcher_dir.join("mtt_launcher.exe");
        let expected = launcher_dir.join(GAME3D_EXECUTABLE_NAME);
        std::fs::create_dir_all(&launcher_dir).expect("release directory");
        std::fs::write(&expected, []).expect("fake Game3D executable");

        assert_eq!(
            find_game3d_binary_in(&root, Some(&launcher), None),
            Some(expected)
        );

        std::fs::remove_dir_all(root).expect("remove temporary release bundle");
    }

    #[test]
    fn game_root_prefers_the_install_location_over_the_callers_working_directory() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let temp = std::env::temp_dir().join(format!(
            "mtt-launcher-root-resolution-{}-{nonce}",
            std::process::id()
        ));
        let install = temp.join("release");
        let working_directory = temp.join("other-project");
        std::fs::create_dir_all(&install).expect("release directory");
        std::fs::create_dir_all(&working_directory).expect("other project directory");
        std::fs::write(install.join("main_config.xml"), "<main_config />")
            .expect("release root marker");
        std::fs::write(working_directory.join("main_config.xml"), "<main_config />")
            .expect("other project root marker");
        let launcher = install.join("mtt-launcher.exe");
        let manifest = temp.join("source").join("launcher");

        assert_eq!(
            game_root_from(Some(&launcher), Some(&working_directory), &manifest),
            install
        );

        std::fs::remove_dir_all(temp).expect("remove temporary roots");
    }
}

fn load_launcher_profiles() -> (Vec<LauncherProfile>, Option<u8>) {
    // Migrate the old single-file layout on first run after the switch.
    // Only migrates when no per-profile folders exist yet, so we never
    // overwrite the new layout with stale legacy data.
    if !any_profile_dir_exists() {
        migrate_legacy_single_file();
    }

    let mut profiles = Vec::new();
    for id in 1..=MAX_PROFILES as u8 {
        let path = profile_file(id);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Some(mut profile) = parse_profile_xml(&text, id) {
            // Fold an old slot-style save into the profile's one save before
            // reading it, so old progress survives the switch.
            migrate_legacy_profile_save(id);
            profile.save = read_profile_save(id);
            profiles.push(profile);
        }
    }
    profiles.sort_by_key(|p| p.id);
    profiles.truncate(MAX_PROFILES);

    let mut active_id = load_active_profile();
    // Drop an active id that doesn't point at a real profile.
    if let Some(id) = active_id {
        if !profiles.iter().any(|p| p.id == id) {
            active_id = None;
        }
    }
    // Fall back to the first profile so there is always a selection.
    if active_id.is_none() {
        active_id = profiles.first().map(|p| p.id);
    }
    (profiles, active_id)
}

/// Write (or overwrite) saves/profile_<id>/profile.xml for one profile.
/// The folder is created on demand; it is also where future game saves go.
fn save_profile_file(profile: &LauncherProfile) -> std::io::Result<()> {
    let dir = profile_dir(profile.id);
    std::fs::create_dir_all(&dir)?;
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<!-- Milk Toast Taco profile #{} — future game saves live in this folder too. -->\n",
        profile.id
    ));
    xml.push_str(&format!(
        "<profile id=\"{}\" name=\"{}\" created=\"{}\" />\n",
        profile.id,
        xml_escape(&profile.name),
        profile.created_unix
    ));
    std::fs::write(profile_file(profile.id), xml)
}

/// Persist which profile is selected. Removing the file means "none".
fn save_active_profile(active_id: Option<u8>) -> std::io::Result<()> {
    let path = active_profile_path();
    match active_id {
        Some(id) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <!-- Milk Toast Taco launcher state: selected profile 1-20. -->\n\
                 <active_profile id=\"{}\" />\n",
                id
            );
            std::fs::write(&path, xml)
        }
        None => {
            if path.exists() {
                std::fs::remove_file(&path)?;
            }
            Ok(())
        }
    }
}

/// Delete a whole profile folder (profile.xml + any future saves in it).
fn delete_profile_dir(id: u8) -> std::io::Result<()> {
    let dir = profile_dir(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Profile saves: one save per profile.
//
//   saves/profile_<id>/save.xml
//
// The save file carries the display metadata the launcher shows (name +
// created) and — once the game writes it — the `<systems>` rows with the
// actual progress:
//
// <?xml version="1.0" encoding="UTF-8"?>
// <save name="Player1" created="1234567890" profile="1" version="1" />
// ---------------------------------------------------------------------------

/// Read a profile's save metadata. `None` when the profile has no save yet;
/// a file with an unreadable header is reported as "unreadable" (so the
/// launcher can still show that something is there).
fn read_profile_save(profile_id: u8) -> Option<ProfileSaveInfo> {
    read_profile_save_in(&profile_dir(profile_id))
}

/// [`read_profile_save`] for an explicit profile folder (testable).
fn read_profile_save_in(dir: &Path) -> Option<ProfileSaveInfo> {
    let path = dir.join(PROFILE_SAVE_FILE_NAME);
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let size_bytes = metadata.len();
    let text = std::fs::read_to_string(&path).ok()?;
    match parse_save_xml(&text) {
        Some((name, created_unix)) => Some(ProfileSaveInfo {
            name,
            created_unix,
            size_bytes,
            unreadable: false,
        }),
        None => Some(ProfileSaveInfo {
            name: "Unknown save".to_string(),
            created_unix: 0,
            size_bytes,
            unreadable: true,
        }),
    }
}

/// Create the profile's save file (an empty save — the game fills it in).
fn create_profile_save(profile_id: u8, name: &str, created_unix: u64) -> std::io::Result<()> {
    create_profile_save_in(&profile_dir(profile_id), profile_id, name, created_unix)
}

/// [`create_profile_save`] for an explicit profile folder (testable).
fn create_profile_save_in(
    dir: &Path,
    profile_id: u8,
    name: &str,
    created_unix: u64,
) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Milk Toast Taco save: profile #{pid}. -->\n\
         <save name=\"{}\" created=\"{created_unix}\" profile=\"{pid}\" version=\"1\" />\n",
        xml_escape(name),
        pid = profile_id,
    );
    std::fs::write(dir.join(PROFILE_SAVE_FILE_NAME), xml)
}

/// Rename the save's display name (the file + its progress stay put).
fn rename_profile_save(profile_id: u8, name: &str) -> std::io::Result<()> {
    rename_profile_save_in(&profile_dir(profile_id), profile_id, name)
}

/// [`rename_profile_save`] for an explicit profile folder (testable).
fn rename_profile_save_in(dir: &Path, profile_id: u8, name: &str) -> std::io::Result<()> {
    let path = dir.join(PROFILE_SAVE_FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        // No save yet: nothing to rename (the game writes it later).
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let Some((old_name, created)) = parse_save_xml(&text) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "save header is unreadable",
        ));
    };
    if old_name == name {
        return Ok(());
    }
    write_save_with_name(&path, profile_id, name, created, &text)
}

/// Rewrite a save file's header with a new display name, keeping the body
/// (the game's progress rows) exactly as it was.
fn write_save_with_name(
    path: &Path,
    profile_id: u8,
    name: &str,
    created_unix: u64,
    text: &str,
) -> std::io::Result<()> {
    let body_start = text
        .find("<save")
        .and_then(|start| text[start..].find('>').map(|end| start + end + 1))
        .unwrap_or(0);
    let body = &text[body_start..];
    let self_closing = text
        .find("<save")
        .and_then(|start| {
            text[start..]
                .find('>')
                .map(|end| &text[start..=start + end])
        })
        .map(|tag| tag.trim_end().ends_with("/>"))
        .unwrap_or(false);
    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<!-- Milk Toast Taco save: profile #{profile_id}. -->\n"
    ));
    if self_closing {
        out.push_str(&format!(
            "<save name=\"{}\" created=\"{created_unix}\" profile=\"{pid}\" version=\"1\" />\n",
            xml_escape(name),
            pid = profile_id,
        ));
    } else {
        out.push_str(&format!(
            "<save name=\"{}\" created=\"{created_unix}\" profile=\"{pid}\" version=\"1\">\n",
            xml_escape(name),
            pid = profile_id,
        ));
        out.push_str(body);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    std::fs::write(path, out)
}

/// Fold an old slot-style save into the profile's one save.
///
/// The old layout was `saves/profile_<id>/game_saves/game_save_<N>/save.xml`
/// (up to ten slots per profile). The lowest-numbered slot that holds a save
/// wins, so the player's progress is kept, and the legacy folder is removed
/// afterwards so the two layouts can never drift apart.
fn migrate_legacy_profile_save(profile_id: u8) -> bool {
    migrate_legacy_save_in(&profile_dir(profile_id), profile_id)
}

/// [`migrate_legacy_profile_save`] for an explicit profile folder (testable).
fn migrate_legacy_save_in(dir: &Path, profile_id: u8) -> bool {
    let legacy_dir = dir.join(LEGACY_GAME_SAVES_DIR_NAME);
    if !legacy_dir.is_dir() {
        return false;
    }
    let target = dir.join(PROFILE_SAVE_FILE_NAME);
    if target.is_file() {
        // The new save already exists — it wins, the old one is dropped.
        let _ = std::fs::remove_dir_all(&legacy_dir);
        return false;
    }
    // Find the lowest-numbered legacy slot with a save in it.
    let mut legacy_file: Option<PathBuf> = None;
    if let Ok(entries) = std::fs::read_dir(&legacy_dir) {
        let mut slots: Vec<(u32, PathBuf)> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .map(|p| {
                // Sort by slot NUMBER, not folder name ("game_save_10" sorts
                // before "game_save_2" alphabetically).
                let number = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix(LEGACY_GAME_SAVE_PREFIX))
                    .and_then(|n| n.parse::<u32>().ok())
                    .unwrap_or(u32::MAX);
                (number, p)
            })
            .collect();
        slots.sort_by_key(|(number, _)| *number);
        for (_, slot_dir) in slots {
            let candidate = slot_dir.join(PROFILE_SAVE_FILE_NAME);
            if candidate.is_file() {
                legacy_file = Some(candidate);
                break;
            }
        }
    }
    let Some(legacy_file) = legacy_file else {
        // Nothing usable in the old folder — drop the empty shell.
        let _ = std::fs::remove_dir_all(&legacy_dir);
        return false;
    };
    let Ok(text) = std::fs::read_to_string(&legacy_file) else {
        return false;
    };
    let Some((name, created_unix)) = parse_save_xml(&text) else {
        return false;
    };
    // Rewrite the header (drop the old `slot=`), keep the body verbatim.
    if write_save_with_name(&target, profile_id, &name, created_unix, &text).is_err() {
        return false;
    }
    let _ = std::fs::remove_dir_all(&legacy_dir);
    true
}

/// Format a Unix timestamp as `DD/MM/YYYY` (the launcher's date style).
/// Returns an empty string for an unknown (0) timestamp.
fn format_unix_date(unix_secs: u64) -> String {
    if unix_secs == 0 {
        return String::new();
    }
    match chrono::DateTime::from_timestamp(unix_secs as i64, 0) {
        Some(dt) => dt.format("%d/%m/%Y").to_string(),
        None => String::new(),
    }
}

/// Parse save.xml metadata. Returns (display_name, created_unix).
fn parse_save_xml(text: &str) -> Option<(String, u64)> {
    let start = text.find("<save")?;
    let tag = &text[start..];
    let end = tag.find('>')?;
    let tag_text = &tag[..=end];
    let raw_name = parse_attr_str(tag_text, "name")?;
    let name = xml_unescape(&raw_name).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let created = parse_attr_str(tag_text, "created")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    Some((name, created))
}

fn load_active_profile() -> Option<u8> {
    let text = std::fs::read_to_string(active_profile_path()).ok()?;
    parse_active_profile_xml(&text)
}

/// Parse saves/profile_N/profile.xml. The folder number is canonical:
/// a mismatched id attribute inside the file is ignored in favour of it.
fn parse_profile_xml(text: &str, folder_id: u8) -> Option<LauncherProfile> {
    if !(1..=MAX_PROFILES as u8).contains(&folder_id) {
        return None;
    }
    let start = text.find("<profile")?;
    let tag = &text[start..];
    let end = tag.find('>')?;
    let tag_text = &tag[..=end];
    let raw_name = parse_attr_str(tag_text, "name")?;
    let name = xml_unescape(&raw_name).trim().to_string();
    if name.is_empty() {
        return None;
    }
    let created_unix = parse_attr_str(tag_text, "created")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    Some(LauncherProfile {
        id: folder_id,
        name,
        created_unix,
        save: None,
    })
}

fn parse_active_profile_xml(text: &str) -> Option<u8> {
    let start = text.find("<active_profile")?;
    let tag = &text[start..];
    let end = tag.find('>')?;
    let id = parse_attr_u8(&tag[..=end], "id")?;
    if (1..=MAX_PROFILES as u8).contains(&id) {
        Some(id)
    } else {
        None
    }
}

fn any_profile_dir_exists() -> bool {
    (1..=MAX_PROFILES as u8).any(|id| profile_dir(id).is_dir())
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// --- Legacy migration: saves/configuration/launcher_profiles.xml ---------

/// One-time migration from the old single-file layout to per-profile folders.
/// Best effort: failures are ignored so a read-only disk never breaks launch.
fn migrate_legacy_single_file() {
    let Some(text) = read_legacy_single_file() else {
        return;
    };
    let (profiles, active_id) = parse_legacy_single_file(&text);
    if profiles.is_empty() {
        return;
    }
    let now = now_unix_secs();
    let first_id = profiles.first().map(|p| p.id);
    for mut p in profiles {
        if p.created_unix == 0 {
            p.created_unix = now;
        }
        let _ = save_profile_file(&p);
    }
    let _ = save_active_profile(active_id.or(first_id));
    // Remove the old file so the two layouts can't drift apart.
    for old in legacy_single_file_candidates() {
        if old.is_file() {
            let _ = std::fs::remove_file(&old);
        }
    }
    // Clean up the now-empty legacy dir (best effort, ignored if reused).
    let legacy_dir = game_root().join("saves/configuration");
    if legacy_dir.is_dir() {
        if let Ok(mut entries) = std::fs::read_dir(&legacy_dir) {
            if entries.next().is_none() {
                let _ = std::fs::remove_dir(&legacy_dir);
            }
        }
    }
}

fn read_legacy_single_file() -> Option<String> {
    for candidate in legacy_single_file_candidates() {
        if candidate.is_file() {
            if let Ok(text) = std::fs::read_to_string(&candidate) {
                return Some(text);
            }
        }
    }
    None
}

fn legacy_single_file_candidates() -> Vec<PathBuf> {
    let mut out = vec![game_root().join(LEGACY_PROFILES_REL_PATH)];
    // Older dev builds also wrote these when cwd was launcher/.
    out.push(PathBuf::from(LEGACY_PROFILES_REL_PATH));
    out.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(LEGACY_PROFILES_REL_PATH));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join(LEGACY_PROFILES_REL_PATH));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

fn parse_legacy_single_file(text: &str) -> (Vec<LauncherProfile>, Option<u8>) {
    let mut profiles = Vec::new();
    let active_id = parse_legacy_active_id(text);
    // Find each <profile ... /> (or <profile ...>) tag.
    let mut rest = text;
    while let Some(start) = rest.find("<profile") {
        let tag = &rest[start..];
        let end = match tag.find('>') {
            Some(i) => i,
            None => break,
        };
        let tag_text = &tag[..=end];
        // Skip the <launcher_profiles ...> / <profiles ...> root tag itself.
        if tag_text.starts_with("<profiles") || tag_text.starts_with("<launcher_profiles") {
            rest = &tag[end + 1..];
            continue;
        }
        if let Some(id) = parse_attr_u8(tag_text, "id") {
            if (1..=MAX_PROFILES as u8).contains(&id) {
                if let Some(raw_name) = parse_attr_str(tag_text, "name") {
                    let name = xml_unescape(&raw_name);
                    let name = name.trim().to_string();
                    if !name.is_empty()
                        && !profiles.iter().any(|p: &LauncherProfile| p.id == id)
                        && profiles.len() < MAX_PROFILES
                    {
                        profiles.push(LauncherProfile {
                            id,
                            name,
                            created_unix: 0,
                            save: None,
                        });
                    }
                }
            }
        }
        rest = &tag[end + 1..];
    }
    profiles.sort_by_key(|p| p.id);
    // Drop an active_id that doesn't point at a real profile.
    let active_id = active_id.filter(|id| profiles.iter().any(|p| &p.id == id));
    (profiles, active_id)
}

fn parse_legacy_active_id(text: &str) -> Option<u8> {
    for root in ["<launcher_profiles", "<profiles"] {
        if let Some(start) = text.find(root) {
            let tag = &text[start..];
            if let Some(end) = tag.find('>') {
                if let Some(id) = parse_attr_u8(&tag[..=end], "active_id") {
                    if (1..=MAX_PROFILES as u8).contains(&id) {
                        return Some(id);
                    }
                }
            }
        }
    }
    None
}

/// Parse `key="value"` (double or single quotes) from a small XML tag slice.
fn parse_attr_str(tag: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{}={}", key, quote);
        if let Some(start) = tag.find(&needle) {
            let value_start = start + needle.len();
            let rest = &tag[value_start..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn parse_attr_u8(tag: &str, key: &str) -> Option<u8> {
    parse_attr_str(tag, key)?.parse::<u8>().ok()
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

// ---------------------------------------------------------------------------
// Main config: root-level main_config.xml (owns the 13 gameplay options).
//
// <?xml version="1.0" encoding="UTF-8"?>
// <main_config>
//     <onboarding_run>true</onboarding_run>
//     <has_numpad>true</has_numpad>
//     <mod_support_enabled>true</mod_support_enabled>
//     <multiplayer_enabled>true</multiplayer_enabled>
//     <main_profile_username>FunnyTom777</main_profile_username>
//     <controller_support>true</controller_support>
//     <send_crash_reports>true</send_crash_reports>
//     <graphics_mode>high</graphics_mode>
//     <simulation_mode>high</simulation_mode>
//     <automatic_updates>true</automatic_updates>
//     <ford_early_warning>false</ford_early_warning>
//     <rubberduck_anticheat>false</rubberduck_anticheat>
//     <offline_mode>false</offline_mode>
//     <third_party_mod_repos>false</third_party_mod_repos>
//     <automatic_save_backups>true</automatic_save_backups>
// </main_config>
//
// Loading never panics: missing file / corrupt XML / unknown values fall
// back to defaults per key (mirrors archive/main.py load_main_config).
// Saving preserves onboarding_run + main_profile_username so the Options
// menu never clobbers onboarding state.
// Offline mode wins: when <offline_mode>true</offline_mode>, automatic
// updates + multiplayer are forced false on load (and in the UI).
// ---------------------------------------------------------------------------

/// Graphics preset. Stored lowercase in XML; `pc_detonator3000` is the joke
/// ultra preset. Unknown values fall back to High.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum GraphicsMode {
    Low,
    Medium,
    #[default]
    High,
    PcDetonator3000,
}

impl GraphicsMode {
    fn as_str(self) -> &'static str {
        match self {
            GraphicsMode::Low => "low",
            GraphicsMode::Medium => "medium",
            GraphicsMode::High => "high",
            GraphicsMode::PcDetonator3000 => "pc_detonator3000",
        }
    }

    fn label(self) -> &'static str {
        match self {
            GraphicsMode::Low => "Low",
            GraphicsMode::Medium => "Medium",
            GraphicsMode::High => "High",
            GraphicsMode::PcDetonator3000 => "PC-Detonator3000",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "low" => Some(GraphicsMode::Low),
            "medium" | "med" => Some(GraphicsMode::Medium),
            "high" => Some(GraphicsMode::High),
            "pc-detonator3000" | "pc_detonator3000" | "pc detonator3000" | "pcdetonator3000"
            | "detonator3000" | "pc_detonator" => Some(GraphicsMode::PcDetonator3000),
            _ => None,
        }
    }
}

/// Simulation fidelity. Stored lowercase in XML; unknown falls back to High.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum SimulationMode {
    Low,
    #[default]
    High,
}

impl SimulationMode {
    fn as_str(self) -> &'static str {
        match self {
            SimulationMode::Low => "low",
            SimulationMode::High => "high",
        }
    }

    fn label(self) -> &'static str {
        match self {
            SimulationMode::Low => "Low",
            SimulationMode::High => "High",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "low" => Some(SimulationMode::Low),
            "high" => Some(SimulationMode::High),
            _ => None,
        }
    }
}

/// In-memory view of main_config.xml. Booleans are canonical true/false
/// (`"unknown"` from old onboarding Skips reads as false until re-saved).
#[derive(Clone, Debug, PartialEq, Eq)]
struct MainConfig {
    has_numpad: bool,
    mods_enabled: bool,
    multiplayer_enabled: bool,
    controller_enabled: bool,
    send_crash_reports: bool,
    graphics_mode: GraphicsMode,
    simulation_mode: SimulationMode,
    automatic_updates: bool,
    ford_early_warning: bool,
    rubberduck_anticheat: bool,
    offline_mode: bool,
    third_party_mod_repos: bool,
    automatic_save_backups: bool,
    onboarding_run: String,
    main_profile_username: String,
}

impl Default for MainConfig {
    fn default() -> Self {
        Self {
            has_numpad: true,
            mods_enabled: true,
            multiplayer_enabled: true,
            controller_enabled: true,
            send_crash_reports: true,
            graphics_mode: GraphicsMode::High,
            simulation_mode: SimulationMode::High,
            automatic_updates: true,
            ford_early_warning: false,
            rubberduck_anticheat: false,
            offline_mode: false,
            third_party_mod_repos: false,
            automatic_save_backups: true,
            onboarding_run: "true".to_string(),
            main_profile_username: String::new(),
        }
    }
}

fn main_config_path() -> PathBuf {
    game_root().join("main_config.xml")
}

/// Extract `<tag>value</tag>` text (first match). Returns None when the tag
/// is missing or unclosed.
fn parse_tag_value(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = text.find(&open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(&close)?;
    Some(rest[..end].to_string())
}

fn parse_bool_tag(text: &str, tag: &str, default: bool) -> bool {
    match parse_tag_value(text, tag) {
        Some(v) => match v.trim().to_lowercase().as_str() {
            "true" => true,
            "false" | "unknown" => false,
            _ => default,
        },
        None => default,
    }
}

fn parse_main_config_text(text: &str) -> MainConfig {
    let defaults = MainConfig::default();
    // onboarding_run: keep whatever valid value exists ("true"/"false"),
    // else fall back to default.
    let onboarding_run = match parse_tag_value(text, "onboarding_run") {
        Some(v) => {
            let norm = v.trim().to_lowercase();
            if norm == "true" || norm == "false" {
                norm
            } else {
                defaults.onboarding_run.clone()
            }
        }
        None => defaults.onboarding_run.clone(),
    };
    let main_profile_username = parse_tag_value(text, "main_profile_username")
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let graphics_mode = parse_tag_value(text, "graphics_mode")
        .and_then(|v| GraphicsMode::from_str(&v))
        .unwrap_or(defaults.graphics_mode);
    let simulation_mode = parse_tag_value(text, "simulation_mode")
        .and_then(|v| SimulationMode::from_str(&v))
        .unwrap_or(defaults.simulation_mode);
    let offline_mode = parse_bool_tag(text, "offline_mode", defaults.offline_mode);
    // Offline mode wins: no updates, no multiplayer (even if hand-edited on).
    let (multiplayer_enabled, automatic_updates) = if offline_mode {
        (false, false)
    } else {
        (
            parse_bool_tag(text, "multiplayer_enabled", defaults.multiplayer_enabled),
            parse_bool_tag(text, "automatic_updates", defaults.automatic_updates),
        )
    };
    MainConfig {
        has_numpad: parse_bool_tag(text, "has_numpad", defaults.has_numpad),
        mods_enabled: parse_bool_tag(text, "mod_support_enabled", defaults.mods_enabled),
        multiplayer_enabled,
        controller_enabled: parse_bool_tag(text, "controller_support", defaults.controller_enabled),
        send_crash_reports: parse_bool_tag(text, "send_crash_reports", defaults.send_crash_reports),
        graphics_mode,
        simulation_mode,
        automatic_updates,
        ford_early_warning: parse_bool_tag(text, "ford_early_warning", defaults.ford_early_warning),
        rubberduck_anticheat: parse_bool_tag(
            text,
            "rubberduck_anticheat",
            defaults.rubberduck_anticheat,
        ),
        offline_mode,
        third_party_mod_repos: parse_bool_tag(
            text,
            "third_party_mod_repos",
            defaults.third_party_mod_repos,
        ),
        automatic_save_backups: parse_bool_tag(
            text,
            "automatic_save_backups",
            defaults.automatic_save_backups,
        ),
        onboarding_run,
        main_profile_username,
    }
}

fn load_main_config() -> MainConfig {
    match std::fs::read_to_string(main_config_path()) {
        Ok(text) => parse_main_config_text(&text),
        Err(_) => MainConfig::default(),
    }
}

fn save_main_config(config: &MainConfig) -> std::io::Result<()> {
    fn b(v: bool) -> &'static str {
        if v {
            "true"
        } else {
            "false"
        }
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Milk Toast Taco launcher config. Edit by hand or re-run onboarding. -->\n\
         <main_config>\n\
         \x20   <onboarding_run>{}</onboarding_run>\n\
         \x20   <has_numpad>{}</has_numpad>\n\
         \x20   <mod_support_enabled>{}</mod_support_enabled>\n\
         \x20   <multiplayer_enabled>{}</multiplayer_enabled>\n\
         \x20   <main_profile_username>{}</main_profile_username>\n\
         \x20   <controller_support>{}</controller_support>\n\
         \x20   <send_crash_reports>{}</send_crash_reports>\n\
         \x20   <graphics_mode>{}</graphics_mode>\n\
         \x20   <simulation_mode>{}</simulation_mode>\n\
         \x20   <automatic_updates>{}</automatic_updates>\n\
         \x20   <ford_early_warning>{}</ford_early_warning>\n\
         \x20   <rubberduck_anticheat>{}</rubberduck_anticheat>\n\
         \x20   <offline_mode>{}</offline_mode>\n\
         \x20   <third_party_mod_repos>{}</third_party_mod_repos>\n\
         \x20   <automatic_save_backups>{}</automatic_save_backups>\n\
         </main_config>\n",
        xml_escape(&config.onboarding_run),
        b(config.has_numpad),
        b(config.mods_enabled),
        b(config.multiplayer_enabled),
        xml_escape(&config.main_profile_username),
        b(config.controller_enabled),
        b(config.send_crash_reports),
        config.graphics_mode.as_str(),
        config.simulation_mode.as_str(),
        b(config.automatic_updates),
        b(config.ford_early_warning),
        b(config.rubberduck_anticheat),
        b(config.offline_mode),
        b(config.third_party_mod_repos),
        b(config.automatic_save_backups),
    );
    std::fs::write(main_config_path(), xml)
}

/// Load the embedded MilkToastTaco logo PNG into an egui texture.
///
/// Embedded at compile time so the launcher works regardless of working dir.
fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../../assets/logos/MilkToastTacoLogo2.png");
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_image =
        egui::ColorImage::from_rgba_unmultiplied(size, img.as_flat_samples().as_slice());
    Some(ctx.load_texture("mtt-logo", color_image, egui::TextureOptions::LINEAR))
}

// ---------------------------------------------------------------------------
// Patch notes rendering (docs/patch_notes/DD_MM_YYYY.md, newest first).
// Each note is a collapsible card: title + date, intro, three colour-coded
// sections with wrapped bullets, and an italic sign-off.
// ---------------------------------------------------------------------------

/// Render one patch note as a collapsible card. Newest note opens by default.
fn render_patch_note(ui: &mut egui::Ui, note: &patch_notes::PatchNote, open_by_default: bool) {
    let header = egui::RichText::new(&note.title)
        .strong()
        .size(15.0)
        .color(egui::Color32::from_rgb(255, 180, 50));
    egui::CollapsingHeader::new(header)
        .default_open(open_by_default)
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("📅 {} · {}.md", note.date_display, note.file_stem))
                    .small()
                    .weak()
                    .italics()
                    .monospace(),
            );
            if !note.intro.is_empty() {
                ui.add_space(4.0);
                ui.add(egui::Label::new(&note.intro).wrap(true));
            }
            render_patch_section(
                ui,
                "✨ New Features:",
                note.features.as_slice(),
                egui::Color32::from_rgb(120, 220, 120),
            );
            render_patch_section(
                ui,
                "🐛 Bug Fixes:",
                note.fixes.as_slice(),
                egui::Color32::from_rgb(255, 140, 120),
            );
            render_patch_section(
                ui,
                "📦 Misc:",
                note.misc.as_slice(),
                egui::Color32::from_rgb(140, 180, 255),
            );
            if !note.outro.is_empty() {
                ui.add_space(4.0);
                ui.add(egui::Label::new(egui::RichText::new(&note.outro).italics()).wrap(true));
            }
        });
}

/// Render one `##` section (header + wrapped `•` bullets). Skips empty lists
/// so notes without e.g. bug fixes don't show an empty header.
fn render_patch_section(ui: &mut egui::Ui, header: &str, items: &[String], color: egui::Color32) {
    if items.is_empty() {
        return;
    }
    ui.add_space(6.0);
    ui.label(egui::RichText::new(header).strong().color(color));
    for item in items {
        ui.add(egui::Label::new(format!("• {}", item)).wrap(true));
    }
}

// ---------------------------------------------------------------------------
// Plugins rendering (installed list + big Plugin Browser viewport).
// ---------------------------------------------------------------------------

/// Badge colour per plugin source.
fn plugin_source_color(source: plugins::PluginSource) -> egui::Color32 {
    match source {
        plugins::PluginSource::Official => egui::Color32::from_rgb(120, 220, 120),
        plugins::PluginSource::Community => egui::Color32::from_rgb(140, 180, 255),
    }
}

/// Render one installed-plugin row: enable toggle + name/version/author +
/// description + dependency/script warnings. Returns the desired enabled flag
/// when the user clicked the toggle, else None (caller persists).
fn render_plugin_row(ui: &mut egui::Ui, plugin: &plugins::PluginInfo) -> Option<bool> {
    let mut toggle_to: Option<bool> = None;
    ui.horizontal(|ui| {
        let mut enabled = plugin.enabled;
        if ui.checkbox(&mut enabled, "").changed() {
            toggle_to = Some(enabled);
        }
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(&plugin.manifest.name).strong());
                ui.label(
                    egui::RichText::new(format!("v{}", plugin.manifest.version))
                        .small()
                        .weak()
                        .monospace(),
                );
                ui.label(
                    egui::RichText::new(plugin.manifest.source.label())
                        .small()
                        .strong()
                        .color(plugin_source_color(plugin.manifest.source)),
                );
                if plugin.enabled {
                    ui.label(
                        egui::RichText::new("Enabled")
                            .small()
                            .color(egui::Color32::from_rgb(120, 220, 120)),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("Disabled")
                            .small()
                            .color(egui::Color32::from_rgb(160, 160, 160)),
                    );
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "by {} · id `{}`{}",
                    plugin.manifest.author,
                    plugin.manifest.id,
                    if plugin.manifest.updated.is_empty() {
                        String::new()
                    } else {
                        format!(" · updated {}", plugin.manifest.updated)
                    }
                ))
                .small()
                .weak(),
            );
            if !plugin.manifest.description.is_empty() {
                ui.add(egui::Label::new(&plugin.manifest.description).wrap(true));
            }
            if !plugin.missing_deps.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "⚠ Missing dependencies: {}",
                        plugin.missing_deps.join(", ")
                    ))
                    .small()
                    .color(egui::Color32::from_rgb(255, 180, 80)),
                );
            }
            if !plugin.has_scripts {
                ui.label(
                    egui::RichText::new("No scripts/ yet — Lua comes later.")
                        .small()
                        .weak()
                        .italics(),
                );
            }
            for warn in plugin.warnings.iter() {
                ui.label(egui::RichText::new(format!("• {}", warn)).small().weak());
            }
        });
    });
    toggle_to
}

/// Render one roomy browser card (same data as the row, plus dependency +
/// compat + path details for the big window).
fn render_plugin_card(ui: &mut egui::Ui, plugin: &plugins::PluginInfo) -> Option<bool> {
    let mut toggle_to: Option<bool> = None;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(&plugin.manifest.name)
                            .strong()
                            .size(15.0),
                    );
                    ui.label(
                        egui::RichText::new(plugin.manifest.source.label())
                            .small()
                            .strong()
                            .color(plugin_source_color(plugin.manifest.source)),
                    );
                });
                ui.label(
                    egui::RichText::new(format!(
                        "v{} by {} · id `{}`",
                        plugin.manifest.version, plugin.manifest.author, plugin.manifest.id
                    ))
                    .small()
                    .weak()
                    .monospace(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if plugin.enabled { "Disable" } else { "Enable" };
                if ui.button(label).clicked() {
                    toggle_to = Some(!plugin.enabled);
                }
            });
        });
        if !plugin.manifest.description.is_empty() {
            ui.add(egui::Label::new(&plugin.manifest.description).wrap(true));
        }
        let mut meta: Vec<String> = Vec::new();
        if !plugin.manifest.updated.is_empty() {
            meta.push(format!("Updated {}", plugin.manifest.updated));
        }
        if let Some(game_min) = &plugin.manifest.game_min {
            meta.push(format!("Game ≥ {}", game_min));
        }
        meta.push(if plugin.has_scripts {
            "scripts/ present".to_string()
        } else {
            "scripts/ pending".to_string()
        });
        ui.label(egui::RichText::new(meta.join(" · ")).small().weak());
        if plugin.manifest.dependencies.is_empty() {
            ui.label(
                egui::RichText::new("No dependencies.")
                    .small()
                    .weak()
                    .italics(),
            );
        } else {
            let deps: Vec<String> = plugin
                .manifest
                .dependencies
                .iter()
                .map(|d| match &d.min_version {
                    Some(v) => format!("{} (≥ {})", d.id, v),
                    None => d.id.clone(),
                })
                .collect();
            ui.label(egui::RichText::new(format!("Depends on: {}", deps.join(", "))).small());
        }
        if !plugin.missing_deps.is_empty() {
            ui.label(
                egui::RichText::new(format!(
                    "⚠ Missing: {} — install it first or this plugin may not work.",
                    plugin.missing_deps.join(", ")
                ))
                .small()
                .color(egui::Color32::from_rgb(255, 180, 80)),
            );
        }
        ui.label(
            egui::RichText::new(plugin.path.display().to_string())
                .small()
                .weak()
                .monospace(),
        );
    });
    toggle_to
}

impl LauncherApp {
    /// Big Plugin Browser window (separate OS window, ~920x600).
    /// Called every frame while `show_plugin_browser` is set; the viewport
    /// closes itself via the OS close button (tracked with close_requested).
    fn show_plugin_browser_window(&mut self, ctx: &egui::Context, theme: &mtt_theme::Theme) {
        // Close button on the OS window clears the flag next frame.
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("mtt-plugin-browser"),
            egui::ViewportBuilder::default()
                .with_title("Milk Toast Taco — Plugin Browser")
                .with_inner_size([920.0, 600.0])
                .with_min_inner_size([720.0, 440.0]),
            |ctx, class| {
                theme_ui::apply(ctx, theme);
                if class == egui::ViewportClass::Embedded {
                    // Backend without multi-viewport support: fall back to a
                    // large modal inside the launcher window.
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label("Multi-window not supported here — showing embedded browser:");
                        self.render_plugin_browser_contents(ui);
                    });
                    return;
                }
                if ctx.input(|i| i.viewport().close_requested()) {
                    self.show_plugin_browser = false;
                }
                egui::TopBottomPanel::top("browser_header").show(ctx, |ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.heading("🧩 Plugin Browser");
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui.button("✕ Close").clicked() {
                                    self.show_plugin_browser = false;
                                }
                                if ui.button("⟳ Refresh").clicked() {
                                    self.refresh_plugins();
                                }
                            },
                        );
                    });
                    ui.label(
                        egui::RichText::new(
                            "Explore Official (ships with the game) and Community (third-party) plugins.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Show:");
                        ui.selectable_value(
                            &mut self.plugin_browser_tab,
                            PluginBrowserTab::Official,
                            PluginBrowserTab::Official.label(),
                        );
                        ui.selectable_value(
                            &mut self.plugin_browser_tab,
                            PluginBrowserTab::Community,
                            PluginBrowserTab::Community.label(),
                        );
                        ui.add_space(12.0);
                        ui.label("Search:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.plugin_search)
                                .hint_text("name, author, id…")
                                .desired_width(220.0),
                        );
                        if !self.plugin_search.is_empty() && ui.small_button("Clear").clicked() {
                            self.plugin_search.clear();
                        }
                    });
                    ui.add_space(6.0);
                });
                egui::TopBottomPanel::bottom("browser_footer").show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} plugin(s) · {} enabled",
                                self.plugins.len(),
                                self.plugin_enabled_count()
                            ))
                            .small()
                            .weak(),
                        );
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.label(
                                    egui::RichText::new(
                                        "Community downloads arrive later — drop folders under data/plugins/community/ for now.",
                                    )
                                    .small()
                                    .weak()
                                    .italics(),
                                );
                            },
                        );
                    });
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    self.render_plugin_browser_contents(ui);
                });
            },
        );
    }

    /// Scrollable card list shared by the viewport + embedded fallback.
    fn render_plugin_browser_contents(&mut self, ui: &mut egui::Ui) {
        let needle = self.plugin_search.trim().to_lowercase();
        let want_source = match self.plugin_browser_tab {
            PluginBrowserTab::Official => plugins::PluginSource::Official,
            PluginBrowserTab::Community => plugins::PluginSource::Community,
        };
        // Collect toggles first (borrow-safe), persist after the scroll area.
        let mut toggles: Vec<(String, bool)> = Vec::new();
        let mut shown = 0usize;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let mut any_in_tab = false;
            for plugin in self.plugins.iter().filter(|p| p.manifest.source == want_source) {
                any_in_tab = true;
                if !Self::plugin_matches_search(plugin, &needle) {
                    continue;
                }
                shown += 1;
                if let Some(to) = render_plugin_card(ui, plugin) {
                    toggles.push((plugin.manifest.id.clone(), to));
                }
                ui.add_space(8.0);
            }
            if !any_in_tab {
                ui.add_space(12.0);
                match self.plugin_browser_tab {
                    PluginBrowserTab::Official => {
                        ui.label("No official plugins found. Reinstall or check data/plugins/official/.");
                    }
                    PluginBrowserTab::Community => {
                        ui.label(
                            egui::RichText::new("No community plugins installed yet.").strong(),
                        );
                        ui.label("Downloaded plugins will land under data/plugins/community/ — each a folder with a plugin.xml manifest.");
                        ui.label(
                            egui::RichText::new("One-click downloads are coming soon!")
                                .small()
                                .weak()
                                .italics(),
                        );
                    }
                }
            } else if shown == 0 {
                ui.label(format!("No matches for \"{}\".", self.plugin_search.trim()));
            }
            if !self.plugins_warnings.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("Scan warnings:").small().strong());
                for warn in self.plugins_warnings.clone() {
                    ui.label(
                        egui::RichText::new(format!("• {}", warn))
                            .small()
                            .weak(),
                    );
                }
            }
        });
        for (id, enabled) in toggles {
            self.set_plugin_enabled(&id, enabled);
        }
    }

    fn show_mod_repo_window(&mut self, ctx: &egui::Context, theme: &mtt_theme::Theme) {
        let mut actions = Vec::new();
        let mut refresh_requested = false;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("mtt-mod-repo"),
            egui::ViewportBuilder::default()
                .with_title("Milk Toast Taco — MTT Repo")
                .with_inner_size([1040.0, 720.0])
                .with_min_inner_size([780.0, 520.0]),
            |ctx, class| {
                theme_ui::apply(ctx, theme);
                if class == egui::ViewportClass::Embedded {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label("Multi-window not supported here — showing the mod manager:");
                        self.render_mod_repo_contents(ui, &mut actions);
                    });
                    self.render_mod_uninstall_confirmation(ctx);
                    return;
                }
                if ctx.input(|input| input.viewport().close_requested()) {
                    self.show_mod_repo_window = false;
                }
                egui::TopBottomPanel::top("mod_repo_header").show(ctx, |ui| {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.heading("📦 MTT Repo");
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                if ui.button("✕ Close").clicked() {
                                    self.show_mod_repo_window = false;
                                }
                                if ui.button("⟳ Refresh").clicked() {
                                    refresh_requested = true;
                                }
                            },
                        );
                    });
                    ui.label(
                        egui::RichText::new(
                            "Manage local MTT mods. Changes to enabled mods are picked up the next time a game starts.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Search:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.mod_repo_search)
                                .hint_text("name, author, type, description…")
                                .desired_width(300.0),
                        );
                        if !self.mod_repo_search.is_empty()
                            && ui.small_button("Clear").clicked()
                        {
                            self.mod_repo_search.clear();
                        }
                        ui.separator();
                        if ui.button("Open Mods Folder").clicked() {
                            self.open_mods_folder();
                        }
                        if ui.button("Convert FS22 Mod").clicked() {
                            self.launch_modding_toolkit(true);
                        }
                        let mut global_enabled = self.mods_enabled;
                        if ui.checkbox(&mut global_enabled, "Mods enabled").changed() {
                            self.mods_enabled = global_enabled;
                            self.save_options();
                        }
                    });
                    ui.add_space(6.0);
                });
                egui::TopBottomPanel::bottom("mod_repo_footer").show(ctx, |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} installed · {} enabled · {}",
                            self.installed_mods.len(),
                            self.installed_mods
                                .iter()
                                .filter(|installed_mod| installed_mod.enabled)
                                .count(),
                            if self.mods_directory.is_empty() {
                                "mods folder unavailable"
                            } else {
                                &self.mods_directory
                            }
                        ))
                        .small()
                        .weak()
                        .monospace(),
                    );
                });
                egui::CentralPanel::default().show(ctx, |ui| {
                    self.render_mod_repo_contents(ui, &mut actions);
                });
                self.render_mod_uninstall_confirmation(ctx);
            },
        );
        if refresh_requested {
            self.refresh_mods();
            self.status_message = format!(
                "MTT Repo refreshed ({} MTT mod(s), {} FS mod(s)).",
                self.installed_mods.len(),
                self.fs_mods.len()
            );
        }
        for action in actions {
            match action {
                ModRepoAction::SetEnabled(installed_mod, enabled) => {
                    self.set_installed_mod_enabled(&installed_mod, enabled);
                }
                ModRepoAction::Uninstall(installed_mod) => {
                    self.pending_mod_uninstall = Some(installed_mod);
                }
            }
        }
    }

    fn render_mod_repo_contents(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ModRepoAction>) {
        let needle = self.mod_repo_search.trim().to_lowercase();
        let mods = self.installed_mods.clone();
        let has_mods = !mods.is_empty();
        egui::ScrollArea::vertical().show(ui, |ui| {
            if !has_mods {
                ui.add_space(12.0);
                ui.label(egui::RichText::new("No local MTT mods found yet.").strong());
                ui.label(
                    egui::RichText::new(
                        "Drop a mod folder or ZIP containing moddata.xml into the mods folder.",
                    )
                    .small()
                    .weak(),
                );
            }
            let mut shown = 0usize;
            for installed_mod in &mods {
                if !mod_matches_search(installed_mod, &needle) {
                    continue;
                }
                shown += 1;
                let disabled = !installed_mod.enabled;
                let card = if disabled {
                    egui::Frame::group(ui.style())
                        .fill(egui::Color32::from_rgb(55, 24, 24))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(135, 55, 55),
                        ))
                } else {
                    egui::Frame::group(ui.style())
                };
                card.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let title = egui::RichText::new(&installed_mod.manifest.name)
                                    .strong()
                                    .size(17.0);
                                ui.label(if disabled {
                                    title.color(egui::Color32::from_rgb(255, 115, 115))
                                } else {
                                    title
                                });
                                ui.label(
                                    egui::RichText::new(installed_mod.source.label())
                                        .small()
                                        .weak(),
                                );
                                if disabled {
                                    ui.label(
                                        egui::RichText::new("DISABLED")
                                            .small()
                                            .strong()
                                            .color(egui::Color32::from_rgb(255, 105, 105)),
                                    );
                                }
                            });
                            ui.label(format!(
                                "{} · version {} · by {}",
                                installed_mod.manifest.id,
                                installed_mod.manifest.version,
                                installed_mod.manifest.author
                            ));
                            ui.label(
                                egui::RichText::new(installed_mod.location.display().to_string())
                                    .small()
                                    .weak()
                                    .monospace(),
                            );
                            if !installed_mod.manifest.description.is_empty() {
                                ui.label(&installed_mod.manifest.description);
                            }
                            let mut metadata = Vec::new();
                            if !installed_mod.manifest.required_mtt_version.is_empty() {
                                metadata.push(format!(
                                    "Requires MTT {}",
                                    installed_mod.manifest.required_mtt_version
                                ));
                            }
                            if !installed_mod.manifest.release_date.is_empty() {
                                metadata.push(format!(
                                    "Released {}",
                                    installed_mod.manifest.release_date
                                ));
                            }
                            if !installed_mod.manifest.license.is_empty() {
                                metadata.push(format!("License: {}", installed_mod.manifest.license));
                            }
                            if !metadata.is_empty() {
                                ui.label(egui::RichText::new(metadata.join(" · ")).small().weak());
                            }
                        });
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.push_id(installed_mod.location.clone(), |ui| {
                                    ui.menu_button("⋯", |ui| {
                                        if ui
                                            .button(if installed_mod.enabled {
                                                "Disable"
                                            } else {
                                                "Enable"
                                            })
                                            .clicked()
                                        {
                                            actions.push(ModRepoAction::SetEnabled(
                                                installed_mod.clone(),
                                                !installed_mod.enabled,
                                            ));
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(
                                                egui::RichText::new("Uninstall")
                                                    .color(egui::Color32::from_rgb(255, 115, 115)),
                                            )
                                            .clicked()
                                        {
                                            actions.push(ModRepoAction::Uninstall(
                                                installed_mod.clone(),
                                            ));
                                            ui.close_menu();
                                        }
                                    });
                                });
                            },
                        );
                    });
                });
                ui.add_space(8.0);
            }
            if shown == 0 && has_mods {
                ui.label(format!("No matches for \"{}\".", self.mod_repo_search.trim()));
            }
            if !self.mods_warnings.is_empty() {
                ui.separator();
                ui.label(egui::RichText::new("MTT mod scan warnings").strong());
                for warning in &self.mods_warnings {
                    ui.label(
                        egui::RichText::new(format!("Warning: {warning}"))
                            .small()
                            .color(egui::Color32::from_rgb(255, 180, 80)),
                    );
                }
            }
            ui.separator();
            egui::CollapsingHeader::new(format!(
                "Farming Simulator mod inventory ({})",
                self.fs_mods.len()
            ))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Read-only inventory. These packages are not loaded or converted automatically.",
                    )
                    .small()
                    .weak(),
                );
                for fs_mod in &self.fs_mods {
                    let mut kinds = Vec::new();
                    if fs_mod.has_vehicle {
                        kinds.push("Vehicle");
                    }
                    if fs_mod.has_scripts {
                        kinds.push("Script");
                    }
                    if kinds.is_empty() {
                        kinds.push("Unclassified");
                    }
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.label(egui::RichText::new(&fs_mod.title).strong());
                        ui.label(format!(
                            "{} · {} · version {} · by {}",
                            fs_mod.source.label(),
                            kinds.join(", "),
                            if fs_mod.version.is_empty() {
                                "Unknown"
                            } else {
                                &fs_mod.version
                            },
                            if fs_mod.author.is_empty() {
                                "Unknown"
                            } else {
                                &fs_mod.author
                            }
                        ));
                        if !fs_mod.description.is_empty() {
                            ui.label(&fs_mod.description);
                        }
                    });
                    ui.add_space(6.0);
                }
                for warning in &self.fs_mods_warnings {
                    ui.label(
                        egui::RichText::new(format!("Warning: {warning}"))
                            .small()
                            .color(egui::Color32::from_rgb(255, 180, 80)),
                    );
                }
            });
        });
    }

    fn render_mod_uninstall_confirmation(&mut self, ctx: &egui::Context) {
        let Some(installed_mod) = self.pending_mod_uninstall.clone() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut confirm = false;
        egui::Window::new("Uninstall mod?")
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(format!(
                    "Move '{}' to the Recycle Bin?",
                    installed_mod.manifest.name
                ));
                ui.label(
                    egui::RichText::new("You can restore it later from the Recycle Bin.")
                        .small()
                        .weak(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                    if ui
                        .button(
                            egui::RichText::new("Uninstall")
                                .color(egui::Color32::from_rgb(255, 115, 115)),
                        )
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if confirm {
            self.pending_mod_uninstall = None;
            self.uninstall_installed_mod(&installed_mod);
        } else if cancel || !open {
            self.pending_mod_uninstall = None;
        }
    }
}

enum ModRepoAction {
    SetEnabled(modding::InstalledMod, bool),
    Uninstall(modding::InstalledMod),
}

fn mod_matches_search(installed_mod: &modding::InstalledMod, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    format!(
        "{} {} {} {} {}",
        installed_mod.manifest.id,
        installed_mod.manifest.name,
        installed_mod.manifest.author,
        installed_mod.manifest.description,
        installed_mod.source.label()
    )
    .to_lowercase()
    .contains(needle)
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let theme = self.theme_catalog.active_theme().clone();
        theme_ui::apply(ctx, &theme);

        // Big Plugin Browser lives in its own OS window (viewport) so it
        // can be far larger than the fixed-size launcher window.
        if self.show_plugin_browser {
            self.show_plugin_browser_window(ctx, &theme);
        }
        if self.show_mod_repo_window {
            self.show_mod_repo_window(ctx, &theme);
        }
        if self.show_vehicle_creator {
            tools::show_vehicle_creator_window(
                ctx,
                &mut self.show_vehicle_creator,
                &mut self.vehicle_creator,
                &game_root(),
                &theme,
            );
        }
        if self.show_vector_art {
            tools::show_vector_art_window(
                ctx,
                &mut self.show_vector_art,
                &mut self.vector_art,
                &game_root(),
                &theme,
            );
        }

        // Keep the Game2D notice above the profile controls and launcher logo.
        egui::TopBottomPanel::top("game2d_notice_banner")
            .frame(
                egui::Frame::none().fill(egui::Color32::from_rgb(255, 220, 90)),
            )
            .show(ctx, |ui| {
                ui.add_space(6.0);
                let banner_text = egui::RichText::new(
                    "From MTT V0.2.0, Game2D will no longer be supported. If you'd like to access it, please download Milk Toast Taco V0.1.0.",
                )
                .strong()
                .color(egui::Color32::BLACK);
                let mut banner_job = egui::WidgetText::from(banner_text).into_layout_job(
                    ui.style(),
                    egui::FontSelection::Default,
                    egui::Align::Center,
                );
                banner_job.halign = egui::Align::Center;
                ui.add(egui::Label::new(banner_job).wrap(true));
                ui.add_space(6.0);
            });

        // Profile button pinned to the top-right corner.
        egui::TopBottomPanel::top("profile_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(self.profile_button_label()).clicked() {
                        self.show_profile_menu = !self.show_profile_menu;
                        self.profile_error.clear();
                    }
                    if ui.small_button("🎨 Themes").clicked() {
                        self.show_theme_menu = !self.show_theme_menu;
                    }
                });
            });
        });

        // Header Panel
        egui::TopBottomPanel::top("header").show(ctx, |ui| {
            ui.add_space(8.0);
            ui.vertical_centered(|ui| {
                if let Some(logo) = &self.logo_texture {
                    let tex_size = logo.size_vec2();
                    let max_width = 360.0;
                    let scale = max_width / tex_size.x;
                    let display_size = egui::Vec2::new(max_width, tex_size.y * scale);
                    ui.image((logo.id(), display_size));
                } else {
                    // Fallback if logo failed to load
                    ui.heading(
                        egui::RichText::new("WELCOME TO MILK TOAST TACO")
                            .size(22.0)
                            .strong()
                            .color(egui::Color32::from_rgb(255, 180, 50)),
                    );
                }
                ui.label(
                    egui::RichText::new("The Premier Simulation Experience")
                        .italics()
                        .small(),
                );
            });
            ui.add_space(8.0);
        });

        // Profile popup menu.
        if self.show_profile_menu {
            let mut close_menu = false;
            let mut select: Option<u8> = None;
            let mut delete: Option<u8> = None;
            let mut rename: Option<u8> = None;
            let mut rename_confirm: Option<u8> = None;
            let mut create = false;

            egui::Window::new("👤 Profiles & Saves")
                .collapsible(false)
                .resizable(false)
                .min_size(egui::Vec2::new(430.0, 320.0))
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{}/{} profiles (IDs 1–{})",
                        self.profiles.len(),
                        MAX_PROFILES,
                        MAX_PROFILES
                    ));
                    ui.label(
                        egui::RichText::new(
                            "Manage your profiles and legacy Game2D saves here.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.separator();

                    if self.profiles.is_empty() {
                        ui.label("No profiles yet — create your first one below!");
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(230.0)
                            .show(ui, |ui| {
                                for p in self.profiles.clone() {
                                    let is_active = Some(p.id) == self.active_profile_id;
                                    let marker = if is_active { "●" } else { "○" };
                                    ui.horizontal(|ui| {
                                        ui.label(format!(
                                            "{} #{} — {}",
                                            marker, p.id, p.name
                                        ));
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("Delete").clicked() {
                                                    delete = Some(p.id);
                                                }
                                                if ui.small_button("Rename").clicked() {
                                                    rename = Some(p.id);
                                                }
                                                if is_active {
                                                    ui.add_enabled(
                                                        false,
                                                        egui::Button::new("Active").small(),
                                                    );
                                                } else if ui.small_button("Select").clicked() {
                                                    select = Some(p.id);
                                                }
                                            },
                                        );
                                    });
                                    // Save line: what this profile's save holds.
                                    ui.horizontal(|ui| {
                                        ui.add_space(18.0);
                                        match &p.save {
                                            Some(save) if save.unreadable => {
                                                ui.label(
                                                    egui::RichText::new(
                                                        "save unreadable — the file is there but its header is broken",
                                                    )
                                                    .small()
                                                    .weak(),
                                                );
                                            }
                                            Some(save) => {
                                                let size_kb = save.size_bytes as f64 / 1024.0;
                                                let created = format_unix_date(save.created_unix);
                                                let mut line = format!(
                                                    "save: {} · {:.1} KB",
                                                    save.name, size_kb
                                                );
                                                if !created.is_empty() {
                                                    line.push_str(&format!(" · since {}", created));
                                                }
                                                ui.label(
                                                    egui::RichText::new(line).small().weak(),
                                                );
                                            }
                                            None => {
                                                ui.label(egui::RichText::new("no save yet").small().weak().italics());
                                            }
                                        }
                                    });
                                    // Inline rename box for the profile.
                                    if self.renaming_profile_id == Some(p.id) {
                                        ui.horizontal(|ui| {
                                            ui.add_space(18.0);
                                            let response = ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.rename_profile_name,
                                                )
                                                .hint_text("New name…")
                                                .desired_width(160.0),
                                            );
                                            if ui.small_button("✔").clicked() {
                                                rename_confirm = Some(p.id);
                                            }
                                            if ui.small_button("✕").clicked() {
                                                self.renaming_profile_id = None;
                                                self.rename_profile_name.clear();
                                            }
                                            if response.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                            {
                                                rename_confirm = Some(p.id);
                                            }
                                        });
                                    }
                                    ui.separator();
                                }
                            });
                    }

                    ui.separator();
                    ui.label("Create new profile:");
                    ui.horizontal(|ui| {
                        let name_response = ui.add(
                            egui::TextEdit::singleline(&mut self.new_profile_name)
                                .hint_text("Profile name…")
                                .desired_width(180.0),
                        );
                        let can_create = self.profiles.len() < MAX_PROFILES;
                        if ui
                            .add_enabled(can_create, egui::Button::new("Create"))
                            .clicked()
                        {
                            create = true;
                        }
                        if name_response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            create = true;
                        }
                    });
                    if self.profiles.len() >= MAX_PROFILES {
                        ui.label(format!(
                            "Profile limit reached (max {}).",
                            MAX_PROFILES
                        ));
                    }
                    if !self.profile_error.is_empty() {
                        ui.label(
                            egui::RichText::new(&self.profile_error)
                                .color(egui::Color32::from_rgb(255, 120, 120))
                                .small(),
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Close").clicked() {
                            close_menu = true;
                        }
                        if let Some(name) = self.active_profile_name() {
                            ui.label(
                                egui::RichText::new(format!("Active: {}", name))
                                    .small()
                                    .italics(),
                            );
                        }
                    });
                    ui.label(
                        egui::RichText::new(
                            "Deleting a profile deletes its save too — there is only one.",
                        )
                        .small()
                        .weak(),
                    );
                });

            if let Some(id) = select {
                self.select_profile(id);
            }
            if let Some(id) = delete {
                self.delete_profile(id);
            }
            if let Some(id) = rename {
                self.renaming_profile_id = Some(id);
                self.rename_profile_name = self
                    .profiles
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
            }
            if let Some(id) = rename_confirm {
                let new_name = self.rename_profile_name.clone();
                self.rename_profile(id, &new_name);
            }
            if create {
                self.create_profile();
            }
            if close_menu {
                self.show_profile_menu = false;
                self.profile_error.clear();
            }
        }

        // Theme styling changes egui chrome while explicit HUD/menu painting
        // retains its authored colors.
        if self.show_theme_menu {
            let mut selected_theme = None;
            let mut refresh = false;
            let mut open_folder = false;
            let mut close = false;
            egui::Window::new("🎨 Themes")
                .collapsible(false)
                .resizable(false)
                .default_width(360.0)
                .show(ctx, |ui| {
                    ui.label("Choose a theme for the Launcher and Game3D.");
                    ui.label(
                        egui::RichText::new(
                            "Install XML theme files in the themes folder, then refresh.",
                        )
                        .small()
                        .weak(),
                    );
                    ui.separator();
                    for theme in &self.theme_catalog.themes {
                        if ui
                            .radio(theme.id == self.theme_catalog.active_id, &theme.name)
                            .clicked()
                        {
                            selected_theme = Some(theme.id.clone());
                        }
                        if theme.id == self.theme_catalog.active_id && !theme.description.is_empty()
                        {
                            ui.label(egui::RichText::new(&theme.description).small().weak());
                        }
                        if theme.id == self.theme_catalog.active_id
                            && !theme.author.is_empty()
                            && !theme.builtin
                        {
                            ui.label(
                                egui::RichText::new(format!(
                                    "By {} · version {}",
                                    theme.author, theme.version
                                ))
                                .small()
                                .weak(),
                            );
                        }
                    }
                    if !self.theme_catalog.warnings.is_empty() {
                        ui.separator();
                        for warning in &self.theme_catalog.warnings {
                            ui.label(
                                egui::RichText::new(warning)
                                    .small()
                                    .color(ui.visuals().warn_fg_color),
                            );
                        }
                    }
                    if !self.theme_error.is_empty() {
                        ui.label(
                            egui::RichText::new(&self.theme_error)
                                .small()
                                .color(ui.visuals().error_fg_color),
                        );
                    }
                    ui.separator();
                    ui.horizontal(|ui| {
                        if ui.button("Open themes folder").clicked() {
                            open_folder = true;
                        }
                        if ui.button("Refresh").clicked() {
                            refresh = true;
                        }
                        if ui.button("Close").clicked() {
                            close = true;
                        }
                    });
                });
            if let Some(id) = selected_theme {
                self.select_theme(&id);
            }
            if refresh {
                self.refresh_themes();
            }
            if open_folder {
                self.open_themes_folder();
            }
            if close {
                self.show_theme_menu = false;
            }
        }

        // Bottom Status Bar
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Status:").strong());
                let response = ui.label(&self.status_message);
                if let Some(details) = self.status_details.as_ref().filter(|_| {
                    self.status_message.starts_with("Could not launch ")
                        || self.status_message.starts_with("Failed to launch ")
                }) {
                    response.on_hover_text(details);
                }
            });
        });

        // Central Panel
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |columns| {
                // Left Column: Navigation & Action Menu
                columns[0].vertical(|ui| {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("PLAY").heading().small());
                    ui.separator();

                    if ui
                        .add_sized(
                            [220.0, 32.0],
                            egui::Button::new("Play 3D (Experimental)"),
                        )
                        .clicked()
                    {
                        self.open_game3d_world_menu();
                    }
                    if ui
                        .add_sized(
                            [220.0, 32.0],
                            egui::Button::new("Play 3D (Multiplayer)"),
                        )
                        .clicked()
                    {
                        self.open_game3d_multiplayer_menu();
                    }
                    ui.add_space(15.0);
                    ui.label(egui::RichText::new("SETTINGS & COMMUNITY").heading().small());
                    ui.separator();

                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("MTT Repo"))
                        .clicked()
                    {
                        self.active_view = ActiveView::ModRepo;
                        self.show_mod_repo_window = true;
                        self.refresh_mods();
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Plugins"))
                        .clicked()
                    {
                        self.active_view = ActiveView::Plugins;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Tools"))
                        .clicked()
                    {
                        self.active_view = ActiveView::Tools;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Options"))
                        .clicked()
                    {
                        self.active_view = ActiveView::Options;
                    }
                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Patchnotes + Updates"))
                        .clicked()
                    {
                        self.active_view = ActiveView::PatchNotes;
                    }

                    ui.add_space(20.0);
                    ui.separator();
                    if ui
                        .add_sized(
                            [220.0, 30.0],
                            egui::Button::new("❌ Quit").fill(egui::Color32::from_rgb(120, 30, 30)),
                        )
                        .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });

                // Right Column: Dynamic Content Panel
                columns[1].vertical(|ui| {
                    ui.add_space(10.0);
                    match self.active_view {
                        ActiveView::Home => {
                            ui.heading("Welcome to Milk Toast Taco!");
                            ui.label("Select a mode on the left to jump directly into the game!");
                            if let Some(name) = self.active_profile_name() {
                                if let Some(id) = self.active_profile_id {
                                    ui.label(format!(
                                        "Active profile: #{} — {}",
                                        id, name
                                    ));
                                    // Show what the active profile's save holds.
                                    if let Some(save) = self
                                        .profiles
                                        .iter()
                                        .find(|p| p.id == id)
                                        .and_then(|p| p.save.as_ref())
                                    {
                                        let size_kb = save.size_bytes as f64 / 1024.0;
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Save: {} · {:.1} KB",
                                                save.name, size_kb
                                            ))
                                            .small()
                                            .weak(),
                                        );
                                    }
                                }
                            } else {
                                ui.label(
                                    "No profile selected — click the profile button (top right) to create one.",
                                );
                            }
                            ui.add_space(10.0);
                            ui.label("Note: Contains 0% Milk, 0% Toast, and 0% Tacos.");
                        }
                        ActiveView::ModRepo => {
                            ui.heading("MTT Repo");
                            ui.label("The mod manager is open in its own window.");
                            if ui.button("Open MTT Repo").clicked() {
                                self.show_mod_repo_window = true;
                                self.refresh_mods();
                            }
                        }
                        ActiveView::Plugins => {
                            ui.horizontal(|ui| {
                                ui.heading("Plugins");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("⟳ Refresh").clicked() {
                                            self.refresh_plugins();
                                            self.status_message = format!(
                                                "Plugins refreshed ({} found, {} enabled).",
                                                self.plugins.len(),
                                                self.plugin_enabled_count()
                                            );
                                        }
                                    },
                                );
                            });
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} installed · {} enabled · data/plugins/",
                                    self.plugins.len(),
                                    self.plugin_enabled_count()
                                ))
                                .small()
                                .weak()
                                .monospace(),
                            );
                            ui.separator();
                            if ui
                                .add_sized(
                                    [260.0, 32.0],
                                    egui::Button::new("🧩 Open Plugin Browser"),
                                )
                                .clicked()
                            {
                                self.show_plugin_browser = true;
                            }
                            ui.label(
                                egui::RichText::new(
                                    "Explore Official + Community plugins in a big window. Official ships with the game (toggle only); Community fills up via future downloads.",
                                )
                                .small()
                                .weak(),
                            );
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new("Installed plugins:").strong());
                            // Toggle clicks are collected then persisted after
                            // the scroll borrow ends.
                            let mut toggles: Vec<(String, bool)> = Vec::new();
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                if self.plugins.is_empty() {
                                    ui.label("No plugins found under data/plugins/. Hit Refresh!");
                                }
                                // Clone-free iteration: render rows by index so
                                // the toggle borrow stays inside the closure.
                                for idx in 0..self.plugins.len() {
                                    if let Some(to) =
                                        render_plugin_row(ui, &self.plugins[idx])
                                    {
                                        toggles.push((
                                            self.plugins[idx].manifest.id.clone(),
                                            to,
                                        ));
                                    }
                                    ui.separator();
                                }
                                if !self.plugins_warnings.is_empty() {
                                    ui.label(
                                        egui::RichText::new("Scan warnings:")
                                            .small()
                                            .strong(),
                                    );
                                    for warn in self.plugins_warnings.clone() {
                                        ui.label(
                                            egui::RichText::new(format!("• {}", warn))
                                                .small()
                                                .weak(),
                                        );
                                    }
                                }
                            });
                            for (id, enabled) in toggles {
                                self.set_plugin_enabled(&id, enabled);
                            }
                        }
                        ActiveView::Tools => {
                            ui.heading("Tools");
                            ui.separator();
                            ui.label("Edit MML scripts or prepare Farming Simulator mods.");
                            ui.add_space(8.0);
                            if ui
                                .add_sized(
                                    [260.0, 64.0],
                                    egui::Button::new("Mod Editor\nOpen or create an MML project"),
                                )
                                .clicked()
                            {
                                self.launch_modding_toolkit(false);
                            }
                            ui.add_space(8.0);
                            if ui
                                .add_sized(
                                    [260.0, 64.0],
                                    egui::Button::new(
                                        "MTT Mod Converter\nConvert an FS22 mod folder or ZIP",
                                    ),
                                )
                                .clicked()
                            {
                                self.launch_modding_toolkit(true);
                            }
                        }
                        ActiveView::Options => {
                            ui.heading("Launcher & Game Options");
                            ui.separator();
                            ui.label(
                                egui::RichText::new(format!(
                                    "Saved to {}",
                                    main_config_path().display()
                                ))
                                .small()
                                .weak()
                                .monospace(),
                            );
                            ui.add_space(4.0);

                            egui::ScrollArea::vertical().show(ui, |ui| {
                                // Each toggle saves straight to main_config.xml.
                                if ui.checkbox(&mut self.has_numpad, "Has Numpad").changed() {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Numpad support {}.",
                                        if self.has_numpad { "enabled" } else { "disabled" }
                                    );
                                }
                                if ui.checkbox(&mut self.mods_enabled, "Mods Enabled").changed() {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Mods {}.",
                                        if self.mods_enabled { "enabled" } else { "disabled" }
                                    );
                                }
                                // Multiplayer is forced off while offline.
                                let multiplayer_resp = ui.add_enabled(
                                    !self.offline_mode,
                                    egui::Checkbox::new(
                                        &mut self.multiplayer_enabled,
                                        "Multiplayer Enabled",
                                    ),
                                );
                                if multiplayer_resp.changed() {
                                    if self.offline_mode {
                                        self.multiplayer_enabled = false;
                                        self.status_message =
                                            "Disable Offline Mode to use multiplayer!".to_string();
                                    } else {
                                        self.save_options();
                                        self.status_message = format!(
                                            "Multiplayer {}.",
                                            if self.multiplayer_enabled {
                                                "enabled"
                                            } else {
                                                "disabled"
                                            }
                                        );
                                    }
                                }
                                if ui
                                    .checkbox(&mut self.controller_enabled, "Controller Enabled")
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Controller support {}.",
                                        if self.controller_enabled { "enabled" } else { "disabled" }
                                    );
                                }
                                if ui
                                    .checkbox(&mut self.send_crash_reports, "Send Crash Reports?")
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Crash reports {}.",
                                        if self.send_crash_reports { "enabled" } else { "disabled" }
                                    );
                                }

                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);

                                // Graphics + simulation presets.
                                let prev_graphics = self.graphics_mode;
                                let prev_simulation = self.simulation_mode;
                                ui.horizontal(|ui| {
                                    ui.label("Graphics Mode:");
                                    egui::ComboBox::from_id_source("graphics_mode")
                                        .selected_text(self.graphics_mode.label())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.graphics_mode,
                                                GraphicsMode::Low,
                                                GraphicsMode::Low.label(),
                                            );
                                            ui.selectable_value(
                                                &mut self.graphics_mode,
                                                GraphicsMode::Medium,
                                                GraphicsMode::Medium.label(),
                                            );
                                            ui.selectable_value(
                                                &mut self.graphics_mode,
                                                GraphicsMode::High,
                                                GraphicsMode::High.label(),
                                            );
                                            ui.selectable_value(
                                                &mut self.graphics_mode,
                                                GraphicsMode::PcDetonator3000,
                                                GraphicsMode::PcDetonator3000.label(),
                                            );
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Simulation Mode:");
                                    egui::ComboBox::from_id_source("simulation_mode")
                                        .selected_text(self.simulation_mode.label())
                                        .show_ui(ui, |ui| {
                                            ui.selectable_value(
                                                &mut self.simulation_mode,
                                                SimulationMode::Low,
                                                SimulationMode::Low.label(),
                                            );
                                            ui.selectable_value(
                                                &mut self.simulation_mode,
                                                SimulationMode::High,
                                                SimulationMode::High.label(),
                                            );
                                        });
                                });
                                if self.graphics_mode != prev_graphics
                                    || self.simulation_mode != prev_simulation
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Graphics: {}, Simulation: {}.",
                                        self.graphics_mode.label(),
                                        self.simulation_mode.label()
                                    );
                                }

                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);

                                // Automatic updates are forced off while offline.
                                let updates_resp = ui.add_enabled(
                                    !self.offline_mode,
                                    egui::Checkbox::new(
                                        &mut self.automatic_updates,
                                        "Automatic Updates (Experimental)",
                                    ),
                                );
                                if updates_resp.changed() {
                                    if self.offline_mode {
                                        self.automatic_updates = false;
                                        self.status_message =
                                            "Disable Offline Mode to use automatic updates!"
                                                .to_string();
                                    } else {
                                        self.save_options();
                                        self.status_message = format!(
                                            "Automatic updates {}.",
                                            if self.automatic_updates {
                                                "enabled"
                                            } else {
                                                "disabled"
                                            }
                                        );
                                    }
                                }
                                if ui
                                    .checkbox(
                                        &mut self.ford_early_warning,
                                        "FoundOnRubbishDump (FORD) Early Warning System (Experimental)",
                                    )
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "FORD Early Warning System {}.",
                                        if self.ford_early_warning {
                                            "enabled"
                                        } else {
                                            "disabled"
                                        }
                                    );
                                }
                                if ui
                                    .checkbox(
                                        &mut self.rubberduck_anticheat,
                                        "RubberDuck Anti-Cheat System (Experimental)",
                                    )
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "RubberDuck Anti-Cheat {}.",
                                        if self.rubberduck_anticheat {
                                            "enabled"
                                        } else {
                                            "disabled"
                                        }
                                    );
                                }
                                if ui
                                    .checkbox(&mut self.offline_mode, "Offline Mode")
                                    .changed()
                                {
                                    if self.offline_mode {
                                        self.automatic_updates = false;
                                        self.multiplayer_enabled = false;
                                    }
                                    self.save_options();
                                    self.status_message = if self.offline_mode {
                                        "Offline Mode enabled — automatic updates + multiplayer disabled."
                                            .to_string()
                                    } else {
                                        "Offline Mode disabled.".to_string()
                                    };
                                }
                                if self.offline_mode {
                                    ui.label(
                                        egui::RichText::new(
                                            "Offline Mode forces automatic updates + multiplayer off.",
                                        )
                                        .small()
                                        .weak()
                                        .italics(),
                                    );
                                }
                                if ui
                                    .checkbox(
                                        &mut self.third_party_mod_repos,
                                        "Allow Third Party Mod Repositorys (Experimental)",
                                    )
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Third party mod repositories {}.",
                                        if self.third_party_mod_repos {
                                            "enabled"
                                        } else {
                                            "disabled"
                                        }
                                    );
                                }
                                ui.label(
                                    egui::RichText::new(
                                        "Third Party Mod Repositories not affiliated with MEEEEEE! Use at your own risk >:O",
                                    )
                                    .small()
                                    .weak()
                                    .italics(),
                                );
                                if ui
                                    .checkbox(
                                        &mut self.automatic_save_backups,
                                        "Automatic Save Backups",
                                    )
                                    .changed()
                                {
                                    self.save_options();
                                    self.status_message = format!(
                                        "Automatic save backups {}.",
                                        if self.automatic_save_backups {
                                            "enabled"
                                        } else {
                                            "disabled"
                                        }
                                    );
                                }

                                if !self.options_error.is_empty() {
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(&self.options_error)
                                            .color(egui::Color32::from_rgb(255, 120, 120))
                                            .small(),
                                    );
                                }
                                ui.add_space(4.0);
                                if ui.small_button("⟳ Reload from disk").clicked() {
                                    self.reload_options();
                                    self.status_message = "Options reloaded.".to_string();
                                }
                            });
                        }
                        ActiveView::PatchNotes => {
                            ui.horizontal(|ui| {
                                ui.heading("Patchnotes & Updates");
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("⟳ Refresh").clicked() {
                                            self.refresh_patch_notes();
                                            self.status_message = format!(
                                                "Patch notes refreshed ({} found).",
                                                self.patch_notes.len()
                                            );
                                        }
                                    },
                                );
                            });
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} note(s) · {}",
                                    self.patch_notes.len(),
                                    self.patch_notes_dir
                                ))
                                .small()
                                .weak()
                                .monospace(),
                            );
                            ui.separator();
                            if !self.patch_notes_error.is_empty() {
                                ui.label(
                                    egui::RichText::new(&self.patch_notes_error)
                                        .color(egui::Color32::from_rgb(255, 120, 120))
                                        .small(),
                                );
                                ui.separator();
                            }
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                if self.patch_notes.is_empty() {
                                    ui.label(
                                        "No patch notes found yet. Add DD_MM_YYYY.md files under docs/patch_notes/!",
                                    );
                                }
                                for (idx, note) in self.patch_notes.iter().enumerate() {
                                    render_patch_note(ui, note, idx == 0);
                                    ui.separator();
                                }
                            });
                        }
                    }
                });
            });
        });
        self.render_game3d_world_menu(ctx);
        self.render_game3d_multiplayer_menu(ctx);
    }
}

#[cfg(test)]
mod profile_tests {
    use super::*;

    #[test]
    fn parses_profile_xml_with_created() {
        let p = parse_profile_xml(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<profile id=\"3\" name=\"Tester\" created=\"123\" />\n",
            3,
        )
        .expect("should parse");
        assert_eq!(p.id, 3);
        assert_eq!(p.name, "Tester");
        assert_eq!(p.created_unix, 123);
    }

    #[test]
    fn folder_id_wins_over_mismatched_attr() {
        let p = parse_profile_xml("<profile id=\"9\" name=\"Hi\" />", 2).expect("should parse");
        assert_eq!(p.id, 2);
    }

    #[test]
    fn rejects_empty_name_and_bad_folder() {
        assert!(parse_profile_xml("<profile id=\"1\" name=\"   \" />", 1).is_none());
        assert!(parse_profile_xml("<profile id=\"1\" name=\"Hi\" />", 21).is_none());
    }

    #[test]
    fn parses_active_pointer() {
        assert_eq!(
            parse_active_profile_xml("<active_profile id=\"7\" />"),
            Some(7)
        );
        assert_eq!(parse_active_profile_xml("<active_profile />"), None);
        assert_eq!(
            parse_active_profile_xml("<active_profile id=\"99\" />"),
            None
        );
    }

    #[test]
    fn parses_legacy_single_file_without_confusing_root_tag() {
        let text = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
            <launcher_profiles active_id=\"2\">\n\
            <profile id=\"1\" name=\"A\" />\n\
            <profile id=\"2\" name=\"B\" />\n\
            </launcher_profiles>\n";
        let (profiles, active) = parse_legacy_single_file(text);
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].id, 1);
        assert_eq!(profiles[1].name, "B");
        assert_eq!(active, Some(2));
    }

    #[test]
    fn parses_save_xml_metadata() {
        let (name, created) =
            parse_save_xml("<save name=\"My Run\" created=\"999\" profile=\"1\" />")
                .expect("should parse");
        assert_eq!(name, "My Run");
        assert_eq!(created, 999);
    }

    #[test]
    fn parses_legacy_save_xml_with_a_slot_attribute() {
        // Old files carried a `slot=` attribute — the parser ignores it.
        let (name, created) =
            parse_save_xml("<save slot=\"4\" name=\"My Run\" created=\"999\" profile=\"1\" />")
                .expect("should parse");
        assert_eq!(name, "My Run");
        assert_eq!(created, 999);
    }

    #[test]
    fn rejects_empty_save_names() {
        assert!(parse_save_xml("<save name=\"   \" />").is_none());
        assert!(parse_save_xml("not xml at all").is_none());
    }

    #[test]
    fn profile_save_path_uses_the_one_save_layout() {
        // saves/profile_1/save.xml — one save per profile, no slots.
        let file = profile_dir(1).join(PROFILE_SAVE_FILE_NAME);
        let expected_tail = Path::new("saves").join("profile_1").join("save.xml");
        assert!(file.ends_with(expected_tail));
        assert_eq!(
            file.file_name().and_then(|n| n.to_str()),
            Some(PROFILE_SAVE_FILE_NAME)
        );
    }

    /// A throwaway profile folder for the file-touching tests.
    fn temp_profile_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mtt_launcher_test_{name}_{}_{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn creating_a_profile_also_creates_its_one_save() {
        let dir = temp_profile_dir("create");
        assert!(read_profile_save_in(&dir).is_none());
        create_profile_save_in(&dir, 1, "Player1", 1700000000).expect("save");
        let info = read_profile_save_in(&dir).expect("save exists");
        assert_eq!(info.name, "Player1");
        assert_eq!(info.created_unix, 1700000000);
        assert!(!info.unreadable);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renaming_keeps_the_save_body() {
        let dir = temp_profile_dir("rename");
        // A save with a body (the game's progress rows).
        std::fs::write(
            dir.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <save name=\"Old\" created=\"1700000000\" profile=\"1\" version=\"1\">\n\
             \x20 <systems>\n\
             \x20   <system key=\"wallet\" type=\"int\">5</system>\n\
             \x20 </systems>\n\
             </save>\n",
        )
        .expect("write");
        rename_profile_save_in(&dir, 1, "New").expect("rename");
        let text = std::fs::read_to_string(dir.join(PROFILE_SAVE_FILE_NAME)).unwrap();
        assert!(text.contains("name=\"New\""), "{text}");
        assert!(text.contains("created=\"1700000000\""), "{text}");
        // The progress rows are untouched.
        assert!(text.contains("key=\"wallet\""), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_slot_save_migrates_into_the_profile_save() {
        let dir = temp_profile_dir("legacy");
        // Old layout: game_saves/game_save_1/save.xml
        let legacy = dir
            .join(LEGACY_GAME_SAVES_DIR_NAME)
            .join(format!("{LEGACY_GAME_SAVE_PREFIX}1"));
        std::fs::create_dir_all(&legacy).expect("legacy dir");
        std::fs::write(
            legacy.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <save slot=\"1\" name=\"Old Run\" created=\"1700000000\" profile=\"1\" />\n",
        )
        .expect("write");
        assert!(migrate_legacy_save_in(&dir, 1));
        let info = read_profile_save_in(&dir).expect("migrated save");
        assert_eq!(info.name, "Old Run");
        assert_eq!(info.created_unix, 1700000000);
        // The old slot folder is gone (the layouts never coexist).
        assert!(!dir.join(LEGACY_GAME_SAVES_DIR_NAME).exists());
        // The new file carries no slot attribute any more.
        let text = std::fs::read_to_string(dir.join(PROFILE_SAVE_FILE_NAME)).unwrap();
        assert!(!text.contains("slot="), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_migration_picks_the_lowest_slot_and_keeps_the_body() {
        let dir = temp_profile_dir("legacy_slots");
        // Two legacy slots: slot 2 and slot 10. Slot 2 must win (and slot 10
        // must not be picked because "game_save_10" sorts first by name).
        for slot in [2u32, 10u32] {
            let legacy = dir
                .join(LEGACY_GAME_SAVES_DIR_NAME)
                .join(format!("{LEGACY_GAME_SAVE_PREFIX}{slot}"));
            std::fs::create_dir_all(&legacy).expect("legacy dir");
            std::fs::write(
                legacy.join(PROFILE_SAVE_FILE_NAME),
                format!(
                    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                     <save slot=\"{slot}\" name=\"Run {slot}\" created=\"1700000000\" profile=\"1\">\n\
                     \x20 <systems>\n\
                     \x20   <system key=\"wallet\" type=\"int\">{slot}</system>\n\
                     \x20 </systems>\n\
                     </save>\n"
                ),
            )
            .expect("write");
        }
        assert!(migrate_legacy_save_in(&dir, 1));
        let info = read_profile_save_in(&dir).expect("migrated save");
        assert_eq!(info.name, "Run 2");
        let text = std::fs::read_to_string(dir.join(PROFILE_SAVE_FILE_NAME)).unwrap();
        assert!(text.contains("key=\"wallet\""), "{text}");
        assert!(text.contains(">2<"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_existing_save_wins_over_a_legacy_one() {
        let dir = temp_profile_dir("legacy_existing");
        create_profile_save_in(&dir, 1, "Current", 1700000000).expect("save");
        let legacy = dir
            .join(LEGACY_GAME_SAVES_DIR_NAME)
            .join(format!("{LEGACY_GAME_SAVE_PREFIX}1"));
        std::fs::create_dir_all(&legacy).expect("legacy dir");
        std::fs::write(
            legacy.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <save slot=\"1\" name=\"Old Run\" created=\"1\" profile=\"1\" />\n",
        )
        .expect("write");
        // No migration happens — the current save is already there.
        assert!(!migrate_legacy_save_in(&dir, 1));
        let info = read_profile_save_in(&dir).expect("save");
        assert_eq!(info.name, "Current");
        // The stale legacy folder is cleaned up.
        assert!(!dir.join(LEGACY_GAME_SAVES_DIR_NAME).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dev_flag_detection() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(console_flag_present(args(&["mtt_launcher", "--dev"])));
        assert!(console_flag_present(args(&["mtt_launcher", "--console"])));
        assert!(console_flag_present(args(&["mtt_launcher", "-d"])));
        assert!(!console_flag_present(args(&["mtt_launcher"])));
        assert!(!console_flag_present(args(&[
            "mtt_launcher",
            "--mode=career"
        ])));
    }

    fn temp_tool_workspace() -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("mtt-launcher-tool-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temporary workspace");
        root
    }

    #[test]
    fn finds_mmt_in_the_cargo_target_directory() {
        let root = temp_tool_workspace();
        let custom_target = root.join("custom-target");
        let expected = custom_target.join("debug").join(MMT_EXECUTABLE_NAME);
        std::fs::create_dir_all(expected.parent().unwrap()).expect("target directory");
        std::fs::write(&expected, []).expect("fake toolkit executable");

        assert_eq!(
            find_modding_toolkit_binary_in(&root, None, Some(&custom_target)),
            Some(expected)
        );
        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn finds_the_modding_toolkit_next_to_the_launcher_executable() {
        let root = temp_tool_workspace();
        let launcher_dir = root.join("installed");
        std::fs::create_dir_all(&launcher_dir).expect("launcher directory");
        let launcher = launcher_dir.join("mtt_launcher.exe");
        let expected = launcher_dir.join(MMT_EXECUTABLE_NAME);
        std::fs::write(&expected, []).expect("fake toolkit executable");

        assert_eq!(
            find_modding_toolkit_binary_in(&root, Some(&launcher), None),
            Some(expected)
        );
        std::fs::remove_dir_all(root).expect("remove temporary workspace");
    }

    #[test]
    fn parses_full_main_config() {
        let text = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
            <main_config>\n\
            \x20   <onboarding_run>true</onboarding_run>\n\
            \x20   <has_numpad>true</has_numpad>\n\
            \x20   <mod_support_enabled>false</mod_support_enabled>\n\
            \x20   <multiplayer_enabled>true</multiplayer_enabled>\n\
            \x20   <main_profile_username>FunnyTom777</main_profile_username>\n\
            \x20   <controller_support>false</controller_support>\n\
            \x20   <send_crash_reports>true</send_crash_reports>\n\
            </main_config>\n";
        let cfg = parse_main_config_text(text);
        assert!(cfg.has_numpad);
        assert!(!cfg.mods_enabled);
        assert!(cfg.multiplayer_enabled);
        assert!(!cfg.controller_enabled);
        assert!(cfg.send_crash_reports);
        assert_eq!(cfg.onboarding_run, "true");
        assert_eq!(cfg.main_profile_username, "FunnyTom777");
        // New keys absent -> defaults.
        assert_eq!(cfg.graphics_mode, GraphicsMode::High);
        assert_eq!(cfg.simulation_mode, SimulationMode::High);
        assert!(cfg.automatic_updates);
        assert!(!cfg.ford_early_warning);
        assert!(!cfg.rubberduck_anticheat);
        assert!(!cfg.offline_mode);
        assert!(!cfg.third_party_mod_repos);
        assert!(cfg.automatic_save_backups);
    }

    #[test]
    fn parses_new_option_keys() {
        let text = "<main_config>\
            <graphics_mode>pc_detonator3000</graphics_mode>\
            <simulation_mode>low</simulation_mode>\
            <automatic_updates>false</automatic_updates>\
            <ford_early_warning>true</ford_early_warning>\
            <rubberduck_anticheat>true</rubberduck_anticheat>\
            <offline_mode>false</offline_mode>\
            <third_party_mod_repos>true</third_party_mod_repos>\
            <automatic_save_backups>false</automatic_save_backups>\
            </main_config>";
        let cfg = parse_main_config_text(text);
        assert_eq!(cfg.graphics_mode, GraphicsMode::PcDetonator3000);
        assert_eq!(cfg.graphics_mode.label(), "PC-Detonator3000");
        assert_eq!(cfg.simulation_mode, SimulationMode::Low);
        assert!(!cfg.automatic_updates);
        assert!(cfg.ford_early_warning);
        assert!(cfg.rubberduck_anticheat);
        assert!(!cfg.offline_mode);
        assert!(cfg.third_party_mod_repos);
        assert!(!cfg.automatic_save_backups);
        // Bad enum values fall back to defaults.
        let bad = parse_main_config_text(
            "<main_config><graphics_mode>ultra potato</graphics_mode>\
             <simulation_mode>medium</simulation_mode></main_config>",
        );
        assert_eq!(bad.graphics_mode, GraphicsMode::High);
        assert_eq!(bad.simulation_mode, SimulationMode::High);
    }

    #[test]
    fn offline_mode_forces_updates_and_multiplayer_off() {
        let cfg = parse_main_config_text(
            "<main_config><offline_mode>true</offline_mode>\
             <automatic_updates>true</automatic_updates>\
             <multiplayer_enabled>true</multiplayer_enabled></main_config>",
        );
        assert!(cfg.offline_mode);
        assert!(!cfg.automatic_updates);
        assert!(!cfg.multiplayer_enabled);
    }

    #[test]
    fn main_config_unknown_and_missing_fall_back() {
        // "unknown" (old Skip value) reads as false; bad onboarding falls back.
        let cfg = parse_main_config_text(
            "<main_config><has_numpad>unknown</has_numpad>\
             <controller_support>UNKNOWN</controller_support>\
             <onboarding_run>maybe</onboarding_run></main_config>",
        );
        assert!(!cfg.has_numpad);
        assert!(!cfg.controller_enabled);
        assert_eq!(cfg.onboarding_run, "true");
        // Missing keys use defaults.
        assert!(cfg.mods_enabled);
        assert!(cfg.multiplayer_enabled);
        assert!(cfg.send_crash_reports);
        assert!(cfg.main_profile_username.is_empty());
    }
}
