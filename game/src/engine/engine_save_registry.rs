//! Save provider registry for the MTT save system
//! (`game/src/engine/engine_save_registry.rs`).
//!
//! Rust port of the Python save registry
//! (`archive/game_old/core/systems/save_registry.py`): systems register a
//! save/load pair under a unique key, and the save manager iterates the
//! registry without ever importing individual systems directly. Wiring a new
//! system up for saves is one `register` call in that system's own module.
//!
//! ```rust,ignore
//! // ignore: doctests linking `mtt_game` can't build here — Bevy ships
//! // staticlibs that rustdoc can't link (pre-existing workspace quirk).
//! use mtt_game::engine::engine_save_registry::{FnProvider, SaveRegistry};
//! use serde_json::json;
//! use std::sync::{Arc, Mutex};
//!
//! let mut registry = SaveRegistry::new();
//! let coins = Arc::new(Mutex::new(35));
//! let c_save = Arc::clone(&coins);
//! let c_load = Arc::clone(&coins);
//! registry.register(FnProvider::new(
//!     "wallet",
//!     move || Ok(json!({"coins": *c_save.lock().unwrap()})),
//!     move |v| { *c_load.lock().unwrap() = v["coins"].as_i64().unwrap_or(0); Ok(()) },
//!     vec!["career".to_string()],
//! ).unwrap()).unwrap();
//! ```
//!
//! ## Robustness contract (why this file is shaped the way it is)
//!
//! - One bad provider never fails the whole save/load: `collect_states`
//!   warns + skips providers whose `save()` errors, and `restore_states`
//!   warns + continues when a `load()` errors (mirrors Python).
//! - Unknown sections in a save file warn + skip (forward compatibility:
//!   old builds can still load saves written by newer builds).
//! - Legacy aliases (`time` -> `gametime`, `bank_cards` -> `bank`) resolve
//!   to the canonical loader so hand-edited / pre-rename saves restore.
//! - Mode filtering: providers declare modes (`career`, `multiplayer`,
//!   `military`, or `all` = every mode). `None` / `"all"` collects
//!   everything (legacy behavior); otherwise only that mode's providers.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

/// JSON-like system state (mirrors the bus `Payload` contract).
pub type SaveState = Value;

/// Warning sink. Defaults to `eprintln!`; inject a collector in tests.
pub type WarnHandler = Arc<dyn Fn(String) + Send + Sync + 'static>;

/// Game modes known to the save system. `"all"` means every mode.
pub const ALL_MODES: &[&str] = &["career", "multiplayer", "military"];
/// Mode marker meaning "include this provider in every mode".
pub const ALL_MARKER: &str = "all";

/// Default legacy key aliases: old section name -> canonical provider key.
///
/// `bank` is the canonical finance key (see `BANK_SAVE_KEY` in the
/// bank_wallet system): `bank_cards` is the archived Python card section,
/// and `wallet` / `economy` / `bank_wallet` are the thin-wrapper / draft
/// names that all resolve to the same loader.
pub fn default_aliases() -> HashMap<String, String> {
    HashMap::from([
        ("time".to_string(), "gametime".to_string()),
        ("bank_cards".to_string(), "bank".to_string()),
        ("wallet".to_string(), "bank".to_string()),
        ("economy".to_string(), "bank".to_string()),
        ("bank_wallet".to_string(), "bank".to_string()),
    ])
}

/// A system that can save + restore its own state.
///
/// Implement this on your system (or use [`FnProvider`] for closures).
/// `save` must return plain JSON-like data; `load` must restore from what
/// `save` produced and handle missing/extra fields gracefully (saves may be
/// hand-edited or from older builds).
pub trait SaveProvider: Send + Sync {
    /// Unique key this system's data is stored under in the save file.
    fn key(&self) -> &str;
    /// Which game modes include this provider (`["all"]` = every mode).
    fn modes(&self) -> Vec<String> {
        vec![ALL_MARKER.to_string()]
    }
    /// Snapshot current state.
    fn save(&self) -> Result<SaveState, String>;
    /// Restore state (graceful: warn-worthy issues should be `Err`, and the
    /// manager will warn + continue with the next system).
    fn load(&self, state: &SaveState) -> Result<(), String>;
}

/// Closure type for provider snapshots.
pub type SaveFn = Box<dyn Fn() -> Result<SaveState, String> + Send + Sync>;
/// Closure type for provider restores.
pub type LoadFn = Box<dyn Fn(&SaveState) -> Result<(), String> + Send + Sync>;

/// Closure-based provider so systems don't need a newtype just to register.
///
/// ```rust,ignore
/// // ignore: doctests linking `mtt_game` can't build here (Bevy-staticlib
/// // rustdoc quirk, pre-existing).
/// use mtt_game::engine::engine_save_registry::{FnProvider, SaveProvider};
/// use serde_json::json;
/// let p = FnProvider::new("demo", || Ok(json!({})), |_| Ok(()), vec![]).unwrap();
/// assert_eq!(p.key(), "demo");
/// ```
pub struct FnProvider {
    key: String,
    modes: Vec<String>,
    save_fn: SaveFn,
    load_fn: LoadFn,
}

impl FnProvider {
    /// Build a provider from two closures. Empty `modes` normalizes to
    /// `["all"]`; unknown mode names return `Err` instead of registering.
    pub fn new(
        key: &str,
        save_fn: impl Fn() -> Result<SaveState, String> + Send + Sync + 'static,
        load_fn: impl Fn(&SaveState) -> Result<(), String> + Send + Sync + 'static,
        modes: Vec<String>,
    ) -> Result<Self, String> {
        let key = key.trim().to_string();
        if key.is_empty() {
            return Err("save provider key must be a non-empty string".to_string());
        }
        Ok(Self {
            key,
            modes: normalize_modes(&modes)?,
            save_fn: Box::new(save_fn),
            load_fn: Box::new(load_fn),
        })
    }
}

impl SaveProvider for FnProvider {
    fn key(&self) -> &str {
        &self.key
    }
    fn modes(&self) -> Vec<String> {
        self.modes.clone()
    }
    fn save(&self) -> Result<SaveState, String> {
        (self.save_fn)()
    }
    fn load(&self, state: &SaveState) -> Result<(), String> {
        (self.load_fn)(state)
    }
}

/// Normalize a modes list to lowercase; `[]` / empty means `["all"]`.
/// Errors on unknown mode names so typos fail fast at registration time
/// (not silently at save time when the provider would vanish from saves).
pub fn normalize_modes(modes: &[String]) -> Result<Vec<String>, String> {
    if modes.is_empty() {
        return Ok(vec![ALL_MARKER.to_string()]);
    }
    let mut seen: Vec<String> = Vec::new();
    for m in modes {
        let m = m.trim().to_lowercase();
        if m.is_empty() || seen.contains(&m) {
            continue;
        }
        if m != ALL_MARKER && !ALL_MODES.contains(&m.as_str()) {
            return Err(format!(
                "unknown save mode '{m}'. valid modes: {ALL_MODES:?} + [\"{ALL_MARKER}\"]"
            ));
        }
        seen.push(m);
    }
    if seen.is_empty() {
        return Ok(vec![ALL_MARKER.to_string()]);
    }
    Ok(seen)
}

/// Normalize a mode filter for collection: `None` / `""` / `"all"` means
/// every provider (legacy behavior); otherwise must be a known mode.
fn normalize_filter(mode: Option<&str>) -> Result<Option<String>, String> {
    match mode {
        None => Ok(None),
        Some(m) => {
            let m = m.trim().to_lowercase();
            if m.is_empty() || m == ALL_MARKER {
                Ok(None)
            } else if ALL_MODES.contains(&m.as_str()) {
                Ok(Some(m))
            } else {
                Err(format!(
                    "unknown save mode '{m}'. valid modes: {ALL_MODES:?}"
                ))
            }
        }
    }
}

/// Provider registry. Owns its state; share via `&mut` (registration is a
/// setup-time operation, saves take `&`).
pub struct SaveRegistry {
    providers: HashMap<String, Arc<dyn SaveProvider>>,
    aliases: HashMap<String, String>,
    warn: WarnHandler,
}

impl Default for SaveRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SaveRegistry {
    /// Empty registry with default aliases + `eprintln!` warnings.
    pub fn new() -> Self {
        Self::with_warn_handler(Arc::new(|msg: String| eprintln!("WARNING: {msg}")))
    }

    /// Registry with a custom warning sink (tests / dashboards).
    pub fn with_warn_handler(warn: WarnHandler) -> Self {
        Self {
            providers: HashMap::new(),
            aliases: default_aliases(),
            warn,
        }
    }

    fn warn(&self, message: String) {
        // Warnings must never crash saves (mirrors the bus philosophy).
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.warn)(message)));
    }

    /// Register a provider. Overwriting an existing key warns (mirrors
    /// Python) but succeeds — last registration wins.
    pub fn register<P: SaveProvider + 'static>(&mut self, provider: P) -> Result<(), String> {
        let key = provider.key().trim().to_string();
        if key.is_empty() {
            return Err("save provider key must be a non-empty string".to_string());
        }
        // Validate modes now so typos fail fast.
        normalize_modes(&provider.modes())?;
        if self.providers.contains_key(&key) {
            self.warn(format!(
                "save provider '{key}' registered twice, overwriting previous registration"
            ));
        }
        self.providers.insert(key, Arc::new(provider));
        Ok(())
    }

    /// Convenience: build + register an [`FnProvider`] in one call.
    pub fn register_fns(
        &mut self,
        key: &str,
        save_fn: impl Fn() -> Result<SaveState, String> + Send + Sync + 'static,
        load_fn: impl Fn(&SaveState) -> Result<(), String> + Send + Sync + 'static,
        modes: Vec<String>,
    ) -> Result<(), String> {
        self.register(FnProvider::new(key, save_fn, load_fn, modes)?)
    }

    /// Remove one provider. Returns true when one was removed.
    pub fn unregister(&mut self, key: &str) -> bool {
        self.providers.remove(key.trim()).is_some()
    }

    /// Clear all providers (test isolation). Aliases are kept.
    pub fn clear(&mut self) {
        self.providers.clear();
    }

    /// Number of registered providers.
    pub fn len(&self) -> usize {
        self.providers.len()
    }

    /// True when no providers are registered.
    pub fn is_empty(&self) -> bool {
        self.providers.is_empty()
    }

    /// Sorted provider keys, optionally filtered to one game mode.
    pub fn keys(&self, mode: Option<&str>) -> Result<Vec<String>, String> {
        let filter = normalize_filter(mode)?;
        let mut out: Vec<String> = self
            .providers
            .iter()
            .filter(|(_, p)| match &filter {
                None => true,
                Some(m) => {
                    let allowed = p.modes();
                    allowed.iter().any(|a| a == ALL_MARKER || a == m)
                }
            })
            .map(|(k, _)| k.clone())
            .collect();
        out.sort();
        Ok(out)
    }

    /// Modes declared by one provider (`["all"]` when unregistered).
    pub fn provider_modes(&self, key: &str) -> Vec<String> {
        self.providers
            .get(key.trim())
            .map(|p| p.modes())
            .unwrap_or_else(|| vec![ALL_MARKER.to_string()])
    }

    /// Override the legacy alias map (default: `time`/`bank_cards`).
    pub fn set_aliases(&mut self, aliases: HashMap<String, String>) {
        self.aliases = aliases;
    }

    /// Collect snapshots from providers for one mode.
    ///
    /// Failures warn + skip that system (one broken system never fails the
    /// whole save). Returns key -> state for every provider that succeeded.
    pub fn collect_states(&self, mode: Option<&str>) -> Result<HashMap<String, SaveState>, String> {
        let filter = normalize_filter(mode)?;
        let mut keys: Vec<String> = self.providers.keys().cloned().collect();
        keys.sort();
        let mut out = HashMap::new();
        for key in keys {
            let Some(provider) = self.providers.get(&key) else {
                continue;
            };
            let allowed = provider.modes();
            let included = match &filter {
                None => true,
                Some(m) => allowed.iter().any(|a| a == ALL_MARKER || a == m),
            };
            if !included {
                continue;
            }
            match provider.save() {
                Ok(state) => {
                    out.insert(key, state);
                }
                Err(e) => {
                    self.warn(format!("failed to save system '{key}': {e}"));
                }
            }
        }
        Ok(out)
    }

    /// Restore snapshots into providers.
    ///
    /// Unknown sections warn + skip (forward compatibility); alias keys
    /// resolve to their canonical loader with a warning; per-system `load`
    /// failures warn + continue. Never fails the whole load for one bad
    /// section — returns the number of systems successfully restored.
    pub fn restore_states(&self, states: &HashMap<String, SaveState>) -> usize {
        let mut keys: Vec<&String> = states.keys().collect();
        keys.sort();
        let mut restored = 0;
        for key in keys {
            let state = &states[key];
            if let Some(provider) = self.providers.get(key) {
                match provider.load(state) {
                    Ok(()) => restored += 1,
                    Err(e) => self.warn(format!("failed to restore system '{key}': {e}")),
                }
                continue;
            }
            // Legacy alias: old section name -> canonical provider.
            if let Some(canonical) = self.aliases.get(key) {
                if let Some(provider) = self.providers.get(canonical) {
                    self.warn(format!(
                        "save uses legacy '{key}' section, restoring as '{canonical}'"
                    ));
                    match provider.load(state) {
                        Ok(()) => restored += 1,
                        Err(e) => self.warn(format!(
                            "failed to restore system '{canonical}' (from '{key}'): {e}"
                        )),
                    }
                    continue;
                }
            }
            self.warn(format!(
                "save contains data for unknown system '{key}', skipping"
            ));
        }
        restored
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn quiet_registry() -> (SaveRegistry, Arc<Mutex<Vec<String>>>) {
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let w = Arc::clone(&warnings);
        let registry = SaveRegistry::with_warn_handler(Arc::new(move |msg: String| {
            w.lock().unwrap().push(msg)
        }));
        (registry, warnings)
    }

    #[test]
    fn empty_modes_mean_all() {
        assert_eq!(normalize_modes(&[]).unwrap(), vec![ALL_MARKER]);
        let p = FnProvider::new("k", || Ok(Value::Null), |_| Ok(()), vec![]).unwrap();
        assert_eq!(p.modes(), vec![ALL_MARKER]);
    }

    #[test]
    fn unknown_modes_fail_fast() {
        assert!(normalize_modes(&["nope".to_string()]).is_err());
        assert!(FnProvider::new(
            "k",
            || Ok(Value::Null),
            |_| Ok(()),
            vec!["nope".to_string()]
        )
        .is_err());
    }

    #[test]
    fn empty_key_is_rejected() {
        assert!(FnProvider::new("  ", || Ok(Value::Null), |_| Ok(()), vec![]).is_err());
    }

    #[test]
    fn mode_filtering_includes_all_providers() {
        let (mut reg, _) = quiet_registry();
        reg.register_fns("a", || Ok(Value::Null), |_| Ok(()), vec![])
            .unwrap();
        reg.register_fns(
            "b",
            || Ok(Value::Null),
            |_| Ok(()),
            vec!["career".to_string()],
        )
        .unwrap();
        assert_eq!(reg.keys(None).unwrap(), vec!["a", "b"]);
        assert_eq!(reg.keys(Some("career")).unwrap(), vec!["a", "b"]);
        assert_eq!(reg.keys(Some("military")).unwrap(), vec!["a"]);
        assert!(reg.keys(Some("nope")).is_err());
    }

    #[test]
    fn one_failing_save_does_not_fail_collection() {
        let (mut reg, warnings) = quiet_registry();
        reg.register_fns("good", || Ok(serde_json::json!(1)), |_| Ok(()), vec![])
            .unwrap();
        reg.register_fns("bad", || Err("boom".to_string()), |_| Ok(()), vec![])
            .unwrap();
        let states = reg.collect_states(None).unwrap();
        assert!(states.contains_key("good"));
        assert!(!states.contains_key("bad"));
        assert!(warnings.lock().unwrap().iter().any(|w| w.contains("'bad'")));
    }

    #[test]
    fn restore_skips_unknown_and_uses_aliases() {
        let (mut reg, warnings) = quiet_registry();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_c = Arc::clone(&seen);
        reg.register_fns(
            "gametime",
            || Ok(Value::Null),
            move |_| {
                seen_c.lock().unwrap().push("gametime".to_string());
                Ok(())
            },
            vec![],
        )
        .unwrap();
        let states = HashMap::from([
            ("time".to_string(), serde_json::json!({})), // legacy alias
            ("future_system".to_string(), serde_json::json!({})), // unknown
        ]);
        let restored = reg.restore_states(&states);
        assert_eq!(restored, 1);
        assert_eq!(*seen.lock().unwrap(), vec!["gametime".to_string()]);
        let warns = warnings.lock().unwrap().join("\n");
        assert!(warns.contains("legacy 'time'"), "{warns}");
        assert!(warns.contains("unknown system 'future_system'"), "{warns}");
    }

    #[test]
    fn restore_continues_past_failing_loader() {
        let (mut reg, warnings) = quiet_registry();
        reg.register_fns(
            "bad",
            || Ok(Value::Null),
            |_| Err("boom".to_string()),
            vec![],
        )
        .unwrap();
        let seen = Arc::new(Mutex::new(0u32));
        let seen_c = Arc::clone(&seen);
        reg.register_fns(
            "good",
            || Ok(Value::Null),
            move |_| {
                *seen_c.lock().unwrap() += 1;
                Ok(())
            },
            vec![],
        )
        .unwrap();
        let states = HashMap::from([
            ("bad".to_string(), Value::Null),
            ("good".to_string(), Value::Null),
        ]);
        assert_eq!(reg.restore_states(&states), 1);
        assert_eq!(*seen.lock().unwrap(), 1);
        assert!(warnings.lock().unwrap().iter().any(|w| w.contains("'bad'")));
    }
}
