//! A process named in a way that survives pid recycling and a reboot.

use serde::{Deserialize, Serialize};

use crate::proc_stat;

/// What can be said of a recorded process from where the reader stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Liveness {
    /// The very process is running.
    Live,
    /// It is not: it ended, its pid is another process now, or the machine
    /// rebooted.
    Dead,
    /// It cannot be judged from here: the reader is in another pid namespace
    /// than the one the identity was taken in, where `/proc` shows other
    /// processes under the same numbers. Nothing destructive may act on this.
    Unknown,
}

/// `(pid, start_time, boot_id)` and the pid namespace they were taken in: the
/// identity a lock holder, a recorded process and a harness are all named by.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcIdentity {
    /// The process id.
    pub pid: i32,
    /// Field 22 of `/proc/<pid>/stat`, in clock ticks since boot.
    pub start_time: u64,
    /// The kernel's boot id when this was taken, where it can be read.
    pub boot_id: Option<String>,
    /// The inode of the pid namespace the pid belongs to. Absent in records
    /// written before it was recorded, which are judged as they always were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pidns: Option<u64>,
}

impl ProcIdentity {
    /// The identity of the live process `pid`, or `None` if there is none.
    #[must_use]
    pub fn of(pid: i32) -> Option<Self> {
        let stat = proc_stat::read_stat(pid)?;
        if stat.is_zombie() {
            return None;
        }
        Some(Self {
            pid,
            start_time: stat.start_time,
            boot_id: proc_stat::boot_id(),
            pidns: proc_stat::pid_namespace(),
        })
    }

    /// Whether a reader whose pid namespace is `reader` can judge this identity.
    #[must_use]
    pub fn comparable_from(&self, reader: Option<u64>) -> bool {
        match (self.pidns, reader) {
            (Some(recorded), Some(here)) => recorded == here,
            // One side unknown: judged as before the namespace was recorded.
            _ => true,
        }
    }

    /// [`Self::liveness`] for a reader in the pid namespace `reader`.
    #[must_use]
    pub fn liveness_from(&self, reader: Option<u64>) -> Liveness {
        if let (Some(then), Some(now)) = (&self.boot_id, proc_stat::boot_id())
            && *then != now
        {
            return Liveness::Dead;
        }
        if !self.comparable_from(reader) {
            return Liveness::Unknown;
        }
        if self.start_time != 0 && proc_stat::is_live(self.pid, self.start_time) {
            Liveness::Live
        } else {
            Liveness::Dead
        }
    }

    /// Whether this exact process is running, ended, or cannot be told from here.
    #[must_use]
    pub fn liveness(&self) -> Liveness {
        self.liveness_from(proc_stat::pid_namespace())
    }

    /// Whether this exact process is still running: the same pid, the same
    /// start time, and the same boot. False for a process that cannot be judged
    /// from this pid namespace; use [`Self::is_dead`] to decide anything
    /// destructive.
    #[must_use]
    pub fn is_live(&self) -> bool {
        self.liveness() == Liveness::Live
    }

    /// Whether this process is known to be gone. Not true of one that merely
    /// cannot be seen from this pid namespace.
    #[must_use]
    pub fn is_dead(&self) -> bool {
        self.liveness() == Liveness::Dead
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_live_and_a_forged_one_is_not() {
        let me = i32::try_from(std::process::id()).expect("pid fits");
        let id = ProcIdentity::of(me).expect("self is visible");
        assert!(id.is_live());
        let forged = ProcIdentity {
            start_time: id.start_time + 1,
            ..id.clone()
        };
        assert!(!forged.is_live());
        let other_boot = ProcIdentity {
            boot_id: Some("not-this-boot".into()),
            ..id
        };
        assert!(!other_boot.is_live());
        assert!(ProcIdentity::of(0).is_none());
    }

    /// An identity taken in another pid namespace is neither live nor dead here,
    /// whatever `/proc` shows under that pid; one with no namespace recorded is
    /// judged as before.
    #[test]
    fn another_pid_namespace_is_unknown_never_dead() {
        let me = i32::try_from(std::process::id()).expect("pid fits");
        let id = ProcIdentity::of(me).expect("self is visible");
        let here = Some(1000);
        let at_home = ProcIdentity {
            pidns: here,
            ..id.clone()
        };
        assert_eq!(at_home.liveness_from(here), Liveness::Live);
        // The same pid and start time, recorded elsewhere: this process is not it.
        let elsewhere = ProcIdentity {
            pidns: Some(2000),
            ..id.clone()
        };
        assert_eq!(elsewhere.liveness_from(here), Liveness::Unknown);
        let gone = ProcIdentity {
            start_time: id.start_time + 1,
            ..elsewhere.clone()
        };
        assert_eq!(gone.liveness_from(here), Liveness::Unknown);
        // A reboot is certain whatever the namespace.
        let rebooted = ProcIdentity {
            boot_id: Some("not-this-boot".into()),
            ..elsewhere
        };
        assert_eq!(rebooted.liveness_from(here), Liveness::Dead);
        // An old record, with no namespace, keeps today's behaviour.
        let old = ProcIdentity {
            pidns: None,
            ..gone
        };
        assert_eq!(old.liveness_from(here), Liveness::Dead);
        // And a reader that cannot read its own namespace judges as before.
        let unreadable = ProcIdentity {
            pidns: Some(7),
            start_time: id.start_time + 1,
            ..id
        };
        assert_eq!(unreadable.liveness_from(None), Liveness::Dead);
    }
}
