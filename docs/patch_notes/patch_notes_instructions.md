# Patch Notes Instructions:

Patch notes are PLAYER-FACING. They show up in the Launcher for players to
read, so write them like you're telling a friend what changed in the game,
not like a dev log. (MTT isn't released yet, so there are no "release
notes" — patch notes are the one and only changelog. The old technical
release notes live in `archive/release_notes/` for history. Never add to
them or link players to them.)

- File names are exactly `DD_MM_YYYY.md` (day first, never US order).
  Example: `05_10_2026.md`. One file per date — if a note already exists
  for today, append to it instead of making a second file.
- Always include the next patch note number in the header (`# Patch Note #N
  (DD/MM/YYYY)`). Check the newest note in the folder and count up by one.
- Structure: short welcome line, then `## New Features:`, then
  `## Bug Fixes:`, then `## Misc:`, then a sign-off line. Keep every
  section even if it just says there was nothing (see example).
- Player-facing language ONLY:
  - Say WHAT changed for the player and HOW to use it (buttons, keys).
  - NEVER mention file paths, function names, code modules, test counts,
    clippy, refactors, or anything the player can't see in-game.
  - NEVER write "v1", "v1.1", "framework", "scaffold", "backend", or
    "architecture" — players don't care.
  - Keep it cheerful and short. One line per bullet, plain words.
- Group a whole day's work into the one note for that date, even if it
  covers several features (e.g. multiplayer + controller fixes + new roads
  all went in one 05/10 note).
- Make sure if you append new items to a patch note, and you have completed more work, update the patch notes entry text. Say for example at first it was a quick hotfix, and your title said 'just a small hot fix today!', and then later you did alot more work (maybe major features), and appended it to the patch note, but did not update that intro text. it would be odd.
- Any OSE2 changes do NOT get included in patch notes, JUST the Completion log.
- if you append new items to a days patch note, do NOT change its patch note number (eg #1). This should always stay the same for a days patch note, so that it keeps them in order. if you change this number, it will mess up the patch note number order.

# Example:

```
# Patch Note #1 (25/09/2026)

This is a small update today! :D

## New Features:
- imagine this is a really cool feature i added :D

## Bug Fixes:
- Fixed the whole house exploding when you launched MTT...

## Misc:
- Started work on a new vehicle (still a work in progress!)

Thats it for todays update, See ya! :D
```
