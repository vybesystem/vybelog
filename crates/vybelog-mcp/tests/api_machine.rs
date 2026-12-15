//! The JSON API's tier-0 reads and the one write that edits machine policy
//! (docs/08 §5.3): the lock table read, checked by the lock crate's own parser,
//! and written whole, by rename, only after the edit is recorded as a decision;
//! the machine's holds and recorded processes; and lock events on the stream.

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use serde_json::{Value, json};
use vybelog_graph::machine::Tier0;
use vybelog_lock::LockManager;
use vybelog_mcp::GraphServer;

async fn serve(server: GraphServer, store: vybelog_graph::GraphStore) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let router = vybelog_mcp::router(store, server, StreamableHttpServerConfig::default());
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .expect("serve");
    });
    format!("http://{addr}")
}

/// A server over a private tier-0 pair under `dir`, on `store`.
async fn tier0_server(dir: &Path, store: vybelog_graph::GraphStore) -> String {
    // SAFETY: set before any thread of this test reads it; the holder is this
    // package's own binary, re-executed with `__hold`.
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(dir.join("locks")).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.join("running")),
    );
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0));
    serve(server, store).await
}

async fn get(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{base}{path}")).await.expect("GET");
    let status = r.status().as_u16();
    (
        status,
        serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
    )
}

async fn send(
    base: &str,
    method: reqwest::Method,
    path: &str,
    body: Value,
    client_header: bool,
) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .request(method, format!("{base}{path}"))
        .header("content-type", "application/json")
        .header("x-vybelog-agent", "ada-in-the-tui")
        .body(body.to_string());
    if client_header {
        req = req.header("x-vybelog-client", "tests");
    }
    let r = req.send().await.expect("send");
    let status = r.status().as_u16();
    (
        status,
        serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
    )
}

fn resource<'a>(read: &'a Value, name: &str) -> &'a Value {
    read["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == name)
        .unwrap_or_else(|| panic!("no {name} in {read}"))
}

async fn hold(base: &str, agent: &str, weight: u32, purpose: &str) -> String {
    let c = common::client(&format!("{base}/mcp/api-machine")).await;
    let (out, failed) = common::call(
        &c,
        "hold",
        json!({"action": "acquire", "name": "vm", "weight": weight, "wait_s": 5, "purpose": purpose, "agent": agent}),
    )
    .await;
    assert!(!failed && out.contains("held vm"), "{out}");
    out
}

#[tokio::test]
async fn the_resources_read_names_its_source_and_live_use() {
    let dir = tempfile::tempdir().unwrap();
    let base = tier0_server(dir.path(), common::store().await).await;

    let (status, read) = get(&base, "/api/v1/resources").await;
    assert_eq!(status, 200, "{read}");
    assert_eq!(read["source"], "built-in");
    assert_eq!(read["hash"], "none");
    assert_eq!(resource(&read, "vm")["capacity"], 8);
    assert_eq!(resource(&read, "memory")["capacity"], 48);
    assert!(
        read["cpu"]["pool"]
            .as_array()
            .is_some_and(|p| !p.is_empty()),
        "{read}"
    );
    assert!(read["cpu"]["cores"].as_array().is_some(), "{read}");
    assert_eq!(
        read["lock_dir"],
        dir.path().join("locks").display().to_string()
    );

    std::fs::write(
        dir.path().join("locks/resources.toml"),
        "[vm]\ncapacity = 3\nunit = \"guest\"\n",
    )
    .unwrap();
    hold(&base, "api-holder@1", 2, "api machine test").await;
    let (_, read) = get(&base, "/api/v1/resources").await;
    assert_eq!(read["source"], "file");
    assert_ne!(read["hash"], "none");
    // The file is the whole truth: only vm is declared.
    assert_eq!(read["resources"].as_array().unwrap().len(), 1, "{read}");
    let vm = resource(&read, "vm");
    assert_eq!(vm["capacity"], 3);
    assert_eq!(vm["held"], 2);
    assert_eq!(vm["free"], 1);
}

#[tokio::test]
async fn a_check_uses_the_lock_crates_parser_and_reports_the_effect() {
    let dir = tempfile::tempdir().unwrap();
    let base = tier0_server(dir.path(), common::store().await).await;
    std::fs::write(
        dir.path().join("locks/resources.toml"),
        "[vm]\ncapacity = 4\nunit = \"guest\"\n",
    )
    .unwrap();
    hold(&base, "api-holder@2", 3, "api check test").await;

    let (status, bad) = send(
        &base,
        reqwest::Method::POST,
        "/api/v1/resources/check",
        json!({"text": "[vm]\ncapacity = 0\n"}),
        true,
    )
    .await;
    assert_eq!(status, 422, "{bad}");
    assert!(
        bad["error"].as_str().unwrap().contains("capacity 0"),
        "{bad}"
    );

    let (status, cut) = send(
        &base,
        reqwest::Method::POST,
        "/api/v1/resources/check",
        json!({"text": "[vm]\ncapacity = 1\nunit = \"guest\"\n"}),
        true,
    )
    .await;
    assert_eq!(status, 200, "{cut}");
    let effect = cut["effect"].as_array().unwrap();
    assert!(
        effect
            .iter()
            .any(|e| e["name"] == "vm" && e["held"] == 3 && e["capacity"] == 1 && e["over"] == 2),
        "{cut}"
    );
}

#[tokio::test]
async fn a_write_replaces_the_file_whole_records_a_decision_and_refuses_a_stale_one() {
    let dir = tempfile::tempdir().unwrap();
    let store = common::store().await;
    let base = tier0_server(dir.path(), store).await;
    let file = dir.path().join("locks/resources.toml");
    let (_, read) = get(&base, "/api/v1/resources").await;
    let none = read["hash"].as_str().unwrap().to_owned();
    let text = "[vm]\ncapacity = 6\nunit = \"guest\"\n";

    // Without the client header the guard refuses it: a page could send the rest.
    let (status, _) = send(
        &base,
        reqwest::Method::PUT,
        "/api/v1/resources?project=api-machine",
        json!({"text": text, "if_match": none, "reason": "fewer guests"}),
        false,
    )
    .await;
    assert_eq!(status, 403);
    assert!(!file.exists());

    let (status, wrote) = send(
        &base,
        reqwest::Method::PUT,
        "/api/v1/resources?project=api-machine",
        json!({"text": text, "if_match": none, "reason": "fewer guests"}),
        true,
    )
    .await;
    assert_eq!(status, 200, "{wrote}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let decision = wrote["decision"].as_str().unwrap().to_owned();
    assert!(decision.starts_with("dec-"), "{wrote}");
    let (_, node) = get(&base, &format!("/api/v1/nodes/{decision}")).await;
    let label = node["node"]["label"].as_str().unwrap_or_default();
    assert!(label.contains("resources.toml"), "{node}");

    // The same edit again, from the hash it was read at: stale, and nothing is written.
    let (status, stale) = send(
        &base,
        reqwest::Method::PUT,
        "/api/v1/resources?project=api-machine",
        json!({"text": "[vm]\ncapacity = 2\n", "if_match": none, "reason": "again"}),
        true,
    )
    .await;
    assert_eq!(status, 409, "{stale}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    // A table the parser refuses is not written either.
    let fresh = wrote["hash"].as_str().unwrap();
    let (status, _) = send(
        &base,
        reqwest::Method::PUT,
        "/api/v1/resources?project=api-machine",
        json!({"text": "[vm]\ncapacity = \"lots\"\n", "if_match": fresh, "reason": "typo"}),
        true,
    )
    .await;
    assert_eq!(status, 422);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    let leftovers: Vec<_> = std::fs::read_dir(dir.path().join("locks"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("resources.toml."))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[tokio::test]
async fn a_write_with_the_graph_down_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("{}/vybelog_test_api_graph_down", common::base_url());
    let store = vybelog_graph::GraphStore::connect_creating(&url, "api tests")
        .await
        .expect("connect");
    store.migrate().await.expect("migrate");
    let base = tier0_server(dir.path(), store.clone()).await;
    sqlx::query("DROP DATABASE vybelog_test_api_graph_down")
        .execute(store.pool())
        .await
        .expect("drop the graph");
    let (status, why) = send(
        &base,
        reqwest::Method::PUT,
        "/api/v1/resources",
        json!({"text": "[vm]\ncapacity = 6\n", "if_match": "none", "reason": "graph down"}),
        true,
    )
    .await;
    assert_eq!(status, 503, "{why}");
    assert!(!dir.path().join("locks/resources.toml").exists());
}

#[tokio::test]
async fn the_machine_read_lists_holds_and_the_stream_reports_them() {
    let dir = tempfile::tempdir().unwrap();
    let base = tier0_server(dir.path(), common::store().await).await;

    // Open the stream first: lock events report what changes from now on.
    let mut res = reqwest::Client::new()
        .get(format!(
            "{base}/api/v1/events?project=api-machine&poll_ms=100"
        ))
        .send()
        .await
        .unwrap();
    hold(&base, "api-holder@3", 1, "api stream test").await;

    let (status, machine) = get(&base, "/api/v1/machine").await;
    assert_eq!(status, 200, "{machine}");
    let holds = machine["holds"].as_array().unwrap();
    assert!(
        holds
            .iter()
            .any(|h| h["name"] == "vm" && h["agent"] == "api-holder@3" && h["state"] == "held"),
        "{machine}"
    );
    // Within its minutes and with nobody waiting, it carries no flag.
    assert!(
        holds.iter().all(|h| h["flags"] == serde_json::json!([])),
        "{machine}"
    );
    assert!(
        machine["lines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l.as_str().unwrap().contains("api stream test")),
        "{machine}"
    );

    let mut text = String::new();
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    while !text.contains("event: lock") {
        match tokio::time::timeout_at(end, res.chunk()).await {
            Ok(Ok(Some(b))) => text.push_str(&String::from_utf8_lossy(&b)),
            _ => break,
        }
    }
    assert!(text.contains("event: lock"), "{text}");
    assert!(text.contains("api-holder@3"), "{text}");
}
