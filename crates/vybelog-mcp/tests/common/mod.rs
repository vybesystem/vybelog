//! Shared harness: the real router, served on an ephemeral loopback port over
//! a private database, and driven by a real MCP client that has no Claude Code
//! hooks — which is what an agent of another harness is.
#![allow(dead_code)] // each integration-test binary uses a different subset

use rmcp::model::{CallToolRequestParams, CallToolResult};
use rmcp::service::RunningService;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use rmcp::{RoleClient, ServiceExt};
use serde_json::Value;
use sqlx::mysql::MySqlPool;
use tokio::sync::OnceCell;
use vybelog_graph::GraphStore;
use vybelog_mcp::GraphServer;

/// Base URL of the test Dolt server, without a database.
pub fn base_url() -> String {
    std::env::var("VYBELOG_TEST_MYSQL_URL").unwrap_or_else(|_| {
        // 3399 is the live graph on this machine. These tests DROP and
        // recreate databases, so there is no fallback: name a private Dolt.
        panic!(
            "VYBELOG_TEST_MYSQL_URL is not set. These tests drop and recreate databases, so \
             they never default to the live graph on 127.0.0.1:3399. Start a private Dolt, e.g.
  \
             VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500 \
             ./scripts/dolt-bootstrap.sh start
  \
             export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500"
        )
    })
}

/// One database per test binary, dropped and recreated on entry, as in the
/// graph crate's tests.
pub fn test_db() -> String {
    format!("vybelog_test_mcp_{}", env!("CARGO_CRATE_NAME"))
}

static MIGRATED: OnceCell<()> = OnceCell::const_new();

/// A migrated store over this binary's database.
pub async fn store() -> GraphStore {
    MIGRATED
        .get_or_init(|| async {
            let admin = MySqlPool::connect(&base_url()).await.unwrap_or_else(|e| {
                panic!("cannot reach dolt: {e}. Start one with ./scripts/dolt-bootstrap.sh start")
            });
            let db = test_db();
            sqlx::raw_sql(&format!("DROP DATABASE IF EXISTS `{db}`"))
                .execute(&admin)
                .await
                .expect("drop stale test database");
            sqlx::raw_sql(&format!("CREATE DATABASE `{db}`"))
                .execute(&admin)
                .await
                .expect("create test database");
            let s = GraphStore::connect(&format!("{}/{db}", base_url()), "vybelog-mcp tests")
                .await
                .expect("connect");
            s.migrate().await.expect("migrate");
        })
        .await;
    GraphStore::connect(
        &format!("{}/{}", base_url(), test_db()),
        "vybelog-mcp tests",
    )
    .await
    .expect("connect to test database")
}

/// Serve `server` on an ephemeral loopback port; returns `http://127.0.0.1:<port>`.
pub async fn serve(store: GraphStore, server: GraphServer) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind an ephemeral port");
    let addr = listener.local_addr().unwrap();
    let router = vybelog_mcp::router(store, server, StreamableHttpServerConfig::default());
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve");
    });
    format!("http://{addr}")
}

/// A client with no hooks and no roots, connected to `endpoint`.
pub async fn client(endpoint: &str) -> RunningService<RoleClient, ()> {
    ().serve(StreamableHttpClientTransport::from_uri(
        endpoint.to_string(),
    ))
    .await
    .unwrap_or_else(|e| panic!("connect to {endpoint}: {e}"))
}

/// Call `tool` with `arguments` and return its text and whether it failed.
pub async fn call<S: rmcp::Service<RoleClient>>(
    client: &RunningService<RoleClient, S>,
    tool: &'static str,
    arguments: Value,
) -> (String, bool) {
    let Value::Object(arguments) = arguments else {
        panic!("arguments must be an object");
    };
    let result: CallToolResult = client
        .call_tool(CallToolRequestParams::new(tool).with_arguments(arguments))
        .await
        .unwrap_or_else(|e| panic!("{tool} failed at the protocol level: {e}"));
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    (text, result.is_error == Some(true))
}

/// The first `xxx-<12 hex>` id with this prefix in `text`.
pub fn id_in(text: &str, prefix: &str) -> String {
    let at = text
        .find(&format!("{prefix}-"))
        .unwrap_or_else(|| panic!("no {prefix}- id in {text:?}"));
    text[at..at + prefix.len() + 13].to_string()
}
