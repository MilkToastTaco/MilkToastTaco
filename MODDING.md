# Milk Toast Taco Modding: Current Implementation

This document describes modding features that exist in the repository now,
including prototypes and work in progress. It is not a roadmap. In particular,
being able to discover a package or edit an MML file does not mean the game
loads that package's content or runs its scripts.

## Status at a glance

| Area | Current status |
| --- | --- |
| Local MTT mod discovery | Implemented as a metadata-only inventory in the launcher. |
| Game3D vehicle packages | Built-in and recognized folder-mod definitions load at startup; spawning and asset integration are still future work. |
| MML language runtime | Implemented as a standalone, engine-independent prototype; not connected to the game. |
| Modding Toolkit (MMT) | A usable desktop editor prototype with a deliberately limited visual MML subset. |
| Plugin browser and state | Launcher-side metadata, dependency reporting, and saved enable/disable flags; plugin code is not loaded. |
| Farming Simulator packages | Separate read-only inventory plus a manual FS22-to-MTT package converter; vehicle/content definitions are not translated yet. |

## Local MTT mods

### Package layout and metadata

The current package formats are a folder or a ZIP archive. Each package needs
a `moddata.xml` manifest. The Modding Toolkit creates this starter layout:

```text
my_mod/
    moddata.xml
    assets/
    data/
    scripts/
    vehicles/
```

The launcher discovers valid manifests and manages each mod's enabled state.
Disabled mods remain listed but are ignored by MML script discovery and Game3D
vehicle discovery until enabled again. Game3D also reads vehicle definitions
from `vehicles/` in recognized, unpacked folder mods at startup; see
[Game3D vehicle definitions](docs/vehicle_definitions_3d.md). The `assets/` and
`data/` folders are created for a mod project but are not merged into the game.
ZIP mods are not unpacked for vehicle definition discovery.

The manifest can use attributes on the root element or direct child elements.
For example:

```xml
<moddata>
    <id>cozy_mod</id>
    <name>Cozy Mod</name>
    <version>1.0.0</version>
    <author>Example Author</author>
    <description>A small example mod.</description>
    <required_mtt_version>0.1.0</required_mtt_version>
    <release_date>2026-12-03</release_date>
    <license>MIT</license>
</moddata>
```

Recognized fields are `id` (also `mod_id`), `name`, `version`, `author`,
`description`, `required_mtt_version` (also `required_mtt` or `mtt_version`),
`release_date` (also `released` or `date`), and `license` (also `licence`).
Missing IDs fall back to the folder name or ZIP filename; a missing name falls
back to the ID. Missing version and author display as `Unknown`. These values
are read as metadata; the scanner does not enforce version requirements or
check compatibility.

### Discovery and launcher view

The shared `mtt_modding` library resolves the per-user data folder and scans
its `mods/` child. On Windows this is normally
`%APPDATA%\MilkToastTaco\mods\`; on other systems it uses `XDG_DATA_HOME` or
`$HOME/.local/share/MilkToastTaco/mods/`.

The launcher’s **MTT Repo** window shows a local inventory: mod name, ID,
version, author, description, source type (folder or ZIP), selected manifest
metadata, and scan warnings. The three-dot menu can enable or disable a mod,
or move it to the operating system's Recycle Bin / trash after confirmation.
Disabled mods stay visible in red. Despite the view name, this is not an
online catalogue and it does not download mods.

Discovery behavior:

- It scans direct child folders containing `moddata.xml` and direct child
  `.zip` files. ZIP extensions are case-insensitive; hidden entries are
  ignored.
- ZIP contents are inspected in place and never extracted. A root
  `moddata.xml` is preferred; otherwise a ZIP must contain exactly one
  manifest.
- Manifests are limited to 1 MiB and must be valid UTF-8 XML. Invalid,
  unreadable, or ambiguous entries are skipped with warnings while other
  mods remain visible.
- Results are sorted by mod name, then ID.
- Per-mod enabled state is stored in `mods_state.xml` beside the installed mods;
  missing entries default to enabled.

The scanner reads manifests and enabled state only. It does not merge mod data
or assets, install dependencies, or check compatibility. Disabled mods are
excluded from MML script discovery and Game3D vehicle discovery; enabled state
takes effect the next time a game starts.

## MML runtime

The `mtt_modding::mml` module provides a parser and interpreter independent of
Bevy and the game. It runs only when a caller explicitly invokes it.

### Script discovery and execution

`load_installed_mod_scripts()` uses the normal user mods folder;
`load_mod_scripts(path)` accepts an explicit folder. Both first use valid
installed mods recognized by the manifest scanner, then read `.mml` files
recursively from each mod's `scripts/` directory. ZIP scripts are read in
place without extraction. Files outside `scripts/`, unrecognized folders,
non-MML files, symlinks, invalid UTF-8 files, and scripts over 1 MiB are
ignored or skipped with warnings. Scripts are ordered deterministically by
mod ID and path.

`MmlProgram::parse` parses source without executing it.
`MmlRuntime::execute_script` runs top-level statements and registers that
script's event handlers. `dispatch_event(name, arguments)` invokes matching
handlers and returns source-located errors. `execute_installed(path)` scans
and executes recognized scripts, returning a count and any discovery or
execution errors.

The runtime does **not** start itself, and the launcher and game do not call
these APIs. Event names such as `mod.load` and `game.ready` can be declared
and dispatched, but no game lifecycle events are currently connected to them.

### Implemented language

The current parser/runtime supports:

- `let`, `set`, `const`, named `function` declarations, `return`, and
  `on event.name(parameters) { ... }` handlers.
- `if` / `else if` / `else`, `while`, `for ... in`, `break`, and `continue`.
- `nil`, booleans, finite numbers, strings, arrays, maps, member access,
  indexing, and function calls.
- Arithmetic (`+`, `-`, `*`, `/`, `%`), comparisons, equality, `and`, `or`,
  `not`, and nil coalescing (`??`).
- `print`, `log.trace`, `log.debug`, `log.info`, `log.warn`, and `log.error`.
  Output is kept as `ScriptLog` entries in the runtime; it is not routed to
  the launcher or game log.
- Conversions and inspection: `string`, `number`, `float`, `int`, `type_of`,
  `is_nil`, and `range`.
- String helpers: `string.upper`, `string.lower`, `string.trim`,
  `string.length`, `string.contains`, `string.replace`,
  `string.substring`, and `string.format`.
- Math helpers: `math.abs`, `math.round`, `math.floor`, `math.ceil`,
  `math.sqrt`, `math.min`, `math.max`, `math.clamp`, and `math.pow`.
- Collection updates using `array.push` and `map.set`; arrays and maps can
  also be read and assigned through indexes and map members.

Host/game functions are opt-in. A host must register each callable function
with `MmlRuntime::register_function`; an unregistered function call reports an
error with its mod, file, line, and column. The runtime has no ambient file,
network, or engine access. Any registered host function is responsible for
its own validation and permissions.

Execution and values are bounded. The current limits include 1 MiB per source
file, 100,000 parser tokens, and a 256-level parser nesting limit; 1 MiB per
runtime string, 100,000 interpreter steps per script or event handler, 64
nested function calls, 10,000 items per collection or `range`, 4 MiB per
runtime value tree, 20,000 value nodes, and a 256-level value nesting limit.
Runtime logs are capped at 2,048 entries with a 16 KiB message limit.

Anonymous function values, `try` / `catch`, waiting, timers, and proposed
player, vehicle, world, networking, and other game APIs are not implemented
as built-ins. The separate `modding_toolkit/templates/mml_baseline.mml` file
is explicitly a proposed reference, not a list of working runtime features.

## Modding Toolkit (MMT)

MMT is a standalone desktop application in `modding_toolkit/`. Open the
launcher’s **Tools > Mod Editor** button for the editor startup screen, or
choose **MTT Mod Converter** there to open the FS converter directly. You can
also run the editor from the repository root:

```text
cargo run -p mtt_modding_toolkit --bin mmt
```

An optional first command-line argument opens an MML file or a mod folder.
The launcher uses a built toolkit executable when available and otherwise
starts it through Cargo.

### Mod projects and files

The startup screen can open an individual `.mml` file, open a mod folder, or
create a new mod. Creating a mod asks for a name, author, and version, with
optional description, required MTT version, release date, and licence. It
generates the folder and ID from the name, escapes the values for XML, and
creates `moddata.xml` plus `assets/`, `data/`, `scripts/`, and `vehicles/`
under the user's MTT mods folder. It refuses to overwrite an existing folder.

When a mod folder is open, Project Explorer lists its files and folders and
lets the user open detected MML scripts or create a new script in `scripts/`.
New script creation adds `.mml` when needed and does not overwrite existing
files. Project browsing skips `.git` and symlinks and is bounded to 5,000
entries and 24 folder levels.

Opening a folder in MMT is a project-browsing action; it does not validate the
folder as an installed mod or activate it. Opening an individual MML file
does not require it to be inside a mod.

### Visual graph editor

The editor uses an XML node catalogue embedded at build time from
`data/mmt/mml_editor/nodes.xml`. It currently contains 60+ definitions in
these groups:

- **Events:** On Mod Load, On Mod Enable, On Mod Disable, On Mod Unload, and
  On Game Ready.
- **Flow:** Print and trace/debug/info/warning/error logging; create and set
  text, number, boolean, and object variables.
- **Collections:** empty array/map values; add text, number, or boolean to an
  array; set text or number map entries.
- **Values and Variables:** text, number, boolean, `nil`, and typed variable
  reads.
- **Math:** add, subtract, multiply, divide, remainder, negate, absolute,
  round, square root, and clamp.
- **Logic:** equal, not equal, greater than, less than, and, or, and not.
- **Strings:** join, convert to text, uppercase, lowercase, trim, length,
  contains, replace, slice, and format.

Pins are typed as execution, string, number, boolean, or object. The editor
can add and move nodes, edit node properties, connect compatible pins, and
remove nodes. It checks generated connections and source templates, prevents
invalid variable identifiers, and rejects disconnected statements or
execution cycles when generating source.

The palette can be searched and browsed by category. Right-clicking an empty
canvas opens a searchable quick-add menu. Delete removes a selected node;
Escape cancels a connection or closes quick-add; Ctrl+Z undoes and
Ctrl+Shift+Z redoes graph edits. Generated MML is shown in a preview panel.

### Import and export boundaries

Graph export supports the current catalogue: event blocks, connected
statements, and values. The MML file stores generated source, not node
positions; importing supported source lays it out again.

Import is intentionally narrower than export. It currently recognizes event
headers represented by the catalogue (including the legacy `on_start:` form)
and indented, single-string-argument `print` or `log.*` statements. Statements
must use exactly four leading spaces. Other expressions and statements,
including many forms that the runtime itself can execute, are rejected rather
than silently discarded. If import fails, the graph is left unchanged and
saving that file is blocked until a new graph or supported file is loaded.

Changing the XML node catalogue requires rebuilding MMT because the catalogue
is embedded into the executable. The visual editor is not connected to a
running game or an event source.

## Launcher plugins

Plugins are a separate launcher-side system stored under the game root's
`data/plugins/` directory:

```text
data/plugins/
    plugins_state.xml
    official/<plugin_id>/plugin.xml
    official/<plugin_id>/scripts/
    community/<plugin_id>/plugin.xml
    community/<plugin_id>/scripts/
```

The launcher scans `official/` and `community/` folders for `plugin.xml`.
The folder name is the canonical plugin ID, and the parent folder determines
whether the entry is Official or Community; mismatches in the manifest warn
and use the folder values. IDs must be lowercase ASCII letters, digits,
hyphens, or underscores, up to 64 characters. Name and version are required;
author, description, update stamp, declared dependencies, a scripts entry,
and a minimum game version can also be displayed.

The Plugins view and Plugin Browser can search and display these entries,
show missing dependency IDs and scan warnings, and save an enable/disable
flag. State is global rather than per profile; missing or unreadable state
defaults entries to enabled. Missing manifests, malformed XML, duplicate
IDs, and missing dependencies are reported without stopping the scan.
Dependency IDs are checked for presence; declared minimum versions and
compatibility versions are not enforced.

This does not load plugin code. The bundled Lua files are placeholders and are
not executed. A plugin's saved enabled flag currently affects launcher state
only; the game does not load plugins. The Community folder has no bundled
plugins, and the browser does not download them.

## Farming Simulator mod inventory

The launcher also has a separate, read-only inventory for Farming Simulator
packages. On Windows, place package folders or ZIPs in
`%APPDATA%\MilkToastTaco\fs_mods\`. This is not the MTT `mods/` folder.

The scanner reads `modDesc.xml` metadata and referenced store-item XML without
extracting archives or running scripts. It displays the title, author,
version, and whether it detected a vehicle and/or custom Lua scripts. Vehicle
detection checks referenced store-item XML for a `<vehicle>` root; script
detection checks registered Lua files in selected descriptor sections. These
are indicators, not compatibility guarantees. The current documentation
records testing with FS22 packages and makes no FS25 compatibility claim.

The inventory scan does not convert packages or create an `fs_moddata/` cache.
To prepare a mod, open **MTT Mod Converter** from the launcher, choose FS22
and select an extracted folder or ZIP. The converter copies the package into
MTT's per-user mods folder and creates a native `moddata.xml` with
`<converted_from>fs22</converted_from>`. The progress panel reports files
scanned, warnings and errors. FS25 conversion is work in progress.

This first pass converts descriptor metadata only. Farming Simulator vehicle
definitions, store items, assets and scripts are preserved but not translated
into MTT content, and Lua is never executed. A converted package can appear in
the native MTT mod inventory without its Farm Sim content working in game.

## Mod content and licensing

MTT encourages original community-made mods. Creators retain ownership of
their original work and may choose its licence, subject to the rights of any
third-party material they use. The project source and original assets have
separate restrictions: do not bundle or redistribute MTT code or assets with
a mod unless the project licence permits it. See [LICENSE.md](LICENSE.md)
before distributing content.

## Related documentation

- [Local mod discovery and Farming Simulator inventory](docs/mod_loader.md)
- [FS22 mod conversion](docs/fs22_mod_conversion.md)
- [MML parser and runtime](docs/mml_runtime.md)
- [Modding Toolkit editor prototype](docs/mmt_editor.md)
- [Launcher plugin metadata and UI](docs/plugins.md)
