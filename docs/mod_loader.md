# Local Mod Discovery

The launcher's MTT Repo view currently provides a local inventory; it does not
connect to an online catalogue or download content. On Windows, local mods live
in `%APPDATA%\MilkToastTaco\mods\`.

The discovery and metadata-reading code is provided by the standalone Rust
library in `modding/`. The library is independent of the game and can be
reused by future framework components. Its current public API resolves the
user mods directory and scans it into `InstalledMod` entries with parsed
`ModManifest` data and per-entry warnings.

The launcher creates this directory when scanning or opening it. Each direct
child folder with a `moddata.xml` is listed as a folder mod. Each direct-child
`.zip` archive is inspected for a `moddata.xml` and listed as a ZIP mod. ZIP
contents are read in place and never extracted or executed by this discovery
step. A manifest is limited to 1 MiB. A ZIP with a root-level manifest is
preferred; otherwise it must contain exactly one manifest.

The Modding Toolkit can create a new mod in this same user folder. It generates
a folder and ID from the mod name, writes the supplied metadata to
`moddata.xml`, and creates starter `assets/`, `data/`, `scripts/` and
`vehicles/` folders. It refuses to replace an existing folder.

The manifest is XML. Metadata fields can be attributes on its root element or
direct child elements: `id`, `name`, `version`, `author`, `description`,
`required_mtt_version` (also `required_mtt` or `mtt_version`), `release_date`
(also `released` or `date`), and `license` (also `licence`). Missing IDs fall
back to the containing folder or ZIP filename; missing names fall back to the
ID. Invalid XML, unreadable entries, and ambiguous archives are warned about
and skipped without preventing other mods from being discovered.

The launcher stores per-mod enable state in `mods_state.xml` under the mods
directory; missing entries default to enabled. Disabled mods stay visible in
the MTT Repo but are skipped by the MML script-discovery API and Game3D vehicle
catalog. This does not yet merge mod assets or data, automatically run MML
scripts, or validate compatibility. The launcher can move a selected mod
folder or ZIP to the operating system's Recycle Bin / trash.

Game3D also reads vehicle definition packages from the `vehicles/` directory
of recognized folder mods at startup. The directory uses the same
`<vehicle>/vehicledata.xml` package layout as `data/vehicles3d/`. ZIP mods are
still inspected in place and are not unpacked for vehicle discovery. See
[Game3D vehicle definitions](vehicle_definitions_3d.md) for the package schema.

## Farming Simulator mod inventory

Farming Simulator packages have a separate inventory. Their source folders and
archives are read-only to MTT. On Windows, place ZIP archives or unpacked
folders in `%APPDATA%\MilkToastTaco\fs_mods\`. Then open the launcher's MTT Repo
and scroll to **Farming Simulator mod inventory**.
Refresh the view after adding or removing packages. The directory is created
automatically if it does not exist.

The `modding::non_native` API resolves this directory and returns a separate
inventory with warnings; it does not mix these entries with native MTT mods.
It reads `modDesc.xml`, including its title (English preferred), author, version,
description, descriptor version, and store item paths. ZIP files are read in
place. A root-level descriptor takes priority, otherwise there must be exactly
one descriptor in the ZIP. Descriptors and referenced store item XML files are
each limited to 1 MiB. Invalid packages or unreadable store items are reported
without stopping the rest of the scan.

Vehicle and script classifications are independent: an item is marked as a
vehicle when a referenced store item XML has a `vehicle` root, and as a script
when the descriptor registers a mod-local Lua source, specialization, or
vehicle type. A package can have both labels; anything else is unclassified.
If a store item cannot be inspected, vehicle detection may be incomplete.
These are content indicators, not compatibility guarantees. The scanner has
been exercised with FS22 packages; it does not determine the originating game
version or claim FS25 compatibility.

Inventory scans no longer generate `fs_moddata` files. To create a native MTT
mod folder from a source package, open **Tools > MTT Mod Converter** in the
launcher, or choose the converter from the Mod Editor startup screen. See
[FS22 mod conversion](fs22_mod_conversion.md) for what is copied, translated,
and still unsupported.
