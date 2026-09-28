//! In-game command console (F1).
//!
//! [`DevConsole`] owns the console overlay state: visibility, the input
//! line, scrollback, and a tiny built-in command set (`help`, `clear`,
//! `echo`, `status`, `close`). It renders itself as a draggable
//! `egui::Window` via [`DevConsole::show`] — call that every frame from
//! the game `update`, plus [`DevConsole::toggle`] on F1.
//!
//! The future full command registry plugs in through
//! [`DevConsole::set_external_handler`]: the external dispatcher gets
//! first crack at every submitted line and returns `Some(output)` when it
//! handles it, `None` to fall through to the built-ins.

use std::sync::Arc;

use eframe::egui;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// External command dispatcher (where the future command system hooks in).
///
/// Return `Some(output)` when the line was handled, `None` to fall back to
/// the built-in commands below.
pub type ExternalHandler = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// One scrollback row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleLine {
    /// How the row was produced (echoed input, normal output, error).
    pub kind: ConsoleKind,
    /// Row text (input rows exclude the `>` prompt — `show` adds it).
    pub text: String,
}

/// Row kinds, color-coded in [`DevConsole::show`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleKind {
    /// Echoed command line.
    Input,
    /// Normal command output.
    Output,
    /// Error output (unknown command, bad handler, ...).
    Error,
}

/// Max scrollback rows — oldest rows drop first so memory stays bounded.
pub const MAX_LINES: usize = 200;

/// Default overlay size: width is double the height (2:1), so the window
/// opens compact instead of ballooning to fit unbounded content.
pub const DEFAULT_SIZE: [f32; 2] = [560.0, 280.0];
/// Hard ceiling so the window can never outgrow a modest monitor.
pub const MAX_SIZE: [f32; 2] = [760.0, 600.0];

// ---------------------------------------------------------------------------
// DevConsole
// ---------------------------------------------------------------------------

/// F1 command-console overlay state. Create once, keep in the app struct.
pub struct DevConsole {
    open: bool,
    input: String,
    lines: Vec<ConsoleLine>,
    external: Option<ExternalHandler>,
    /// One-line session summary shown by the `status` command
    /// (the app refreshes this; e.g. `"career · profile #1 · save 2"`).
    context: String,
    /// Set when the window opens so `show` grabs keyboard focus once.
    focus_input: bool,
}

impl Default for DevConsole {
    fn default() -> Self {
        Self::new()
    }
}

impl DevConsole {
    /// Closed console with empty scrollback and no external handler.
    pub fn new() -> Self {
        DevConsole {
            open: false,
            input: String::new(),
            lines: Vec::new(),
            external: None,
            context: String::new(),
            focus_input: false,
        }
    }

    /// Plug in the future command system (see [`ExternalHandler`]).
    /// Replaces any previous handler. Unused until that system lands.
    #[allow(dead_code)]
    pub fn set_external_handler(&mut self, handler: ExternalHandler) {
        self.external = Some(handler);
    }

    /// Refresh the session summary used by the `status` command.
    pub fn set_context(&mut self, context: String) {
        self.context = context;
    }

    /// Is the overlay visible? (Used by tests + future UI consumers.)
    #[allow(dead_code)]
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Flip visibility. Opening arms one-shot input focus.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.focus_input = true;
        }
    }

    /// Current (unsubmitted) input line — used by tests.
    #[allow(dead_code)]
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Scrollback rows, oldest first — used by tests.
    #[allow(dead_code)]
    pub fn lines(&self) -> &[ConsoleLine] {
        &self.lines
    }

    /// Empty the scrollback (the `clear` command).
    pub fn clear(&mut self) {
        self.lines.clear();
    }

    /// Submit the current input line: echoes it, dispatches (external
    /// first, built-ins on fallback), records the output, clears input.
    /// Blank lines are ignored.
    pub fn submit(&mut self) {
        let line = self.input.trim().to_string();
        if line.is_empty() {
            return;
        }
        self.input.clear();
        self.push(ConsoleKind::Input, line.clone());
        // `clear` wipes the echo too, like a real terminal.
        if line.eq_ignore_ascii_case("clear") {
            self.lines.clear();
            return;
        }
        // External dispatcher (future command system) goes first.
        if let Some(handler) = self.external.clone() {
            // Catch handler panics — a bad command must never kill the game.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handler(&line)
            }));
            match result {
                Ok(Some(output)) => {
                    self.push(ConsoleKind::Output, output);
                    return;
                }
                Ok(None) => {} // Fall through to built-ins.
                Err(_) => {
                    self.push(
                        ConsoleKind::Error,
                        "command handler crashed (fell back to built-ins)".to_string(),
                    );
                }
            }
        }
        let (kind, text) = self.run_builtin(&line);
        if kind == ConsoleKind::Output && text.is_empty() {
            return; // e.g. `close` — nothing to record.
        }
        self.push(kind, text);
    }

    /// Tiny built-in set. Returns `(kind, text)`; empty `Output` text means
    /// "handled, nothing to record" (used by `close`).
    fn run_builtin(&mut self, line: &str) -> (ConsoleKind, String) {
        let mut parts = line.split_whitespace();
        let cmd = parts.next().unwrap_or("").to_lowercase();
        let rest: String = line
            .split_once(char::is_whitespace)
            .map(|(_, after)| after)
            .unwrap_or("")
            .to_string();
        match cmd.as_str() {
            "help" => (
                ConsoleKind::Output,
                "commands: help · echo <text> · status · clear · close\n\
                 (a full command system will plug in here later)"
                    .to_string(),
            ),
            "echo" => (ConsoleKind::Output, rest),
            "status" => (
                ConsoleKind::Output,
                if self.context.is_empty() {
                    "no session info".to_string()
                } else {
                    self.context.clone()
                },
            ),
            "close" | "exit" | "quit" => {
                self.open = false;
                (ConsoleKind::Output, String::new())
            }
            _ => (
                ConsoleKind::Error,
                format!("unknown command '{cmd}' — try 'help'"),
            ),
        }
    }

    /// Append one scrollback row, enforcing the [`MAX_LINES`] cap.
    fn push(&mut self, kind: ConsoleKind, text: String) {
        self.lines.push(ConsoleLine { kind, text });
        while self.lines.len() > MAX_LINES {
            self.lines.remove(0);
        }
    }

    /// Render the overlay. No-op while closed. The window is draggable and
    /// resizable (egui `Window` defaults); Enter in the input line submits.
    pub fn show(&mut self, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        egui::Window::new("⌨ Command Console")
            .id(egui::Id::new("dev_console_window"))
            .default_size(DEFAULT_SIZE)
            .min_size([380.0, 220.0])
            .max_size(MAX_SIZE)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("dev console — F1 toggles")
                            .small()
                            .weak()
                            .italics(),
                    );
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            if ui.small_button("Clear").clicked() {
                                self.clear();
                            }
                            if ui.small_button("Close").clicked() {
                                self.open = false;
                            }
                        },
                    );
                });
                ui.separator();
                // Scrollback (sticks to the newest row on submit).
                egui::ScrollArea::vertical()
                    .id_source("dev_console_scroll")
                    .stick_to_bottom(true)
                    .max_height(220.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.lines.is_empty() {
                            ui.label(
                                egui::RichText::new("type 'help' and hit Enter")
                                    .small()
                                    .weak()
                                    .italics(),
                            );
                        }
                        for line in &self.lines {
                            match line.kind {
                                ConsoleKind::Input => {
                                    ui.label(
                                        egui::RichText::new(format!("> {}", line.text))
                                            .monospace()
                                            .color(egui::Color32::from_rgb(255, 180, 50)),
                                    );
                                }
                                ConsoleKind::Output => {
                                    ui.label(egui::RichText::new(&line.text).monospace());
                                }
                                ConsoleKind::Error => {
                                    ui.label(
                                        egui::RichText::new(&line.text)
                                            .monospace()
                                            .color(egui::Color32::from_rgb(255, 120, 120)),
                                    );
                                }
                            }
                        }
                    });
                ui.separator();
                // Input row: text field + Run button. The field takes the
                // row's leftover width (bounded!) so unbounded content can
                // never balloon the window wider than the monitor again.
                ui.horizontal(|ui| {
                    let run_w = 64.0;
                    let text_w = (ui.available_width()
                        - run_w
                        - ui.spacing().item_spacing.x)
                        .max(140.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.input)
                            .hint_text("type a command…")
                            .desired_width(text_w)
                            .id(egui::Id::new("dev_console_input")),
                    );
                    // Grab keyboard focus once right after opening.
                    if self.focus_input {
                        resp.request_focus();
                        self.focus_input = false;
                    }
                    let run_clicked = ui.button("Run ▶").clicked();
                    // NOTE: check `lost_focus`, not `has_focus` — a
                    // single-line field surrenders focus the moment Enter
                    // is pressed, so `has_focus()` is already false by the
                    // time we check. `lost_focus()` plus the Enter press
                    // means "submitted with Enter"; clicking elsewhere
                    // loses focus without Enter, so it never submits
                    // by accident.
                    let enter_submitted = resp.lost_focus()
                        && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if run_clicked || enter_submitted {
                        self.submit();
                        // Keep typing fluid: hand focus straight back.
                        ctx.memory_mut(|m| {
                            m.request_focus(egui::Id::new("dev_console_input"))
                        });
                    }
                });
            });
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod console_tests {
    use super::*;

    /// Open console with one submitted line, for assertions.
    fn console_with(line: &str) -> DevConsole {
        let mut c = DevConsole::new();
        c.toggle(); // open
        c.input = line.to_string();
        c.submit();
        c
    }

    #[test]
    fn default_size_is_two_to_one() {
        // Width double the height (MAX_SIZE caps it for small monitors).
        assert!((DEFAULT_SIZE[0] - 2.0 * DEFAULT_SIZE[1]).abs() < 1e-6);
    }

    #[test]
    fn toggle_opens_and_closes() {
        let mut c = DevConsole::new();
        assert!(!c.is_open());
        c.toggle();
        assert!(c.is_open());
        c.toggle();
        assert!(!c.is_open());
    }

    #[test]
    fn submit_echoes_input_and_records_output() {
        let c = console_with("help");
        assert_eq!(c.lines().len(), 2);
        assert_eq!(c.lines()[0].kind, ConsoleKind::Input);
        assert_eq!(c.lines()[0].text, "help");
        assert_eq!(c.lines()[1].kind, ConsoleKind::Output);
        assert!(c.lines()[1].text.contains("echo"));
        assert_eq!(c.input(), ""); // input cleared after submit
    }

    #[test]
    fn unknown_command_is_an_error_with_hint() {
        let c = console_with("frobnicate");
        assert_eq!(c.lines()[1].kind, ConsoleKind::Error);
        assert!(c.lines()[1].text.contains("help"));
    }

    #[test]
    fn blank_input_is_ignored() {
        let mut c = DevConsole::new();
        c.toggle();
        c.input = "   ".to_string();
        c.submit();
        assert!(c.lines().is_empty());
        assert_eq!(c.input(), "   "); // untouched, still editable
    }

    #[test]
    fn echo_returns_its_argument() {
        let c = console_with("echo hello tacos");
        assert_eq!(c.lines()[1].text, "hello tacos");
    }

    #[test]
    fn status_shows_context() {
        let mut c = DevConsole::new();
        c.toggle();
        c.set_context("career · profile #1 · save 2".to_string());
        c.input = "status".to_string();
        c.submit();
        assert_eq!(c.lines()[1].text, "career · profile #1 · save 2");
    }

    #[test]
    fn clear_wipes_scrollback() {
        let mut c = console_with("help");
        assert!(!c.lines().is_empty());
        c.clear();
        assert!(c.lines().is_empty());
    }

    #[test]
    fn close_command_hides_overlay() {
        let c = console_with("close");
        assert!(!c.is_open());
    }

    #[test]
    fn scrollback_is_capped() {
        let mut c = DevConsole::new();
        c.toggle();
        for i in 0..(MAX_LINES + 50) {
            c.input = format!("echo {i}");
            c.submit();
        }
        assert_eq!(c.lines().len(), MAX_LINES);
        // Newest rows survive (each submit adds input + output rows).
        assert_eq!(
            c.lines().last().unwrap().text,
            format!("{}", MAX_LINES + 49)
        );
    }

    #[test]
    fn external_handler_takes_precedence() {
        let mut c = DevConsole::new();
        c.toggle();
        c.set_external_handler(Arc::new(|line| {
            if line == "ping" {
                Some("pong".to_string())
            } else {
                None // fall back to built-ins
            }
        }));
        c.input = "ping".to_string();
        c.submit();
        assert_eq!(c.lines()[1].text, "pong");

        c.input = "help".to_string();
        c.submit();
        assert!(c.lines()[3].text.contains("echo")); // built-in fallback
    }

    #[test]
    fn panicking_external_handler_does_not_kill_console() {
        let mut c = DevConsole::new();
        c.toggle();
        c.set_external_handler(Arc::new(|_| panic!("boom")));
        c.input = "ping".to_string();
        c.submit();
        // Crash note recorded, console still usable afterwards.
        assert!(c.lines().iter().any(|l| l.kind == ConsoleKind::Error));
        c.input = "echo alive".to_string();
        c.submit();
        assert_eq!(c.lines().last().unwrap().text, "alive");
    }
}
