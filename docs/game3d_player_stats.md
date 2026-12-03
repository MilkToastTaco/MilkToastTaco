# Game3D Player Stats

Game3D attaches a `PlayerStats` component to each on-foot player. It currently
starts with Hunger, Thirst, Energy, Health, and Temp. The bottom-left HUD shows
each value as a bounded bar. Hunger, Thirst, Energy, and Health start at 100;
Temp. starts at 50, the midpoint of its display range.
The labels and values are white, with orange Hunger, blue Thirst, green Energy,
red Health, and a Temp. bar that blends smoothly from green at 0 to red at 100.

These values do not decrease or affect movement or other gameplay yet. The
system provides a consistent place for future gameplay systems to read and
update them without coupling those systems to the HUD.

## Extending and updating stats

Systems can access a player's `PlayerStats` component, register additional
bounded values, and update them by stable id:

```rust,ignore
stats.register("warmth", "Warmth", -10.0, 10.0, 0.0)?;
stats.adjust("hunger", -1.0)?;
stats.set_value("health", 75.0)?;
```

Registration rejects empty ids or labels, duplicate ids, invalid ranges, and
non-finite values. Updates clamp to the registered range. The HUD renders
registered stats in order, so custom values appear without HUD changes.

Stats are included in Game3D named saves. Saves created before this provider
was added keep the new-game defaults when loaded.
