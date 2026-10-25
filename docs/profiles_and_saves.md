# Profiles & Saves (one profile = one save)

> **Status:** shipped — 2026-10-22
> **Where:** the Launcher (`launcher/src/main.rs`) + the save system
> (`game/src/engine/engine_save_manager.rs`)

---

## The idea

A **profile** is a save. Not "a profile that has up to ten saves" — the
profile *is* the save. One name, one folder, one file of progress.

That kills the old "which save do I want?" screen: the launcher used to
show ten slots per profile (`Slot 1 … Slot 10`), and picking one was a
decision you had to make every single time you wanted to play. Now you
pick a profile (or just use the active one) and press **Play**.

## What the player sees

- **Play (Classic)** launches the game with the active profile's save.
  No save list, no slot picker.
- The **profile button** (top right) opens *Profiles & Saves*:
  - every profile with its save name, size and creation date,
  - **▶ Play** — jump straight into that profile's save,
  - **Select** — make it the active profile,
  - **Rename** — rename the profile (and its save) in place; the progress
    stays exactly where it was,
  - **Delete** — removes the profile *and* its save (there is only one).
- Creating a profile creates its save straight away, so a brand-new
  profile is playable immediately.

## On disk

```text
saves/
  active_profile.xml          <- which profile the launcher has selected
  profile_1/
    profile.xml               <- the profile's name + creation date
    save.xml                  <- the profile's ONE save (the progress)
```

`save.xml` is the file the game writes:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!-- Milk Toast Taco save: profile #1. -->
<save name="Player1" created="1790216283" profile="1" version="1" saved_at="...">
  <systems>
    <system key="bank" type="dict"> ... </system>
  </systems>
</save>
```

The launcher only reads the header (`name`, `created`); the game owns the
`<systems>` rows. The game also keeps an `autosave.xml` next to it — that
one is the game's own doing and is never shown in the launcher.

The game receives the selected profile id when launched. Wallet balances
are restored from that profile's bank section and written back when the
game exits; different profiles keep separate player balances.

## Old saves (migration)

The previous layout kept up to ten slots per profile:

```text
saves/profile_1/game_saves/game_save_1/save.xml
```

Both the launcher and the save system migrate that automatically the first
time they touch a profile:

- the **lowest-numbered** slot that holds a save wins (slot 1 before slot 2,
  and slot 2 before slot 10 — the folder names sort alphabetically, so the
  slot *number* is used, not the name),
- the header is rewritten without the old `slot=` attribute, and the
  progress rows are kept verbatim,
- the old `game_saves/` folder is deleted, so the two layouts can never
  drift apart,
- if the profile already has a `save.xml`, that one wins and the stale
  legacy folder is simply cleaned up.

Nothing is lost, and nothing has to be done by hand.

## Rules of thumb

- A profile is deleted as a whole — the save goes with it.
- Renaming a profile renames its save; the progress never moves.
- A save with an unreadable header still shows up in the list (as
  "save unreadable") instead of vanishing.
- The `created` date is the profile's creation date and never changes.

## See also

- [save_system.md](save_system.md) — the save system's API + robustness
  contract.
- [bank_wallet.md](bank_wallet.md) — how per-player money is keyed to a
  profile (`profile_<p>:player_<n>`).
- [multiplayer.md](multiplayer.md) — couch players inside one profile.
