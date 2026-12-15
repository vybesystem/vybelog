//! The graph as the channel between a coordinator and an agent of any
//! harness, end to end against a private store.
//!
//! The agent is a scripted MCP client with no Claude Code hooks and no
//! `SendMessage`, as agy running another vendor's model is: it writes its
//! question as a node, carries on, and asks `await_answer` before it relies on
//! its own recommendation. The coordinator follows what is written, as
//! `vybelog watch` does under a Monitor, and answers with a decision.
//!
//! One test in this binary: a watch sees every write to the database.

mod common;

use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::mpsc;
use vybelog_graph::watch::{Followed, follow};
use vybelog_graph::{Scope, WatchFilter};
use vybelog_mcp::GraphServer;

/// How often the coordinator's watch looks, as `vybelog watch --interval 1`.
const INTERVAL: Duration = Duration::from_secs(1);

#[tokio::test]
async fn a_question_reaches_the_coordinator_and_its_answer_reaches_the_agent() {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store.clone(), "mcp-tests")).await;
    let agent = common::client(&format!("{base}/mcp/atlas")).await;
    let coordinator = common::client(&format!("{base}/mcp/atlas")).await;

    // The coordinator follows questions written in its project, from now.
    let (lines, mut seen) = mpsc::unbounded_channel::<String>();
    let from = store.watch_head().await.unwrap();
    let watcher = {
        let store = store.clone();
        tokio::spawn(async move {
            let filter = WatchFilter {
                kind: Some("question".into()),
                ..Default::default()
            };
            follow(
                &store,
                from,
                &Scope::project("atlas"),
                &filter,
                INTERVAL,
                |event| {
                    if let Followed::Node(item) = event {
                        lines
                            .send(item.summary())
                            .map_err(|e| std::io::Error::other(e.to_string()))?;
                    }
                    Ok(())
                },
            )
            .await
        })
    };
    // The same read over MCP: without a cursor it starts from now.
    let (out, _) = common::call(&coordinator, "recall", json!({"query": "watch"})).await;
    assert!(out.starts_with("cursor "), "{out}");
    let mcp_cursor = out.lines().next().unwrap()["cursor ".len()..].to_string();

    // The agent asks, naming itself as its brief told it to.
    let asked = Instant::now();
    let (out, failed) = common::call(
        &agent,
        "remember",
        json!({"kind": "question",
               "text": "channel test: rebuild the VM image, or reuse track C's?",
               "agent": "b2-argon"}),
    )
    .await;
    assert!(!failed, "{out}");
    let question = common::id_in(&out, "qst");
    // Something that is not a question is not followed.
    common::call(
        &agent,
        "remember",
        json!({"kind": "decision", "text": "channel test: carry on meanwhile",
               "rationale": "the question is not blocking", "agent": "b2-argon"}),
    )
    .await;

    // The coordinator's watch prints it within one interval of its writing.
    let line = tokio::time::timeout(INTERVAL * 20, seen.recv())
        .await
        .expect("the watch did not report the question within an interval")
        .expect("the watch stopped");
    // The timeout above bounds it at twenty intervals; the time is reported only.
    println!("the watch reported it after {:?}", asked.elapsed());
    assert!(
        line.starts_with(&format!("{question} question by b2-argon (atlas)")),
        "{line}"
    );
    assert!(
        line.ends_with("rebuild the VM image, or reuse track C's?"),
        "{line}"
    );

    // So does the MCP read, from its own cursor.
    let (out, _) = common::call(
        &coordinator,
        "recall",
        json!({"query": "watch", "since": mcp_cursor}),
    )
    .await;
    assert!(out.contains(&question), "{out}");
    assert!(out.contains("channel test: carry on meanwhile"), "{out}");

    // A guessed time ahead of the server's clock lists nothing, and says why
    // rather than reading as "nothing was written since then".
    let ahead = (chrono::Utc::now() + chrono::Duration::minutes(16)).to_rfc3339();
    let (out, failed) = common::call(
        &coordinator,
        "recall",
        json!({"query": "watch", "since": ahead}),
    )
    .await;
    assert!(!failed, "{out}");
    assert!(out.starts_with("cursor "), "{out}");
    assert!(
        out.lines()
            .nth(1)
            .is_some_and(|l| l.contains("ahead of the server's clock") && l.contains("16 min")),
        "{out}"
    );
    assert!(!out.contains(&question), "{out}");

    // The agent carries on, then waits for an answer before relying on its
    // own recommendation; the coordinator answers while it waits.
    let waiting = {
        let agent_endpoint = format!("{base}/mcp/atlas");
        let question = question.clone();
        tokio::spawn(async move {
            let agent = common::client(&agent_endpoint).await;
            let began = Instant::now();
            let (out, failed) = common::call(
                &agent,
                "recall",
                json!({"query": "await_answer", "node_id": question, "timeout_s": 30}),
            )
            .await;
            (out, failed, began.elapsed())
        })
    };
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let (out, failed) = common::call(
        &coordinator,
        "remember",
        json!({"kind": "decision", "text": "channel test: reuse track C's image",
               "rationale": "it was built from the same commit an hour ago",
               "agent": "coordinator",
               "links": [{"edge": "answers", "to": question}]}),
    )
    .await;
    assert!(!failed && out.contains("linked:"), "{out}");
    let answer = common::id_in(&out, "dec");

    let (out, failed, took) = waiting.await.unwrap();
    assert!(!failed, "{out}");
    assert!(out.contains("is answered"), "{out}");
    assert!(
        out.contains(&answer) && out.contains("by coordinator"),
        "{out}"
    );
    assert!(out.contains("reuse track C's image"), "{out}");
    assert!(
        took < Duration::from_secs(20),
        "the answer took {took:?} to arrive, against a 30 s timeout"
    );

    // A question nobody answers: "no answer yet" at the timeout, with its state.
    let (out, _) = common::call(
        &agent,
        "remember",
        json!({"kind": "question", "text": "channel test: does anyone read this?",
               "agent": "b2-argon"}),
    )
    .await;
    let unanswered = common::id_in(&out, "qst");
    let began = Instant::now();
    let (out, failed) = common::call(
        &agent,
        "recall",
        json!({"query": "await_answer", "node_id": unanswered, "timeout_s": 2}),
    )
    .await;
    let took = began.elapsed();
    assert!(!failed, "{out}");
    assert!(out.starts_with("no answer yet"), "{out}");
    assert!(out.contains(&unanswered) && out.contains("open"), "{out}");
    assert!(
        took >= Duration::from_secs(2) && took < Duration::from_secs(15),
        "{took:?}"
    );

    // Waiting on something that is not a question is refused, and the wait is
    // capped.
    let (out, failed) = common::call(
        &agent,
        "recall",
        json!({"query": "await_answer", "node_id": answer, "timeout_s": 1}),
    )
    .await;
    assert!(failed && out.contains("Question"), "{out}");

    watcher.abort();
}
