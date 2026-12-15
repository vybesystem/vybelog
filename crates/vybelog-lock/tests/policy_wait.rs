//! The waiter: same lock file, opposite policy.
//!
//! This is the benchmark script's policy -- it only needs the machine *eventually*, so it
//! queues (the script's default was `LOCK_WAIT_S=5400`) and gives up rather than hang
//! forever. The per-acquire policy is the point: the refuser and the waiter contend
//! for the same named lock at the same time and both behave correctly.

// The threads below return `acquire`'s own `Result` so the test can inspect
// the error the waiter got. Boxing it there to satisfy this lint would test a
// different type from the one callers receive.
#![allow(clippy::result_large_err)]

use std::thread;
use std::time::{Duration, Instant};

use vybelog_lock::{Acquire, LockError, LockManager, LockName};

#[test]
fn a_waiter_queues_and_acquires_once_the_holder_releases() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let held = locks
        .acquire(&sim, Acquire::Refuse, "batch: holding")
        .unwrap();

    let waiter = {
        let locks = locks.clone();
        let sim = sim.clone();
        thread::spawn(move || {
            locks.acquire(
                &sim,
                Acquire::Wait {
                    timeout: Duration::from_secs(30),
                },
                "bench: AIDING=1",
            )
        })
    };

    let holding_for = Duration::from_millis(300);
    thread::sleep(holding_for);
    drop(held);

    let guard = waiter
        .join()
        .expect("the waiting thread must not panic")
        .expect("the lock was released well inside the timeout");

    let waited = guard.waited_for();
    assert!(
        waited > Duration::ZERO,
        "a queued waiter waited for no time"
    );
    // Deliberately a loose lower bound: the waiting thread starts its own clock a few
    // milliseconds after this one starts sleeping, so asserting the full hold time
    // would make the test a race on thread-spawn latency rather than on the lock.
    assert!(
        waited >= holding_for / 2,
        "waited {waited:?}, but the lock was held for {holding_for:?}"
    );
    assert!(
        waited < Duration::from_secs(30),
        "waited {waited:?}, which is the whole timeout"
    );
    // The handoff costs at most one backoff interval (capped at 1s); anything much
    // larger means the backoff has stopped being bounded.
    assert!(
        waited < holding_for + Duration::from_secs(20),
        "handoff latency {waited:?} is larger than the documented backoff ceiling"
    );
}

#[test]
fn a_wait_that_runs_out_reports_how_long_it_waited_and_who_held_it() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _held = locks
        .acquire(&sim, Acquire::Refuse, "agent-alpha: long mission")
        .unwrap();

    let timeout = Duration::from_millis(400);
    let started = Instant::now();
    let err = locks
        .acquire(&sim, Acquire::Wait { timeout }, "bench")
        .expect_err("nobody released it");
    let elapsed = started.elapsed();

    let LockError::Timeout {
        name,
        waited,
        holder,
    } = err
    else {
        panic!("expected Timeout, got {err}");
    };
    assert_eq!(name.as_str(), "sim");
    assert!(waited >= timeout, "gave up early after {waited:?}");
    assert!(
        elapsed < timeout + Duration::from_secs(20),
        "overshot the timeout by too much: {elapsed:?}"
    );
    let holder = holder.expect("a timeout must name the holder too");
    assert_eq!(
        holder.pid(),
        Some(i32::try_from(std::process::id()).unwrap())
    );
    assert_eq!(holder.holder_desc(), Some("agent-alpha: long mission"));
}

#[test]
fn an_uncontended_wait_does_not_sleep() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let gpu = LockName::new("gpu0").unwrap();

    let guard = locks
        .acquire(&gpu, Acquire::wait_secs(5400), "training run")
        .unwrap();
    // The first attempt happens before the clock is ever consulted, so a free lock is
    // taken as fast as it is under `Refuse`.
    assert!(guard.waited_for() < Duration::from_millis(50));
}

#[test]
fn a_zero_timeout_is_a_refusal_that_reports_as_a_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _held = locks.acquire(&sim, Acquire::Refuse, "holder").unwrap();
    let err = locks
        .acquire(
            &sim,
            Acquire::Wait {
                timeout: Duration::ZERO,
            },
            "waiter",
        )
        .unwrap_err();
    assert!(matches!(err, LockError::Timeout { .. }), "got {err}");
}

#[test]
fn a_refuser_and_a_waiter_contend_for_the_same_lock_correctly() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let held = locks.acquire(&sim, Acquire::Refuse, "batch").unwrap();

    // The refuser gives up at once...
    assert!(matches!(
        locks.acquire(&sim, Acquire::Refuse, "other batch"),
        Err(LockError::Busy { .. })
    ));

    // ...while the waiter, against the very same file, gets it.
    let waiter = {
        let locks = locks.clone();
        let sim = sim.clone();
        thread::spawn(move || locks.acquire(&sim, Acquire::wait_secs(30), "bench"))
    };
    thread::sleep(Duration::from_millis(100));
    drop(held);
    assert!(waiter.join().unwrap().is_ok());
}

#[test]
fn block_waits_indefinitely_and_then_takes_it() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let held = locks.acquire(&sim, Acquire::Refuse, "batch").unwrap();
    let blocker = {
        let locks = locks.clone();
        let sim = sim.clone();
        thread::spawn(move || locks.acquire(&sim, Acquire::Block, "supervised worker"))
    };

    thread::sleep(Duration::from_millis(200));
    assert!(!blocker.is_finished(), "it should still be blocked");
    drop(held);

    let guard = blocker
        .join()
        .unwrap()
        .expect("blocking always succeeds eventually");
    assert!(guard.waited_for() >= Duration::from_millis(100));
    // Unlike `Wait`, `Block` hands off the instant the kernel wakes it: there is no
    // backoff interval to pay.
    assert!(guard.waited_for() < Duration::from_secs(5));
}
