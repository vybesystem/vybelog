//! What the server tells a writer, and where a write lands, seen by a client
//! with no Claude Code hooks.
//!
//! Two failures from real use. Agents wrote guessed clock times into node text,
//! several hours out, though the server records when each node is written. And
//! an agent of another harness, configured with the bare `/mcp` endpoint,
//! wrote into no project without being told, so the coordinator's
//! project-scoped reads missed its notes.

#![allow(deprecated)] // MCP roots: deprecated by SEP-2577, still what clients offer

mod common;

use rmcp::model::{ClientCapabilities, ClientInfo, Implementation, ListRootsResult, Root};
use rmcp::service::{RequestContext, RunningService};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::{ClientHandler, ErrorData, RoleClient, ServiceExt};
use serde_json::json;
use vybelog_mcp::GraphServer;
use vybelog_mcp::registry::Registry;

/// A scripted agent that works in one directory and says so through MCP roots.
#[derive(Clone)]
struct WorksIn(String);

impl ClientHandler for WorksIn {
    fn get_info(&self) -> ClientInfo {
        ClientInfo::new(
            ClientCapabilities::builder().enable_roots().build(),
            Implementation::new("scripted-agent", "0"),
        )
    }

    async fn list_roots(
        &self,
        _: RequestContext<RoleClient>,
    ) -> Result<ListRootsResult, ErrorData> {
        Ok(ListRootsResult::new(vec![Root::new(self.0.clone())]))
    }
}

async fn client_in(endpoint: &str, dir: &std::path::Path) -> RunningService<RoleClient, WorksIn> {
    WorksIn(format!("file://{}", dir.display()))
        .serve(StreamableHttpClientTransport::from_uri(
            endpoint.to_string(),
        ))
        .await
        .unwrap_or_else(|e| panic!("connect to {endpoint}: {e}"))
}

/// A registry in which `<tmp>/Atlas` is registered as project `atlas`, the way
/// `register-project.sh` leaves `~/.claude.json`.
fn registry() -> (tempfile::TempDir, Registry, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let atlas = dir.path().join("Atlas");
    let config = json!({
        "mcpServers": {"vybelog": {"type": "http", "url": "http://127.0.0.1:8377/mcp"}},
        "projects": {
            atlas.to_str().unwrap(): {
                "mcpServers": {"vybelog": {"type": "http", "url": "http://127.0.0.1:8377/mcp/atlas"}}
            }
        }
    });
    let path = dir.path().join("claude.json");
    std::fs::write(&path, config.to_string()).unwrap();
    (dir, Registry::new(path), atlas)
}

/// A clock time in the text earns a one-line note with the server's own time;
/// a date, a version or a duration does not.
#[tokio::test]
async fn a_clock_time_in_the_text_is_noted_with_the_server_time() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await;
    let client = common::client(&format!("{base}/mcp/atlas")).await;

    let (out, failed) = common::call(
        &client,
        "remember",
        json!({"kind": "question", "text": "behaviour test: may I hold the VM window until 01:45?"}),
    )
    .await;
    assert!(!failed, "{out}");
    let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
    let note = out
        .lines()
        .find(|l| l.contains("reads as a clock time"))
        .unwrap_or_else(|| panic!("no note: {out}"));
    assert!(note.contains("\"01:45\""), "{note}");
    assert!(note.contains(&today) && note.contains("UTC now"), "{note}");

    let (out, _) = common::call(
        &client,
        "remember",
        json!({"kind": "decision",
               "text": "behaviour test: pin v0.169.0 as decided on 2026-10-18",
               "rationale": "the suite takes 15 min on it, and 2h on the old one"}),
    )
    .await;
    assert!(!out.contains("clock time"), "{out}");
}

/// A client on `/mcp` whose root lies inside a registered project writes into
/// that project, and the project's scoped reads find it.
#[tokio::test]
async fn a_root_inside_a_registered_project_places_the_write() {
    let (_dir, registry, atlas) = registry();
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_registry(registry);
    let base = common::serve(store, server).await;

    let agent = client_in(&format!("{base}/mcp"), &atlas.join("platform")).await;
    let (out, failed) = common::call(
        &agent,
        "remember",
        json!({"kind": "question", "text": "behaviour test: placed by its root?"}),
    )
    .await;
    assert!(!failed, "{out}");
    assert!(!out.contains("NOT IN ANY PROJECT"), "{out}");
    assert!(out.contains("in project atlas"), "{out}");
    let id = common::id_in(&out, "qst");

    let believe = json!({"query": "believe", "subject": "behaviour test placed by its root"});
    let coordinator = common::client(&format!("{base}/mcp/atlas")).await;
    let (out, _) = common::call(&coordinator, "recall", believe.clone()).await;
    assert!(out.contains(&id), "atlas's scoped read missed it: {out}");
    let elsewhere = common::client(&format!("{base}/mcp/elsewhere")).await;
    let (out, _) = common::call(&elsewhere, "recall", believe).await;
    assert!(!out.contains(&id), "another project's read found it: {out}");
}

/// Without a root, the write still lands, and the first line of its result
/// says where it did not.
#[tokio::test]
async fn a_write_into_no_project_says_so_first() {
    let (_dir, registry, _) = registry();
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests").with_registry(registry);
    let base = common::serve(store, server).await;

    // One client offers no roots; the other works outside every registered
    // directory. Neither can be placed.
    let outside = tempfile::tempdir().unwrap();
    let rootless = common::client(&format!("{base}/mcp")).await;
    let unregistered = client_in(&format!("{base}/mcp"), outside.path()).await;
    for (who, out) in [
        (
            "rootless",
            common::call(
                &rootless,
                "remember",
                json!({"kind": "question", "text": "behaviour test: where did this land?"}),
            )
            .await,
        ),
        (
            "unregistered",
            common::call(
                &unregistered,
                "remember",
                json!({"kind": "question", "text": "behaviour test: and this one?"}),
            )
            .await,
        ),
    ] {
        let (out, failed) = out;
        assert!(!failed, "{who}: {out}");
        let first = out.lines().next().unwrap_or_default();
        assert!(first.starts_with("NOT IN ANY PROJECT"), "{who}: {out}");
        assert!(
            first.contains("/mcp/<project>") && first.contains("vybelog tag-project"),
            "{who}: {first}"
        );
        // Written all the same: the id resolves.
        let id = common::id_in(&out, "qst");
        let (node, _) =
            common::call(&rootless, "recall", json!({"query": "node", "node_id": id})).await;
        assert!(node.contains(&id), "{who}: {node}");
    }
}

/// The server can refuse such a write instead; one that can be placed, by its
/// endpoint or its root, is written as before.
#[tokio::test]
async fn the_server_can_refuse_a_write_into_no_project() {
    let (_dir, registry, atlas) = registry();
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests")
        .with_registry(registry)
        .refusing_unscoped_writes(true);
    let base = common::serve(store, server).await;

    let rootless = common::client(&format!("{base}/mcp")).await;
    let text = "behaviour test: refused, so never written";
    let (out, failed) = common::call(
        &rootless,
        "remember",
        json!({"kind": "question", "text": text}),
    )
    .await;
    assert!(failed, "{out}");
    assert!(out.starts_with("refused, and nothing was written"), "{out}");
    let (out, _) = common::call(
        &rootless,
        "recall",
        json!({"query": "believe", "subject": text, "all_projects": true}),
    )
    .await;
    assert!(!out.contains("qst-"), "a refused write was written: {out}");
    // A voiding records a run too, so it is refused the same way.
    let (out, failed) = common::call(
        &rootless,
        "link",
        json!({"edge": "supersedes", "from": "clm-3f2a9b1c4d5e", "to": "clm-0123456789ab",
               "reason": "wrong target", "void": true}),
    )
    .await;
    assert!(
        failed && out.starts_with("refused, and nothing was voided"),
        "{out}"
    );

    let placed = client_in(&format!("{base}/mcp"), &atlas).await;
    let (out, failed) = common::call(
        &placed,
        "remember",
        json!({"kind": "question", "text": "behaviour test: placed, so written"}),
    )
    .await;
    assert!(!failed && out.contains("in project atlas"), "{out}");
    let scoped = common::client(&format!("{base}/mcp/atlas")).await;
    let (out, failed) = common::call(
        &scoped,
        "remember",
        json!({"kind": "question", "text": "behaviour test: scoped, so written"}),
    )
    .await;
    assert!(!failed && !out.contains("NOT IN"), "{out}");
}
