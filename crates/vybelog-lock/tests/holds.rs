//! Counted and weighted holdings (docs/06 §5.5). `sleep` children stand in for
//! harnesses; no memory is allocated and nothing is started.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use vybelog_lock::hold::{self, Answer, Request, Status};
use vybelog_lock::{LockManager, ProcIdentity};

const HOLDER: &str = env!("CARGO_BIN_EXE_vybelog-holder");

struct World {
    dir: TempDir,
    mgr: LockManager,
    children: Vec<Child>,
}

impl World {
    fn new(resources: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("resources.toml"), resources).expect("resources");
        let mgr = LockManager::with_dir(dir.path()).expect("manager");
        Self {
            dir,
            mgr,
            children: Vec::new(),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// A stand-in for a harness: a process that does nothing.
    fn harness(&mut self) -> (usize, ProcIdentity) {
        let child = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep");
        let id = ProcIdentity::of(i32::try_from(child.id()).expect("pid")).expect("identity");
        self.children.push(child);
        (self.children.len() - 1, id)
    }

    fn req(&self, name: &str, weight: u32, wait_s: u64, agent: &str, h: &ProcIdentity) -> Request {
        Request {
            name: name.to_owned(),
            weight,
            min: None,
            expect_min: None,
            wait_s,
            agent: agent.to_owned(),
            track: Some("t".to_owned()),
            purpose: format!("{agent} test"),
            harness: Some(h.clone()),
            ttl_s: None,
        }
    }

    fn ask(&self, req: &Request) -> Result<Answer, String> {
        hold::request(&PathBuf::from(HOLDER), &self.mgr, req)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for row in hold::rows(self.path()) {
            hold::withdraw(self.path(), &row.record);
        }
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

const MEMORY: &str = "[memory]\ncapacity = 48\nunit = \"GB\"\n[vm]\ncapacity = 2\n";

fn granted(a: Result<Answer, String>) -> hold::HoldRecord {
    match a {
        Ok(Answer::Granted(r)) => *r,
        other => panic!("expected granted, got {other:?}"),
    }
}

fn waiting(a: Result<Answer, String>) -> hold::HoldRecord {
    match a {
        Ok(Answer::Waiting(r)) => *r,
        other => panic!("expected waiting, got {other:?}"),
    }
}

#[test]
fn two_agents_asking_for_more_than_the_capacity_are_serialised() {
    let mut w = World::new(MEMORY);
    let (_, ha) = w.harness();
    let (_, hb) = w.harness();

    let a = granted(w.ask(&w.req("memory", 26, 5, "A", &ha)));
    assert_eq!(a.slots.len(), 26);
    assert_eq!(a.capacity, Some(48));

    let b1 = waiting(w.ask(&w.req("memory", 26, 1, "B", &hb)));
    assert!(b1.note.as_deref().unwrap_or("").contains("26 needed"));

    let released = hold::release(w.path(), |r| r.agent == "A");
    assert_eq!(released.len(), 1);

    // Calling again keeps the same place: the same pending holder answers.
    let started = Instant::now();
    let b2 = granted(w.ask(&w.req("memory", 26, 5, "B", &hb)));
    assert_eq!(b2.holder, b1.holder);
    // Granted within the 5 s it asked to wait; how long it took is reported only.
    println!("granted after {:?}", started.elapsed());
}

#[test]
fn a_killed_holder_frees_its_share() {
    let mut w = World::new(MEMORY);
    let (_, ha) = w.harness();
    let (_, hb) = w.harness();
    let a = granted(w.ask(&w.req("memory", 26, 5, "A", &ha)));
    let holder_pid = a.pid();

    let req = w.req("memory", 26, 10, "B", &hb);
    let mgr = w.mgr.clone();
    let asker = std::thread::spawn(move || {
        let r = hold::request(&PathBuf::from(HOLDER), &mgr, &req);
        (r, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(500));
    let killed = Instant::now();
    assert!(
        Command::new("kill")
            .args(["-9", &holder_pid.to_string()])
            .status()
            .expect("kill")
            .success()
    );
    let (answer, at) = asker.join().expect("asker");
    granted(answer);
    assert!(
        at.duration_since(killed) < Duration::from_secs(5),
        "granted {:?} after the kill",
        at.duration_since(killed)
    );
}

#[test]
fn holds_bound_to_a_harness_end_with_it() {
    let mut w = World::new(MEMORY);
    let (i, h) = w.harness();
    granted(w.ask(&w.req("memory", 10, 5, "A", &h)));
    granted(w.ask(&w.req("vm", 1, 5, "A", &h)));
    assert_eq!(hold::rows(w.path()).len(), 2);

    w.children[i].kill().expect("kill harness");
    w.children[i].wait().expect("reap");
    let until = Instant::now() + Duration::from_secs(2);
    while !hold::rows(w.path()).is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(hold::rows(w.path()).is_empty(), "records left");
    // And the share is free: all 48 can be taken.
    let (_, h2) = w.harness();
    granted(w.ask(&w.req("memory", 48, 2, "C", &h2)));
}

#[test]
fn a_subagent_stop_releases_that_agents_holds_and_no_ones_else() {
    let mut w = World::new(MEMORY);
    let (_, h) = w.harness();
    granted(w.ask(&w.req("memory", 10, 5, "role@abc123", &h)));
    granted(w.ask(&w.req("vm", 1, 5, "role@abc123", &h)));
    granted(w.ask(&w.req("memory", 10, 5, "other@xyz789", &h)));
    assert_eq!(hold::rows(w.path()).len(), 3);

    let gone = hold::release(w.path(), |r| hold::agent_matches_id(&r.agent, "abc123"));
    assert_eq!(gone.len(), 2);
    let left = hold::rows(w.path());
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].record.agent, "other@xyz789");
    assert!(!hold::agent_matches_id("role@abc1234", "abc123"));
    assert!(hold::agent_matches_id("abc123", "abc123"));
    assert!(!hold::agent_matches_id("main@x", ""));
}

#[test]
fn a_waiter_keeps_its_place_and_one_not_asked_about_is_dropped() {
    let mut w = World::new("[build]\ncapacity = 1\n");
    let (_, ha) = w.harness();
    let (_, hb) = w.harness();
    let (_, hc) = w.harness();
    granted(w.ask(&w.req("build", 1, 2, "A", &ha)));

    let mut rb = w.req("build", 1, 1, "B", &hb);
    rb.ttl_s = Some(6);
    let b = waiting(w.ask(&rb));
    // C arrives later and queues behind B.
    let mut rc = w.req("build", 1, 1, "C", &hc);
    rc.ttl_s = Some(4);
    let c = waiting(w.ask(&rc));
    assert!(c.note.as_deref().unwrap_or("").contains("behind B"));
    // B asks again: the same holder, not a new one.
    let b_again = waiting(w.ask(&rb));
    assert_eq!(b.holder, b_again.holder);

    // Free the lock: B, who was first, gets it; C does not.
    hold::release(w.path(), |r| r.agent == "A");
    let b_got = granted(w.ask(&w.req("build", 1, 3, "B", &hb)));
    assert_eq!(b_got.holder, b.holder);
    assert!(
        hold::rows(w.path())
            .iter()
            .any(|r| r.record.agent == "C" && r.status == Status::Waiting)
    );

    // C is not asked about again: with a 2 s time to live it goes.
    let until = Instant::now() + Duration::from_secs(8);
    while hold::rows(w.path()).iter().any(|r| r.record.agent == "C") && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!hold::rows(w.path()).iter().any(|r| r.record.agent == "C"));
}

#[test]
fn a_pending_waiter_with_the_default_time_to_live_survives_a_while() {
    let mut w = World::new(MEMORY);
    let (_, h) = w.harness();
    granted(w.ask(&w.req("vm", 1, 2, "A", &h)));
    granted(w.ask(&w.req("vm", 1, 2, "B", &h)));
    let c = waiting(w.ask(&w.req("vm", 1, 1, "C", &h)));
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        hold::rows(w.path())
            .iter()
            .any(|r| r.record.holder == c.holder)
    );
}

#[test]
fn check_available_refuses_against_a_fake_meminfo() {
    let mut w =
        World::new("[memory]\ncapacity = 48\nunit = \"GB\"\ncheck_available = true\nreserve = 4\n");
    let meminfo = w.path().join("meminfo");
    // 20 GiB available.
    std::fs::write(
        &meminfo,
        "MemTotal: 65011712 kB\nMemAvailable: 20971520 kB\n",
    )
    .expect("meminfo");
    let script = w.path().join("holder.sh");
    write_script(
        &script,
        &format!(
            "#!/bin/sh\nVYBELOG_MEMINFO={} exec {HOLDER} \"$@\"\n",
            meminfo.display()
        ),
    );
    let (_, h) = w.harness();

    let too_much = w.req("memory", 18, 0, "A", &h);
    match hold::request(&script, &w.mgr, &too_much).expect("answer") {
        Answer::Refused(r) => {
            let note = r.note.unwrap_or_default();
            assert!(note.contains("MemAvailable is 20.0 GB"), "{note}");
        }
        other => panic!("expected refusal, got {other:?}"),
    }
    assert!(hold::rows(w.path()).is_empty(), "a refusal leaves nothing");
    // 16 + 4 reserve fits exactly.
    match hold::request(&script, &w.mgr, &w.req("memory", 16, 3, "A", &h)).expect("answer") {
        Answer::Granted(_) => {}
        other => panic!("expected granted, got {other:?}"),
    }
}

#[test]
fn a_weight_above_the_capacity_is_refused_at_once() {
    let mut w = World::new(MEMORY);
    let (_, h) = w.harness();
    let started = Instant::now();
    let e = w
        .ask(&w.req("memory", 49, 30, "A", &h))
        .expect_err("refused");
    assert!(e.contains("capacity 48"), "{e}");
    // Refused at once, not after the 30 s it offered to wait.
    assert!(started.elapsed() < Duration::from_secs(10));
    // An exclusive name takes no weight.
    let e = w
        .ask(&w.req("merge:x", 3, 0, "A", &h))
        .expect_err("refused");
    assert!(e.contains("exclusive"), "{e}");
    assert!(hold::rows(w.path()).is_empty());
}

#[test]
fn an_exclusive_name_is_still_exclusive_through_a_holder() {
    let mut w = World::new(MEMORY);
    let (_, ha) = w.harness();
    let (_, hb) = w.harness();
    granted(w.ask(&w.req("merge:repo", 1, 2, "A", &ha)));
    match w.ask(&w.req("merge:repo", 1, 0, "B", &hb)).expect("answer") {
        Answer::Refused(r) => assert_eq!(r.agent, "B"),
        other => panic!("expected refusal, got {other:?}"),
    }
    // The plain lock is really held: the old interface sees it.
    let name = vybelog_lock::LockName::new("merge:repo").expect("name");
    assert!(w.mgr.is_held(&name).expect("probe"));
    hold::release(w.path(), |r| r.agent == "A");
    assert!(!w.mgr.is_held(&name).expect("probe"));
    // After a kill the plain owner file is cleaned too.
    assert!(w.mgr.list().expect("list").is_empty());
}

#[test]
fn a_dead_holder_is_marked_and_swept_by_the_next_ask() {
    let mut w = World::new(MEMORY);
    let (_, h) = w.harness();
    let a = granted(w.ask(&w.req("vm", 1, 2, "A", &h)));
    Command::new("kill")
        .args(["-9", &a.pid().to_string()])
        .status()
        .expect("kill");
    std::thread::sleep(Duration::from_millis(200));
    let rows = hold::rows(w.path());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].status, Status::Dead);
    assert!(rows[0].attention());
    assert!(rows[0].describe().contains("DEAD"));
    granted(w.ask(&w.req("vm", 1, 2, "B", &h)));
    assert!(!hold::rows(w.path()).iter().any(|r| r.record.agent == "A"));
}

#[test]
fn a_call_never_waits_past_forty_five_seconds() {
    assert_eq!(hold::clamp_wait(9999), Duration::from_secs(45));
    assert_eq!(hold::clamp_wait(0), Duration::ZERO);
}

#[test]
#[ignore = "takes 45 s: a held lock asked for with wait_s=9999"]
fn a_long_ask_returns_within_fifty_seconds() {
    let mut w = World::new("[build]\ncapacity = 1\n");
    let (_, ha) = w.harness();
    let (_, hb) = w.harness();
    granted(w.ask(&w.req("build", 1, 2, "A", &ha)));
    let started = Instant::now();
    waiting(w.ask(&w.req("build", 1, 9999, "B", &hb)));
    assert!(started.elapsed() < Duration::from_secs(50));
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
