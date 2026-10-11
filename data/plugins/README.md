# MTT Plugins

`data/plugins/` is the only plugin source. Layout:

```text
data/plugins/
    plugins_state.xml      # global enable/disable state (missing id = enabled)
    official/              # ships with the game, always installed (toggle only)
        <plugin_id>/plugin.xml
        <plugin_id>/scripts/main.lua   # Lua NOT executed yet (stub files only)
    community/             # downloaded via the Plugin Browser (empty for now)
        <plugin_id>/plugin.xml
        <plugin_id>/scripts/...
```

A plugin is a folder with a `plugin.xml` manifest:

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

Rules (see `docs/plugins.md` + `launcher/src/plugins.rs`):

- Folder name should match `plugin id`. Mismatches warn and use the folder name.
- `source` is canonical from the parent folder (`official/` vs `community/`); a
  mismatched `source="..."` attribute warns, folder wins.
- Corrupt `plugin.xml` files are skipped with a warning, never fatal.
- Missing dependency ids are reported in the launcher UI, never fatal.
- `scripts/` is reserved for future Lua; presence is shown in the UI only.
