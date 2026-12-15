//! The JSON API's writes (docs/08 §4.3): each runs the code of the tool that
//! would make it, so it reads back as that tool's write would, refuses what the
//! tool refuses with the tool's own words, and is attributed to the person the
//! request names. Lock release and break act on the lock directory as the CLI
//! does. Every test has a project of its own.

mod common;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use serde_json::{Value, json};
use vybelog_graph::machine::Tier0;
use vybelog_lock::LockManager;
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

const PERSON: &str = "ada";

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

async fn base() -> String {
    let store = common::store().await;
    serve(GraphServer::new(store.clone(), "mcp-tests"), store).await
}

async fn tier0_base(dir: &Path) -> String {
    // SAFETY: set before any thread of this test reads it; the holder is this
    // package's own binary, re-executed with `__hold`.
    unsafe { std::env::set_var("VYBELOG_HOLDER_EXE", env!("CARGO_BIN_EXE_vybelog-mcp")) };
    let store = common::store().await;
    let tier0 = Tier0::with_dirs(
        LockManager::with_dir(dir.join("locks")).expect("lock dir"),
        vybelog_running::Registry::with_dir(dir.join("running")),
    );
    let server = GraphServer::new(store.clone(), "mcp-tests").with_tier0(Arc::new(tier0));
    serve(server, store).await
}

/// Who a write names: the person, nobody, or no client header at all.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Person,
    Nobody,
    NoClient,
}

async fn post(base: &str, path: &str, body: Value, who: Who) -> (u16, Value) {
    let mut req = reqwest::Client::new()
        .post(format!("{base}{path}"))
        .header("content-type", "application/json")
        .body(body.to_string());
    if who != Who::NoClient {
        req = req.header("x-vybelog-client", "tests");
    }
    if who == Who::Person {
        req = req.header("x-vybelog-agent", PERSON);
    }
    let r = req.send().await.expect("send");
    let status = r.status().as_u16();
    (
        status,
        serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
    )
}

async fn get(base: &str, path: &str) -> (u16, Value) {
    let r = reqwest::get(format!("{base}{path}")).await.expect("GET");
    let status = r.status().as_u16();
    (
        status,
        serde_json::from_slice(&r.bytes().await.unwrap()).unwrap_or(Value::Null),
    )
}

async fn ok(c: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(c, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

/// The text a tool refuses `args` with.
async fn refused(c: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(c, tool, args).await;
    assert!(failed, "{tool} accepted what it should refuse: {out}");
    out
}

fn ow(text: &str) -> String {
    text.split_whitespace()
        .find(|w| w.starts_with("OW-"))
        .expect("an OW id")
        .to_owned()
}

/// Every edge of a node's read, as `(etype, direction, other id, voided)`.
fn edges(view: &Value) -> Vec<(String, String, String, Option<String>)> {
    view["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|g| g["items"].as_array().unwrap().iter())
        .map(|i| {
            (
                i["etype"].as_str().unwrap().to_owned(),
                i["direction"].as_str().unwrap().to_owned(),
                i["other"]["id"].as_str().unwrap().to_owned(),
                i["voided"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

fn says(view: &Value, words: &str) -> bool {
    view["node"]["state"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.as_str().unwrap().contains(words))
}

#[tokio::test]
async fn an_answer_is_the_tool_write_attributed_to_the_person_with_its_refusals() {
    let base = base().await;
    let p = "api-w-answer";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    let q = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "apiw: which port?", "agent": "asker"}),
    )
    .await;
    let q = common::id_in(&q, "qst");

    let (status, out) = post(
        &base,
        &format!("/api/v1/answers?project={p}"),
        json!({"question": q, "text": "apiw: use 9200", "rationale": "it is free"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let id = out["id"].as_str().expect("an id").to_owned();
    assert!(id.starts_with("dec-"), "{out}");

    let (_, view) = get(&base, &format!("/api/v1/nodes/{id}?project={p}")).await;
    assert_eq!(view["node"]["node_type"], "Decision");
    assert!(says(&view, &format!("by {PERSON} ({p})")), "{view}");
    assert!(
        edges(&view).contains(&("answers".into(), "out".into(), q.clone(), None)),
        "{view}"
    );
    let (_, question) = get(&base, &format!("/api/v1/nodes/{q}?project={p}")).await;
    assert!(says(&question, "answered"), "{question}");

    // What the tool refuses, the API refuses, in the tool's words.
    let words = refused(
        &c,
        "remember",
        json!({"kind": "decision", "text": "apiw: no reason", "links": [{"edge": "answers", "to": q}]}),
    )
    .await;
    let (status, out) = post(
        &base,
        &format!("/api/v1/answers?project={p}"),
        json!({"question": q, "text": "apiw: no reason"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "{out}");
    assert_eq!(out["error"].as_str().unwrap(), words);

    // A write names its writer, and comes from a client that says what it is.
    let answer = json!({"question": q, "text": "apiw: unnamed", "rationale": "r"});
    let (status, _) = post(&base, "/api/v1/answers", answer.clone(), Who::Nobody).await;
    assert_eq!(status, 400);
    let (status, _) = post(&base, "/api/v1/answers", answer, Who::NoClient).await;
    assert_eq!(status, 403);
}

#[tokio::test]
async fn a_directive_and_the_owed_register_read_back_as_the_tools_write_them() {
    let base = base().await;
    let p = "api-w-owed";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "brief", "track": "apiw-track", "text": "## order\nDo it.", "rationale": "planned", "agent": "lead"}),
    )
    .await;
    let mut items = Vec::new();
    for text in ["drop the shim", "rename the flag", "split the module"] {
        let out = ok(
            &c,
            "remember",
            json!({"kind": "owed", "text": format!("apiw: {text}"), "config_values": {"areas": "apiw"}, "agent": "lead"}),
        )
        .await;
        items.push(ow(&out));
    }
    let path = |item: &str, action: &str| format!("/api/v1/owed/{item}/{action}?project={p}");

    let (status, out) = post(
        &base,
        &format!("/api/v1/directives?project={p}"),
        json!({"track": "apiw-track", "text": "apiw: pause and re-read the brief", "rationale": "the plan changed"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let (_, track) = get(&base, &format!("/api/v1/tracks/apiw-track?project={p}")).await;
    assert!(
        track["directives"]
            .to_string()
            .contains("pause and re-read"),
        "{track}"
    );

    let state = |n: String| {
        let base = base.clone();
        async move {
            let (_, item) = get(&base, &format!("/api/v1/owed/{}?project={p}", &n[3..])).await;
            item["state"].as_str().unwrap_or_default().to_owned()
        }
    };
    let (status, out) = post(
        &base,
        &path(&items[0], "take"),
        json!({"track": "apiw-track"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(state(items[0].clone()).await, "on-track");

    let (status, out) = post(
        &base,
        &path(&items[1], "done"),
        json!({"note": "removed in the refactor"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(state(items[1].clone()).await, "done");

    let (status, out) = post(
        &base,
        &path(&items[2], "close"),
        json!({"reason": ""}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "a closing says why: {out}");
    let (status, out) = post(
        &base,
        &path(&items[2], "close"),
        json!({"reason": "not needed after all"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(state(items[2].clone()).await, "closed");

    let (status, out) = post(
        &base,
        &path("OW-99", "take"),
        json!({"track": "apiw-track"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "{out}");
    let (status, out) = post(
        &base,
        &path(&items[0], "take"),
        json!({"track": "apiw-unbriefed"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "{out}");
}

#[tokio::test]
async fn nodes_and_links_are_remember_and_link_with_their_refusals() {
    let base = base().await;
    let p = "api-w-links";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    let cfg = json!({"config_name": "apiw-cfg", "config_values": {"repo": "apiw"}});
    let claim = |text: &str| {
        let mut args = cfg.clone();
        args["text"] = json!(text);
        args["agent"] = json!("finder");
        args
    };
    let old = common::id_in(
        &ok(&c, "remember", claim("apiw: the stub listens on 9100")).await,
        "clm",
    );
    let other = common::id_in(
        &ok(&c, "remember", claim("apiw: the stub listens on 9400")).await,
        "clm",
    );

    let mut body = claim("apiw: the stub listens on 9300");
    body["links"] = json!([{"edge": "supersedes", "to": old, "reason": "it moved"}]);
    let (status, out) = post(
        &base,
        &format!("/api/v1/nodes?project={p}"),
        body,
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let new = out["id"].as_str().unwrap().to_owned();
    let (_, view) = get(&base, &format!("/api/v1/nodes/{new}?project={p}")).await;
    assert!(says(&view, &format!("by {PERSON}")), "{view}");
    let (_, was) = get(&base, &format!("/api/v1/nodes/{old}?project={p}")).await;
    assert!(says(&was, "superseded"), "{was}");

    let link = json!({"edge": "contradicts", "from": new, "to": other, "reason": "they disagree"});
    let (status, out) = post(
        &base,
        &format!("/api/v1/links?project={p}"),
        link,
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let void = json!({"edge": "contradicts", "from": new, "to": other, "reason": "asserted by mistake", "void": true});
    let (status, out) = post(
        &base,
        &format!("/api/v1/links?project={p}"),
        void,
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let (_, view) = get(&base, &format!("/api/v1/nodes/{new}?project={p}")).await;
    assert!(
        edges(&view).iter().any(|(e, _, to, v)| e == "contradicts"
            && *to == other
            && v.as_deref()
                .is_some_and(|v| v.contains("asserted by mistake"))),
        "{view}"
    );

    let words = refused(
        &c,
        "link",
        json!({"edge": "supersedes", "from": new, "to": other}),
    )
    .await;
    let (status, out) = post(
        &base,
        &format!("/api/v1/links?project={p}"),
        json!({"edge": "supersedes", "from": new, "to": other}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "{out}");
    assert_eq!(out["error"].as_str().unwrap(), words);
}

#[tokio::test]
async fn a_branch_merges_as_the_branch_tool_merges_it() {
    let base = base().await;
    let p = "api-w-branch";
    let c = common::client(&format!("{base}/mcp/{p}")).await;
    let out = ok(
        &c,
        "remember",
        json!({"text": "apiw: found on a branch", "config_name": "apiw-cfg", "config_values": {"repo": "apiw"},
               "branch": "apiw-round", "agent": "finder"}),
    )
    .await;
    let id = common::id_in(&out, "clm");
    let (status, _) = get(&base, &format!("/api/v1/nodes/{id}")).await;
    assert_eq!(status, 404, "not on main before the merge");
    let (status, out) = post(
        &base,
        "/api/v1/branches/apiw-round/merge",
        json!({}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    let (status, _) = get(&base, &format!("/api/v1/nodes/{id}")).await;
    assert_eq!(status, 200, "on main after it");
    let (status, out) = post(
        &base,
        "/api/v1/branches/apiw-no-such/merge",
        json!({}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 422, "{out}");
}

#[tokio::test]
async fn release_and_break_act_on_the_lock_directory_as_the_cli_does() {
    let dir = tempfile::tempdir().unwrap();
    let base = tier0_base(dir.path()).await;
    let hold = |agent: &'static str| {
        let base = base.clone();
        async move {
            let c = common::client(&format!("{base}/mcp/api-w-locks")).await;
            let (out, failed) = common::call(
                &c,
                "hold",
                json!({"action": "acquire", "name": "vm", "weight": 1, "wait_s": 5, "purpose": "apiw", "agent": agent}),
            )
            .await;
            assert!(!failed && out.contains("held vm"), "{out}");
        }
    };
    let holders = || {
        let base = base.clone();
        async move {
            let (_, m) = get(&base, "/api/v1/machine").await;
            m["holds"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|h| h["status"] != "dead")
                .map(|h| h["holder"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };

    hold("apiw-one@1").await;
    let held = holders().await;
    assert_eq!(held.len(), 1);
    let (status, out) = post(
        &base,
        "/api/v1/locks/release",
        json!({"holder": held[0]}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(out["released"].as_array().unwrap().len(), 1, "{out}");
    assert!(holders().await.is_empty());

    let (status, out) = post(&base, "/api/v1/locks/release", json!({}), Who::Person).await;
    assert_eq!(status, 400, "say what to release: {out}");

    // Break asks first: without force it says whom it would cut off, and does not.
    hold("apiw-two@2").await;
    let (status, out) = post(
        &base,
        "/api/v1/locks/break",
        json!({"name": "vm"}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert_eq!(out["refused"], true, "{out}");
    assert!(out["lines"].to_string().contains("would cut off"), "{out}");
    assert!(out["lines"].to_string().contains("apiw-two@2"), "{out}");
    assert_eq!(holders().await.len(), 1);
    let (status, out) = post(
        &base,
        "/api/v1/locks/break",
        json!({"name": "vm", "force": true}),
        Who::Person,
    )
    .await;
    assert_eq!(status, 200, "{out}");
    assert!(out["lines"].to_string().contains("cutting off"), "{out}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(holders().await.is_empty());
}
