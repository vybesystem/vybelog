//! docs/08 §3.2: opencode names the session on every tool call, in
//! `_meta["ai.opencode/sessionID"]`. A write that names no writer, and whose
//! request declares none, is attributed to `opencode@<session>` instead of the
//! server's own name; a read stays anonymous, as a Claude Code main session's
//! does. Every test has a project of its own.

mod common;

use rmcp::RoleClient;
use rmcp::model::{CallToolRequestParams, CallToolResult, RequestMetaObject};
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn base() -> String {
    let store = common::store().await;
    common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await
}

/// Call `tool` as opencode does: with the session in the request's `_meta`.
async fn call_in_session(
    client: &Client,
    session: &str,
    tool: &'static str,
    args: Value,
) -> String {
    let Value::Object(arguments) = args else {
        panic!("arguments must be an object");
    };
    let mut meta = RequestMetaObject::new();
    meta.insert("ai.opencode/sessionID".to_string(), json!(session));
    let mut params = CallToolRequestParams::new(tool).with_arguments(arguments);
    params.meta = Some(meta);
    let result: CallToolResult = client
        .call_tool(params)
        .await
        .unwrap_or_else(|e| panic!("{tool} failed at the protocol level: {e}"));
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(result.is_error != Some(true), "{tool} failed: {text}");
    text
}

async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

#[tokio::test]
async fn a_write_naming_no_writer_is_attributed_to_its_opencode_session() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/oc-write")).await;
    let out = call_in_session(
        &c,
        "ses_oc1write",
        "remember",
        json!({"kind": "question", "text": "oc-write: which port does the stub use?"}),
    )
    .await;
    assert!(out.contains("(opencode@ses_oc1write)"), "{out}");
    assert!(!out.contains("(mcp-tests)"), "{out}");
}

#[tokio::test]
async fn an_explicit_or_declared_writer_still_wins_over_the_session() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/oc-wins")).await;
    let out = call_in_session(
        &c,
        "ses_oc2wins",
        "remember",
        json!({"kind": "question", "text": "oc-wins: explicit?", "agent": "named-writer@x1"}),
    )
    .await;
    assert!(out.contains("(named-writer@x1)"), "{out}");

    let declared = common::client(&format!("{base}/mcp/oc-wins?agent=declared-writer")).await;
    let out = call_in_session(
        &declared,
        "ses_oc2wins",
        "remember",
        json!({"kind": "question", "text": "oc-wins: declared?"}),
    )
    .await;
    assert!(out.contains("(declared-writer)"), "{out}");
}

#[tokio::test]
async fn a_read_in_an_opencode_session_stays_anonymous() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/oc-read")).await;
    ok(
        &coordinator,
        "remember",
        json!({"kind": "brief", "track": "oc-read-t", "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    let c = common::client(&format!("{base}/mcp/oc-read")).await;
    let out = call_in_session(
        &c,
        "ses_oc3read",
        "recall",
        json!({"query": "resume", "track": "oc-read-t"}),
    )
    .await;
    assert!(out.starts_with("track oc-read-t"), "{out}");
    assert!(
        !out.contains("bound to track"),
        "a main session's read must not bind it: {out}"
    );
}

#[tokio::test]
async fn a_session_name_never_binds_a_track_by_role() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/oc-role")).await;
    // A track named like the fallback's role: it must not take in every opencode write.
    ok(
        &coordinator,
        "remember",
        json!({"kind": "brief", "track": "opencode", "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    let c = common::client(&format!("{base}/mcp/oc-role")).await;
    let out = call_in_session(
        &c,
        "ses_oc4role",
        "remember",
        json!({"kind": "question", "text": "oc-role: which track am I in?"}),
    )
    .await;
    assert!(out.contains("(opencode@ses_oc4role)"), "{out}");
    assert!(!out.contains("track opencode"), "{out}");
}

#[tokio::test]
async fn a_malformed_session_id_is_ignored() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/oc-bad")).await;
    let out = call_in_session(
        &c,
        "ses bad/../id",
        "remember",
        json!({"kind": "question", "text": "oc-bad: who am I?"}),
    )
    .await;
    assert!(out.contains("(mcp-tests)"), "{out}");
}
