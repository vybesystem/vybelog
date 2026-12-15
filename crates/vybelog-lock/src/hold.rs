//! Holdings: counted and weighted locks, taken by a process that lives as long as the
//! agent that asked.
//!
//! A counted lock of capacity N is N slot files, `<stem>.slot.0` to `<stem>.slot.N-1`,
//! each locked with `flock`. Taking weight W means taking W free slots while holding
//! the resource's gate (`<stem>.gate`, held for the moment of the grab): either W
//! slots are taken and kept, or every slot taken is released and the caller tries
//! again. Slots are kernel locks on open file descriptions, so a holder that dies
//! releases its whole share and no ledger needs cleaning.
//!
//! One record per holding (`<stem>.owner.<holder>`, JSON) says who, how much, which
//! slots and since when. It is reporting only: the kernel decides who holds what.
//!
//! Beside it, `<stem>.live.<holder>` is locked by the holder for as long as it lives,
//! waiting or holding. Whether a record's holder is alive is read from that lock, not
//! from its pid: a holder started in another pid namespace (a sandboxed shell has its
//! own) has a pid that means nothing to a reader outside it, while a lock on a shared
//! file reads the same from everywhere.
//! The pid is still recorded, for signalling a holder from its own namespace.
//!
//! `cpu` is counted by CPU: its slots are named by CPU number (`cpu.slot.5`), a grant
//! takes particular CPUs ([`crate::cpu::choose`]), and `heavy`, the lock for timed runs
//! on a quiet machine, is its turnstile: a waiting `heavy` stops new cpu grants, waits
//! for the running ones to end, and while it is held none is made.
//!
//! The holder is a small process ([`run_holder`]) that takes the lock, writes the
//! record with its own identity, and waits until the harness process that asked
//! has ended, or it is signalled, or its record is withdrawn.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use rustix::fs::{Mode, OFlags};
use serde::{Deserialize, Serialize};

use crate::cpu::{self, CPU};
use crate::manager::flock_try;
use crate::resources::{Resource, Resources, mem_available_gib};
use crate::{
    Acquire, Liveness, LockError, LockGuard, LockInfo, LockManager, LockName, ProcIdentity,
    proc_stat,
};

/// The hidden subcommand a binary is re-executed with to become a holder.
pub const HOLDER_SUBCOMMAND: &str = "__hold";

/// Where the server finds the executable to re-execute as a holder, when it is
/// not itself (tests).
pub const HOLDER_EXE_ENV: &str = "VYBELOG_HOLDER_EXE";

/// The longest one `acquire` call waits (the client abandons a call at 60 s).
pub const MAX_WAIT_S: u64 = 45;

/// A pending holder that is not asked about again within this gives up.
pub const PENDING_TTL: Duration = Duration::from_secs(120);

/// How often a holder looks at the world.
const POLL: Duration = Duration::from_millis(100);

/// How long a new holder has to write its first record before it is given up on.
pub const HOLDER_STARTUP: Duration = Duration::from_secs(5);

/// The longest the gate is waited for. It is held for microseconds.
const GATE_WAIT: Duration = Duration::from_secs(2);

/// The exclusive lock for timed runs that need a quiet machine: `cpu`'s turnstile.
pub const HEAVY: &str = "heavy";

/// How often a holder measures the CPU its processes use.
pub const SAMPLE_EVERY: Duration = Duration::from_secs(30);

/// A sample in which the holder's processes used at least this share of one CPU counts
/// as busy. A heavy step (a build, a suite, a guest) keeps at least one CPU busy; an
/// idle stack, a server waiting for requests, or a harness between tool calls does not.
pub const BUSY_SHARE: f64 = 0.25;

/// How long a holder's processes may stay below [`BUSY_SHARE`] before its hold is
/// flagged idle while others wait: several minutes, so that a pause between the
/// commands of one step is not taken for the end of the step.
pub const IDLE_AFTER: Duration = Duration::from_secs(5 * 60);

/// Where a holding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldState {
    /// Asked for, not yet granted.
    Waiting,
    /// Granted.
    Held,
    /// The holder could not run; the note says why.
    Failed,
}

/// The record of one holding, as it is on disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldRecord {
    /// Format version.
    pub v: u32,
    /// The holder's id, which also ends the file name.
    pub holder: String,
    /// The resource.
    pub name: String,
    /// How much of it: granted, or, while waiting, the most asked for.
    pub weight: u32,
    /// The least asked for, where a range was asked for (`cpu=2..8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// The slots taken, for a counted resource; for `cpu`, the CPUs.
    pub slots: Vec<u32>,
    /// The resource's capacity, where it is counted.
    pub capacity: Option<u32>,
    /// The unit, for display.
    pub unit: String,
    /// Where it is.
    pub state: HoldState,
    /// Who asked.
    pub agent: String,
    /// The track they were in.
    pub track: Option<String>,
    /// What for.
    pub purpose: String,
    /// The harness process the holding is bound to, where one was found.
    pub harness: Option<ProcIdentity>,
    /// The holder process.
    pub process: Option<ProcIdentity>,
    /// When it was asked for. Waiters are served in this order.
    pub requested_at: DateTime<Utc>,
    /// When it was granted.
    pub granted_at: Option<DateTime<Utc>>,
    /// Why it is waiting or failed.
    pub note: Option<String>,
    /// Whether its holder keeps `<stem>.live.<holder>` locked, so that it is judged
    /// alive or gone by that lock. Absent in records written before it was kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub live_lock: bool,
    /// How many minutes the holder expected to hold it; past them it is flagged overdue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_min: Option<u32>,
}

impl HoldRecord {
    const VERSION: u32 = 1;

    /// The holder's pid, or 0 where unknown.
    #[must_use]
    pub fn pid(&self) -> i32 {
        self.process.as_ref().map_or(0, |p| p.pid)
    }

    fn path(&self, dir: &Path) -> PathBuf {
        record_path(dir, &self.name, &self.holder)
    }

    /// For `cpu`, the CPUs held as a kernel CPU list (`2-3,10-11`); empty otherwise.
    #[must_use]
    pub fn cpu_list(&self) -> String {
        if self.name == CPU {
            cpu::format_list(&self.slots)
        } else {
            String::new()
        }
    }
}

/// What a holding is doing, judged now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Waiting for the resource.
    Waiting,
    /// Holding it, and its holder is alive.
    Held,
    /// Its holder process is gone: the kernel has freed the share, only the
    /// record is left.
    Dead,
    /// Its holder is alive but the harness it was bound to is not.
    Orphaned,
    /// The record was written in another pid namespace than the reader's, so its
    /// holder can be neither found nor called gone from here. Nothing is cleared,
    /// signalled or pruned on this: only a reader in the holder's own namespace
    /// can say.
    Unknown,
}

/// A record and its status.
#[derive(Debug, Clone)]
pub struct Row {
    /// The record.
    pub record: HoldRecord,
    /// Judged when the rows were read.
    pub status: Status,
    /// Its holder is alive by its lock but was started in another pid namespace, so
    /// its pid means another process here, or none: it is never signalled from here.
    pub foreign: bool,
    /// The last time its holder's processes were measured busy ([`BUSY_SHARE`]), where its
    /// holder measures them; `None` where it does not, and then it is never called idle.
    pub busy_at: Option<DateTime<Utc>>,
}

impl Row {
    /// Whether it needs a reader's attention.
    #[must_use]
    pub fn attention(&self) -> bool {
        matches!(
            self.status,
            Status::Dead | Status::Orphaned | Status::Unknown
        )
    }

    /// One line, at most 200 characters.
    #[must_use]
    pub fn describe(&self) -> String {
        self.describe_with("")
    }

    /// [`Self::describe`], with the flags of [`Self::flags`] after its state, where the
    /// line is read with the other rows of its lock directory.
    #[must_use]
    pub fn describe_in(&self, rows: &[Row]) -> String {
        let flags = self.flags(rows);
        if flags.is_empty() {
            self.describe()
        } else {
            self.describe_with(&format!(", {}", flags.join(", ")))
        }
    }

    /// What a holding that is held keeps waiting: the live requests for its name, and,
    /// for `heavy` and `cpu`, which exclude each other, the requests for the other.
    #[must_use]
    pub fn waiting_on(&self, rows: &[Row]) -> usize {
        let other = match self.record.name.as_str() {
            HEAVY => Some(CPU),
            CPU => Some(HEAVY),
            _ => None,
        };
        rows.iter()
            .filter(|w| w.status == Status::Waiting && w.record.holder != self.record.holder)
            .filter(|w| w.record.name == self.record.name || Some(w.record.name.as_str()) == other)
            .count()
    }

    /// The flags of a held lock: `OVERDUE` past the minutes its holder expected, and
    /// `IDLE` when its holder's processes have used little CPU for [`IDLE_AFTER`] while
    /// others wait for it. Empty for anything else.
    #[must_use]
    pub fn flags(&self, rows: &[Row]) -> Vec<String> {
        let r = &self.record;
        let mut out = Vec::new();
        if r.state != HoldState::Held || !matches!(self.status, Status::Held | Status::Orphaned) {
            return out;
        }
        let now = Utc::now();
        if let (Some(expect), Some(granted)) = (r.expect_min, r.granted_at)
            && (now - granted).num_minutes() >= i64::from(expect)
        {
            out.push(format!(
                "OVERDUE (held {}, expected {expect}m)",
                age(granted)
            ));
        }
        let waiting = self.waiting_on(rows);
        if waiting > 0
            && let Some(busy) = self.busy_at
            && (now - busy).to_std().is_ok_and(|d| d >= IDLE_AFTER)
        {
            out.push(format!(
                "IDLE (its processes used little CPU for {} while {waiting} wait)",
                age(busy)
            ));
        }
        out
    }

    fn describe_with(&self, flags: &str) -> String {
        let r = &self.record;
        let asked = match r.min {
            Some(min) if r.state != HoldState::Held && min != r.weight => {
                format!("{min}..{}", r.weight)
            }
            _ => r.weight.to_string(),
        };
        let amount = match r.capacity {
            Some(cap) if r.unit.is_empty() => format!(" {asked}/{cap}"),
            Some(cap) => format!(" {asked}/{cap} {}", r.unit),
            None => String::new(),
        };
        let word = match self.status {
            Status::Waiting => "waiting",
            Status::Held => "held",
            Status::Dead => "DEAD (holder gone, share already freed)",
            Status::Orphaned => "ORPHANED (its harness ended)",
            Status::Unknown => "UNKNOWN (another pid namespace; not judged, left alone)",
        };
        let track = r
            .track
            .as_deref()
            .map_or(String::new(), |t| format!(" [{t}]"));
        let since = r.granted_at.unwrap_or(r.requested_at);
        let note = match (&r.note, self.status) {
            (Some(n), Status::Waiting) => format!(" ({n})"),
            _ => String::new(),
        };
        let cpus = match r.cpu_list() {
            list if list.is_empty() || r.state != HoldState::Held => String::new(),
            list => format!(" on CPUs {list}"),
        };
        let pid = if self.foreign {
            format!(
                "pid {} of another pid namespace (UNKNOWN here; alive by its lock)",
                r.pid()
            )
        } else {
            format!("pid {}", r.pid())
        };
        // The purpose is cut first, so that the CPUs, the pid and the note survive.
        let purpose: String = r.purpose.chars().take(60).collect();
        let text = format!(
            "{}{amount}{cpus} {word}{flags}: {}{track}, \"{purpose}\", {}, {pid}{note}",
            r.name,
            r.agent,
            age(since)
        );
        text.chars().take(200).collect()
    }
}

/// `45s`, `12m`, `2h10m`.
#[must_use]
pub fn age(since: DateTime<Utc>) -> String {
    let secs = (Utc::now() - since).num_seconds().max(0);
    match secs {
        0..=119 => format!("{secs}s"),
        120..=7199 => format!("{}m", secs / 60),
        _ => format!("{}h{}m", secs / 3600, secs % 3600 / 60),
    }
}

fn stem_of(name: &str) -> String {
    LockName::new(name).map_or_else(|_| name.to_owned(), |n| n.file_stem())
}

fn record_path(dir: &Path, name: &str, holder: &str) -> PathBuf {
    dir.join(format!("{}.owner.{holder}", stem_of(name)))
}

fn live_path(dir: &Path, name: &str, holder: &str) -> PathBuf {
    dir.join(format!("{}.live.{holder}", stem_of(name)))
}

/// The lock a holder keeps on `<stem>.live.<holder>` for as long as it lives. Opened
/// `O_CLOEXEC`, so a command the holder starts never keeps it: the holder's own end is
/// what readers see.
#[derive(Debug)]
pub struct LiveLock {
    path: PathBuf,
    // Closed after the file is removed (fields drop after `Drop::drop`).
    fd: OwnedFd,
}

impl LiveLock {
    /// Create and lock the live file of `holder`'s holding of `name`. Blocking: a
    /// reader's probe holds it shared for a moment.
    ///
    /// # Errors
    ///
    /// When the file cannot be created or locked.
    pub fn take(mgr: &LockManager, name: &str, holder: &str) -> Result<Self, LockError> {
        let path = live_path(&mgr.dir, name, holder);
        // Read and written: its content is the holder's last busy time ([`Self::mark_busy`]).
        let fd = rustix::fs::open(
            &path,
            OFlags::RDWR | OFlags::CREATE | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(mgr.file_mode),
        )
        .map_err(|e| LockError::io("opening live file", &path, e.into()))?;
        loop {
            match rustix::fs::flock(&fd, rustix::fs::FlockOperation::LockExclusive) {
                Ok(()) => break,
                Err(e) if e == rustix::io::Errno::INTR => {}
                Err(e) => return Err(LockError::io("locking", &path, e.into())),
            }
        }
        Ok(Self { path, fd })
    }

    /// Record that the holder's processes were busy at `at`: the live file's content,
    /// rewritten in place (readers take what they find; a torn read is no reading).
    pub fn mark_busy(&self, at: DateTime<Utc>) {
        let text = format!("busy_at {}\n", at.to_rfc3339());
        let _ = rustix::fs::ftruncate(&self.fd, 0);
        let _ = rustix::io::pwrite(&self.fd, text.as_bytes(), 0);
    }
}

/// The holder's last busy time, from its live file; `None` where it does not measure.
fn busy_at_of(dir: &Path, rec: &HoldRecord) -> Option<DateTime<Utc>> {
    let text = fs::read_to_string(live_path(dir, &rec.name, &rec.holder)).ok()?;
    let at = text.trim().strip_prefix("busy_at ")?;
    DateTime::parse_from_rfc3339(at)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Measures the CPU a process tree uses, a sample at a time.
#[derive(Debug)]
pub struct ActivityMeter {
    root: i32,
    last: Option<(u64, Instant)>,
}

impl ActivityMeter {
    /// A meter of `root` and its descendants.
    #[must_use]
    pub fn new(root: i32) -> Self {
        Self { root, last: None }
    }

    /// Whether the tree used at least [`BUSY_SHARE`] of a CPU since the last sample;
    /// `None` for the first sample, and where the root is gone.
    pub fn sample(&mut self) -> Option<bool> {
        let ticks = proc_stat::tree_cpu_ticks(self.root)?;
        let now = Instant::now();
        let busy = self.last.map(|(then, at)| {
            let used = ticks.saturating_sub(then) as f64 / proc_stat::TICKS_PER_SECOND as f64;
            used >= BUSY_SHARE * now.duration_since(at).as_secs_f64()
        });
        self.last = Some((ticks, now));
        busy
    }
}

impl Drop for LiveLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Whether the holder of a record that keeps a live lock is alive: its live file is
/// locked. A file that is gone, or that a shared lock can be taken on, is a holder
/// that ended. Read the same from every pid namespace.
fn live_by_lock(dir: &Path, rec: &HoldRecord) -> bool {
    let path = live_path(dir, &rec.name, &rec.holder);
    let Ok(fd) = rustix::fs::open(&path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()) else {
        return false;
    };
    loop {
        match rustix::fs::flock(&fd, rustix::fs::FlockOperation::NonBlockingLockShared) {
            Ok(()) => return false,
            Err(e) if e == rustix::io::Errno::INTR => {}
            // EWOULDBLOCK: its holder has it. Anything else is not evidence of an end.
            Err(_) => return true,
        }
    }
}

/// A fresh holder id.
#[must_use]
pub fn new_holder_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("h-{}-{nanos:x}", std::process::id())
}

/// Everything a holder needs to know, handed to it as one JSON argument.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HoldSpec {
    /// The lock directory.
    pub dir: PathBuf,
    /// This holder's id.
    pub holder: String,
    /// The resource.
    pub name: String,
    /// How much: the most, where `min` asks for a range.
    pub weight: u32,
    /// The least that will do (`cpu=2..8`); `None` is exactly `weight`.
    #[serde(default)]
    pub min: Option<u32>,
    /// Minutes the holder expects to hold it.
    #[serde(default)]
    pub expect_min: Option<u32>,
    /// Who asked.
    pub agent: String,
    /// Their track.
    pub track: Option<String>,
    /// What for.
    pub purpose: String,
    /// The harness to bind to.
    pub harness: Option<ProcIdentity>,
    /// Seconds a pending holder waits to be asked about again.
    pub ttl_s: u64,
}

impl HoldSpec {
    /// A spec with a fresh id and the default pending time to live.
    #[must_use]
    pub fn new(dir: &Path, name: &str, weight: u32, agent: &str, purpose: &str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            holder: new_holder_id(),
            name: name.to_owned(),
            weight,
            min: None,
            expect_min: None,
            agent: agent.to_owned(),
            track: None,
            purpose: purpose.to_owned(),
            harness: None,
            ttl_s: PENDING_TTL.as_secs(),
        }
    }
}

/// Whether `weight` of `name` can ever be granted. The refusal says why.
///
/// # Errors
///
/// The text of the refusal.
pub fn validate(res: &Resources, name: &str, weight: u32) -> Result<(), String> {
    validate_range(res, name, None, weight)
}

/// Whether between `min` and `max` of `name` can ever be granted (`min` `None`: exactly
/// `max`). Only `cpu` takes a range; a most above its capacity is cut to the capacity
/// when it is granted, a least above it can never be.
///
/// # Errors
///
/// The text of the refusal.
pub fn validate_range(
    res: &Resources,
    name: &str,
    min: Option<u32>,
    max: u32,
) -> Result<(), String> {
    if let Err(e) = LockName::new(name) {
        return Err(e.to_string());
    }
    let never = |r: &Resource, w: u32| {
        format!(
            "`{name}` has capacity {} {}; a weight of {w} can never be granted",
            r.capacity, r.unit
        )
    };
    match (res.get(name), min) {
        (Some(_), Some(_)) if name != CPU => Err(format!(
            "`{name}` takes a weight, not a range; only `cpu` takes MIN..MAX"
        )),
        (Some(_), Some(m)) if m == 0 || m > max => Err(format!(
            "a range of {m}..{max} can never be granted: its least must be at least 1 and at \
             most its most"
        )),
        (Some(r), Some(m)) if m > r.capacity => Err(never(r, m)),
        (Some(r), None) if max == 0 || max > r.capacity => Err(never(r, max)),
        (Some(_), _) => Ok(()),
        (None, _) if min.is_some() || max != 1 => Err(format!(
            "`{name}` is exclusive (resources.toml declares no capacity for it); \
             a weight of {max} means nothing, ask for it without one"
        )),
        (None, _) => Ok(()),
    }
}

/// A holding in progress or in force. Dropping it removes the record and then
/// lets go of the kernel locks, and last of its live lock.
#[derive(Debug)]
pub struct Claim {
    record: HoldRecord,
    record_path: PathBuf,
    // Dropped after `record_path` is removed (fields drop in order, after `Drop`).
    _slots: Vec<OwnedFd>,
    _plain: Option<LockGuard>,
    live: Option<LiveLock>,
}

impl Claim {
    /// The record as it was written.
    #[must_use]
    pub fn record(&self) -> &HoldRecord {
        &self.record
    }

    /// Record that the holder's processes were busy now (`lock list` flags a holding
    /// idle from this). Nothing for a claim without a live lock.
    pub fn mark_busy(&self) {
        if let Some(l) = &self.live {
            l.mark_busy(Utc::now());
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.record_path);
    }
}

fn write_record(mgr: &LockManager, rec: &HoldRecord) -> Result<(), LockError> {
    let path = rec.path(&mgr.dir);
    let tmp = path.with_extension(format!("{}.tmp", rec.holder));
    let json = serde_json::to_vec_pretty(rec)
        .map_err(|e| LockError::io("serialising record", &path, e.into()))?;
    let fd = rustix::fs::open(
        &tmp,
        OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::from_raw_mode(mgr.file_mode),
    )
    .map_err(|e| LockError::io("creating record", &tmp, e.into()))?;
    let mut file = fs::File::from(fd);
    file.write_all(&json)
        .and_then(|()| file.write_all(b"\n"))
        .map_err(|e| LockError::io("writing record", &tmp, e))?;
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        LockError::io("installing record", &path, e)
    })
}

/// Judge a record: by its live lock where it keeps one (alive or gone, read the same
/// from any pid namespace), else by its pid as before.
fn judge(dir: &Path, record: HoldRecord) -> Row {
    let here = proc_stat::pid_namespace();
    let comparable = record
        .process
        .as_ref()
        .is_none_or(|p| p.comparable_from(here));
    let held = record.state == HoldState::Held;
    let orphaned = held && record.harness.as_ref().is_some_and(ProcIdentity::is_dead);
    if record.live_lock {
        let status = if !live_by_lock(dir, &record) {
            Status::Dead
        } else if orphaned {
            Status::Orphaned
        } else if held {
            Status::Held
        } else {
            Status::Waiting
        };
        let foreign = status != Status::Dead && !comparable;
        let busy_at = (status != Status::Dead)
            .then(|| busy_at_of(dir, &record))
            .flatten();
        return Row {
            record,
            status,
            foreign,
            busy_at,
        };
    }
    let judged = record
        .process
        .as_ref()
        .map_or(Liveness::Dead, ProcIdentity::liveness);
    let status = if judged == Liveness::Dead {
        Status::Dead
    } else if judged == Liveness::Unknown {
        Status::Unknown
    } else if orphaned {
        Status::Orphaned
    } else if held {
        Status::Held
    } else {
        Status::Waiting
    };
    Row {
        record,
        status,
        foreign: false,
        busy_at: None,
    }
}

/// Every holding recorded in `dir`, judged now: attention first, then by name and
/// request time.
#[must_use]
pub fn rows(dir: &Path) -> Vec<Row> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Row> = entries
        .flatten()
        .filter(|e| {
            let n = e.file_name();
            let n = n.to_string_lossy();
            n.contains(".owner.h-") && !n.ends_with(".tmp")
        })
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .filter_map(|raw| serde_json::from_str::<HoldRecord>(&raw).ok())
        .map(|r| judge(dir, r))
        .collect();
    out.sort_by(|a, b| {
        (
            !a.attention(),
            &a.record.name,
            a.record.requested_at,
            &a.record.holder,
        )
            .cmp(&(
                !b.attention(),
                &b.record.name,
                b.record.requested_at,
                &b.record.holder,
            ))
    });
    out
}

/// Locks held through the plain interface that no record accounts for.
#[must_use]
pub fn unrecorded(mgr: &LockManager, rows: &[Row]) -> Vec<LockInfo> {
    let pids: Vec<i32> = rows.iter().map(|r| r.record.pid()).collect();
    mgr.list()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| i.held && i.pid().is_none_or(|p| !pids.contains(&p)))
        .collect()
}

/// Units of `name` held now by live holders.
#[must_use]
pub fn held_weight(rows: &[Row], name: &str) -> u32 {
    rows.iter()
        .filter(|r| r.record.name == name && r.record.state == HoldState::Held)
        .filter(|r| matches!(r.status, Status::Held | Status::Orphaned | Status::Unknown))
        .map(|r| r.record.weight)
        .sum()
}

/// What `asked` reads as: `4` or `2..8`.
fn asked(min: Option<u32>, max: u32) -> String {
    match min {
        Some(m) if m != max => format!("{m}..{max}"),
        _ => max.to_string(),
    }
}

fn earlier_waiter(rows: &[Row], spec: &HoldSpec, requested_at: DateTime<Utc>) -> Option<String> {
    rows.iter()
        .filter(|r| r.status == Status::Waiting && r.record.name == spec.name)
        .filter(|r| r.record.holder != spec.holder)
        .find(|r| (r.record.requested_at, &r.record.holder) < (requested_at, &spec.holder))
        .map(|r| {
            format!(
                "behind {}'s earlier request for {}",
                r.record.agent,
                asked(r.record.min, r.record.weight)
            )
        })
}

/// The gate of a counted resource, held for the moment of a grab; `None` when it
/// could not be had within [`GATE_WAIT`].
fn take_gate(mgr: &LockManager, stem: &str) -> Result<Option<OwnedFd>, LockError> {
    let path = mgr.dir.join(format!("{stem}.gate"));
    let gate = mgr.open_lock(&path)?;
    let started = Instant::now();
    while !flock_try(&gate).map_err(|e| LockError::io("locking", &path, e.into()))? {
        if started.elapsed() > GATE_WAIT {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(2));
    }
    Ok(Some(gate))
}

/// Try slot `i` of `stem`: its descriptor, locked, or `None` where another holds it.
fn try_slot(mgr: &LockManager, stem: &str, i: u32) -> Result<Option<OwnedFd>, LockError> {
    let path = mgr.dir.join(format!("{stem}.slot.{i}"));
    let fd = mgr.open_lock(&path)?;
    Ok(flock_try(&fd)
        .map_err(|e| LockError::io("locking", &path, e.into()))?
        .then_some(fd))
}

/// One go at the slots of a counted resource. `None` means not enough were free.
fn grab_slots(
    mgr: &LockManager,
    stem: &str,
    capacity: u32,
    weight: u32,
) -> Result<Option<Vec<(u32, OwnedFd)>>, LockError> {
    let Some(_gate) = take_gate(mgr, stem)? else {
        return Ok(None);
    };
    let mut taken = Vec::new();
    for i in 0..capacity {
        if let Some(fd) = try_slot(mgr, stem, i)? {
            taken.push((i, fd));
            if taken.len() == weight as usize {
                return Ok(Some(taken));
            }
        }
    }
    // Not enough: `taken` drops here, and every slot with it.
    Ok(None)
}

/// The pool's CPUs that are free now, each locked by the descriptor returned with it.
/// Called under the cpu gate, so no grant runs beside it.
fn lock_free_cpus(mgr: &LockManager, r: &Resource) -> Result<Vec<(u32, OwnedFd)>, LockError> {
    let stem = stem_of(CPU);
    let mut free = Vec::new();
    for &c in &r.cpus {
        if let Some(fd) = try_slot(mgr, &stem, c)? {
            free.push((c, fd));
        }
    }
    Ok(free)
}

/// The pool's CPUs some grant holds now, by their kernel locks.
///
/// # Errors
///
/// When the lock directory cannot be used.
pub fn cpus_held(mgr: &LockManager, r: &Resource) -> Result<Vec<u32>, LockError> {
    let free: BTreeSet<u32> = lock_free_cpus(mgr, r)?
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    Ok(r.cpus
        .iter()
        .copied()
        .filter(|c| !free.contains(c))
        .collect())
}

/// A `heavy` that stops new cpu grants, by the records: one held, or one waited for by a
/// live holder. The turnstile: a timed run waiting for the box is not overtaken.
fn heavy_in_the_way(rows: &[Row]) -> Option<String> {
    rows.iter()
        .filter(|r| r.record.name == HEAVY)
        .find_map(|r| match (r.status, r.record.state) {
            (Status::Held | Status::Orphaned | Status::Unknown, HoldState::Held) => Some(format!(
                "heavy is held by {} for a timed run: no cpu grant until it ends",
                r.record.agent
            )),
            (Status::Waiting, _) => Some(format!(
                "heavy is waited for by {}: no new cpu grant until its timed run ends",
                r.record.agent
            )),
            _ => None,
        })
}

/// What `lock list` and `hold(action="list")` say of `cpu`, in four lines: held and free
/// with the pool and the reserve; the claims against the CPUs measured busy, with a
/// warning where the claims exceed the use by more than one CPU (a claim larger than its
/// job holds CPUs idle that others could run on); the
/// queue, oldest first, and a `heavy` in the way; the package's temperature against the
/// heat gate. It measures for a second.
#[must_use]
pub fn cpu_summary(rows: &[Row], r: &Resource) -> String {
    let held = held_weight(rows, CPU);
    let mut lines = vec![format!(
        "cpu: {held} of {} {} held, {} free (pool {}; kept back {}){}",
        r.capacity,
        r.unit,
        r.capacity.saturating_sub(held),
        cpu::format_list(&r.cpus),
        cpu::format_list(&r.reserved),
        overrun(held, r.capacity)
    )];
    let online = r.cpus.len() + r.reserved.len();
    lines.push(match cpu::idle_cpus(online) {
        Some(idle) => {
            let busy = (online as f64 - idle).max(0.0);
            let over = f64::from(held) - busy;
            if over > 1.0 {
                format!(
                    "claims {held} against {busy:.1} CPUs measured busy: the claims exceed the use \
                     by {over:.1}; claim what a job uses (a single-threaded job is cpu=1)"
                )
            } else {
                format!("claims {held} against {busy:.1} CPUs measured busy")
            }
        }
        None => format!("claims {held}; busy CPUs cannot be measured here"),
    });
    let queue: Vec<String> = rows
        .iter()
        .filter(|w| w.record.name == CPU && w.status == Status::Waiting)
        .map(|w| {
            format!(
                "{} wants {} ({})",
                w.record.agent,
                asked(w.record.min, w.record.weight),
                age(w.record.requested_at)
            )
        })
        .collect();
    let mut queue_line = if queue.is_empty() {
        "queue: empty".to_owned()
    } else {
        format!("queue, oldest first: {}", queue.join(", "))
    };
    if let Some(note) = heavy_in_the_way(rows) {
        queue_line.push_str("; ");
        queue_line.push_str(&note);
    }
    lines.push(queue_line);
    lines.push(match (cpu::package_temp_c(), r.max_temp_c) {
        (Some(t), 0) => format!("package {t:.0} C (no heat gate)"),
        (Some(t), max) => format!("package {t:.0} C (new grants below {max} C)"),
        (None, _) => "package temperature unreadable (the heat gate holds nothing)".to_owned(),
    });
    lines.join("\n")
}

/// Measured idle CPUs less the reserve, rounded: what load outside these locks leaves.
/// `None` where `/proc/stat` cannot be read, and then only the claims count.
fn measured_free(r: &Resource) -> Option<(usize, f64)> {
    let idle = cpu::idle_cpus(r.cpus.len() + r.reserved.len())?;
    let free = (idle - f64::from(r.reserve) + 0.5).floor().max(0.0);
    Some((free as usize, idle))
}

/// The heat gate: the note to wait with while the CPU package is at or above the limit.
/// An unreadable sensor never holds a grant.
fn too_hot(r: &Resource) -> Option<String> {
    let t = cpu::package_temp_c()?;
    (r.max_temp_c > 0 && t >= f64::from(r.max_temp_c)).then(|| {
        format!(
            "the CPU package reads {t:.0} C; cpu grants wait until it is below {} C",
            r.max_temp_c
        )
    })
}

/// One go at a cpu grant: between `spec.min` and `spec.weight` particular CPUs, as many as
/// are free both by the claims and by measurement, whole cores first.
fn grab_cpus(
    mgr: &LockManager,
    r: &Resource,
    spec: &HoldSpec,
    all: &[Row],
) -> Result<Result<Vec<(u32, OwnedFd)>, String>, LockError> {
    if let Some(note) = heavy_in_the_way(all) {
        return Ok(Err(note));
    }
    if let Some(note) = too_hot(r) {
        return Ok(Err(note));
    }
    let least = spec.min.unwrap_or(spec.weight) as usize;
    let most = spec.weight.min(r.capacity) as usize;
    // Measured before the gate: it takes a second, and the gate is held for microseconds.
    let measured = measured_free(r);
    let Some(_gate) = take_gate(mgr, &stem_of(CPU))? else {
        return Ok(Err("the cpu gate is busy".to_owned()));
    };
    // A heavy taken through the plain interface has no record; the kernel knows.
    if mgr.is_held(&LockName::new(HEAVY)?)? {
        return Ok(Err(
            "heavy is held for a timed run: no cpu grant until it ends".to_owned(),
        ));
    }
    let free = lock_free_cpus(mgr, r)?;
    let unclaimed = free.len();
    let usable = measured.map_or(unclaimed, |(m, _)| m.min(unclaimed));
    if usable < least {
        let why = match measured {
            Some((_, idle)) => format!(
                "{usable} CPUs free: {unclaimed} of {} unclaimed, {idle:.1} measured idle less {} \
                 kept back",
                r.capacity, r.reserve
            ),
            None => format!("{unclaimed} of {} CPUs unclaimed", r.capacity),
        };
        return Ok(Err(format!("{why}; {least} needed")));
    }
    let set: BTreeSet<u32> = free.iter().map(|(c, _)| *c).collect();
    let chosen = match &r.topology {
        Some(t) => cpu::choose(t, &set, most.min(usable)),
        None => set.iter().copied().take(most.min(usable)).collect(),
    };
    // The CPUs not chosen are let go here, with their descriptors.
    Ok(Ok(free
        .into_iter()
        .filter(|(c, _)| chosen.contains(c))
        .collect()))
}

/// One go at `heavy` where `cpu` is declared: under the cpu gate, taken only when no CPU
/// of the pool is held, so that the timed run has the box; while it waits, its record
/// stops new cpu grants ([`heavy_in_the_way`]).
fn grab_heavy(
    mgr: &LockManager,
    cpu_res: &Resource,
    name: &LockName,
    desc: &str,
) -> Result<Result<LockGuard, String>, LockError> {
    let Some(_gate) = take_gate(mgr, &stem_of(CPU))? else {
        return Ok(Err("the cpu gate is busy".to_owned()));
    };
    let held = cpus_held(mgr, cpu_res)?;
    if !held.is_empty() {
        return Ok(Err(format!(
            "waiting for the running cpu grants to end (CPUs {} held); no new one is made \
             meanwhile",
            cpu::format_list(&held)
        )));
    }
    match mgr.acquire(name, Acquire::Refuse, desc) {
        Ok(guard) => Ok(Ok(guard)),
        Err(e) if e.is_contention() => Ok(Err("held by another process".to_owned())),
        Err(e) => Err(e),
    }
}

impl Claim {
    /// One attempt. `Ok(Err(note))` means busy, and says why.
    ///
    /// # Errors
    ///
    /// When the lock directory cannot be used.
    pub fn try_new(
        mgr: &LockManager,
        res: &Resources,
        spec: &HoldSpec,
        requested_at: DateTime<Utc>,
    ) -> Result<Result<Self, String>, LockError> {
        Self::try_grant(mgr, res, spec, requested_at, &mut None)
    }

    /// [`Self::try_new`], handing the holder's live lock to the claim when it is granted.
    fn try_grant(
        mgr: &LockManager,
        res: &Resources,
        spec: &HoldSpec,
        requested_at: DateTime<Utc>,
        live: &mut Option<LiveLock>,
    ) -> Result<Result<Self, String>, LockError> {
        let name = LockName::new(&spec.name)?;
        if let Err(text) = validate_range(res, &spec.name, spec.min, spec.weight) {
            return Err(LockError::InvalidName(text));
        }
        let all = rows(&mgr.dir);
        if let Some(note) = earlier_waiter(&all, spec, requested_at) {
            return Ok(Err(note));
        }
        let declared = res.get(&spec.name);
        if let Some(r) = declared
            && r.check_available
            && let Some(avail) = mem_available_gib()
            && avail < f64::from(spec.weight + r.reserve)
        {
            return Ok(Err(format!(
                "MemAvailable is {avail:.1} GB, {} needed plus {} reserve",
                spec.weight, r.reserve
            )));
        }
        let desc = format!("{}: {}", spec.agent, spec.purpose);
        let (slots, plain, slot_ids) = match (declared, res.get(CPU)) {
            (Some(r), _) if spec.name == CPU => match grab_cpus(mgr, r, spec, &all)? {
                Ok(taken) => {
                    let ids = taken.iter().map(|(i, _)| *i).collect();
                    (taken.into_iter().map(|(_, fd)| fd).collect(), None, ids)
                }
                Err(note) => return Ok(Err(note)),
            },
            (Some(r), _) => match grab_slots(mgr, &name.file_stem(), r.capacity, spec.weight)? {
                Some(taken) => {
                    let ids = taken.iter().map(|(i, _)| *i).collect();
                    (taken.into_iter().map(|(_, fd)| fd).collect(), None, ids)
                }
                None => return Ok(Err(busy_note(&all, spec, r))),
            },
            (None, Some(cpu_res)) if spec.name == HEAVY => {
                match grab_heavy(mgr, cpu_res, &name, &desc)? {
                    Ok(guard) => (Vec::new(), Some(guard), Vec::new()),
                    Err(note) => return Ok(Err(note)),
                }
            }
            (None, _) => match mgr.acquire(&name, Acquire::Refuse, &desc) {
                Ok(guard) => (Vec::new(), Some(guard), Vec::new()),
                Err(e) if e.is_contention() => {
                    return Ok(Err("held by another process".to_owned()));
                }
                Err(e) => return Err(e),
            },
        };
        let granted: u32 = if spec.name == CPU {
            u32::try_from(slots.len()).unwrap_or(u32::MAX)
        } else {
            spec.weight
        };
        let record = HoldRecord {
            v: HoldRecord::VERSION,
            holder: spec.holder.clone(),
            name: spec.name.clone(),
            weight: granted,
            min: spec.min,
            slots: slot_ids,
            capacity: declared.map(|r| r.capacity),
            unit: declared.map(|r| r.unit.clone()).unwrap_or_default(),
            state: HoldState::Held,
            agent: spec.agent.clone(),
            track: spec.track.clone(),
            purpose: spec.purpose.clone(),
            harness: spec.harness.clone(),
            process: own_identity(),
            requested_at,
            granted_at: Some(Utc::now()),
            note: None,
            live_lock: live.is_some(),
            expect_min: spec.expect_min,
        };
        let record_path = record.path(&mgr.dir);
        let claim = Self {
            record,
            record_path,
            _slots: slots,
            _plain: plain,
            live: live.take(),
        };
        write_record(mgr, &claim.record)?;
        Ok(Ok(claim))
    }
}

fn busy_note(all: &[Row], spec: &HoldSpec, r: &Resource) -> String {
    // The figure held, not capped at the capacity: after a cut, more is held than
    // there is (OW-1).
    let held = held_weight(all, &spec.name);
    format!(
        "{held} of {} {} held, {} needed",
        r.capacity, r.unit, spec.weight
    )
}

/// After a cut below what is held: ` (N over: the capacity is below what is held)`,
/// else nothing.
#[must_use]
pub fn overrun(held: u32, capacity: u32) -> String {
    if held > capacity {
        format!(
            " ({} over: the capacity is below what is held)",
            held - capacity
        )
    } else {
        String::new()
    }
}

fn own_identity() -> Option<ProcIdentity> {
    ProcIdentity::of(i32::try_from(std::process::id()).ok()?)
}

/// How a wait ended.
#[derive(Debug)]
pub enum Wait {
    /// Granted.
    Granted(Box<Claim>),
    /// Given up, for the reason `keep_going` gave.
    Gave(String),
}

/// Take what `spec` asks for, waiting for as long as `keep_going` returns `None`.
///
/// While it waits, a record in state [`HoldState::Waiting`] stands for the request,
/// so that others see it and are served after it.
///
/// # Errors
///
/// When the lock directory cannot be used, or the request can never be granted.
pub fn acquire_with(
    mgr: &LockManager,
    res: &Resources,
    spec: &HoldSpec,
    mut keep_going: impl FnMut() -> Option<String>,
) -> Result<Wait, LockError> {
    let requested_at = Utc::now();
    let mut announced: Option<String> = None;
    let mut waiting_path = None;
    // Locked before any record is written, so that every record of this holder is read
    // as alive for as long as the holder is.
    let mut live = Some(LiveLock::take(mgr, &spec.name, &spec.holder)?);
    let mut res = res.clone();
    let mut stamp = table_stamp(&mgr.dir);
    loop {
        // OW-1: the table a request waits under is the one in force, not the one it
        // started with. A raise reaches a request already queued (the queue serves only
        // its oldest), and a table that can never grant it ends the wait at once.
        let now = table_stamp(&mgr.dir);
        if now != stamp {
            stamp = now;
            // A table that does not parse is left for the next look: it is written by
            // rename, so this is a hand edit in progress, not a half-written file.
            if let Ok(fresh) = Resources::load(&mgr.dir) {
                if let Err(why) = validate_range(&fresh, &spec.name, spec.min, spec.weight) {
                    if let Some(p) = waiting_path {
                        let _ = fs::remove_file(p);
                    }
                    return Ok(Wait::Gave(format!("the lock table changed: {why}")));
                }
                res = fresh;
            }
        }
        let outcome = Claim::try_grant(mgr, &res, spec, requested_at, &mut live)?;
        match outcome {
            Ok(claim) => return Ok(Wait::Granted(Box::new(claim))),
            Err(note) => {
                if announced.as_ref() != Some(&note) {
                    let rec = waiting_record(&res, spec, requested_at, &note, true);
                    rewrite_waiting(mgr, &rec)?;
                    waiting_path = Some(rec.path(&mgr.dir));
                    announced = Some(note);
                }
            }
        }
        if let Some(reason) = keep_going() {
            if let Some(p) = waiting_path {
                let _ = fs::remove_file(p);
            }
            // The last word the request waited on goes with it: "timed out" alone does
            // not say that a heavy was in the way, or the package was hot.
            return Ok(Wait::Gave(match announced {
                Some(note) => format!("{reason} ({note})"),
                None => reason,
            }));
        }
        thread::sleep(POLL);
    }
}

/// The lock table's file as last seen: changed when its modification time, inode
/// or size is (a write by rename changes the inode). `None` where there is no file.
fn table_stamp(dir: &Path) -> Option<(SystemTime, u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(dir.join(crate::resources::RESOURCES_FILE)).ok()?;
    Some((m.modified().ok()?, m.ino(), m.len()))
}

/// Write a waiting record whose note changed, keeping the time it was last
/// asked about.
///
/// A pending holder's time to live runs from its record's modification time,
/// which [`touch`] sets when the agent asks again. A new note ("MemAvailable is
/// 31.4 GB", "behind B") is the holder's own news, not the agent asking: had it
/// reset the clock, a waiter for `memory` would never expire, since the note
/// moves with every tenth of a gigabyte, and an abandoned request would stay
/// first in line and then hold its share for nobody.
fn rewrite_waiting(mgr: &LockManager, rec: &HoldRecord) -> Result<(), LockError> {
    let path = rec.path(&mgr.dir);
    let asked = fs::metadata(&path).and_then(|m| m.modified()).ok();
    write_record(mgr, rec)?;
    if let Some(t) = asked
        && let Ok(f) = fs::OpenOptions::new().write(true).open(&path)
    {
        let _ = f.set_modified(t);
    }
    Ok(())
}

fn waiting_record(
    res: &Resources,
    spec: &HoldSpec,
    requested_at: DateTime<Utc>,
    note: &str,
    live_lock: bool,
) -> HoldRecord {
    let declared = res.get(&spec.name);
    HoldRecord {
        v: HoldRecord::VERSION,
        holder: spec.holder.clone(),
        name: spec.name.clone(),
        weight: spec.weight,
        min: spec.min,
        slots: Vec::new(),
        capacity: declared.map(|r| r.capacity),
        unit: declared.map(|r| r.unit.clone()).unwrap_or_default(),
        state: HoldState::Waiting,
        agent: spec.agent.clone(),
        track: spec.track.clone(),
        purpose: spec.purpose.clone(),
        harness: spec.harness.clone(),
        process: own_identity(),
        requested_at,
        granted_at: None,
        note: Some(note.to_owned()),
        live_lock,
        expect_min: spec.expect_min,
    }
}

/// The body of the hidden subcommand: take the lock, hold it until the harness
/// ends or the record is withdrawn, let go. Returns the process exit code.
#[must_use]
pub fn run_holder(spec_json: &str) -> i32 {
    let spec: HoldSpec = match serde_json::from_str(spec_json) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("holder: bad spec: {e}");
            return 2;
        }
    };
    match hold_until_released(&spec) {
        Ok(()) => 0,
        Err(text) => {
            let mgr = LockManager::with_dir(&spec.dir);
            if let Ok(mgr) = mgr {
                let mut rec =
                    waiting_record(&Resources::default(), &spec, Utc::now(), &text, false);
                rec.state = HoldState::Failed;
                let _ = write_record(&mgr, &rec);
            }
            eprintln!("holder: {text}");
            1
        }
    }
}

fn hold_until_released(spec: &HoldSpec) -> Result<(), String> {
    let mgr = LockManager::with_dir(&spec.dir).map_err(|e| e.to_string())?;
    let res = Resources::load(&spec.dir)?;
    let path = record_path(&spec.dir, &spec.name, &spec.holder);
    let ttl = Duration::from_secs(spec.ttl_s);
    let harness_gone = || spec.harness.as_ref().is_some_and(ProcIdentity::is_dead);
    let withdrawn = || !path.exists();
    let mut first = true;
    let wait = acquire_with(&mgr, &res, spec, || {
        if harness_gone() {
            return Some("its harness ended".to_owned());
        }
        // The first look is before the record is written for the first time.
        if std::mem::take(&mut first) {
            return None;
        }
        if withdrawn() {
            return Some("withdrawn".to_owned());
        }
        let idle = fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .unwrap_or_default();
        (idle > ttl).then(|| "not asked about again".to_owned())
    })
    .map_err(|e| e.to_string())?;
    let Wait::Granted(claim) = wait else {
        return Ok(());
    };
    // Held. A holder bound to nothing waits for a signal, or for its record to go.
    // Bound to a harness, it measures the harness's process tree, where the agent's
    // commands run, so that a hold kept past its step shows as idle.
    let mut meter = spec.harness.as_ref().map(|h| ActivityMeter::new(h.pid));
    if let Some(m) = &mut meter {
        let _ = m.sample();
        claim.mark_busy();
    }
    let mut next = Instant::now() + SAMPLE_EVERY;
    while !harness_gone() && claim.record_path.exists() {
        if Instant::now() >= next {
            next += SAMPLE_EVERY;
            if meter.as_mut().and_then(ActivityMeter::sample) == Some(true) {
                claim.mark_busy();
            }
        }
        thread::sleep(POLL);
    }
    drop(claim);
    Ok(())
}

/// What the holding someone asked for turned into.
#[derive(Debug, Clone)]
pub enum Answer {
    /// Granted (or already held by this caller).
    Granted(Box<HoldRecord>),
    /// Still waiting; the holder keeps the place until it is not asked about.
    Waiting(Box<HoldRecord>),
    /// Not granted, and not kept waiting.
    Refused(Box<HoldRecord>),
}

/// Who is asking, and for what.
#[derive(Debug, Clone)]
pub struct Request {
    /// The resource.
    pub name: String,
    /// How much; 1 for an exclusive lock. The most, where `min` asks for a range.
    pub weight: u32,
    /// The least that will do, for `cpu`; `None` is exactly `weight`.
    pub min: Option<u32>,
    /// Minutes the caller expects to hold it.
    pub expect_min: Option<u32>,
    /// Seconds to wait in this call; at most [`MAX_WAIT_S`].
    pub wait_s: u64,
    /// Who.
    pub agent: String,
    /// Their track.
    pub track: Option<String>,
    /// What for.
    pub purpose: String,
    /// The harness process, where found.
    pub harness: Option<ProcIdentity>,
    /// Seconds a pending holder waits to be asked about again: [`PENDING_TTL`]
    /// where `None`.
    pub ttl_s: Option<u64>,
}

/// The wait one call makes, whatever was asked.
#[must_use]
pub fn clamp_wait(wait_s: u64) -> Duration {
    Duration::from_secs(wait_s.min(MAX_WAIT_S))
}

/// Ask for a holding: start a holder, or find the one this caller already has, and
/// wait up to `wait_s` for it. Calling again keeps the place.
///
/// `exe` is re-executed with [`HOLDER_SUBCOMMAND`]; it must call [`run_holder`].
///
/// # Errors
///
/// The refusal text: an impossible request, a holder that could not start, a
/// directory that cannot be used.
pub fn request(exe: &Path, mgr: &LockManager, req: &Request) -> Result<Answer, String> {
    request_within(exe, mgr, req, HOLDER_STARTUP)
}

/// [`request`] with the time a new holder has to write its first record given,
/// so that a test need not wait the whole of [`HOLDER_STARTUP`].
///
/// A holder that has written nothing by then is ended and reaped, and what it may
/// have taken or written in the instant before is removed: an error that says
/// nothing was taken is never returned while a holder of this request lives.
///
/// # Errors
///
/// As [`request`].
pub fn request_within(
    exe: &Path,
    mgr: &LockManager,
    req: &Request,
    startup: Duration,
) -> Result<Answer, String> {
    let res = Resources::load(&mgr.dir)?;
    request_given(exe, mgr, &res, req, startup)
}

/// [`request_within`] with the resources the request is checked against given, rather
/// than read here: a test of a machine it fakes for its holders checks against the same
/// fake. The holder reads the lock directory's own.
///
/// # Errors
///
/// As [`request`].
pub fn request_given(
    exe: &Path,
    mgr: &LockManager,
    res: &Resources,
    req: &Request,
    startup: Duration,
) -> Result<Answer, String> {
    let started = Instant::now();
    validate_range(res, &req.name, req.min, req.weight)?;
    let wait = clamp_wait(req.wait_s);

    let mine = |r: &Row| {
        r.status != Status::Dead
            && r.record.name == req.name
            && r.record.agent == req.agent
            && r.record.harness.as_ref().map(|h| h.pid) == req.harness.as_ref().map(|h| h.pid)
    };
    let all = rows(&mgr.dir);
    if res.get(CPU).is_some()
        && let Some(text) = waits_on_itself(&all, req)
    {
        return Err(text);
    }
    let existing = all.into_iter().find(mine);
    let mut child = None;
    let (holder, fresh) = if let Some(row) = existing {
        if row.record.state == HoldState::Held {
            return Ok(Answer::Granted(Box::new(row.record)));
        }
        touch(&mgr.dir, &row.record);
        (row.record.holder, false)
    } else {
        sweep_dead(&mgr.dir, &req.name);
        let mut spec = HoldSpec::new(&mgr.dir, &req.name, req.weight, &req.agent, &req.purpose);
        spec.min = req.min;
        spec.expect_min = req.expect_min;
        spec.track.clone_from(&req.track);
        spec.harness.clone_from(&req.harness);
        if let Some(t) = req.ttl_s {
            spec.ttl_s = t;
        }
        child = Some(spawn_holder(exe, &spec)?);
        (spec.holder, true)
    };
    let path = record_path(&mgr.dir, &req.name, &holder);
    let read = || {
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<HoldRecord>(&raw).ok())
    };
    let cap = started + wait;
    // A holder that has not written anything within this long is not coming.
    let startup = started + startup;
    loop {
        match read() {
            Some(rec) if rec.state == HoldState::Held => {
                reap_later(child);
                return Ok(Answer::Granted(Box::new(rec)));
            }
            Some(rec) if rec.state == HoldState::Failed => {
                reap_later(child);
                let _ = fs::remove_file(&path);
                return Err(rec.note.unwrap_or_else(|| "the holder failed".to_owned()));
            }
            Some(rec) => {
                if Instant::now() >= cap {
                    reap_later(child);
                    if req.wait_s == 0 && fresh {
                        withdraw(&mgr.dir, &rec);
                        return Ok(Answer::Refused(Box::new(rec)));
                    }
                    return Ok(Answer::Waiting(Box::new(rec)));
                }
            }
            None if Instant::now() >= startup => {
                if let Some(c) = child {
                    abandon(&mgr.dir, &req.name, &holder, c);
                }
                return Err("the holder process did not start; nothing was taken".to_owned());
            }
            None => {}
        }
        thread::sleep(Duration::from_millis(25));
    }
}

/// `heavy` and `cpu` exclude each other: a caller that holds or waits for one and asks
/// for the other would wait on itself. `heavy` is the whole machine, so it needs no cpu
/// beside it.
fn waits_on_itself(all: &[Row], req: &Request) -> Option<String> {
    let other = match req.name.as_str() {
        CPU => HEAVY,
        HEAVY => CPU,
        _ => return None,
    };
    let theirs = all.iter().any(|r| {
        r.status != Status::Dead
            && r.record.name == other
            && r.record.agent == req.agent
            && r.record.harness.as_ref().map(|h| h.pid) == req.harness.as_ref().map(|h| h.pid)
    });
    theirs.then(|| {
        if other == HEAVY {
            "you hold or wait for heavy, which is the whole machine for a timed run: no cpu grant \
             is made beside it. Release heavy first, or run without cpu"
                .to_owned()
        } else {
            "heavy waits for every cpu grant to end, yours too: release cpu first".to_owned()
        }
    })
}

fn touch(dir: &Path, rec: &HoldRecord) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(rec.path(dir)) {
        let _ = f.set_modified(SystemTime::now());
    }
}

fn sweep_dead(dir: &Path, name: &str) {
    for row in rows(dir) {
        if row.status == Status::Dead && row.record.name == name {
            let _ = fs::remove_file(row.record.path(dir));
            let _ = fs::remove_file(live_path(dir, name, &row.record.holder));
        }
    }
}

/// End a holder that did not start in time, and leave nothing of it. SIGKILL cannot be
/// caught or delayed, and the child is reaped before anything is removed, so it can
/// neither take a lock nor write a record afterwards; its `flock`s went with it.
///
/// The holder runs in a process group of its own ([`spawn_holder`]), so the whole group
/// is killed: a wrapper executable named by [`HOLDER_EXE_ENV`] that started the real
/// holder as a child would otherwise survive, and take the lock after the caller was
/// told nothing was taken.
fn abandon(dir: &Path, name: &str, holder: &str, mut child: Child) {
    let pid = i32::try_from(child.id()).unwrap_or(0);
    kill_own_group(pid);
    let _ = child.kill();
    let _ = child.wait();
    // It may have written in the instant before the kill. Withdrawing a record whose
    // process is gone removes the record and the plain lock's owner file.
    let path = record_path(dir, name, holder);
    let rec = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<HoldRecord>(&raw).ok());
    match rec {
        Some(rec) => {
            withdraw(dir, &rec);
        }
        None => {
            let _ = fs::remove_file(&path);
        }
    }
    // Killed after it took a plain lock and before its record was written, it left
    // the lock's owner file naming it, which no record leads to.
    remove_owner_of(dir, name, pid);
}

/// Reap a holder that did start, so that one that ends is not left a zombie of the
/// server.
fn reap_later(child: Option<Child>) {
    if let Some(mut child) = child {
        thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

fn spawn_holder(exe: &Path, spec: &HoldSpec) -> Result<Child, String> {
    let json = serde_json::to_string(spec).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg(HOLDER_SUBCOMMAND)
        .arg(json)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Its own process group: a signal to the server's group does not reach it.
        .process_group(0);
    cmd.spawn()
        .map_err(|e| format!("starting the holder {}: {e}", exe.display()))
}

/// SIGKILL the process group that `pid` leads. Does nothing for a process that is
/// not its group's leader: `kill(-pid)` would otherwise be addressed to whatever
/// group has that number.
fn kill_own_group(pid: i32) {
    let Some(p) = rustix::process::Pid::from_raw(pid) else {
        return;
    };
    if pgrp_of(pid) == Some(pid) {
        let _ = rustix::process::kill_process_group(p, rustix::process::Signal::KILL);
    }
}

/// The process group of `pid`, from field 5 of its `stat` (read there rather than
/// with `getpgid`, which answers 0 for a group outside the reader's pid namespace).
fn pgrp_of(pid: i32) -> Option<i32> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = raw.rfind(')')?;
    raw[close + 1..]
        .split_ascii_whitespace()
        .nth(2)?
        .parse()
        .ok()
}

fn signal(pid: i32, sig: rustix::process::Signal) {
    if let Some(pid) = rustix::process::Pid::from_raw(pid) {
        let _ = rustix::process::kill_process(pid, sig);
    }
}

/// Signal a holder, and its whole process group where it leads one (it is spawned
/// with `process_group(0)`), so that a wrapper executable's child does not outlive
/// a release. A holder that is not its group's leader gets the signal alone.
fn signal_holder(pid: i32, sig: rustix::process::Signal) {
    if pgrp_of(pid) == Some(pid) {
        if let Some(p) = rustix::process::Pid::from_raw(pid) {
            let _ = rustix::process::kill_process_group(p, sig);
        }
    } else {
        signal(pid, sig);
    }
}

/// Withdraw a holding: end its holder and remove its record. Returns whether a
/// live holder had to be signalled.
///
/// A holder is signalled only when its recorded identity (pid, start time, boot
/// and pid namespace) matches a live process here: a recycled pid, or a pid of
/// another namespace, is never signalled. A record left by a holder that cannot
/// be judged from here is removed without a signal; the holder sees its record
/// withdrawn and lets go itself.
pub fn withdraw(dir: &Path, rec: &HoldRecord) -> bool {
    let mut signalled = false;
    if let Some(p) = rec.process.as_ref().filter(|p| p.is_live()) {
        signal_holder(p.pid, rustix::process::Signal::TERM);
        signalled = true;
        let until = Instant::now() + Duration::from_secs(2);
        while p.is_live() && Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
        }
        if p.is_live() {
            signal_holder(p.pid, rustix::process::Signal::KILL);
        }
    }
    // The plain lock's owner file, if the holder was killed before it removed it.
    // Not for a holder of another pid namespace, whose pid means nothing here.
    if rec
        .process
        .as_ref()
        .is_none_or(|p| p.liveness() != Liveness::Unknown)
    {
        remove_owner_of(dir, &rec.name, rec.pid());
    }
    let _ = fs::remove_file(rec.path(dir));
    // A holder that was signalled removes its own; one killed, or gone, left it.
    if !rec.live_lock || !live_by_lock(dir, rec) {
        let _ = fs::remove_file(live_path(dir, &rec.name, &rec.holder));
    }
    signalled
}

/// Remove the plain lock's owner file of `name` where it names `pid`, a holder that
/// is gone; another process's is left alone.
fn remove_owner_of(dir: &Path, name: &str, pid: i32) {
    if pid <= 0 {
        return;
    }
    let Ok(stem) = LockName::new(name).map(|n| n.file_stem()) else {
        return;
    };
    let owner = dir.join(format!("{stem}.owner"));
    let pid_matches = fs::read_to_string(&owner)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|v| v["pid"].as_i64())
        .is_some_and(|p| p == i64::from(pid));
    if pid_matches {
        let _ = fs::remove_file(owner);
    }
}

/// End every holding `select` chooses, and say what was ended.
pub fn release(dir: &Path, select: impl Fn(&HoldRecord) -> bool) -> Vec<Row> {
    let chosen: Vec<Row> = rows(dir)
        .into_iter()
        .filter(|r| select(&r.record))
        .collect();
    for row in &chosen {
        withdraw(dir, &row.record);
    }
    chosen
}

/// Whether `agent` is the one a `SubagentStop` hook names by `agent_id`: the
/// recorded name is `<role>@<id>`, or the id alone.
#[must_use]
pub fn agent_matches_id(agent: &str, agent_id: &str) -> bool {
    !agent_id.is_empty()
        && (agent == agent_id || agent.rsplit_once('@').is_some_and(|(_, id)| id == agent_id))
}

/// Holdings per resource name, for a summary.
#[must_use]
pub fn by_name(rows: &[Row]) -> BTreeMap<&str, Vec<&Row>> {
    let mut m: BTreeMap<&str, Vec<&Row>> = BTreeMap::new();
    for r in rows {
        m.entry(r.record.name.as_str()).or_default().push(r);
    }
    m
}

/// The environment in which a caller's executable is found for [`request`]: the
/// override, or this very executable.
///
/// # Errors
///
/// When neither can be found.
pub fn holder_exe() -> Result<PathBuf, String> {
    match std::env::var_os(HOLDER_EXE_ENV) {
        Some(p) if !p.is_empty() => Ok(PathBuf::from(p)),
        _ => std::env::current_exe().map_err(|e| format!("cannot find the holder executable: {e}")),
    }
}

/// Ask a process to end (SIGTERM). A process that is not there is not an error.
pub fn terminate(pid: i32) {
    signal(pid, rustix::process::Signal::TERM);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A holder killed after it took a plain lock and before it wrote its record
    /// leaves only the lock's owner file; giving up on it removes that, and leaves
    /// another process's alone.
    #[test]
    fn an_abandoned_holder_leaves_no_owner_file() {
        let dir = tempfile::tempdir().expect("dir");
        let stem = LockName::new("build").expect("name").file_stem();
        let owner = dir.path().join(format!("{stem}.owner"));
        let spawn = || {
            Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .spawn()
                .expect("sleep")
        };

        let child = spawn();
        fs::write(&owner, format!("{{\"pid\": {}}}", child.id())).expect("owner");
        abandon(dir.path(), "build", "h-1-abc", child);
        assert!(!owner.exists(), "the abandoned holder's owner file is left");

        let other = spawn();
        let mut someone = spawn();
        fs::write(&owner, format!("{{\"pid\": {}}}", someone.id())).expect("owner");
        abandon(dir.path(), "build", "h-1-def", other);
        assert!(owner.exists(), "another process's owner file was removed");
        let _ = someone.kill();
        let _ = someone.wait();
    }

    /// A wrapper holder executable that starts the real holder as a child leaves
    /// that child running when only the wrapper's pid is killed. The holder is
    /// its own process group's leader, and giving up on it ends the group.
    #[test]
    fn an_abandoned_holder_takes_its_whole_process_group_with_it() {
        let dir = tempfile::tempdir().expect("dir");
        let pidfile = dir.path().join("child.pid");
        let wrapper = Command::new("sh")
            .args([
                "-c",
                &format!("sleep 31 & echo $! > {}; wait", pidfile.display()),
            ])
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("wrapper");
        let until = Instant::now() + Duration::from_secs(5);
        let grandchild = loop {
            if let Some(pid) = fs::read_to_string(&pidfile)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
            {
                break pid;
            }
            assert!(
                Instant::now() < until,
                "the wrapper never started its child"
            );
            thread::sleep(Duration::from_millis(5));
        };
        assert!(crate::proc_stat::read_stat(grandchild).is_some());

        abandon(dir.path(), "build", "h-1-grp", wrapper);

        let until = Instant::now() + Duration::from_secs(3);
        while crate::proc_stat::read_stat(grandchild).is_some_and(|s| !s.is_zombie()) {
            assert!(
                Instant::now() < until,
                "the wrapper's child outlived the abandoned holder"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Releasing a holding whose holder is a wrapper that started the real holder as
    /// a child must end the child too: the holder leads its own process group, and
    /// `withdraw` signals the group.
    #[test]
    fn a_withdrawn_holder_takes_its_whole_process_group_with_it() {
        let dir = tempfile::tempdir().expect("dir");
        let pidfile = dir.path().join("child.pid");
        let mut wrapper = Command::new("sh")
            .args([
                "-c",
                &format!("sleep 31 & echo $! > {}; wait", pidfile.display()),
            ])
            .stdin(Stdio::null())
            .process_group(0)
            .spawn()
            .expect("wrapper");
        let until = Instant::now() + Duration::from_secs(5);
        let grandchild = loop {
            if let Some(pid) = fs::read_to_string(&pidfile)
                .ok()
                .and_then(|t| t.trim().parse::<i32>().ok())
            {
                break pid;
            }
            assert!(
                Instant::now() < until,
                "the wrapper never started its child"
            );
            thread::sleep(Duration::from_millis(5));
        };
        let wrapper_pid = i32::try_from(wrapper.id()).expect("pid");
        let rec = HoldRecord {
            v: HoldRecord::VERSION,
            holder: "h-1-wd".into(),
            name: "build".into(),
            weight: 1,
            min: None,
            slots: vec![],
            capacity: None,
            unit: String::new(),
            state: HoldState::Held,
            agent: "a".into(),
            track: None,
            purpose: String::new(),
            harness: None,
            process: ProcIdentity::of(wrapper_pid),
            requested_at: Utc::now(),
            granted_at: Some(Utc::now()),
            note: None,
            live_lock: false,
            expect_min: None,
        };
        assert!(rec.process.is_some());

        assert!(withdraw(dir.path(), &rec));
        let _ = wrapper.wait();

        let until = Instant::now() + Duration::from_secs(10);
        while crate::proc_stat::read_stat(grandchild).is_some_and(|s| !s.is_zombie()) {
            assert!(
                Instant::now() < until,
                "the wrapper's child outlived the withdrawn holding"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// A waiter for `memory` rewrites its record whenever MemAvailable moves;
    /// that must not count as its agent asking about it again.
    #[test]
    fn a_new_note_is_not_the_agent_asking_again() {
        let dir = tempfile::tempdir().expect("dir");
        let mgr = LockManager::with_dir(dir.path()).expect("manager");
        let res = Resources::load(dir.path()).expect("resources");
        let spec = HoldSpec::new(dir.path(), "memory", 26, "A", "a build");
        let at = Utc::now();
        let first = waiting_record(&res, &spec, at, "MemAvailable is 31.4 GB", false);
        rewrite_waiting(&mgr, &first).expect("first write");
        let path = first.path(&mgr.dir);
        let asked = SystemTime::now() - Duration::from_secs(90);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(asked))
            .expect("age the record");

        let moved = waiting_record(&res, &spec, at, "MemAvailable is 31.3 GB", false);
        rewrite_waiting(&mgr, &moved).expect("rewrite");
        assert!(
            fs::read_to_string(&path)
                .expect("record")
                .contains("31.3 GB"),
            "the new note is written"
        );
        let kept = fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("mtime");
        let drift = kept.duration_since(asked).unwrap_or_else(|e| e.duration());
        assert!(
            drift < Duration::from_secs(1),
            "the time it was last asked about moved by {drift:?}"
        );
    }
}
