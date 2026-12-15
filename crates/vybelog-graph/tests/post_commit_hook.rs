//! `vybelog hook post-commit` (docs/08 §3.5): the post-commit hook's logic, in
//! Rust, for Claude Code's hook JSON and for the opencode plugin's. Which
//! repository a commit was made in is found from the evidence, a HEAD that
//! moved in the last two minutes, among where the command ran, the project
//! directory and the repositories directly inside it.

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use serde_json::json;
use vybelog_graph::hook::commit_repos;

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

/// A repository `root/name` with one commit, its HEAD moved just now.
fn repo(root: &Path, name: &str) -> PathBuf {
    let work = root.join(name);
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "--initial-branch=main"]);
    commit(&work, "base");
    work.canonicalize().unwrap()
}

fn commit(work: &Path, message: &str) {
    let n = std::fs::read_to_string(work.join("f.txt")).map_or(0, |s| s.len());
    std::fs::write(work.join("f.txt"), format!("{}x\n", "x".repeat(n))).unwrap();
    std::fs::write(work.join(".git").join("msg"), message).unwrap();
    git(work, &["add", "f.txt"]);
    git(work, &["commit", "-q", "-F", ".git/msg"]);
}

/// Make the repository's HEAD look as if it last moved `ago`.
fn age(work: &Path, ago: Duration) {
    let log = work.join(".git/logs/HEAD");
    std::fs::File::options()
        .write(true)
        .open(&log)
        .unwrap()
        .set_modified(SystemTime::now() - ago)
        .unwrap();
}

fn opencode(command: &str, cwd: &Path, project_dir: &Path) -> serde_json::Value {
    json!({"command": command, "cwd": cwd, "project_dir": project_dir})
}

#[test]
fn the_repository_whose_head_just_moved_is_seeded_and_a_stale_one_is_not() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("proj");
    let a = repo(&project, "crate-a");
    let b = repo(&project, "crate-b");
    age(&b, Duration::from_secs(600));

    let found = commit_repos(
        &opencode("git commit -m x", &a, &project),
        None,
        SystemTime::now(),
    )
    .expect("a commit command");
    assert_eq!(found.repos, vec![a.clone()]);
    assert_eq!(found.project_dir, project);

    // From a directory that is no repository, the project's own repositories
    // are looked at: the fresh one is found, the stale one is not.
    let found = commit_repos(
        &opencode("cd crate-a && git commit -m y", &project, &project),
        None,
        SystemTime::now(),
    )
    .unwrap();
    assert_eq!(found.repos, vec![a]);
}

#[test]
fn a_command_that_makes_no_commit_seeds_nothing() {
    let root = tempfile::tempdir().unwrap();
    let a = repo(root.path(), "crate-a");
    for command in ["git log -1", "git status", "cargo test"] {
        assert!(
            commit_repos(&opencode(command, &a, root.path()), None, SystemTime::now()).is_none(),
            "{command}"
        );
    }
    // Claude Code's hook JSON for another tool is not a commit either.
    let other = json!({"tool_name": "Read", "tool_input": {"command": "git commit"}, "cwd": a});
    assert!(commit_repos(&other, None, SystemTime::now()).is_none());
}

#[test]
fn claude_codes_hook_json_names_its_project_directory_by_the_environment() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("proj");
    let a = repo(&project, "crate-a");
    let sub = a.join("src");
    std::fs::create_dir_all(&sub).unwrap();
    let payload =
        json!({"tool_name": "Bash", "tool_input": {"command": "git commit -F msg"}, "cwd": sub});
    let found = commit_repos(&payload, Some(&project), SystemTime::now()).unwrap();
    // The checkout is found once, from its subdirectory and from the project.
    assert_eq!(found.repos, vec![a]);
    assert_eq!(found.project_dir, project);
}

fn url() -> String {
    format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    )
}

#[tokio::test]
async fn the_opencode_plugins_json_seeds_the_commit_it_made() {
    let store = common::store().await;
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("oc-post-commit");
    let a = repo(&project, "crate-a");
    commit(
        &a,
        "Accept the shim\n\nOwed: drop the opencode shim once the API has it\nOwed-area: crate-a\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["--dolt-url", &url(), "hook", "post-commit"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the hook");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            opencode("git commit -F .git/msg", &a, &project)
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "a hook says nothing: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let items = store.owed_items("oc-post-commit", false).await.unwrap();
    assert!(
        items
            .iter()
            .any(|i| i.text == "drop the opencode shim once the API has it"),
        "{items:?}"
    );
}
