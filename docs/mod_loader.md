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
`moddata.xml`, and creates starter `assets/`, `data/` and `scripts/` folders.
It refuses to replace an existing folder.

The manifest is XML. Metadata fields can be attributes on its root element or
direct child elements: `id`, `name`, `version`, `author`, `description`,
`required_mtt_version` (also `required_mtt` or `mtt_version`), `release_date`
(also `released` or `date`), and `license` (also `licence`). Missing IDs fall
back to the containing folder or ZIP filename; missing names fall back to the
ID. Invalid XML, unreadable entries, and ambiguous archives are warned about
and skipped without preventing other mods from being discovered.

This is discovery only. It does not yet activate mods, merge their assets or
data, run MML scripts, validate compatibility, or manage per-mod enable state.

## Farming Simulator mod discovery and conversion

Farming Simulator packages have a separate inventory. Their source folders and
archives are read-only to MTT. On Windows, place ZIP archives or unpacked
folders in `%APPDATA%\MilkToastTaco\fs_mods\`. Then open the launcher's MTT Repo
and scroll to **Farming Simulator mods**.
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

Each detected package also gets an MTT `moddata.xml` metadata conversion in the
sibling `%APPDATA%\MilkToastTaco\fs_moddata\<package-name>\` folder. For a ZIP,
the cache folder uses the archive filename without `.zip`; unpacked packages
use their folder name. The converted XML maps the source package name, title,
version, author, and description into the fields already understood by native
MTT mod discovery. It retains the source ID and Farming Simulator origin as
additional attributes so the formats remain distinguishable.

The cache keeps an exact `source_modDesc.xml` snapshot beside the converted
manifest. Every scan compares the current descriptor bytes and expected
converted XML to the cached files; if either differs or is missing, the
conversion is regenerated. This detects updates even when a replacement
descriptor has the same size or timestamp. Other future converted files for a
package can live in that same cache folder. Invalid XML and file errors produce
warnings; they do not stop other packages being scanned.

This only converts package metadata. Farming Simulator content is not imported,
activated, or playable yet. Scripts are never executed, and archives are never
extracted during discovery or conversion.
