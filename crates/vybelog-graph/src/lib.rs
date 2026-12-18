//! Dolt-backed graph memory.
//!
//! The graph records **what happened**, append-only, and never holds live
//! state. It owns *history*, while git, the filesystem, the device and the
//! locks own *truth*.
//!
//! ## What this crate guarantees
//!
//! * The endpoint constraints of the model and docs/07 are enforced by the database,
//!   from DDL generated out of [`vybelog_core::RULES`] — see [`schema`].
//! * `under-config` is mandatory on every `Claim` and `Experiment`, enforced as
//!   a `NOT NULL` foreign key rather than an edge that could be forgotten.
//! * Lifecycle status is **computed from edges**, never stored-and-stale.
//! * Reads are bounded: every query takes a [`Budget`] and returns a summary
//!   plus ids once it is spent, because "an LLM cannot read and discard".

#![deny(missing_docs)]

pub mod budget;
#[cfg(feature = "cli")]
pub mod cli;
pub mod commits;
pub mod error;
pub mod graph;
pub mod hook;
pub mod machine;
mod memo;
pub mod project;
pub mod queries;
pub mod schema;
pub mod store;
pub mod watch;

pub use budget::Budget;
pub use error::{GraphError, Result};
pub use graph::{git, owed, pushes, resume, routing, tracks, traverse};
pub use queries::Scope;
pub use store::GraphStore;
pub use watch::{Cursor, WatchFilter};
