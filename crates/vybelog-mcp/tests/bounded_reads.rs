//! A read that cuts says what it withheld, and the list
//! of what it withheld is itself bounded ("+N more" after a few ids). Each
//! test would fail on the read as it was: an uncapped id list, or a cut that
//! was not mentioned.
//!
//! Every test uses a project of its own, because the tests share a database.

mod common;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn endpoint(path: &str) -> Client {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "bounded-tests")).await;
    common::client(&format!("{base}/mcp/{path}")).await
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
        json!({"kind": "brief", "track": track, "text": format!("Brief for {track}."),
               "rationale": "the plan", "agent": "coordinator"}),
    )
    .await;
}

async fn directive(c: &Client, track: &str, n: usize) -> String {
    let out = ok(
        c,
        "remember",
        json!({"kind": "directive", "track": track, "text": format!("directive number {n}: {}", "pause and re-read ".repeat(12)),
               "rationale": "the coordinator says so", "agent": "coordinator"}),
    )
    .await;
    common::id_in(&out, "dec")
}

/// §9.2 allows two directive lines; the line that names the rest names a few
/// and counts the others.
#[tokio::test]
async fn a_third_directive_line_is_capped_and_counted() {
    let c = endpoint("bounded-directives").await;
    brief(&c, "dir-track").await;
    let mut ids = Vec::new();
    for n in 0..8 {
        ids.push(directive(&c, "dir-track", n).await);
    }
    let agent = endpoint("bounded-directives?agent=dir-agent&track=dir-track").await;
    let out = ok(
        &agent,
        "recall",
        json!({"query": "believe", "subject": "nothing"}),
    )
    .await;
    assert_eq!(out.matches("DIRECTIVE dec-").count(), 2, "{out}");
    let also = out
        .lines()
        .find(|l| l.starts_with("  and also "))
        .unwrap_or_else(|| panic!("the rest are not named:\n{out}"));
    assert_eq!(also.matches("dec-").count(), 3, "{also}");
    assert!(also.ends_with("(+3 more)"), "{also}");
}

/// `resume` lists the directives it left out; a long backlog is not listed
/// id by id.
#[tokio::test]
async fn resume_names_a_few_withheld_directives_and_counts_the_rest() {
    let c = endpoint("bounded-resume-dirs").await;
    brief(&c, "rd-track").await;
    for n in 0..16 {
        directive(&c, "rd-track", n).await;
    }
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "rd-track", "max_tokens": 1000}),
    )
    .await;
    let note = out
        .lines()
        .find(|l| l.starts_with("withheld:"))
        .unwrap_or_else(|| panic!("nothing says what was left out:\n{out}"));
    let part = note.split("directives ").nth(1).expect("directives named");
    assert!(part.contains("more)"), "{note}");
    assert!(part.matches("dec-").count() <= 8, "{note}");
}

/// `resume` reads the newest 40 open questions; a track with more says so.
#[tokio::test]
async fn resume_says_when_more_questions_are_open_than_it_read() {
    let c = endpoint("bounded-questions").await;
    brief(&c, "q-track").await;
    for i in 0..42 {
        ok(
            &c,
            "remember",
            json!({"kind": "question", "text": format!("Open question {i}?"),
                   "track": "q-track", "agent": "q-agent@1"}),
        )
        .await;
    }
    let out = ok(&c, "recall", json!({"query": "resume", "track": "q-track"})).await;
    assert!(
        out.contains("open questions older than the newest 40"),
        "{out}"
    );
    // What was read but not shown is named, a few ids and a count.
    let note = out.lines().find(|l| l.starts_with("withheld:")).unwrap();
    let part = note.split("questions ").nth(1).expect("questions named");
    assert!(part.contains("more)"), "{note}");
    assert!(part.split(';').next().unwrap().matches("qst-").count() <= 8);
}

/// The tracks overview names the tracks it cut, up to a line.
#[tokio::test]
async fn the_tracks_overview_names_a_few_withheld_tracks_and_counts_the_rest() {
    let c = endpoint("bounded-overview").await;
    for i in 0..30 {
        brief(&c, &format!("overview-track-number-{i:02}")).await;
    }
    let out = ok(&c, "recall", json!({"query": "tracks", "max_tokens": 100})).await;
    assert!(out.starts_with("30 open track(s)"), "{out}");
    let ids = out
        .lines()
        .find(|l| l.starts_with("-- withheld ids:"))
        .unwrap_or_else(|| panic!("no list of the withheld:\n{out}"));
    assert!(ids.contains("more)"), "{ids}");
    assert!(ids.len() < 400, "{} chars: {ids}", ids.len());
}

/// `by_agent` takes a role to match at most 100 writer names, and says so.
#[tokio::test]
async fn by_agent_says_when_more_names_match_a_role_than_it_searched() {
    let c = endpoint("bounded-by-agent").await;
    for i in 0..102 {
        ok(
            &c,
            "remember",
            json!({"kind": "claim", "text": format!("Finding number {i} of the bulk writers"),
                   "agent": format!("bulkrole-helper@{i:03}"),
                   "config_name": "repo-main", "config_values": {"repo": "demo"}}),
        )
        .await;
    }
    let out = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "bulkrole"}),
    )
    .await;
    assert!(
        out.contains("more than 100 writer names match that role"),
        "{out}"
    );
    let few = ok(
        &c,
        "recall",
        json!({"query": "by_agent", "agent": "bulkrole-helper@001"}),
    )
    .await;
    assert!(!few.contains("writer names match"), "{few}");
}
