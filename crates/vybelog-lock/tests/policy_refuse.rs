//! The refuser: fail fast, and say who to go and look at.
//!
//! This is the batch launcher's policy. It exits rather than queue, because a
//! second batch would not merely be slow -- it would archive the first batch's node
//! logs and record runs under the wrong manifest.

use std::time::{Duration, Instant};

use vybelog_lock::{Acquire, LockError, LockManager, LockName, LockState};

#[test]
fn the_second_acquirer_is_refused_and_told_exactly_who_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let _first = locks
        .acquire(&sim, Acquire::Refuse, "agent-alpha: aiding sweep, batch 7")
        .unwrap();

    let started = Instant::now();
    let err = locks
        .acquire(&sim, Acquire::Refuse, "agent-beta")
        .expect_err("the lock is held");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the refuser must fail, not wait; , took {:?}",
        started.elapsed()
    );

    let LockError::Busy { name, holder } = err else {
        panic!("expected Busy, got {err}");
    };
    assert_eq!(name.as_str(), "sim");

    let holder = holder.expect("a refusal that does not name the holder is the old bug");
    assert_eq!(
        holder.pid(),
        Some(i32::try_from(std::process::id()).unwrap())
    );
    assert_eq!(
        holder.holder_desc(),
        Some("agent-alpha: aiding sweep, batch 7")
    );
    assert_eq!(holder.state(), LockState::Held);
    assert!(!holder.is_stale(), "the holder is this very process");
    assert!(holder.start_time().is_some_and(|t| t > 0));
}

#[test]
fn a_refusal_is_contention_not_breakage() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let build = LockName::new("build").unwrap();

    let _first = locks
        .acquire(&build, Acquire::Refuse, "cargo build")
        .unwrap();
    let err = locks
        .acquire(&build, Acquire::Refuse, "cargo test")
        .unwrap_err();

    // The original script exited 8 for this case and let everything else fall through
    // to the generic error path; callers need the same distinction.
    assert!(err.is_contention());
    assert!(err.holder().is_some());
    // The refusal renders as one line an operator can act on.
    let rendered = err.to_string();
    assert!(rendered.contains("build"), "{rendered}");
    assert!(rendered.contains("cargo build"), "{rendered}");
}

#[test]
fn the_lock_is_available_again_once_the_holder_goes_away() {
    let dir = tempfile::tempdir().unwrap();
    let locks = LockManager::with_dir(dir.path()).unwrap();
    let sim = LockName::new("sim").unwrap();

    let first = locks.acquire(&sim, Acquire::Refuse, "one").unwrap();
    assert!(locks.acquire(&sim, Acquire::Refuse, "two").is_err());
    drop(first);
    let _second = locks
        .acquire(&sim, Acquire::Refuse, "two")
        .expect("released locks are free");
}
