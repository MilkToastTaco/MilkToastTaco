# Configuration & settings

The `C` key opens the in-game configuration menu. Everything in it is
saved automatically and reloaded the next time you launch the game.

## The menu

| Tab | What it holds |
|---|---|
| **HUD** | Speedometer / hotbar / health / control-hint toggles, speed unit (km/h or mph), HUD size (75%–150%). |
| **Vehicle Handling** | Driving model (Arcade / Advanced), the shared handling sliders (top speed, acceleration, steering, tyre grip, braking) and the Advanced-only driver assists (traction control, stability assist, ABS). |
| **Time** | When the world starts, how long a real day takes, and whether the day/night cycle runs. |
| **View** | "Hide very distant objects" and the view-distance slider (how far from the camera the world keeps drawing). |
| **Police** | Automatic dispatch, radar visibility, sweep speed, and detection range. The Police Scanner item must also be on a player's hotbar to show radar. |

At the top of the menu, save the current settings under a name, load a saved
preset, or delete the selected preset. Saving a name that already exists
updates that preset. Loading a preset applies it immediately and updates the
active settings file as well.

### Time tab

- **Start time** — the game hour the world opens at (0:00–24:00). It is
  applied when the world loads, so "always start at dawn" is a setting away.
- **Minutes per in-game day** — how many real minutes a full 24-hour cycle
  takes (1–120, default 6). Shorter days mean faster sunsets.
- **Run the day/night cycle** — turn the moving sun off for a frozen sky.
- **World time** — a live readout of the current in-world clock.
- **Jump to start time** — snap the clock to the configured start hour.
  Handy for testing night driving (headlights, the moon, shadows) without
  waiting for dusk.

The `L` lighting window can also move the clock by hand. Its own
day/night toggle is not overwritten by the Time tab unless you actually
change a Time setting, so the two never fight.

### View tab

- **Hide very distant objects** — turn the culler on or off. With it off,
  every road tile, prop and patch of terrain in the map keeps drawing.
- **View distance** — how far from the camera (in map units) the world
  keeps drawing, 800–30000. The distance follows the camera zoom, so a
  zoomed-out couch view still shows the world it is looking at. Lower is
  faster on big maps; higher shows more scenery.

Culling only skips the drawing: a hidden tree still blocks the truck, and
nothing is lost from the map file.

## The settings file

Settings live next to the game's other user data:

- Windows: `%APPDATA%\MilkToastTaco\settings.xml`
- Linux/macOS: `$XDG_CONFIG_HOME/MilkToastTaco/settings.xml` (or
  `~/.config/MilkToastTaco/settings.xml`)

Named presets are kept separately in
`configuration_presets.xml` in the same folder, so saving or deleting a
preset never changes the active settings by itself.

The file is plain XML and safe to edit by hand:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<settings version="1">
  <hud show_speedometer="true" show_hotbar="true" show_health="true"
       show_controls="true" speed_unit="kmh" scale="1.0" />
  <vehicle_handling mode="advanced" top_speed="1.0" acceleration="1.0"
       steering="1.0" grip="1.0" braking="1.0" coasting_deceleration="1.0"
       traction_control="true"
       stability_assist="true" abs="true" />
  <time start_hour="10" day_minutes="6" auto_cycle="true" />
  <view cull_distant="true" view_distance="4000" />
  <police automatic_spawning="false" />
</settings>
```

It is deliberately forgiving: a value that is missing, misspelled or out of
range falls back to its default (and the game says so in its log) instead
of throwing the whole file away. A file that is not a `<settings>`
document is ignored completely.

### Migrating from the old JSON

Earlier builds kept their settings in `settings.json` next to the same
folder. The game still reads that file once — if no `settings.xml` exists
yet, the old values are loaded, and the next change writes the new XML
file. The old JSON is left on disk untouched, so nothing is ever lost.

## Where the code lives

- `game/src/config.rs` — the menu, the settings structs, the XML writer
  and the lenient reader.
- `game/src/day_cycle.rs` — `TimeSettings` and the clock that reads it.
