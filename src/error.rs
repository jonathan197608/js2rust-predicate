//! Error types.

use std::fmt;

/// Error category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// A lexical or syntax error.
    Syntax,
    /// Syntax or value outside the contract (regular expressions, loops, functions,
    /// built-in objects other than `Date`, lone surrogates that cannot be expressed as
    /// `str`, and so on).
    Unsupported,
    /// Type mismatch, for example calling array-only methods on something else.
    Type,
    /// Runtime exception: replicates JS throwing semantics; the caller decides whether to
    /// fail open or fail closed.
    Runtime,
    /// Exceeds the node-count or nesting-depth limit.
    Limit,
}

/// The error type shared by compilation and evaluation.
#[derive(Clone, Debug)]
pub struct Error {
    kind: ErrorKind,
    offset: Option<usize>,
    message: String,
}

impl Error {
    /// Builds an error with no source position.
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            offset: None,
            message: message.into(),
        }
    }

    /// Attaches a byte offset into the source.
    #[must_use]
    pub fn with_offset(mut self, offset: usize) -> Self {
        self.offset = Some(offset);
        self
    }

    /// Shifts the offset by `base`; template-interpolation sub-sources use it to map
    /// positions back to the original source.
    pub(crate) fn shift(self, base: usize) -> Self {
        match self.offset {
            Some(o) => Self {
                offset: Some(o.saturating_add(base)),
                ..self
            },
            None => self,
        }
    }

    /// The error category.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Byte offset into the source, when known.
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.offset {
            Some(off) => write!(f, "{:?} @{}: {}", self.kind, off, self.message),
            None => write!(f, "{:?}: {}", self.kind, self.message),
        }
    }
}

impl std::error::Error for Error {}
