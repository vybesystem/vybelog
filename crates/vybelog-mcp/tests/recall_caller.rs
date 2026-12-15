//! A Claude Code subagent arrives on a shared endpoint with no
//! identity of its own, and the identity hook fills `caller` on its `recall` as
//! it fills `agent` on a write. These calls are that: a plain client, no URL
//! identity, `caller` set. Every test has a project of its own.

mod common;

use std::time::{Duration, Instant};

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn base() -> String {
    let store = common::store().await;
    common::serve(store.clone(), GraphServer::new(store, "mcp-tests")).await
}

async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

async fn brief(c: &Client, track: &str) {
    ok(
        c,
        "remember",
        json!({"kind": "brief", "track": track, "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
}

/// `resume` without `track` resumes the track the caller bound itself to; the
/// same call with no `caller` is anonymous and lists the open tracks.
#[tokio::test]
async fn a_recall_with_a_caller_resumes_the_track_the_caller_is_bound_to() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/i3-bind")).await;
    brief(&c, "i3-bind-w2").await;

    // Anonymous: nothing to bind to, so the brief is not resumed.
    let out = ok(&c, "recall", json!({"query": "resume"})).await;
    assert!(!out.contains("Stay in scope"), "{out}");

    // Binding by an explicit track, as the SubagentStart sentence tells it to.
    let who = "lookup-worker@a1b2c3";
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "i3-bind-w2", "caller": who}),
    )
    .await;
    assert!(out.contains("Stay in scope"), "{out}");

    // Later, without `track`: the binding applies (docs/06 §2.3, rule 3).
    let out = ok(&c, "recall", json!({"query": "resume", "caller": who})).await;
    assert!(out.contains("Stay in scope"), "{out}");

    // Another caller on the same endpoint is not that agent.
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "caller": "someone-else@d4e5f6"}),
    )
    .await;
    assert!(!out.contains("Stay in scope"), "{out}");

    // The same name on a write lands in the track.
    let out = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "may I?", "agent": who}),
    )
    .await;
    assert!(out.contains("track i3-bind-w2 (bound by resume)"), "{out}");
}

/// A directive to the caller's track is shown on its reads, ends its
/// `await_answer`, and is not shown to a reader of someone else's notes.
#[tokio::test]
async fn a_directive_reaches_a_recall_with_a_caller_and_not_a_reader_of_its_notes() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/i3-dir")).await;
    brief(&c, "i3-dir-w2").await;
    let who = "dir-worker@a1b2c3";
    ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "i3-dir-w2", "caller": who}),
    )
    .await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "may I merge?", "agent": who}),
    )
    .await;
    let qst = common::id_in(&out, "qst");

    let waiting = {
        let c = common::client(&format!("{base}/mcp/i3-dir")).await;
        tokio::spawn(async move {
            let started = Instant::now();
            let (out, _) = common::call(
                &c,
                "recall",
                json!({"query": "await_answer", "node_id": qst, "timeout_s": 40,
                       "caller": "dir-worker@a1b2c3"}),
            )
            .await;
            (out, started.elapsed())
        })
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "directive", "track": "i3-dir-w2", "text": "pause before merging",
               "rationale": "the schema is changing", "agent": "coordinator"}),
    )
    .await;
    let dir = common::id_in(&out, "dec");

    let (out, took) = waiting.await.expect("the wait ended");
    assert!(took < Duration::from_secs(20), "ended early: {took:?}");
    assert!(
        out.contains("a directive has landed") && out.contains(&dir),
        "{out}"
    );

    // Its reads start with it.
    let out = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "anything", "caller": who}),
    )
    .await;
    assert!(
        out.starts_with(&format!("DIRECTIVE {dir} for track i3-dir-w2")),
        "{out}"
    );

    // Without the caller, the same read is anonymous.
    let out = ok(
        &c,
        "recall",
        json!({"query": "believe", "subject": "anything"}),
    )
    .await;
    assert!(!out.contains("DIRECTIVE"), "{out}");

    // A read of this agent's notes, `agent` naming the subject, is not told
    // the agent's directive as the asker's own, whether the asker is anonymous
    // or has a caller name of its own in no track.
    for args in [
        json!({"query": "by_agent", "agent": who}),
        json!({"query": "by_agent", "agent": who, "caller": "reader@f6e5d4"}),
        json!({"query": "watch", "agent": who, "caller": "reader@f6e5d4"}),
    ] {
        let out = ok(&c, "recall", args.clone()).await;
        assert!(!out.contains("DIRECTIVE"), "{args}: {out}");
    }

    // The agent itself reading someone else's notes is still told its own.
    let out = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "someone-else", "caller": who}),
    )
    .await;
    assert!(out.starts_with("DIRECTIVE "), "{out}");
}

/// `caller` grants nothing `agent` does not: it names the asker and never the
/// subject of a read.
#[tokio::test]
async fn a_caller_is_never_the_subject_of_a_read() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/i3-subject")).await;
    ok(
        &c,
        "remember",
        json!({"kind": "claim", "text": "chose the plan",
               "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"},
               "agent": "author-one@a1"}),
    )
    .await;
    let out = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "author-one", "caller": "reader@b2"}),
    )
    .await;
    assert!(out.contains("chose the plan"), "{out}");
    // Alone, `caller` does not stand in for the subject: the read is refused.
    let Value::Object(arguments) = json!({"query": "by_agent", "caller": "author-one@a1"}) else {
        unreachable!()
    };
    let refused = c
        .call_tool(rmcp::model::CallToolRequestParams::new("recall").with_arguments(arguments))
        .await;
    assert!(refused.is_err(), "{refused:?}");
}
