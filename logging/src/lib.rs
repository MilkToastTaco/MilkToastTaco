//! Shared timestamped Markdown diagnostics for the launcher and game.

use chrono::Utc;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::{prelude::*, Layer};

static FILE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Clone, Debug)]
pub struct MarkdownLogLayer {
    app: &'static str,
    path: Option<PathBuf>,
}

impl MarkdownLogLayer {
    pub fn new(app: &'static str) -> Self {
        Self { app, path: None }
    }

    /// Creates a log layer that appends to a caller-selected Markdown file.
    pub fn at_path(app: &'static str, path: impl Into<PathBuf>) -> Self {
        Self {
            app,
            path: Some(path.into()),
        }
    }
}

impl<S> Layer<S> for MarkdownLogLayer
where
    S: Subscriber,
{
    fn on_event(&self, event: &Event<'_>, _context: Context<'_, S>) {
        let mut fields = EventFields::default();
        event.record(&mut fields);
        let message = fields.message.unwrap_or_else(|| {
            if fields.other.is_empty() {
                "(no message)".to_string()
            } else {
                fields.other.join(", ")
            }
        });
        let level = *event.metadata().level();
        let category = match level {
            tracing::Level::ERROR => "Error",
            tracing::Level::WARN => "Warning",
            tracing::Level::INFO => "Note",
            tracing::Level::DEBUG | tracing::Level::TRACE => "Debug",
        };
        let result = match &self.path {
            Some(path) => record_to_path(
                path,
                self.app,
                category,
                event.metadata().target(),
                &message,
            ),
            None => record(self.app, category, event.metadata().target(), &message),
        };
        if let Err(error) = result {
            eprintln!("Milk Toast Taco could not write log.md: {error}");
        }
    }
}

#[derive(Default)]
struct EventFields {
    message: Option<String>,
    other: Vec<String>,
}

impl EventFields {
    fn push(&mut self, field: &Field, value: String) {
        if field.name() == "message" {
            self.message = Some(value);
        } else {
            self.other.push(format!("{}={value}", field.name()));
        }
    }
}

impl Visit for EventFields {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let value = format!("{value:?}");
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(&value)
            .to_string();
        self.push(field, value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.push(field, value.to_string());
    }
}

/// Installs a Markdown event layer on a standalone tracing subscriber.
/// Bevy apps should instead add [`MarkdownLogLayer`] through `LogPlugin`.
pub fn init_tracing(app: &'static str) -> Result<(), String> {
    install_panic_hook(app);
    tracing_log::LogTracer::init().map_err(|error| error.to_string())?;
    tracing_subscriber::registry()
        .with(MarkdownLogLayer::new(app))
        .try_init()
        .map_err(|error| error.to_string())
}

/// Records panics as Fatal entries and preserves the platform's normal hook.
pub fn install_panic_hook(app: &'static str) {
    install_panic_hook_inner(app, None);
}

/// Installs a panic hook that writes Fatal entries to a caller-selected log.
pub fn install_panic_hook_at(app: &'static str, path: impl Into<PathBuf>) {
    install_panic_hook_inner(app, Some(path.into()));
}

fn install_panic_hook_inner(app: &'static str, path: Option<PathBuf>) {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let payload = panic
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| panic.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        let location = panic
            .location()
            .map(|location| format!(" at {}:{}", location.file(), location.line()))
            .unwrap_or_default();
        let result = match &path {
            Some(path) => {
                record_to_path(path, app, "Fatal", "panic", &format!("{payload}{location}"))
            }
            None => record(app, "Fatal", "panic", &format!("{payload}{location}")),
        };
        if let Err(error) = result {
            eprintln!("Milk Toast Taco could not write panic to log.md: {error}");
        }
        previous_hook(panic);
    }));
}

fn log_path() -> io::Result<std::path::PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE").map(|home| {
                std::path::PathBuf::from(home)
                    .join("AppData")
                    .join("Roaming")
            })
        });
    #[cfg(not(windows))]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        });

    root.map(|root| root.join("MilkToastTaco").join("log.md"))
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "user config directory is unset"))
}

fn append_entry(app: &str, category: &str, target: &str, message: &str) -> io::Result<()> {
    append_entry_at(&log_path()?, app, category, target, message)
}

pub fn record(app: &str, category: &str, target: &str, message: &str) -> io::Result<()> {
    append_entry(app, category, target, message)
}

/// Appends a timestamped entry to a caller-selected Markdown log file.
pub fn record_to_path(
    path: impl AsRef<Path>,
    app: &str,
    category: &str,
    target: &str,
    message: &str,
) -> io::Result<()> {
    append_entry_at(path.as_ref(), app, category, target, message)
}

fn append_entry_at(
    path: &Path,
    app: &str,
    category: &str,
    target: &str,
    message: &str,
) -> io::Result<()> {
    let _guard = FILE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let directory = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "log path has no parent"))?;
    fs::create_dir_all(directory)?;
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    if file.metadata()?.len() == 0 {
        writeln!(
            file,
            "# Milk Toast Taco Log\n\nEntries are appended by Milk Toast Taco apps. Timestamps are UTC.\n"
        )?;
    }
    let message = message.replace('\r', "").replace('\n', "<br>");
    writeln!(
        file,
        "### {} UTC\n- **[{category}]** `{app} · {target}` — {message}\n",
        Utc::now().format("%Y-%m-%d %H:%M:%S%.3f")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_entries_are_timestamped_categorized_and_appended() {
        let path = std::env::temp_dir().join(format!(
            "mtt-log-test-{}.md",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        append_entry_at(&path, "Game", "Warning", "medical", "ambulance stuck").unwrap();
        append_entry_at(&path, "Launcher", "Note", "startup", "launcher ready").unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.starts_with("# Milk Toast Taco Log"));
        assert!(contents.contains("**[Warning]** `Game · medical` — ambulance stuck"));
        assert!(contents.contains("**[Note]** `Launcher · startup` — launcher ready"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn log_messages_cannot_break_the_markdown_entry_format() {
        let path = std::env::temp_dir().join(format!(
            "mtt-log-lines-test-{}.md",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        append_entry_at(&path, "Game", "Error", "test", "first line\nsecond line").unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("first line<br>second line"));
        let _ = fs::remove_file(path);
    }

    #[test]
    fn caller_selected_path_receives_fatal_entries() {
        let path = std::env::temp_dir().join(format!(
            "mtt-log-path-test-{}.md",
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        record_to_path(&path, "Game3D", "Fatal", "startup", "renderer failed").unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("**[Fatal]** `Game3D · startup` — renderer failed"));
        let _ = fs::remove_file(path);
    }
}
