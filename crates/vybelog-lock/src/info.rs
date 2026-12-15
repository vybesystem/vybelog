//! What is known about a named lock: the kernel's answer and the holder's claim.

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::LockName;
use crate::{Liveness, ProcIdentity};

/// The owner file as it is written to disk, next to the lock file.
///
/// This is a stable, boring JSON document on purpose: an operator with nothing but
/// `cat` and `jq` must be able to answer "who holds the sim?" without this crate,
/// the way `cat` of the old single-lock owner file used to answer it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct OwnerRecord {
    /// Format version. Present so a future field can be added without a reader of an
    /// older version guessing.
    pub(crate) v: u32,
    pub(crate) name: String,
    pub(crate) pid: i32,
    pub(crate) start_time: u64,
    #[serde(default)]
    pub(crate) boot_id: Option<String>,
    /// The pid namespace the pid belongs to; absent in older owner files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pidns: Option<u64>,
    pub(crate) acquired_at: DateTime<Utc>,
    pub(crate) desc: String,
}

impl OwnerRecord {
    pub(crate) const VERSION: u32 = 1;

    /// Resolve the recorded claim against the running system.
    pub(crate) fn into_holder(self) -> Holder {
        // The identity checks the boot and the pid namespace before it looks at
        // `/proc`: a start time means something only within the boot that produced
        // it, and a pid only within its namespace. Recorded elsewhere, the holder
        // is neither live nor gone from here.
        let liveness = ProcIdentity {
            pid: self.pid,
            start_time: self.start_time,
            boot_id: self.boot_id,
            pidns: self.pidns,
        }
        .liveness();
        Holder {
            pid: self.pid,
            start_time: self.start_time,
            acquired_at: self.acquired_at,
            desc: self.desc,
            live: liveness == Liveness::Live,
            unknown: liveness == Liveness::Unknown,
        }
    }
}

/// The process that claims to hold a lock, and whether it is still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holder {
    /// Pid recorded when the lock was taken.
    pub pid: i32,
    /// Start time of that pid in clock ticks since boot, from `/proc/<pid>/stat`
    /// field 22.
    ///
    /// `0` means the value could not be read at acquire time (no `/proc`), and
    /// degrades [`Holder::live`] to a bare "does this pid exist" check.
    pub start_time: u64,
    /// When the lock was taken.
    pub acquired_at: DateTime<Utc>,
    /// Free-text description supplied by the holder: which agent, which task.
    pub desc: String,
    /// Whether a process with this pid **and** this start time exists right now.
    ///
    /// This is the field that replaces the old `<unknown>`: `false` means the owner
    /// file outlived its process (or the pid was recycled into somebody else), not
    /// that the holder is a mystery.
    pub live: bool,
    /// The owner file was written in another pid namespace than this reader's,
    /// so neither `live` nor "gone" can be said. Nothing may signal or clear it.
    #[serde(default)]
    pub unknown: bool,
}

/// The state of a named lock, combining the kernel's answer with the holder's claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockState {
    /// Nobody holds the kernel lock and no owner file is lying around.
    Free,
    /// The kernel lock is held and the owner file names a live process. The normal
    /// case, and the only one where "go talk to that agent" is sound advice.
    Held,
    /// The kernel lock is held, but nothing attributes it: either there is no owner
    /// file, or the process it names is gone. This is the signature of a descriptor
    /// that leaked into a child — the failure that made a killed batch keep its lock
    /// while every report said the holder was `<unknown>`.
    HeldUnattributed,
    /// Nobody holds the kernel lock, but an owner file remains. The holder died
    /// hard — SIGKILL, or a panic that aborted — so the kernel dropped the `flock`
    /// while the metadata stayed behind. The lock is free; the file is litter.
    StaleMetadata,
}

impl LockState {
    /// Whether the resource is actually locked right now.
    ///
    /// This is the only question that matters before doing work, and it is answered
    /// by the kernel, never by the presence of a file.
    #[must_use]
    pub fn is_held(self) -> bool {
        matches!(self, Self::Held | Self::HeldUnattributed)
    }
}

/// Everything [`crate::LockManager::probe`] could learn about one lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LockInfo {
    /// The lock this describes.
    pub name: LockName,
    /// Whether the kernel `flock` is held by somebody right now.
    ///
    /// Authoritative. Everything else in this struct is advisory reporting recovered
    /// from a file that the holder may never have got around to writing.
    pub held: bool,
    /// The owner file's claim, when there is one.
    pub holder: Option<Holder>,
}

impl LockInfo {
    /// The pid recorded by the holder, if any was recorded.
    #[must_use]
    pub fn pid(&self) -> Option<i32> {
        self.holder.as_ref().map(|h| h.pid)
    }

    /// The start time recorded by the holder, if any was recorded.
    #[must_use]
    pub fn start_time(&self) -> Option<u64> {
        self.holder.as_ref().map(|h| h.start_time)
    }

    /// When the holder took the lock, if it recorded that.
    #[must_use]
    pub fn acquired_at(&self) -> Option<DateTime<Utc>> {
        self.holder.as_ref().map(|h| h.acquired_at)
    }

    /// The holder's self-description, if any was recorded.
    #[must_use]
    pub fn holder_desc(&self) -> Option<&str> {
        self.holder.as_ref().map(|h| h.desc.as_str())
    }

    /// Classify this lock.
    #[must_use]
    pub fn state(&self) -> LockState {
        match (self.held, &self.holder) {
            (true, Some(h)) if h.live || h.unknown => LockState::Held,
            (true, _) => LockState::HeldUnattributed,
            (false, Some(_)) => LockState::StaleMetadata,
            (false, None) => LockState::Free,
        }
    }

    /// Whether the owner metadata fails to describe a live holder. A holder
    /// that cannot be judged from this pid namespace is not stale.
    ///
    /// **This is a reporting signal, not permission to break the lock.** It is true
    /// both when the lock is free with litter left over and when the lock is genuinely
    /// held by a process the metadata cannot name. Only [`LockState::is_held`] — the
    /// kernel's answer — decides whether the resource is in use.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        matches!(
            self.state(),
            LockState::StaleMetadata | LockState::HeldUnattributed
        )
    }
}

impl fmt::Display for LockInfo {
    /// One line, aimed at whoever is reading a refusal at 02:00.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.state(), &self.holder) {
            (LockState::Free, _) => write!(f, "`{}` is free", self.name),
            (LockState::Held, Some(h)) if h.unknown => write!(
                f,
                "`{}` is held; its owner file names pid {} ({}) since {}, which cannot be \
                 checked from this pid namespace",
                self.name,
                h.pid,
                h.desc,
                h.acquired_at.to_rfc3339()
            ),
            (LockState::Held, Some(h)) => write!(
                f,
                "`{}` is held by pid {} ({}) since {}",
                self.name,
                h.pid,
                h.desc,
                h.acquired_at.to_rfc3339()
            ),
            (LockState::HeldUnattributed, Some(h)) => write!(
                f,
                "`{}` is held, but pid {} from its owner file is gone (recorded {}, `{}`): \
                 the descriptor outlived the process that opened it — look for a surviving child",
                self.name,
                h.pid,
                h.acquired_at.to_rfc3339(),
                h.desc
            ),
            (LockState::HeldUnattributed, None) => write!(
                f,
                "`{}` is held by <unknown>: no owner file. Either the holder has not \
                 written it yet, or it inherited the descriptor from a process that is gone",
                self.name
            ),
            (LockState::StaleMetadata, Some(h)) if h.unknown => write!(
                f,
                "`{}` is FREE; its owner file names pid {} ({}, recorded {}), which cannot be \
                 checked from this pid namespace; the kernel lock is free",
                self.name,
                h.pid,
                h.desc,
                h.acquired_at.to_rfc3339()
            ),
            (LockState::StaleMetadata, Some(h)) => write!(
                f,
                "`{}` is FREE; stale owner file from pid {} ({}, recorded {}) — that process \
                 is gone, the kernel released the lock, only the metadata is left",
                self.name,
                h.pid,
                h.desc,
                h.acquired_at.to_rfc3339()
            ),
            // `state()` cannot produce either of these without a holder, but Display
            // must never be the thing that panics while reporting an incident.
            (LockState::Held | LockState::StaleMetadata, None) => {
                write!(f, "`{}`: state unknown, no owner metadata", self.name)
            }
        }
    }
}
