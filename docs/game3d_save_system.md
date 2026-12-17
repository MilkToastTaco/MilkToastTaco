# Game3D Save System

Game3D uses named `.sav` files, separate from the profile-based save system
used by the 2D game. Open Configuration with `F3`, choose **Save Games**, enter
a name, and choose **Save game**. Names may contain letters, numbers, spaces,
hyphens and underscores. A new name saves immediately; trying to save again
under an existing name asks you to confirm before replacing it. The
saved-games list discovers `.sav` files and provides a load button for each.

On Windows, authored-map files are stored in
`%APPDATA%\MilkToastTaco\saves3d\<name>.sav`; the expandable world uses
`%APPDATA%\MilkToastTaco\saves3d\expandable_world\<name>.sav` instead.
Old map saves are not migrated to the expandable world. Other platforms use their user
data directory under `MilkToastTaco/saves3d`. The `.sav` file is versioned XML
using the shared save-value codec. Writes go through a temporary file before
being published, and invalid or unreadable files remain visible in the list
but report an error if loaded.

## Provider registry

Systems register a stable key and a pair of callbacks with
`Game3dSaveRegistry`. The save callback reads the Bevy `World` and returns a
JSON-like `serde_json::Value`; the load callback restores that value. This
keeps file handling independent from gameplay systems and makes new saveable
systems a single registration in `SaveSystemPlugin`:

```rust,ignore
registry.register(
    "my_system",
    |world| snapshot_my_system(world),
    |world, state| restore_my_system(world, state),
)?;
```

Current providers persist the player and camera, player stats, vehicle
position and driving state, the shared calendar and clock, inventory, wallet,
companies, timestamped company transaction history, accepted job contracts
with their objective progress and payout state, and the legal-ownership
registry with its purchase receipts and unique asset-ID sequences. Job
definitions and profession objective handlers are loaded or registered at
runtime rather than saved with the player's contracts. Saves made before
calendar dates were added load at Year 1, Month 1, Day 1; older company
history entries remain available with an unknown timestamp. The time provider
restores the current hour and date, whether the day/night cycle is running,
and its day length.
Placed wire points, their coloured connections and the remaining independent
wire sections are saved with the current named game.
Loading ownership data restores records as saved; it does not infer owners
from inventory or issue new records from receipt documents.
The wallet provider uses the shared bank-wallet snapshot; company balances are
held in that wallet. Terrain and HUD toggles and the frame limit are saved
separately as user-wide preferences in `game3d_settings.xml`.

A provider that cannot snapshot its state blocks that save and shows an error.
During loading, missing providers, unknown keys, and provider-specific errors
are logged and skipped so other systems can still restore. Save files from a
different format version are attempted with a warning; the format currently
has no migration layer.
