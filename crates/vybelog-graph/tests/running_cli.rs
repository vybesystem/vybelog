//! `vybelog running`, the binary (docs/06 §6.3, §6.5). No database: entries
//! carry no track, so nothing asks the graph. `sleep` children stand in for
//! every process.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn vybelog(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .arg("running")
        .args(args)
        .env("VYBELOG_RUNNING_DIR", dir.join("running"))
        .env("VYBELOG_LOCK_DIR", dir.join("locks"))
        // Nothing here may reach a database.
        .env("VYBELOG_DOLT_URL", "mysql://root@127.0.0.1:1")
        .output()
        .expect("run vybelog")
}

fn text(o: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

struct Kill(Child);
impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn entries(dir: &Path) -> Vec<serde_json::Value> {
    let Ok(rd) = std::fs::read_dir(dir.join("running")) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|f| f.file_name().to_string_lossy().ends_with(".json"))
        .map(|f| serde_json::from_slice(&std::fs::read(f.path()).expect("read")).expect("json"))
        .collect()
}

#[test]
fn add_records_echoes_and_lists_then_forget() {
    let dir = tempfile::tempdir().expect("dir");
    let sleeper = Kill(Command::new("sleep").arg("302").spawn().expect("sleep"));
    let pid = sleeper.0.id().to_string();

    let out = vybelog(
        dir.path(),
        &[
            "add",
            "--pid",
            &pid,
            "--purpose",
            "S3 node",
            "--holds",
            "3900,/tmp/g",
        ],
    );
    let said = text(&out);
    assert!(out.status.success(), "{said}");
    assert!(
        said.contains("sleep 302"),
        "echoes the command line: {said}"
    );
    assert!(said.contains(&format!("stop: kill {pid}")), "{said}");

    let listed = text(&vybelog(dir.path(), &[]));
    assert!(listed.contains("live"), "{listed}");
    assert!(listed.contains("S3 node"), "{listed}");
    assert!(listed.contains("holds 3900,/tmp/g"), "{listed}");

    let id = entries(dir.path())[0]["id"]
        .as_str()
        .expect("id")
        .to_owned();
    let gone = text(&vybelog(dir.path(), &["forget", &id]));
    assert!(gone.contains("forgot"), "{gone}");
    assert!(text(&vybelog(dir.path(), &["list"])).contains("nothing recorded"));
}

#[test]
fn add_refuses_a_pid_that_does_not_exist() {
    let dir = tempfile::tempdir().expect("dir");
    let out = vybelog(
        dir.path(),
        &["add", "--pid", "2000000000", "--purpose", "ghost"],
    );
    assert!(!out.status.success());
    assert!(text(&out).contains("no live process"), "{}", text(&out));
    assert!(entries(dir.path()).is_empty());
}

#[test]
fn start_records_the_pid_it_execs_as() {
    let dir = tempfile::tempdir().expect("dir");
    let child = Command::new(env!("CARGO_BIN_EXE_vybelog"))
        .args([
            "running",
            "start",
            "--purpose",
            "exec test",
            "--",
            "sleep",
            "303",
        ])
        .env("VYBELOG_RUNNING_DIR", dir.path().join("running"))
        .env("VYBELOG_LOCK_DIR", dir.path().join("locks"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn");
    let child = Kill(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    let entry = loop {
        if let Some(e) = entries(dir.path()).into_iter().next() {
            break e;
        }
        assert!(Instant::now() < deadline, "nothing recorded");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(entry["pid"].as_u64(), Some(u64::from(child.0.id())));
    // After exec the same pid is the `sleep` process, with the start time recorded.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let cmd = std::fs::read(format!("/proc/{}/cmdline", child.0.id())).unwrap_or_default();
        if String::from_utf8_lossy(&cmd).starts_with("sleep") {
            break;
        }
        assert!(Instant::now() < deadline, "never became sleep");
        std::thread::sleep(Duration::from_millis(20));
    }
    let listed = text(&vybelog(dir.path(), &[]));
    assert!(
        listed.contains("live") && listed.contains("exec test"),
        "{listed}"
    );
    assert_eq!(entry["cmdline"].as_str(), Some("sleep 303"));
}

#[test]
fn subagent_stop_orphans_what_the_agent_left_and_the_list_shows_its_stop_command() {
    use std::io::Write;
    let dir = tempfile::tempdir().expect("dir");
    let sleeper = Kill(Command::new("sleep").arg("304").spawn().expect("sleep"));
    let pid = sleeper.0.id().to_string();
    let out = vybelog(
        dir.path(),
        &[
            "add",
            "--pid",
            &pid,
            "--purpose",
            "left behind",
            "--agent",
            "builder@c07",
        ],
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(text(&vybelog(dir.path(), &[])).contains(" live "));

    let stop = |input: &str| {
        let mut hook = Command::new(env!("CARGO_BIN_EXE_vybelog"))
            .args(["hook", "subagent-stop"])
            .env("VYBELOG_RUNNING_DIR", dir.path().join("running"))
            .env("VYBELOG_LOCK_DIR", dir.path().join("locks"))
            .stdin(Stdio::piped())
            .spawn()
            .expect("hook");
        hook.stdin
            .take()
            .expect("stdin")
            .write_all(input.as_bytes())
            .expect("write");
        assert!(hook.wait().expect("wait").success());
    };
    // Another agent ending changes nothing.
    stop(r#"{"agent_id":"zzz9","agent_type":"builder"}"#);
    assert!(text(&vybelog(dir.path(), &[])).contains(" live "));
    stop(r#"{"agent_id":"c07","agent_type":"builder"}"#);
    let listed = text(&vybelog(dir.path(), &[]));
    assert!(listed.contains("ORPHANED"), "{listed}");
    assert!(listed.contains("coordinator stops"), "{listed}");
    assert!(listed.contains(&format!("kill {pid}")), "{listed}");
}

/// A reader in another pid namespace used to stamp every live entry dead (and,
/// six hours on, prune it). Run for real inside a fresh namespace, `vybelog
/// running` must call the entry unknown and leave the file as it was. Skipped
/// where `unshare` cannot make a pid namespace.
#[test]
fn a_reader_in_another_pid_namespace_calls_a_live_entry_unknown_not_dead() {
    let unshare = |args: &[&str], dir: &Path| {
        let mut c = Command::new("unshare");
        c.args([
            "--user",
            "--map-root-user",
            "--pid",
            "--fork",
            "--mount-proc",
        ])
        .args(args)
        .env("VYBELOG_RUNNING_DIR", dir.join("running"))
        .env("VYBELOG_LOCK_DIR", dir.join("locks"))
        .env("VYBELOG_DOLT_URL", "mysql://root@127.0.0.1:1")
        .stdin(Stdio::null());
        c
    };
    let dir = tempfile::tempdir().expect("dir");
    if !unshare(&["true"], dir.path())
        .status()
        .is_ok_and(|s| s.success())
    {
        eprintln!("skipped: this environment cannot make a pid namespace");
        return;
    }
    let sleeper = Kill(Command::new("sleep").arg("303").spawn().expect("sleep"));
    let pid = sleeper.0.id().to_string();
    let added = vybelog(dir.path(), &["add", "--pid", &pid, "--purpose", "S3 node"]);
    assert!(added.status.success(), "{}", text(&added));
    assert!(
        entries(dir.path())[0]["pidns"].is_u64(),
        "namespace recorded"
    );

    let out = unshare(
        &[env!("CARGO_BIN_EXE_vybelog"), "running", "--all"],
        dir.path(),
    )
    .output()
    .expect("running in a namespace");
    let said = text(&out);
    assert!(said.contains("unknown"), "{said}");
    assert!(!said.contains(" dead "), "{said}");
    assert!(
        entries(dir.path())[0].get("dead_since").is_none(),
        "a live entry was stamped dead from another namespace"
    );
    // From the namespace it was recorded in, it is live.
    assert!(text(&vybelog(dir.path(), &[])).contains(" live "));
}
