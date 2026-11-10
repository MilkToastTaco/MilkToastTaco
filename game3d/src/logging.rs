//! Central Markdown logging API for game3d systems and compatible mods.

use std::io;
use std::path::PathBuf;

/// Default game3d log location, relative to the process working directory.
pub const LOG_PATH: &str = "logs/log.md";

/// Severity categories written to the Markdown log.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category {
    Note,
    Warning,
    Error,
    Fatal,
    Debug,
}

impl Category {
    #[cfg(not(test))]
    fn label(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Warning => "Warning",
            Self::Error => "Error",
            Self::Fatal => "Fatal",
            Self::Debug => "Debug",
        }
    }
}

/// Returns the active log path for wiring Bevy's log and panic hooks.
pub fn path() -> PathBuf {
    PathBuf::from(LOG_PATH)
}

/// Appends a categorized entry. Logging failures remain visible on stderr.
#[cfg(not(test))]
pub fn log(category: Category, source: &str, message: &str) {
    if let Err(error) =
        mtt_logging::record_to_path(path(), "Game3D", category.label(), source, message)
    {
        eprintln!("Game3D could not write {}: {}", LOG_PATH, error);
    }
}

// Unit tests should not append test-run diagnostics to a player's runtime log.
#[cfg(test)]
pub fn log(_category: Category, _source: &str, _message: &str) {}

/// Records an ordinary gameplay or lifecycle note.
pub fn note(source: &str, message: &str) {
    log(Category::Note, source, message);
}

/// Records a recoverable problem or fallback.
pub fn warning(source: &str, message: &str) {
    log(Category::Warning, source, message);
}

/// Records an operation failure.
pub fn error(source: &str, message: &str) {
    log(Category::Error, source, message);
}

/// Records a fatal condition. This marks severity but does not itself exit.
pub fn fatal(source: &str, message: &str) {
    log(Category::Fatal, source, message);
}

/// Records diagnostic detail that is not normally a player-facing issue.
pub fn debug(source: &str, message: &str) {
    log(Category::Debug, source, message);
}

/// Appends a caller-defined category for mod or plugin-specific events.
#[cfg(not(test))]
pub fn custom(category: &str, source: &str, message: &str) -> io::Result<()> {
    mtt_logging::record_to_path(path(), "Game3D", category, source, message)
}

#[cfg(test)]
pub fn custom(_category: &str, _source: &str, _message: &str) -> io::Result<()> {
    Ok(())
}
