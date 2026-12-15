//! Stale holders are detected, never guessed.
//!
//! The owner file in the original lock outlived its process: kill a batch and the next
//! run refused to start against an owner file for a pid that no longer existed, and
//! reported the holder as `<unknown>`. Recording the process *start time* next to the
//! pid turns that into a decision, because pids are recycled and `(pid, start_time)`
//! is not.
//!
//! These tests fabricate owner files as raw JSON on purpose. The on-disk format is
//! documented and an operator is expected to read it with `cat` and `jq`, so a change
//! that breaks these string literals is a change that breaks them too.

use std::fs;

use vybelog_lock::{Acquire, LockManager, LockName, LockState, proc_stat};

/// A pid that cannot exist: the kernel wraps before it ever allocates `pid_max`.
fn never_allocated_pid() -> i32 {
    fs::read_to_string("/proc/sys/kernel/pid_max")
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

fn write_owner(dir: &std::path::Path, stem: &str, pid: i32, start_time: u64, boot_id: &str) {
    let json = format!(
        r#"{{
  "v": 1,
  "name": "{stem}",
  "pid": {pid},
  "start_time": {start_time},
  "boot_id": {boot_id},
  "acquired_at": "2026-09-10T12:00:00Z",
  "desc": "agent-alpha: aiding sweep, batch 7"
}}"#
    );
    fs::write(dir.join(format!("{stem}.owner")), json).unwrap();
}

fn my_start_time() -> u64 {
    proc_stat::read_stat(i32::try_from(std::process::id()).unwrap())
        .unwrap()
        .start_time
}

#[test]
fn an_owner_file_for_a_pid_that_is_not_running_is_stale() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    write_owner(dir.path(), "sim", never_allocated_pid(), 12_345, "null");

    let info = locks.probe(&sim).unwrap().expect("the metadata is there");
    assert!(!info.held, "nobody holds the kernel lock");
    assert_eq!(info.state(), LockState::StaleMetadata);
    assert!(info.is_stale());
    assert!(!info.holder.as_ref().unwrap().live);

    // And the report says so, instead of shrugging.
    let rendered = info.to_string();
    assert!(rendered.contains("stale owner file"), "{rendered}");
    assert!(rendered.contains("FREE"), "{rendered}");
}

#[test]
fn a_recycled_pid_is_detected_by_its_start_time() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    // This process is very much alive, so a pid-only check would call it a live
    // holder. The recorded start time belongs to whatever used to own the pid.
    let me = i32::try_from(std::process::id()).unwrap();
    write_owner(dir.path(), "sim", me, my_start_time() - 1, "null");

    let info = locks.probe(&sim).unwrap().expect("the metadata is there");
    assert!(
        !info.holder.as_ref().unwrap().live,
        "a live pid with the wrong start time is a recycled pid, not the holder"
    );
    assert_eq!(info.state(), LockState::StaleMetadata);
}

#[test]
fn metadata_from_a_previous_boot_is_stale_even_if_pid_and_start_time_match() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    // Start times are ticks since boot, so they are only comparable within one boot.
    // A lock directory that is not on a tmpfs survives a reboot; this is what stops a
    // brand new process matching a dead one by coincidence.
    let me = i32::try_from(std::process::id()).unwrap();
    write_owner(
        dir.path(),
        "sim",
        me,
        my_start_time(),
        r#""00000000-0000-0000-0000-000000000000""#,
    );

    let info = locks.probe(&sim).unwrap().unwrap();
    assert!(!info.holder.as_ref().unwrap().live);
    assert_eq!(info.state(), LockState::StaleMetadata);
}

#[test]
fn a_live_holder_is_reported_live() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _guard = locks
        .acquire(&sim, Acquire::Refuse, "agent-alpha: aiding sweep")
        .unwrap();

    let info = locks.probe(&sim).unwrap().expect("held");
    assert!(info.held);
    assert_eq!(info.state(), LockState::Held);
    assert!(!info.is_stale());
    assert_eq!(info.pid(), Some(i32::try_from(std::process::id()).unwrap()));
    assert_eq!(info.start_time(), Some(my_start_time()));
    assert!(info.acquired_at().is_some());
}

#[test]
fn a_held_lock_whose_owner_file_names_a_dead_process_is_unattributed() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    // This is the fingerprint of the original fd bug seen from outside: the lock is
    // genuinely held, but the process named in the owner file is long gone, because
    // what is really holding it is a descriptor that leaked into a child.
    let _guard = locks.acquire(&sim, Acquire::Refuse, "the harness").unwrap();
    write_owner(dir.path(), "sim", never_allocated_pid(), 12_345, "null");

    let info = locks.probe(&sim).unwrap().unwrap();
    assert!(info.held, "the kernel lock really is held");
    assert_eq!(info.state(), LockState::HeldUnattributed);
    assert!(
        info.is_stale(),
        "the metadata does not describe a live holder"
    );
    assert!(
        info.state().is_held(),
        "`is_stale` must never be read as permission to break the lock"
    );

    let rendered = info.to_string();
    assert!(rendered.contains("is held"), "{rendered}");
    assert!(rendered.contains("surviving child"), "{rendered}");
}

#[test]
fn stale_metadata_never_stops_anyone_acquiring() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    write_owner(dir.path(), "sim", never_allocated_pid(), 12_345, "null");

    // The owner file is reporting, never exclusion. The original lock's owner file was
    // also never load-bearing -- but nothing said so, and the leftover file is what
    // made the next operator believe the machine was busy.
    let guard = locks
        .acquire(&sim, Acquire::Refuse, "next batch")
        .expect("a leftover file must never hold a lock");
    assert_eq!(
        guard.info().pid(),
        Some(i32::try_from(std::process::id()).unwrap()),
        "acquiring overwrote the stale record"
    );
}

#[test]
fn an_unreadable_owner_file_does_not_stop_anyone_either() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    fs::write(dir.path().join("sim.owner"), "{ this is not json").unwrap();

    assert_eq!(
        locks.probe(&sim).unwrap(),
        None,
        "corrupt metadata is no metadata"
    );
    let _guard = locks
        .acquire(&sim, Acquire::Refuse, "next batch")
        .expect("a corrupt report file must never hold a lock");
}
