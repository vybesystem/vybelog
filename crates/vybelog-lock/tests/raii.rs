//! Releasing is a `Drop`, so there is no path that forgets it.
//!
//! The original script used `trap ... EXIT` to remove its owner file, which covers a
//! clean exit and an ordinary signal and nothing else. An RAII guard covers every
//! early return, every `?`, and an unwinding panic.

use std::panic::{self, AssertUnwindSafe};

use vybelog_lock::{Acquire, LockManager, LockName};

#[test]
fn dropping_the_guard_releases_the_lock_and_removes_the_owner_file() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    {
        let _guard = locks.acquire(&sim, Acquire::Refuse, "batch").unwrap();
        assert!(locks.is_held(&sim).unwrap());
        assert!(dir.path().join("sim.owner").exists());
    }

    assert!(!locks.is_held(&sim).unwrap());
    assert!(
        !dir.path().join("sim.owner").exists(),
        "the owner file must go with the lock, or the next operator reads a dead pid"
    );
    // The lock file itself stays: unlinking a file somebody may be blocked on splits
    // the lock across two inodes and lets two holders both believe they are alone.
    assert!(dir.path().join("sim.lock").exists());
}

#[test]
fn a_panic_while_holding_still_releases() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    // The "boom" panic message in the test output below is expected.
    let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
        let _guard = locks
            .acquire(&sim, Acquire::Refuse, "about to fail")
            .unwrap();
        panic!("boom");
    }));
    assert!(outcome.is_err(), "the panic must actually have happened");

    assert!(
        !locks.is_held(&sim).unwrap(),
        "an unwinding panic runs Drop; the lock must not survive it"
    );
    assert!(!dir.path().join("sim.owner").exists());
    let _next = locks
        .acquire(&sim, Acquire::Refuse, "recovering")
        .expect("a panicking holder must not wedge the fleet");
}

#[test]
fn explicit_release_surfaces_what_drop_can_only_log() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let build = LockName::new("build").unwrap();

    let guard = locks
        .acquire(&build, Acquire::Refuse, "cargo build")
        .unwrap();
    assert_eq!(guard.name(), &build);
    assert!(guard.info().held);
    guard.release().expect("a clean release reports no error");

    assert!(!locks.is_held(&build).unwrap());
}

#[test]
fn a_guard_carries_its_own_holder_record() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let guard = locks
        .acquire(&sim, Acquire::Refuse, "agent-alpha: batch 7")
        .unwrap();
    let info = guard.info();
    assert!(info.held);
    assert_eq!(info.pid(), Some(i32::try_from(std::process::id()).unwrap()));
    assert_eq!(info.holder_desc(), Some("agent-alpha: batch 7"));
    assert!(!info.is_stale());
    // What the guard believes and what a third party can see are the same thing.
    assert_eq!(locks.probe(&sim).unwrap().as_ref(), Some(info));
}

#[test]
fn locks_nest_by_name_without_deadlocking_themselves() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();

    // An agent that needs the device and the build tree takes both; the guards are
    // released in reverse order by the ordinary scoping rules.
    let device = LockName::new("device:px4").unwrap();
    let build = LockName::new("build").unwrap();
    let _d = locks.acquire(&device, Acquire::Refuse, "flight").unwrap();
    {
        let _b = locks.acquire(&build, Acquire::Refuse, "rebuild").unwrap();
        assert!(locks.is_held(&build).unwrap());
    }
    assert!(!locks.is_held(&build).unwrap());
    assert!(locks.is_held(&device).unwrap());
}
