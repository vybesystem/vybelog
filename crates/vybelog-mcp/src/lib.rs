//! MCP server over the Dolt graph memory.
//!
//! Messaging between agents is the harness's (Claude Code ships it natively), so
//! this server exposes the graph, and the machine state beside it. The core of
//! the tool surface is three verbs:
//!
//! | tool | purpose |
//! |---|---|
//! | `remember` | write a Claim, Caveat, Decision or Question, with its configuration |
//! | `recall`   | run one of the reads, selected by a `query` enum |
//! | `link`     | assert an edge between two nodes, with the reason |
//!
//! ## The two constraints that shaped everything here
//!
//! **Tool count is a context budget, not a feature list.** Every tool's name,
//! description and JSON schema sits in the context of every session that loads
//! it, on every request: 75 tools is plausibly 10–20k tokens of standing
//! overhead per agent, permanently. [`tools::Query`] makes the reads one
//! parameter rather than many tools. The health check is
//! an HTTP route rather than a tool for the same reason — see [`health`].
//!
//! **Bounded output, from every tool.** Every read returns at most N tokens, and
//! beyond the cap a summary plus node ids to drill into, because a model cannot
//! read a reply and discard it: a memory that blows the context it was meant to
//! save is worse than no memory. Every reply passes through a
//! [`vybelog_graph::Budget`], and every truncated reply says so; see [`render`].
//!
//! ## Transport
//!
//! Streamable HTTP on loopback, never stdio, and that is architectural: a stdio
//! MCP server is spawned *per client*, so it cannot be a shared long-lived
//! process and cannot autostart; every session points at one server on
//! loopback. Two agents sharing one memory is the entire point, so a
//! per-client process would not merely be inconvenient, it would be a different
//! product.

#![deny(missing_docs)]

pub mod api;
pub mod caller;
pub mod clock;
pub mod health;
pub mod mcp;
pub mod registry;
pub mod render;
pub mod server;
pub mod tools;

pub use server::GraphServer;

use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use vybelog_graph::GraphStore;

/// The whole HTTP surface: `/health`, the MCP endpoint at `/mcp` and
/// `/mcp/<project>`, serving clones of `server`, and the JSON API at `/api/v1`
/// (docs/08 §4), all behind one guard ([`api::guard`]).
///
/// A function rather than a block in `main` so that the tests drive exactly
/// what the binary serves, over HTTP, with a real client.
pub fn router(
    store: GraphStore,
    server: GraphServer,
    config: StreamableHttpServerConfig,
) -> axum::Router {
    let api = api::router(server.api_state());
    // The guard's hosts are rmcp's, which `--allow-remote` empties.
    let hosts = api::guard::Hosts(std::sync::Arc::new(config.allowed_hosts.clone()));
    // The closure runs once per session for a legacy client and once per
    // request for a current one, so the handler must be cheap to build:
    // `GraphStore` is a pooled handle and clones without reconnecting.
    //
    // Mounted at `/mcp`, the service also answers `/mcp/<project>`. The handler
    // reads the project back out of each request's path.
    let mcp = StreamableHttpService::new(
        move || Ok(server.clone()),
        LocalSessionManager::default().into(),
        config,
    );
    axum::Router::new()
        .route("/health", axum::routing::get(health::health))
        .with_state(store)
        .nest("/api/v1", api)
        .nest_service("/mcp", mcp)
        .layer(axum::middleware::from_fn_with_state(
            hosts,
            api::guard::loopback_only,
        ))
}
