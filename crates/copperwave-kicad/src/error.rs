//! Error types for the zero-dependency KiCad front-end.

use std::fmt;

use crate::sexpr::SexprError;

/// Errors returned while parsing a KiCad board or voxelizing it.
#[derive(Clone, Debug, PartialEq)]
pub enum KicadError {
    /// S-expression syntax error with source span.
    Syntax(SexprError),
    /// Structurally valid S-expression that is not a usable KiCad board.
    InvalidBoard(String),
    /// Invalid parser/voxelizer option.
    InvalidOptions(String),
    /// Board contains no usable geometry to voxelize.
    EmptyBoard(String),
    /// Grid construction failed (dimensions too large or invalid).
    Grid(String),
    /// Filesystem error while exporting an artifact.
    Io(String),
}

impl fmt::Display for KicadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(error) => write!(formatter, "KiCad S-expression syntax error: {error}"),
            Self::InvalidBoard(message) => write!(formatter, "invalid KiCad board: {message}"),
            Self::InvalidOptions(message) => {
                write!(formatter, "invalid voxelizer options: {message}")
            }
            Self::EmptyBoard(message) => write!(formatter, "empty KiCad board: {message}"),
            Self::Grid(message) => write!(formatter, "grid construction failed: {message}"),
            Self::Io(message) => write!(formatter, "I/O error: {message}"),
        }
    }
}

impl std::error::Error for KicadError {}

impl From<SexprError> for KicadError {
    fn from(error: SexprError) -> Self {
        Self::Syntax(error)
    }
}
