//! What the host's `/proc` says about a process: its command line, its working
//! directory, its owner and the sockets it listens on.
//!
//! These are the facts `hold(action="register")` confirms a claim with. An agent
//! in the Bash sandbox sees its own pid namespace, so a pid it reports is not
//! the host's; a port it listens on is.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// The command line of `pid`, arguments joined by single spaces.
pub fn cmdline(pid: i32) -> Option<String> {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let text = String::from_utf8_lossy(&raw);
    let line: String = text
        .split('\0')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!line.is_empty()).then_some(line)
}

/// The working directory of `pid`.
pub fn cwd(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// The uid `pid` runs as.
pub fn uid(pid: i32) -> Option<u32> {
    fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid())
}

/// The uid of this process.
pub fn my_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// The parent of `pid`.
pub fn ppid(pid: i32) -> Option<i32> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = raw.rfind(')')?;
    raw[close + 1..]
        .split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

/// The executable name of `pid` (`comm`).
pub fn comm(pid: i32) -> Option<String> {
    fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()
        .map(|s| s.trim().to_owned())
}

/// Socket inodes listening on TCP `port`, from `/proc/net/tcp` and `tcp6`.
fn listening_inodes(port: u16) -> Vec<u64> {
    let mut found = Vec::new();
    for file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        let Ok(raw) = fs::read_to_string(file) else {
            continue;
        };
        for line in raw.lines().skip(1) {
            let f: Vec<&str> = line.split_ascii_whitespace().collect();
            // sl local rem st tx:rx tr:when retrnsmt uid timeout inode
            if f.len() < 10 || f[3] != "0A" {
                continue;
            }
            let Some(local_port) = f[1]
                .rsplit(':')
                .next()
                .and_then(|p| u16::from_str_radix(p, 16).ok())
            else {
                continue;
            };
            if local_port == port
                && let Ok(inode) = f[9].parse::<u64>()
                && inode != 0
            {
                found.push(inode);
            }
        }
    }
    found
}

/// The processes of this uid that hold a listening TCP socket on `port`,
/// oldest first (a forked worker shares its parent's socket; the parent is
/// the one to stop).
pub fn listeners(port: u16) -> Vec<i32> {
    let inodes = listening_inodes(port);
    if inodes.is_empty() {
        return Vec::new();
    }
    let wanted: Vec<String> = inodes.iter().map(|i| format!("socket:[{i}]")).collect();
    let Ok(procs) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    for entry in procs.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        if uid(pid) != Some(my_uid()) {
            continue;
        }
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
            continue;
        };
        let holds = fds.flatten().any(|fd| {
            fs::read_link(fd.path())
                .ok()
                .and_then(|l| l.to_str().map(str::to_owned))
                .is_some_and(|l| wanted.contains(&l))
        });
        if holds {
            pids.push(pid);
        }
    }
    pids.sort_by_key(|p| vybelog_lock::proc_stat::read_stat(*p).map_or(u64::MAX, |s| s.start_time));
    pids
}
