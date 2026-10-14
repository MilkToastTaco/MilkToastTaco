# Dev Console v1 — 2026-09-26

## New: F1 command console (`game/src/console.rs`)

- Draggable/resizable egui overlay, toggled with **F1** (works everywhere,
  even while typing in its own input line) or the new **⌨ Console** session
  bar button. Status bar now hints `F1 console · F11 fullscreen`.
- Input line with autofocus-on-open, Enter/Run-submit, focus handed straight
  back so typing stays fluid; color-coded scrollback (amber `>` echoes, red
  errors), stick-to-bottom scroll, 200-row cap.
- Built-ins: `help`, `echo`, `status` (live session summary), `clear`,
  `close`/`exit`/`quit`. Unknown input is an error row pointing at `help`.
- **Command-system hook ready:** `set_external_handler` gives an external
  dispatcher first crack at every line (`Some` wins, `None` falls back to
  built-ins, panics caught). Wiring the future registry is one call.
- 11 unit tests (14 bin tests pass with existing launch-arg tests), zero
  new clippy warnings. Docs: `docs/dev_console.md`.
