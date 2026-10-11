# Plugin system v1 (launcher + `data/plugins/`)

Date: 11/10/2026. Status: framework + launcher UI. Lua execution NOT wired yet.

## Layout (`data/`-driven, never hard-coded)

```text
data/plugins/
    plugins_state.xml      # global enable/disable map (missing id = enabled)
    official/              # ships with the game, always installed (toggle only)
        <plugin_id>/plugin.xml
        <plugin_id>/scripts/main.lua   # stub only, never executed (yet)
    community/             # Plugin Browser downloads land here (empty for now)
```

Ships with two official examples: `simulator_physics_core` v2.1.0 and
`advanced_ai_director` v1.0.0 (depends on the physics core ≥ 2.0.0).

## `plugin.xml` manifest

```xml
<plugin id="my_plugin" name="My Plugin" version="1.0.0"
        author="You" updated="2026-10-11" source="community">
    <description>What it does.</description>
    <depends>
        <plugin id="simulator_physics_core" min_version="2.0.0" />
    </depends>
    <scripts entry="scripts/main.lua" />
    <compat game_min="0.1.0" />
</plugin>
```

Parsing rules (`launcher/src/plugins.rs`, roxmltree, lenient by design):

- Folder name is the canonical id; a mismatched `id="..."` warns, folder wins.
- Parent folder (`official/` vs `community/`) is the canonical source; a
  mismatched `source="..."` warns, folder wins.
- `name` + `version` required; `author` defaults to `Unknown`.
- Unknown tags/attrs ignored (forward compatible).
- One corrupt `plugin.xml` warns + skips; the scan never fails.
- Missing dependency ids are reported per plugin, never fatal.
- Duplicate ids across sources: first (official) wins, rest warn + drop.

## Enable/disable state

`data/plugins/plugins_state.xml`:

```xml
<plugins>
    <plugin id="simulator_physics_core" enabled="true" />
</plugins>
```

Missing file, corrupt file, or missing entry all default to **enabled**
(fail-open). Writes are atomic (tmp + rename). State is global, not per-profile.

## Launcher UI (`launcher/src/main.rs`)

- **Plugins view**: counts (`N installed · M enabled`), `🧩 Open Plugin
  Browser` button, `⟳ Refresh`, then one row per installed plugin with an
  enable/disable checkbox, name/version/source badge/author/description,
  missing-dependency warnings, and a `scripts/` note. Scan warnings listed
  at the bottom.
- **Plugin Browser**: big separate OS window (~920x600) via
  `show_viewport_immediate` (falls back to an embedded panel when the
  backend has no multi-viewport support). Official / Community tabs, live
  search (id/name/author/description), roomy cards with Enable/Disable,
  dependency + compat + path details, Refresh + Close, and a footer noting
  that one-click community downloads are coming soon.

## API (`launcher/src/plugins.rs`)

- `scan_plugins(game_root) -> (Vec<PluginInfo>, Vec<String>)`
- `parse_plugin_xml(text, folder_id, source) -> Result<(manifest, warns), err>`
- `load_enabled_map / save_enabled_map / set_plugin_enabled`
- `ensure_layout / plugins_dir / state_file / valid_plugin_id`
- 5 unit tests (parse, folder-wins, validation, state round-trip, scan
  with corrupt + missing-dep fixtures).

## What's next (not yet)

- One-click community downloads into `data/plugins/community/`.
- Uninstall for community plugins (official stays toggle-only).
- Lua execution from `scripts/` (stubs only today).
- Game-side plugin loading (game currently reads nothing from `data/plugins/`).
- Per-profile enable sets (state is global today).
