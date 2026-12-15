//! The JSON API beside `/mcp` (docs/08 §4): the graph for the opencode plugin's
//! interface and its server part, as rows, not prose.
//!
//! Its reads call what the tools' reads call, so scoping and resolution are the
//! same; what differs is the bound. A tool's reply is cut to a model's token
//! budget; the API's is bounded by rows, at most a read's whole window, and pages
//! through it at one pinned commit ([`page`]). Its types are its own
//! ([`model`]): a contract converted from the rows, so that a change inside the
//! graph does not silently change what a client reads.
//!
//! It is served where `/mcp` is, and shares its guard ([`guard`]): loopback
//! hosts only, and nothing from a web page.

mod events;
pub mod guard;
pub(crate) mod machine;
// The contract's fields mirror the rows they are converted from, which are
// documented where the graph defines them; each type says what it is.
#[allow(missing_docs)]
pub mod model;
mod page;
mod reads;
mod traverse;
mod writes;

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use vybelog_graph::GraphStore;
use vybelog_graph::machine::Tier0;

use crate::GraphServer;
use crate::caller::Bindings;

/// What every handler shares with the tools.
#[derive(Clone)]
pub struct ApiState {
    pub(crate) store: GraphStore,
    pub(crate) bindings: Arc<Bindings>,
    pub(crate) server_agent: Arc<str>,
    pub(crate) pinned: page::Pinned,
    /// The tools' server, for a write recorded as the tools record one.
    pub(crate) server: GraphServer,
    /// The lock and running directories, where the server has them.
    pub(crate) tier0: Option<Arc<Tier0>>,
}

impl ApiState {
    pub(crate) fn new(
        server: GraphServer,
        store: GraphStore,
        bindings: Arc<Bindings>,
        server_agent: &str,
        tier0: Option<Arc<Tier0>>,
    ) -> Self {
        ApiState {
            store,
            bindings,
            server_agent: server_agent.into(),
            pinned: page::Pinned::default(),
            server,
            tier0,
        }
    }
}

/// The API's routes, to be nested at `/api/v1`.
pub fn router(state: ApiState) -> Router {
    Router::new()
        .route("/status", get(reads::status))
        .route("/search", get(reads::search))
        .route("/nodes", get(reads::nodes).post(writes::node))
        .route("/nodes/{id}", get(reads::node))
        .route("/nodes/{id}/history", get(reads::history))
        .route("/nodes/{id}/hops", get(traverse::hops))
        .route("/nodes/{id}/impact", get(traverse::impact))
        .route("/path", get(traverse::path))
        .route("/story/{*name}", get(traverse::story))
        .route("/edges", get(traverse::edges))
        .route("/nodes/{id}/evidence", get(reads::evidence))
        .route("/inbox", get(reads::inbox))
        .route("/claims/weak", get(reads::weak))
        .route("/claims/config/{id}", get(reads::under_config))
        .route("/claims/agent/{agent}", get(reads::by_agent))
        .route("/contradictions", get(reads::contradictions))
        .route("/tracks", get(reads::tracks))
        .route("/tracks/{*name}", get(reads::track))
        .route("/owed", get(reads::owed))
        .route("/owed/{n}", get(reads::owed_item))
        .route("/owed/{item}/{action}", post(writes::owed))
        .route("/answers", post(writes::answer_question))
        .route("/directives", post(writes::directive))
        .route("/links", post(writes::edge))
        .route("/pushes", get(reads::pushes))
        .route("/branches", get(reads::branches))
        .route("/branches/{name}/merge", post(writes::merge))
        .route("/locks/release", post(writes::release))
        .route("/locks/break", post(writes::break_lock))
        .route("/agents/{agent}/track", get(reads::agent_track))
        .route("/machine", get(machine::machine))
        .route("/resources", get(machine::resources).put(machine::write))
        .route("/resources/check", post(machine::check))
        .route("/events", get(events::events))
        .with_state(state)
}
