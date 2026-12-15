//! The `cpu` resource through holders (docs/03 §3.13): grants that name CPUs, whole cores
//! first, never two holders on one CPU; ranges granted as far as the box allows; admission
//! by measured idle CPUs as well as by the claims; first come, first served; the heat gate;
//! `heavy` as its turnstile; and holders judged alive or gone by their live lock, from any
//! pid namespace.
//!
//! The machine is faked through the seams, for the holders by a wrapper script and for
//! the checks made in this process by resolving `resources.toml` against the same
//! topology: eight CPUs in four cores (`n` and `n + 4` siblings), so on any machine.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use vybelog_lock::cpu::{self, Topology};
use vybelog_lock::hold::{self, Answer, HoldRecord, Request, Status};
use vybelog_lock::{LockManager, ProcIdentity, Resources};

const HOLDER: &str = env!("CARGO_BIN_EXE_vybelog-holder");

/// Four cores, siblings `n` and `n + 4`; the reserve of 2 is core 0 (CPUs 0 and 4), so
/// the pool is 1-3,5-7.
const CPU_TOML: &str = "[cpu]\ncapacity = \"auto\"\nreserve = 2\n";

fn fake_topology() -> Topology {
    Topology::from_cores((0..4).map(|c| vec![c, c + 4]).collect())
}

struct World {
    /// Kept for its lifetime: the lock directory, the fake machine and the holder script.
    _dir: TempDir,
    mgr: LockManager,
    res: Resources,
    holder: PathBuf,
    children: Vec<Child>,
}

impl World {
    /// A lock directory with `toml` for resources, and a holder that sees eight CPUs,
    /// `idle` of them measured idle, and the package at `temp_c`.
    fn new(toml: &str, idle: f64, temp_c: u32) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let locks = dir.path().join("locks");
        std::fs::create_dir_all(&locks).expect("locks");
        std::fs::write(locks.join("resources.toml"), toml).expect("resources");
        let sys = dir.path().join("sys");
        std::fs::create_dir_all(&sys).expect("sys");
        std::fs::write(sys.join("online"), "0-7\n").expect("online");
        for c in 0..8u32 {
            let t = sys.join(format!("cpu{c}/topology"));
            std::fs::create_dir_all(&t).expect("topology");
            let core = c % 4;
            std::fs::write(
                t.join("thread_siblings_list"),
                format!("{core},{}\n", core + 4),
            )
            .expect("siblings");
        }
        let hwmon = dir.path().join("hwmon/hwmon2");
        std::fs::create_dir_all(&hwmon).expect("hwmon");
        std::fs::write(hwmon.join("name"), "coretemp\n").expect("name");
        std::fs::write(hwmon.join("temp1_input"), format!("{}\n", temp_c * 1000)).expect("t");
        let holder = dir.path().join("holder.sh");
        write_script(
            &holder,
            &format!(
                "#!/bin/sh\nexport {}={} {}={idle} {}={}\nexec {HOLDER} \"$@\"\n",
                cpu::SYS_CPU_ENV,
                sys.display(),
                cpu::CPU_IDLE_ENV,
                cpu::HWMON_ENV,
                dir.path().join("hwmon").display()
            ),
        );
        let mgr = LockManager::with_dir(&locks).expect("manager");
        let res = Resources::parse_for(toml, &fake_topology()).expect("resources");
        Self {
            _dir: dir,
            mgr,
            res,
            holder,
            children: Vec::new(),
        }
    }

    fn locks(&self) -> &Path {
        self.mgr.dir()
    }

    /// A stand-in for a harness: a process that does nothing.
    fn harness(&mut self) -> ProcIdentity {
        let child = Command::new("sleep")
            .arg("600")
            .stdin(Stdio::null())
            .spawn()
            .expect("sleep");
        let id = ProcIdentity::of(i32::try_from(child.id()).expect("pid")).expect("identity");
        self.children.push(child);
        id
    }

    fn req(
        &self,
        name: &str,
        range: (Option<u32>, u32),
        wait_s: u64,
        agent: &str,
        h: &ProcIdentity,
    ) -> Request {
        Request {
            name: name.to_owned(),
            weight: range.1,
            min: range.0,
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
        hold::request_given(
            &self.holder,
            &self.mgr,
            &self.res,
            req,
            hold::HOLDER_STARTUP,
        )
    }

    fn release(&self, agent: &str) {
        assert!(
            !hold::release(self.locks(), |r| r.agent == agent).is_empty(),
            "{agent} held nothing"
        );
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for row in hold::rows(self.locks()) {
            hold::withdraw(self.locks(), &row.record);
        }
        for c in &mut self.children {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn granted(a: Result<Answer, String>) -> HoldRecord {
    match a {
        Ok(Answer::Granted(r)) => *r,
        other => panic!("expected granted, got {other:?}"),
    }
}

fn waiting(a: Result<Answer, String>) -> HoldRecord {
    match a {
        Ok(Answer::Waiting(r)) => *r,
        other => panic!("expected waiting, got {other:?}"),
    }
}

/// Ask again until granted, within `secs`: a waiter keeps its place by asking.
fn granted_within(w: &World, req: &Request, secs: u64) -> HoldRecord {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        match w.ask(req) {
            Ok(Answer::Granted(r)) => return *r,
            Ok(Answer::Waiting(_)) if Instant::now() < until => {}
            other => panic!("expected granted within {secs} s, got {other:?}"),
        }
    }
}

#[test]
fn grants_name_cpus_take_whole_cores_first_and_never_share_one() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    let a = granted(w.ask(&w.req("cpu", (None, 2), 5, "A", &h)));
    assert_eq!(a.slots, vec![1, 5], "a whole core");
    assert_eq!(a.capacity, Some(6));
    assert_eq!(a.cpu_list(), "1,5");
    let b = granted(w.ask(&w.req("cpu", (None, 3), 5, "B", &h)));
    assert_eq!(
        b.slots,
        vec![2, 3, 6],
        "a whole core, then one CPU of the next"
    );
    let c = granted(w.ask(&w.req("cpu", (None, 1), 5, "C", &h)));
    assert_eq!(c.slots, vec![7], "the half core left");
    // The pool is spent: nothing overlaps, and the next ask waits.
    let mut all: Vec<u32> = [&a, &b, &c].iter().flat_map(|r| r.slots.clone()).collect();
    all.sort_unstable();
    assert_eq!(all, vec![1, 2, 3, 5, 6, 7]);
    let d = waiting(w.ask(&w.req("cpu", (None, 1), 1, "D", &h)));
    assert!(
        d.note.as_deref().unwrap_or("").contains("0 CPUs free"),
        "{d:?}"
    );
    // The kernel agrees with the records.
    let cpu_res = w.res.get("cpu").expect("cpu");
    assert_eq!(hold::cpus_held(&w.mgr, cpu_res).expect("probe"), all);
    // The CPUs of a released grant go to the next.
    w.release("B");
    let d = granted_within(&w, &w.req("cpu", (None, 1), 5, "D", &h), 10);
    assert!(b.slots.contains(&d.slots[0]), "{d:?}");
    // A list shows each holder's CPUs.
    let rows = hold::rows(w.locks());
    let line = rows
        .iter()
        .find(|r| r.record.agent == "A")
        .expect("A")
        .describe();
    assert!(line.contains("cpu 2/6 CPU on CPUs 1,5 held"), "{line}");
}

#[test]
fn a_range_is_granted_as_far_as_the_free_cpus_go() {
    let mut w = World::new(&format!("{CPU_TOML}[memory]\ncapacity = 48\n"), 64.0, 50);
    let h = w.harness();
    granted(w.ask(&w.req("cpu", (None, 2), 5, "A", &h)));
    // 2..8 with four free: four, whole cores.
    let b = granted(w.ask(&w.req("cpu", (Some(2), 8), 5, "B", &h)));
    assert_eq!(b.slots, vec![2, 3, 6, 7]);
    assert_eq!((b.weight, b.min), (4, Some(2)));
    // Nothing free: a range waits, saying it as a range.
    let c = waiting(w.ask(&w.req("cpu", (Some(1), 3), 1, "C", &h)));
    let line = hold::rows(w.locks())
        .into_iter()
        .find(|r| r.record.holder == c.holder)
        .expect("C waits")
        .describe();
    assert!(line.starts_with("cpu 1..3/6 CPU waiting"), "{line}");
    // A least above the capacity can never be granted; a most above it is cut to it.
    let e = w
        .ask(&w.req("cpu", (Some(7), 8), 0, "D", &h))
        .expect_err("refused");
    assert!(e.contains("capacity 6"), "{e}");
    let e = w
        .ask(&w.req("cpu", (Some(3), 2), 0, "D", &h))
        .expect_err("refused");
    assert!(e.contains("3..2"), "{e}");
    let e = w
        .ask(&w.req("memory", (Some(1), 2), 0, "D", &h))
        .expect_err("refused");
    assert!(e.contains("only `cpu` takes"), "{e}");
}

/// Load outside the locks is respected: with 5 CPUs measured idle and 2 kept back, 3 are
/// free whatever the claims say.
#[test]
fn measured_idle_cpus_limit_a_grant() {
    let mut w = World::new(CPU_TOML, 5.0, 50);
    let h = w.harness();
    let a = waiting(w.ask(&w.req("cpu", (None, 4), 3, "A", &h)));
    let note = a.note.unwrap_or_default();
    assert!(
        note.contains("3 CPUs free") && note.contains("5.0 measured idle less 2 kept back"),
        "{note}"
    );
    w.release("A");
    let b = granted(w.ask(&w.req("cpu", (Some(1), 6), 5, "B", &h)));
    assert_eq!(b.slots.len(), 3, "{b:?}");
}

/// Only the oldest waiter is considered: a small request that would fit waits behind a
/// larger one that came first.
#[test]
fn waiters_are_served_first_come_first_served() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    granted(w.ask(&w.req("cpu", (None, 5), 5, "A", &h)));
    let b = waiting(w.ask(&w.req("cpu", (None, 3), 1, "B", &h)));
    // One CPU is free, but B came first.
    let c = waiting(w.ask(&w.req("cpu", (None, 1), 1, "C", &h)));
    let note = c.note.unwrap_or_default();
    assert!(note.contains("behind B's earlier request for 3"), "{note}");
    w.release("A");
    let b2 = granted_within(&w, &w.req("cpu", (None, 3), 5, "B", &h), 10);
    assert_eq!(b2.holder, b.holder, "B kept its place");
    let c2 = granted_within(&w, &w.req("cpu", (None, 1), 5, "C", &h), 10);
    assert!(b2.slots.iter().all(|s| !c2.slots.contains(s)));
}

#[test]
fn a_hot_package_holds_new_grants_and_an_unreadable_one_does_not() {
    let mut w = World::new(
        "[cpu]\ncapacity = \"auto\"\nreserve = 2\nmax_temp_c = 90\n",
        64.0,
        93,
    );
    let h = w.harness();
    let a = waiting(w.ask(&w.req("cpu", (None, 1), 2, "A", &h)));
    let note = a.note.unwrap_or_default();
    assert!(
        note.contains("reads 93 C") && note.contains("below 90 C"),
        "{note}"
    );
    w.release("A");
    // The same package under a gate of 95, or with no gate, grants.
    let mut cool = World::new(
        "[cpu]\ncapacity = \"auto\"\nreserve = 2\nmax_temp_c = 95\n",
        64.0,
        93,
    );
    let h = cool.harness();
    granted(cool.ask(&cool.req("cpu", (None, 1), 5, "A", &h)));
    let mut off = World::new(
        "[cpu]\ncapacity = \"auto\"\nreserve = 2\nmax_temp_c = 0\n",
        64.0,
        99,
    );
    let h = off.harness();
    granted(off.ask(&off.req("cpu", (None, 1), 5, "A", &h)));
}

/// `heavy` is the turnstile: waiting, it stops new cpu grants and waits for the running
/// ones to end; held, no cpu grant is made; ended, they go on.
#[test]
fn a_waiting_heavy_stops_new_cpu_grants_and_gets_the_box_when_they_end() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    granted(w.ask(&w.req("cpu", (None, 2), 5, "A", &h)));
    let hv = waiting(w.ask(&w.req("heavy", (None, 1), 1, "H", &h)));
    let note = hv.note.clone().unwrap_or_default();
    assert!(
        note.contains("waiting for the running cpu grants to end (CPUs 1,5"),
        "{note}"
    );
    // Four CPUs are free, but the timed run waiting for the box comes first.
    let b = waiting(w.ask(&w.req("cpu", (None, 1), 1, "B", &h)));
    let note = b.note.unwrap_or_default();
    assert!(note.contains("heavy is waited for by H"), "{note}");
    w.release("A");
    let held = granted_within(&w, &w.req("heavy", (None, 1), 5, "H", &h), 10);
    assert_eq!(held.holder, hv.holder);
    let b = waiting(w.ask(&w.req("cpu", (None, 1), 1, "B", &h)));
    assert!(b.note.unwrap_or_default().contains("heavy is held by H"));
    w.release("H");
    granted_within(&w, &w.req("cpu", (None, 1), 5, "B", &h), 10);
}

/// A caller holding one of `heavy` and `cpu` is refused the other at once: it would wait
/// on itself.
#[test]
fn heavy_and_cpu_are_not_held_together() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    granted(w.ask(&w.req("heavy", (None, 1), 5, "A", &h)));
    let e = w
        .ask(&w.req("cpu", (None, 1), 5, "A", &h))
        .expect_err("refused");
    assert!(e.contains("whole machine"), "{e}");
    w.release("A");
    let h2 = w.harness();
    granted(w.ask(&w.req("cpu", (None, 1), 5, "B", &h2)));
    let e = w
        .ask(&w.req("heavy", (None, 1), 5, "B", &h2))
        .expect_err("refused");
    assert!(e.contains("release cpu first"), "{e}");
}

/// Rewrite a record's process as another pid namespace would have written it.
fn as_from_another_namespace(dir: &Path, holder: &str) {
    let path = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().ends_with(&format!(".owner.{holder}")))
        .expect("record");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    let here = json["process"]["pidns"].as_u64().expect("pidns recorded");
    json["process"]["pidns"] = (here + 1).into();
    std::fs::write(&path, serde_json::to_vec(&json).expect("json")).expect("write");
}

/// A holder whose pid this reader cannot judge (another pid namespace) is still alive by
/// its live lock, and gone when that lock is: before, it was UNKNOWN for good, so a dead
/// sandboxed holder was never swept and a live sandboxed waiter lost its place.
#[test]
fn a_holder_of_another_pid_namespace_is_judged_by_its_live_lock() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    let a = granted(w.ask(&w.req("cpu", (None, 2), 5, "A", &h)));
    as_from_another_namespace(w.locks(), &a.holder);
    let row = hold::rows(w.locks())
        .into_iter()
        .find(|r| r.record.holder == a.holder)
        .expect("row");
    assert_eq!(row.status, Status::Held);
    assert!(row.foreign && !row.attention(), "{row:?}");
    assert!(row.describe().contains("UNKNOWN here; alive by its lock"));
    // Its pid is ours to kill in this test; a reader elsewhere would not know it.
    Command::new("kill")
        .args(["-9", &a.pid().to_string()])
        .status()
        .expect("kill");
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let rows = hold::rows(w.locks());
        let row = rows
            .iter()
            .find(|r| r.record.holder == a.holder)
            .expect("row");
        if row.status == Status::Dead {
            assert!(!row.foreign && row.attention());
            break;
        }
        assert!(Instant::now() < until, "still {:?}", row.status);
        std::thread::sleep(Duration::from_millis(50));
    }
    // Its CPUs are free, and the next ask sweeps its record and its live file.
    let b = granted(w.ask(&w.req("cpu", (None, 2), 5, "B", &h)));
    assert_eq!(b.slots, a.slots);
    let left: Vec<String> = std::fs::read_dir(w.locks())
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(&a.holder))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// Write an executable script through a child process (see tests/holds.rs: written
/// in-process, a sibling test's fork can keep it open and fail its exec with ETXTBSY).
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

/// Rewrite a record's grant time as `mins` minutes earlier.
fn age_grant(dir: &Path, holder: &str, mins: i64) {
    let path = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| e.path())
        .find(|p| p.to_string_lossy().ends_with(&format!(".owner.{holder}")))
        .expect("record");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    let then = chrono::Utc::now() - chrono::Duration::minutes(mins);
    json["granted_at"] = then.to_rfc3339().into();
    std::fs::write(&path, serde_json::to_vec(&json).expect("json")).expect("write");
}

/// The live file of a holding: its content is the holder's last busy time.
fn live_file(dir: &Path, name: &str, holder: &str) -> PathBuf {
    dir.join(format!("{name}.live.{holder}"))
}

/// A hold past the minutes its holder expected is flagged OVERDUE, and needs attention.
#[test]
fn a_hold_past_its_expected_length_is_flagged_overdue() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    let mut req = w.req("heavy", (None, 1), 5, "A", &h);
    req.expect_min = Some(10);
    let a = granted(w.ask(&req));
    assert_eq!(a.expect_min, Some(10));
    let row = |w: &World| {
        let rows = hold::rows(w.locks());
        let r = rows
            .iter()
            .find(|r| r.record.holder == a.holder)
            .expect("row")
            .clone();
        (r.flags(&rows), r.describe_in(&rows))
    };
    assert!(row(&w).0.is_empty(), "flagged within its time");
    age_grant(w.locks(), &a.holder, 12);
    let (flags, line) = row(&w);
    assert_eq!(flags.len(), 1, "{flags:?}");
    assert!(
        line.contains("heavy held, OVERDUE (held 12m, expected 10m)"),
        "{line}"
    );
}

/// A holder bound to a harness measures the harness's process tree; when it has used
/// little CPU for several minutes, the hold is flagged IDLE, but only while others wait.
#[test]
fn an_idle_holder_is_flagged_only_while_others_wait() {
    let mut w = World::new(CPU_TOML, 64.0, 50);
    let h = w.harness();
    let a = granted(w.ask(&w.req("heavy", (None, 1), 5, "A", &h)));
    let live = live_file(w.locks(), "heavy", &a.holder);
    let until = Instant::now() + Duration::from_secs(5);
    while !std::fs::read_to_string(&live).is_ok_and(|t| t.starts_with("busy_at ")) {
        assert!(Instant::now() < until, "the holder did not mark its start");
        std::thread::sleep(Duration::from_millis(20));
    }
    // The harness (a `sleep`) has done nothing for six minutes.
    let then = chrono::Utc::now() - chrono::Duration::minutes(6);
    std::fs::write(&live, format!("busy_at {}\n", then.to_rfc3339())).expect("age");
    let flags_of_a = |w: &World| {
        let rows = hold::rows(w.locks());
        let r = rows
            .iter()
            .find(|r| r.record.holder == a.holder)
            .expect("row");
        (r.flags(&rows), r.describe_in(&rows), r.waiting_on(&rows))
    };
    let (flags, _, n_waiting) = flags_of_a(&w);
    assert!(
        flags.is_empty() && n_waiting == 0,
        "idle with nobody waiting: {flags:?}"
    );
    // A cpu request waits for heavy: now the idle hold keeps someone waiting.
    let h2 = w.harness();
    waiting(w.ask(&w.req("cpu", (None, 1), 1, "B", &h2)));
    let (flags, line, n_waiting) = flags_of_a(&w);
    assert_eq!(n_waiting, 1);
    assert!(
        flags
            .iter()
            .any(|f| f.starts_with("IDLE (its processes used little CPU for 6m while 1 wait)")),
        "{flags:?}"
    );
    assert!(line.contains("IDLE"), "{line}");
}

/// A spinning process makes its tree busy by the meter; a sleeping one does not.
#[test]
fn the_activity_meter_tells_a_busy_tree_from_an_idle_one() {
    let mut spin = Command::new("sh")
        .args(["-c", "while :; do :; done"])
        .spawn()
        .expect("spin");
    let mut nap = Command::new("sleep").arg("30").spawn().expect("sleep");
    let mut busy = hold::ActivityMeter::new(i32::try_from(spin.id()).expect("pid"));
    let mut idle = hold::ActivityMeter::new(i32::try_from(nap.id()).expect("pid"));
    assert_eq!(
        (busy.sample(), idle.sample()),
        (None, None),
        "a first sample says nothing"
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(busy.sample(), Some(true));
    assert_eq!(idle.sample(), Some(false));
    for c in [&mut spin, &mut nap] {
        let _ = c.kill();
        let _ = c.wait();
    }
}
