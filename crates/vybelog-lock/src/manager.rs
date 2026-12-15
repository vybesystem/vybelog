//! The lock directory, the acquire policies, and the RAII guard.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use chrono::Utc;
use rustix::fs::{FlockOperation, Mode, OFlags};
use rustix::io::Errno;

use crate::error::LockError;
use crate::info::{Holder, LockInfo, OwnerRecord};
use crate::{LockName, proc_stat};

/// Environment variable that overrides the lock directory.
pub const LOCK_DIR_ENV: &str = "VYBELOG_LOCK_DIR";

/// Filename extension of the file the kernel lock lives on.
const LOCK_EXT: &str = "lock";
/// Filename extension of the advisory owner metadata.
const OWNER_EXT: &str = "owner";

/// First sleep between attempts under [`Acquire::Wait`].
const INITIAL_BACKOFF: Duration = Duration::from_millis(50);
/// Ceiling for the backoff: a waiter never sleeps longer than this between tries.
const MAX_BACKOFF: Duration = Duration::from_secs(1);

/// How long [`Acquire::Refuse`] pauses before believing an *unattributed* holder.
///
/// A lock held with no owner file is usually one of two things that resolve in
/// microseconds: another acquirer between its `flock` and its metadata write, or a
/// `probe`/`list` momentarily taking the lock to test it. Refusing on that evidence
/// would print the old `<unknown>` message for a lock that is about to be free — the
/// exact misleading report this crate exists to remove. A genuine unattributed holder
/// (an inherited descriptor) persists, so one short retry separates the two at no cost
/// on the real refusal path.
const UNATTRIBUTED_RETRY: Duration = Duration::from_millis(50);

/// What to do when the lock is already held.
///
/// Both policies are correct; which one is correct depends on the caller, which is
/// why this is a per-acquire argument and not a property of the lock. In the original
/// pair of scripts the batch runner refused (a second batch would have destroyed the
/// first one's runs) while the benchmark queued for up to 90 minutes (it only needed
/// the machine *eventually*). Same lock file, opposite policies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Acquire {
    /// Fail immediately with [`LockError::Busy`] if the lock is held.
    Refuse,
    /// Retry until the lock is taken or `timeout` elapses, then [`LockError::Timeout`].
    ///
    /// A zero timeout behaves like [`Acquire::Refuse`] except for the error variant:
    /// one attempt is always made before the clock is consulted.
    Wait {
        /// How long to keep trying.
        timeout: Duration,
    },
    /// Block until the lock is available, however long that takes.
    ///
    /// Use this only where there is a supervisor that can kill the process; a tier-0
    /// lock with no timeout and no operator is how a fleet wedges.
    Block,
}

impl Acquire {
    /// [`Acquire::Wait`] spelled in seconds, matching the `LOCK_WAIT_S` knob the
    /// benchmark script exposed.
    #[must_use]
    pub fn wait_secs(secs: u64) -> Self {
        Self::Wait {
            timeout: Duration::from_secs(secs),
        }
    }
}

/// A directory of named locks.
///
/// # Choosing the directory
///
/// The default is **per user**: `$XDG_STATE_HOME/vybelog/locks`, else
/// `~/.local/state/vybelog/locks`, created `0700` and verified to be a real directory
/// owned by the calling uid with no group or other access. It is under the user's state
/// directory rather than `/tmp` so that `resources.toml` survives a reboot.
/// A single world-writable `/tmp/vybelog-locks` was the obvious alternative and was
/// rejected for three reasons:
///
/// * whoever creates it first chooses its mode and owner, so any local user can make
///   the lock directory unusable — or usable but readable — for everyone else;
/// * lock files would have to be group- or world-writable for a second user to open
///   them at all, which turns "hold the sim lock forever" into something any local
///   account can do;
/// * `/proc/<pid>/stat` for another user's process is invisible under `hidepid=2`, so
///   cross-user holder liveness would silently degrade to "always looks dead" — worse
///   than no answer, because it looks like an answer.
///
/// Agents that must share locks across uids should be pointed at one directory
/// explicitly, through [`LockManager::with_dir`] or `VYBELOG_LOCK_DIR`, prepared by the
/// operator (a group-owned, `setgid`, `2770` directory with a `0007` umask works).
/// An explicitly supplied directory is the operator's to secure: this crate creates it
/// if missing and checks that it is a directory, but does not second-guess its mode,
/// and it creates lock files `0666` (masked by the umask) so a second user can open
/// them. The hardened defaults apply only to the directory this crate chose itself.
#[derive(Debug, Clone)]
pub struct LockManager {
    pub(crate) dir: PathBuf,
    /// Creation mode for lock and owner files. See the type-level docs.
    pub(crate) file_mode: u32,
}

impl LockManager {
    /// Open the default lock directory, honouring `VYBELOG_LOCK_DIR`.
    ///
    /// An unset *or empty* `VYBELOG_LOCK_DIR` means "use the default"; an empty value is
    /// what an unset shell variable expands to in the scripts that call this, and
    /// treating it as a path would put locks in the current working directory, where
    /// two agents in two checkouts would never see each other.
    ///
    /// # Errors
    ///
    /// If the directory cannot be created, is not a directory, or (for the default
    /// path) is not a `0700`-able directory owned by this user.
    pub fn new() -> io::Result<Self> {
        match Self::dir_from_env(std::env::var_os(LOCK_DIR_ENV).as_deref()) {
            Some(dir) => Self::with_dir(dir),
            None => Self::with_default_dir(),
        }
    }

    /// Open a specific lock directory, creating it if necessary.
    ///
    /// # Errors
    ///
    /// If the directory cannot be created or is not a directory.
    pub fn with_dir(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        // Race-safe by construction: `recursive(true)` treats an existing directory as
        // success, so two agents starting at the same instant both proceed.
        DirBuilder::new().recursive(true).create(&dir)?;
        let meta = fs::metadata(&dir)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("lock directory {} is not a directory", dir.display()),
            ));
        }
        Ok(Self {
            dir,
            // Permissive on purpose: an explicit directory is the one place where
            // cross-user locking is supported, and a `0600` lock file cannot be opened
            // by the second user at all. The umask still applies.
            file_mode: 0o666,
        })
    }

    /// The per-user default directory: `$XDG_STATE_HOME/vybelog/locks`, else
    /// `~/.local/state/vybelog/locks`.
    #[must_use]
    pub fn default_dir() -> PathBuf {
        Self::default_dir_from(
            std::env::var_os("XDG_STATE_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
    }

    /// [`Self::default_dir`] for the given `XDG_STATE_HOME` and `HOME`. An
    /// `XDG_STATE_HOME` that is not absolute is ignored, as the XDG specification
    /// says; with no home at all, a per-uid directory in `/tmp`.
    #[must_use]
    pub fn default_dir_from(xdg_state: Option<&OsStr>, home: Option<&OsStr>) -> PathBuf {
        let state = xdg_state
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                home.filter(|h| !h.is_empty())
                    .map(|h| PathBuf::from(h).join(".local/state"))
            });
        match state {
            Some(s) => s.join("vybelog").join("locks"),
            None => PathBuf::from(format!(
                "/tmp/vybelog-locks-{}",
                rustix::process::getuid().as_raw()
            )),
        }
    }

    /// The directory this manager uses.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Interpret the raw `VYBELOG_LOCK_DIR` value. Pure, so the policy is testable
    /// without mutating the environment of a multi-threaded test binary.
    fn dir_from_env(value: Option<&OsStr>) -> Option<PathBuf> {
        match value {
            Some(v) if !v.is_empty() => Some(PathBuf::from(v)),
            _ => None,
        }
    }

    fn with_default_dir() -> io::Result<Self> {
        let dir = Self::default_dir();
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;

        // `symlink_metadata`, not `metadata`: if another local user got to
        // `/tmp/vybelog-locks-1000` first and made it a symlink, `create` would have
        // succeeded through the link and every lock would be taken somewhere of their
        // choosing. A lock you can be redirected out of is worse than no lock.
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!(
                    "default lock directory {} exists but is not a real directory; \
                     refusing to use it (set {LOCK_DIR_ENV} to choose another)",
                    dir.display()
                ),
            ));
        }
        let uid = rustix::process::getuid().as_raw();
        if meta.uid() != uid {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "default lock directory {} is owned by uid {}, not {uid}; \
                     refusing to use it (set {LOCK_DIR_ENV} to choose another)",
                    dir.display(),
                    meta.uid()
                ),
            ));
        }
        // Self-heal a directory we own that has drifted open; `mode()` on the
        // DirBuilder only applies to directories it actually created.
        if meta.permissions().mode() & 0o077 != 0 {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }

        Ok(Self {
            dir,
            file_mode: 0o600,
        })
    }

    fn lock_path(&self, name: &LockName) -> PathBuf {
        self.dir.join(format!("{}.{LOCK_EXT}", name.file_stem()))
    }

    fn owner_path(&self, name: &LockName) -> PathBuf {
        self.dir.join(format!("{}.{OWNER_EXT}", name.file_stem()))
    }

    /// Take `name`, blocking or refusing according to `policy`.
    ///
    /// `desc` is free text that lands in the owner file and in the refusal another
    /// agent sees — "agent-alpha: aiding sweep, batch 7" is useful, "lock" is not.
    ///
    /// This is **not reentrant**. A second acquire of the same name from the same
    /// process contends with the first exactly as another process would, because
    /// `flock` is owned by the open file description and each acquire opens its own.
    /// That is the honest behaviour for a lock that guards a physical airframe: the
    /// second caller wants the device, and the first caller still has it.
    ///
    /// # Errors
    ///
    /// [`LockError::Busy`] or [`LockError::Timeout`] when somebody else holds the
    /// lock, [`LockError::Io`] if the lock directory is unusable.
    pub fn acquire(
        &self,
        name: &LockName,
        policy: Acquire,
        desc: &str,
    ) -> Result<LockGuard, LockError> {
        let started = Instant::now();
        let lock_path = self.lock_path(name);

        // O_CLOEXEC is the whole point of this line.
        //
        // The bash original had to write `9>&-` at every single spawn site to stop
        // children inheriting the lock descriptor, and the one place it was forgotten
        // let the lock outlive the harness: kill the batch, and the orphaned node
        // processes kept the lock held, so the next batch refused to start against an
        // owner file whose process no longer existed and reported `<unknown>`. Setting
        // it on the descriptor makes that unforgettable — every `exec` in every child,
        // now and in ten years, drops it automatically.
        //
        // O_RDONLY, not O_RDWR: `flock(2)` does not care about the access mode, and a
        // read-only open still works when the lock file was created by another user in
        // a shared directory.
        let fd = self.open_lock(&lock_path)?;

        match policy {
            Acquire::Refuse => self.acquire_refusing(name, &fd, &lock_path)?,
            Acquire::Wait { timeout } => {
                self.acquire_waiting(name, &fd, &lock_path, timeout, started)?;
            }
            Acquire::Block => {
                flock_blocking(&fd).map_err(|e| LockError::io("locking", &lock_path, e.into()))?;
            }
        }

        let waited = started.elapsed();

        // Everything below happens *after* the kernel lock is ours, so the owner file
        // can never be mistaken for the lock: only the holder ever writes it.
        let mut guard = LockGuard {
            owner_path: self.owner_path(name),
            lock_path,
            fd: Some(fd),
            info: LockInfo {
                name: name.clone(),
                held: true,
                holder: None,
            },
            waited,
        };
        // If this fails the `?` drops `guard`, which releases the lock: better to hand
        // back an error than to hold a lock nobody can attribute. An unattributable
        // holder is the state this crate was written to make impossible.
        let holder = self.write_owner(name, desc)?;
        guard.info.holder = Some(holder);

        tracing::info!(
            lock = %name,
            waited_ms = waited.as_millis(),
            desc,
            "lock acquired"
        );
        Ok(guard)
    }

    fn acquire_refusing(
        &self,
        name: &LockName,
        fd: &OwnedFd,
        lock_path: &Path,
    ) -> Result<(), LockError> {
        if flock_try(fd).map_err(|e| LockError::io("locking", lock_path, e.into()))? {
            return Ok(());
        }

        // See UNATTRIBUTED_RETRY: only the no-owner-file case is ambiguous.
        let mut record = self.read_owner(name)?;
        if record.is_none() {
            thread::sleep(UNATTRIBUTED_RETRY);
            if flock_try(fd).map_err(|e| LockError::io("locking", lock_path, e.into()))? {
                return Ok(());
            }
            record = self.read_owner(name)?;
        }

        // `held: true` is not a guess: our own failed non-blocking attempt is the
        // evidence. Nothing here re-tests the lock, so a refusal never perturbs it.
        let holder = LockInfo {
            name: name.clone(),
            held: true,
            holder: record.map(OwnerRecord::into_holder),
        };
        tracing::warn!(lock = %name, holder = %holder, "lock refused");
        Err(LockError::Busy {
            name: name.clone(),
            holder: Some(holder),
        })
    }

    /// Bounded retry with capped exponential backoff.
    ///
    /// `flock(2)` has no timeout, so the choice is between polling and parking a
    /// blocking `flock` on a helper thread with a channel timeout. Polling wins here:
    /// a thread blocked in `flock` cannot be cancelled, so when the timeout fires the
    /// caller walks away while the thread is still queued — and when it eventually
    /// *wins* it holds the lock with nobody left to release it, for as long as it
    /// takes someone to notice. That is a lock leak whose window is the length of the
    /// queue. Every attempt here either succeeds into the caller's hands or fails
    /// instantly, so there is no such window.
    ///
    /// The trade is handoff latency: a waiter can sit idle for up to `MAX_BACKOFF`
    /// (1s) after the holder releases. For batches that run for minutes to hours —
    /// the benchmark script's default wait was 5400s — one second of latency is free,
    /// while the CPU cost is one `flock` syscall per second per waiter, which is
    /// nothing. Starting at 50ms keeps short handoffs snappy.
    ///
    /// Note that polling is not a queue: waiters are not served in arrival order and a
    /// steady stream of new acquirers can starve one. Linux's blocking `flock` makes no
    /// fairness guarantee either, so this trades a weak property for a strong one.
    fn acquire_waiting(
        &self,
        name: &LockName,
        fd: &OwnedFd,
        lock_path: &Path,
        timeout: Duration,
        started: Instant,
    ) -> Result<(), LockError> {
        let deadline = started + timeout;
        let mut backoff = INITIAL_BACKOFF;
        let mut announced = false;

        loop {
            if flock_try(fd).map_err(|e| LockError::io("locking", lock_path, e.into()))? {
                return Ok(());
            }

            let now = Instant::now();
            if now >= deadline {
                let holder = self.holder_from_metadata(name, true)?;
                tracing::warn!(
                    lock = %name,
                    waited_ms = started.elapsed().as_millis(),
                    "lock wait timed out"
                );
                return Err(LockError::Timeout {
                    name: name.clone(),
                    waited: started.elapsed(),
                    holder: Some(holder),
                });
            }

            if !announced {
                announced = true;
                // The waiter in the original script logged once, up front, so a human
                // watching the terminal knew it was queued and not hung.
                tracing::info!(
                    lock = %name,
                    timeout_s = timeout.as_secs(),
                    "lock is held; waiting"
                );
            }

            // Never sleep past the deadline: the caller asked for a bound.
            thread::sleep(backoff.min(deadline.saturating_duration_since(now)));
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    }

    /// Look up a lock without taking it.
    ///
    /// Returns `None` when the lock is free and no metadata is lying around.
    ///
    /// Note the combination `Ok(None)` from here with `true` from [`LockManager::is_held`]:
    /// that is a lock held by a process which never wrote an owner file, which is what
    /// an inherited descriptor looks like from outside.
    ///
    /// This tests the lock by trying to take it non-blockingly and releasing it again
    /// immediately, because that is the only way to ask the kernel about a `flock`.
    /// The window is a few microseconds wide, and an acquirer that loses it retries
    /// (see `UNATTRIBUTED_RETRY`) rather than reporting a spurious refusal.
    ///
    /// # Errors
    ///
    /// [`LockError::Io`] if the lock directory cannot be read.
    pub fn probe(&self, name: &LockName) -> Result<Option<LockInfo>, LockError> {
        let held = self.is_held(name)?;
        let record = self.read_owner(name)?;
        if !held && record.is_none() {
            return Ok(None);
        }
        Ok(Some(LockInfo {
            name: name.clone(),
            held,
            holder: record.map(OwnerRecord::into_holder),
        }))
    }

    /// Whether the kernel lock is held right now. The authoritative question.
    ///
    /// # Errors
    ///
    /// [`LockError::Io`] if the lock file exists but cannot be opened.
    pub fn is_held(&self, name: &LockName) -> Result<bool, LockError> {
        let lock_path = self.lock_path(name);
        // No `O_CREAT`: a name nobody has ever locked has no file, and probing must
        // not litter the directory with empty lock files for every typo.
        let Some(fd) = self.open_lock_existing(&lock_path)? else {
            return Ok(false);
        };
        let acquired =
            flock_try(&fd).map_err(|e| LockError::io("probing", &lock_path, e.into()))?;
        if acquired {
            // Release explicitly and at once. Dropping `fd` would do it too, but the
            // ordering matters more than the line count: nothing between here and the
            // release may block.
            let _ = rustix::fs::flock(&fd, FlockOperation::Unlock);
        }
        Ok(!acquired)
    }

    /// Every lock in this directory that is held or has metadata left behind.
    ///
    /// This is the operator's view: the answer to "what is going on right now", and
    /// the one place a stale owner file is visible without being asked about by name.
    /// Free locks are omitted, because a lock file is never deleted once created (see
    /// the crate docs for why) and the directory therefore accumulates every name the
    /// fleet has ever used.
    ///
    /// # Errors
    ///
    /// [`LockError::Io`] if the directory cannot be read.
    pub fn list(&self) -> Result<Vec<LockInfo>, LockError> {
        let entries =
            fs::read_dir(&self.dir).map_err(|e| LockError::io("reading", &self.dir, e))?;

        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|e| LockError::io("reading", &self.dir, e))?;
            let path = entry.path();
            if path.extension().and_then(OsStr::to_str) != Some(LOCK_EXT) {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(OsStr::to_str) else {
                continue;
            };
            let Some(name) = LockName::from_file_stem(stem) else {
                continue;
            };
            if let Some(info) = self.probe(&name)? {
                out.push(info);
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Open the lock file. `Ok(None)` means "does not exist and we were not to create it".
    /// Open (and create) the lock file.
    ///
    /// Symlinks are deliberately followed here. Nothing is ever written to this file
    /// and nothing is ever truncated, so a symlink cannot be used to damage anything;
    /// meanwhile an operator who wants two names to mean one lock can say so with
    /// `ln -s`. The owner file, which *is* written, refuses to follow one.
    pub(crate) fn open_lock(&self, path: &Path) -> Result<OwnedFd, LockError> {
        rustix::fs::open(
            path,
            OFlags::RDONLY | OFlags::CREATE | OFlags::CLOEXEC,
            Mode::from_raw_mode(self.file_mode),
        )
        .map_err(|e| LockError::io("opening lock file", path, e.into()))
    }

    /// Open the lock file only if it already exists.
    fn open_lock_existing(&self, path: &Path) -> Result<Option<OwnedFd>, LockError> {
        match rustix::fs::open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()) {
            Ok(fd) => Ok(Some(fd)),
            Err(Errno::NOENT) => Ok(None),
            Err(e) => Err(LockError::io("opening lock file", path, e.into())),
        }
    }

    /// Build a [`LockInfo`] purely from metadata, given a known `held` state.
    fn holder_from_metadata(&self, name: &LockName, held: bool) -> Result<LockInfo, LockError> {
        Ok(LockInfo {
            name: name.clone(),
            held,
            holder: self.read_owner(name)?.map(OwnerRecord::into_holder),
        })
    }

    fn read_owner(&self, name: &LockName) -> Result<Option<OwnerRecord>, LockError> {
        let path = self.owner_path(name);
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(LockError::io("reading owner file", &path, e)),
        };
        match serde_json::from_str::<OwnerRecord>(&raw) {
            Ok(record) => Ok(Some(record)),
            // A corrupt owner file must not stop anybody acquiring: it is reporting,
            // not exclusion. Say so loudly and carry on with "unattributed".
            Err(e) => {
                tracing::warn!(path = %path.display(), error = %e, "unreadable owner file; ignoring");
                Ok(None)
            }
        }
    }

    /// Write the owner file. Called only while holding the lock.
    fn write_owner(&self, name: &LockName, desc: &str) -> Result<Holder, LockError> {
        let pid = rustix::process::getpid().as_raw_nonzero().get();
        let start_time = match proc_stat::read_stat(pid) {
            Some(stat) => stat.start_time,
            None => {
                // Degraded, not fatal: the kernel lock still excludes correctly, we
                // just lose the ability to tell a recycled pid from the real holder.
                tracing::warn!(
                    pid,
                    "cannot read /proc/<pid>/stat; holder liveness will fall back to pid existence"
                );
                0
            }
        };
        let record = OwnerRecord {
            v: OwnerRecord::VERSION,
            name: name.as_str().to_owned(),
            pid,
            start_time,
            boot_id: proc_stat::boot_id(),
            pidns: proc_stat::pid_namespace(),
            acquired_at: Utc::now(),
            desc: desc.to_owned(),
        };

        let final_path = self.owner_path(name);
        // Written to a scratch name and renamed into place: readers are not holding
        // the lock (they are the ones being refused), so they must never be able to
        // see half a JSON document. `rename(2)` within a directory is atomic.
        let tmp_path = self
            .dir
            .join(format!("{}.{OWNER_EXT}.tmp.{pid}", name.file_stem()));
        let json = serde_json::to_vec_pretty(&record)
            .map_err(|e| LockError::io("serialising owner file", &final_path, e.into()))?;

        // O_NOFOLLOW because this open truncates: in a shared lock directory a
        // co-tenant could otherwise plant a symlink under the scratch name and have
        // this process empty a file of their choosing. The default per-user directory
        // makes that impossible anyway; the flag makes it impossible everywhere.
        let fd = rustix::fs::open(
            &tmp_path,
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::CLOEXEC | OFlags::NOFOLLOW,
            Mode::from_raw_mode(self.file_mode),
        )
        .map_err(|e| LockError::io("creating owner file", &tmp_path, e.into()))?;

        let write = (|| -> io::Result<()> {
            let mut file = File::from(fd);
            file.write_all(&json)?;
            file.write_all(b"\n")
        })();
        if let Err(e) = write {
            let _ = fs::remove_file(&tmp_path);
            return Err(LockError::io("writing owner file", &tmp_path, e));
        }
        // No fsync: this file describes a lock that dies with the process anyway, so
        // surviving a power cut buys nothing and costs a barrier on every acquire.
        if let Err(e) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(LockError::io("installing owner file", &final_path, e));
        }

        Ok(Holder {
            pid,
            start_time,
            acquired_at: record.acquired_at,
            desc: record.desc,
            live: true,
            unknown: false,
        })
    }
}

/// A held lock. Releases on drop.
///
/// # What survives a `SIGKILL`
///
/// The kernel releases the `flock` when the last descriptor referring to it closes,
/// which includes every descriptor of a process that was killed — so *exclusion is
/// never leaked* by a hard kill, with no cleanup code involved. What a `SIGKILL` does
/// leave behind is the owner file, because nothing ran to delete it. That is precisely
/// why holder liveness is checked against `/proc` rather than against the existence of
/// the file: the leftover metadata reports as [`crate::LockState::StaleMetadata`], the
/// next acquirer takes the lock and overwrites it, and nobody goes looking for a pid
/// that exited hours ago.
///
/// The same applies to `panic = "abort"`: `Drop` does not run, the kernel still
/// releases the lock. With the default unwinding panics, `Drop` runs normally.
#[derive(Debug)]
#[must_use = "the lock is released as soon as the guard is dropped; bind it to a name"]
pub struct LockGuard {
    lock_path: PathBuf,
    owner_path: PathBuf,
    /// `None` once released. Closing this descriptor is what frees the kernel lock.
    fd: Option<OwnedFd>,
    info: LockInfo,
    waited: Duration,
}

impl LockGuard {
    /// The lock being held.
    #[must_use]
    pub fn name(&self) -> &LockName {
        &self.info.name
    }

    /// The holder record written for this lock.
    #[must_use]
    pub fn info(&self) -> &LockInfo {
        &self.info
    }

    /// How long [`LockManager::acquire`] spent waiting before this lock was taken.
    ///
    /// Worth logging: a wait that keeps growing is a fleet that has outgrown its
    /// hardware, and it is invisible unless somebody records it.
    #[must_use]
    pub fn waited_for(&self) -> Duration {
        self.waited
    }

    /// Release the lock, reporting failures that [`Drop`] can only log.
    ///
    /// # Errors
    ///
    /// [`LockError::Io`] if the owner file could not be removed or the lock could not
    /// be unlocked. The lock is released regardless: the descriptor is closed either
    /// way, and closing it is what the kernel acts on.
    pub fn release(mut self) -> Result<(), LockError> {
        self.release_inner()
    }

    fn release_inner(&mut self) -> Result<(), LockError> {
        let Some(fd) = self.fd.take() else {
            return Ok(());
        };

        // Order matters, and it is the opposite of the obvious one.
        //
        // The owner file goes first. Release the kernel lock first and the next
        // acquirer — which may be waiting on it this instant — takes the lock and
        // writes *its* owner file, and then this unlink deletes THEIRS. The next
        // operator to ask who holds the sim gets `<unknown>` for a lock that is
        // perfectly well held, which is the report that started all of this.
        let unlink = match fs::remove_file(&self.owner_path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(LockError::io("removing owner file", &self.owner_path, e)),
        };

        let unlock = rustix::fs::flock(&fd, FlockOperation::Unlock)
            .map_err(|e| LockError::io("unlocking", &self.lock_path, e.into()));
        // Closing the descriptor releases the lock even if the explicit unlock failed.
        drop(fd);

        tracing::debug!(lock = %self.info.name, "lock released");
        unlink.and(unlock)
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Err(e) = self.release_inner() {
            // Never panic in `Drop`: this runs during unwinding too, and a panic here
            // would abort the process and bury the original failure.
            tracing::warn!(lock = %self.info.name, error = %e, "releasing lock failed");
        }
    }
}

/// Non-blocking `flock`. `Ok(true)` means the lock is now ours.
pub(crate) fn flock_try(fd: &OwnedFd) -> Result<bool, Errno> {
    loop {
        match rustix::fs::flock(fd, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(true),
            // EWOULDBLOCK and EAGAIN are the same number on Linux; compare rather than
            // pattern-match so the duplicate does not become an unreachable arm.
            Err(e) if e == Errno::WOULDBLOCK || e == Errno::AGAIN => return Ok(false),
            // A signal arriving mid-syscall is not contention. Left unhandled, any
            // process with a `SIGCHLD` handler would see random spurious refusals.
            Err(e) if e == Errno::INTR => continue,
            Err(e) => return Err(e),
        }
    }
}

/// Blocking `flock`, retried across signal interruptions.
fn flock_blocking(fd: &OwnedFd) -> Result<(), Errno> {
    loop {
        match rustix::fs::flock(fd, FlockOperation::LockExclusive) {
            Ok(()) => return Ok(()),
            Err(e) if e == Errno::INTR => continue,
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_env_var_means_default() {
        assert_eq!(LockManager::dir_from_env(None), None);
        assert_eq!(LockManager::dir_from_env(Some(OsStr::new(""))), None);
        assert_eq!(
            LockManager::dir_from_env(Some(OsStr::new("/run/locks"))),
            Some(PathBuf::from("/run/locks"))
        );
    }

    #[test]
    fn default_dir_is_per_user() {
        // Under the user's own home, or, with none, the per-uid directory in /tmp.
        let dir = LockManager::default_dir_from(None, Some(OsStr::new("/home/u")));
        assert_eq!(dir, PathBuf::from("/home/u/.local/state/vybelog/locks"));
        let dir = LockManager::default_dir_from(None, None);
        assert!(
            dir.to_string_lossy()
                .ends_with(&rustix::process::getuid().as_raw().to_string())
        );
    }
}
