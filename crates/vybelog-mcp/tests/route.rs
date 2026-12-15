//! Routing each step to a model, and measuring it (docs/06 §8.5).
//!
//! Every test uses a project of its own, because the tests share a database.

mod common;

use std::path::Path;
use std::sync::Arc;

use rmcp::RoleClient;
use rmcp::service::RunningService;
use serde_json::{Value, json};
use vybelog_graph::routing::TableRouter;
use vybelog_mcp::GraphServer;

type Client = RunningService<RoleClient, ()>;

async fn client_for(project: &str, route_dir: &Path) -> Client {
    let store = common::store().await;
    let server = GraphServer::new(store.clone(), "mcp-tests")
        .with_router(Arc::new(TableRouter::with_dir(route_dir)));
    let base = common::serve(store, server).await;
    common::client(&format!("{base}/mcp/{project}")).await
}

async fn plain(project: &str) -> Client {
    let dir = tempfile::tempdir().expect("a directory");
    let c = client_for(project, dir.path()).await;
    // The directory may go: a project with no file there has no table.
    c
}

async fn ok(client: &Client, tool: &'static str, args: Value) -> String {
    let (out, failed) = common::call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {out}");
    out
}

async fn brief(client: &Client, track: &str, profile: &str, scope: &str) -> String {
    ok(
        client,
        "remember",
        json!({"kind": "brief", "track": track,
               "text": format!("Build the thing.\n\n## profile\n{profile}\n\n## scope\n{scope}\n"),
               "rationale": "a sample brief for routing tests"}),
    )
    .await
}

async fn route(client: &Client, track: &str) -> String {
    ok(client, "recall", json!({"query": "route", "track": track})).await
}

async fn outcome(
    client: &Client,
    track: &str,
    model: &str,
    measures: Value,
    verdict: &str,
) -> String {
    ok(
        client,
        "remember",
        json!({"kind": "outcome", "track": track, "text": verdict,
               "config_values": {"harness": "claude-code", "model": model, "effort": "high"},
               "measures": measures}),
    )
    .await
}

#[tokio::test]
async fn route_returns_a_model_and_its_reasons_for_every_step_kind() {
    let c = plain("route-kinds").await;
    let kinds = [
        ("search", "novelty: settled", "haiku", "search"),
        ("survey", "novelty: settled", "opus", "design"),
        ("design", "novelty: settled", "opus", "design"),
        ("build", "novelty: settled", "sonnet", "build-settled"),
        (
            "verify",
            "risk: security\nnovelty: settled",
            "opus",
            "verify-risky",
        ),
        ("docs", "novelty: settled", "sonnet", "build-settled"),
        ("mechanical", "size: small", "haiku", "mechanical"),
    ];
    for (kind, extra, model, rule) in kinds {
        let track = format!("kinds/{kind}");
        brief(&c, &track, &format!("kind: {kind}\n{extra}"), "crates/x/").await;
        let out = route(&c, &track).await;
        assert!(
            out.contains(&format!("/ {model}")) && out.contains(&format!(": {rule}")),
            "{kind}: {out}"
        );
        assert!(
            out.contains("because:") && out.contains(&format!("rule {rule} (default)")),
            "{out}"
        );
        assert!(out.contains(&format!("kind {kind}")), "{out}");
    }
    // A build that commits carries the coordinator's gate.
    let out = route(&c, "kinds/docs").await;
    assert!(out.contains("gate:"), "{out}");
    // A track nobody briefed is refused with the way out.
    let (out, failed) = common::call(
        &c,
        "recall",
        json!({"query": "route", "track": "kinds/nope"}),
    )
    .await;
    assert!(failed && out.contains("brief"), "{out}");
}

#[tokio::test]
async fn resume_names_the_next_steps_route() {
    let c = plain("route-resume").await;
    brief(&c, "res/a", "kind: build\nnovelty: settled", "crates/x/").await;
    let out = ok(&c, "recall", json!({"query": "resume", "track": "res/a"})).await;
    assert!(
        out.contains("next step: claude-code / sonnet / high: build-settled"),
        "{out}"
    );
}

#[tokio::test]
async fn escalation_fires_on_a_scripted_second_exit_failure() {
    let c = plain("route-escalate").await;
    brief(&c, "esc/a", "kind: build\nnovelty: settled", "crates/x/").await;
    assert!(route(&c, "esc/a").await.contains("/ sonnet"));

    // The first failure of the step changes nothing.
    outcome(
        &c,
        "esc/a",
        "sonnet",
        json!({"exit_failures": 1}),
        "first exit failed",
    )
    .await;
    let out = route(&c, "esc/a").await;
    assert!(
        out.contains("/ sonnet") && !out.contains("escalated"),
        "{out}"
    );

    // The second is recorded on the same step, and the next one goes up a tier.
    let out = outcome(
        &c,
        "esc/a",
        "sonnet",
        json!({"exit_failures": 2}),
        "second exit failed",
    )
    .await;
    assert!(out.contains("outcome added"), "{out}");
    let out = route(&c, "esc/a").await;
    assert!(out.contains("/ opus"), "{out}");
    assert!(out.contains("escalated from sonnet to opus"), "{out}");
    assert!(out.contains("exit_failures 2"), "{out}");
    // Opus on a risky-free build needs no review; the gate stays.
    assert!(out.contains("gate:"), "{out}");
}

#[tokio::test]
async fn an_unanswered_question_escalates_and_an_answered_one_does_not() {
    let c = plain("route-question").await;
    brief(&c, "qst/a", "kind: build\nnovelty: settled", "crates/x/").await;
    outcome(&c, "qst/a", "sonnet", json!({"exit_failures": 0}), "passed").await;
    assert!(!route(&c, "qst/a").await.contains("escalated"));

    let q = ok(
        &c,
        "remember",
        json!({"kind": "question", "text": "route-question: which store holds the rows?", "track": "qst/a"}),
    )
    .await;
    let qid = common::id_in(&q, "qst");
    let out = route(&c, "qst/a").await;
    assert!(
        out.contains("/ opus") && out.contains(&qid) && out.contains("still unanswered"),
        "{out}"
    );

    let a = ok(
        &c,
        "remember",
        json!({"kind": "decision", "text": "route-question: the rows live in the graph",
               "rationale": "answers the question", "track": "qst/a",
               "links": [{"edge": "answers", "to": qid}]}),
    )
    .await;
    assert!(a.contains("answers"), "{a}");
    let out = route(&c, "qst/a").await;
    assert!(
        out.contains("/ sonnet") && !out.contains("escalated"),
        "{out}"
    );
}

fn git(repo: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::test]
async fn a_commit_outside_the_brief_scope_escalates() {
    let repo = tempfile::tempdir().expect("a repository");
    git(repo.path(), &["init", "-q"]);
    std::fs::create_dir_all(repo.path().join("inside")).unwrap();
    std::fs::create_dir_all(repo.path().join("elsewhere")).unwrap();
    std::fs::write(repo.path().join("inside/a.txt"), "a").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "in scope"]);
    let good = git(repo.path(), &["rev-parse", "--short", "HEAD"]);
    std::fs::write(repo.path().join("elsewhere/b.txt"), "b").unwrap();
    git(repo.path(), &["add", "-A"]);
    git(repo.path(), &["commit", "-q", "-m", "strays"]);
    let stray = git(repo.path(), &["rev-parse", "--short", "HEAD"]);

    let c = plain("route-scope").await;
    brief(&c, "scp/a", "kind: build\nnovelty: settled", "inside/").await;
    outcome(&c, "scp/a", "sonnet", json!({"exit_failures": 0}), "passed").await;
    let handoff = |commits: String| {
        json!({"kind": "handoff", "track": "scp/a", "text": format!("Done.\n\n## commits\n{commits}\n"),
               "config_name": "scope-test", "config_values": {"repo": "x", "branch": "b", "commit": "c"}})
    };
    ok(
        &c,
        "remember",
        handoff(format!("{} {good}", repo.path().display())),
    )
    .await;
    // Nothing recorded for this handoff yet, but the last step is the earlier one.
    assert!(!route(&c, "scp/a").await.contains("escalated"));
    ok(
        &c,
        "remember",
        handoff(format!("{} {good}\n{stray}", repo.path().display())),
    )
    .await;
    let out = route(&c, "scp/a").await;
    assert!(
        out.contains("elsewhere/b.txt") && out.contains("outside the brief's ## scope"),
        "{out}"
    );
    assert!(out.contains("/ opus"), "{out}");
}

#[tokio::test]
async fn outcomes_show_up_as_measurements_with_their_n_and_weak_lists_the_thin_rules() {
    let c = plain("route-measure").await;
    let mut last_claim = String::new();
    for i in 1..=5 {
        let track = format!("meas/s{i}");
        brief(&c, &track, "kind: build\nnovelty: settled", "crates/x/").await;
        let out = outcome(
            &c,
            &track,
            "sonnet",
            json!({"steps": 100 + i, "context_tokens": 200000, "wall_min": 30,
                   "exit_failures": if i == 2 { 1 } else { 0 }, "review_rounds": 1, "defects": 0}),
            &format!("step {i} went as the brief said"),
        )
        .await;
        let claim = common::id_in(&out[out.find("tests ").unwrap()..], "clm");
        assert!(
            out.contains(&format!("rule build-settled now measures {i} step(s)")),
            "{out}"
        );
        assert!(out.contains("(steps, n=1)"), "{out}");

        let weak = ok(&c, "recall", json!({"query": "weak"})).await;
        if i < 5 {
            assert!(out.contains("fewer than 5 runs"), "{out}");
            assert!(
                weak.contains(&claim) && weak.contains("rule build-settled:"),
                "step {i}: {weak}"
            );
        } else {
            assert!(!weak.contains(&claim), "five runs are not weak: {weak}");
        }
        last_claim = claim;
    }

    // The claim states how the rule has done, and its evidence is the measurements, each n=1.
    let node = ok(
        &c,
        "recall",
        json!({"query": "node", "node_id": last_claim}),
    )
    .await;
    assert!(node.contains("4 of 5 steps passed first time"), "{node}");
    let evidence = ok(
        &c,
        "recall",
        json!({"query": "evidence", "node_id": last_claim}),
    )
    .await;
    // The newest claim is measured by the newest step alone; the earlier
    // steps' measurements hang on the claims it supersedes.
    assert!(evidence.contains("steps = 105 steps (n=1)"), "{evidence}");
    assert!(!evidence.contains("steps = 104 steps"), "{evidence}");
    assert!(
        !evidence.contains("exit_failures = 1 failures"),
        "{evidence}"
    );

    // The next step's route quotes the sample.
    brief(&c, "meas/s6", "kind: build\nnovelty: settled", "crates/x/").await;
    let out = route(&c, "meas/s6").await;
    assert!(
        out.contains("past outcomes: 4 of 5 steps passed first time"),
        "{out}"
    );
    assert!(!out.contains("weak"), "{out}");
}

#[tokio::test]
async fn a_pinned_project_routes_to_its_pin_except_its_kinds_and_still_records() {
    let dir = tempfile::tempdir().expect("a directory");
    std::fs::write(
        dir.path().join("route-pin.toml"),
        "version = 1\nbecause = \"dec-pin\"\n[pin]\nharness = \"claude-code\"\nmodel = \"opus\"\n\
         effort = \"high\"\nexcept = [\"search\", \"mechanical\"]\nbecause = \"the owner pinned Opus\"\n",
    )
    .unwrap();
    let c = client_for("route-pin", dir.path()).await;
    for (kind, model, rule) in [
        ("build", "opus", "pin"),
        ("docs", "opus", "pin"),
        ("verify", "opus", "pin"),
        ("search", "haiku", "search"),
        ("mechanical", "haiku", "mechanical"),
    ] {
        let track = format!("pin/{kind}");
        brief(
            &c,
            &track,
            &format!("kind: {kind}\nnovelty: settled\nsize: small"),
            "x/",
        )
        .await;
        let out = route(&c, &track).await;
        assert!(
            out.contains(&format!("/ {model}")) && out.contains(&format!(": {rule}")),
            "{kind}: {out}"
        );
    }
    let out = route(&c, "pin/build").await;
    assert!(
        out.contains("pinned to claude-code / opus") && out.contains("would have routed to sonnet"),
        "{out}"
    );

    // Outcomes are recorded all the same, against the pin.
    let out = outcome(&c, "pin/build", "opus", json!({"exit_failures": 0}), "fine").await;
    assert!(out.contains("rule pin now measures 1 step(s)"), "{out}");
}

#[tokio::test]
async fn a_malformed_project_table_is_refused_with_its_reason() {
    let dir = tempfile::tempdir().expect("a directory");
    std::fs::write(
        dir.path().join("route-bad.toml"),
        "version = 1\n[pin]\nharness=\"h\"\nmodel=\"m\"\nbecause=\"b\"\n[gate]\nkinds=[]\nchecks=[]\nbecause=\"b\"\n",
    )
    .unwrap();
    let c = client_for("route-bad", dir.path()).await;
    brief(&c, "bad/a", "kind: build\nnovelty: settled", "x/").await;
    let (out, failed) =
        common::call(&c, "recall", json!({"query": "route", "track": "bad/a"})).await;
    assert!(failed && out.contains("may not set [gate]"), "{out}");
}

#[tokio::test]
async fn an_outcome_without_its_configuration_or_track_is_refused_and_writes_nothing() {
    let c = plain("route-refuse").await;
    brief(&c, "ref/a", "kind: build\nnovelty: settled", "x/").await;
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "outcome", "track": "ref/a", "text": "fine", "config_values": {"model": "sonnet"}}),
    )
    .await;
    assert!(failed && out.contains("harness and model"), "{out}");
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "outcome", "track": "ref/never", "text": "fine",
               "config_values": {"harness": "claude-code", "model": "sonnet"}}),
    )
    .await;
    assert!(failed && out.contains("briefed"), "{out}");
    let (out, failed) = common::call(
        &c,
        "remember",
        json!({"kind": "outcome", "track": "ref/a", "text": "fine", "measures": {"Bad Name": 1},
               "config_values": {"harness": "claude-code", "model": "sonnet"}}),
    )
    .await;
    assert!(failed && out.contains("Bad Name"), "{out}");
}
