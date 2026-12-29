# Game3D Save System

Game3D now keeps player progress inside its selected world instead of creating
separate named saves. Selecting **Play 3D (Experimental)** in the Launcher opens
a world picker for the active profile, where players can start or create a
world. On Windows, each world lives under
`%APPDATA%\MilkToastTaco\worlds\profile_<id>\<world_id>\`; other platforms use
their user-data directory. Terrain chunks, world metadata, placed objects,
and one `world_state.sav` containing all registered player/career state share
that folder.

Progress is automatically saved once per minute and when the game closes.
Open `F3 > World` to save immediately or choose **Return to Launcher** to
save and close Game3D. The Launcher remains open behind the game, ready to
choose another world. Saves are versioned XML using the shared
save-value codec. Writes go through a temporary file before being published.
Older standalone Game3D `.sav` files are left untouched and are not imported.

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
The multiplayer provider stores joined players' names, positions, and facing
directions in the host's world save. Joined clients do not load or write local
world saves; their temporary generated-world data is removed when they return
to the Launcher.
Placed wire points, their coloured connections, electrical-terminal attachments
and the remaining independent wire sections are saved with the current world.
Each placed Car Battery and Solar Panel saves its own terminal identity;
batteries also save their capacity and current charge. Different batteries
retain their separate charge states after loading.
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
