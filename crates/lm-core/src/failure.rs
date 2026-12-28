//! Errors that carry an exit code. Anything else that goes wrong exits with 1.

use std::fmt;

/// Wrong usage or invalid config.
pub const USAGE: u8 = 2;
/// A checking command found differences or problems.
pub const PROBLEMS: u8 = 3;
/// A confirmation is needed but there is no terminal.
pub const NEEDS_TERMINAL: u8 = 4;

#[derive(Debug)]
pub struct Failure {
    pub code: u8,
    pub message: String,
}

impl Failure {
    pub fn usage(message: impl Into<String>) -> anyhow::Error {
        Self { code: USAGE, message: message.into() }.into()
    }

    pub fn needs_terminal(message: impl Into<String>) -> anyhow::Error {
        Self { code: NEEDS_TERMINAL, message: message.into() }.into()
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

/// The exit code for an error.
pub fn code(error: &anyhow::Error) -> u8 {
    error.chain().find_map(|cause| cause.downcast_ref::<Failure>()).map_or(1, |failure| failure.code)
}
