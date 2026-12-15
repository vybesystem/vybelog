//! `vybelog pushes`, the binary: the same list as `recall(query="pushes")`,
//! state read from a temporary repository with a local bare upstream.

mod common;

use std::path::Path;
use std::process::Command;

use vybelog_core::edge::EdgeType;
use vybelog_core::node::ClaimKind;
use vybelog_core::nodes::*;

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
        .output()
        .expect("git runs");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn cli(args: &[&str]) -> String {
    let url = format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    );
    let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .arg("pushes")
        .args(args)
        .env("VYBELOG_DOLT_URL", url)
        .output()
        .expect("run vybelog");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test]
async fn the_cli_lists_what_git_says_is_not_pushed() {
    let store = common::store().await;
    let root = tempfile::tempdir().unwrap();
    let bare = root.path().join("up.git");
    let work = root.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    git(
        root.path(),
        &[
            "init",
            "-q",
            "--bare",
            "--initial-branch=main",
            bare.to_str().unwrap(),
        ],
    );
    git(&work, &["init", "-q", "--initial-branch=main"]);
    std::fs::write(work.join("f"), "1").unwrap();
    git(&work, &["add", "f"]);
    git(&work, &["commit", "-q", "-m", "one"]);
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&work, &["push", "-q", "-u", "origin", "main"]);
    std::fs::write(work.join("f"), "2").unwrap();
    git(&work, &["commit", "-q", "-am", "two"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    let work = work.canonicalize().unwrap();

    let cfg = store
        .put_config(&Config {
            name: "push work".into(),
            values: vec![
                ("repo".into(), work.display().to_string()),
                ("branch".into(), "main".into()),
                ("commit".into(), commit.clone()),
            ],
        })
        .await
        .unwrap();
    let claim = store
        .put_claim(&Claim {
            text: "READY TO PUSH work".into(),
            kind: ClaimKind::Finding,
            status: ClaimStatus::Active,
            config_id: cfg,
            confidence: Confidence {
                n: None,
                metric: None,
                value: None,
                sigma: None,
                method: Some("cargo test (3 ok)".into()),
            },
        })
        .await
        .unwrap();
    let agent = store
        .put_agent(&Agent {
            name: "pusher".into(),
            capabilities: vec![],
        })
        .await
        .unwrap();
    let run = store
        .put_run(&Run {
            started: "2026-10-29T10:00:00+00:00".into(),
            ended: None,
            image: "pushes_cli".into(),
            host: "pushes-cli".into(),
            project: None,
            track: Some("cli-pushes".into()),
            mark: Some(RunMark::Push),
        })
        .await
        .unwrap();
    store
        .link(EdgeType::RanAs, &run, &agent, None)
        .await
        .unwrap();
    store
        .link(EdgeType::ProducedBy, &claim, &run, None)
        .await
        .unwrap();

    let out = cli(&["--track", "cli-pushes"]);
    assert!(out.starts_with("1 ready to push"), "{out}");
    assert!(out.contains(work.to_str().unwrap()), "{out}");
    assert!(out.contains(&format!("@{}", &commit[..7])), "{out}");
    assert!(out.contains("cargo test (3 ok)"), "{out}");
    assert!(out.contains("by pusher on cli-pushes"), "{out}");

    git(&work, &["push", "-q", "origin", "main"]);
    let out = cli(&["--track", "cli-pushes"]);
    assert!(out.contains("nothing is waiting"), "{out}");
    assert!(out.contains("1 already on their upstream"), "{out}");
}
