//! Named locks: work that shares nothing physical must not queue.
//!
//! A single global lock was the first thing tried, and it serialised two reviewers who
//! touched nothing but source files. A lock scoped only to the device was the second,
//! and a rebuild swapped a binary out from under another agent's running experiment.
//! Hence one lock per resource.

use vybelog_lock::{Acquire, LockError, LockManager, LockName};

#[test]
fn different_names_do_not_block_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();

    let names = ["sim", "gpu0", "device:px4", "build", "machine"];
    let mut held = Vec::new();
    for name in names {
        let name = LockName::new(name).unwrap();
        held.push(
            locks
                .acquire(&name, Acquire::Refuse, "reviewer: reading code")
                .unwrap_or_else(|e| panic!("`{name}` should be independent of the rest: {e}")),
        );
    }
    assert_eq!(held.len(), names.len());
}

#[test]
fn the_same_name_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _first = locks.acquire(&sim, Acquire::Refuse, "batch one").unwrap();
    let err = locks
        .acquire(&sim, Acquire::Refuse, "batch two")
        .expect_err("two batches must never hold `sim` at once");
    assert!(matches!(err, LockError::Busy { .. }), "got {err}");
}

#[test]
fn devices_are_distinct_locks_even_though_they_share_a_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();

    let px4 = LockName::new("device:px4").unwrap();
    let px5 = LockName::new("device:px5").unwrap();

    let _a = locks.acquire(&px4, Acquire::Refuse, "arm a").unwrap();
    let _b = locks
        .acquire(&px5, Acquire::Refuse, "arm b")
        .expect("two different airframes are two different locks");

    // ... and the encoding really did land on disk the way the docs say it did.
    assert!(dir.path().join("device%3Apx4.lock").exists());
    assert!(dir.path().join("device%3Apx5.owner").exists());
}

#[test]
fn a_lock_directory_is_the_unit_of_isolation() {
    // Two managers on two directories are two independent universes: this is what
    // lets the test suite run in parallel without a global mutex, and what lets an
    // operator stand up a scratch lock directory without touching the real one.
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let locks_a = LockManager::with_dir(a.path()).unwrap();
    let locks_b = LockManager::with_dir(b.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _held = locks_a.acquire(&sim, Acquire::Refuse, "a").unwrap();
    let _also = locks_b
        .acquire(&sim, Acquire::Refuse, "b")
        .expect("a different directory is a different lock");
}
