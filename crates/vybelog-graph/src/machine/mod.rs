//! Machine state beside the graph: locks held and processes left running
//! (docs/06 §5 and §6).
//!
//! The graph records what happened; this is what is true now, read from the
//! kernel at the moment it is asked about and never stored. `resume` and the
//! `hold` tool read it through [`Machine`], so that a test can run without any
//! of it ([`NoMachine`]).
//!
//! `locks.rs` reads the locks, and `running.rs` the processes left running.

pub mod locks;
pub mod running;

use std::sync::Arc;

use vybelog_lock::LockManager;
use vybelog_running::Registry;

/// Whose machine state a read is about.
#[derive(Debug, Clone, Copy, Default)]
pub struct Owner<'a> {
    /// The track, where the caller has one.
    pub track: Option<&'a str>,
    /// The agent.
    pub agent: Option<&'a str>,
}

/// One line of machine state, as `resume` and `hold(action="list")` show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineLine {
    /// What the line is about: a lock name or a recorded process's id.
    pub id: String,
    /// The line, at most [`MachineLine::MAX_TEXT`] characters.
    pub text: String,
    /// Whether it needs a reader's attention: dead, orphaned, or blocking.
    pub attention: bool,
}

impl MachineLine {
    /// The longest `text`.
    pub const MAX_TEXT: usize = 200;
}

/// What is held and running, for an owner.
pub trait Machine: Send + Sync {
    /// Locks held by or waited for by `owner`.
    fn locks(&self, owner: &Owner<'_>) -> Vec<MachineLine>;

    /// Processes recorded by `owner`. `track_open` says whether a track is
    /// still open, so a process whose track closed is shown as orphaned.
    fn running(&self, owner: &Owner<'_>, track_open: &dyn Fn(&str) -> bool) -> Vec<MachineLine>;
}

/// Everything the machine holds or runs for `track`, on a blocking thread: the
/// running registry sweeps and fsyncs, which must not happen on the async
/// executor. `open` is the names of the open tracks.
pub async fn track_lines(
    machine: &Arc<dyn Machine>,
    track: &str,
    open: Vec<String>,
) -> Vec<MachineLine> {
    let machine = Arc::clone(machine);
    let track = track.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        let owner = Owner {
            track: Some(track.as_str()),
            agent: None,
        };
        let is_open = |name: &str| open.iter().any(|o| o == name);
        let mut lines = machine.locks(&owner);
        lines.extend(machine.running(&owner, &is_open));
        lines
    })
    .await;
    read.unwrap_or_else(|_| vec![read_failed()])
}

/// The one line a track's machine state gives when reading it failed: a panic
/// in the read must not panic the request that asked.
fn read_failed() -> MachineLine {
    MachineLine {
        id: "machine".to_string(),
        text: "the machine read failed, so locks held and processes running are not shown"
            .to_string(),
        attention: true,
    }
}

/// The real machine: the lock directory and the running registry.
#[derive(Debug, Clone)]
pub struct Tier0 {
    /// The locks.
    pub locks: LockManager,
    /// The recorded processes.
    pub running: Registry,
}

impl Tier0 {
    /// Open both directories, honouring `VYBELOG_LOCK_DIR` and
    /// `VYBELOG_RUNNING_DIR`.
    pub fn from_env() -> std::io::Result<Self> {
        Ok(Self {
            locks: LockManager::new()?,
            running: Registry::from_env(),
        })
    }

    /// Both directories given, for tests.
    pub fn with_dirs(locks: LockManager, running: Registry) -> Self {
        Self { locks, running }
    }
}

impl Machine for Tier0 {
    fn locks(&self, owner: &Owner<'_>) -> Vec<MachineLine> {
        locks::lines(self, owner)
    }

    fn running(&self, owner: &Owner<'_>, track_open: &dyn Fn(&str) -> bool) -> Vec<MachineLine> {
        running::lines(self, owner, track_open)
    }
}

/// A machine with nothing on it, for tests and for a server that cannot open
/// its tier-0 directories.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMachine;

impl Machine for NoMachine {
    fn locks(&self, _: &Owner<'_>) -> Vec<MachineLine> {
        Vec::new()
    }

    fn running(&self, _: &Owner<'_>, _: &dyn Fn(&str) -> bool) -> Vec<MachineLine> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Panics;

    impl Machine for Panics {
        fn locks(&self, _: &Owner<'_>) -> Vec<MachineLine> {
            panic!("a failure in the machine read");
        }

        fn running(&self, _: &Owner<'_>, _: &dyn Fn(&str) -> bool) -> Vec<MachineLine> {
            Vec::new()
        }
    }

    #[tokio::test]
    async fn a_panic_in_the_machine_read_is_a_line_not_a_panic() {
        let machine: Arc<dyn Machine> = Arc::new(Panics);
        let lines = track_lines(&machine, "some-track", vec![]).await;
        assert_eq!(lines.len(), 1);
        assert!(lines[0].text.contains("machine read failed"));
        assert!(lines[0].attention);
    }

    #[tokio::test]
    async fn a_machine_that_reads_gives_its_lines() {
        let machine: Arc<dyn Machine> = Arc::new(NoMachine);
        assert!(track_lines(&machine, "t", vec![]).await.is_empty());
    }
}
