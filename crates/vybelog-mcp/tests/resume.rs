//! `resume(track)` (docs/06 §4): one bounded read that starts a fresh agent.
//!
//! Every test uses a project of its own, because the tests share a database.

mod common;

use std::sync::Arc;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_core::EdgeType;
use vybelog_core::nodes::{Agent, Decision, DecisionStatus, Run, RunMark};
use vybelog_graph::GraphStore;
use vybelog_graph::machine::{Machine, MachineLine, Owner};
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

/// Locks and processes that belong to a track, as the machine reports them.
struct Held;

impl Machine for Held {
    fn locks(&self, owner: &Owner<'_>) -> Vec<MachineLine> {
        if owner.track != Some("schema/sc5c1") {
            return Vec::new();
        }
        (1..=5)
            .map(|i| MachineLine {
                id: format!("lock-{i}"),
                text: format!("lock merge:repo{i}, schema-sc5c1-erasure-keys@a96, {i} min, live"),
                attention: false,
            })
            .collect()
    }

    fn running(&self, owner: &Owner<'_>, _: &dyn Fn(&str) -> bool) -> Vec<MachineLine> {
        if owner.track != Some("schema/sc5c1") {
            return Vec::new();
        }
        (1..=3)
            .map(|i| MachineLine {
                id: format!("prc-{i}"),
                text: format!("process prc-{i} object-store server, pid {i}, dead (the track's)"),
                attention: i == 3,
            })
            .collect()
    }
}

async fn project_with(name: &str, machine: Option<Arc<dyn Machine>>) -> (Client, GraphStore) {
    let store = common::store().await;
    let mut server = GraphServer::new(store.clone(), "mcp-tests");
    if let Some(m) = machine {
        server = server.with_machine(m);
    }
    let base = common::serve(store.clone(), server).await;
    (common::client(&format!("{base}/mcp/{name}")).await, store)
}

/// Every id is on the page or named in the withheld note, which names a few
/// and counts the rest: what is on neither is exactly
/// the `(+N more)` of the note.
fn assert_accounted(out: &str, ids: &[String]) {
    let missing = ids.iter().filter(|id| !out.contains(id.as_str())).count();
    assert!(
        missing == 0 || out.contains(&format!("(+{missing} more)")),
        "{missing} ids are neither shown, named nor counted:\n{out}"
    );
}

async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

async fn brief(c: &Client, track: &str, text: &str) -> String {
    let out = ok(
        c,
        "remember",
        json!({"kind": "brief", "track": track, "text": text, "rationale": "the plan",
               "agent": "coordinator"}),
    )
    .await;
    common::id_in(&out, "dec")
}

async fn handoff(c: &Client, agent: &str, track: Option<&str>, text: &str) -> (String, String) {
    let mut args = json!({"kind": "handoff", "text": text, "agent": agent,
        "config_name": "repo-main", "config_values": {"repo": "demo", "commit": "abc123"}});
    if let Some(t) = track {
        args["track"] = json!(t);
    }
    let out = ok(c, "remember", args).await;
    (common::id_in(&out, "clm"), out)
}

/// A directive, written the way the server writes one: a decision whose Run is marked.
async fn directive(store: &GraphStore, project: &str, track: &str, text: &str) -> String {
    let agent = store
        .put_agent(&Agent {
            name: "coordinator".to_string(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: "test".to_string(),
            host: "test".to_string(),
            project: Some(project.to_string()),
            track: Some(track.to_string()),
            mark: Some(RunMark::Directive),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    let id = store
        .put_decision(&Decision {
            text: text.to_string(),
            rationale: "the coordinator says so".to_string(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &id, &run, None)
        .await
        .unwrap();
    id.to_string()
}

fn section(name: &str, token: &str, chars: usize) -> String {
    let mut body = format!("## {name}\n{token} ");
    while body.len() < chars {
        body.push_str("filler words that say little. ");
    }
    body.push('\n');
    body
}

/// The acceptance test: a track as big as the real ones get.
#[tokio::test]
async fn a_large_track_resumes_within_the_budget_and_names_what_it_withheld() {
    let (c, store) = project_with("resume-large", Some(Arc::new(Held))).await;

    let parent = brief(
        &c,
        "schema",
        &format!(
            "{}{}",
            section("constraints", "PARENT-CONSTRAINT", 300),
            section("background", "PARENT-BACKGROUND", 3000)
        ),
    )
    .await;
    let text = format!(
        "{}{}{}{}{}{}{}",
        section("constraints", "CONSTRAINT-TOKEN", 400),
        section("order", "ORDER-TOKEN", 300),
        section("Not yours", "NOTYOURS-TOKEN", 300),
        section("scope", "SCOPE-TOKEN", 300),
        section("exit", "EXIT-TOKEN", 300),
        section("background", "BACKGROUND-TOKEN", 9500),
        section("plan", "PLAN-TOKEN", 9500),
    );
    assert!(text.len() > 20_000);
    let brief_id = brief(&c, "schema/sc5c1", &text).await;

    // Thirty handoffs; the last is the one that stands.
    let mut last = String::new();
    for i in 1..=30 {
        let body = if i < 30 {
            format!("## done\nround {i}\n## next\nround {i} next")
        } else {
            "## done\nthe erasure keys are wrapped\n## commits\nabc123 wrap keys\n## next\nCURRENT-NEXT-ACTION start the project pin\n## running\nnothing but the object store".to_string()
        };
        let (id, _) = handoff(
            &c,
            "schema-sc5c1-erasure-keys@a96",
            Some("schema/sc5c1"),
            &body,
        )
        .await;
        last = id;
    }

    // Twenty-five questions; ten are answered, after the last handoff.
    let mut questions = Vec::new();
    for i in 1..=25 {
        let out = ok(
            &c,
            "remember",
            json!({"kind": "question", "text": format!("Question number {i}: reuse the 5c stack?"),
                   "track": "schema/sc5c1", "agent": "schema-sc5c1-erasure-keys@a96"}),
        )
        .await;
        questions.push(common::id_in(&out, "qst"));
    }
    for (i, q) in questions.iter().take(10).enumerate() {
        ok(
            &c,
            "remember",
            json!({"kind": "decision", "text": format!("ANSWER-{i}: rebuild it"),
                   "rationale": "cheaper", "agent": "main@bf6c", "track": "schema/sc5c1",
                   "links": [{"edge": "answers", "to": q}]}),
        )
        .await;
    }

    let d1 = directive(
        &store,
        "resume-large",
        "schema/sc5c1",
        "pause before merging into platform main",
    )
    .await;
    let d2 = directive(&store, "resume-large", "schema/sc5c1", "re-read the brief").await;

    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "schema/sc5c1"}),
    )
    .await;
    println!("{}\n-- {} bytes", out, out.len());

    // At most 4,000 tokens.
    assert!(out.len() <= 16_000, "{} bytes", out.len());

    // The header.
    assert!(
        out.starts_with("track schema/sc5c1 (resume-large) open"),
        "{out}"
    );
    assert!(out.contains(&format!("brief {brief_id}")), "{out}");
    assert!(!out.contains("rebriefed"), "{out}");
    assert!(out.contains("parent schema"), "{out}");

    // The brief's marked sections, whole; the unmarked ones named with the id.
    for token in [
        "CONSTRAINT-TOKEN",
        "ORDER-TOKEN",
        "NOTYOURS-TOKEN",
        "SCOPE-TOKEN",
        "EXIT-TOKEN",
    ] {
        assert!(out.contains(token), "{token} missing: {out}");
    }
    assert!(
        !out.contains("BACKGROUND-TOKEN") && !out.contains("PLAN-TOKEN"),
        "{out}"
    );
    let withheld = out.lines().find(|l| l.starts_with("withheld:")).unwrap();
    assert!(
        withheld.contains("background")
            && withheld.contains("plan")
            && withheld.contains(&brief_id),
        "{withheld}"
    );

    // The parent's constraints only.
    assert!(out.contains("PARENT-CONSTRAINT"), "{out}");
    assert!(!out.contains("PARENT-BACKGROUND"), "{out}");
    assert!(out.contains(&parent), "{out}");

    // Directives.
    assert!(out.contains(&format!("DIRECTIVE {d1}")), "{out}");
    assert!(out.contains(&format!("DIRECTIVE {d2}")), "{out}");

    // The current handoff, whole, and only it.
    assert!(out.contains(&format!("HANDOFF {last}")), "{out}");
    assert!(
        out.contains("CURRENT-NEXT-ACTION start the project pin"),
        "{out}"
    );
    assert!(out.contains("nothing but the object store"), "{out}");
    assert!(!out.contains("round 29"), "{out}");

    // Open questions with answers: some of each shown; every one is named.
    let questions_line = out.lines().find(|l| l.starts_with("QUESTIONS:")).unwrap();
    assert!(questions_line.contains(" open: "), "{questions_line}");
    assert!(
        questions_line.contains(" answered by dec-"),
        "{questions_line}"
    );
    assert!(questions_line.contains("ANSWER-"), "{questions_line}");
    assert_eq!(
        questions_line.matches("qst-").count(),
        8,
        "{questions_line}"
    );
    assert_accounted(&out, &questions);

    // The machine: attention first, all eight lines fit.
    assert!(out.contains("ON THE MACHINE:"), "{out}");
    assert!(out.contains("lock merge:repo5"), "{out}");
    let at_pos = out.find("prc-3").unwrap();
    assert!(at_pos < out.find("lock merge:repo1").unwrap(), "{out}");
}

/// The same track at the smallest budget still answers and still names.
#[tokio::test]
async fn the_smallest_budget_keeps_the_header_and_names_the_rest() {
    let (c, _) = project_with("resume-small", None).await;
    let text = format!(
        "{}{}",
        section("constraints", "CONSTRAINT-TOKEN", 2000),
        section("order", "ORDER-TOKEN", 6000)
    );
    let id = brief(&c, "small", &text).await;
    handoff(
        &c,
        "small-work@a1",
        Some("small"),
        &section("done", "DONE-TOKEN", 6000),
    )
    .await;
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "small", "max_tokens": 1}),
    )
    .await;
    assert!(out.len() <= 4_000, "{} bytes", out.len());
    assert!(out.starts_with("track small (resume-small) open"), "{out}");
    assert!(out.contains("CONSTRAINT-TOKEN"), "{out}");
    assert!(out.contains(&id), "{out}");
    assert!(out.contains("withheld:"), "{out}");
}

/// "You are track X", for an agent whose role matches no track.
#[tokio::test]
async fn resuming_a_track_binds_the_caller_to_it() {
    let (c, _) = project_with("resume-bind", None).await;
    brief(&c, "payments", "## constraints\nDo not touch the ledger.").await;

    // Before: its role matches nothing, so a handoff has no track.
    let (before, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "handoff", "text": "STATE: nothing", "agent": "odd-name@z9",
               "config_name": "c", "config_values": {"repo": "demo"}}),
    )
    .await;
    assert!(failed && before.contains("none was found"), "{before}");

    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "payments", "agent": "odd-name@z9"}),
    )
    .await;
    assert!(out.contains("Do not touch the ledger."), "{out}");
    assert!(out.contains("you are bound to track payments"), "{out}");

    let (id, written) = handoff(&c, "odd-name@z9", None, "STATE: ledger untouched").await;
    assert!(
        written.contains("track payments (bound by resume)"),
        "{written}"
    );
    let again = ok(
        &c,
        "recall",
        json!({"query": "resume", "agent": "odd-name@z9"}),
    )
    .await;
    assert!(again.contains(&format!("HANDOFF {id}")), "{again}");
    assert!(again.contains("STATE: ledger untouched"), "{again}");
}

/// A main session is not bound: it shares one name with every other.
#[tokio::test]
async fn a_main_session_is_not_bound() {
    let (c, _) = project_with("resume-main", None).await;
    brief(&c, "side", "## constraints\nOnly this.").await;
    ok(&c, "recall", json!({"query": "resume", "track": "side"})).await;
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "handoff", "text": "STATE: x", "config_name": "c",
               "config_values": {"repo": "demo"}}),
    )
    .await;
    assert!(failed && out.contains("none was found"), "{out}");
}

/// With no track at all, the open tracks are listed; a track nobody briefed
/// is refused, names the open ones, and binds nothing.
#[tokio::test]
async fn no_track_lists_the_open_ones_and_a_typo_is_refused() {
    let (c, _) = project_with("resume-none", None).await;
    brief(&c, "alpha", "## constraints\nA.").await;
    brief(&c, "beta", "## constraints\nB.").await;

    let out = ok(&c, "recall", json!({"query": "resume"})).await;
    assert!(out.contains("no track"), "{out}");
    assert!(out.contains("alpha") && out.contains("beta"), "{out}");

    let (out, failed) = common::call(
        &c,
        "recall",
        json!({"query": "resume", "track": "alpah", "agent": "x-worker@a1"}),
    )
    .await;
    assert!(failed, "{out}");
    assert!(out.contains("no track alpah has been briefed"), "{out}");
    assert!(out.contains("alpha"), "{out}");
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "handoff", "text": "STATE: x", "agent": "x-worker@a1",
               "config_name": "c", "config_values": {"repo": "demo"}}),
    )
    .await;
    assert!(
        failed && out.contains("none was found"),
        "nothing was bound: {out}"
    );
}

/// A closed track says so and who closed it.
#[tokio::test]
async fn a_closed_track_says_so() {
    let (c, _) = project_with("resume-closed", None).await;
    brief(&c, "done-work", "## constraints\nAll finished.").await;
    let out = ok(
        &c,
        "remember",
        json!({"kind": "close", "track": "done-work", "text": "finished", "rationale": "merged",
               "agent": "coordinator"}),
    )
    .await;
    let close = common::id_in(&out, "dec");
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "done-work"}),
    )
    .await;
    assert!(out.contains(&format!("CLOSED by {close}")), "{out}");
}

/// A repository with one commit and no upstream; its path and head.
fn repo_with_commit(root: &std::path::Path, name: &str) -> (std::path::PathBuf, String) {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q", "--initial-branch=main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "base"]);
    let head = git(&["rev-parse", "HEAD"]);
    (repo.canonicalize().unwrap(), head)
}

/// The pushes share (docs/06 §4.3): the track's pending entries are on the
/// read, bounded by their share, and what does not fit is named by id.
#[tokio::test]
async fn resume_shows_the_tracks_pending_pushes_and_names_what_it_withheld() {
    let (c, _) = project_with("resume-pushes", None).await;
    brief(&c, "push-track", "## constraints\nShip it.").await;
    let root = tempfile::tempdir().expect("temp dir");
    let mut ids = Vec::new();
    // Enough that a small read cannot hold them all: the unused room of the
    // short parts before the share is carried into it.
    for i in 0..40 {
        let (repo, sha) = repo_with_commit(root.path(), &format!("repo-{i}"));
        let out = ok(
            &c,
            "remember",
            json!({"kind": "push", "text": format!("READY {i}"), "track": "push-track",
                   "method": "cargo test (412 ok), clippy, fmt, and a long list of other checks",
                   "config_values": {"repo": repo, "branch": "main", "commit": sha}}),
        )
        .await;
        ids.push(common::id_in(&out, "clm"));
    }
    // Room enough: every entry is on the read.
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "push-track"}),
    )
    .await;
    assert!(out.contains("PUSHES: clm-"), "{out}");
    assert!(out.contains("checks: cargo test (412 ok)"), "{out}");
    assert_accounted(&out, &ids);
    // The smallest budget cuts the share, and the rest is named.
    let out = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "push-track", "max_tokens": 1000}),
    )
    .await;
    assert!(out.contains("PUSHES: clm-"), "{out}");
    let withheld = out
        .lines()
        .find(|l| l.starts_with("withheld:"))
        .unwrap_or_else(|| panic!("what did not fit is named:\n{out}"));
    assert!(withheld.contains("pushes clm-"), "{withheld}");
    // Every entry is on the page or named as withheld, by id.
    assert_accounted(&out, &ids);
}

/// A machine that notes which thread each of its reads ran on, and answers like
/// [`Held`] so that the output can be compared.
struct Noting {
    inner: Held,
    threads: std::sync::Mutex<Vec<std::thread::ThreadId>>,
}

impl Machine for Noting {
    fn locks(&self, owner: &Owner<'_>) -> Vec<MachineLine> {
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        self.inner.locks(owner)
    }

    fn running(&self, owner: &Owner<'_>, open: &dyn Fn(&str) -> bool) -> Vec<MachineLine> {
        self.threads
            .lock()
            .unwrap()
            .push(std::thread::current().id());
        self.inner.running(owner, open)
    }
}

/// The running registry sweeps and fsyncs, so `resume` and the tracks overview
/// read the machine on a blocking thread, not on the executor (which is this
/// test's own thread), and the output is what it was.
#[tokio::test]
async fn resume_and_the_overview_read_the_machine_off_the_executor() {
    let noting = Arc::new(Noting {
        inner: Held,
        threads: std::sync::Mutex::new(Vec::new()),
    });
    let (c, _) = project_with("resume-off-executor", Some(noting.clone())).await;
    brief(&c, "schema/sc5c1", "## constraints\nKeep the keys.").await;

    let resumed = ok(
        &c,
        "recall",
        json!({"query": "resume", "track": "schema/sc5c1"}),
    )
    .await;
    assert!(resumed.contains("ON THE MACHINE:"), "{resumed}");
    for i in 1..=5 {
        assert!(
            resumed.contains(&format!("lock merge:repo{i}")),
            "{resumed}"
        );
    }
    for i in 1..=3 {
        assert!(
            resumed.contains(&format!("process prc-{i} object-store")),
            "{resumed}"
        );
    }
    // The dead process needs a reader first.
    let first = resumed.find("prc-3").expect("prc-3");
    let last = resumed.find("lock merge:repo1").expect("repo1");
    assert!(first < last, "{resumed}");

    let overview = ok(&c, "recall", json!({"query": "tracks"})).await;
    assert!(overview.contains("schema/sc5c1"), "{overview}");
    assert!(overview.contains("5 lock(s)"), "{overview}");
    assert!(overview.contains("3 process(es) recorded"), "{overview}");

    let here = std::thread::current().id();
    let threads = noting.threads.lock().unwrap();
    assert!(!threads.is_empty(), "the machine was never read");
    assert!(
        threads.iter().all(|t| *t != here),
        "the machine was read on the executor's thread"
    );
}
