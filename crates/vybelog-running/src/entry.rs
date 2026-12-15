//! One recorded process.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use vybelog_lock::{Liveness, ProcIdentity};

/// Who a recorded process belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    /// The agent that left it, as the graph names agents.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The track it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
}

/// An entry as it lives in its file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Format version.
    pub v: u32,
    /// `prc-` and twelve hex digits.
    pub id: String,
    /// The process id, as the host sees it. Absent for a held directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<i32>,
    /// Start time from `/proc/<pid>/stat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_time: Option<u64>,
    /// The boot the start time belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
    /// The inode of the pid namespace the pid belongs to. Absent in entries
    /// written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pidns: Option<u64>,
    /// Its command line when recorded.
    #[serde(default)]
    pub cmdline: String,
    /// What it is for.
    pub purpose: String,
    /// The command that stops it. Shown, never run.
    pub stop: String,
    /// Ports and directories it holds.
    #[serde(default)]
    pub holds: Vec<String>,
    /// Who it belongs to.
    #[serde(default)]
    pub owner: Owner,
    /// The harness process of the owning agent, where known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<ProcIdentity>,
    /// Seconds since the epoch when recorded.
    pub created: u64,
    /// The owning agent has ended (its `SubagentStop` was seen).
    #[serde(default)]
    pub owner_ended: bool,
    /// When the process was first seen dead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_since: Option<u64>,
    /// The file could not be read as an entry (a torn write): only the id is
    /// known, from the file's name. Never written back.
    #[serde(skip)]
    pub unreadable: bool,
}

impl Entry {
    /// What stands for an entry whose file could not be read: its id and
    /// nothing else, so that it is shown as unknown instead of vanishing.
    pub(crate) fn unreadable(id: String, created: u64) -> Self {
        Self {
            v: 1,
            id,
            pid: None,
            start_time: None,
            boot_id: None,
            pidns: None,
            cmdline: String::new(),
            purpose: "(unreadable record)".to_owned(),
            stop: String::new(),
            holds: Vec::new(),
            owner: Owner::default(),
            harness: None,
            created,
            owner_ended: false,
            dead_since: None,
            unreadable: true,
        }
    }

    /// The process identity, when a pid was recorded.
    pub fn identity(&self) -> Option<ProcIdentity> {
        Some(ProcIdentity {
            pid: self.pid?,
            start_time: self.start_time?,
            boot_id: self.boot_id.clone(),
            pidns: self.pidns,
        })
    }

    /// Whether the recorded process is running, gone, or cannot be told from
    /// this pid namespace. An entry with no pid (a held directory) stays live
    /// until it is forgotten, and so does one whose file could not be read.
    pub fn liveness(&self) -> Liveness {
        match (self.pid, self.identity()) {
            (None, _) => Liveness::Live,
            (Some(_), Some(id)) => id.liveness(),
            // A pid with no start time cannot be told from a recycled one.
            (Some(pid), None) => {
                if !vybelog_lock::proc_stat::pid_namespace()
                    .is_none_or(|here| self.pidns.is_none_or(|then| then == here))
                {
                    Liveness::Unknown
                } else if vybelog_lock::proc_stat::read_stat(pid).is_some() {
                    Liveness::Live
                } else {
                    Liveness::Dead
                }
            }
        }
    }

    /// Whether the recorded process is not known to be gone. One that cannot
    /// be judged from this pid namespace counts as there: nothing is stamped
    /// dead or pruned on a guess.
    pub fn is_alive(&self) -> bool {
        self.liveness() != Liveness::Dead
    }

    /// Whether the owning agent has ended: its `SubagentStop` was seen, or
    /// its recorded harness process is known to be gone.
    pub fn owner_ended(&self) -> bool {
        self.owner_ended || self.harness.as_ref().is_some_and(ProcIdentity::is_dead)
    }

    /// Whether `agent` is this entry's owner. Names are `role@id`; the id
    /// alone identifies an agent when the role was spelled differently.
    pub fn owned_by_agent(&self, agent: &str) -> bool {
        let Some(mine) = self.owner.agent.as_deref() else {
            return false;
        };
        if mine == agent {
            return true;
        }
        match (mine.rsplit_once('@'), agent.rsplit_once('@')) {
            (Some((_, a)), Some((_, b))) => !a.is_empty() && a == b,
            _ => false,
        }
    }
}

/// What a caller supplies to record a process.
#[derive(Debug, Clone, Default)]
pub struct NewEntry {
    /// The process, already confirmed against the host's `/proc`.
    pub identity: Option<ProcIdentity>,
    /// Its command line.
    pub cmdline: String,
    /// What it is for.
    pub purpose: String,
    /// The command that stops it.
    pub stop: String,
    /// Ports and directories it holds.
    pub holds: Vec<String>,
    /// Who it belongs to.
    pub owner: Owner,
    /// The owning agent's harness process.
    pub harness: Option<ProcIdentity>,
}

impl NewEntry {
    pub(crate) fn into_entry(self, created: u64) -> Entry {
        let mut h = DefaultHasher::new();
        if let Some(i) = &self.identity {
            i.pid.hash(&mut h);
            i.start_time.hash(&mut h);
            i.boot_id.hash(&mut h);
        }
        self.purpose.hash(&mut h);
        self.cmdline.hash(&mut h);
        created.hash(&mut h);
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos())
            .hash(&mut h);
        let id = format!("prc-{:012x}", h.finish() & 0xffff_ffff_ffff);
        Entry {
            v: 1,
            id,
            pid: self.identity.as_ref().map(|i| i.pid),
            start_time: self.identity.as_ref().map(|i| i.start_time),
            boot_id: self.identity.as_ref().and_then(|i| i.boot_id.clone()),
            pidns: self.identity.as_ref().and_then(|i| i.pidns),
            cmdline: self.cmdline,
            purpose: self.purpose,
            stop: self.stop,
            holds: self.holds,
            owner: self.owner,
            harness: self.harness,
            created,
            owner_ended: false,
            dead_since: None,
            unreadable: false,
        }
    }
}
