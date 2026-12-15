//! What agents left running: one small JSON file per entry (docs/06 §6).
//!
//! Tier-0: a running process is live machine state with a liveness that only
//! `/proc` knows, and after a reboot there is nothing to know. Each entry is a
//! file `prc-<12 hex>.json` written by rename and readable with `cat` and `jq`.
//! The crate reports facts (alive, owner ended); whether an entry is *orphaned*
//! also depends on whether its track is open, which only a caller with the
//! graph to hand knows.
//!
//! vybelog never runs a stop command. It records and shows it.

#![deny(missing_docs)]

mod entry;
pub mod procs;

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use entry::{Entry, NewEntry, Owner};
pub use vybelog_lock::{Liveness, ProcIdentity};

/// Environment variable naming the directory entries live in.
pub const RUNNING_DIR_ENV: &str = "VYBELOG_RUNNING_DIR";

/// How long a dead entry is kept, shown as dead, before it is pruned.
pub const DEAD_KEEP_SECS: u64 = 6 * 3600;

/// Why a registry operation failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The directory or a file could not be read or written.
    #[error("running registry {path}: {source}")]
    Io {
        /// What was being touched.
        path: PathBuf,
        /// The cause.
        source: io::Error,
    },
    /// The default directory belongs to someone else.
    #[error("{0}")]
    Unsafe(String),
    /// An id that is not one this registry issues.
    #[error("`{0}` is not a recorded-process id (prc-<12 hex>)")]
    BadId(String),
}

fn io_err(path: &Path, source: io::Error) -> Error {
    Error::Io {
        path: path.to_owned(),
        source,
    }
}

/// Seconds since the epoch.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// How old a temporary file of a writer must be before a sweep removes it.
const TEMP_KEEP_SECS: u64 = 3600;

/// A directory of recorded processes.
#[derive(Debug, Clone)]
pub struct Registry {
    dir: PathBuf,
    /// The per-user default: checked for ownership and mode on first write.
    private_default: bool,
}

impl Registry {
    /// The directory named by `VYBELOG_RUNNING_DIR`, or the per-user default
    /// `/tmp/vybelog-running-<uid>`. Nothing is created here.
    pub fn from_env() -> Self {
        match std::env::var_os(RUNNING_DIR_ENV).filter(|v| !v.is_empty()) {
            Some(dir) => Self::with_dir(dir),
            None => Self {
                dir: format!("/tmp/vybelog-running-{}", procs::my_uid()).into(),
                private_default: true,
            },
        }
    }

    /// A registry over `dir`. Nothing is created until an entry is written.
    pub fn with_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            private_default: false,
        }
    }

    /// The directory entries live in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Create the directory (`0700`) and, for the per-user default, check it
    /// is ours and closed to others, as the lock directory does.
    fn ensure_dir(&self) -> Result<(), Error> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .map_err(|e| io_err(&self.dir, e))?;
        if self.private_default {
            let meta = fs::symlink_metadata(&self.dir).map_err(|e| io_err(&self.dir, e))?;
            if !meta.is_dir() || meta.uid() != procs::my_uid() {
                return Err(Error::Unsafe(format!(
                    "{} is not a directory owned by uid {}; set {RUNNING_DIR_ENV}",
                    self.dir.display(),
                    procs::my_uid()
                )));
            }
            if meta.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700))
                    .map_err(|e| io_err(&self.dir, e))?;
            }
        }
        Ok(())
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// A temporary name no other writer shares: concurrent writers of one entry
    /// (a `SubagentStop`, a sweep and a second `add`) each fill their own file and
    /// rename it, so a reader sees one whole version or the other and never the
    /// two interleaved.
    fn temp_path(&self, id: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        self.dir
            .join(format!(".{id}.{}.{n}.tmp", std::process::id()))
    }

    fn write(&self, entry: &Entry) -> Result<(), Error> {
        if entry.unreadable {
            // A stand-in for a file that could not be read: writing it back would
            // replace whatever is left of the entry with nothing.
            return Ok(());
        }
        let tmp = self.temp_path(&entry.id);
        let body = serde_json::to_vec_pretty(entry).unwrap_or_default();
        let written = (|| {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&tmp)
                .map_err(|e| io_err(&tmp, e))?;
            file.write_all(&body).map_err(|e| io_err(&tmp, e))?;
            file.sync_all().map_err(|e| io_err(&tmp, e))?;
            let dest = self.path_of(&entry.id);
            fs::rename(&tmp, &dest).map_err(|e| io_err(&dest, e))
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written
    }

    /// Record a process. If the same process (pid, start time, boot) is
    /// already recorded and not forgotten, that entry is returned unchanged.
    pub fn add(&self, new: NewEntry) -> Result<Entry, Error> {
        self.ensure_dir()?;
        self.sweep_temps(now_secs());
        if let Some(id) = &new.identity
            && let Some(existing) = self
                .list()
                .into_iter()
                .find(|e| e.identity().is_some_and(|i| i == *id))
        {
            return Ok(existing);
        }
        let entry = new.into_entry(now_secs());
        self.write(&entry)?;
        Ok(entry)
    }

    /// Every entry, oldest first. A file that vanishes while it is read is
    /// skipped; one that is there but cannot be parsed (a torn write) is listed
    /// as an unreadable entry, shown as unknown and never pruned or rewritten,
    /// so that it is seen and can be forgotten instead of hiding for good.
    pub fn list(&self) -> Vec<Entry> {
        let Ok(dir) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut entries: Vec<Entry> = dir
            .flatten()
            .filter(|f| {
                f.file_name()
                    .to_str()
                    .is_some_and(|n| n.starts_with("prc-") && n.ends_with(".json"))
            })
            .filter_map(|f| {
                let raw = fs::read(f.path()).ok()?;
                if let Ok(entry) = serde_json::from_slice::<Entry>(&raw) {
                    return Some(entry);
                }
                let name = f.file_name();
                let id = name.to_str()?.strip_suffix(".json")?;
                let when = f
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                valid_id(id).then(|| Entry::unreadable(id.to_owned(), when))
            })
            .collect();
        entries.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
        entries
    }

    /// One entry by id.
    pub fn get(&self, id: &str) -> Option<Entry> {
        valid_id(id).then_some(())?;
        serde_json::from_slice(&fs::read(self.path_of(id)).ok()?).ok()
    }

    /// Forget an entry. Returns whether there was one.
    pub fn forget(&self, id: &str) -> Result<bool, Error> {
        if !valid_id(id) {
            return Err(Error::BadId(id.to_owned()));
        }
        let path = self.path_of(id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(io_err(&path, e)),
        }
    }

    /// Mark every entry owned by `agent` as having lost its owner (the
    /// agent's `SubagentStop`). Returns how many were marked.
    pub fn mark_agent_ended(&self, agent: &str) -> usize {
        let mut marked = 0;
        for mut entry in self.list() {
            if entry.unreadable || !entry.owned_by_agent(agent) || entry.owner_ended {
                continue;
            }
            entry.owner_ended = true;
            if self.write(&entry).is_ok() {
                marked += 1;
            }
        }
        marked
    }

    /// Remove the temporary files a writer that crashed between creating and
    /// renaming one left behind: regular `.<name>.tmp` files last modified an
    /// hour or more before `now`. A fresh one may be a live writer's, and is
    /// never touched.
    fn sweep_temps(&self, now: u64) {
        let Ok(dir) = fs::read_dir(&self.dir) else {
            return;
        };
        for f in dir.flatten() {
            let name = f.file_name();
            let Some(name) = name.to_str() else { continue };
            if !(name.starts_with('.') && name.ends_with(".tmp")) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(f.path()) else {
                continue;
            };
            let age = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| now.saturating_sub(d.as_secs()));
            if meta.is_file() && age.is_some_and(|a| a >= TEMP_KEEP_SECS) {
                let _ = fs::remove_file(f.path());
            }
        }
    }

    /// Stamp newly dead entries and prune those dead for six hours. Best
    /// effort: a read must not fail because a file could not be rewritten.
    pub fn sweep(&self, now: u64) {
        self.sweep_temps(now);
        for mut entry in self.list() {
            // Unknown (another pid namespace) and unreadable are not dead.
            if entry.unreadable || entry.is_alive() {
                continue;
            }
            match entry.dead_since {
                None => {
                    entry.dead_since = Some(now);
                    let _ = self.write(&entry);
                }
                Some(since) if now.saturating_sub(since) >= DEAD_KEEP_SECS => {
                    let _ = fs::remove_file(self.path_of(&entry.id));
                }
                Some(_) => {}
            }
        }
    }
}

/// Whether `id` has the shape this registry issues.
pub fn valid_id(id: &str) -> bool {
    id.strip_prefix("prc-")
        .is_some_and(|h| h.len() == 12 && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Child, Command};

    #[test]
    fn a_crashed_writers_temp_file_is_swept_after_an_hour_and_a_fresh_one_is_not() {
        let dir = tempfile::tempdir().expect("a directory");
        let reg = Registry::with_dir(dir.path());
        let ago = |secs: u64| SystemTime::now() - std::time::Duration::from_secs(secs);
        let make = |name: &str, age: SystemTime| {
            let path = dir.path().join(name);
            let f = fs::File::create(&path).expect("a file");
            f.set_modified(age).expect("an mtime");
            path
        };
        let stale = make(".prc-000000000001.1.0.tmp", ago(7200));
        let fresh = make(".prc-000000000002.1.0.tmp", ago(0));
        let almost = make(".prc-000000000003.1.0.tmp", ago(3500));
        let other = make("notes.txt", ago(18000));
        reg.sweep(now_secs());
        assert!(!stale.exists(), "a two-hour-old temp file was kept");
        assert!(fresh.exists(), "a fresh temp file was removed");
        assert!(almost.exists(), "a temp file under an hour old was removed");
        assert!(other.exists(), "a file that is no temp file was removed");
    }

    struct Sleeper(Child);
    impl Sleeper {
        fn new() -> Self {
            Self(Command::new("sleep").arg("300").spawn().expect("sleep"))
        }
        fn pid(&self) -> i32 {
            i32::try_from(self.0.id()).expect("pid")
        }
        fn stop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    impl Drop for Sleeper {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn new_for(pid: i32, agent: Option<&str>, track: Option<&str>) -> NewEntry {
        NewEntry {
            identity: ProcIdentity::of(pid),
            cmdline: "sleep 300".into(),
            purpose: "test sleeper".into(),
            stop: format!("kill {pid}"),
            holds: vec!["3900".into()],
            owner: Owner {
                agent: agent.map(Into::into),
                track: track.map(Into::into),
            },
            harness: None,
        }
    }

    #[test]
    fn add_list_forget_round_trip_and_dedupe() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        let e = reg.add(new_for(s.pid(), Some("x@1"), None)).expect("add");
        assert!(valid_id(&e.id));
        assert_eq!(
            reg.add(new_for(s.pid(), None, None)).expect("again").id,
            e.id
        );
        assert_eq!(reg.list().len(), 1);
        assert_eq!(reg.get(&e.id).expect("get").purpose, "test sleeper");
        assert!(reg.forget(&e.id).expect("forget"));
        assert!(!reg.forget(&e.id).expect("forget twice"));
        assert!(reg.forget("../etc/passwd").is_err());
        assert!(reg.list().is_empty());
    }

    #[test]
    fn a_dead_entry_is_stamped_then_pruned_after_six_hours() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let mut s = Sleeper::new();
        let e = reg.add(new_for(s.pid(), None, None)).expect("add");
        reg.sweep(1_000);
        assert!(reg.get(&e.id).expect("alive").dead_since.is_none());
        s.stop();
        let now = now_secs();
        reg.sweep(now);
        let dead = reg.get(&e.id).expect("kept");
        assert!(!dead.is_alive());
        assert_eq!(dead.dead_since, Some(now));
        reg.sweep(now + DEAD_KEEP_SECS - 1);
        assert!(reg.get(&e.id).is_some());
        reg.sweep(now + DEAD_KEEP_SECS);
        assert!(reg.get(&e.id).is_none());
    }

    #[test]
    fn a_reused_pid_with_another_start_time_is_dead_not_live() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        let mut new = new_for(s.pid(), None, None);
        if let Some(id) = new.identity.as_mut() {
            id.start_time += 7;
        }
        let e = reg.add(new).expect("add");
        assert!(!e.is_alive(), "same pid, other start time");
    }

    /// Writers of one entry each fill a file of their own: a name shared by id
    /// alone let one truncate the file another was filling and rename half of it.
    #[test]
    fn writers_of_one_entry_do_not_share_a_temporary_file() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        let e = reg.add(new_for(s.pid(), Some("x@1"), None)).expect("add");
        // The name the old code wrote through, taken by something that cannot be
        // opened for writing as a file: a writer sharing it fails.
        fs::create_dir(reg.dir().join(format!(".{}.tmp", e.id))).expect("squat");
        let mut again = e.clone();
        again.purpose = "second".into();
        reg.write(&again).expect("a unique temporary name is free");
        assert_eq!(reg.get(&e.id).expect("get").purpose, "second");

        // And under real contention every read sees a whole entry.
        let reg = std::sync::Arc::new(reg);
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writers: Vec<_> = (0..4)
            .map(|w| {
                let (reg, mut entry) = (reg.clone(), e.clone());
                std::thread::spawn(move || {
                    for i in 0..150 {
                        entry.purpose = format!("writer {w} version {i} {}", "x".repeat(400 + i));
                        reg.write(&entry).expect("write");
                    }
                })
            })
            .collect();
        let reader = {
            let (reg, stop, id) = (reg.clone(), stop.clone(), e.id.clone());
            std::thread::spawn(move || {
                let mut torn = 0;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if reg.get(&id).is_none() {
                        torn += 1;
                    }
                }
                torn
            })
        };
        for w in writers {
            w.join().expect("writer");
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(reader.join().expect("reader"), 0, "a read saw a torn entry");
    }

    /// A file that cannot be parsed is listed as unknown, not skipped for good;
    /// it is not pruned, not rewritten, and can be forgotten.
    #[test]
    fn a_torn_entry_is_unknown_not_skipped() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        reg.add(new_for(s.pid(), Some("x@1"), None)).expect("add");
        let torn = dir.path().join("r").join("prc-00000000abcd.json");
        fs::write(
            &torn,
            b"{\"v\": 1, \"id\": \"prc-00000000abcd\", \"pid\": 12",
        )
        .expect("tear");

        let all = reg.list();
        assert_eq!(all.len(), 2, "the torn entry is listed");
        let t = all.iter().find(|e| e.unreadable).expect("unreadable");
        assert_eq!(t.id, "prc-00000000abcd");
        assert!(t.is_alive(), "not dead: it is not known to be anything");

        // Neither a sweep far in the future nor an agent's end touches it.
        reg.sweep(now_secs() + 10 * DEAD_KEEP_SECS);
        reg.mark_agent_ended("x@1");
        assert!(torn.exists());
        assert!(fs::read(&torn).expect("read").starts_with(b"{\"v\": 1"));
        assert!(reg.forget("prc-00000000abcd").expect("forget"));
        assert_eq!(reg.list().len(), 1);
    }

    /// An entry written in another pid namespace is neither stamped dead nor
    /// pruned from here.
    #[test]
    fn an_entry_of_another_pid_namespace_is_not_stamped_dead_or_pruned() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        let mut new = new_for(s.pid(), None, None);
        if let Some(id) = new.identity.as_mut() {
            // Taken elsewhere: the same pid and start time name another process
            // there, and here this pid is a different one (or none).
            id.pidns = id.pidns.map(|n| n + 1);
            id.start_time += 7;
        }
        let e = reg.add(new).expect("add");
        assert_eq!(e.liveness(), vybelog_lock::Liveness::Unknown);
        assert!(e.is_alive());
        reg.sweep(now_secs());
        reg.sweep(now_secs() + 10 * DEAD_KEEP_SECS);
        let kept = reg.get(&e.id).expect("not pruned");
        assert!(kept.dead_since.is_none(), "not stamped dead");
        // An entry with no namespace, the same pid and another start time: dead as before.
        let mut old = new_for(s.pid(), None, None);
        if let Some(id) = old.identity.as_mut() {
            id.pidns = None;
            id.start_time += 7;
        }
        let o = reg.add(old).expect("add");
        assert_eq!(o.liveness(), vybelog_lock::Liveness::Dead);
    }

    #[test]
    fn marking_an_agent_ended_matches_by_name_or_id() {
        let dir = tempfile::tempdir().expect("dir");
        let reg = Registry::with_dir(dir.path().join("r"));
        let s = Sleeper::new();
        let e = reg
            .add(new_for(s.pid(), Some("schema-sc5c1@a96"), None))
            .expect("add");
        assert_eq!(reg.mark_agent_ended("other@b11"), 0);
        assert_eq!(reg.mark_agent_ended("schema@a96"), 1);
        assert!(reg.get(&e.id).expect("get").owner_ended());
    }

    #[test]
    fn a_listener_is_found_by_port() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = l.local_addr().expect("addr").port();
        let me = i32::try_from(std::process::id()).expect("pid");
        assert!(procs::listeners(port).contains(&me));
        assert!(procs::cmdline(me).is_some());
    }
}
