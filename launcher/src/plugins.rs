//! Milk Toast Taco plugin system (launcher side).
//!
//! Layout (data-driven, see `data/plugins/README.md`):
//! ```text
//! data/plugins/
//!     plugins_state.xml      // global enable/disable state (missing id = enabled)
//!     official/              // ships with the game, always installed (toggle only)
//!         <id>/plugin.xml + scripts/
//!     community/             // Plugin Browser downloads land here
//!         <id>/plugin.xml + scripts/
//! ```
//!
//! A plugin is a folder with a `plugin.xml` manifest. Parsing is lenient by
//! design: one corrupt manifest warns + skips, never breaks the scan. The
//! parent folder (`official/` vs `community/`) is canonical for the source;
//! a mismatched `source="..."` attribute only warns. `scripts/` is reserved
//! for future Lua — presence is reported, nothing is executed.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Where a plugin lives on disk. Canonical from the parent folder, never
/// trusted from the XML attribute alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginSource {
    Official,
    Community,
}

impl PluginSource {
    /// Folder name under `data/plugins/`.
    pub fn dir_name(self) -> &'static str {
        match self {
            PluginSource::Official => "official",
            PluginSource::Community => "community",
        }
    }

    /// Short badge for the UI.
    pub fn label(self) -> &'static str {
        match self {
            PluginSource::Official => "Official",
            PluginSource::Community => "Community",
        }
    }

    fn from_attr(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "official" => Some(PluginSource::Official),
            "community" | "third-party" | "third_party" | "thirdparty" => {
                Some(PluginSource::Community)
            }
            _ => None,
        }
    }
}

/// One `<plugin id="..." min_version="..."/>` entry inside `<depends>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginDependency {
    pub id: String,
    pub min_version: Option<String>,
}

/// Parsed `plugin.xml` manifest (folder + state joined in [`PluginInfo`]).
#[derive(Clone, Debug)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    /// Free-form `updated="..."` stamp (e.g. `2026-10-11`).
    pub updated: String,
    pub source: PluginSource,
    pub dependencies: Vec<PluginDependency>,
    /// `<scripts entry="scripts/main.lua"/>`, if present.
    pub scripts_entry: Option<String>,
    pub game_min: Option<String>,
}

/// One installed plugin: manifest + live state + scan warnings.
#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub manifest: PluginManifest,
    /// Folder holding `plugin.xml` (e.g. `data/plugins/official/foo/`).
    pub path: PathBuf,
    /// From `plugins_state.xml`; missing entries default to enabled.
    pub enabled: bool,
    /// True when a `scripts/` dir (or the declared entry file) exists.
    pub has_scripts: bool,
    /// Dependency ids with no installed plugin of that id.
    pub missing_deps: Vec<String>,
    /// Non-fatal scan notes (folder/id mismatch, source mismatch, ...).
    pub warnings: Vec<String>,
}

/// `data/plugins/` under a game root.
pub fn plugins_dir(game_root: &Path) -> PathBuf {
    game_root.join("data").join("plugins")
}

/// `data/plugins/plugins_state.xml` (global enable/disable map).
pub fn state_file(game_root: &Path) -> PathBuf {
    plugins_dir(game_root).join("plugins_state.xml")
}

/// Create `official/` + `community/` when missing (best effort, ignored
/// failures so read-only disks never break the launcher).
pub fn ensure_layout(game_root: &Path) {
    for source in [PluginSource::Official, PluginSource::Community] {
        let dir = plugins_dir(game_root).join(source.dir_name());
        let _ = std::fs::create_dir_all(&dir);
    }
}

/// Plugin folder ids: lowercase letters, digits, `_`/`-`, 1–64 chars.
pub fn valid_plugin_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Parse one `plugin.xml` document.
///
/// `folder_id` is the folder name (canonical id) and `source` the parent
/// folder (canonical source). Returns the manifest plus non-fatal warnings.
/// Unknown extra tags/attrs are ignored for forward compatibility.
pub fn parse_plugin_xml(
    text: &str,
    folder_id: &str,
    source: PluginSource,
) -> Result<(PluginManifest, Vec<String>), String> {
    let mut warnings = Vec::new();
    // roxmltree is strict XML: surface its error as a skip reason.
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("bad XML: {e}"))?;
    let root = doc.root_element();
    if root.tag_name().name() != "plugin" {
        return Err("missing <plugin> root".to_string());
    }

    // Small helpers: attribute (trimmed) or child-text (trimmed).
    let attr = |key: &str| root.attribute(key).map(|v| v.trim().to_string());
    let child_text = |tag: &str| {
        root.children()
            .find(|n| n.is_element() && n.tag_name().name() == tag)
            .and_then(|n| n.text())
            .map(|v| v.trim().to_string())
    };

    // --- id: `id="..."` attr preferred, `<id>` child fallback, folder wins. ---
    let declared_id = attr("id").or_else(|| child_text("id")).unwrap_or_default();
    let mut id = if declared_id.is_empty() {
        warnings.push(format!(
            "missing id, using folder name '{folder_id}'",
        ));
        folder_id.to_string()
    } else {
        declared_id.clone()
    };
    if !declared_id.is_empty() && declared_id != folder_id {
        warnings.push(format!(
            "folder '{folder_id}' != declared id '{declared_id}', using folder name",
        ));
        id = folder_id.to_string();
    }
    if !valid_plugin_id(&id) {
        return Err(format!("invalid plugin id '{id}'"));
    }

    // --- name / version (required), author / updated (defaulted). ---
    let name = attr("name")
        .or_else(|| child_text("name"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("plugin '{id}': missing name"))?;
    let version = attr("version")
        .or_else(|| child_text("version"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("plugin '{id}': missing version"))?;
    let author = attr("author")
        .or_else(|| child_text("author"))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let updated = attr("updated")
        .or_else(|| child_text("updated"))
        .or_else(|| attr("last_updated"))
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    let description = child_text("description").unwrap_or_default();

    // --- source: folder canonical, attribute mismatch only warns. ---
    if let Some(declared) = attr("source") {
        if let Some(parsed) = PluginSource::from_attr(&declared) {
            if parsed != source {
                warnings.push(format!(
                    "source=\"{declared}\" disagrees with folder '{}', using folder",
                    source.dir_name()
                ));
            }
        } else if !declared.is_empty() {
            warnings.push(format!("unknown source=\"{declared}\", using folder"));
        }
    }

    // --- depends: `<depends><plugin id="..." min_version="..."/></depends>`. ---
    let mut dependencies = Vec::new();
    if let Some(depends) = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "depends")
    {
        for dep in depends
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "plugin")
        {
            let dep_id = dep
                .attribute("id")
                .map(|v| v.trim().to_string())
                .unwrap_or_default();
            if dep_id.is_empty() || !valid_plugin_id(&dep_id) {
                warnings.push(format!("skipping dependency with bad id '{dep_id}'"));
                continue;
            }
            let min_version = dep
                .attribute("min_version")
                .or_else(|| dep.attribute("min-version"))
                .or_else(|| dep.attribute("version"))
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
            dependencies.push(PluginDependency {
                id: dep_id,
                min_version,
            });
        }
    }

    // --- scripts entry + compat floor (informational only for now). ---
    let scripts_entry = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "scripts")
        .and_then(|n| n.attribute("entry").or_else(|| n.attribute("main")))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let game_min = root
        .children()
        .find(|n| n.is_element() && n.tag_name().name() == "compat")
        .and_then(|n| {
            n.attribute("game_min")
                .or_else(|| n.attribute("game-min"))
                .or_else(|| n.attribute("min"))
        })
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());

    Ok((
        PluginManifest {
            id,
            name,
            version,
            author,
            description,
            updated,
            source,
            dependencies,
            scripts_entry,
            game_min,
        },
        warnings,
    ))
}

/// Load the `id -> enabled` map from `plugins_state.xml`.
///
/// Missing/corrupt file (or entries) fall back to enabled, so failures only
/// ever enable more, never silently disable paid-for behaviour.
pub fn load_enabled_map(game_root: &Path) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string(state_file(game_root)) else {
        return map;
    };
    let Ok(doc) = roxmltree::Document::parse(&text) else {
        return map;
    };
    let root = doc.root_element();
    // Accept `<plugins>` or a bare `<plugin .../>` doc.
    let nodes: Vec<roxmltree::Node> = if root.tag_name().name() == "plugins" {
        root.children()
            .filter(|n| n.is_element() && n.tag_name().name() == "plugin")
            .collect()
    } else if root.tag_name().name() == "plugin" {
        vec![root]
    } else {
        return map;
    };
    for node in nodes {
        let Some(id) = node.attribute("id").map(|v| v.trim()) else {
            continue;
        };
        if !valid_plugin_id(id) {
            continue;
        }
        let enabled = match node
            .attribute("enabled")
            .map(|v| v.trim().to_lowercase())
            .as_deref()
        {
            Some("true" | "1" | "yes" | "on" | "enabled") => true,
            Some("false" | "0" | "no" | "off" | "disabled") => false,
            // Unknown/missing reads as enabled (fail-open).
            _ => true,
        };
        map.insert(id.to_string(), enabled);
    }
    map
}

/// Persist the full `id -> enabled` map (atomic tmp+rename, best effort).
pub fn save_enabled_map(game_root: &Path, map: &HashMap<String, bool>) -> std::io::Result<()> {
    let dir = plugins_dir(game_root);
    std::fs::create_dir_all(&dir)?;
    let mut ids: Vec<&String> = map.keys().collect();
    ids.sort();
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml.push_str("<!-- Milk Toast Taco plugin enable/disable state (global, not per-profile). -->\n");
    xml.push_str("<!-- Missing <plugin> entries default to enabled=\"true\". -->\n");
    xml.push_str("<plugins>\n");
    for id in ids {
        let enabled = map.get(id).copied().unwrap_or(true);
        xml.push_str(&format!(
            "    <plugin id=\"{}\" enabled=\"{}\" />\n",
            xml_escape(id),
            if enabled { "true" } else { "false" }
        ));
    }
    xml.push_str("</plugins>\n");
    let tmp = dir.join("plugins_state.xml.tmp");
    let dest = dir.join("plugins_state.xml");
    std::fs::write(&tmp, xml)?;
    match std::fs::rename(&tmp, &dest) {
        Ok(_) => Ok(()),
        Err(_) => {
            // Cross-device fallback: copy + remove.
            std::fs::copy(&tmp, &dest)?;
            let _ = std::fs::remove_file(&tmp);
            Ok(())
        }
    }
}

/// Flip one plugin's flag and persist. Unknown ids are added (so toggling a
/// freshly-dropped folder works before the next rescan).
pub fn set_plugin_enabled(game_root: &Path, id: &str, enabled: bool) -> std::io::Result<()> {
    let mut map = load_enabled_map(game_root);
    map.insert(id.to_string(), enabled);
    save_enabled_map(game_root, &map)
}

/// Scan `data/plugins/{official,community}/` for installed plugins.
///
/// Returns `(plugins_sorted_by_id, warnings)`. One bad `plugin.xml` (or a
/// non-UTF8 file) contributes a warning and is skipped; an absent
/// `data/plugins/` still returns empty with a hint warning.
pub fn scan_plugins(game_root: &Path) -> (Vec<PluginInfo>, Vec<String>) {
    ensure_layout(game_root);
    let mut warnings = Vec::new();
    let mut infos = Vec::new();
    let root = plugins_dir(game_root);
    if !root.is_dir() {
        warnings.push(format!("plugins dir missing: {}", root.display()));
        return (infos, warnings);
    }

    let enabled_map = load_enabled_map(game_root);
    for source in [PluginSource::Official, PluginSource::Community] {
        let src_dir = root.join(source.dir_name());
        if !src_dir.is_dir() {
            continue;
        }
        let entries = match std::fs::read_dir(&src_dir) {
            Ok(e) => e,
            Err(e) => {
                warnings.push(format!("cannot list {}: {e}", src_dir.display()));
                continue;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let folder_id = entry.file_name().to_string_lossy().to_string();
            // Skip stray non-plugin dirs (hidden, backups) quietly.
            if folder_id.starts_with('.') {
                continue;
            }
            let manifest_path = path.join("plugin.xml");
            if !manifest_path.is_file() {
                warnings.push(format!(
                    "'{folder_id}': missing plugin.xml, skipped"
                ));
                continue;
            }
            let text = match std::fs::read_to_string(&manifest_path) {
                Ok(t) => t,
                Err(e) => {
                    warnings.push(format!("'{folder_id}': cannot read plugin.xml: {e}"));
                    continue;
                }
            };
            match parse_plugin_xml(&text, &folder_id, source) {
                Ok((manifest, mut warns)) => {
                    // Declared-id mismatch already folded to the folder name.
                    let enabled = enabled_map.get(&manifest.id).copied().unwrap_or(true);
                    let scripts_dir = path.join("scripts");
                    let entry_exists = manifest.scripts_entry.as_ref().is_some_and(|e| {
                        // Entry paths are relative to the plugin folder.
                        path.join(e.replace('/', std::path::MAIN_SEPARATOR_STR))
                            .is_file()
                    });
                    let has_scripts = scripts_dir.is_dir() || entry_exists;
                    if !has_scripts {
                        warns.push("no scripts/ yet (Lua comes later)".to_string());
                    }
                    infos.push(PluginInfo {
                        manifest,
                        path: path.clone(),
                        enabled,
                        has_scripts,
                        missing_deps: Vec::new(),
                        warnings: warns,
                    });
                }
                Err(e) => {
                    warnings.push(format!("'{folder_id}': {e}, skipped"));
                }
            }
        }
    }

    // Duplicate ids across sources: first (official) wins, rest warn + drop.
    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped = Vec::new();
    infos.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    for info in infos {
        if !seen.insert(info.manifest.id.clone()) {
            warnings.push(format!(
                "'{}': duplicate id, keeping first copy",
                info.manifest.id
            ));
            continue;
        }
        deduped.push(info);
    }

    // Missing-dependency pass over installed ids.
    let installed: HashSet<String> = deduped.iter().map(|p| p.manifest.id.clone()).collect();
    for info in deduped.iter_mut() {
        info.missing_deps = info
            .manifest
            .dependencies
            .iter()
            .filter(|d| !installed.contains(&d.id))
            .map(|d| d.id.clone())
            .collect();
    }
    // Official first, then community, then id — stable browser order.
    deduped.sort_by(|a, b| {
        (a.manifest.source as u8, &a.manifest.id).cmp(&(b.manifest.source as u8, &b.manifest.id))
    });
    (deduped, warnings)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_xml(id_line: &str) -> String {
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plugin {id_line}>\n    \
             <description>Does things.</description>\n    \
             <depends><plugin id=\"simulator_physics_core\" min_version=\"2.0.0\" /></depends>\n    \
             <scripts entry=\"scripts/main.lua\" />\n    \
             <compat game_min=\"0.1.0\" />\n</plugin>\n"
        )
    }

    #[test]
    fn parses_full_manifest_with_dep() {
        let xml = manifest_xml(
            "id=\"my_plugin\" name=\"My Plugin\" version=\"1.2.3\" author=\"You\" \
             updated=\"2026-10-11\" source=\"community\"",
        );
        let (m, warns) = parse_plugin_xml(&xml, "my_plugin", PluginSource::Community)
            .expect("should parse");
        assert_eq!(m.id, "my_plugin");
        assert_eq!(m.name, "My Plugin");
        assert_eq!(m.version, "1.2.3");
        assert_eq!(m.author, "You");
        assert_eq!(m.updated, "2026-10-11");
        assert_eq!(m.source, PluginSource::Community);
        assert_eq!(m.description, "Does things.");
        assert_eq!(m.dependencies.len(), 1);
        assert_eq!(m.dependencies[0].id, "simulator_physics_core");
        assert_eq!(
            m.dependencies[0].min_version.as_deref(),
            Some("2.0.0")
        );
        assert_eq!(m.scripts_entry.as_deref(), Some("scripts/main.lua"));
        assert_eq!(m.game_min.as_deref(), Some("0.1.0"));
        assert!(warns.is_empty(), "{warns:?}");
    }

    #[test]
    fn folder_id_and_source_win_with_warnings() {
        let xml = manifest_xml(
            "id=\"other\" name=\"N\" version=\"1.0.0\" author=\"A\" source=\"official\"",
        );
        let (m, warns) = parse_plugin_xml(&xml, "real_id", PluginSource::Community)
            .expect("should parse");
        assert_eq!(m.id, "real_id");
        assert_eq!(m.source, PluginSource::Community);
        assert!(warns.iter().any(|w| w.contains("folder")));
        assert!(warns.iter().any(|w| w.contains("source")));
    }

    #[test]
    fn rejects_missing_name_and_bad_id() {
        let no_name = manifest_xml("id=\"x\" version=\"1.0.0\"");
        assert!(parse_plugin_xml(&no_name, "x", PluginSource::Official).is_err());
        let bad_id = manifest_xml("id=\"BAD ID!\" name=\"N\" version=\"1.0.0\"");
        // Folder id is also bad -> hard error (never invent a third id).
        assert!(parse_plugin_xml(&bad_id, "BAD ID!", PluginSource::Official).is_err());
    }

    #[test]
    fn enabled_map_defaults_open_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!(
            "mtt-plugin-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(dir.join("data").join("plugins"));
        // No file -> empty map (callers default each id to enabled).
        assert!(load_enabled_map(&dir).is_empty());
        let mut map = HashMap::new();
        map.insert("a".to_string(), true);
        map.insert("b".to_string(), false);
        save_enabled_map(&dir, &map).expect("save");
        let back = load_enabled_map(&dir);
        assert_eq!(back.get("a"), Some(&true));
        assert_eq!(back.get("b"), Some(&false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_skips_bad_manifests_and_flags_missing_deps() {
        let dir = std::env::temp_dir().join(format!(
            "mtt-plugin-scan-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let off = dir.join("data").join("plugins").join("official");
        let good = off.join("good_plugin");
        let bad = off.join("bad_plugin");
        let lonely = off.join("lonely_plugin");
        std::fs::create_dir_all(good.join("scripts")).unwrap();
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::create_dir_all(&lonely).unwrap();
        std::fs::write(
            good.join("plugin.xml"),
            manifest_xml("id=\"good_plugin\" name=\"Good\" version=\"1.0.0\" author=\"T\""),
        )
        .unwrap();
        std::fs::write(good.join("scripts").join("main.lua"), "-- stub").unwrap();
        std::fs::write(bad.join("plugin.xml"), "<plugin <broken").unwrap();
        std::fs::write(
            lonely.join("plugin.xml"),
            "<?xml version=\"1.0\"?><plugin id=\"lonely_plugin\" name=\"Lonely\" \
             version=\"1.0.0\" author=\"T\"><depends><plugin id=\"ghost_dep\"/>\
             </depends></plugin>",
        )
        .unwrap();
        let (plugins, warnings) = scan_plugins(&dir);
        let ids: Vec<&str> = plugins.iter().map(|p| p.manifest.id.as_str()).collect();
        assert!(ids.contains(&"good_plugin"), "{ids:?}");
        assert!(ids.contains(&"lonely_plugin"), "{ids:?}");
        assert!(!ids.contains(&"bad_plugin"), "{ids:?}");
        let lonely_info = plugins
            .iter()
            .find(|p| p.manifest.id == "lonely_plugin")
            .unwrap();
        assert_eq!(lonely_info.missing_deps, vec!["ghost_dep".to_string()]);
        assert!(warnings.iter().any(|w| w.contains("bad_plugin")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
