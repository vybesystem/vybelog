//! A holder too slow to start is ended with the request that gave up on it: a
//! caller told "nothing was taken" must not find a lock held for
//! nobody afterwards. A stand-in script sleeps before it becomes the real holder.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use vybelog_lock::hold::{self, Answer, Request};
use vybelog_lock::{LockManager, ProcIdentity};

const HOLDER: &str = env!("CARGO_BIN_EXE_vybelog-holder");
const RESOURCES: &str = "[memory]\ncapacity = 48\nunit = \"GB\"\n";

/// A stand-in holder that sleeps `delay` seconds before it becomes the real one.
fn slow_holder(dir: &Path, delay: &str) -> PathBuf {
    let exe = dir.join(format!("slow-holder-{delay}.sh"));
    write_script(
        &exe,
        &format!("#!/bin/sh\nsleep {delay}\nexec {HOLDER} \"$@\"\n"),
    );
    exe
}

/// Write an executable script through a child process, so that no thread of
/// this test process ever holds it open for writing. Written in-process, a
/// sibling test thread that forks in that instant keeps the write descriptor
/// until its own exec, and executing the script then fails with ETXTBSY
/// ("Text file busy"), which once failed a run of these tests.
fn write_script(path: &Path, body: &str) {
    use std::io::Write as _;
    let mut child = Command::new("sh")
        .arg("-c")
        .arg("cat > \"$1\" && chmod 755 \"$1\"")
        .arg("sh")
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("sh");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(body.as_bytes())
        .expect("script");
    assert!(
        child.wait().expect("sh").success(),
        "writing {}",
        path.display()
    );
}

/// Processes whose command line carries `needle`, whatever they have become.
fn processes_carrying(needle: &str) -> Vec<u32> {
    let me = std::process::id();
    std::fs::read_dir("/proc")
        .expect("/proc")
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| *pid != me)
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|raw| String::from_utf8_lossy(&raw).contains(needle))
        })
        .collect()
}

struct World {
    dir: tempfile::TempDir,
    mgr: LockManager,
    harness: Child,
    identity: ProcIdentity,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("resources.toml"), RESOURCES).expect("resources");
        let mgr = LockManager::with_dir(dir.path()).expect("manager");
        let harness = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep");
        let identity =
            ProcIdentity::of(i32::try_from(harness.id()).expect("pid")).expect("identity");
        Self {
            dir,
            mgr,
            harness,
            identity,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn req(&self, weight: u32, agent: &str) -> Request {
        Request {
            name: "memory".to_owned(),
            weight,
            min: None,
            expect_min: None,
            wait_s: 0,
            agent: agent.to_owned(),
            track: Some("t".to_owned()),
            purpose: format!("{agent} test"),
            harness: Some(self.identity.clone()),
            ttl_s: None,
        }
    }

    fn owner_files(&self) -> Vec<String> {
        std::fs::read_dir(self.path())
            .expect("dir")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.contains(".owner"))
            .collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for row in hold::rows(self.path()) {
            hold::withdraw(self.path(), &row.record);
        }
        let _ = self.harness.kill();
        let _ = self.harness.wait();
    }
}

#[test]
fn a_holder_too_slow_to_start_is_ended_and_leaves_nothing() {
    let w = World::new();
    let slow = slow_holder(w.path(), "1");

    let started = Instant::now();
    let err = hold::request_within(&slow, &w.mgr, &w.req(40, "A"), Duration::from_millis(300))
        .expect_err("the holder did not start in time");
    assert!(err.contains("nothing was taken"), "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "gave up promptly"
    );

    // Well past the moment the holder would have started: nothing arrives late.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(hold::rows(w.path()).is_empty(), "no record remains");
    assert!(w.owner_files().is_empty(), "{:?}", w.owner_files());
    let dir = w.path().to_string_lossy().into_owned();
    assert!(
        processes_carrying(&dir).is_empty(),
        "no holder process survives"
    );

    // Someone else takes the whole of it at once.
    match hold::request(&PathBuf::from(HOLDER), &w.mgr, &w.req(48, "B")) {
        Ok(Answer::Granted(rec)) => assert_eq!(rec.slots.len(), 48),
        other => panic!("expected granted, got {other:?}"),
    }
}

#[test]
fn a_holder_starting_at_the_moment_of_the_timeout_is_never_refused_and_holding() {
    let w = World::new();
    for delay in ["0.20", "0.23", "0.26", "0.29", "0.32", "0.35"] {
        let slow = slow_holder(w.path(), delay);
        let answer =
            hold::request_within(&slow, &w.mgr, &w.req(48, "A"), Duration::from_millis(280));
        if let Ok(Answer::Granted(rec)) = &answer {
            hold::withdraw(w.path(), rec);
        } else {
            // Told nothing was taken: then nothing is held, now or later.
            answer.expect_err("not granted, so refused as not started");
            std::thread::sleep(Duration::from_millis(400));
            assert!(hold::rows(w.path()).is_empty(), "delay {delay}");
        }
        // Either way the whole of it is free for the next asker at once.
        match hold::request(&PathBuf::from(HOLDER), &w.mgr, &w.req(48, "B")) {
            Ok(Answer::Granted(rec)) => {
                hold::withdraw(w.path(), &rec);
            }
            other => panic!("delay {delay}: expected granted, got {other:?}"),
        }
    }
}
