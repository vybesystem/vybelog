//! What each coordination part adds behind the wire surface (docs/06 §2.5).
//!
//! Every kind, query and action `tools.rs` and `server.rs` declare for docs/06
//! dispatches to one function in one of these modules.
//!
//! Every function takes an [`Env`] (what the call resolved) and returns the
//! reply text, or the refusal text, which reaches the model as tool content.

use std::sync::Arc;

use vybelog_graph::machine::{Machine, Tier0};
use vybelog_graph::routing::Router;
use vybelog_graph::{Budget, GraphStore, Scope};

use crate::caller::{Bindings, Caller};

pub mod cites;
pub mod directive;
pub mod hold;
pub mod owed;
pub mod push;
pub mod route;
pub mod track;

/// What a call resolved, handed to the module that serves it.
pub struct Env<'a> {
    /// The store the call acts on: main, or the branch it named.
    pub store: &'a GraphStore,
    /// Who is calling, and the track they are in.
    pub caller: &'a Caller,
    /// The project scope of reads.
    pub scope: &'a Scope,
    /// The project a write is tagged with.
    pub project: Option<&'a str>,
    /// Locks and processes, for reads.
    pub machine: &'a Arc<dyn Machine>,
    /// The real tier-0 directories, where the server has them.
    pub tier0: Option<&'a Tier0>,
    /// The registered projects, where the server reads them: a project's
    /// directory is where a process of its agents is expected to run.
    pub registry: Option<&'a vybelog_graph::project::Registry>,
    /// The router, where there is one.
    pub router: Option<&'a dyn Router>,
    /// Tracks callers bound themselves to.
    pub bindings: &'a Bindings,
    /// The server's own agent name, which every caller that declared nothing
    /// shares: a caller with this name is not one agent (docs/06 §4.2).
    pub server_agent: &'a str,
    /// The reply budget.
    pub budget: Budget,
}

/// The reply of a part's function: text on success, or the text of a refusal.
pub type Reply = Result<String, String>;
