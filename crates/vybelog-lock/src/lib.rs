//! Named, machine-wide mutual-exclusion locks for agents that share one machine.
//!
//! This is tier-0 coordination: it has to work when everything above it is dead, so
//! it depends on nothing but the kernel and `/proc`, and it holds no state of its own
//! beyond a directory of files.
//!
//! # The incident this exists to prevent
//!
//! Two harnesses ran concurrently on one machine and each destroyed the other's runs.
//! They shared containers, `/dev/shm`, log paths, the cargo target directory and a
//! `pkill` teardown pattern. The symptom was not an error: it was one batch archiving
//! the *other* batch's node logs, so a run recorded under one arm's manifest had in
//! fact been flown under the other's environment. Nothing in the output said so.
//!
//! The fix was a `flock` on a shared file, and it worked — until the second bug. Every
//! spawn site had to close the lock descriptor by hand (`9>&-`), because children
//! inherit it otherwise; where that was forgotten the lock outlived the harness. Kill
//! the batch and the orphaned child processes kept the lock held, so the next batch
//! refused to start against an owner file whose process no longer existed, and
//! reported the holder as `<unknown>`.
//!
//! Everything in this crate is one of those two bugs made structurally impossible:
//!
//! * the lock descriptor is opened `O_CLOEXEC`, so no child can ever inherit it, at
//!   any spawn site, without anybody remembering anything;
//! * the holder is recorded as `(pid, start_time, boot_id)`, so "that process is gone"
//!   and "that pid belongs to somebody else now" are *detected*, never guessed;
//! * the lock is the kernel's `flock(2)`, and the owner file is advisory reporting
//!   that is never load-bearing for exclusion;
//! * locks are named per resource, so two agents that share nothing physical do not
//!   queue behind each other.
//!
//! # Usage
//!
//! ```
//! use std::time::Duration;
//! use vybelog_lock::{Acquire, LockManager, LockName};
//!
//! # let tmp = tempfile::tempdir()?;
//! // In production this is `LockManager::new()`, which honours `VYBELOG_LOCK_DIR`.
//! let locks = LockManager::with_dir(tmp.path())?;
//! let sim = LockName::new("device:px4")?;
//!
//! // The refuser: fail fast, and say who to go and look at.
//! match locks.acquire(&sim, Acquire::Refuse, "agent-alpha: aiding sweep") {
//!     Ok(guard) => {
//!         assert!(guard.waited_for() < Duration::from_secs(1)); // nobody was holding it
//!         // ... fly the mission; the lock is released when `guard` drops ...
//!     }
//!     Err(e) if e.is_contention() => eprintln!("not starting: {e}"),
//!     Err(e) => return Err(e.into()),
//! }
//!
//! // The waiter: same lock, opposite policy.
//! let guard = locks.acquire(&sim, Acquire::wait_secs(5400), "bench: AIDING=1")?;
//! println!("waited {:?}", guard.waited_for());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # On-disk layout
//!
//! For a lock named `device:px4`, in the lock directory:
//!
//! * `device%3Apx4.lock` — the file the kernel lock lives on. Created once and
//!   **never deleted**: unlinking a file that somebody may be blocked on splits the
//!   lock across two inodes, and then two holders both believe they are alone.
//! * `device%3Apx4.owner` — JSON, written after the lock is taken and removed before
//!   it is released. Readable with `cat` and `jq`, by design.
//!
//! # Platform
//!
//! Linux. `flock(2)` is portable, but holder liveness is not: it needs field 22 of
//! `/proc/<pid>/stat`, and a lock that cannot tell a live holder from a recycled pid
//! is the lock this crate replaced.
#![deny(missing_docs)]
// Tier-0 code does not get to panic on a path that reports why something else failed.
// Tests may unwrap freely; this applies to the library target only.
#![deny(clippy::unwrap_used)]
// `LockError` is ~128 bytes because `Busy` and `Timeout` carry the holder's identity,
// and that is the entire point of them: a refusal that does not say who to go and look
// at is the report that made the original incident take a day to find. Boxing it to
// save a stack copy on a path that has just failed to take a lock would be trading the
// only thing this error is for.
#![allow(clippy::result_large_err)]

#[cfg(not(target_os = "linux"))]
compile_error!(
    "vybelog-lock determines holder liveness from /proc/<pid>/stat and is Linux-only; \
     see the crate docs before porting it, because a port that drops the liveness \
     check silently reintroduces the bug this crate exists to fix"
);

mod error;
mod identity;
mod info;
mod manager;
mod name;
mod resources;

pub mod cpu;
pub mod hold;
pub mod proc_stat;

pub use error::LockError;
pub use identity::{Liveness, ProcIdentity};
pub use info::{Holder, LockInfo, LockState};
pub use manager::{Acquire, LOCK_DIR_ENV, LockGuard, LockManager};
pub use name::LockName;
pub use resources::{
    BUILTIN_TOML, MEMINFO_ENV, RESOURCES_FILE, Resource, Resources, mem_available_gib,
};
