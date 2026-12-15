//! docs/06 §7: the ready-to-push queue, over the wire, against temporary
//! repositories whose upstreams are local bare repositories.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use vybelog_graph::pushes::PushState;
use vybelog_mcp::GraphServer;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on `main` with one commit pushed to a bare upstream.
fn repo(root: &Path, name: &str) -> PathBuf {
    let bare = root.join(format!("{name}.git"));
    let work = root.join(name);
    std::fs::create_dir_all(&work).unwrap();
    git(
        root,
        &[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            bare.to_str().unwrap(),
        ],
    );
    git(&work, &["init", "-q", "--initial-branch=main"]);
    commit(&work, "base");
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    work.canonicalize().unwrap()
}

/// A new commit; its full hash.
fn commit(work: &Path, what: &str) -> String {
    std::fs::write(work.join("f.txt"), format!("{what}\n")).unwrap();
    git(work, &["add", "f.txt"]);
    git(work, &["commit", "-q", "-m", what]);
    git(work, &["rev-parse", "HEAD"])
}

struct World {
    client: rmcp::service::RunningService<rmcp::RoleClient, ()>,
    root: tempfile::TempDir,
}

async fn world(path: &str) -> World {
    let store = common::store().await;
    let base = common::serve(store.clone(), GraphServer::new(store, "pushes-tests")).await;
    World {
        client: common::client(&format!("{base}/mcp/{path}")).await,
        root: tempfile::tempdir().expect("temp dir"),
    }
}

impl World {
    /// Record a push entry; the entry's id.
    async fn push(
        &self,
        track: &str,
        repo: &Path,
        commit: &str,
        after: Option<&str>,
        checks: &str,
    ) -> String {
        let mut values = json!({"repo": repo, "branch": "main", "commit": commit});
        if let Some(a) = after {
            values["after"] = json!(a);
        }
        let (out, failed) = common::call(
            &self.client,
            "remember",
            json!({"kind": "push", "text": format!("READY TO PUSH {}", repo.display()),
                   "track": track, "config_values": values, "method": checks}),
        )
        .await;
        assert!(!failed, "{out}");
        common::id_in(&out, "clm")
    }

    async fn pushes(&self, track: &str) -> String {
        let (out, failed) = common::call(
            &self.client,
            "recall",
            json!({"query": "pushes", "track": track}),
        )
        .await;
        assert!(!failed, "{out}");
        out
    }
}

fn at(out: &str, needle: &str) -> usize {
    out.find(needle)
        .unwrap_or_else(|| panic!("{needle:?} not in:\n{out}"))
}

/// The acceptance test: the coordinator sees every pending push and its checks
/// in one bounded read, in an order that respects `after`; the state is git's.
#[tokio::test]
async fn one_bounded_read_lists_pending_pushes_in_a_safe_order() {
    let w = world("push-accept").await;
    let t = "push-accept";
    let models = repo(w.root.path(), "models");
    let platform = repo(w.root.path(), "platform");
    let service = repo(w.root.path(), "service");
    let (cm, cp, cb) = (
        commit(&models, "m1"),
        commit(&platform, "p1"),
        commit(&service, "b1"),
    );

    // Written first, so oldest: age alone would list it first.
    w.push(
        t,
        &service,
        &cb,
        Some("models, platform"),
        "cargo test (412 ok), clippy",
    )
    .await;
    w.push(t, &models, &cm, None, "cargo test (88 ok)").await;
    w.push(t, &platform, &cp, None, "gradle check").await;

    let out = w.pushes(t).await;
    assert!(out.starts_with("3 ready to push"), "{out}");
    let (m, p, b) = (
        at(&out, models.to_str().unwrap()),
        at(&out, platform.to_str().unwrap()),
        at(&out, service.to_str().unwrap()),
    );
    assert!(m < p && p < b, "models, platform, then service:\n{out}");
    for checks in [
        "cargo test (88 ok)",
        "gradle check",
        "cargo test (412 ok), clippy",
    ] {
        assert!(out.contains(checks), "{checks}: {out}");
    }
    assert!(
        out.contains("after: models (pending), platform (pending)"),
        "{out}"
    );
    assert!(out.contains("last fetch or push"), "{out}");
    assert!(out.len() < 6_000, "bounded: {}", out.len());

    // Pushed from a terminal, with no word to the graph: gone from the list.
    git(&models, &["push", "-q", "origin", "main"]);
    let out = w.pushes(t).await;
    assert!(out.starts_with("2 ready to push"), "{out}");
    assert!(out.contains("1 already on their upstream"), "{out}");
    assert!(!out.contains(models.to_str().unwrap()), "{out}");
    assert!(
        out.contains("after: models (clear), platform (pending)"),
        "service still waits on platform:\n{out}"
    );
}

#[tokio::test]
async fn a_cycle_is_reported_not_resolved() {
    let w = world("push-cycle").await;
    let t = "push-cycle";
    let a = repo(w.root.path(), "cyc-a");
    let b = repo(w.root.path(), "cyc-b");
    let (ca, cb) = (commit(&a, "a1"), commit(&b, "b1"));
    w.push(t, &a, &ca, Some("cyc-b"), "ok").await;
    w.push(t, &b, &cb, Some("cyc-a"), "ok").await;
    let out = w.pushes(t).await;
    assert_eq!(out.matches("CYCLE").count(), 2, "{out}");
    assert!(out.contains("reported, not resolved"), "{out}");
}

#[tokio::test]
async fn an_unreadable_repo_is_unknown_with_why() {
    let w = world("push-unknown").await;
    let t = "push-unknown";
    let r = repo(w.root.path(), "doomed");
    let c = commit(&r, "d1");
    w.push(t, &r, &c, None, "ok").await;
    std::fs::remove_dir_all(&r).unwrap();
    let out = w.pushes(t).await;
    assert!(out.contains("UNKNOWN: cannot read"), "{out}");
    assert!(out.starts_with("1 ready to push"), "{out}");
}

#[tokio::test]
async fn twenty_five_entries_are_capped_with_the_rest_withheld_by_id() {
    let w = world("push-cap").await;
    let t = "push-cap";
    let r = repo(w.root.path(), "busy");
    let mut ids = Vec::new();
    for i in 0..25 {
        let c = commit(&r, &format!("c{i}"));
        ids.push(w.push(t, &r, &c, None, "ok").await);
    }
    let out = w.pushes(t).await;
    assert!(out.starts_with("25 ready to push"), "{out}");
    let listed = ids
        .iter()
        .filter(|id| out.contains(&format!("{id}  ")))
        .count();
    assert!(listed <= 20, "{listed} listed:\n{out}");
    assert!(out.contains("withheld"), "{out}");
    for id in &ids {
        assert!(
            out.contains(id.as_str()),
            "every id is listed or withheld by id: {id}"
        );
    }
    assert!(out.len() < 8_000, "{}", out.len());
}

/// The ids of what a long queue withholds are named up to
/// a line, then counted, so the reply stays small however long the queue.
#[tokio::test]
async fn a_long_queue_names_a_few_withheld_ids_and_counts_the_rest() {
    let w = world("push-long").await;
    let t = "push-long";
    let r = repo(w.root.path(), "longer");
    for i in 0..70 {
        let c = commit(&r, &format!("c{i}"));
        w.push(t, &r, &c, None, "ok").await;
    }
    let out = w.pushes(t).await;
    assert!(out.starts_with("70 ready to push"), "{out}");
    let withheld = out
        .lines()
        .find(|l| l.starts_with("withheld, 50 not shown"))
        .unwrap_or_else(|| panic!("no account of what was left out:\n{out}"));
    assert!(withheld.contains("(+"), "{withheld}");
    assert!(withheld.len() < 600, "{} chars: {withheld}", withheld.len());
}

#[tokio::test]
async fn a_retracted_entry_is_not_listed_and_a_moved_branch_is_flagged() {
    let w = world("push-moved").await;
    let t = "push-moved";
    let r = repo(w.root.path(), "mover");
    let c1 = commit(&r, "x1");
    let stale = w.push(t, &r, &c1, None, "ok").await;
    commit(&r, "x2");
    commit(&r, "x3");
    let out = w.pushes(t).await;
    assert!(
        out.contains("MOVED: main has 2 newer commit(s) past it"),
        "{out}"
    );

    let (said, failed) = common::call(
        &w.client,
        "remember",
        json!({"kind": "claim", "text": "not pushing x1 on its own", "config_name": "push-withdrawn",
               "config_values": {"why": "superseded"}}),
    )
    .await;
    assert!(!failed, "{said}");
    let withdrawal = common::id_in(&said, "clm");
    let (said, failed) = common::call(
        &w.client,
        "link",
        json!({"edge": "retracts", "from": withdrawal, "to": stale, "reason": "pushed as part of x3"}),
    )
    .await;
    assert!(!failed, "{said}");
    let out = w.pushes(t).await;
    assert!(out.contains("nothing is waiting"), "{out}");
}

#[tokio::test]
async fn a_write_is_checked_against_the_repository() {
    let w = world("push-write").await;
    let r = repo(w.root.path(), "checked");
    let c = commit(&r, "y1");
    let tip = commit(&r, "y2");

    let wc = &w.client;
    let try_write = |values: serde_json::Value| async move {
        common::call(
            wc,
            "remember",
            json!({"kind": "push", "text": "ready", "track": "push-write", "config_values": values}),
        )
        .await
    };
    let (out, failed) = try_write(json!({"repo": r, "branch": "main"})).await;
    assert!(failed && out.contains("`commit` is missing"), "{out}");
    let (out, failed) =
        try_write(json!({"repo": w.root.path(), "branch": "main", "commit": c})).await;
    assert!(failed && out.contains("not a git repository"), "{out}");
    let (out, failed) = try_write(json!({"repo": r, "branch": "nope", "commit": c})).await;
    assert!(
        failed && out.contains("branch nope does not exist"),
        "{out}"
    );
    let (out, failed) =
        try_write(json!({"repo": r, "branch": "main", "commit": "deadbeefdead"})).await;
    assert!(failed && out.contains("does not resolve"), "{out}");
    let (out, failed) =
        try_write(json!({"repo": r, "branch": "main", "commit": "--upload-pack=x"})).await;
    assert!(failed && out.contains("not a hex commit id"), "{out}");

    // Not the tip: written, with a warning; the tip: no warning.
    let (out, failed) = try_write(json!({"repo": r, "branch": "main", "commit": &c[..10]})).await;
    assert!(!failed && out.contains("is not the tip of main"), "{out}");
    assert!(out.contains("track push-write (given)"), "{out}");
    assert!(out.contains("no `method`"), "{out}");
    let (out, failed) = try_write(json!({"repo": r, "branch": "main", "commit": tip})).await;
    assert!(!failed && !out.contains("not the tip"), "{out}");
}

/// The state machine, directly: no upstream is unknown, not pending.
#[test]
fn state_is_read_from_git() {
    let root = tempfile::tempdir().unwrap();
    let r = repo(root.path(), "s");
    let pushed = git(&r, &["rev-parse", "HEAD"]);
    let c2 = commit(&r, "s2");
    let soon = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let st = |c: &str| vybelog_graph::git::state(&r, "main", c, soon);
    assert_eq!(st(&pushed), PushState::Pushed);
    assert_eq!(st(&c2), PushState::Pending);
    commit(&r, "s3");
    assert_eq!(st(&c2), PushState::Moved { beyond: 1 });
    git(&r, &["branch", "side"]);
    assert!(matches!(
        vybelog_graph::git::state(&r, "side", &c2, soon),
        PushState::Unknown(w) if w.contains("no upstream")
    ));
    assert!(matches!(st("abcd1234"), PushState::Unknown(_)));
}
