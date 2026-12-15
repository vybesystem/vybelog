//! docs/06 §9: an agent with no hooks declares itself in its URL; a directive
//! reaches a track's agents and stops at their next handoff; an id nobody
//! wrote is flagged. Every test has a project of its own.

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

async fn brief(c: &Client, track: &str) -> String {
    let out = ok(
        c,
        "remember",
        json!({"kind": "brief", "track": track, "text": "## constraints\nStay in scope.",
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
    common::id_in(&out, "dec")
}

async fn handoff(c: &Client, text: &str) -> String {
    ok(
        c,
        "remember",
        json!({"kind": "handoff", "text": text,
               "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"}}),
    )
    .await
}

/// The prompt's acceptance: a client with no hooks, declaring itself in the
/// URL, calls `resume` first and is bound; its nodes are found by its role.
#[tokio::test]
async fn a_client_declaring_itself_in_the_url_resumes_first_and_is_found_by_role() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/h-ident")).await;
    brief(&coordinator, "h-ident-b").await;

    let scripted = common::client(&format!(
        "{base}/mcp/h-ident?agent=h-ident-argon&track=h-ident-b"
    ))
    .await;
    let out = ok(&scripted, "recall", json!({"query": "resume"})).await;
    assert!(out.starts_with("track h-ident-b"), "{out}");
    assert!(out.contains("bound to track h-ident-b"), "{out}");

    // Its write attaches to the declared track, says why, and carries its name.
    let out = ok(
        &scripted,
        "remember",
        json!({"kind": "question", "text": "which port does the stub use?"}),
    )
    .await;
    assert!(
        out.contains("track h-ident-b (declared by the request)"),
        "{out}"
    );
    assert!(out.contains("(h-ident-argon)"), "{out}");

    let out = ok(
        &scripted,
        "remember",
        json!({"kind": "claim", "text": "the stub listens on 9100",
               "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"}}),
    )
    .await;
    let clm = common::id_in(&out, "clm");

    let found = ok(
        &coordinator,
        "recall",
        json!({"query": "by_agent", "agent": "h-ident-argon"}),
    )
    .await;
    assert!(
        found.contains(&clm),
        "by_agent finds the declared name: {found}"
    );
}

/// The binding fix: an identity declared in the URL has no `@`, and `resume`
/// with an explicit track as its first call still binds it.
#[tokio::test]
async fn resume_binds_a_declared_identity_that_has_no_at_sign() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/h-bind")).await;
    brief(&coordinator, "h-bind-w1").await;

    let scripted = common::client(&format!("{base}/mcp/h-bind?agent=wave-5-build")).await;
    let out = ok(
        &scripted,
        "recall",
        json!({"query": "resume", "track": "h-bind-w1"}),
    )
    .await;
    assert!(out.contains("bound to track h-bind-w1"), "{out}");
    let out = ok(
        &scripted,
        "remember",
        json!({"kind": "question", "text": "is the fixture shared?"}),
    )
    .await;
    assert!(out.contains("track h-bind-w1 (bound by resume)"), "{out}");

    // A session that declared nothing carries the server's name and is not bound.
    let anonymous = common::client(&format!("{base}/mcp/h-bind")).await;
    let out = ok(
        &anonymous,
        "recall",
        json!({"query": "resume", "track": "h-bind-w1"}),
    )
    .await;
    assert!(!out.contains("bound to track"), "{out}");
}

/// An explicit argument beats what the URL declares.
#[tokio::test]
async fn an_argument_beats_the_url() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/h-prec")).await;
    brief(&coordinator, "h-prec-url").await;
    brief(&coordinator, "h-prec-arg").await;
    let scripted = common::client(&format!(
        "{base}/mcp/h-prec?agent=h-prec-from-url&track=h-prec-url"
    ))
    .await;
    let out = ok(
        &scripted,
        "remember",
        json!({"kind": "question", "text": "who decides?", "agent": "h-prec-from-arg",
               "track": "h-prec-arg"}),
    )
    .await;
    assert!(out.contains("track h-prec-arg (given)"), "{out}");
    assert!(out.contains("(h-prec-from-arg)"), "{out}");
    assert!(!out.contains("h-prec-from-url"), "{out}");
}

/// docs/06 §3.2: a directive to a closed track is refused, naming the closing,
/// and nothing is written; a new brief reopens the track.
#[tokio::test]
async fn a_directive_to_a_closed_track_is_refused_naming_the_close() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/h-dir-closed")).await;
    brief(&c, "h-dir-gone").await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "close", "track": "h-dir-gone", "text": "Done.", "rationale": "shipped",
               "agent": "coordinator"}),
    )
    .await;
    let close = common::id_in(&out, "dec");
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "directive", "track": "h-dir-gone", "text": "pause",
               "rationale": "why", "agent": "coordinator"}),
    )
    .await;
    assert!(failed, "accepted: {out}");
    assert!(out.contains(&close) && out.contains("closed"), "{out}");
    let history = ok(
        &c,
        "recall",
        json!({"query": "tracks", "track": "h-dir-gone"}),
    )
    .await;
    assert!(!history.contains("directive"), "{history}");
}

/// A directive reaches the next call of the track's agent, ends its
/// `await_answer` early, and stops showing after the agent's next handoff.
#[tokio::test]
async fn a_directive_reaches_the_track_and_stops_at_its_next_handoff() {
    let base = base().await;
    let coordinator = common::client(&format!("{base}/mcp/h-dir")).await;
    brief(&coordinator, "h-dir-w2").await;
    let agent = common::client(&format!(
        "{base}/mcp/h-dir?agent=h-dir-agent&track=h-dir-w2"
    ))
    .await;
    let other = common::client(&format!(
        "{base}/mcp/h-dir?agent=h-dir-other&track=h-dir-w3"
    ))
    .await;

    // Refused without a named track, and for a track nobody briefed.
    let (out, failed) = common::call(
        &coordinator,
        "remember",
        json!({"kind": "directive", "text": "pause", "rationale": "why"}),
    )
    .await;
    assert!(failed && out.contains("pass `track`"), "{out}");
    let (out, failed) = common::call(
        &coordinator,
        "remember",
        json!({"kind": "directive", "text": "pause", "rationale": "why", "track": "h-dir-typo"}),
    )
    .await;
    assert!(failed && out.contains("has been briefed"), "{out}");

    // A question that stays open, for the early return below.
    let out = ok(
        &agent,
        "remember",
        json!({"kind": "question", "text": "may I merge?"}),
    )
    .await;
    let qst = common::id_in(&out, "qst");
    let waiting = {
        let agent = common::client(&format!(
            "{base}/mcp/h-dir?agent=h-dir-agent&track=h-dir-w2"
        ))
        .await;
        let qst = qst.clone();
        tokio::spawn(async move {
            let started = Instant::now();
            let (out, _) = common::call(
                &agent,
                "recall",
                json!({"query": "await_answer", "node_id": qst, "timeout_s": 40}),
            )
            .await;
            (out, started.elapsed())
        })
    };
    tokio::time::sleep(Duration::from_secs(2)).await;

    let out = ok(
        &coordinator,
        "remember",
        json!({"kind": "directive", "track": "h-dir-w2", "text": "pause before merging",
               "rationale": "the schema is changing", "agent": "coordinator"}),
    )
    .await;
    let dir = common::id_in(&out, "dec");

    let (out, took) = waiting.await.expect("the wait ended");
    assert!(took < Duration::from_secs(20), "ended early: {took:?}");
    assert!(out.contains("a directive has landed"), "{out}");
    assert!(
        out.contains(&dir) && out.contains("pause before merging"),
        "{out}"
    );

    // Every tool result of the track's agent starts with it.
    let out = ok(
        &agent,
        "recall",
        json!({"query": "believe", "subject": "anything"}),
    )
    .await;
    assert!(
        out.starts_with(&format!("DIRECTIVE {dir} for track h-dir-w2")),
        "{out}"
    );
    let out = ok(
        &agent,
        "remember",
        json!({"kind": "question", "text": "still there?"}),
    )
    .await;
    assert!(out.starts_with("DIRECTIVE "), "{out}");
    // `resume` shows it once, in its own place.
    let out = ok(&agent, "recall", json!({"query": "resume"})).await;
    assert_eq!(out.matches(&dir).count(), 1, "{out}");

    // Another track's agent does not see it.
    let out = ok(
        &other,
        "recall",
        json!({"query": "believe", "subject": "anything"}),
    )
    .await;
    assert!(!out.contains("DIRECTIVE"), "{out}");

    // Nor does a coordinator reading about the track or its agent: there
    // `agent` and `track` name the subject of the read, not the caller.
    for args in [
        json!({"query": "by_agent", "agent": "h-dir-agent"}),
        json!({"query": "believe", "subject": "anything", "track": "h-dir-w2"}),
    ] {
        let out = ok(&coordinator, "recall", args).await;
        assert!(!out.contains("DIRECTIVE"), "{out}");
    }

    // The next handoff lifts it.
    handoff(&agent, "Paused as told. Next: wait for the schema.").await;
    let out = ok(
        &agent,
        "recall",
        json!({"query": "believe", "subject": "anything"}),
    )
    .await;
    assert!(!out.contains("DIRECTIVE"), "{out}");
}

/// A cited id that no node has is flagged; a real one is not; `node` explains.
#[tokio::test]
async fn a_guessed_id_is_flagged() {
    let base = base().await;
    let c = common::client(&format!("{base}/mcp/h-cite")).await;
    let real = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "what is real?"}),
    )
    .await;
    let real = common::id_in(&real, "qst");

    let out = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": format!("see {real} and dec-0123456789ab")}),
    )
    .await;
    assert!(
        out.contains("dec-0123456789ab cited here, but no node has that id"),
        "{out}"
    );
    assert!(!out.contains(&format!("{real} cited here")), "{out}");

    let out = ok(
        &c,
        "recall",
        json!({"query": "node", "node_id": "dec-0123456789ab"}),
    )
    .await;
    assert!(out.contains("may not be written yet"), "{out}");
}
