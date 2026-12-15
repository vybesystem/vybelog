//! The owed trailers through the post-commit hook (docs/07 §6): a commit whose
//! message carries `Owed-Done: OW-<n>` discharges the item, with the commit as
//! its evidence; an `Owed:` trailer records a new item; an id that names no
//! item is reported and nothing is written for it.

mod common;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vybelog_graph::owed::{OwedDraft, OwedState};

/// The project directory's name is the project (`project_of`).
const PROJECT: &str = "owed-hook-proj";

fn url() -> String {
    format!(
        "{}/vybelog_test_{}",
        common::base_url(),
        env!("CARGO_CRATE_NAME")
    )
}

/// Run the post-commit hook as Claude Code would after a `git commit` in
/// `repo`, with this build's binary and the test database.
fn hook(project_dir: &Path, repo: &Path) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../hooks/vybelog-post-commit.sh");
    let port = common::base_url().rsplit(':').next().unwrap().to_owned();
    let mut child = Command::new("bash")
        .arg(script)
        .env("VYBELOG_BIN", env!("CARGO_BIN_EXE_vybelog"))
        .env("VYBELOG_DOLT_URL", url())
        .env("VYBELOG_DOLT_PORT", port)
        .env("CLAUDE_PROJECT_DIR", project_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run the hook");
    let payload = serde_json::json!({
        "tool_name": "Bash",
        "tool_input": {"command": "git commit -F msg"},
        "cwd": repo,
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    // The hook fails open: whatever happens, it exits 0 and says nothing.
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// `vybelog seed` of the last commit, as the hook runs it; its report.
fn seed(project_dir: &Path, repo: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args(["--dolt-url", &url(), "seed", "--limit", "1", "--repo"])
        .arg(repo)
        .arg("--project-dir")
        .arg(project_dir)
        .output()
        .expect("run seed");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test]
async fn trailers_discharge_and_record_owed_work_through_the_hook() {
    let store = common::store().await;
    let root = tempfile::tempdir().unwrap();
    let project_dir = root.path().join(PROJECT);
    std::fs::create_dir_all(&project_dir).unwrap();
    let work = repo(&project_dir, "crate-a");
    let rec = store
        .record_owed(
            PROJECT,
            &OwedDraft {
                text: "hook: the receipt is not kept".into(),
                areas: vec!["crate-a".into()],
                ..OwedDraft::default()
            },
        )
        .await
        .unwrap();

    // Owed-Done: the commit is the evidence, and git says it is not pushed.
    let sha = commit(
        &work,
        &format!(
            "Keep the receipt\n\nThe callback's receipt is kept.\n\nOwed-Done: OW-{}\n",
            rec.n
        ),
    );
    hook(&project_dir, &work);
    match store
        .owed_item(PROJECT, rec.n, true)
        .await
        .unwrap()
        .unwrap()
        .state
    {
        OwedState::Done { commit, pushed, .. } => {
            let commit = commit.expect("the discharge names its commit");
            assert_eq!(commit.commit, sha);
            assert_eq!(commit.branch, "main");
            assert_eq!(Path::new(&commit.repo), work.as_path());
            assert_eq!(pushed, Some(vybelog_graph::pushes::PushState::Pending));
        }
        other => panic!("not discharged by the trailer: {other:?}"),
    }

    // Owed: records a stopgap with its trigger, at the commit that accepts it.
    commit(
        &work,
        "Accept the shim\n\nOwed: drop the shim once the generator emits the field\nOwed-area: crate-a\nOwed-trigger: with the next generator change\n",
    );
    hook(&project_dir, &work);
    let items = store.owed_items(PROJECT, false).await.unwrap();
    let shim = items
        .iter()
        .find(|i| i.text == "drop the shim once the generator emits the field")
        .expect("the Owed: trailer recorded an item");
    assert_eq!(shim.areas, vec!["crate-a".to_owned()]);
    assert_eq!(
        shim.trigger.as_deref(),
        Some("with the next generator change")
    );
    assert_eq!(shim.state, OwedState::Open);

    // An id that names no item is reported, and nothing is written for it.
    let before = store.owed_items(PROJECT, false).await.unwrap().len();
    commit(&work, "Unrelated\n\nOwed-Done: OW-9999\n");
    let report = seed(&project_dir, &work);
    assert!(report.contains("OW-9999"), "{report}");
    assert!(report.contains("no owed item"), "{report}");
    let (written,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM `claim` WHERE `text` LIKE 'OW-9999 done%'")
            .fetch_one(store.pool())
            .await
            .unwrap();
    assert_eq!(
        written, 0,
        "a discharge was written for an item that does not exist"
    );
    assert_eq!(
        store.owed_items(PROJECT, false).await.unwrap().len(),
        before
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
    let bare = root.join(format!(".{name}.git"));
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

/// Commit a change with `message`; the full hash.
fn commit(work: &Path, message: &str) -> String {
    let n = std::fs::read_to_string(work.join("f.txt")).map_or(0, |s| s.len());
    std::fs::write(work.join("f.txt"), format!("{}x\n", "x".repeat(n))).unwrap();
    std::fs::write(work.join(".git").join("msg"), message).unwrap();
    git(work, &["add", "f.txt"]);
    git(work, &["commit", "-q", "-F", ".git/msg"]);
    git(work, &["rev-parse", "HEAD"])
}
