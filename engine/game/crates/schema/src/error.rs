//! What can go wrong reading the schema or making its outputs.

use std::path::PathBuf;

/// A schema that cannot be read, or fails a check, or a file an output needs that is missing or wrong.
///
/// Each says where (a file, a table in it, an item) and what is wrong, as `modapi/generate.py` said it.
#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    /// A schema file is not TOML.
    #[error("{file}: {message}")]
    Toml {
        /// The file's name (`types.toml`).
        file: String,
        /// The parser's message.
        message: String,
    },
    /// The schema (or a file it names) fails one of the checks.
    #[error("{at}: {message}")]
    Invalid {
        /// Where: a file, a table in it, an item (`types.toml [[record]] #3`, `function game.flags.get`).
        at: String,
        /// What is wrong.
        message: String,
    },
    /// A file could not be read.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// Why.
        #[source]
        source: std::io::Error,
    },
}

impl SchemaError {
    /// A failed check at `at`.
    pub(crate) fn invalid(at: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Invalid { at: at.into(), message: message.into() }
    }

    /// A file that could not be read.
    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io { path: path.into(), source }
    }
}

/// A failed check at `at`, as an `Err`.
pub(crate) fn fail<T>(at: impl Into<String>, message: impl Into<String>) -> Result<T, SchemaError> {
    Err(SchemaError::invalid(at, message))
}
