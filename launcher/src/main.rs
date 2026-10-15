use eframe::egui;
use std::path::{Path, PathBuf};
use std::process::Command;

// Python backend bridge (JSONL stdio). Allowed dead code until the
// launcher UI actually opens a BackendBridge connection.
#[allow(dead_code)]
mod bridge;
// Patch notes loader (docs/patch_notes/DD_MM_YYYY.md -> formatted UI).
mod patch_notes;
// Plugin system backend (data/plugins/<official|community>/*/plugin.xml).
mod plugins;

const MAX_PROFILES: usize = 20;
const MAX_PROFILE_NAME_LEN: usize = 32;
// Per-profile career saves: saves/profile_<id>/game_saves/game_save_<1..10>/
// Each occupied slot folder holds a small save.xml with display metadata.
const MAX_SAVES_PER_PROFILE: usize = 10;
const GAME_SAVES_DIR_NAME: &str = "game_saves";
const GAME_SAVE_PREFIX: &str = "game_save_";
const SAVE_FILE_NAME: &str = "save.xml";
const MAX_SAVE_NAME_LEN: usize = 32;
// Per-profile folders: saves/profile_1/ ... saves/profile_20/, each with profile.xml.
// Active selection lives outside those folders so future game saves can use them freely.
const LEGACY_PROFILES_REL_PATH: &str = "saves/configuration/launcher_profiles.xml";
const ACTIVE_PROFILE_REL_PATH: &str = "saves/active_profile.xml";
const PROFILE_FILE_NAME: &str = "profile.xml";

// Other MTT tools launchable from the Tools view. Placeholders for now:
// entries do nothing except post a "coming soon" status message.
const MTT_TOOLS: &[(&str, &str)] = &[
    (
        "World Editor",
        "World editor for editing the Milk Toast Taco world.",
    ),
    (
        "Save Verifier Tool",
        "Verifies all your saves, with tools for attempting to fix corrupted saves or restoring from backups.",
    ),
    (
        "Multiplayer Dedicated Server Creation Tool",
        "Create dedicated MTT servers.",
    ),
    (
        "Vehicle Creator Tool",
        "Create new vehicles, can be added to mods.",
    ),
    ("Mod Editor", "Create or edit mods."),
    (
        "Bug/Security Reporter Tool",
        "Report bugs or security problems related to Milk Toast Taco.",
    ),
    (
        "Mod Checker Tool",
        "Scans all mods and reports any errors, warnings or potential issues.",
    ),
    ("Development Console", "Open the MTT development console."),
];

/// Flags that keep the Windows terminal attached (e.g. `mtt_launcher --dev`).
/// Checked before the GUI starts so there is no extra parsing dependency.
fn console_flag_present(args: impl IntoIterator<Item = String>) -> bool {
    args.into_iter()
        .any(|a| matches!(a.as_str(), "--dev" | "-d" | "--console" | "--show-console" | "--terminal"))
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

fn main() -> eframe::Result<()> {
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
}

#[derive(Clone, Debug)]
struct CareerSaveInfo {
    slot: u8, // 1..=10
    exists: bool,
    name: String,
    created_unix: u64,
}

struct LauncherApp {
    active_view: ActiveView,
    status_message: String,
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
    // --- Profiles ---
    profiles: Vec<LauncherProfile>,
    active_profile_id: Option<u8>,
    show_profile_menu: bool,
    new_profile_name: String,
    profile_error: String,
    // --- Career saves ---
    show_save_menu: bool,
    career_saves: Vec<CareerSaveInfo>,
    new_save_name: String,
    save_menu_error: String,
    // Set after a successful game spawn so `update` closes the launcher
    // window on the next frame (the game replaces the launcher).
    quit_after_launch: bool,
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
}

impl Default for LauncherApp {
    fn default() -> Self {
        Self {
            active_view: ActiveView::Home,
            status_message: "Ready to launch!".to_string(),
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
            show_save_menu: false,
            career_saves: empty_career_saves(),
            new_save_name: String::new(),
            save_menu_error: String::new(),
            quit_after_launch: false,
            patch_notes: Vec::new(),
            patch_notes_error: String::new(),
            patch_notes_dir: String::new(),
            plugins: Vec::new(),
            plugins_warnings: Vec::new(),
            show_plugin_browser: false,
            plugin_browser_tab: PluginBrowserTab::Official,
            plugin_search: String::new(),
        }
    }
}

impl LauncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut app = Self::default();
        app.logo_texture = load_logo_texture(&cc.egui_ctx);
        let (profiles, active_id) = load_launcher_profiles();
        app.profiles = profiles;
        app.active_profile_id = active_id;
        // If the saved active id no longer exists, clear it.
        if let Some(id) = app.active_profile_id {
            if !app.profiles.iter().any(|p| p.id == id) {
                app.active_profile_id = None;
            }
        }
        app.refresh_career_saves();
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
                self.options_error = format!(
                    "Failed to save {}: {}",
                    main_config_path().display(),
                    e
                );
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

    /// Spawn the experimental 3D renderer (game3d/ crate, `mtt_game3d`
    /// binary — spinning-cube lighting demo for now). No save picker: the
    /// demo takes no profile/save args yet. Like the 2D launch, the
    /// launcher closes itself once the renderer is up.
    fn launch_game3d(&mut self) {
        self.status_message = "Launching Experimental 3D renderer...".to_string();
        let Some(exe) = find_game3d_binary() else {
            self.status_message =
                "3D renderer isn't built yet — run `cargo build -p mtt_game3d` first!"
                    .to_string();
            return;
        };
        let result = Command::new(&exe).current_dir(game_root()).spawn();
        match result {
            Ok(_) => {
                self.status_message =
                    "Experimental 3D renderer launched! (Esc quits)".to_string();
                self.quit_after_launch = true;
            }
            Err(e) => {
                self.status_message =
                    format!("Failed to launch 3D renderer executable: {}", e);
            }
        }
    }

    /// Placeholder for Tools-view launches. Posts a status message for now;
    /// real tool spawning gets wired in here later.
    fn launch_tool(&mut self, name: &str) {
        self.status_message = format!("{} is coming soon — not implemented yet!", name);
    }

    fn launch_game_with_save(
        &mut self,
        mode_arg: &str,
        profile_id: Option<u8>,
        save_slot: Option<u8>,
    ) {
        match (profile_id, save_slot) {
            (Some(pid), Some(slot)) => {
                self.status_message = format!(
                    "Launching Milk Toast Taco ({}, profile #{}, save {})...",
                    mode_arg, pid, slot
                );
            }
            (Some(pid), None) => {
                self.status_message = format!(
                    "Launching Milk Toast Taco ({} , profile #{})...",
                    mode_arg, pid
                );
            }
            _ => {
                self.status_message =
                    format!("Launching Milk Toast Taco ({})...", mode_arg);
            }
        }

        // game/ is the Rust egui game instance. Prefer its built binary
        // (debug first, then release); fall back to the legacy
        // ./milk_toast_taco entry point so old checkouts still launch.
        let game_exe = find_game_binary();
        let mut cmd = Command::new(&game_exe);
        cmd.arg(format!("--mode={}", mode_arg));
        if let Some(pid) = profile_id {
            cmd.arg(format!("--profile={}", pid));
        }
        if let Some(slot) = save_slot {
            cmd.arg(format!("--save={}", slot));
        }
        // Run from the game root so the game's data/ auto-discovery works
        // no matter where the launcher binary lives.
        cmd.current_dir(game_root());
        let result = cmd.spawn();

        match result {
            Ok(_) => {
                self.status_message = match (profile_id, save_slot) {
                    (Some(pid), Some(slot)) => format!(
                        "Game launched in {} mode (profile #{}, save {})!",
                        mode_arg, pid, slot
                    ),
                    _ => format!("Game launched in {} mode!", mode_arg),
                };
                // The game is up — close the launcher so it doesn't linger
                // behind the game window. `update` picks this up next frame.
                self.quit_after_launch = true;
            }
            Err(e) => {
                self.status_message = format!("Failed to launch game executable: {}", e);
            }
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

    fn profile_button_label(&self) -> String {
        match self.active_profile_name() {
            Some(name) => format!("👤 {} ▾", name),
            None => "👤 Profiles ▾".to_string(),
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
        self.refresh_career_saves();
    }

    fn select_profile(&mut self, id: u8) {
        self.active_profile_id = Some(id);
        self.profile_error.clear();
        self.persist_active();
        self.refresh_career_saves();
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
        self.refresh_career_saves();
    }

    // --- Career saves (saves/profile_<id>/game_saves/game_save_<1..10>/) ---

    fn open_career_saves(&mut self) {
        let Some(pid) = self.active_profile_id else {
            self.status_message =
                "No profile selected — create/select a profile first!".to_string();
            self.show_profile_menu = true;
            return;
        };
        if !self.profiles.iter().any(|p| p.id == pid) {
            self.active_profile_id = None;
            self.status_message =
                "Selected profile no longer exists — pick another one.".to_string();
            self.show_profile_menu = true;
            return;
        }
        self.save_menu_error.clear();
        self.refresh_career_saves();
        self.show_save_menu = true;
    }

    fn refresh_career_saves(&mut self) {
        if let Some(pid) = self.active_profile_id {
            self.career_saves = list_career_saves(pid);
        } else {
            self.career_saves = empty_career_saves();
        }
    }

    fn next_free_save_slot(&self) -> Option<u8> {
        self.career_saves
            .iter()
            .find(|s| !s.exists)
            .map(|s| s.slot)
    }

    fn create_career_save(&mut self, slot: u8) {
        self.save_menu_error.clear();
        let Some(pid) = self.active_profile_id else {
            self.save_menu_error = "No profile selected.".to_string();
            return;
        };
        if !valid_save_slot(slot) {
            self.save_menu_error = format!("Invalid save slot (1–{}).", MAX_SAVES_PER_PROFILE);
            return;
        }
        let raw = self.new_save_name.trim().to_string();
        let name = if raw.is_empty() {
            format!("Save {}", slot)
        } else {
            raw
        };
        if name.len() > MAX_SAVE_NAME_LEN {
            self.save_menu_error = format!(
                "Save name is too long (max {} characters).",
                MAX_SAVE_NAME_LEN
            );
            return;
        }
        if let Err(e) = write_career_save(pid, slot, &name) {
            self.save_menu_error = format!("Failed to create save {}: {}", slot, e);
            return;
        }
        self.new_save_name.clear();
        self.status_message = format!(
            "Career save {} created for profile #{} ({}).",
            slot, pid, name
        );
        self.refresh_career_saves();
    }

    fn play_career_save(&mut self, slot: u8) {
        let Some(pid) = self.active_profile_id else {
            self.save_menu_error = "No profile selected.".to_string();
            return;
        };
        // Classic = the current 2D renderer (game ignores the mode string
        // for now; "classic" keeps it distinct from the future 3D mode).
        self.launch_game_with_save("classic", Some(pid), Some(slot));
    }

    fn delete_career_save(&mut self, slot: u8) {
        self.save_menu_error.clear();
        let Some(pid) = self.active_profile_id else {
            self.save_menu_error = "No profile selected.".to_string();
            return;
        };
        if let Err(e) = remove_career_save(pid, slot) {
            self.save_menu_error = format!("Failed to delete save {}: {}", slot, e);
            return;
        }
        self.status_message = format!("Career save {} deleted (profile #{}).", slot, pid);
        self.refresh_career_saves();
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
    if let Ok(cwd) = std::env::current_dir() {
        if let Some(root) = find_game_root(&cwd) {
            return root;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if let Some(root) = find_game_root(dir) {
                return root;
            }
        }
    }
    // Compile-time fallback: CARGO_MANIFEST_DIR is <root>/launcher.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest.parent() {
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

/// Locate the experimental 3D renderer executable (`mtt_game3d`, from the
/// game3d/ crate). Prefers `target/debug/mtt_game3d(.exe)`, then release.
/// Returns None when it hasn't been built yet so the caller can say so
/// instead of spawning a confusing OS error.
fn find_game3d_binary() -> Option<PathBuf> {
    #[cfg(windows)]
    const EXE: &str = "mtt_game3d.exe";
    #[cfg(not(windows))]
    const EXE: &str = "mtt_game3d";
    let root = game_root();
    // Workspace builds land in <root>/target/... (the workspace target dir).
    for rel in [
        format!("target/debug/{}", EXE),
        format!("target/release/{}", EXE),
        format!("game3d/target/debug/{}", EXE),
        format!("game3d/target/release/{}", EXE),
    ] {
        let candidate = root.join(&rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Compile-time dev fallback: <root>/launcher -> <root>/target/...
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root_parent) = manifest.parent() {
        for profile in ["debug", "release"] {
            let candidate = root_parent.join("target").join(profile).join(EXE);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate the mtt_game executable the launcher should spawn.
///
/// Prefers `game/target/debug/mtt_game(.exe)`, then the release build,
/// so a plain `cargo build -p mtt_game` is enough during development.
/// Falls back to the pre-rename `game_new` binary and then the legacy
/// `./milk_toast_taco` entry point when neither exists yet.
fn find_game_binary() -> PathBuf {
    #[cfg(windows)]
    const EXE: &str = "mtt_game.exe";
    #[cfg(not(windows))]
    const EXE: &str = "mtt_game";
    // Pre-rename binary name (package was `game_new` before the workspace
    // cleanup) — keeps existing dev builds launching after the rename.
    #[cfg(windows)]
    const LEGACY_EXE: &str = "game_new.exe";
    #[cfg(not(windows))]
    const LEGACY_EXE: &str = "game_new";
    let root = game_root();
    // Workspace builds land in <root>/target/... (the workspace target dir).
    // Per-crate <root>/game/target/... paths are pre-workspace leftovers,
    // kept as fallbacks so old dev builds still launch.
    for rel in [
        format!("target/debug/{}", EXE),
        format!("target/release/{}", EXE),
        format!("game/target/debug/{}", EXE),
        format!("game/target/release/{}", EXE),
        format!("game/target/debug/{}", LEGACY_EXE),
        format!("game/target/release/{}", LEGACY_EXE),
    ] {
        let candidate = root.join(&rel);
        if candidate.is_file() {
            return candidate;
        }
    }
    // Compile-time dev fallback: <root>/launcher -> <root>/target/... and
    // the legacy <root>/game/target/... layout.
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(root_parent) = manifest.parent() {
        for profile in ["debug", "release"] {
            for exe in [EXE, LEGACY_EXE] {
                for target_dir in ["target", "game/target"] {
                    let candidate = root_parent
                        .join(target_dir)
                        .join(profile)
                        .join(exe);
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
    }
    PathBuf::from("./milk_toast_taco")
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
        if let Some(profile) = parse_profile_xml(&text, id) {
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
// Career saves: saves/profile_<id>/game_saves/game_save_<slot>/save.xml
// Up to MAX_SAVES_PER_PROFILE slots per profile. A slot counts as occupied
// when its folder exists; save.xml inside carries display metadata:
//
// <?xml version="1.0" encoding="UTF-8"?>
// <save slot="1" name="Save 1" created="1234567890" profile="1" />
// ---------------------------------------------------------------------------

fn valid_save_slot(slot: u8) -> bool {
    (1..=MAX_SAVES_PER_PROFILE as u8).contains(&slot)
}

/// Folder for all career saves of one profile.
fn game_saves_dir(profile_id: u8) -> PathBuf {
    profile_dir(profile_id).join(GAME_SAVES_DIR_NAME)
}

/// Folder for one save slot: .../game_saves/game_save_<slot>/
fn game_save_dir(profile_id: u8, slot: u8) -> PathBuf {
    game_saves_dir(profile_id).join(format!("{}{}", GAME_SAVE_PREFIX, slot))
}

fn game_save_file(profile_id: u8, slot: u8) -> PathBuf {
    game_save_dir(profile_id, slot).join(SAVE_FILE_NAME)
}

fn empty_career_saves() -> Vec<CareerSaveInfo> {
    (1..=MAX_SAVES_PER_PROFILE as u8)
        .map(|slot| CareerSaveInfo {
            slot,
            exists: false,
            name: String::new(),
            created_unix: 0,
        })
        .collect()
}

/// Scan all 10 slots for a profile. Missing folders are empty slots; a folder
/// without readable metadata still counts as occupied ("Unknown save").
fn list_career_saves(profile_id: u8) -> Vec<CareerSaveInfo> {
    let mut out = empty_career_saves();
    for info in out.iter_mut() {
        let dir = game_save_dir(profile_id, info.slot);
        if !dir.is_dir() {
            continue;
        }
        info.exists = true;
        match std::fs::read_to_string(game_save_file(profile_id, info.slot))
            .ok()
            .and_then(|text| parse_save_xml(&text, info.slot))
        {
            Some((name, created)) => {
                info.name = name;
                info.created_unix = created;
            }
            None => {
                info.name = "Unknown save".to_string();
                info.created_unix = 0;
            }
        }
    }
    out
}

/// Create (or overwrite) one career save slot folder + save.xml.
fn write_career_save(profile_id: u8, slot: u8, name: &str) -> std::io::Result<()> {
    let dir = game_save_dir(profile_id, slot);
    std::fs::create_dir_all(&dir)?;
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!-- Milk Toast Taco career save: profile #{pid} slot {slot}. -->\n\
         <save slot=\"{slot}\" name=\"{}\" created=\"{}\" profile=\"{pid}\" />\n",
        xml_escape(name),
        now_unix_secs(),
        pid = profile_id,
    );
    std::fs::write(game_save_file(profile_id, slot), xml)
}

fn remove_career_save(profile_id: u8, slot: u8) -> std::io::Result<()> {
    let dir = game_save_dir(profile_id, slot);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(())
}

/// Parse save.xml metadata. The folder slot is canonical (mismatched slot
/// attributes are ignored). Returns (display_name, created_unix).
fn parse_save_xml(text: &str, folder_slot: u8) -> Option<(String, u64)> {
    if !valid_save_slot(folder_slot) {
        return None;
    }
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
    out.into_iter()
        .filter(|p| seen.insert(p.clone()))
        .collect()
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
        if tag_text.starts_with("<profiles")
            || tag_text.starts_with("<launcher_profiles")
        {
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
            parse_bool_tag(
                text,
                "multiplayer_enabled",
                defaults.multiplayer_enabled,
            ),
            parse_bool_tag(text, "automatic_updates", defaults.automatic_updates),
        )
    };
    MainConfig {
        has_numpad: parse_bool_tag(text, "has_numpad", defaults.has_numpad),
        mods_enabled: parse_bool_tag(
            text,
            "mod_support_enabled",
            defaults.mods_enabled,
        ),
        multiplayer_enabled,
        controller_enabled: parse_bool_tag(
            text,
            "controller_support",
            defaults.controller_enabled,
        ),
        send_crash_reports: parse_bool_tag(
            text,
            "send_crash_reports",
            defaults.send_crash_reports,
        ),
        graphics_mode,
        simulation_mode,
        automatic_updates,
        ford_early_warning: parse_bool_tag(
            text,
            "ford_early_warning",
            defaults.ford_early_warning,
        ),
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
    Some(ctx.load_texture(
        "mtt-logo",
        color_image,
        egui::TextureOptions::LINEAR,
    ))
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
            render_patch_section(ui, "✨ New Features:", note.features.as_slice(), egui::Color32::from_rgb(120, 220, 120));
            render_patch_section(ui, "🐛 Bug Fixes:", note.fixes.as_slice(), egui::Color32::from_rgb(255, 140, 120));
            render_patch_section(ui, "📦 Misc:", note.misc.as_slice(), egui::Color32::from_rgb(140, 180, 255));
            if !note.outro.is_empty() {
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(egui::RichText::new(&note.outro).italics()).wrap(true),
                );
            }
        });
}

/// Render one `##` section (header + wrapped `•` bullets). Skips empty lists
/// so notes without e.g. bug fixes don't show an empty header.
fn render_patch_section(
    ui: &mut egui::Ui,
    header: &str,
    items: &[String],
    color: egui::Color32,
) {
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
fn render_plugin_row(
    ui: &mut egui::Ui,
    plugin: &plugins::PluginInfo,
) -> Option<bool> {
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
                ui.add(
                    egui::Label::new(&plugin.manifest.description)
                        .wrap(true),
                );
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
                ui.label(
                    egui::RichText::new(format!("• {}", warn))
                        .small()
                        .weak(),
                );
            }
        });
    });
    toggle_to
}

/// Render one roomy browser card (same data as the row, plus dependency +
/// compat + path details for the big window).
fn render_plugin_card(
    ui: &mut egui::Ui,
    plugin: &plugins::PluginInfo,
) -> Option<bool> {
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
                        plugin.manifest.version,
                        plugin.manifest.author,
                        plugin.manifest.id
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
        ui.label(
            egui::RichText::new(meta.join(" · "))
                .small()
                .weak(),
        );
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
            ui.label(
                egui::RichText::new(format!("Depends on: {}", deps.join(", ")))
                    .small(),
            );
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
    fn show_plugin_browser_window(&mut self, ctx: &egui::Context) {
        // Close button on the OS window clears the flag next frame.
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("mtt-plugin-browser"),
            egui::ViewportBuilder::default()
                .with_title("Milk Toast Taco — Plugin Browser")
                .with_inner_size([920.0, 600.0])
                .with_min_inner_size([720.0, 440.0]),
            |ctx, class| {
                if class == egui::ViewportClass::Embedded {
                    // Backend without multi-viewport support: fall back to a
                    // large modal inside the launcher window.
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.label("Multi-window not supported here — showing embedded browser:");
                        self.render_plugin_browser_contents(ui);
                    });
                    return;
                }
                ctx.set_visuals(egui::Visuals::dark());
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
}

impl eframe::App for LauncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.set_visuals(egui::Visuals::dark());

        // Game spawned successfully — hand off by closing the launcher.
        if self.quit_after_launch {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        // Big Plugin Browser lives in its own OS window (viewport) so it
        // can be far larger than the fixed-size launcher window.
        if self.show_plugin_browser {
            self.show_plugin_browser_window(ctx);
        }

        // Very top bar: profile button pinned to the top-right corner.
        egui::TopBottomPanel::top("profile_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button(self.profile_button_label()).clicked() {
                        self.show_profile_menu = !self.show_profile_menu;
                        self.profile_error.clear();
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
            let mut create = false;

            egui::Window::new("👤 Launcher Profiles")
                .collapsible(false)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!(
                        "{}/{} profiles (IDs 1–{})",
                        self.profiles.len(),
                        MAX_PROFILES,
                        MAX_PROFILES
                    ));
                    ui.separator();

                    if self.profiles.is_empty() {
                        ui.label("No profiles yet — create your first one below!");
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for p in self.profiles.clone() {
                                    ui.horizontal(|ui| {
                                        let is_active = Some(p.id) == self.active_profile_id;
                                        let marker = if is_active { "●" } else { "○" };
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
                        egui::RichText::new("Profiles have no gameplay effect yet.")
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
            if create {
                self.create_profile();
            }
            if close_menu {
                self.show_profile_menu = false;
                self.profile_error.clear();
            }
        }

        // Career save menu (saves/profile_<id>/game_saves/game_save_<1..10>/).
        if self.show_save_menu {
            let mut close_saves = false;
            let mut create_slot: Option<u8> = None;
            let mut play_slot: Option<u8> = None;
            let mut delete_slot: Option<u8> = None;
            let mut refresh = false;

            let title = match (self.active_profile_id, self.active_profile_name()) {
                (Some(id), Some(name)) => format!("💼 Career Saves — #{} {}", id, name),
                _ => "💼 Career Saves".to_string(),
            };
            egui::Window::new(title)
                .collapsible(false)
                .resizable(false)
                .min_size(egui::Vec2::new(380.0, 300.0))
                .show(ctx, |ui| {
                    match (self.active_profile_id, self.active_profile_name()) {
                        (Some(id), Some(name)) => {
                            let used = self.career_saves.iter().filter(|s| s.exists).count();
                            ui.label(format!(
                                "Profile #{} — {} ({}/{} saves)",
                                id, name, used, MAX_SAVES_PER_PROFILE
                            ));
                            ui.label(
                                egui::RichText::new(format!(
                                    "saves/profile_{}/{}/{}1 … {}10",
                                    id, GAME_SAVES_DIR_NAME, GAME_SAVE_PREFIX, GAME_SAVE_PREFIX
                                ))
                                .small()
                                .weak()
                                .monospace(),
                            );
                        }
                        _ => {
                            ui.label("No profile selected.");
                        }
                    }
                    ui.separator();

                    if self.active_profile_id.is_none() {
                        ui.label("Create/select a profile first (top-right button).");
                    } else {
                        ui.horizontal(|ui| {
                            let name_response = ui.add(
                                egui::TextEdit::singleline(&mut self.new_save_name)
                                    .hint_text("New save name… (optional)")
                                    .desired_width(200.0),
                            );
                            let can_create = self.next_free_save_slot().is_some();
                            if ui
                                .add_enabled(can_create, egui::Button::new("＋ New in first free"))
                                .clicked()
                            {
                                if let Some(slot) = self.next_free_save_slot() {
                                    create_slot = Some(slot);
                                }
                            }
                            if name_response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                if let Some(slot) = self.next_free_save_slot() {
                                    create_slot = Some(slot);
                                }
                            }
                        });
                        if self.next_free_save_slot().is_none() {
                            ui.label(format!(
                                "Save limit reached (max {} per profile).",
                                MAX_SAVES_PER_PROFILE
                            ));
                        }
                        ui.separator();

                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .show(ui, |ui| {
                                for save in self.career_saves.clone() {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!("Slot {}", save.slot))
                                                .strong()
                                                .small(),
                                        );
                                        if save.exists {
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new(&save.name).strong(),
                                                );
                                                if save.created_unix > 0 {
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "created {}",
                                                            save.created_unix
                                                        ))
                                                        .small()
                                                        .weak(),
                                                    );
                                                } else {
                                                    ui.label(
                                                        egui::RichText::new("metadata missing")
                                                            .small()
                                                            .weak(),
                                                    );
                                                }
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Delete").clicked() {
                                                        delete_slot = Some(save.slot);
                                                    }
                                                    if ui.small_button("▶ Play").clicked() {
                                                        play_slot = Some(save.slot);
                                                    }
                                                },
                                            );
                                        } else {
                                            ui.label(
                                                egui::RichText::new("— Empty —").weak().italics(),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("＋ New").clicked() {
                                                        create_slot = Some(save.slot);
                                                    }
                                                },
                                            );
                                        }
                                    });
                                    ui.separator();
                                }
                            });
                    }

                    if !self.save_menu_error.is_empty() {
                        ui.label(
                            egui::RichText::new(&self.save_menu_error)
                                .color(egui::Color32::from_rgb(255, 120, 120))
                                .small(),
                        );
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Refresh").clicked() {
                            refresh = true;
                        }
                        if ui.button("Close").clicked() {
                            close_saves = true;
                        }
                    });
                });

            if let Some(slot) = create_slot {
                self.create_career_save(slot);
            }
            if let Some(slot) = delete_slot {
                self.delete_career_save(slot);
            }
            if refresh {
                self.save_menu_error.clear();
                self.refresh_career_saves();
            }
            // Play last so its status message isn't overwritten by a refresh.
            if let Some(slot) = play_slot {
                self.play_career_save(slot);
            }
            if close_saves {
                self.show_save_menu = false;
                self.save_menu_error.clear();
                self.new_save_name.clear();
            }
        }

        // Bottom Status Bar
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Status:").strong());
                ui.label(&self.status_message);
            });
        });

        // Central Panel
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.columns(2, |columns| {
                // Left Column: Navigation & Action Menu
                columns[0].vertical(|ui| {
                    ui.add_space(10.0);
                    ui.label(egui::RichText::new("GAME MODES").heading().small());
                    ui.separator();

                    if ui
                        .add_sized([220.0, 32.0], egui::Button::new("Play (Classic)"))
                        .clicked()
                    {
                        self.open_career_saves();
                    }
                    if ui
                        .add_sized(
                            [220.0, 32.0],
                            egui::Button::new("Play (Experimental 3D)"),
                        )
                        .clicked()
                    {
                        // The new Bevy 3D renderer (game3d/ crate).
                        self.launch_game3d();
                    }

                    ui.add_space(15.0);
                    ui.label(egui::RichText::new("SETTINGS & COMMUNITY").heading().small());
                    ui.separator();

                    if ui
                        .add_sized([220.0, 28.0], egui::Button::new("Mod Repository"))
                        .clicked()
                    {
                        self.active_view = ActiveView::ModRepo;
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
                            ui.heading("Mod Repository");
                            ui.separator();
                            ui.label("Browse and manage installed community modifications.");
                            ui.checkbox(&mut true, "Enable Custom Assets");
                            ui.checkbox(&mut false, "Allow Unverified Mods");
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
                            ui.label("Launch other Milk Toast Taco tools.");
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for (name, description) in MTT_TOOLS {
                                    ui.label(egui::RichText::new(*name).strong());
                                    ui.label(
                                        egui::RichText::new(*description).small().weak(),
                                    );
                                    if ui.small_button(format!("Launch {}", name)).clicked() {
                                        self.launch_tool(name);
                                    }
                                    ui.separator();
                                }
                            });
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
        assert_eq!(parse_active_profile_xml("<active_profile id=\"99\" />"), None);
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
            parse_save_xml("<save slot=\"4\" name=\"My Run\" created=\"999\" profile=\"1\" />", 4)
                .expect("should parse");
        assert_eq!(name, "My Run");
        assert_eq!(created, 999);
    }

    #[test]
    fn rejects_bad_save_slots_and_empty_names() {
        assert!(parse_save_xml("<save slot=\"1\" name=\"Hi\" />", 11).is_none());
        assert!(parse_save_xml("<save slot=\"1\" name=\"   \" />", 1).is_none());
        assert!(!valid_save_slot(0));
        assert!(valid_save_slot(10));
        assert!(!valid_save_slot(11));
    }

    #[test]
    fn empty_saves_cover_all_ten_slots() {
        let saves = empty_career_saves();
        assert_eq!(saves.len(), MAX_SAVES_PER_PROFILE);
        assert_eq!(saves.first().map(|s| s.slot), Some(1));
        assert_eq!(saves.last().map(|s| s.slot), Some(10));
        assert!(saves.iter().all(|s| !s.exists));
    }

    #[test]
    fn save_paths_use_requested_layout() {
        // saves/profile_1/game_saves/game_save_1/save.xml
        let dir = game_save_dir(1, 1);
        let expected_tail = Path::new("saves")
            .join("profile_1")
            .join("game_saves")
            .join("game_save_1");
        assert!(dir.ends_with(expected_tail));
        assert_eq!(
            game_save_file(2, 10).file_name().and_then(|n| n.to_str()),
            Some(SAVE_FILE_NAME)
        );
    }

    #[test]
    fn dev_flag_detection() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(console_flag_present(args(&["mtt_launcher", "--dev"])));
        assert!(console_flag_present(args(&["mtt_launcher", "--console"])));
        assert!(console_flag_present(args(&["mtt_launcher", "-d"])));
        assert!(!console_flag_present(args(&["mtt_launcher"])));
        assert!(!console_flag_present(args(&["mtt_launcher", "--mode=career"])));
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
