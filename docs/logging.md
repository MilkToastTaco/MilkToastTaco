# Diagnostic logs

The launcher and game append timestamped Markdown diagnostics to
`%APPDATA%\MilkToastTaco\log.md` on Windows. On other platforms, the file is
stored in the user's configuration directory under `MilkToastTaco/log.md`.

The experimental 3D game writes its own log to `logs/log.md`, relative to its
working directory. Bevy warnings, errors, and other enabled log events are
captured there along with game startup, map/world loading, terrain regeneration,
player actions, and world-editor actions. The public `mtt_game3d::logging`
module provides `note`, `warning`, `error`, `fatal`, `debug`, and custom-category
logging for game systems and future mods. Unit tests do not write into the
runtime log.

Entries include the emitting app, Rust logging target, UTC timestamp, and
severity (`Note`, `Warning`, `Error`, `Debug`, or `Fatal`). The launcher and
2D game share one file; the 3D game uses its separate local file. Rust panics
are recorded as `Fatal` before the normal panic hook runs, preserving the usual
console output. Abrupt process termination, power loss, and native aborts
cannot be recorded by a panic hook.

Both logs stay on the local machine; they are not uploaded.
