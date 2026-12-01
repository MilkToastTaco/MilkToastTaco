# Game3D Notifications

Game3D systems can post short, colour-coded notices through the shared
`NotificationCenter` resource. Notices appear in a newest-first stack near the
top-right corner, fade before expiring, and are limited to five visible items;
posting a sixth drops the oldest.

```rust
use bevy::prelude::*;
use mtt_game3d::notifications::{NotificationCenter, NotificationLevel};

fn report_saved(mut notifications: ResMut<NotificationCenter>) {
    notifications.notify_with_level(NotificationLevel::Success, "Game saved");
}
```

`notify` posts an informational message using the configured default display
time. `notify_with_level` chooses `Info`, `Success`, `Warning`, or `Error`
while keeping that same default. `notify_for` accepts an explicit
`std::time::Duration` for messages that need a different lifetime; durations
shorter than 100 ms are raised to that minimum. Empty or whitespace-only
messages are ignored.

The default display time is adjustable from 1 to 15 seconds in `F3` →
**Notifications** and persists in the Game3D user settings file. Changing the
setting affects new notices; notices already on screen keep the lifetime they
were created with. The notification plugin owns rendering and expiry, leaving
calling systems independent of egui.
