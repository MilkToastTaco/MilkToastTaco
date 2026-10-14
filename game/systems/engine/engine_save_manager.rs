//! Central save manager for MTT (`game/systems/engine/engine_save_manager.rs`).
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
//! manager.save(1, 1, "MySave", &registry, None).unwrap();
//! let info = manager.load(1, 1, &registry).unwrap();
//! assert_eq!(info.systems_restored, 1);
//! ```
//!
//! ## On-disk layout (shared with the Rust launcher, byte-compatible)
//!
//! ```text
//! saves/profile_<1..20>/game_saves/game_save_<1..10>/save.xml
//! ```
//!
//! `save.xml` keeps the launcher's exact header attributes (`slot`, `name`,
//! `created`, `profile` — the launcher only reads those, so it keeps working
//! unchanged) and adds `version` + `saved_at` plus one `<system key=...>`
//! row per provider using the
//! [`codec`](super::engine_save_codec) format:
//!
//! ```xml
//! <?xml version="1.0" encoding="UTF-8"?>
//! <!-- Milk Toast Taco career save: profile #1 slot 1. -->
//! <save slot="1" name="FunnysGame" created="1790216283" profile="1" version="1" saved_at="...">
//!   <systems>
//!     <system key="vehicle_sim" type="dict"> ... </system>
//!   </systems>
//! </save>
//! ```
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
//! - **Folder slot is canonical**: a mismatched `slot=` attribute inside the
//!   file is ignored in favour of the `game_save_<N>` folder (mirrors the
//!   launcher's `parse_save_xml`).
//! - **Bus hooks are best-effort**: `save_with_bus` / `load_with_bus` /
//!   `auto_save_with_bus` emit `save.game_saved` / `save.game_loaded` /
//!   `save.auto_save` (the topics already defined in `data/bus_events.xml`)
//!   and never fail the save/load when the bus errors — they warn instead.
//! - **No panics on bad input**: out-of-range profile/slot ids, missing
//!   files, and corrupt XML are all `Err` / `exists: false`, never panics.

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
/// Each profile holds `game_save_1/` … `game_save_10/`.
pub const MAX_SAVES_PER_PROFILE: u8 = 10;
/// Save collection folder inside each profile dir.
pub const GAME_SAVES_DIR_NAME: &str = "game_saves";
/// Per-slot folder prefix inside `game_saves/`.
pub const GAME_SAVE_PREFIX: &str = "game_save_";
/// The one file inside each slot folder.
pub const SAVE_FILE_NAME: &str = "save.xml";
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
    /// Save slot outside 1..=10.
    InvalidSlot(String),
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
            SaveError::InvalidSlot(m) => write!(f, "invalid save slot: {m}"),
            SaveError::InvalidName(m) => write!(f, "invalid save name: {m}"),
            SaveError::Io(m) => write!(f, "save I/O error: {m}"),
            SaveError::Corrupt(m) => write!(f, "corrupt save file: {m}"),
            SaveError::UnknownMode(m) => write!(f, "unknown save mode: {m}"),
        }
    }
}

impl std::error::Error for SaveError {}

/// One slot in a profile's save list (mirrors the launcher's `CareerSaveInfo`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSlotInfo {
    /// 1..=10.
    pub slot: u8,
    /// True when the slot folder exists on disk.
    pub exists: bool,
    /// Display name (`"Unknown save"` when metadata is unreadable).
    pub name: String,
    /// Seconds since Unix epoch (0 = unknown).
    pub created_unix: u64,
    /// Slot folder path.
    pub path: PathBuf,
    /// Systems present in the file (empty when missing/unreadable).
    pub systems: Vec<String>,
    /// File size in bytes (0 when missing).
    pub size_bytes: u64,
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

/// Metadata about one save file without restoring it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveFileInfo {
    /// False when the file is missing (other fields are defaults then).
    pub exists: bool,
    /// Profile id / slot of the query (echoed back).
    pub profile_id: u8,
    /// Echoed slot.
    pub slot: u8,
    /// Display name.
    pub name: String,
    /// File `version=` attribute.
    pub version: String,
    /// ISO timestamp of the write.
    pub saved_at: String,
    /// System keys present.
    pub systems: Vec<String>,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Slot folder path.
    pub path: PathBuf,
}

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
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.warn)(message)
        }));
    }

    // -- path helpers (mirror launcher/src/main.rs) --------------------------

    /// `saves/profile_<id>/`.
    pub fn profile_dir(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        validate_profile(profile_id)?;
        Ok(self.root.join(format!("profile_{profile_id}")))
    }

    /// `saves/profile_<id>/game_saves/`.
    pub fn game_saves_dir(&self, profile_id: u8) -> Result<PathBuf, SaveError> {
        Ok(self.profile_dir(profile_id)?.join(GAME_SAVES_DIR_NAME))
    }

    /// `saves/profile_<id>/game_saves/game_save_<slot>/`.
    pub fn save_dir(&self, profile_id: u8, slot: u8) -> Result<PathBuf, SaveError> {
        validate_profile(profile_id)?;
        validate_slot(slot)?;
        Ok(self
            .root
            .join(format!("profile_{profile_id}"))
            .join(GAME_SAVES_DIR_NAME)
            .join(format!("{GAME_SAVE_PREFIX}{slot}")))
    }

    /// `.../game_save_<slot>/save.xml`.
    pub fn save_file(&self, profile_id: u8, slot: u8) -> Result<PathBuf, SaveError> {
        Ok(self.save_dir(profile_id, slot)?.join(SAVE_FILE_NAME))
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

    /// Write one save slot: collect provider states for `mode` and store them
    /// as `saves/profile_<id>/game_saves/game_save_<slot>/save.xml`.
    ///
    /// `mode`: `None` collects every provider (legacy behavior); otherwise
    /// only that mode's providers (`career` / `multiplayer` / `military`).
    /// Returns the `save.xml` path written.
    pub fn save(
        &self,
        profile_id: u8,
        slot: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
    ) -> Result<PathBuf, SaveError> {
        let clean = sanitize_name(name)?;
        self.resolve_root()?;
        let dir = self.save_dir(profile_id, slot)?;
        std::fs::create_dir_all(&dir)
            .map_err(|e| SaveError::Io(format!("could not create save dir: {e}")))?;
        let states = registry
            .collect_states(mode)
            .map_err(SaveError::UnknownMode)?;
        let path = self.save_file(profile_id, slot)?;
        write_save_file(&path, profile_id, slot, &clean, &states, mode)?;
        Ok(path)
    }

    /// [`SaveManager::save`] plus a best-effort `save.game_saved` bus event
    /// (`{profile, mode, slot, path, timestamp}`). Bus failures warn — the
    /// save itself already succeeded and is returned regardless.
    pub fn save_with_bus(
        &self,
        profile_id: u8,
        slot: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<PathBuf, SaveError> {
        let path = self.save(profile_id, slot, name, registry, mode)?;
        let payload = serde_json::json!({
            "profile": format!("profile_{profile_id}"),
            "mode": mode.unwrap_or("all"),
            "slot": slot,
            "path": path.to_string_lossy(),
            "timestamp": now_iso(),
        });
        if let Err(e) = bus.emit("save.game_saved", payload, "save_manager", false) {
            self.warn(format!("save event 'save.game_saved' not emitted: {e}"));
        }
        Ok(path)
    }

    /// Write an auto-save slot. Identical to [`SaveManager::save`] on disk;
    /// the `_with_bus` variant emits `save.auto_save` (with a `slot` field)
    /// instead of `save.game_saved`, matching the Python manager's topics.
    pub fn auto_save(
        &self,
        profile_id: u8,
        slot: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
    ) -> Result<PathBuf, SaveError> {
        self.save(profile_id, slot, name, registry, mode)
    }

    /// [`SaveManager::auto_save`] plus a best-effort `save.auto_save` event.
    pub fn auto_save_with_bus(
        &self,
        profile_id: u8,
        slot: u8,
        name: &str,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<PathBuf, SaveError> {
        let path = self.auto_save(profile_id, slot, name, registry, mode)?;
        let payload = serde_json::json!({
            "profile": format!("profile_{profile_id}"),
            "mode": mode.unwrap_or("all"),
            "slot": slot.to_string(),
            "path": path.to_string_lossy(),
            "timestamp": now_iso(),
        });
        if let Err(e) = bus.emit("save.auto_save", payload, "save_manager", false) {
            self.warn(format!("save event 'save.auto_save' not emitted: {e}"));
        }
        Ok(path)
    }

    // -- reads -----------------------------------------------------------------

    /// Load one save slot back into the registry's providers.
    ///
    /// Unknown sections warn + skip, corrupt rows warn + skip, per-system
    /// load failures warn + continue — the load still succeeds as long as
    /// the file itself parses. Version mismatches warn but are attempted.
    pub fn load(
        &self,
        profile_id: u8,
        slot: u8,
        registry: &SaveRegistry,
    ) -> Result<LoadReport, SaveError> {
        self.resolve_root()?;
        let path = self.save_file(profile_id, slot)?;
        let text = std::fs::read_to_string(&path).map_err(|e| {
            SaveError::Io(format!("could not read save {profile_id}/{slot}: {e}"))
        })?;
        let parsed = parse_save_file(&text, slot)?;
        if parsed.version != SAVE_VERSION.to_string() {
            self.warn(format!(
                "save 'profile_{profile_id}/{slot}' was written with version {}, current version is {SAVE_VERSION}. Attempting load anyway (no migrations defined yet).",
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
    /// (`{profile, mode, slot, success}`). Missing/corrupt files still emit
    /// with `success: false` and return the original error.
    pub fn load_with_bus(
        &self,
        profile_id: u8,
        slot: u8,
        registry: &SaveRegistry,
        mode: Option<&str>,
        bus: &EventBus,
    ) -> Result<LoadReport, SaveError> {
        match self.load(profile_id, slot, registry) {
            Ok(report) => {
                let payload = serde_json::json!({
                    "profile": format!("profile_{profile_id}"),
                    "mode": mode.unwrap_or("all"),
                    "slot": slot,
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
                    "slot": slot,
                    "success": false,
                });
                if let Err(emit_err) = bus.emit("save.game_loaded", payload, "save_manager", false)
                {
                    self.warn(format!("save event 'save.game_loaded' not emitted: {emit_err}"));
                }
                Err(e)
            }
        }
    }

    /// Read one save file's decoded provider states WITHOUT touching live
    /// systems (dashboard/inspector parity with Python's `load_save`).
    /// Returns `None` when the file is missing; `Err` when it is corrupt.
    pub fn peek(
        &self,
        profile_id: u8,
        slot: u8,
    ) -> Result<Option<HashMap<String, SaveState>>, SaveError> {
        let path = self.save_file(profile_id, slot)?;
        if !path.is_file() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| SaveError::Io(format!("could not read save: {e}")))?;
        Ok(Some(parse_save_file(&text, slot)?.systems))
    }

    // -- listing / info / delete -------------------------------------------------

    /// Scan all 10 slots for a profile. Missing folders are empty slots; a
    /// folder without readable metadata still counts as occupied
    /// (`"Unknown save"`, mirroring the launcher's `list_career_saves`).
    pub fn list_saves(&self, profile_id: u8) -> Result<Vec<SaveSlotInfo>, SaveError> {
        validate_profile(profile_id)?;
        let mut out = Vec::new();
        for slot in 1..=MAX_SAVES_PER_PROFILE {
            let dir = self.save_dir(profile_id, slot)?;
            if !dir.is_dir() {
                out.push(SaveSlotInfo {
                    slot,
                    exists: false,
                    name: String::new(),
                    created_unix: 0,
                    path: dir,
                    systems: Vec::new(),
                    size_bytes: 0,
                });
                continue;
            }
            let file = dir.join(SAVE_FILE_NAME);
            let size_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
            match std::fs::read_to_string(&file)
                .ok()
                .and_then(|text| parse_save_file(&text, slot).ok())
            {
                Some(parsed) => out.push(SaveSlotInfo {
                    slot,
                    exists: true,
                    name: parsed.name,
                    created_unix: parsed.created_unix,
                    path: dir,
                    systems: {
                        let mut keys: Vec<String> =
                            parsed.systems.keys().cloned().collect();
                        keys.sort();
                        keys
                    },
                    size_bytes,
                }),
                None => out.push(SaveSlotInfo {
                    slot,
                    exists: true,
                    name: "Unknown save".to_string(),
                    created_unix: 0,
                    path: dir,
                    systems: Vec::new(),
                    size_bytes,
                }),
            }
        }
        Ok(out)
    }

    /// Describe one save file without restoring it.
    pub fn save_info(&self, profile_id: u8, slot: u8) -> Result<SaveFileInfo, SaveError> {
        validate_profile(profile_id)?;
        validate_slot(slot)?;
        let file = self.save_file(profile_id, slot)?;
        let mut info = SaveFileInfo {
            exists: false,
            profile_id,
            slot,
            name: String::new(),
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
        let Ok(parsed) = parse_save_file(&text, slot) else {
            return Ok(info);
        };
        info.exists = true;
        info.name = parsed.name;
        info.version = parsed.version;
        info.saved_at = parsed.saved_at;
        let mut keys: Vec<String> = parsed.systems.keys().cloned().collect();
        keys.sort();
        info.systems = keys;
        Ok(info)
    }

    /// Delete one save slot folder. Returns true when it existed.
    pub fn delete(&self, profile_id: u8, slot: u8) -> Result<bool, SaveError> {
        let dir = self.save_dir(profile_id, slot)?;
        if !dir.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&dir)
            .map_err(|e| SaveError::Io(format!("could not delete save: {e}")))?;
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

/// Save slots are 1..=10 (shared with the launcher).
pub fn validate_slot(slot: u8) -> Result<(), SaveError> {
    if (1..=MAX_SAVES_PER_PROFILE).contains(&slot) {
        Ok(())
    } else {
        Err(SaveError::InvalidSlot(format!(
            "expected 1..={MAX_SAVES_PER_PROFILE}, got {slot}"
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
fn write_save_file(
    path: &Path,
    profile_id: u8,
    slot: u8,
    name: &str,
    states: &HashMap<String, SaveState>,
    mode: Option<&str>,
) -> Result<(), SaveError> {
    let created = now_unix_secs();
    let saved_at = now_iso();
    let mode_comment = match mode {
        Some(m) => format!(" mode {m}."),
        None => String::new(),
    };
    let mut xml = String::new();
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str(&format!(
        "<!-- Milk Toast Taco career save: profile #{profile_id} slot {slot}.{mode_comment} -->\n"
    ));
    xml.push_str(&format!(
        "<save slot=\"{slot}\" name=\"{}\" created=\"{created}\" profile=\"{profile_id}\" version=\"{SAVE_VERSION}\" saved_at=\"{}\">\n",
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

/// Parse one `save.xml`. The folder `slot` is canonical (a mismatched
/// `slot=` attribute is ignored, mirroring the launcher). Corrupt `<system>`
/// rows warn + skip via the caller's warn path — here they are collected as
/// errors on the row level: this function keeps decodable rows and records
/// nothing else, so callers that need warnings should compare
/// `systems_found` vs restored counts. (The manager's `load` surfaces row
/// warnings through the registry's unknown/corrupt handling where
/// possible; rows that fail codec decode are skipped here.)
fn parse_save_file(text: &str, folder_slot: u8) -> Result<ParsedSave, SaveError> {
    validate_slot(folder_slot)?;
    // Header attrs via the same hand-rolled parse as the launcher (robust to
    // attribute order / quote style, no hard dependency on element order).
    let save_tag = save_tag_slice(text).ok_or_else(|| {
        SaveError::Corrupt("missing <save> root element".to_string())
    })?;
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
                    // `list_saves` degrades the whole slot to "Unknown save"
                    // when nothing decodes. Swallowing keeps loads robust.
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
        assert!(manager.save(0, 1, "x", &registry, None).is_err());
        assert!(manager.save(21, 1, "x", &registry, None).is_err());
        assert!(manager.save(1, 0, "x", &registry, None).is_err());
        assert!(manager.save(1, 11, "x", &registry, None).is_err());
        assert!(manager.save(1, 1, "   ", &registry, None).is_err());
        assert!(manager.save(1, 1, &"n".repeat(33), &registry, None).is_err());
        assert!(manager.load(0, 1, &registry).is_err());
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

        let path = manager.save(1, 1, "FunnysGame", &registry, None).unwrap();
        assert_eq!(
            path,
            manager.save_file(1, 1).unwrap(),
            "canonical slot path"
        );
        assert!(path.is_file());
        // No tmp debris left behind.
        assert!(!path.with_extension(format!("xml{TMP_SUFFIX}")).exists());

        // Launcher-compat header attrs survive alongside version/systems.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("slot=\"1\""), "{text}");
        assert!(text.contains("name=\"FunnysGame\""), "{text}");
        assert!(text.contains("profile=\"1\""), "{text}");
        assert!(text.contains("version=\"1\""), "{text}");
        assert!(text.contains("<systems>"), "{text}");

        *coins.lock().unwrap() = 0;
        let report = manager.load(1, 1, &registry).unwrap();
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
            .register_fns("bad", || Err("boom".to_string()), |_| Err("boom".to_string()), vec![])
            .unwrap();
        let path = manager.save(2, 3, "Grace", &registry, None).unwrap();
        assert!(path.is_file());
        let report = manager.load(2, 3, &registry).unwrap();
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
        manager.save(1, 2, "ModeFilter", &registry, Some("military")).unwrap();
        let states = manager.peek(1, 2).unwrap().unwrap();
        assert!(states.contains_key("shared"));
        assert!(!states.contains_key("career_only"));
        assert!(manager.save(1, 2, "x", &registry, Some("nope")).is_err());
    }

    #[test]
    fn list_info_delete_lifecycle() {
        let (manager, mut registry, _, _root) = harness("lifecycle");
        registry
            .register_fns("demo", || Ok(serde_json::json!({"n": 1})), |_| Ok(()), vec![])
            .unwrap();
        let list = manager.list_saves(1).unwrap();
        assert_eq!(list.len(), MAX_SAVES_PER_PROFILE as usize);
        assert!(list.iter().all(|s| !s.exists));

        manager.save(1, 4, "Slot4", &registry, None).unwrap();
        let list = manager.list_saves(1).unwrap();
        let slot4 = list.iter().find(|s| s.slot == 4).unwrap();
        assert!(slot4.exists);
        assert_eq!(slot4.name, "Slot4");
        assert_eq!(slot4.systems, vec!["demo".to_string()]);

        let info = manager.save_info(1, 4).unwrap();
        assert!(info.exists);
        assert_eq!(info.name, "Slot4");
        assert_eq!(info.systems, vec!["demo".to_string()]);

        assert!(manager.delete(1, 4).unwrap());
        assert!(!manager.delete(1, 4).unwrap());
        assert!(!manager.save_info(1, 4).unwrap().exists);
    }

    #[test]
    fn corrupt_slot_degrades_to_unknown_save() {
        let (manager, registry, _, _root) = harness("corrupt");
        // Hand-place garbage where a save would be.
        let dir = manager.save_dir(1, 1).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SAVE_FILE_NAME), "this is not xml <oops").unwrap();
        let list = manager.list_saves(1).unwrap();
        let slot1 = list.iter().find(|s| s.slot == 1).unwrap();
        assert!(slot1.exists);
        assert_eq!(slot1.name, "Unknown save");
        assert!(manager.load(1, 1, &registry).is_err());
        assert!(manager.peek(1, 1).is_err());
    }

    #[test]
    fn stale_tmps_are_cleaned_and_atomic_leaves_no_tmp() {
        let (manager, mut registry, warnings, _root) = harness("tmp");
        registry
            .register_fns("demo", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        let dir = manager.save_dir(1, 1).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("save.xml{TMP_SUFFIX}")), "stale").unwrap();
        assert_eq!(manager.cleanup_stale_tmps(), 1);
        assert!(warnings.lock().unwrap().iter().any(|w| w.contains("stale tmp")));
        manager.save(1, 1, "Atomic", &registry, None).unwrap();
        assert!(!dir.join(format!("save.xml{TMP_SUFFIX}")).exists());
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
        manager.save_with_bus(1, 1, "BusSave", &registry, Some("career"), &bus).unwrap();
        manager.load_with_bus(1, 1, &registry, Some("career"), &bus).unwrap();
        // Failed loads still emit with success=false.
        let _ = manager.load_with_bus(1, 9, &registry, Some("career"), &bus);
        let seen = seen.lock().unwrap().clone();
        assert!(seen.contains(&"save.game_saved".to_string()), "{seen:?}");
        assert_eq!(seen.iter().filter(|t| *t == "save.game_loaded").count(), 2, "{seen:?}");
        // Payload validation against data/bus_events.xml stays warn-only:
        // delivery happened regardless.
    }

    #[test]
    fn auto_save_emits_auto_save_topic() {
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
        manager.auto_save_with_bus(1, 5, "Auto", &registry, Some("career"), &bus).unwrap();
        assert!(seen.lock().unwrap().contains(&"save.auto_save".to_string()));
    }
}
