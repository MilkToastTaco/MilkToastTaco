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
