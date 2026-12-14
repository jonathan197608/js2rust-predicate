#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! Compiles small, side-effect-free JavaScript predicates into native Rust evaluators.
//!
//! Design constraints (public promises):
//!
//! - **Zero runtime dependencies**: no JS engine, no serde, no async-graphql;
//! - **No features**: exactly one build configuration;
//! - **No `unsafe`**: `#![forbid(unsafe_code)]`;
//! - **No side effects**: function declarations, loops, regular expressions, assignment
//!   expressions and every built-in object other than `Date` are rejected at compile time.
//!   Statement-level assignment to locals is allowed, but it can never touch
//!   `item`/`params`. `Date` keeps instant semantics only (internally an instant value, not
//!   a millisecond number: an object is always truthy and `==`/`===` follow object rules —
//!   see "Dates and arithmetic" in the README), and `Math` exposes only `floor`.
//!
//! The list of supported and unsupported syntax, plus the per-rule semantics, lives in the
//! repository README.
//!
//! Beyond runtime evaluation the crate also offers compile-time check APIs ([`chain`],
//! [`nulls`]) so that codegen (for example the typed-struct mode of js2rust) can decide how
//! a chain should be generated and whether a JS null-handling style conflicts with a typed
//! target.
//!
//! Usage: `compile(src)?` yields a [`Program`], then call [`Program::eval`] once per row.
//! Caching, JSON parsing and async integration are left to the caller.

mod ast;
/// This crate's version, used in the manifest header and by downstream logs.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod chain;
mod compile;
mod date;
mod error;
mod eval;
mod lexer;
pub mod nulls;
mod parser;
mod semantics;
mod set;
mod value;

pub use compile::{Program, compile};
pub use error::{Error, ErrorKind};
pub use value::{Data, Kind};
