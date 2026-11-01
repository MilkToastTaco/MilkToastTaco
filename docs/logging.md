# Diagnostic log

The launcher and game append timestamped Markdown diagnostics to
`%APPDATA%\MilkToastTaco\log.md` on Windows. On other platforms, the file is
stored in the user's configuration directory under `MilkToastTaco/log.md`.

Entries include the emitting app, Rust logging target, UTC timestamp, and
severity (`Note`, `Warning`, `Error`, `Debug`, or `Fatal`). The launcher and
game share the same file. Rust panics are recorded as `Fatal` before the
normal panic hook runs, preserving the usual console output. Abrupt process
termination, power loss, and native aborts cannot be recorded by a panic hook.

The log stays on the local machine; it is not uploaded.
