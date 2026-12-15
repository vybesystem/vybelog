//! Holder liveness via `/proc/<pid>/stat`.
//!
//! # Why a pid is not enough
//!
//! The bash lock this crate replaces recorded only a pid in its owner file. When a
//! batch was killed the owner file outlived the process, and the next run reported
//! the holder as `<unknown>` — sending the operator looking for a process that was
//! not there. Recording the process *start time* alongside the pid turns that guess
//! into a decision: a holder is live iff `/proc/<pid>` still exists **and** its
//! start time is the one we recorded. Pids are recycled; `(pid, start_time)` is not.
//!
//! # Why the parser looks the way it does
//!
//! Field 2 of `/proc/<pid>/stat` is `comm`, the executable name, wrapped in
//! parentheses — and it is *not* escaped. A process is free to call itself
//! `weird ) name`, so the naive `line.split_whitespace().nth(21)` is wrong and will
//! silently return some other field. Every field after `comm` is a number or a
//! single character, so the last `)` in the file is unambiguously the end of `comm`.
//! Parse from there. (`comm` may also contain a newline, which is why the whole file
//! is read as one string rather than line by line.)

use std::fs;

/// The three fields of `/proc/<pid>/stat` this crate cares about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcStat {
    /// Field 1: the process id the kernel reported back to us.
    pub pid: i32,
    /// Field 3: the single-character process state (`R`, `S`, `Z`, ...).
    pub state: char,
    /// Field 22: start time in clock ticks since boot.
    ///
    /// This is the value that makes pid recycling detectable. It is only comparable
    /// within one boot of one kernel, which is why [`crate::LockManager`] also
    /// records the boot id next to it.
    pub start_time: u64,
}

impl ProcStat {
    /// Whether the process is a zombie.
    ///
    /// A zombie has already exited: all of its descriptors are closed, so it cannot
    /// be holding a `flock`. Reporting it as a live holder would send an operator
    /// after a process that can no longer do anything.
    #[must_use]
    pub fn is_zombie(&self) -> bool {
        self.state == 'Z'
    }
}

/// Index of `starttime` (field 22) among the whitespace-separated fields that
/// follow the closing parenthesis of `comm`.
///
/// The first field after `)` is field 3 (`state`), so field 22 sits at offset
/// `22 - 3 == 19`.
const START_TIME_OFFSET_AFTER_COMM: usize = 19;

/// Parse the contents of a `/proc/<pid>/stat` file.
///
/// Returns `None` if the text is not shaped like a `stat` file. This is a pure
/// function so that the `comm`-with-parentheses rule can be tested without needing
/// a process that is actually named `weird ) name`.
///
/// ```
/// use vybelog_lock::proc_stat::parse_stat;
///
/// let parsed = parse_stat("1234 (weird ) name) S 1 1234 1234 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 987654 0 0")
///     .expect("well formed");
/// assert_eq!(parsed.pid, 1234);
/// assert_eq!(parsed.state, 'S');
/// assert_eq!(parsed.start_time, 987_654);
/// ```
#[must_use]
pub fn parse_stat(raw: &str) -> Option<ProcStat> {
    // The pid ends at the *first* `(`; `comm` ends at the *last* `)`. Anything
    // between them belongs to the process name and must not be tokenised.
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close < open {
        return None;
    }

    let pid = raw[..open].trim().parse::<i32>().ok()?;

    // `fields` is cloned rather than advanced so that both offsets stay relative to
    // the same origin (the first field after `comm`). Reading `state` off the live
    // iterator and then calling `.nth()` would silently shift the start-time offset
    // by one, which is precisely the class of off-by-one this parser exists to avoid.
    let fields = raw[close + 1..].split_ascii_whitespace();
    let state = fields.clone().next()?.chars().next()?;
    let start_time = fields
        .clone()
        .nth(START_TIME_OFFSET_AFTER_COMM)?
        .parse::<u64>()
        .ok()?;

    Some(ProcStat {
        pid,
        state,
        start_time,
    })
}

/// Read and parse `/proc/<pid>/stat`.
///
/// Returns `None` when the process does not exist, when `/proc` is not mounted, or
/// when the file cannot be read. Note the third case: on a kernel mounted with
/// `hidepid=2` a process belonging to *another user* is invisible and will be
/// reported as gone. That is one of the reasons the default lock directory is
/// per-user (see [`crate::LockManager::new`]) — within one uid the holder is always
/// visible, so the answer is always the true one.
#[must_use]
pub fn read_stat(pid: i32) -> Option<ProcStat> {
    if pid <= 0 {
        return None;
    }
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_stat(&raw)
}

/// Whether `pid` is a live process that started at `start_time`.
///
/// `start_time == 0` means "not recorded" (see [`crate::Holder::start_time`]) and
/// degrades this check to bare existence, which is exactly the weak check that let
/// a recycled pid look like a live holder. It is only ever reached when `/proc` was
/// unreadable at acquire time.
#[must_use]
pub fn is_live(pid: i32, start_time: u64) -> bool {
    let Some(stat) = read_stat(pid) else {
        return false;
    };
    if stat.is_zombie() {
        return false;
    }
    start_time == 0 || stat.start_time == start_time
}

/// The kernel's boot id, from `/proc/sys/kernel/random/boot_id`.
///
/// Start times are measured in ticks since boot, so a metadata file that survives a
/// reboot (possible whenever `VYBELOG_LOCK_DIR` points somewhere that is not a tmpfs)
/// could match a brand new process by coincidence. Comparing boot ids first makes
/// that coincidence impossible rather than merely unlikely.
#[must_use]
pub fn boot_id() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .ok()
        .map(|s| s.trim().to_owned())
}

/// The inode of this process's pid namespace (`/proc/self/ns/pid`), or `None`
/// where it cannot be read.
///
/// A pid and its start time mean something only inside one pid namespace: a reader
/// in another one sees a different process under that pid, or none, and must not
/// take that for "the holder is gone".
#[must_use]
pub fn pid_namespace() -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self/ns/pid").ok().map(|m| m.ino())
}

/// Clock ticks per second in `/proc/<pid>/stat`'s times: `USER_HZ`, which Linux fixes at
/// 100 for what it reports to user space whatever the kernel's own tick.
pub const TICKS_PER_SECOND: u64 = 100;

/// A process's parent and its CPU time, from a `stat` text: `(pid, ppid, ticks)`, where
/// ticks is `utime + stime + cutime + cstime` (fields 14 to 17), so that the time of
/// children it has reaped stays counted after they are gone.
#[must_use]
pub fn parse_stat_times(raw: &str) -> Option<(i32, i32, u64)> {
    let open = raw.find('(')?;
    let close = raw.rfind(')')?;
    if close < open {
        return None;
    }
    let pid = raw[..open].trim().parse::<i32>().ok()?;
    // After `comm`, index 0 is field 3 (state): ppid is field 4, the four times 14 to 17.
    let fields: Vec<&str> = raw[close + 1..].split_ascii_whitespace().collect();
    let ppid = fields.get(1)?.parse::<i32>().ok()?;
    let ticks = fields
        .get(11..15)?
        .iter()
        .map(|f| f.parse::<i64>().ok().map(|t| u64::try_from(t).unwrap_or(0)))
        .sum::<Option<u64>>()?;
    Some((pid, ppid, ticks))
}

/// The CPU time of `root` and every live process descended from it, in clock ticks
/// ([`parse_stat_times`]), as seen in this pid namespace's `/proc`. `None` where `root`
/// is not there.
#[must_use]
pub fn tree_cpu_ticks(root: i32) -> Option<u64> {
    let mut all: Vec<(i32, i32, u64)> = Vec::new();
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse::<i32>().ok()) else {
            continue;
        };
        if let Some(t) = fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|raw| parse_stat_times(&raw))
        {
            all.push(t);
        }
    }
    let mut total = all.iter().find(|(pid, _, _)| *pid == root)?.2;
    let mut frontier = vec![root];
    while let Some(parent) = frontier.pop() {
        for (pid, ppid, ticks) in &all {
            if *ppid == parent && *pid != root {
                total += ticks;
                frontier.push(*pid);
            }
        }
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_our_own_stat() {
        let me = i32::try_from(std::process::id()).expect("pids fit in i32");
        let stat = read_stat(me).expect("/proc/self/stat is readable on Linux");
        assert_eq!(stat.pid, me);
        assert!(stat.start_time > 0);
        assert!(is_live(me, stat.start_time));
        assert!(!is_live(me, stat.start_time + 1));
    }

    #[test]
    fn the_times_of_a_stat_text_are_read_after_comm() {
        let raw =
            "1234 (weird ) name) S 77 1234 1234 0 -1 4194560 0 0 0 0 10 20 3 4 20 0 1 0 987654";
        assert_eq!(parse_stat_times(raw), Some((1234, 77, 37)));
        assert_eq!(parse_stat_times("1234 (sh) S 1"), None);
    }

    /// A child that spins is counted in its parent's tree while it runs, and its time
    /// stays counted once it has been reaped.
    #[test]
    fn a_trees_cpu_time_counts_its_children() {
        let me = i32::try_from(std::process::id()).expect("pid");
        let before = tree_cpu_ticks(me).expect("own tree");
        let mut spin = std::process::Command::new("sh")
            .args([
                "-c",
                "end=$(($(date +%s) + 2)); while [ $(date +%s) -lt $end ]; do :; done",
            ])
            .spawn()
            .expect("sh");
        std::thread::sleep(std::time::Duration::from_millis(1200));
        let during = tree_cpu_ticks(me).expect("own tree");
        assert!(during > before + 20, "{before} -> {during}");
        spin.wait().expect("reaped");
        let after = tree_cpu_ticks(me).expect("own tree");
        assert!(after >= during, "{during} -> {after}");
        assert_eq!(tree_cpu_ticks(-5), None);
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_stat("").is_none());
        assert!(parse_stat("not a stat file").is_none());
        assert!(parse_stat("1234 (sh) S").is_none());
    }
}
