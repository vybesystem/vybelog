//! The single most important regression test in this crate.
//!
//! The bash lock this crate replaces held its descriptor on fd 9 and had to write
//! `9>&-` at every spawn site so that children would not inherit it. Where that was
//! forgotten the lock outlived the harness: kill the batch and the orphaned node
//! processes kept the lock held, so the next batch refused to start against an owner
//! file whose process no longer existed and reported the holder as `<unknown>`.
//!
//! [`cloexec_lock_is_not_inherited_by_a_spawned_child`] proves it cannot happen here.
//! [`control_a_descriptor_without_cloexec_is_inherited`] is the control experiment: it
//! reproduces the original bug with a hand-opened descriptor, so we know the first
//! test is actually capable of failing. A passing test that cannot fail proves nothing.

use std::process::{Child, Command};

use rustix::fs::{FlockOperation, Mode, OFlags};
use vybelog_lock::{Acquire, LockError, LockManager, LockName};

/// Kills the child however the test ends, so a stray `sleep` never keeps a lock.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn cloexec_lock_is_not_inherited_by_a_spawned_child() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let guard = locks
        .acquire(&sim, Acquire::Refuse, "batch: the harness")
        .unwrap();

    // Spawned while the lock is held, exactly as the harness spawned every node.
    let mut child = ChildGuard(Command::new("sleep").arg("30").spawn().unwrap());

    // The harness goes away -- dropped here, killed in production.
    drop(guard);

    assert!(
        child.0.try_wait().unwrap().is_none(),
        "the child must still be running, or this test proves nothing"
    );

    let next = locks
        .acquire(&sim, Acquire::Refuse, "next batch")
        .expect("lock must be free: a child must never inherit the lock descriptor");
    drop(next);
}

#[test]
fn control_a_descriptor_without_cloexec_is_inherited() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    // Hand-rolled to reproduce the original bug: same file, same flock, but the
    // descriptor is opened *without* O_CLOEXEC. This also pins the documented on-disk
    // layout -- if the lock file were named anything else, this test would stop
    // testing what it claims to.
    let lock_path = dir.path().join("sim.lock");
    let fd = rustix::fs::open(
        &lock_path,
        OFlags::RDONLY | OFlags::CREATE,
        Mode::from_raw_mode(0o600),
    )
    .unwrap();
    rustix::fs::flock(&fd, FlockOperation::NonBlockingLockExclusive).unwrap();

    let mut child = ChildGuard(Command::new("sleep").arg("30").spawn().unwrap());

    // The "harness" closes its descriptor and exits. The lock should be gone with it.
    drop(fd);

    let err = locks
        .acquire(&sim, Acquire::Refuse, "next batch")
        .expect_err("this is the bug: the child inherited the descriptor and holds the lock");
    assert!(matches!(err, LockError::Busy { .. }), "got {err}");

    // And prove it is the *child* holding it, not some descriptor we forgot about:
    // reap it and the lock frees itself.
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let _recovered = locks
        .acquire(&sim, Acquire::Refuse, "next batch")
        .expect("the lock was held by the child and nothing else");
}
