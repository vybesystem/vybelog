//! The lock table changing under live holders (docs/08 §5.2), and the default
//! lock directory (§5.1), through `vybelog lock`.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn vybelog(env: &[(&str, &Path)], args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_vybelog"));
    // The test's own directories only: never the machine's lock directory.
    c.env_remove("VYBELOG_LOCK_DIR")
        .env_remove("XDG_STATE_HOME");
    for (k, v) in env {
        c.env(k, v);
    }
    c.args(args).env("VYBELOG_AGENT_NAME", "lock-table-test");
    c
}

fn run(env: &[(&str, &Path)], args: &[&str]) -> Output {
    vybelog(env, args).output().expect("run vybelog")
}

/// A `lock run` holding `lock` for `secs`, in the background.
fn holder(env: &[(&str, &Path)], lock: &str, purpose: &str, secs: u32) -> Child {
    vybelog(
        env,
        &[
            "lock",
            "run",
            "--lock",
            lock,
            "--wait",
            "10",
            "--purpose",
            purpose,
            "--",
            "sleep",
            &secs.to_string(),
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .expect("start a holder")
}

/// End a `lock run` as a person would (it passes the signal on, and lets go).
fn end(mut child: Child) {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(child.id().to_string())
        .status();
    let _ = child.wait();
}

fn list(env: &[(&str, &Path)], name: &str) -> String {
    String::from_utf8_lossy(&run(env, &["lock", "list", name]).stdout).into_owned()
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Replace the table as the settings editor will: whole, by rename.
fn table(dir: &Path, capacity: u32) {
    let tmp = dir.join("resources.toml.tmp");
    std::fs::write(
        &tmp,
        format!("[vm]\ncapacity = {capacity}\nunit = \"guest\"\n"),
    )
    .unwrap();
    std::fs::rename(&tmp, dir.join("resources.toml")).unwrap();
}

#[test]
fn a_raise_reaches_a_request_already_queued() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("VYBELOG_LOCK_DIR", dir.path())];
    table(dir.path(), 3);
    let held: Vec<Child> = (0..3)
        .map(|i| holder(&env, "vm", &format!("holder {i}"), 30))
        .collect();
    until("three held", || {
        list(&env, "vm").contains("vm: 3 of 3 guest held")
    });

    let waiter = vybelog(
        &env,
        &[
            "lock",
            "run",
            "--lock",
            "vm",
            "--wait",
            "20",
            "--purpose",
            "queued before",
            "--",
            "true",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .unwrap();
    until("the waiter queued", || {
        list(&env, "vm").contains("queued before")
    });

    table(dir.path(), 5);
    let started = Instant::now();
    let out = waiter.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "the queued request was not granted after the raise"
    );
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    // And a fresh request is not stuck behind anything.
    let fresh = run(
        &env,
        &["lock", "run", "--lock", "vm", "--wait", "3", "--", "true"],
    );
    assert!(
        fresh.status.success(),
        "{}",
        String::from_utf8_lossy(&fresh.stderr)
    );
    held.into_iter().for_each(end);
}

#[test]
fn a_cut_shows_the_overrun_and_ends_a_wait_it_makes_impossible() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("VYBELOG_LOCK_DIR", dir.path())];
    table(dir.path(), 5);
    let held: Vec<Child> = (0..3)
        .map(|i| holder(&env, "vm", &format!("holder {i}"), 30))
        .collect();
    until("three held", || {
        list(&env, "vm").contains("vm: 3 of 5 guest held")
    });

    // A request for 4 waits (2 are free); a cut to 3 makes it one that can never be granted.
    let waiter = vybelog(
        &env,
        &[
            "lock",
            "run",
            "--lock",
            "vm=4",
            "--wait",
            "20",
            "--purpose",
            "too big after the cut",
            "--",
            "true",
        ],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
    until("the waiter queued", || {
        list(&env, "vm").contains("too big after the cut")
    });
    table(dir.path(), 2);
    let started = Instant::now();
    let out = waiter.wait_with_output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(err.contains("can never be granted"), "{err}");

    // Three held against a capacity of 2: said, not hidden.
    let shown = list(&env, "vm");
    assert!(shown.contains("vm: 3 of 2 guest held"), "{shown}");
    assert!(shown.contains("1 over"), "{shown}");
    let fresh = run(
        &env,
        &["lock", "run", "--lock", "vm", "--wait", "1", "--", "true"],
    );
    assert!(!fresh.status.success());
    held.into_iter().for_each(end);
}

#[test]
fn lock_check_parses_a_table_as_requests_will() {
    let dir = tempfile::tempdir().unwrap();
    let env = [("VYBELOG_LOCK_DIR", dir.path())];
    // No file: the built-in table, resolved for this machine.
    let out = run(&env, &["lock", "check"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("built-in"), "{text}");
    assert!(text.contains("memory: capacity 48 GB"), "{text}");
    assert!(text.contains("cpu:"), "{text}");

    let good = dir.path().join("good.toml");
    std::fs::write(&good, "[vm]\ncapacity = 6\nunit = \"guest\"\n").unwrap();
    let out = run(&env, &["lock", "check", good.to_str().unwrap()]);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("vm: capacity 6 guest"));

    let bad = dir.path().join("bad.toml");
    std::fs::write(&bad, "[vm]\ncapacity = 0\n").unwrap();
    let out = run(&env, &["lock", "check", bad.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("capacity 0"));
}

#[test]
fn the_default_directory_is_under_xdg_state_home() {
    let state = tempfile::tempdir().unwrap();
    let out = run(
        &[("XDG_STATE_HOME", state.path())],
        &["lock", "run", "--lock", "vm", "--wait", "1", "--", "true"],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(state.path().join("vybelog/locks").is_dir());
}
