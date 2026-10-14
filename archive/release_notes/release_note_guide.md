# Release note guide (this file is hidden from the launcher)

This file exists to document the convention. The launcher (`main.py` ->
Release Notes) deliberately ignores it, so it never shows up in the list.

## Naming: date only, DD-MM-YYYY

- One file per date: `DD-MM-YYYY.md` (e.g. `21-09-2026.md`).
- We write it with dashes because `/` (as in `DD/MM/YYYY`) is illegal in
  file names on Windows and acts as a path separator everywhere else.
  The launcher displays dashes as slashes, so `21-09-2026.md` shows as
  `21/09/2026` in the menu.
- Do NOT put a description in the file name (no `ecs_v1_...`, no
  `bus_wallet_...`). The description lives inside the file as headings.
- Same date, multiple features? Append to the existing `DD-MM-YYYY.md`
  under a new `## <Feature>` section (newest first). Do not create
  `21-09-2026-2.md` unless you have a strong reason.

## Contents

- Start with `# Release notes — DD/MM/YYYY`.
- Add one `## <Feature or change>` section per item, newest first.
- Keep the usual `### Added / Changed / Verified` sub-sections.
- Titles shown in the launcher come from the first `# ...` line;
  per-section `## ...` headings are what people scan inside.

## Ordering

- The launcher parses the date from the file name and sorts newest first.
- Files without a valid `DD-MM-YYYY` date sort after dated ones
  (by name, then modification time).

## Hidden files

The launcher skips (never lists):

- this guide: any file with `guide` in the name,
- `README.md`,
- anything starting with `_` or `.`.

So you can safely keep helper docs in this folder.
