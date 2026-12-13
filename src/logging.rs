//! Messages on standard error, whose level the environment variable `SAS_LANGUAGE_SERVER_LOG` sets.
//!
//! The levels are `error`, `warn`, `info` and `debug`. The default level is `warn`. LSP clients usually show standard
//! error in the log of the language server.

use std::fmt::Display;
use std::io::Write;
use std::sync::OnceLock;

/// The importance of a message. A message is written when its level is at most the configured level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
}

impl Level {
    /// Returns the level of a name, ignoring letter case.
    pub fn parse(name: &str) -> Option<Level> {
        match name.trim().to_ascii_lowercase().as_str() {
            "error" => Some(Level::Error),
            "warn" | "warning" => Some(Level::Warn),
            "info" => Some(Level::Info),
            "debug" | "trace" => Some(Level::Debug),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Level::Error => "ERROR",
            Level::Warn => "WARN",
            Level::Info => "INFO",
            Level::Debug => "DEBUG",
        }
    }
}

/// Returns the configured level, which is read from the environment on first use.
pub fn level() -> Level {
    static LEVEL: OnceLock<Level> = OnceLock::new();
    *LEVEL.get_or_init(|| {
        std::env::var("SAS_LANGUAGE_SERVER_LOG").ok().and_then(|name| Level::parse(&name)).unwrap_or(Level::Warn)
    })
}

/// Returns true when messages of a level are written.
pub fn enabled(level: Level) -> bool {
    level <= self::level()
}

/// Writes a message at a level.
pub fn log(level: Level, message: impl Display) {
    if enabled(level) {
        let _ = writeln!(std::io::stderr().lock(), "[sas-language-server {}] {message}", level.name());
    }
}

pub fn error(message: impl Display) {
    log(Level::Error, message);
}

pub fn warn(message: impl Display) {
    log(Level::Warn, message);
}

pub fn info(message: impl Display) {
    log(Level::Info, message);
}

pub fn debug(message: impl Display) {
    log(Level::Debug, message);
}
