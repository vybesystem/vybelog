//! `vybelog lock run|list|release|break` and the `SubagentStop` path (docs/06
//! §5.5). Nothing here opens the graph, allocates memory or starts a VM: a
//! `sleep` stands in for every command.

use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;

const BIN: &str = env!("CARGO_BIN_EXE_vybelog");

fn vybelog(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(BIN);
    c.env("VYBELOG_LOCK_DIR", dir)
        .env_remove("VYBELOG_AGENT_NAME")
        .arg("lock")
        .args(args)
        .stdin(Stdio::null());
    c
}

fn lock_dir(resources: &str) -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("resources.toml"), resources).expect("resources");
    dir
}

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn records(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".owner.h-"))
        .collect();
    names.sort();
    names
}

fn kill_pid_in(file: &Path) {
    if let Ok(pid) = std::fs::read_to_string(file) {
        let _ = Command::new("kill").args(["-9", pid.trim()]).status();
    }
}

/// A `run` that holds `sleep`, with the sleep's pid written to `pidfile`.
fn run_sleeping(dir: &Path, locks: &[&str], extra: &[&str], pidfile: &Path) -> Child {
    let script = format!("echo $$ > {}; exec sleep 30", pidfile.display());
    let mut args = vec!["run"];
    for l in locks {
        args.extend(["--lock", l]);
    }
    args.extend(extra);
    args.extend(["--", "sh", "-c", &script]);
    vybelog(dir, &args).spawn().expect("spawn run")
}

#[test]
fn the_exit_code_is_passed_through_and_the_lock_is_released() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let st = vybelog(
        dir.path(),
        &["run", "--lock", "build", "--", "sh", "-c", "exit 7"],
    )
    .status()
    .expect("run");
    assert_eq!(st.code(), Some(7));
    assert!(records(dir.path()).is_empty());
    let st = vybelog(
        dir.path(),
        &["run", "--lock", "build", "--wait", "1", "--", "true"],
    )
    .status()
    .expect("run");
    assert_eq!(st.code(), Some(0));
}

#[test]
fn a_run_that_cannot_get_its_locks_does_not_run_the_command() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let pidfile = dir.path().join("pid");
    let mut holder = run_sleeping(dir.path(), &["build"], &[], &pidfile);
    wait_for("the first run to hold", || pidfile.exists());
    let marker = dir.path().join("ran");
    let out = vybelog(
        dir.path(),
        &[
            "run",
            "--lock",
            "build",
            "--wait",
            "1",
            "--",
            "touch",
            marker.to_str().expect("utf8"),
        ],
    )
    .output()
    .expect("run");
    assert_eq!(out.status.code(), Some(8));
    assert!(!marker.exists());
    assert!(String::from_utf8_lossy(&out.stderr).contains("waiting for build"));
    kill_pid_in(&pidfile);
    let _ = holder.wait();
}

#[test]
fn locks_are_taken_in_order_and_memory_is_not_held_while_waiting_for_a_vm() {
    let dir = lock_dir("[memory]\ncapacity = 48\n[vm]\ncapacity = 1\n");
    let pidfile = dir.path().join("pid_a");
    let mut a = run_sleeping(dir.path(), &["vm"], &[], &pidfile);
    wait_for("A to hold the vm", || pidfile.exists());

    // B names memory first, but takes vm first and so waits without any memory.
    let mut b = vybelog(
        dir.path(),
        &[
            "run",
            "--lock",
            "memory=30",
            "--lock",
            "vm",
            "--wait",
            "2",
            "--no-cap",
            "--",
            "true",
        ],
    )
    .stderr(Stdio::null())
    .spawn()
    .expect("B");
    wait_for("B to queue", || records(dir.path()).len() == 2);
    let names = records(dir.path());
    assert!(
        names.iter().all(|n| n.starts_with("vm.owner.")),
        "{names:?}"
    );
    // So C, wanting 30 GB, is not blocked by B and runs at once.
    let st = vybelog(
        dir.path(),
        &[
            "run",
            "--lock",
            "memory=30",
            "--wait",
            "2",
            "--no-cap",
            "--",
            "true",
        ],
    )
    .status()
    .expect("C");
    assert_eq!(st.code(), Some(0));
    assert_eq!(b.wait().expect("B ends").code(), Some(8));
    kill_pid_in(&pidfile);
    let _ = a.wait();
}

#[test]
fn sigkill_of_a_run_frees_its_locks() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let pidfile = dir.path().join("pid");
    let mut a = run_sleeping(dir.path(), &["build"], &[], &pidfile);
    wait_for("A to hold", || pidfile.exists());
    a.kill().expect("SIGKILL");
    let _ = a.wait();
    let st = vybelog(
        dir.path(),
        &["run", "--lock", "build", "--wait", "2", "--", "true"],
    )
    .status()
    .expect("run");
    assert_eq!(st.code(), Some(0), "the lock is free after a SIGKILL");
    // The orphaned command is not the lock's to stop.
    kill_pid_in(&pidfile);
}

#[test]
fn a_subagent_stop_ends_that_agents_runs() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let (pa, pb) = (dir.path().join("pa"), dir.path().join("pb"));
    let mut a = run_sleeping(dir.path(), &["vm"], &["--agent", "builder@abc123"], &pa);
    let mut b = run_sleeping(dir.path(), &["build"], &["--agent", "other@xyz789"], &pb);
    wait_for("both to hold", || pa.exists() && pb.exists());

    let mut hook = Command::new(BIN)
        .env("VYBELOG_LOCK_DIR", dir.path())
        .args(["hook", "subagent-stop"])
        .stdin(Stdio::piped())
        .spawn()
        .expect("hook");
    hook.stdin
        .take()
        .expect("stdin")
        .write_all(br#"{"agent_id":"abc123","hook_event_name":"SubagentStop"}"#)
        .expect("write");
    hook.wait().expect("hook ends");

    wait_for("A to end", || a.try_wait().expect("wait").is_some());
    assert_eq!(a.wait().expect("A").code(), Some(143));
    assert!(
        b.try_wait().expect("wait").is_none(),
        "the other agent keeps its lock"
    );
    assert_eq!(records(dir.path()).len(), 1);
    kill_pid_in(&pb);
    let _ = b.wait();
}

#[test]
fn list_marks_a_dead_holder_and_release_and_break_work_from_a_shell() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let pidfile = dir.path().join("pid");
    let a = run_sleeping(
        dir.path(),
        &["memory=10"],
        &["--no-cap", "--agent", "x@1"],
        &pidfile,
    );
    wait_for("A to hold", || pidfile.exists());
    let listed = vybelog(dir.path(), &["list"]).output().expect("list");
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(
        text.contains("memory 10/48") && text.contains("held"),
        "{text}"
    );

    // `break` without --force names whom it would cut off and does nothing.
    let br = vybelog(dir.path(), &["break", "memory"])
        .output()
        .expect("break");
    assert!(!br.status.success());
    assert!(String::from_utf8_lossy(&br.stdout).contains("would cut off"));
    assert_eq!(records(dir.path()).len(), 1);

    // SIGKILL leaves a record whose holder is gone; list says so.
    let mut a = a;
    a.kill().expect("kill");
    let _ = a.wait();
    kill_pid_in(&pidfile);
    let listed = vybelog(dir.path(), &["list"]).output().expect("list");
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("! memory") && text.contains("DEAD"), "{text}");
    let rel = vybelog(dir.path(), &["release", "--agent", "x@1"])
        .output()
        .expect("release");
    assert!(rel.status.success());
    assert!(records(dir.path()).is_empty());
    assert!(
        !vybelog(dir.path(), &["release"])
            .status()
            .expect("release")
            .success()
    );
}

#[test]
fn a_memory_holder_is_capped_at_its_weight_unless_told_not_to() {
    let Ok(()) = vybelog_graph::cli::lock::cap_support() else {
        eprintln!("skipped: no user cgroup with a delegated memory controller here");
        return;
    };
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let probe =
        "p=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup); cat $p/memory.max $p/memory.swap.max";
    let out = vybelog(
        dir.path(),
        &["run", "--lock", "memory=2", "--", "sh", "-c", probe],
    )
    .output()
    .expect("run");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        ["2147483648", "0"],
        "{text}"
    );
    let out = vybelog(
        dir.path(),
        &[
            "run", "--lock", "memory=2", "--no-cap", "--", "sh", "-c", probe,
        ],
    )
    .output()
    .expect("run");
    assert!(!String::from_utf8_lossy(&out.stdout).starts_with("2147483648"));
}

/// The record file of the one holding in `dir`.
fn the_record(dir: &Path) -> std::path::PathBuf {
    let names = records(dir);
    assert_eq!(names.len(), 1, "{names:?}");
    dir.join(&names[0])
}

/// Rewrite the holder's recorded process, as another pid namespace would have
/// written it: some other namespace, and a start time this one cannot match.
fn record_as_from_another_namespace(record: &Path) {
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(record).expect("read")).expect("json");
    let here = json["process"]["pidns"].as_u64().expect("pidns recorded");
    json["process"]["pidns"] = (here + 1).into();
    let start = json["process"]["start_time"].as_u64().expect("start");
    json["process"]["start_time"] = (start + 1).into();
    std::fs::write(record, serde_json::to_vec(&json).expect("json")).expect("write");
}

/// A reader in another pid namespace judges every live holder dead, and a
/// `break` without `--force` then clears its record, which makes the holder let
/// go. Unknown is not dead: the record stays, and the output says why.
#[test]
fn break_leaves_a_holder_recorded_in_another_pid_namespace_alone() {
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let pidfile = dir.path().join("pid");
    let mut run = run_sleeping(dir.path(), &["build"], &[], &pidfile);
    wait_for("the run to hold", || pidfile.exists());
    let record = the_record(dir.path());
    record_as_from_another_namespace(&record);

    let listed = vybelog(dir.path(), &["list"]).output().expect("list");
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("UNKNOWN") && !text.contains("DEAD"), "{text}");

    for force in [false, true] {
        let mut args = vec!["break", "build"];
        if force {
            args.push("--force");
        }
        let out = vybelog(dir.path(), &args).output().expect("break");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.contains("left alone") && text.contains("unknown"),
            "{text}"
        );
        assert!(
            !text.contains("cleared") && !text.contains("cutting off"),
            "{text}"
        );
        assert!(record.exists(), "the record was cleared (force: {force})");
    }
    assert!(
        run.try_wait().expect("wait").is_none(),
        "the holder was signalled"
    );
    kill_pid_in(&pidfile);
    let _ = run.wait();
}

/// The real thing, where the kernel will give an unprivileged user a pid
/// namespace: the holder lives on the host, and a `break` run inside a fresh
/// namespace (its own `/proc`, in which the holder is not to be found) must not
/// take it for dead. Skipped where `unshare` cannot make one.
#[test]
fn break_from_a_real_second_pid_namespace_does_not_clear_a_live_holder() {
    let unshare = |args: &[&str]| {
        let mut c = Command::new("unshare");
        c.args([
            "--user",
            "--map-root-user",
            "--pid",
            "--fork",
            "--mount-proc",
        ])
        .args(args)
        .stdin(Stdio::null());
        c
    };
    if !unshare(&["true"]).status().is_ok_and(|s| s.success()) {
        eprintln!("skipped: this environment cannot make a pid namespace");
        return;
    }
    let dir = lock_dir("[memory]\ncapacity = 48\n");
    let pidfile = dir.path().join("pid");
    let mut run = run_sleeping(dir.path(), &["build"], &[], &pidfile);
    wait_for("the run to hold", || pidfile.exists());
    let record = the_record(dir.path());

    let out = unshare(&[BIN, "lock", "break", "build"])
        .env("VYBELOG_LOCK_DIR", dir.path())
        .output()
        .expect("break in a namespace");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("left alone"),
        "{text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("cleared a dead record"), "{text}");
    assert!(
        record.exists(),
        "a live holder's record was cleared from another namespace"
    );
    assert!(run.try_wait().expect("wait").is_none());
    // From its own namespace it is live as before.
    let listed = vybelog(dir.path(), &["list"]).output().expect("list");
    assert!(String::from_utf8_lossy(&listed.stdout).contains("held"));
    kill_pid_in(&pidfile);
    let _ = run.wait();
}

/// A plain lock whose owner file names `victim`, with the start time given.
fn plain_lock_naming(dir: &Path, victim: u32, start_time: u64) -> vybelog_lock::LockGuard {
    use vybelog_lock::{Acquire, LockManager, LockName};
    let mgr = LockManager::with_dir(dir).expect("manager");
    let name = LockName::new("build").expect("name");
    let guard = mgr
        .acquire(&name, Acquire::Refuse, "test")
        .expect("acquire");
    let owner = dir.join("build.owner");
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&owner).expect("read")).expect("json");
    json["pid"] = victim.into();
    json["start_time"] = start_time.into();
    std::fs::write(&owner, serde_json::to_vec(&json).expect("json")).expect("write");
    guard
}

fn start_time_of(pid: u32) -> u64 {
    vybelog_lock::proc_stat::read_stat(i32::try_from(pid).expect("pid"))
        .expect("stat")
        .start_time
}

/// `break --force` signalled the pid in the owner file even when that number had
/// been reused by an unrelated process.
#[test]
fn force_break_signals_only_the_process_the_owner_file_names() {
    let dir = lock_dir("");
    let mut bystander = Command::new("sleep").arg("40").spawn().expect("sleep");
    let real = start_time_of(bystander.id());

    // The number is reused: same pid, another start time.
    let guard = plain_lock_naming(dir.path(), bystander.id(), real + 1);
    let out = vybelog(dir.path(), &["break", "build", "--force"])
        .output()
        .expect("break");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("not signalling"), "{text}");
    assert!(
        bystander.try_wait().expect("wait").is_none(),
        "an unrelated process was signalled: {text}"
    );
    drop(guard);

    // The owner file names the process as it is: it is the holder, and is signalled.
    let _guard = plain_lock_naming(dir.path(), bystander.id(), real);
    let out = vybelog(dir.path(), &["break", "build", "--force"])
        .output()
        .expect("break");
    assert!(String::from_utf8_lossy(&out.stdout).contains("signalling pid"));
    wait_for("the named holder to be signalled", || {
        bystander.try_wait().expect("wait").is_some()
    });
}

/// Eight CPUs in four cores (siblings `n` and `n + 4`), all idle, and no readable
/// package sensor: for the tests that read which CPUs were granted, not where the
/// command ran (they pass `--no-cap`).
fn fake_machine(c: &mut Command, dir: &Path) {
    let sys = dir.join("sys");
    if !sys.exists() {
        std::fs::create_dir_all(&sys).expect("sys");
        std::fs::write(sys.join("online"), "0-7\n").expect("online");
        for cpu in 0..8u32 {
            let t = sys.join(format!("cpu{cpu}/topology"));
            std::fs::create_dir_all(&t).expect("topology");
            let core = cpu % 4;
            std::fs::write(
                t.join("thread_siblings_list"),
                format!("{core},{}\n", core + 4),
            )
            .expect("siblings");
        }
        std::fs::create_dir_all(dir.join("hwmon")).expect("hwmon");
    }
    c.env("VYBELOG_SYS_CPU", &sys)
        .env("VYBELOG_CPU_IDLE", "64")
        .env("VYBELOG_HWMON", dir.join("hwmon"));
}

/// This machine's own CPUs, all of them in the pool and the heat gate off: for the tests
/// that check where the command ran. Measured idleness is faked so a busy machine does
/// not hold them.
const REAL_CPU: &str = "[cpu]\ncapacity = \"auto\"\nreserve = 0\nmax_temp_c = 0\n";

fn cpus_here() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
}

/// What a command holding `cpu` reports of itself, one item a line: the variables it was
/// given, `nproc`, its allowed CPUs and its nice level.
const SELF_REPORT: &str = "echo \"$VYBELOG_CPUS $VYBELOG_CPU_LIST $CARGO_BUILD_JOBS \
     $RAYON_NUM_THREADS $GOMAXPROCS\"; nproc; grep Cpus_allowed_list /proc/self/status | cut -f2; \
     cut -d' ' -f19 /proc/self/stat";

#[test]
fn a_cpu_grant_confines_the_command_to_its_cpus_and_sizes_it() {
    if cpus_here() < 2 {
        eprintln!("skipped: fewer than 2 CPUs");
        return;
    }
    let dir = lock_dir(REAL_CPU);
    let out = vybelog(
        dir.path(),
        &["run", "--lock", "cpu=2", "--", "sh", "-c", SELF_REPORT],
    )
    .env("VYBELOG_CPU_IDLE", "1024")
    .output()
    .expect("run");
    let text = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text} {err}");
    let lines: Vec<&str> = text.lines().collect();
    let vars: Vec<&str> = lines[0].split_whitespace().collect();
    assert_eq!(vars.len(), 5, "{text}");
    let list = vars[1];
    assert_eq!([vars[0], vars[2], vars[3], vars[4]], ["2"; 4], "{text}");
    assert_eq!(lines[1], "2", "nproc inside: {text}");
    assert_eq!(
        lines[2], list,
        "the command's own affinity is the grant: {text} {err}"
    );
    assert_eq!(lines[3], "19", "at nice 19: {text}");
    assert!(err.contains(&format!("cpu 2 ({list})")), "{err}");
}

#[test]
fn two_concurrent_grants_do_not_share_a_cpu() {
    if cpus_here() < 4 {
        eprintln!("skipped: fewer than 4 CPUs");
        return;
    }
    let dir = lock_dir(REAL_CPU);
    let (fa, fb) = (dir.path().join("a"), dir.path().join("b"));
    let report = |f: &Path| {
        format!(
            "echo $$ > {0}.pid; grep Cpus_allowed_list /proc/self/status | cut -f2 > {0}.tmp; \
             mv {0}.tmp {0}; exec sleep 30",
            f.display()
        )
    };
    let mut a = vybelog(
        dir.path(),
        &["run", "--lock", "cpu=2", "--", "sh", "-c", &report(&fa)],
    )
    .env("VYBELOG_CPU_IDLE", "1024")
    .stderr(Stdio::null())
    .spawn()
    .expect("A");
    wait_for("A to report", || fa.exists());
    let mut b = vybelog(
        dir.path(),
        &["run", "--lock", "cpu=2", "--", "sh", "-c", &report(&fb)],
    )
    .env("VYBELOG_CPU_IDLE", "1024")
    .stderr(Stdio::null())
    .spawn()
    .expect("B");
    wait_for("B to report", || fb.exists());
    let read = |f: &Path| {
        vybelog_lock::cpu::parse_list(&std::fs::read_to_string(f).expect("list")).expect("list")
    };
    let (la, lb) = (read(&fa), read(&fb));
    assert_eq!((la.len(), lb.len()), (2, 2), "{la:?} {lb:?}");
    assert!(la.iter().all(|c| !lb.contains(c)), "shared: {la:?} {lb:?}");
    // Each command is ended by its own pid, and its run lets go.
    for (f, run) in [(&fa, &mut a), (&fb, &mut b)] {
        kill_pid_in(&f.with_extension("pid"));
        let _ = run.wait();
    }
}

#[test]
fn a_waiting_heavy_blocks_a_later_cpu_request_and_gets_the_box_when_the_running_ones_end() {
    let dir = lock_dir("[cpu]\ncapacity = \"auto\"\nreserve = 2\n");
    let run = |args: &[&str]| {
        let mut c = vybelog(dir.path(), args);
        fake_machine(&mut c, dir.path());
        c
    };
    let pidfile = dir.path().join("pid");
    let script = format!("echo $$ > {}; exec sleep 30", pidfile.display());
    let mut a = run(&[
        "run", "--lock", "cpu=1", "--no-cap", "--", "sh", "-c", &script,
    ])
    .stderr(Stdio::null())
    .spawn()
    .expect("A");
    wait_for("A to hold", || pidfile.exists());
    let marker = dir.path().join("timed");
    let mut heavy = run(&[
        "run",
        "--lock",
        "heavy",
        "--wait",
        "20",
        "--",
        "touch",
        marker.to_str().expect("utf8"),
    ])
    .stderr(Stdio::null())
    .spawn()
    .expect("heavy");
    wait_for("heavy to queue", || {
        records(dir.path())
            .iter()
            .any(|n| n.starts_with("heavy.owner."))
    });
    // Five CPUs of the pool are free, but the timed run waiting for the box comes first.
    let out = run(&[
        "run", "--lock", "cpu=1", "--wait", "2", "--no-cap", "--", "true",
    ])
    .output()
    .expect("B");
    assert_eq!(out.status.code(), Some(8));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("waiting for cpu") && err.contains("heavy"),
        "{err}"
    );
    assert!(!marker.exists(), "heavy ran beside a cpu grant");
    // A's command ends, A lets go, and heavy has the box.
    kill_pid_in(&pidfile);
    assert_eq!(a.wait().expect("A").code(), Some(137));
    wait_for("heavy to run", || marker.exists());
    assert_eq!(heavy.wait().expect("heavy").code(), Some(0));
    let st = run(&[
        "run", "--lock", "cpu=1", "--wait", "5", "--no-cap", "--", "true",
    ])
    .status()
    .expect("B again");
    assert_eq!(st.code(), Some(0));
}

#[test]
fn heavy_and_cpu_are_not_taken_in_one_run() {
    let dir = lock_dir("[cpu]\ncapacity = \"auto\"\nreserve = 2\n");
    let mut c = vybelog(
        dir.path(),
        &["run", "--lock", "heavy", "--lock", "cpu=2", "--", "true"],
    );
    fake_machine(&mut c, dir.path());
    let out = c.output().expect("run");
    assert!(!out.status.success() && out.status.code() != Some(8));
    assert!(String::from_utf8_lossy(&out.stderr).contains("whole machine"));
    assert!(records(dir.path()).is_empty());
}

/// A `lock run` started in its own pid namespace (as a sandboxed shell's is) holds cpu: a
/// reader outside sees it held, alive by its lock, and, once it is killed, dead, with its
/// CPU free. Before, that reader could only say UNKNOWN, for good. Skipped where the
/// kernel will not make a pid namespace.
#[test]
fn a_cpu_holder_in_another_pid_namespace_is_judged_by_its_lock() {
    let unshare = || {
        let mut c = Command::new("unshare");
        c.args([
            "--user",
            "--map-root-user",
            "--pid",
            "--fork",
            "--mount-proc",
            "--kill-child",
        ])
        .stdin(Stdio::null());
        c
    };
    if !unshare().arg("true").status().is_ok_and(|s| s.success()) {
        eprintln!("skipped: this environment cannot make a pid namespace");
        return;
    }
    let dir = lock_dir("[cpu]\ncapacity = \"auto\"\nreserve = 2\n");
    let mut inside = unshare();
    inside
        .args([
            BIN, "lock", "run", "--lock", "cpu=6", "--no-cap", "--", "sleep", "30",
        ])
        .env("VYBELOG_LOCK_DIR", dir.path())
        .stderr(Stdio::null());
    fake_machine(&mut inside, dir.path());
    let mut held = inside.spawn().expect("unshare");
    wait_for("the namespaced run to hold", || {
        records(dir.path())
            .iter()
            .any(|n| n.starts_with("cpu.owner."))
    });
    let list = |dir: &Path| {
        let mut c = vybelog(dir, &["list"]);
        fake_machine(&mut c, dir);
        String::from_utf8_lossy(&c.output().expect("list").stdout).into_owned()
    };
    let text = list(dir.path());
    assert!(
        text.contains("cpu 6/6 CPU on CPUs 1-3,5-7 held") && text.contains("alive by its lock"),
        "{text}"
    );
    assert!(!text.contains("DEAD"), "{text}");
    // Killed, with the namespace it made: its lock ends, and outside it is dead.
    held.kill().expect("kill");
    let _ = held.wait();
    let mut text = String::new();
    wait_for("the namespaced holder to read as dead", || {
        text = list(dir.path());
        text.contains("DEAD")
    });
    let mut c = vybelog(
        dir.path(),
        &[
            "run", "--lock", "cpu=6", "--wait", "5", "--no-cap", "--", "true",
        ],
    );
    fake_machine(&mut c, dir.path());
    assert_eq!(c.status().expect("run").code(), Some(0), "{text}");
}

/// The binary installed before this build, named by `VYBELOG_OLD_BIN` (a copy, never the
/// installed file): during an install, holders and waiters of the old build go on
/// running beside the new one on the same lock directory. Without the variable the
/// test is skipped.
fn old_binary() -> Option<String> {
    std::env::var("VYBELOG_OLD_BIN")
        .ok()
        .filter(|p| !p.is_empty() && Path::new(p).is_file())
}

/// Old and new binaries on one lock directory, both ways: `heavy` held by either is
/// respected by the other, a cpu request of the new waits for an old `heavy`, `memory`
/// is shared by the same slots, and each lists the other's holders as held. No
/// `resources.toml`, so each has its own built-in table.
#[test]
fn old_and_new_binaries_respect_each_others_locks() {
    let Some(old_bin) = old_binary() else {
        eprintln!("skipped: VYBELOG_OLD_BIN names no binary");
        return;
    };
    let dir = tempfile::tempdir().expect("tempdir");
    let meminfo = dir.path().join("meminfo");
    std::fs::write(
        &meminfo,
        "MemTotal: 65011712 kB\nMemAvailable: 62914560 kB\n",
    )
    .expect("w");
    std::fs::create_dir_all(dir.path().join("hwmon")).expect("hwmon");
    // Both always on this test's own directory: the old binary must never fall back to
    // the machine's lock directory.
    let with_env = |mut c: Command| {
        c.env("VYBELOG_LOCK_DIR", dir.path())
            .env("VYBELOG_MEMINFO", &meminfo)
            .env("VYBELOG_CPU_IDLE", "1024")
            .env("VYBELOG_HWMON", dir.path().join("hwmon"))
            .env_remove("VYBELOG_AGENT_NAME")
            .stdin(Stdio::null());
        c
    };
    let lock = |bin: &str, args: &[&str]| {
        let mut c = Command::new(bin);
        c.arg("lock").args(args);
        with_env(c)
    };
    let new = |args: &[&str]| lock(BIN, args);
    let old = |args: &[&str]| lock(&old_bin, args);
    let hold = |mut c: Command, pidfile: &Path| {
        let child = c.stderr(Stdio::null()).spawn().expect("spawn");
        wait_for("the holder's command to start", || pidfile.exists());
        child
    };
    let sleeper = |pidfile: &Path| format!("echo $$ > {}; exec sleep 30", pidfile.display());
    let list = |c: Command| {
        let mut c = c;
        String::from_utf8_lossy(&c.output().expect("list").stdout).into_owned()
    };

    // An old run holds heavy: the new one waits for it, and so does a new cpu request.
    let p = dir.path().join("p1");
    let s = sleeper(&p);
    let mut held = hold(old(&["run", "--lock", "heavy", "--", "sh", "-c", &s]), &p);
    let st = new(&["run", "--lock", "heavy", "--wait", "1", "--", "true"])
        .stderr(Stdio::null())
        .status()
        .expect("new heavy");
    assert_eq!(
        st.code(),
        Some(8),
        "the new binary took a heavy the old one holds"
    );
    let out = new(&[
        "run", "--lock", "cpu=1", "--wait", "2", "--no-cap", "--", "true",
    ])
    .output()
    .expect("new cpu");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(8), "{err}");
    assert!(err.contains("heavy is held"), "{err}");
    let text = list(new(&["list"]));
    assert!(
        text.contains("heavy held") && !text.contains("DEAD") && !text.contains("UNKNOWN"),
        "{text}"
    );
    kill_pid_in(&p);
    let _ = held.wait();

    // A new run holds heavy: the old one waits for it, and lists it as held.
    let p = dir.path().join("p2");
    let s = sleeper(&p);
    let mut held = hold(new(&["run", "--lock", "heavy", "--", "sh", "-c", &s]), &p);
    let st = old(&["run", "--lock", "heavy", "--wait", "1", "--", "true"])
        .stderr(Stdio::null())
        .status()
        .expect("old heavy");
    assert_eq!(
        st.code(),
        Some(8),
        "the old binary took a heavy the new one holds"
    );
    let text = list(old(&["list"]));
    assert!(
        text.contains("heavy held") && !text.contains("DEAD"),
        "{text}"
    );
    kill_pid_in(&p);
    let _ = held.wait();

    // memory is the same slots to both, each way.
    for (holder, asker) in [(old_bin.as_str(), BIN), (BIN, old_bin.as_str())] {
        let p = dir.path().join("pm");
        let _ = std::fs::remove_file(&p);
        let s = sleeper(&p);
        let mut held = hold(
            lock(
                holder,
                &[
                    "run",
                    "--lock",
                    "memory=40",
                    "--no-cap",
                    "--",
                    "sh",
                    "-c",
                    &s,
                ],
            ),
            &p,
        );
        let ask = |gb: &str, wait: &str| {
            lock(
                asker,
                &[
                    "run", "--lock", gb, "--wait", wait, "--no-cap", "--", "true",
                ],
            )
            .stderr(Stdio::null())
            .status()
            .expect("memory")
        };
        assert_eq!(
            ask("memory=10", "1").code(),
            Some(8),
            "48 GB were granted as 50"
        );
        let st = ask("memory=8", "2");
        assert_eq!(st.code(), Some(0), "the 8 GB left were not granted");
        kill_pid_in(&p);
        let _ = held.wait();
    }

    // A new cpu holder's record reads as held to the old binary.
    let p = dir.path().join("p3");
    let s = sleeper(&p);
    let mut held = hold(
        new(&["run", "--lock", "cpu=1", "--no-cap", "--", "sh", "-c", &s]),
        &p,
    );
    let text = list(old(&["list"]));
    assert!(
        text.contains("cpu") && text.contains("held") && !text.contains("DEAD"),
        "{text}"
    );
    kill_pid_in(&p);
    let _ = held.wait();
}

/// `lock run --expect` records how long the step should take; `lock list` flags the hold
/// overdue past it, and idle (its processes using little CPU for minutes) while someone
/// waits, and marks the line for attention. `lock run --help` states the rule.
#[test]
fn lock_list_flags_an_overdue_and_an_idle_hold() {
    let dir = lock_dir("[cpu]\ncapacity = \"auto\"\nreserve = 2\n");
    let run = |args: &[&str]| {
        let mut c = vybelog(dir.path(), args);
        fake_machine(&mut c, dir.path());
        c
    };
    let pidfile = dir.path().join("pid");
    let script = format!("echo $$ > {}; exec sleep 30", pidfile.display());
    let mut a = run(&[
        "run", "--lock", "heavy", "--expect", "10", "--", "sh", "-c", &script,
    ])
    .stderr(Stdio::null())
    .spawn()
    .expect("A");
    wait_for("A to hold", || pidfile.exists());
    let record = the_record(dir.path());
    let holder = record
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("heavy.owner."))
        .expect("holder")
        .to_owned();
    let mut json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&record).expect("read")).expect("json");
    assert_eq!(json["expect_min"], 10);
    let list =
        || String::from_utf8_lossy(&run(&["list"]).output().expect("list").stdout).into_owned();
    assert!(!list().contains("OVERDUE"));
    json["granted_at"] = (chrono::Utc::now() - chrono::Duration::minutes(11))
        .to_rfc3339()
        .into();
    std::fs::write(&record, serde_json::to_vec(&json).expect("json")).expect("age");
    let text = list();
    assert!(
        text.contains("! heavy held, OVERDUE (held 11m, expected 10m)"),
        "{text}"
    );
    // The run measured its own tree at the start; six idle minutes later, with a cpu
    // request waiting behind it, it is flagged idle.
    let live = dir.path().join(format!("heavy.live.{holder}"));
    wait_for("the run to mark its start", || {
        std::fs::read_to_string(&live).is_ok_and(|t| t.starts_with("busy_at "))
    });
    let then = chrono::Utc::now() - chrono::Duration::minutes(6);
    std::fs::write(&live, format!("busy_at {}\n", then.to_rfc3339())).expect("idle");
    assert!(!list().contains("IDLE"), "idle with nobody waiting");
    let mut b = run(&[
        "run", "--lock", "cpu=1", "--wait", "20", "--no-cap", "--", "true",
    ])
    .stderr(Stdio::null())
    .spawn()
    .expect("B");
    wait_for("B to wait", || {
        records(dir.path())
            .iter()
            .any(|n| n.starts_with("cpu.owner."))
    });
    let text = list();
    assert!(
        text.contains("IDLE (its processes used little CPU for 6m while 1 wait)"),
        "{text}"
    );
    kill_pid_in(&pidfile);
    let _ = a.wait();
    assert_eq!(b.wait().expect("B").code(), Some(0));

    let help = vybelog(dir.path(), &["run", "--help"])
        .output()
        .expect("help");
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(
        help.contains("one CPU-heavy step") && help.contains("--expect"),
        "{help}"
    );
}
