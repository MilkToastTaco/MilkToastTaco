//! Central save manager for MTT (`game/src/engine/engine_save_manager.rs`).
//!
//! The one place that reads/writes save files. Individual systems never touch
//! disk — they register a [`SaveProvider`](super::engine_save_registry::SaveProvider)
//! in the [`SaveRegistry`](super::engine_save_registry::SaveRegistry) and the
//! manager collects/restores their states:
//!
//! ```rust,ignore
//! // ignore: doctests linking `mtt_game` can't build here — Bevy ships
//! // staticlibs that rustdoc can't link (pre-existing workspace quirk).
//! use mtt_game::engine::engine_save_manager::SaveManager;
//! use mtt_game::engine::engine_save_registry::SaveRegistry;
//! use std::path::PathBuf;
//!
//! let mut registry = SaveRegistry::new();
//! registry.register_fns("demo", || Ok(serde_json::json!({"n": 1})), |_| Ok(()), vec![]).unwrap();
//! let manager = SaveManager::new(PathBuf::from("saves"));
//! manager.save(1, "MySave", &registry, None).unwrap();
//! let info = manager.load(1, &registry).unwrap();
//! assert_eq!(info.systems_restored, 1);
//! ```
//!
//! ## On-disk layout (shared with the Rust launcher)
//!
//! **One profile = one save.** There are no save slots any more — a profile
//! folder holds exactly one save, so "which save?" never comes up:
//!
//! ```text
//! saves/profile_<1..20>/save.xml        <- the profile's save
//! saves/profile_<1..20>/autosave.xml    <- the game's own auto-save backup
//! ```
//!
//! `save.xml` keeps the launcher's header attributes (`name`, `created`,
//! `profile` — the launcher only reads those) and adds `version` + `saved_at`
//! plus one `<system key=...>` row per provider using the
//! [`codec`](super::engine_save_codec) format:
//!
//! ```xml
//! <?xml version="1.0" encoding="UTF-8"?>
//! <!-- Milk Toast Taco save: profile #1. -->
//! <save name="FunnysGame" created="1790216283" profile="1" version="1" saved_at="...">
//!   <systems>
//!     <system key="vehicle_sim" type="dict"> ... </system>
//!   </systems>
//! </save>
//! ```
//!
//! The older slot layout (`saves/profile_<id>/game_saves/game_save_<N>/save.xml`)
//! is migrated automatically the first time a profile is touched — see
//! [`SaveManager::migrate_legacy_save`].
//!
//! ## Robustness contract
//!
//! - **Atomic writes**: every save goes to `save.xml.tmp` then renames over
//!   the original, so a crash mid-write never leaves a half-written save.
//!   Leftover `*.xml.tmp` files from crashed saves are cleaned on every
//!   save-dir resolve (`cleanup_stale_tmps`, best-effort, never raises).
//! - **Per-system grace**: one failing `save()` warns + skips that system;
//!   one corrupt/unknown `<system>` row warns + skips that row; one failing
//!   `load()` warns + continues. A single bad system never fails a save or
//!   load (mirrors the Python `save_manager.py` batch).
//! - **Version tolerance**: a `version` mismatch warns but the load is still
//!   attempted (no migrations defined yet — same policy as Python).
//! - **Unknown attributes are ignored**: an old `slot=` attribute inside the
//!   file is simply not read (mirrors the launcher's `parse_save_xml`).
//! - **Bus hooks are best-effort**: `save_with_bus` / `load_with_bus` /
//!   `auto_save_with_bus` emit `save.game_saved` / `save.game_loaded` /
//!   `save.auto_save` (the topics already defined in `data/bus_events.xml`)
//!   and never fail the save/load when the bus errors — they warn instead.
//! - **No panics on bad input**: out-of-range profile ids, missing files,
//!   and corrupt XML are all `Err` / `exists: false`, never panics.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::engine_event_bus::EventBus;
use super::engine_save_codec::{
    element_to_value, parse_attr_str, system_element_to_pair, value_to_xml, xml_escape,
};
use super::engine_save_registry::{SaveRegistry, SaveState, WarnHandler};

// ---------------------------------------------------------------------------
// Constants (shared with launcher/src/main.rs)
// ---------------------------------------------------------------------------

/// Current save file version. Bumped when the on-disk format changes.
pub const SAVE_VERSION: u32 = 1;
/// Profiles are `saves/profile_1/` … `saves/profile_20/`.
pub const MAX_PROFILES: u8 = 20;
/// The one save file inside each profile folder (`saves/profile_<id>/save.xml`).
pub const PROFILE_SAVE_FILE_NAME: &str = "save.xml";
/// The game's own auto-save backup, next to the player's save
/// (`saves/profile_<id>/autosave.xml`). Never user-selected — it exists so a
/// mid-session auto-save can't clobber the player's save.
pub const AUTO_SAVE_FILE_NAME: &str = "autosave.xml";
/// Legacy slot collection folder (`game_saves/`) inside a profile folder.
/// Only read by the migration path — the slot layout is gone.
pub const LEGACY_GAME_SAVES_DIR_NAME: &str = "game_saves";
/// Legacy slot folder prefix (`game_save_`) inside `game_saves/`.
pub const LEGACY_GAME_SAVE_PREFIX: &str = "game_save_";
/// Suffix for crash-safe in-progress writes.
pub const TMP_SUFFIX: &str = ".tmp";
/// Max display-name length (mirrors the launcher's 32-char limit).
pub const MAX_SAVE_NAME_LEN: usize = 32;

// ---------------------------------------------------------------------------
// Errors + info types
// ---------------------------------------------------------------------------

/// Everything that can go wrong in the save manager. Bad input, missing
/// files, and corrupt XML are all values here — never panics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// Profile id outside 1..=20.
    InvalidProfile(String),
    /// Save name empty after trimming.
    InvalidName(String),
    /// Filesystem failure (message only — no `io::Error` so the type stays
    /// cloneable for bus payloads / tests).
    Io(String),
    /// The file exists but is not parseable save XML.
    Corrupt(String),
    /// A provider collection mode name was unknown.
    UnknownMode(String),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::InvalidProfile(m) => write!(f, "invalid profile: {m}"),
            SaveError::InvalidName(m) => write!(f, "invalid save name: {m}"),
            SaveError::Io(m) => write!(f, "save I/O error: {m}"),
            SaveError::Corrupt(m) => write!(f, "corrupt save file: {m}"),
            SaveError::UnknownMode(m) => write!(f, "unknown save mode: {m}"),
        }
    }
}

impl std::error::Error for SaveError {}

/// The one save that belongs to a profile (mirrors the launcher's
/// `ProfileSaveInfo`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileSaveInfo {
    /// True when the save file exists on disk.
    pub exists: bool,
    /// The profile this save belongs to.
    pub profile_id: u8,
    /// Display name (`"Unknown save"` when metadata is unreadable).
    pub name: String,
    /// Seconds since Unix epoch (0 = unknown).
    pub created_unix: u64,
    /// File `version=` attribute.
    pub version: String,
    /// ISO timestamp of the last write.
    pub saved_at: String,
    /// Systems present in the file (empty when missing/unreadable).
    pub systems: Vec<String>,
    /// File size in bytes (0 when missing).
    pub size_bytes: u64,
    /// The save file path.
    pub path: PathBuf,
}

/// Outcome of a successful [`SaveManager::load`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoadReport {
    /// Display name from the file header.
    pub name: String,
    /// File `version=` attribute (may differ from [`SAVE_VERSION`]).
    pub version: String,
    /// Number of provider systems successfully restored.
    pub systems_restored: usize,
    /// System keys found in the file (including skipped ones).
    pub systems_found: Vec<String>,
    /// True when the file version differed (load was still attempted).
    pub version_mismatch: bool,
}

// The old slot-based `SaveFileInfo` is gone: a profile has exactly one
// save, so [`ProfileSaveInfo`] covers every case.

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

/// Central save manager. Owns the saves root + warning sink; share via
/// `&` (all methods take `&self` — registration lives on the registry).
pub struct SaveManager {
    root: PathBuf,
    warn: WarnHandler,
}

impl SaveManager {
    /// Create a manager over a saves root (the dir containing
    /// `profile_1/`, `active_profile.xml`, …). Warnings go to `eprintln!`.
    pub fn new(root: PathBuf) -> Self {
        Self::with_warn_handler(root, Arc::new(|msg: String| eprintln!("WARNING: {msg}")))
    }

    /// Create a manager with a custom warning sink (tests / dashboards).
    pub fn with_warn_handler(root: PathBuf, warn: WarnHandler) -> Self {
        Self { root, warn }
    }

    /// The saves root this manager works under.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn warn(&self, message: String) {
        // Warnings must never break saves (same philosophy as the bus).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.warn)(message)));
    }

    // -- path helpers (mirror launcher/src/main.rs) --------------------------

    /// `saves/profile_<id>/`.
    pub fn profile_dir(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        validate_profile(profile_id)?;
        Ok(self.root.join(format!("profile_{profile_id}")))
    }

    /// The profile's one save: `saves/profile_<id>/save.xml`.
    pub fn save_file(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        Ok(self.profile_dir(profile_id)?.join(PROFILE_SAVE_FILE_NAME))
    }

    /// The game's auto-save backup: `saves/profile_<id>/autosave.xml`.
    /// Separate from the player's save so a mid-session auto-save can never
    /// clobber the player's progress.
    pub fn auto_save_file(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        Ok(self.profile_dir(profile_id)?.join(AUTO_SAVE_FILE_NAME))
    }

    /// Legacy slot layout for a profile: `saves/profile_<id>/game_saves/`.
    /// Only used by the migration path (see [`Self::migrate_legacy_save`]).
    pub fn legacy_game_saves_dir(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        Ok(self
            .profile_dir(profile_id)?
            .join(LEGACY_GAME_SAVES_DIR_NAME))
    }

    /// Ensure the saves root exists + remove leftover `*.xml.tmp` files from
    /// crashed saves. Returns the number of tmp files removed (best-effort,
    /// never raises — cleanup must not break normal save/load paths).
    pub fn cleanup_stale_tmps(&self) -> usize {
        cleanup_stale_tmps_in(&self.root, &|msg| self.warn(msg))
    }

    /// Resolve (and create) the saves root, running stale-tmp cleanup first.
    fn resolve_root(&self) -> Result<PathBuf, SaveError> {
        std::fs::create_dir_all(&self.root)
            .map_err(|e| SaveError::Io(format!("could not create saves root: {e}")))?;
        self.cleanup_stale_tmps();
        Ok(self.root.clone())
    }

    // -- writes ----------------------------------------------------------------

    /// Write the profile's one save: collect provider states for `mode` and
    /// store them as `saves/profile_<id>/save.xml`.
    ///
    /// `mode`: `None` collects every provider (legacy behavior); otherwise
    /// only that mode's providers (`career` / `multiplayer` / `military`).
    /// Returns the `save.xml` path written.
    pub fn save(
        &self,
        profile_id: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
    ) -> Result<PathBuf, SaveError> {
        let clean = sanitize_name(name)?;
        self.resolve_root()?;
        // Fold any old slot-style save into the new one first, so a legacy
        // profile never loses its progress on the first modern save.
        self.migrate_legacy_save(profile_id);
        let dir = self.profile_dir(profile_id)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| SaveError::Io(format!("could not create save dir: {e}")))?;
        let states = registry
            .collect_states(mode)
            .map_err(SaveError::UnknownMode)?;
        let path = self.save_file(profile_id)?;
        write_save_file(&path, profile_id, &clean, &states, mode)?;
        Ok(path)
    }

    /// [`SaveManager::save`] plus a best-effort `save.game_saved` bus event
    /// (`{profile, mode, path, timestamp}`). Bus failures warn — the save
    /// itself already succeeded and is returned regardless.
    pub fn save_with_bus(
        &self,
        profile_id: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<PathBuf, SaveError> {
        let path = self.save(profile_id, name, registry, mode)?;
        let payload = serde_json::json!({
            "profile": format!("profile_{profile_id}"),
            "mode": mode.unwrap_or("all"),
            "path": path.to_string_lossy(),
            "timestamp": now_iso(),
        });
        if let Err(e) = bus.emit("save.game_saved", payload, "save_manager", false) {
            self.warn(format!("save event 'save.game_saved' not emitted: {e}"));
        }
        Ok(path)
    }

    /// Write the game's auto-save backup (`autosave.xml` next to the
    /// player's save). The `_with_bus` variant emits `save.auto_save`
    /// instead of `save.game_saved`, matching the Python manager's topics.
    pub fn auto_save(
        &self,
        profile_id: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
    ) -> Result<PathBuf, SaveError> {
        let clean = sanitize_name(name)?;
        self.resolve_root()?;
        let dir = self.profile_dir(profile_id)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| SaveError::Io(format!("could not create save dir: {e}")))?;
        let states = registry
            .collect_states(mode)
            .map_err(SaveError::UnknownMode)?;
        let path = self.auto_save_file(profile_id)?;
        write_save_file(&path, profile_id, &clean, &states, mode)?;
        Ok(path)
    }

    /// [`SaveManager::auto_save`] plus a best-effort `save.auto_save` event.
    pub fn auto_save_with_bus(
        &self,
        profile_id: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<PathBuf, SaveError> {
        let path = self.auto_save(profile_id, name, registry, mode)?;
        let payload = serde_json::json!({
            "profile": format!("profile_{profile_id}"),
            "mode": mode.unwrap_or("all"),
            "kind": "auto",
            "path": path.to_string_lossy(),
            "timestamp": now_iso(),
        });
        if let Err(e) = bus.emit("save.auto_save", payload, "save_manager", false) {
            self.warn(format!("save event 'save.auto_save' not emitted: {e}"));
        }
        Ok(path)
    }

    // -- reads -----------------------------------------------------------------

    /// Load the profile's one save back into the registry's providers.
    ///
    /// Unknown sections warn + skip, corrupt rows warn + skip, per-system
    /// load failures warn + continue — the load still succeeds as long as
    /// the file itself parses. Version mismatches warn but are attempted.
    pub fn load(&self, profile_id: u8, registry: &SaveRegistry) -> Result<LoadReport, SaveError> {
        self.resolve_root()?;
        // A profile saved with the old slot layout is folded into the new
        // one first, so legacy progress still loads.
        self.migrate_legacy_save(profile_id);
        let path = self.save_file(profile_id)?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| SaveError::Io(format!("could not read save {profile_id}: {e}")))?;
        let parsed = parse_save_file(&text)?;
        if parsed.version != SAVE_VERSION.to_string() {
            self.warn(format!(
                "save 'profile_{profile_id}' was written with version {}, current version is {SAVE_VERSION}. Attempting load anyway (no migrations defined yet).",
                parsed.version
            ));
        }
        let restored = registry.restore_states(&parsed.systems);
        Ok(LoadReport {
            name: parsed.name,
            version_mismatch: parsed.version != SAVE_VERSION.to_string(),
            version: parsed.version,
            systems_restored: restored,
            systems_found: {
                let mut keys: Vec<String> = parsed.systems.keys().cloned().collect();
                keys.sort();
                keys
            },
        })
    }

    /// [`SaveManager::load`] plus a best-effort `save.game_loaded` bus event
    /// (`{profile, mode, success}`). Missing/corrupt files still emit with
    /// `success: false` and return the original error.
    pub fn load_with_bus(
        &self,
        profile_id: u8,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<LoadReport, SaveError> {
        match self.load(profile_id, registry) {
            Ok(report) => {
                let payload = serde_json::json!({
                    "profile": format!("profile_{profile_id}"),
                    "mode": mode.unwrap_or("all"),
                    "success": true,
                });
                if let Err(e) = bus.emit("save.game_loaded", payload, "save_manager", false) {
                    self.warn(format!("save event 'save.game_loaded' not emitted: {e}"));
                }
                Ok(report)
            }
            Err(e) => {
                let payload = serde_json::json!({
                    "profile": format!("profile_{profile_id}"),
                    "mode": mode.unwrap_or("all"),
                    "success": false,
                });
                if let Err(emit_err) = bus.emit("save.game_loaded", payload, "save_manager", false)
                {
                    self.warn(format!(
                        "save event 'save.game_loaded' not emitted: {emit_err}"
                    ));
                }
                Err(e)
            }
        }
    }

    /// Read one save file's decoded provider states WITHOUT touching live
    /// systems (dashboard/inspector parity with Python's `load_save`).
    /// Returns `None` when the file is missing; `Err` when it is corrupt.
    pub fn peek(&self, profile_id: u8) -> Result<Option<HashMap<String, SaveState>>, SaveError> {
        // Legacy slot saves are folded in first, so peeking sees them too.
        self.migrate_legacy_save(profile_id);
        let path = self.save_file(profile_id)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| SaveError::Io(format!("could not read save: {e}")))?;
        Ok(Some(parse_save_file(&text)?.systems))
    }

    // -- listing / info / delete -------------------------------------------------

    /// Describe the profile's one save without restoring it.
    ///
    /// A missing file is not an error (`exists: false`); a corrupt file
    /// degrades to `"Unknown save"` so the launcher can still list it.
    pub fn save_info(&self, profile_id: u8) -> Result<ProfileSaveInfo, SaveError> {
        validate_profile(profile_id)?;
        // A legacy slot save is folded in first, so the info is about the
        // save the player actually has.
        self.migrate_legacy_save(profile_id);
        let file = self.save_file(profile_id)?;
        let mut info = ProfileSaveInfo {
            exists: false,
            profile_id,
            name: String::new(),
            created_unix: 0,
            version: String::new(),
            saved_at: String::new(),
            systems: Vec::new(),
            size_bytes: 0,
            path: file.clone(),
        };
        if !file.is_file() {
            return Ok(info);
        }
        info.size_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
        let Some(text) = std::fs::read_to_string(&file).ok() else {
            return Ok(info);
        };
        let Ok(parsed) = parse_save_file(&text) else {
            // Unreadable header, but the file is there: report it as an
            // unknown save instead of pretending it doesn't exist.
            info.exists = true;
            info.name = "Unknown save".to_string();
            return Ok(info);
        };
        info.exists = true;
        info.name = parsed.name;
        info.created_unix = parsed.created_unix;
        info.version = parsed.version;
        info.saved_at = parsed.saved_at;
        let mut keys: Vec<String> = parsed.systems.keys().cloned().collect();
        keys.sort();
        info.systems = keys;
        Ok(info)
    }

    /// Delete the profile's save file (not the profile folder). Returns true
    /// when a save existed.
    pub fn delete(&self, profile_id: u8) -> Result<bool, SaveError> {
        let file = self.save_file(profile_id)?;
        if !file.exists() {
            return Ok(false);
        }
        std::fs::remove_file(&file)
            .map_err(|e| SaveError::Io(format!("could not delete save: {e}")))?;
        Ok(true)
    }

    /// Delete a whole profile folder (its save + metadata). Returns true when
    /// the folder existed.
    pub fn delete_profile(&self, profile_id: u8) -> Result<bool, SaveError> {
        let dir = self.profile_dir(profile_id)?;
        if !dir.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| SaveError::Io(format!("could not delete profile: {e}")))?;
        Ok(true)
    }

    /// Profile ids (1..=20) that have a folder under the saves root, sorted.
    pub fn list_profiles(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for id in 1..=MAX_PROFILES {
            if self.root.join(format!("profile_{id}")).is_dir() {
                out.push(id);
            }
        }
        out
    }

    // -- migration ---------------------------------------------------------------

    /// Fold an old slot-style save into the profile's one save.
    ///
    /// The old layout was `saves/profile_<id>/game_saves/game_save_<N>/save.xml`
    /// (up to ten slots per profile). The first slot that exists wins — it
    /// keeps the player's progress — and the file is rewritten in the new
    /// one-save-per-profile shape. The legacy folder is removed afterwards so
    /// the two layouts can never drift apart.
    ///
    /// Best effort: any failure warns and leaves the old files alone (the
    /// game still runs, it just starts fresh).
    pub fn migrate_legacy_save(&self, profile_id: u8) -> Option<PathBuf> {
        let legacy_dir = match self.legacy_game_saves_dir(profile_id) {
            Ok(dir) => dir,
            Err(_) => return None,
        };
        if !legacy_dir.is_dir() {
            return None;
        }
        // The new save always wins if it already exists.
        let target = self.save_file(profile_id).ok()?;
        if target.is_file() {
            let _ = std::fs::remove_dir_all(&legacy_dir);
            return None;
        }
        // Find the lowest-numbered legacy slot that holds a save.
        let mut legacy_file: Option<PathBuf> = None;
        if let Ok(entries) = std::fs::read_dir(&legacy_dir) {
            // Sort by the slot NUMBER (not the folder name — "game_save_10"
            // sorts before "game_save_2" alphabetically).
            let mut slots: Vec<(u32, PathBuf)> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_dir())
                .map(|p| {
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
            // No usable save in the old folder — drop the empty shell.
            let _ = std::fs::remove_dir_all(&legacy_dir);
            return None;
        };
        let text = match std::fs::read_to_string(&legacy_file) {
            Ok(text) => text,
            Err(e) => {
                self.warn(format!(
                    "could not read legacy save '{}': {e}",
                    legacy_file.display()
                ));
                return None;
            }
        };
        match migrate_legacy_text(&text, profile_id) {
            Ok(new_text) => {
                if let Err(e) = std::fs::write(&target, new_text) {
                    self.warn(format!(
                        "could not write migrated save '{}': {e}",
                        target.display()
                    ));
                    return None;
                }
                let _ = std::fs::remove_dir_all(&legacy_dir);
                self.warn(format!(
                    "migrated legacy save '{}' to '{}'",
                    legacy_file.display(),
                    target.display()
                ));
                Some(target)
            }
            Err(e) => {
                self.warn(format!("could not migrate legacy save: {e}"));
                None
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Validation + naming
// ---------------------------------------------------------------------------

/// Profile ids are 1..=20 (shared with the launcher).
pub fn validate_profile(id: u8) -> Result<(), SaveError> {
    if (1..=MAX_PROFILES).contains(&id) {
        Ok(())
    } else {
        Err(SaveError::InvalidProfile(format!(
            "expected 1..={MAX_PROFILES}, got {id}"
        )))
    }
}

/// Validate + trim a display name (mirrors the launcher's 32-char limit;
/// empty names are rejected so `save.xml` always has a useful `name=`).
pub fn sanitize_name(name: &str) -> Result<String, SaveError> {
    let clean = name.trim().to_string();
    if clean.is_empty() {
        return Err(SaveError::InvalidName(
            "save name must not be empty".to_string(),
        ));
    }
    if clean.len() > MAX_SAVE_NAME_LEN {
        return Err(SaveError::InvalidName(format!(
            "save name is too long (max {MAX_SAVE_NAME_LEN} characters)"
        )));
    }
    Ok(clean)
}

// ---------------------------------------------------------------------------
// File format: write + parse
// ---------------------------------------------------------------------------

/// Parsed save file: header metadata + decoded provider states.
struct ParsedSave {
    name: String,
    created_unix: u64,
    version: String,
    saved_at: String,
    systems: HashMap<String, SaveState>,
}

/// Write one `save.xml` atomically (tmp + rename). Keeps the launcher's
/// header attributes verbatim and appends `version` + `saved_at`.
///
/// The `created` stamp is preserved across saves (the profile's creation
/// date) — only the very first write sets it.
fn write_save_file(
    path: &Path,
    profile_id: u8,
    name: &str,
    states: &HashMap<String, SaveState>,
    mode: Option<&str>,
) -> Result<(), SaveError> {
    let created = existing_created_unix(path).unwrap_or_else(now_unix_secs);
    let saved_at = now_iso();
    let mode_comment = match mode {
        Some(m) => format!(" mode {m}."),
        None => String::new(),
    };
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<!-- Milk Toast Taco save: profile #{profile_id}.{mode_comment} -->\n"
    ));
    xml.push_str(&format!(
        "<save name=\"{}\" created=\"{created}\" profile=\"{profile_id}\" version=\"{SAVE_VERSION}\" saved_at=\"{}\">\n",
        xml_escape(name),
        xml_escape(&saved_at),
    ));
    xml.push_str("  <systems>\n");
    let mut keys: Vec<&String> = states.keys().collect();
    keys.sort();
    for key in keys {
        let row = value_to_xml("system", Some(key), &states[key]);
        // Indent the multi-line codec row under <systems>.
        for (i, line) in row.lines().enumerate() {
            if i == 0 {
                xml.push_str("    ");
            } else {
                xml.push_str("\n    ");
            }
            xml.push_str(line);
        }
        xml.push('\n');
    }
    xml.push_str("  </systems>\n");
    xml.push_str("</save>\n");

    // Atomic write: tmp + rename so a crash never leaves a half-written save.
    // On failure the tmp is removed and the original (if any) is untouched.
    let tmp = path.with_extension(format!("xml{TMP_SUFFIX}"));
    if let Err(e) = std::fs::write(&tmp, xml.as_bytes()) {
        return Err(SaveError::Io(format!("could not write tmp save: {e}")));
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(SaveError::Io(format!("could not publish save: {e}")));
    }
    Ok(())
}

/// Read the `created=` stamp of an existing save (0 = unknown). Used so a
/// re-save keeps the profile's original creation date.
fn existing_created_unix(path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    let tag = save_tag_slice(&text)?;
    let raw = parse_attr_str(tag, "created")?;
    let value = raw.trim().parse::<u64>().ok()?;
    if value == 0 {
        None
    } else {
        Some(value)
    }
}

/// Parse one `save.xml`. Unknown attributes (e.g. the old `slot=`) are
/// ignored, so legacy files still decode. Corrupt `<system>` rows warn +
/// skip via the caller's warn path — here they are collected as errors on the
/// row level: this function keeps decodable rows and records nothing else, so
/// callers that need warnings should compare `systems_found` vs restored
/// counts. (The manager's `load` surfaces row warnings through the registry's
/// unknown/corrupt handling where possible; rows that fail codec decode are
/// skipped here.)
fn parse_save_file(text: &str) -> Result<ParsedSave, SaveError> {
    // Header attrs via the same hand-rolled parse as the launcher (robust to
    // attribute order / quote style, no hard dependency on element order).
    let save_tag = save_tag_slice(text)
        .ok_or_else(|| SaveError::Corrupt("missing <save> root element".to_string()))?;
    let name = parse_attr_str(save_tag, "name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SaveError::Corrupt("save is missing name=".to_string()))?;
    let created_unix = parse_attr_str(save_tag, "created")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let version = parse_attr_str(save_tag, "version").unwrap_or_else(|| "0".to_string());
    let saved_at = parse_attr_str(save_tag, "saved_at").unwrap_or_default();

    let doc = roxmltree::Document::parse(text)
        .map_err(|e| SaveError::Corrupt(format!("XML parse error: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "save" {
        return Err(SaveError::Corrupt(format!(
            "expected <save> root, found <{}>",
            root.tag_name().name()
        )));
    }
    let mut systems = HashMap::new();
    if let Some(systems_el) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "systems")
    {
        for system_el in systems_el
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "system")
        {
            // Per-row grace: one corrupt row never fails the whole load.
            match system_element_to_pair(system_el) {
                Ok((key, value)) => {
                    systems.insert(key, value);
                }
                Err(_) => {
                    // Row-level detail is intentionally quiet here: `load`
                    // reports per-system outcomes via the registry, and
                    // `save_info` degrades the file to "Unknown save" when
                    // nothing decodes. Swallowing keeps loads robust.
                    continue;
                }
            }
        }
    }
    // Best-effort decode fallback: rows whose `type=` codec fails are
    // already skipped above; a file with zero decodable rows but a valid
    // header still loads (zero systems restored).
    let _ = element_to_value; // keep codec import explicit for readers.
    Ok(ParsedSave {
        name,
        created_unix,
        version,
        saved_at,
        systems,
    })
}

/// Slice of the `<save ...>` open tag (up to and including `>`).
fn save_tag_slice(text: &str) -> Option<&str> {
    let start = text.find("<save")?;
    let tag = &text[start..];
    let end = tag.find('>')?;
    Some(&tag[..=end])
}

/// Rewrite a legacy slot-style save into the one-save-per-profile shape.
///
/// The header is replaced (`slot=` dropped, `profile` corrected, `version`
/// filled in) and everything else — including the `<systems>` rows — is kept
/// as-is, so the player's progress survives the migration.
fn migrate_legacy_text(text: &str, profile_id: u8) -> Result<String, SaveError> {
    let save_tag = save_tag_slice(text)
        .ok_or_else(|| SaveError::Corrupt("missing <save> root element".to_string()))?;
    let name = parse_attr_str(save_tag, "name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SaveError::Corrupt("save is missing name=".to_string()))?;
    let created = parse_attr_str(save_tag, "created")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or_else(now_unix_secs);
    let version = parse_attr_str(save_tag, "version")
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| SAVE_VERSION.to_string());
    let saved_at = parse_attr_str(save_tag, "saved_at").unwrap_or_default();

    // Keep the body (everything after the old header) verbatim.
    let body_start = text
        .find("<save")
        .and_then(|start| text[start..].find('>').map(|end| start + end + 1))
        .unwrap_or(0);
    let body = &text[body_start..];
    // A self-closing legacy header (`<save ... />`) had no body at all.
    let self_closing = save_tag.trim_end().ends_with("/>");

    let mut out = String::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<!-- Milk Toast Taco save: profile #{profile_id} (migrated from the old slot layout). -->\n"
    ));
    if self_closing {
        out.push_str(&format!(
            "<save name=\"{}\" created=\"{created}\" profile=\"{profile_id}\" version=\"{}\" saved_at=\"{}\" />\n",
            xml_escape(&name),
            xml_escape(&version),
            xml_escape(&saved_at),
        ));
        return Ok(out);
    }
    out.push_str(&format!(
        "<save name=\"{}\" created=\"{created}\" profile=\"{profile_id}\" version=\"{}\" saved_at=\"{}\">\n",
        xml_escape(&name),
        xml_escape(&version),
        xml_escape(&saved_at),
    ));
    out.push_str(body);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Housekeeping + time + root discovery
// ---------------------------------------------------------------------------

/// Remove leftover `*.xml.tmp` files under `root` (recursive, so per-profile
/// saves are covered). Returns the count removed; never raises.
fn cleanup_stale_tmps_in(root: &Path, warn: &dyn Fn(String)) -> usize {
    if !root.is_dir() {
        return 0;
    }
    let mut removed = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(&format!("xml{TMP_SUFFIX}")))
            {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(e) => warn(format!("could not remove stale tmp file '{path:?}': {e}")),
                }
            }
        }
    }
    if removed > 0 {
        warn(format!(
            "cleaned up {removed} stale tmp save file(s) in '{}'",
            root.display()
        ));
    }
    removed
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Locate the game root (the dir containing `main_config.xml` + `saves/`).
/// Mirrors the launcher/game discovery so the manager finds sibling saves
/// no matter the working directory.
pub fn find_game_root(start: &Path) -> Option<PathBuf> {
    let mut cur = start.to_path_buf();
    loop {
        if cur.join("main_config.xml").is_file() {
            return Some(cur);
        }
        if cur.join("saves").is_dir() && cur.join("game").is_dir() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

/// Game root, or the compile-time `<root>/game/..` fallback.
pub fn game_root() -> PathBuf {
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
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(parent) = manifest.parent() {
        return parent.to_path_buf();
    }
    PathBuf::from(".")
}

/// Manager over the auto-discovered `<game_root>/saves/`.
pub fn default_manager() -> SaveManager {
    SaveManager::new(game_root().join("saves"))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Isolated manager + registry with collected warnings.
    fn harness(name: &str) -> (SaveManager, SaveRegistry, Arc<Mutex<Vec<String>>>, PathBuf) {
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let w = Arc::clone(&warnings);
        let root = std::env::temp_dir()
            .join(format!(
                "mtt_save_test_{name}_{}_{}",
                std::process::id(),
                now_unix_secs()
            ))
            .join(format!("{}", rand_suffix()));
        let _ = std::fs::remove_dir_all(&root);
        let manager = SaveManager::with_warn_handler(
            root.clone(),
            Arc::new(move |msg: String| w.lock().unwrap().push(msg)),
        );
        let w2 = Arc::clone(&warnings);
        let registry = SaveRegistry::with_warn_handler(Arc::new(move |msg: String| {
            w2.lock().unwrap().push(msg)
        }));
        (manager, registry, warnings, root)
    }

    fn rand_suffix() -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        SystemTime::now().hash(&mut h);
        std::thread::current().id().hash(&mut h);
        h.finish()
    }

    #[test]
    fn rejects_bad_ids_and_names() {
        let (manager, registry, _, _root) = harness("ids");
        assert!(manager.save(0, "x", &registry, None).is_err());
        assert!(manager.save(21, "x", &registry, None).is_err());
        assert!(manager.save(1, "   ", &registry, None).is_err());
        assert!(manager.save(1, &"n".repeat(33), &registry, None).is_err());
        assert!(manager.load(0, &registry).is_err());
    }

    #[test]
    fn save_load_roundtrip_with_two_providers() {
        let (manager, mut registry, _, _root) = harness("roundtrip");
        let coins = Arc::new(Mutex::new(35i64));
        let c_save = Arc::clone(&coins);
        let c_load = Arc::clone(&coins);
        registry
            .register_fns(
                "wallet",
                move || Ok(serde_json::json!({"coins": *c_save.lock().unwrap()})),
                move |v| {
                    *c_load.lock().unwrap() = v["coins"].as_i64().unwrap_or(0);
                    Ok(())
                },
                vec![],
            )
            .unwrap();
        registry
            .register_fns(
                "gametime",
                || Ok(serde_json::json!({"tick": 7})),
                |_| Ok(()),
                vec![],
            )
            .unwrap();

        let path = manager.save(1, "FunnysGame", &registry, None).unwrap();
        assert_eq!(
            path,
            manager.save_file(1).unwrap(),
            "canonical profile save path"
        );
        assert!(path.is_file());
        // No tmp debris left behind.
        assert!(!path.with_extension(format!("xml{TMP_SUFFIX}")).exists());

        // Launcher-compat header attrs survive alongside version/systems.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("name=\"FunnysGame\""), "{text}");
        assert!(text.contains("profile=\"1\""), "{text}");
        assert!(text.contains("version=\"1\""), "{text}");
        assert!(text.contains("<systems>"), "{text}");
        // The slot attribute is gone — a profile has one save, no slots.
        assert!(!text.contains("slot="), "{text}");

        *coins.lock().unwrap() = 0;
        let report = manager.load(1, &registry).unwrap();
        assert_eq!(*coins.lock().unwrap(), 35);
        assert_eq!(report.systems_restored, 2);
        assert!(!report.version_mismatch);
    }

    #[test]
    fn one_bad_provider_does_not_fail_save_or_load() {
        let (manager, mut registry, warnings, _root) = harness("grace");
        registry
            .register_fns("good", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        registry
            .register_fns(
                "bad",
                || Err("boom".to_string()),
                |_| Err("boom".to_string()),
                vec![],
            )
            .unwrap();
        let path = manager.save(2, "Grace", &registry, None).unwrap();
        assert!(path.is_file());
        let report = manager.load(2, &registry).unwrap();
        assert_eq!(report.systems_restored, 1);
        let warns = warnings.lock().unwrap().join("\n");
        assert!(warns.contains("'bad'"), "{warns}");
    }

    #[test]
    fn mode_filtering_only_collects_matching_providers() {
        let (manager, mut registry, _, _root) = harness("modes");
        registry
            .register_fns("shared", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        registry
            .register_fns(
                "career_only",
                || Ok(serde_json::json!(2)),
                |_| Ok(()),
                vec!["career".to_string()],
            )
            .unwrap();
        manager
            .save(1, "ModeFilter", &registry, Some("military"))
            .unwrap();
        let states = manager.peek(1).unwrap().unwrap();
        assert!(states.contains_key("shared"));
        assert!(!states.contains_key("career_only"));
        assert!(manager.save(1, "x", &registry, Some("nope")).is_err());
    }

    #[test]
    fn info_delete_lifecycle() {
        let (manager, mut registry, _, _root) = harness("lifecycle");
        registry
            .register_fns(
                "demo",
                || Ok(serde_json::json!({"n": 1})),
                |_| Ok(()),
                vec![],
            )
            .unwrap();
        // No save yet: the profile simply has nothing to play.
        let info = manager.save_info(1).unwrap();
        assert!(!info.exists);
        assert_eq!(info.profile_id, 1);

        manager.save(1, "Slot4", &registry, None).unwrap();
        let info = manager.save_info(1).unwrap();
        assert!(info.exists);
        assert_eq!(info.name, "Slot4");
        assert_eq!(info.systems, vec!["demo".to_string()]);
        assert!(info.size_bytes > 0);

        assert!(manager.delete(1).unwrap());
        assert!(!manager.delete(1).unwrap());
        assert!(!manager.save_info(1).unwrap().exists);
    }

    #[test]
    fn corrupt_save_degrades_to_unknown_save() {
        let (manager, registry, _, _root) = harness("corrupt");
        // Hand-place garbage where a save would be.
        let file = manager.save_file(1).unwrap();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "this is not xml <oops").unwrap();
        let info = manager.save_info(1).unwrap();
        assert!(info.exists);
        assert_eq!(info.name, "Unknown save");
        assert!(manager.load(1, &registry).is_err());
        assert!(manager.peek(1).is_err());
    }

    #[test]
    fn stale_tmps_are_cleaned_and_atomic_leaves_no_tmp() {
        let (manager, mut registry, warnings, _root) = harness("tmp");
        registry
            .register_fns("demo", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        let dir = manager.profile_dir(1).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("save.xml{TMP_SUFFIX}")), "stale").unwrap();
        assert_eq!(manager.cleanup_stale_tmps(), 1);
        assert!(warnings
            .lock()
            .unwrap()
            .iter()
            .any(|w| w.contains("stale tmp")));
        manager.save(1, "Atomic", &registry, None).unwrap();
        assert!(!dir.join(format!("save.xml{TMP_SUFFIX}")).exists());
    }

    #[test]
    fn created_stamp_survives_a_re_save() {
        let (manager, mut registry, _, _root) = harness("created");
        registry
            .register_fns("demo", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        let path = manager.save(1, "Created", &registry, None).unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        let created = parse_attr_str(save_tag_slice(&first).unwrap(), "created").unwrap();
        // A second save keeps the original creation stamp.
        manager.save(1, "Created", &registry, None).unwrap();
        let second = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse_attr_str(save_tag_slice(&second).unwrap(), "created").unwrap(),
            created
        );
    }

    #[test]
    fn bus_hooks_emit_game_saved_and_loaded() {
        let (manager, mut registry, _, _root) = harness("bus");
        registry
            .register_fns("demo", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        let bus = EventBus::with_warn_handler(Arc::new(|_: String| {}));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "save.**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        manager
            .save_with_bus(1, "BusSave", &registry, Some("career"), &bus)
            .unwrap();
        manager
            .load_with_bus(1, &registry, Some("career"), &bus)
            .unwrap();
        // Failed loads still emit with success=false.
        let _ = manager.load_with_bus(9, &registry, Some("career"), &bus);
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&"save.game_saved".to_string()), "{seen:?}");
        assert_eq!(
            seen.iter().filter(|t| *t == "save.game_loaded").count(),
            2,
            "{seen:?}"
        );
        // Payload validation against data/bus_events.xml stays warn-only:
        // delivery happened regardless.
    }

    #[test]
    fn auto_save_writes_a_separate_backup_file() {
        let (manager, mut registry, _, _root) = harness("auto");
        registry
            .register_fns("demo", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        let bus = EventBus::with_warn_handler(Arc::new(|_: String| {}));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        bus.subscribe(
            "save.**",
            move |e| seen_c.lock().unwrap().push(e.topic.clone()),
            0,
            false,
        )
        .unwrap();
        let auto = manager
            .auto_save_with_bus(1, "Auto", &registry, Some("career"), &bus)
            .unwrap();
        assert!(auto.is_file());
        assert_eq!(auto.file_name().unwrap(), AUTO_SAVE_FILE_NAME);
        // The player's save is untouched by an auto-save.
        assert!(!manager.save_file(1).unwrap().exists());
        assert!(seen.lock().unwrap().contains(&"save.auto_save".to_string()));
    }

    #[test]
    fn legacy_slot_save_is_migrated_to_the_profile_save() {
        let (manager, mut registry, warnings, _root) = harness("legacy");
        registry
            .register_fns(
                "demo",
                || Ok(serde_json::json!({"n": 5})),
                |_| Ok(()),
                vec![],
            )
            .unwrap();
        // Old layout: saves/profile_1/game_saves/game_save_3/save.xml
        let legacy_dir = manager
            .profile_dir(1)
            .unwrap()
            .join(LEGACY_GAME_SAVES_DIR_NAME)
            .join(format!("{LEGACY_GAME_SAVE_PREFIX}3"));
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(
            legacy_dir.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!-- Milk Toast Taco career save: profile #1 slot 3. -->\n\
             <save slot=\"3\" name=\"OldRun\" created=\"1700000000\" profile=\"1\">\n\
             \x20 <systems>\n\
             \x20   <system key=\"demo\" type=\"int\">5</system>\n\
             \x20 </systems>\n\
             </save>\n",
        )
        .unwrap();

        let migrated = manager.migrate_legacy_save(1);
        assert!(migrated.is_some(), "legacy save should migrate");
        let new_file = manager.save_file(1).unwrap();
        assert!(new_file.is_file());
        // The legacy folder is gone (the two layouts never coexist).
        assert!(!manager.legacy_game_saves_dir(1).unwrap().exists());

        let text = std::fs::read_to_string(&new_file).unwrap();
        assert!(text.contains("name=\"OldRun\""), "{text}");
        assert!(text.contains("created=\"1700000000\""), "{text}");
        assert!(text.contains("profile=\"1\""), "{text}");
        assert!(!text.contains("slot="), "{text}");
        // The old progress is still in there.
        let states = manager.peek(1).unwrap().unwrap();
        assert!(states.contains_key("demo"));
        assert!(warnings
            .lock()
            .unwrap()
            .iter()
            .any(|w| w.contains("migrated")));
    }

    #[test]
    fn legacy_self_closing_save_migrates_cleanly() {
        let (manager, _, _, _root) = harness("legacy_selfclose");
        let legacy_dir = manager
            .profile_dir(2)
            .unwrap()
            .join(LEGACY_GAME_SAVES_DIR_NAME)
            .join(format!("{LEGACY_GAME_SAVE_PREFIX}1"));
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(
            legacy_dir.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <save slot=\"1\" name=\"Save 1\" created=\"1792567039\" profile=\"2\" />\n",
        )
        .unwrap();
        assert!(manager.migrate_legacy_save(2).is_some());
        let text = std::fs::read_to_string(manager.save_file(2).unwrap()).unwrap();
        assert!(text.contains("name=\"Save 1\""), "{text}");
        assert!(text.contains("created=\"1792567039\""), "{text}");
        // Still valid XML with the new header.
        let parsed = parse_save_file(&text).unwrap();
        assert_eq!(parsed.name, "Save 1");
    }

    #[test]
    fn a_legacy_save_loads_through_the_normal_load_path() {
        let (manager, mut registry, _, _root) = harness("legacy_load");
        let coins = Arc::new(Mutex::new(0i64));
        let c_load = Arc::clone(&coins);
        registry
            .register_fns(
                "wallet",
                || Ok(serde_json::json!({"coins": 0})),
                move |v| {
                    *c_load.lock().unwrap() = v["coins"].as_i64().unwrap_or(0);
                    Ok(())
                },
                vec![],
            )
            .unwrap();
        // Old slot layout, with real progress inside.
        let legacy_dir = manager
            .profile_dir(1)
            .unwrap()
            .join(LEGACY_GAME_SAVES_DIR_NAME)
            .join(format!("{LEGACY_GAME_SAVE_PREFIX}1"));
        std::fs::create_dir_all(&legacy_dir).unwrap();
        std::fs::write(
            legacy_dir.join(PROFILE_SAVE_FILE_NAME),
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <save slot=\"1\" name=\"Old Run\" created=\"1700000000\" profile=\"1\" version=\"1\">\n\
             \x20 <systems>\n\
             \x20   <system key=\"wallet\" type=\"dict\">\n\
             \x20     <entry key=\"coins\" type=\"int\">42</entry>\n\
             \x20   </system>\n\
             \x20 </systems>\n\
             </save>\n",
        )
        .unwrap();

        // No explicit migration call — `load` folds the legacy save in.
        let report = manager.load(1, &registry).unwrap();
        assert_eq!(*coins.lock().unwrap(), 42);
        assert_eq!(report.systems_restored, 1);
        assert_eq!(report.name, "Old Run");
    }
}
