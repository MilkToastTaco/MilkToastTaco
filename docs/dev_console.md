# Dev Console (F1)

> **Status:** v1 — 2026-09-26
> **Location:** `game/src/console.rs` (`DevConsole`, binary-side UI module)

---

## Overview

A draggable, resizable in-game command console overlay. Press **F1**
anywhere (or the **⌨ Console** button in the session bar) to toggle it.
Type a command, hit **Enter** (or **Run ▶**), read the scrollback.

The window is a plain `egui::Window` (draggable/resizable by default):
color-coded scrollback (`>` echoes in amber, errors in red), a
stick-to-bottom scroll area (200-row cap), and an input line that grabs
keyboard focus on open and hands it straight back after each submit so
typing stays fluid. The status bar hints `F1 console · F11 fullscreen`.

## Built-in commands (v1)

| Command | Effect |
|---|---|
| `help` | lists commands |
| `echo <text>` | prints `<text>` back |
| `status` | prints the session summary (`career · profile #1 · save 2`, refreshed every frame) |
| `clear` | wipes the scrollback (terminal-style, echo included) |
| `close` / `exit` / `quit` | hides the overlay (F1 reopens) |

Anything else is an error row suggesting `help`.

## Future command-system hook

`DevConsole::set_external_handler` takes an `ExternalHandler`
(`Arc<dyn Fn(&str) -> Option<String>>`). Every submitted line goes to the
external dispatcher **first**: `Some(output)` wins, `None` falls back to
the built-ins, and a panicking handler is caught (error row, console stays
alive). When the real command registry lands, wiring is one call — no
console changes needed.

```rust
console.set_external_handler(Arc::new(|line| {
    dispatch_command(line) // Some(out) when handled, None otherwise
}));
```

## Tests

11 unit tests in `game/src/console.rs` (`cargo test -p mtt_game --bin
mtt_game`): toggle, echo/output recording, unknown-command errors, blank
input ignored, `echo`/`status`/`clear`/`close`, 200-row cap, external
precedence + fallback, panicking-handler survival.
