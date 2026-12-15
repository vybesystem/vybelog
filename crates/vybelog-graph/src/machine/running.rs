//! The running-processes half of [`super::Machine`], and the
//! recording behind `hold(action="register")` (docs/06 §6).

use vybelog_running::{Entry, Liveness, NewEntry, Owner as EntryOwner, ProcIdentity, procs};

use super::{MachineLine, Owner, Tier0};

/// The most text one read of the registry returns: 1,500 tokens.
pub const MAX_BYTES: usize = 6_000;

/// Where a recorded process stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Running, and its owner is still there.
    Live,
    /// Running, but its owning agent has ended or its track is closed.
    Orphaned,
    /// The process is gone (or its pid now belongs to another process).
    Dead,
    /// It cannot be told from here: the entry was recorded in another pid
    /// namespace, or its file could not be read. Nothing is stamped dead,
    /// pruned or reported for stopping on this.
    Unknown,
}

impl State {
    fn word(self) -> &'static str {
        match self {
            State::Live => "live",
            State::Orphaned => "ORPHANED",
            State::Dead => "dead",
            State::Unknown => "unknown",
        }
    }
}

/// An entry's state. An owner agent that has ended orphans it; an owner track
/// that is closed orphans it; a process nobody owns is never orphaned.
pub fn classify(e: &Entry, track_open: &dyn Fn(&str) -> bool) -> State {
    if e.unreadable {
        return State::Unknown;
    }
    match e.liveness() {
        Liveness::Dead => return State::Dead,
        Liveness::Unknown => return State::Unknown,
        Liveness::Live => {}
    }
    let agent_gone = e.owner.agent.is_some() && e.owner_ended();
    let track_closed = e.owner.track.as_deref().is_some_and(|t| !track_open(t));
    if agent_gone || track_closed {
        State::Orphaned
    } else {
        State::Live
    }
}

fn clip(text: &str, max: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// One entry as a line of at most [`MachineLine::MAX_TEXT`] characters:
/// the id, the state, the pid, the purpose, who stops it and the command,
/// what it holds. The purpose gives way first, so the stop command survives.
pub fn render(e: &Entry, state: State) -> MachineLine {
    if state == State::Unknown {
        let why = if e.unreadable {
            "its record cannot be read (a torn write?)".to_owned()
        } else {
            "recorded in another pid namespace; not judged from here".to_owned()
        };
        let pid = e.pid.map(|p| format!(" pid {p}")).unwrap_or_default();
        let text = clip(
            &format!(
                "{} unknown{pid}: {why} | {}",
                e.id,
                if e.unreadable {
                    format!("vybelog running forget {}", e.id)
                } else {
                    format!("{}: {}", clip(&e.purpose, 50), clip(&e.stop, 70))
                }
            ),
            MachineLine::MAX_TEXT,
        );
        return MachineLine {
            id: e.id.clone(),
            text,
            attention: true,
        };
    }
    let who = match (state, &e.owner) {
        (State::Dead | State::Unknown, _) => String::new(),
        (State::Orphaned, _) => "coordinator stops".to_string(),
        (State::Live, EntryOwner { agent: Some(a), .. }) => {
            format!("{} stops", clip(a, 40))
        }
        (State::Live, EntryOwner { track: Some(t), .. }) => {
            format!("track {}'s next agent stops", clip(t, 40))
        }
        (State::Live, _) => "unowned; stop".to_string(),
    };
    let pid = e.pid.map(|p| format!(" pid {p}")).unwrap_or_default();
    let head = format!("{} {}{pid}: ", e.id, state.word());
    let holds = if e.holds.is_empty() {
        String::new()
    } else {
        format!(" | holds {}", clip(&e.holds.join(","), 40))
    };
    let tail = if state == State::Dead {
        format!(" | gone; vybelog running forget {}", e.id)
    } else {
        format!(" | {who}: {}{holds}", clip(&e.stop, 70))
    };
    let room = MachineLine::MAX_TEXT
        .saturating_sub(head.chars().count() + tail.chars().count())
        .max(8);
    let text = clip(
        &format!("{head}{}{tail}", clip(&e.purpose, room)),
        MachineLine::MAX_TEXT,
    );
    MachineLine {
        id: e.id.clone(),
        text,
        attention: state != State::Live,
    }
}

/// Whether `e` belongs in a read for `owner`: no filter shows everything.
fn wanted(e: &Entry, owner: &Owner<'_>) -> bool {
    if owner.track.is_none() && owner.agent.is_none() {
        return true;
    }
    owner.track.is_some() && e.owner.track.as_deref() == owner.track
        || owner.agent.is_some_and(|a| e.owned_by_agent(a))
}

/// The processes `owner` recorded (everything recorded if `owner` names
/// nothing), orphaned and dead first, within [`MAX_BYTES`]; what does not fit
/// is named by id in a last line. Dead entries are stamped and, after six
/// hours, pruned as a side effect.
pub fn lines(
    machine: &Tier0,
    owner: &Owner<'_>,
    track_open: &dyn Fn(&str) -> bool,
) -> Vec<MachineLine> {
    lines_with(machine, owner, track_open, true)
}

/// [`lines`], optionally leaving out the dead (the CLI's default).
pub fn lines_with(
    machine: &Tier0,
    owner: &Owner<'_>,
    track_open: &dyn Fn(&str) -> bool,
    include_dead: bool,
) -> Vec<MachineLine> {
    machine.running.sweep(vybelog_running::now_secs());
    let mut rows: Vec<MachineLine> = machine
        .running
        .list()
        .iter()
        .filter(|e| wanted(e, owner))
        .map(|e| (e, classify(e, track_open)))
        .filter(|(_, s)| include_dead || *s != State::Dead)
        .map(|(e, s)| render(e, s))
        .collect();
    rows.sort_by_key(|l| !l.attention); // stable: oldest first within a group
    let mut used = 0;
    let mut kept = 0;
    for l in &rows {
        if used + l.text.len() > MAX_BYTES {
            break;
        }
        used += l.text.len();
        kept += 1;
    }
    if kept < rows.len() {
        let withheld: Vec<String> = rows.drain(kept..).map(|l| l.id).collect();
        let ids = clip(&withheld.join(" "), MachineLine::MAX_TEXT - 40);
        rows.push(MachineLine {
            id: withheld[0].clone(),
            text: format!("{} more withheld: {ids}", withheld.len()),
            attention: false,
        });
    }
    rows
}

/// What an agent offers `hold(action="register")`. The server must be able to
/// confirm it on the host, because an agent in the Bash sandbox sees its own
/// pid namespace.
#[derive(Debug, Clone, Default)]
pub struct RegisterRequest {
    /// A port the process listens on.
    pub port: Option<u16>,
    /// A pid, as the caller sees it.
    pub pid: Option<i32>,
    /// Part of the process's command line, to confirm a pid.
    pub command: Option<String>,
    /// Its working directory, to confirm a pid.
    pub cwd: Option<String>,
    /// What it is for.
    pub purpose: Option<String>,
    /// The track it belongs to, already resolved.
    pub track: Option<String>,
    /// The agent that left it.
    pub agent: String,
    /// The caller's harness process, where the server found it. The process
    /// registered must descend from it, and the entry is stored with it, so that
    /// the process is shown orphaned once the harness ends.
    pub harness: Option<ProcIdentity>,
    /// The directories of the caller's project. Where the harness is not known,
    /// the process, or one of its ancestors, must run in one of them.
    pub project_dirs: Vec<std::path::PathBuf>,
}

/// The shortest `command` that can confirm a pid: a pid from the caller's
/// namespace means nothing on the host unless the command line says so.
pub const MIN_COMMAND: usize = 4;

fn refusal(why: &str) -> String {
    format!(
        "not recorded: {why}. A process in the Bash sandbox has its own pid numbers; \
         give a `port` it listens on, or run `vybelog running add --pid N --purpose P \
         --stop CMD` from an unsandboxed shell"
    )
}

/// Ancestors to walk from a process before giving up.
const MAX_DEPTH: usize = 64;

/// `pid` and its parents, up to (not including) init.
fn ancestry(pid: i32) -> Vec<i32> {
    let mut chain = vec![pid];
    let mut at = pid;
    while chain.len() < MAX_DEPTH {
        match procs::ppid(at) {
            Some(parent) if parent > 1 && !chain.contains(&parent) => {
                chain.push(parent);
                at = parent;
            }
            _ => break,
        }
    }
    chain
}

/// Whether `pid` is the caller's: it descends from the caller's harness
/// process, or, where the harness is not known, it or an ancestor runs in the
/// caller's project directory. `Err` says which it failed.
///
/// A port or a pid and a command line says what a process is, not whose it is:
/// another project's dev server on the same machine, run by the same user, has
/// a port and a command line too.
fn is_callers(pid: i32, req: &RegisterRequest) -> Result<(), String> {
    let chain = ancestry(pid);
    if let Some(harness) = &req.harness {
        let descends = chain.iter().any(|a| {
            *a == harness.pid
                && vybelog_lock::proc_stat::read_stat(*a)
                    .is_some_and(|s| s.start_time == harness.start_time)
        });
        return if descends {
            Ok(())
        } else {
            Err(format!(
                "host process {pid} does not descend from your harness process {} (it may \
                 belong to another session or project, or have been started detached)",
                harness.pid
            ))
        };
    }
    if req.project_dirs.is_empty() {
        return Err(
            "your harness process was not found and your project's directory is not known, \
             so the process cannot be tied to you"
                .to_owned(),
        );
    }
    let in_project = chain
        .iter()
        .any(|a| procs::cwd(*a).is_some_and(|c| req.project_dirs.iter().any(|d| c.starts_with(d))));
    if in_project {
        Ok(())
    } else {
        Err(format!(
            "your harness process was not found, and host process {pid} (with its parents) \
             does not run in your project's directory"
        ))
    }
}

/// Find the host process a request names, and say how it was confirmed.
///
/// The rule: **a port is the proof of what a process is.** A process that
/// listens on `port` on the host is found through `/proc/net/tcp` and the
/// socket inodes under `/proc/<pid>/fd`; that is the same process whatever pid
/// namespace the caller sees. If several share the socket, the oldest that is
/// the caller's is taken. A bare pid is accepted only when `command` (at least
/// [`MIN_COMMAND`] characters) is contained in the host process's command line,
/// `cwd` too when given, and the process belongs to this uid. If both are given,
/// the port decides and the pid is ignored.
///
/// What is proved is then checked to be the caller's ([`is_callers`]): it
/// descends from the caller's harness, or, with no harness known, runs in the
/// caller's project. Anything else is refused.
fn confirm(req: &RegisterRequest) -> Result<(i32, String), String> {
    if let Some(port) = req.port {
        let found = procs::listeners(port);
        if found.is_empty() {
            return Err(refusal(&format!(
                "nothing of this user listens on TCP port {port} on the host"
            )));
        }
        let mut why = String::new();
        for &pid in &found {
            match is_callers(pid, req) {
                Ok(()) => return Ok((pid, format!("listens on port {port}"))),
                Err(e) => why = e,
            }
        }
        return Err(refusal(&format!(
            "port {port} is listened on, but not by a process of yours: {why}"
        )));
    }
    let Some(claimed) = req.pid else {
        return Err(refusal("neither `port` nor `pid` was given"));
    };
    let command = req.command.as_deref().map(str::trim).unwrap_or_default();
    if command.chars().count() < MIN_COMMAND {
        return Err(refusal(&format!(
            "pid {claimed} cannot be checked without a `command` of at least \
             {MIN_COMMAND} characters from its command line"
        )));
    }
    let Some(actual) = procs::cmdline(claimed) else {
        return Err(refusal(&format!("host has no process {claimed}")));
    };
    if procs::uid(claimed) != Some(procs::my_uid()) {
        return Err(refusal(&format!(
            "host process {claimed} belongs to another user"
        )));
    }
    if !actual.contains(command) {
        return Err(refusal(&format!(
            "host process {claimed} is `{}`, which does not contain `{command}`",
            clip(&actual, 60)
        )));
    }
    if let Some(cwd) = req.cwd.as_deref().filter(|c| !c.is_empty()) {
        let there = procs::cwd(claimed);
        if there.as_deref() != Some(std::path::Path::new(cwd)) {
            return Err(refusal(&format!(
                "host process {claimed} runs in a different directory than {cwd}"
            )));
        }
    }
    is_callers(claimed, req).map_err(|e| refusal(&e))?;
    Ok((claimed, "command line matches".to_string()))
}

/// Record a process. The caller offers a port or a command-confirmed pid;
/// what the server cannot confirm on the host is refused with a line naming
/// `vybelog running add`. The recorded stop command is `kill <host pid>`.
pub fn register(machine: &Tier0, req: &RegisterRequest) -> Result<String, String> {
    let (pid, how) = confirm(req)?;
    let Some(identity) = ProcIdentity::of(pid) else {
        return Err(refusal(&format!(
            "process {pid} ended while it was checked"
        )));
    };
    let cmdline = procs::cmdline(pid).unwrap_or_default();
    let purpose = req
        .purpose
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map_or_else(|| clip(&cmdline, 60), str::to_owned);
    let holds: Vec<String> = req.port.iter().map(u16::to_string).collect();
    let entry = machine
        .running
        .add(NewEntry {
            identity: Some(identity),
            cmdline,
            purpose,
            stop: format!("kill {pid}"),
            holds,
            owner: EntryOwner {
                agent: Some(req.agent.clone()).filter(|a| !a.is_empty()),
                track: req.track.clone(),
            },
            harness: req.harness.clone(),
        })
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "recorded {} as host pid {pid} ({how}); stop: {}; forget it with \
         `vybelog running forget {}` once stopped",
        entry.id, entry.stop, entry.id
    ))
}

#[cfg(test)]
mod tests {
    use std::process::{Child, Command};

    use vybelog_lock::LockManager;
    use vybelog_running::Registry;

    use super::*;

    struct Sleeper(Child);
    impl Sleeper {
        /// `spawn` can return before the new program's arguments are mapped,
        /// and until they are `/proc/<pid>/cmdline` reads empty; under a
        /// loaded parallel run a test that checked at once saw "host has no
        /// process". Wait until the command line shows.
        fn new() -> Self {
            // Wrapped first, so a failed wait still kills it on drop.
            let s = Self(Command::new("sleep").arg("301").spawn().expect("sleep"));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while !procs::cmdline(s.pid()).is_some_and(|c| c.contains("sleep 301")) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "sleep never showed its command line"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            s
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

    fn machine(dir: &std::path::Path) -> Tier0 {
        Tier0::with_dirs(
            LockManager::with_dir(dir.join("locks")).expect("locks"),
            Registry::with_dir(dir.join("running")),
        )
    }

    fn entry(m: &Tier0, s: &Sleeper, agent: Option<&str>, track: Option<&str>) -> Entry {
        m.running
            .add(NewEntry {
                identity: ProcIdentity::of(s.pid()),
                cmdline: "sleep 301".into(),
                purpose: "object-store node for the S3 tests".into(),
                stop: format!("kill {}", s.pid()),
                holds: vec!["3900".into(), "/tmp/g".into()],
                owner: EntryOwner {
                    agent: agent.map(Into::into),
                    track: track.map(Into::into),
                },
                harness: None,
            })
            .expect("add")
    }

    #[test]
    fn an_owner_agent_that_ended_shows_its_process_orphaned_with_the_stop_command() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        // The harness is a second sleep process.
        let mut harness = Sleeper::new();
        let worker = Sleeper::new();
        let mut new = NewEntry {
            identity: ProcIdentity::of(worker.pid()),
            cmdline: "sleep 301".into(),
            purpose: "object-store node for the S3 tests".into(),
            stop: format!("kill {}", worker.pid()),
            holds: vec!["3900".into()],
            owner: EntryOwner {
                agent: Some("schema-sc5c1-erasure-keys@a96".into()),
                track: None,
            },
            harness: ProcIdentity::of(harness.pid()),
        };
        new.purpose = "object-store node for the S3 tests".into();
        let e = m.running.add(new).expect("add");
        let open = |_: &str| true;
        let any = Owner::default();

        let live = lines(&m, &any, &open);
        assert!(live[0].text.contains(" live "), "{}", live[0].text);
        assert!(!live[0].attention);

        harness.stop();
        let after = lines(&m, &any, &open);
        assert_eq!(after.len(), 1);
        assert!(after[0].attention);
        assert!(after[0].text.contains("ORPHANED"), "{}", after[0].text);
        assert!(after[0].text.contains("coordinator stops"));
        assert!(
            after[0].text.contains(&format!("kill {}", worker.pid())),
            "{}",
            after[0].text
        );
        assert!(m.running.get(&e.id).is_some());
    }

    #[test]
    fn subagent_stop_orphans_the_agents_processes_without_a_harness() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let s = Sleeper::new();
        entry(&m, &s, Some("builder@c07"), None);
        m.running.mark_agent_ended("builder@c07");
        let l = lines(&m, &Owner::default(), &|_| true);
        assert!(l[0].text.contains("ORPHANED"), "{}", l[0].text);
    }

    #[test]
    fn a_track_owned_process_is_live_until_the_track_closes() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let s = Sleeper::new();
        entry(&m, &s, None, Some("schema/sc5c1"));
        let owner = Owner {
            track: Some("schema/sc5c1"),
            agent: None,
        };
        let open = lines(&m, &owner, &|_| true);
        assert!(open[0].text.contains(" live "), "{}", open[0].text);
        assert!(open[0].text.contains("next agent"));
        let closed = lines(&m, &owner, &|_| false);
        assert!(closed[0].text.contains("ORPHANED"), "{}", closed[0].text);
        // Another track's read does not show it.
        let other = Owner {
            track: Some("other"),
            agent: None,
        };
        assert!(lines(&m, &other, &|_| true).is_empty());
    }

    #[test]
    fn a_dead_process_reads_dead_and_dead_and_orphaned_come_first() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let a = Sleeper::new();
        let mut b = Sleeper::new();
        let c = Sleeper::new();
        entry(&m, &a, None, None);
        let dead = entry(&m, &b, None, None);
        entry(&m, &c, Some("gone@1"), None);
        m.running.mark_agent_ended("gone@1");
        b.stop();
        let l = lines(&m, &Owner::default(), &|_| true);
        assert_eq!(l.len(), 3);
        assert!(l[0].attention && l[1].attention && !l[2].attention);
        let d = l.iter().find(|x| x.id == dead.id).expect("dead line");
        assert!(d.text.contains(" dead "));
        assert!(d.text.contains("vybelog running forget"));
    }

    #[test]
    fn lines_are_short_and_the_read_is_bounded_with_ids_withheld() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let s = Sleeper::new();
        let long = "x".repeat(900);
        for i in 0..60 {
            m.running
                .add(NewEntry {
                    identity: None,
                    cmdline: long.clone(),
                    purpose: format!("{i} {long}"),
                    stop: format!("rmdir /tmp/{long}"),
                    holds: vec![long.clone()],
                    owner: EntryOwner::default(),
                    harness: None,
                })
                .expect("add");
        }
        drop(s);
        let l = lines(&m, &Owner::default(), &|_| true);
        assert!(
            l.iter()
                .all(|x| x.text.chars().count() <= MachineLine::MAX_TEXT)
        );
        let total: usize = l.iter().map(|x| x.text.len()).sum();
        assert!(total <= MAX_BYTES + MachineLine::MAX_TEXT * 3, "{total}");
        let last = l.last().expect("last");
        assert!(last.text.contains("more withheld: prc-"), "{}", last.text);
    }

    #[test]
    fn register_confirms_a_port_and_refuses_what_it_cannot_confirm() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let me = i32::try_from(std::process::id()).expect("pid");

        let said = register(
            &m,
            &RegisterRequest {
                port: Some(port),
                // A pid from another namespace: ignored, the port decides.
                pid: Some(me),
                purpose: Some("test listener".into()),
                agent: "tester@1".into(),
                harness: ProcIdentity::of(me),
                ..Default::default()
            },
        )
        .expect("port confirms");
        assert!(said.contains(&format!("kill {me}")), "{said}");
        let rows = m.running.list();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].pid, Some(me));
        assert_eq!(rows[0].holds, vec![port.to_string()]);
        assert_eq!(rows[0].owner.agent.as_deref(), Some("tester@1"));

        // A bare pid: refused, and the line names the way out.
        let no = register(
            &m,
            &RegisterRequest {
                pid: Some(me),
                agent: "tester@1".into(),
                harness: ProcIdentity::of(me),
                ..Default::default()
            },
        )
        .expect_err("a bare pid is not proof");
        assert!(no.contains("vybelog running add"), "{no}");
        // A pid with a command that does not match the host's process.
        let no = register(
            &m,
            &RegisterRequest {
                pid: Some(me),
                command: Some("definitely-not-this-binary".into()),
                agent: "tester@1".into(),
                harness: ProcIdentity::of(me),
                ..Default::default()
            },
        )
        .expect_err("mismatch");
        assert!(no.contains("vybelog running add"), "{no}");
        // A port nobody listens on.
        drop(listener);
        let no = register(
            &m,
            &RegisterRequest {
                port: Some(port),
                agent: "tester@1".into(),
                harness: ProcIdentity::of(me),
                ..Default::default()
            },
        )
        .expect_err("nobody listens");
        assert!(no.contains("vybelog running add"), "{no}");
        assert_eq!(m.running.list().len(), 1, "refusals record nothing");
    }

    #[test]
    fn register_confirms_a_pid_by_command_line_and_directory() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let s = Sleeper::new();
        let cwd = std::env::current_dir().expect("cwd");
        let me = ProcIdentity::of(i32::try_from(std::process::id()).expect("pid"));
        let wrong_dir = register(
            &m,
            &RegisterRequest {
                pid: Some(s.pid()),
                command: Some("sleep 301".into()),
                cwd: Some("/nonexistent-dir".into()),
                agent: "t@1".into(),
                harness: me.clone(),
                ..Default::default()
            },
        )
        .expect_err("wrong directory");
        assert!(wrong_dir.contains("vybelog running add"));
        let ok = register(
            &m,
            &RegisterRequest {
                pid: Some(s.pid()),
                command: Some("sleep 301".into()),
                cwd: Some(cwd.to_string_lossy().into_owned()),
                agent: "t@1".into(),
                track: Some("schema".into()),
                harness: me,
                ..Default::default()
            },
        )
        .expect("command and directory confirm");
        assert!(ok.contains(&format!("kill {}", s.pid())), "{ok}");
        assert_eq!(m.running.list()[0].owner.track.as_deref(), Some("schema"));
    }

    fn me() -> ProcIdentity {
        ProcIdentity::of(i32::try_from(std::process::id()).expect("pid")).expect("self")
    }

    /// A harness stand-in `sh` that starts a `sleep` and waits for it, so that the
    /// sleep descends from it; and the sleep's pid.
    struct Tree {
        sh: Child,
        worker: i32,
    }
    impl Tree {
        fn new() -> Self {
            let sh = Command::new("sh")
                .args(["-c", "sleep 305 & wait"])
                .spawn()
                .expect("sh");
            let me = i32::try_from(sh.id()).expect("pid");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let worker = loop {
                let found = std::fs::read_dir("/proc")
                    .expect("proc")
                    .flatten()
                    .find_map(|e| {
                        let pid = e.file_name().to_str()?.parse::<i32>().ok()?;
                        (procs::ppid(pid) == Some(me)
                            && procs::cmdline(pid).is_some_and(|c| c.contains("sleep 305")))
                        .then_some(pid)
                    });
                if let Some(pid) = found {
                    break pid;
                }
                assert!(std::time::Instant::now() < deadline, "no worker under sh");
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            Self { sh, worker }
        }
        fn harness(&self) -> ProcIdentity {
            ProcIdentity::of(i32::try_from(self.sh.id()).expect("pid")).expect("sh")
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = self.sh.kill();
            let _ = self.sh.wait();
            let _ = std::process::Command::new("kill")
                .arg(self.worker.to_string())
                .status();
        }
    }

    fn ask(
        pid: i32,
        harness: Option<ProcIdentity>,
        dirs: Vec<std::path::PathBuf>,
    ) -> RegisterRequest {
        RegisterRequest {
            pid: Some(pid),
            command: Some("sleep 30".into()),
            purpose: Some("a dev server".into()),
            agent: "worker@w1".into(),
            harness,
            project_dirs: dirs,
            ..Default::default()
        }
    }

    /// A pid confirmed by its command line is also required to be the caller's:
    /// another session's `sleep 30...` has the right command line and the right
    /// uid. It is stored with the caller's harness, so it shows orphaned when the
    /// harness ends.
    #[test]
    fn register_requires_the_process_to_descend_from_the_callers_harness() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let t = Tree::new();
        let elsewhere = Sleeper::new(); // a child of the test, not of `sh`

        let no = register(&m, &ask(elsewhere.pid(), Some(t.harness()), vec![]))
            .expect_err("not under the harness");
        assert!(no.contains("does not descend"), "{no}");
        assert!(no.contains("vybelog running add"), "{no}");
        assert!(m.running.list().is_empty());

        let said = register(&m, &ask(t.worker, Some(t.harness()), vec![])).expect("under it");
        assert!(said.contains(&format!("kill {}", t.worker)), "{said}");
        let entry = &m.running.list()[0];
        assert_eq!(entry.harness.as_ref().map(|h| h.pid), Some(t.harness().pid));

        let open = |_: &str| true;
        let live = lines(&m, &Owner::default(), &open);
        assert!(live[0].text.contains(" live "), "{}", live[0].text);
        // The harness ends; the process lives on: a main session's leftover is orphaned.
        let mut t = t;
        let _ = t.sh.kill();
        let _ = t.sh.wait();
        let after = lines(&m, &Owner::default(), &open);
        assert!(after[0].text.contains("ORPHANED"), "{}", after[0].text);
        assert!(after[0].text.contains("coordinator stops"));
    }

    /// The port path takes only listeners that are the caller's: a dev server of
    /// another project, same uid, same machine, is not.
    #[test]
    fn register_by_port_takes_only_a_listener_of_the_callers() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let other_session = Tree::new();
        let req = |harness: ProcIdentity| RegisterRequest {
            port: Some(port),
            agent: "worker@w1".into(),
            harness: Some(harness),
            ..Default::default()
        };

        // This process listens; the caller's harness is another process tree.
        let no = register(&m, &req(other_session.harness())).expect_err("not theirs");
        assert!(no.contains("not by a process of yours"), "{no}");
        assert!(no.contains("vybelog running add"), "{no}");
        assert!(m.running.list().is_empty());
        // Its own harness is this process's ancestor-or-self: accepted.
        register(&m, &req(me())).expect("the caller's own listener");
        assert_eq!(m.running.list().len(), 1);
    }

    /// With no harness known, the process (or an ancestor) must run in the
    /// caller's project; with neither known, nothing can be tied to the caller.
    #[test]
    fn register_without_a_harness_needs_the_project_directory() {
        let dir = tempfile::tempdir().expect("dir");
        let m = machine(dir.path());
        let s = Sleeper::new();
        let cwd = std::env::current_dir().expect("cwd");

        let none = register(&m, &ask(s.pid(), None, vec![])).expect_err("nothing to tie it to");
        assert!(none.contains("cannot be tied to you"), "{none}");
        let away = register(&m, &ask(s.pid(), None, vec!["/nonexistent-project".into()]))
            .expect_err("another project's directory");
        assert!(away.contains("project's directory"), "{away}");
        assert!(m.running.list().is_empty());

        register(&m, &ask(s.pid(), None, vec![cwd])).expect("runs in the project");
        let entry = &m.running.list()[0];
        assert!(entry.harness.is_none(), "no harness to store");
    }
}
