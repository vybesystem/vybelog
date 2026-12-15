//! `vybelog owed`, the binary's writes (docs/07 §4.2): add, take, wait, done,
//! close, replace and undo, each checked through the state the store derives.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use vybelog_core::EdgeType;
use vybelog_core::nodes::{Decision, DecisionStatus, Run, RunMark};
use vybelog_graph::GraphStore;
use vybelog_graph::owed::OwedState;
use vybelog_graph::pushes::PushState;

const PROJECT: &str = "owed-cli";

/// Run `vybelog owed <args>` for the test project; stdout, or a failure with
/// stderr.
fn owed(args: &[&str]) -> Result<String, String> {
    let url = format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    );
    let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .arg("owed")
        .args(args)
        .args(["--project", PROJECT])
        .env("VYBELOG_DOLT_URL", url)
        .output()
        .expect("run vybelog");
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

/// The `OW-<n>` an `add` printed.
fn added(out: &str) -> u32 {
    let at = out.find("OW-").expect("an id in the output");
    out[at + 3..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

async fn state(store: &GraphStore, n: u32, git: bool) -> OwedState {
    store
        .owed_item(PROJECT, n, git)
        .await
        .unwrap()
        .expect("the item exists")
        .state
}

#[tokio::test]
async fn the_cli_records_takes_discharges_and_undoes() {
    let store = common::store().await;

    let a = added(
        &owed(&[
            "add",
            "cli: a gap in crate-a",
            "--area",
            "crate-a",
            "--trigger",
            "with the next schema change",
        ])
        .unwrap(),
    );
    let b = added(&owed(&["add", "cli: a narrow gap", "--area", "crate-b"]).unwrap());
    let c = added(&owed(&["add", "cli: a gap the user keeps"]).unwrap());
    let again = owed(&[
        "add",
        "cli: a gap in crate-a",
        "--area",
        "crate-a",
        "--trigger",
        "with the next schema change",
    ])
    .unwrap();
    assert_eq!(added(&again), a, "{again}");
    assert!(again.contains("already"), "{again}");
    let item = store.owed_item(PROJECT, a, false).await.unwrap().unwrap();
    assert_eq!(item.areas, vec!["crate-a".to_owned()]);
    assert_eq!(item.trigger.as_deref(), Some("with the next schema change"));

    // A track's brief takes it.
    let brief = store
        .put_decision(&Decision {
            text: "cli: brief of cli-t".into(),
            rationale: "owed cli test".into(),
            status: DecisionStatus::Accepted,
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: "2026-01-01T00:00:00Z".into(),
            ended: None,
            image: "owed-cli-test".into(),
            host: "host".into(),
            project: Some(PROJECT.into()),
            track: Some("cli-t".into()),
            mark: Some(RunMark::Brief),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &brief, &run, None)
        .await
        .unwrap();
    let out = owed(&["take", &format!("OW-{a}"), "--track", "cli-t"]).unwrap();
    assert!(out.contains(&format!("OW-{a}")), "{out}");
    assert_eq!(
        state(&store, a, false).await,
        OwedState::OnTrack {
            tracks: vec!["cli-t".into()]
        }
    );
    let refused = owed(&["take", &format!("OW-{a}"), "--track", "no-such-track"]).unwrap_err();
    assert!(refused.contains("no-such-track"), "{refused}");

    // It waits on a question put to the user, then on nothing.
    owed(&[
        "wait",
        &format!("OW-{b}"),
        "--ask",
        "cli: will the user open the account?",
    ])
    .unwrap();
    assert!(matches!(
        state(&store, b, false).await,
        OwedState::Waiting { .. }
    ));
    owed(&[
        "undo",
        &format!("OW-{b}"),
        "--edge",
        "waits-on",
        "--reason",
        "the wait was a mistake",
    ])
    .unwrap();
    assert_eq!(state(&store, b, false).await, OwedState::Open);

    // Done in a commit, not yet pushed.
    let root = tempfile::tempdir().unwrap();
    let work = repo(root.path(), "crate-a");
    let sha = commit(&work, "the fix");
    let repo_arg = work.to_string_lossy().into_owned();
    owed(&[
        "done",
        &format!("OW-{a}"),
        "--repo",
        &repo_arg,
        "--commit",
        &sha,
        "the receipt is kept",
    ])
    .unwrap();
    match state(&store, a, true).await {
        OwedState::Done { pushed, commit, .. } => {
            assert_eq!(commit.map(|c| c.commit), Some(sha.clone()));
            assert_eq!(pushed, Some(PushState::Pending));
        }
        other => panic!("not done: {other:?}"),
    }
    // Undone: the discharge is voided, and the item is back on its track.
    owed(&[
        "undo",
        &format!("OW-{a}"),
        "--edge",
        "discharge",
        "--reason",
        "the fix was reverted",
    ])
    .unwrap();
    assert!(matches!(
        state(&store, a, false).await,
        OwedState::OnTrack { .. }
    ));

    // Closed without a build, and a replacement.
    owed(&[
        "close",
        &format!("OW-{c}"),
        "--reason",
        "the user kept the gap",
    ])
    .unwrap();
    assert!(matches!(
        state(&store, c, false).await,
        OwedState::Closed { .. }
    ));
    let wide = added(&owed(&["add", "cli: the wider gap"]).unwrap());
    owed(&[
        "replace",
        &format!("OW-{b}"),
        "--by",
        &format!("OW-{wide}"),
        "--reason",
        "merged into the wider item",
    ])
    .unwrap();
    assert_eq!(
        state(&store, b, false).await,
        OwedState::Replaced {
            by: vec![wide],
            reason: Some("merged into the wider item".into())
        }
    );

    // An id that names nothing is refused, saying so.
    let refused = owed(&["close", "OW-9999", "--reason", "nothing"]).unwrap_err();
    assert!(refused.contains("OW-9999"), "{refused}");

    // The reads: the list of what is still owed, one item in full, the counts.
    let list = owed(&["list"]).unwrap();
    assert!(list.contains(&format!("OW-{wide} [open]")), "{list}");
    assert!(
        !list.contains(&format!("OW-{c} [")),
        "a closed item is not owed:\n{list}"
    );
    let closed = owed(&["list", "closed"]).unwrap();
    assert!(closed.contains(&format!("OW-{c} [closed]")), "{closed}");
    let show = owed(&["show", &format!("OW-{c}")]).unwrap();
    assert!(
        show.contains("closed by") && show.contains("the user kept the gap"),
        "{show}"
    );
    let counts = owed(&["counts"]).unwrap();
    assert!(
        counts.contains("1 closed") && counts.contains("1 replaced"),
        "{counts}"
    );

    // The session-start briefing gives the counts.
    let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["context", "--project", PROJECT])
        .env(
            "VYBELOG_DOLT_URL",
            format!(
                "{}/vybelog_test_{}",
                common::base_url(),
                env!("CARGO_CRATE_NAME")
            ),
        )
        .output()
        .unwrap();
    let briefing = String::from_utf8_lossy(&out.stdout);
    assert!(
        briefing.contains("OWED: owed in project owed-cli"),
        "{briefing}"
    );
    assert!(
        !briefing.contains("nothing unresolved"),
        "the hook would drop it:\n{briefing}"
    );
}

/// `vybelog owed import` and `export`: the dry run reports and writes
/// nothing; the real run refuses unclassified rows unless told; the export
/// lists the items by state.
#[tokio::test]
async fn the_cli_imports_and_exports_a_register() {
    let _store = common::store().await;
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/owed_register.md"
    );
    let run = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
            .arg("owed")
            .args(args)
            .args(["--project", "owed-cli-import"])
            .env(
                "VYBELOG_DOLT_URL",
                format!(
                    "{}/vybelog_test_{}",
                    common::base_url(),
                    env!("CARGO_CRATE_NAME")
                ),
            )
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (ok, dry) = run(&["import", fixture, "--dry-run", "--areas", "crate-a,crate-b"]);
    assert!(
        ok && dry.contains("dry run") && dry.contains("OW-16"),
        "{dry}"
    );
    let (ok, refused) = run(&["import", fixture]);
    assert!(!ok && refused.contains("REFUSED"), "{refused}");
    let (ok, done) = run(&["import", fixture, "--unclassified", "open"]);
    assert!(ok && done.contains("written: 32"), "{done}");
    let (ok, md) = run(&["export", "--markdown", "--no-git"]);
    assert!(
        ok && md.contains("## Done") && md.contains("| OW-1 |"),
        "{md}"
    );
}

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

fn commit(work: &Path, what: &str) -> String {
    std::fs::write(work.join("f.txt"), format!("{what}\n")).unwrap();
    git(work, &["add", "f.txt"]);
    git(work, &["commit", "-q", "-m", what]);
    git(work, &["rev-parse", "HEAD"])
}
