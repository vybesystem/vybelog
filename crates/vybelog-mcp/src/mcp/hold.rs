//! The `hold` tool (docs/06 §5): locks over MCP, counted and weighted.
//!
//! The server holds nothing itself. `acquire` starts a holder process (this very
//! executable, re-executed with a hidden subcommand) bound to the caller's
//! harness process; `release` ends it; `list` reads the lock directory.
//! `register` records a process left running.

use vybelog_core::track::TrackName;
use vybelog_graph::machine::locks::{cpu_overview, lines_in, summary};
use vybelog_graph::machine::running::{self, RegisterRequest};
use vybelog_graph::machine::{MachineLine, Owner};
use vybelog_lock::cpu::CPU;
use vybelog_lock::hold::{self, Answer, HEAVY, HoldRecord, HoldState, Request, Row, Status};

use super::{Env, Reply};
use crate::tools::{HoldAction, HoldRequest};

/// The most lines a `list` shows; the rest are counted.
const LIST_LINES: usize = 24;
/// The most holders a refusal names.
const HOLDER_LINES: usize = 5;
/// The most ids a `list` names among what it withholds.
const WITHHELD_IDS: usize = 10;

/// The track a call is about: the `track` argument, parsed, or the caller's own.
/// What is stored is the parsed name, not the text as typed, so that a padded or
/// malformed one cannot be recorded; a name that is not a track is refused.
fn track_of(env: &Env<'_>, req: &HoldRequest) -> Result<Option<String>, String> {
    match req
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(raw) => TrackName::parse(raw)
            .map(|t| Some(t.as_str().to_owned()))
            .map_err(|e| format!("track: {e}")),
        None => Ok(env.caller.track.as_ref().map(|t| t.as_str().to_owned())),
    }
}

/// Serve one `hold` call.
pub async fn hold(env: &Env<'_>, req: &HoldRequest) -> Reply {
    match req.action {
        HoldAction::Register => register(env, req).await,
        HoldAction::Acquire => acquire(env, req).await,
        HoldAction::Release => release(env, req).await,
        HoldAction::List => list(env, req).await,
    }
}

fn no_tier0() -> String {
    "this server has no tier-0 directories; use `vybelog lock` from an unsandboxed shell".to_owned()
}

/// `hold(action="acquire")`: start (or find) the caller's holder and wait for it.
async fn acquire(env: &Env<'_>, req: &HoldRequest) -> Reply {
    let tier0 = env.tier0.ok_or_else(no_tier0)?;
    let name = req.name.clone().filter(|n| !n.trim().is_empty()).ok_or(
        "name is required: `cpu`, `memory`, `vm`, `android-emulator`, `heavy`, `merge:<repo>`, ...",
    )?;
    // A holding is found again by (agent, harness). Every caller that names no
    // one shares the server's name, and subagents share their session's
    // harness, so a second unnamed acquire would be handed the first one's
    // holding as its own, and an unnamed release would free a sibling's.
    if env.caller.agent == env.server_agent {
        return Err(format!(
            "this call names no agent, and a lock under the server's name `{}` would be shared \
             by every caller that names none. Pass `agent` (your role), or connect with \
             ?agent=<role> in the URL",
            env.server_agent
        ));
    }
    let request = Request {
        name: name.clone(),
        weight: req.weight.unwrap_or(1),
        min: None,
        expect_min: req.expect_min,
        wait_s: req.wait_s.unwrap_or(0),
        agent: env.caller.agent.clone(),
        track: track_of(env, req)?,
        purpose: req.purpose.clone().unwrap_or_default(),
        harness: env.caller.harness.clone(),
        ttl_s: None,
    };
    let exe = hold::holder_exe()?;
    let mgr = tier0.locks.clone();
    let bound = request.harness.is_some();
    let asked = request.clone();
    // The call waits, so it does not run on an executor thread.
    let answer = tokio::task::spawn_blocking(move || hold::request(&exe, &mgr, &asked))
        .await
        .map_err(|e| format!("the lock request failed: {e}"))??;
    let dir = tier0.locks.dir();
    Ok(match answer {
        Answer::Granted(rec) => granted(&rec, bound),
        Answer::Waiting(rec) => not_granted(dir, &rec, true),
        Answer::Refused(rec) => not_granted(dir, &rec, false),
    })
}

fn amount(rec: &HoldRecord) -> String {
    match rec.capacity {
        Some(cap) if rec.unit.is_empty() => format!("{} of {cap}", rec.weight),
        Some(cap) => format!("{} of {cap} {}", rec.weight, rec.unit),
        None => String::new(),
    }
}

fn granted(rec: &HoldRecord, bound: bool) -> String {
    let what = if rec.capacity.is_some() {
        format!("{} {}", rec.name, amount(rec))
    } else {
        rec.name.clone()
    };
    let tail = if bound {
        "released when you end"
    } else {
        "your harness process was not found, so it is released by the SubagentStop hook \
         or hold(action=\"release\") only"
    };
    let list = rec.cpu_list();
    let step = if rec.name == HEAVY || rec.name == CPU {
        format!(
            ". Release it when this step ends: hold(action=\"release\", name=\"{}\"); a step \
             that is one command takes it with `vybelog lock run --lock {} -- <command>` instead, \
             which ends with the command",
            rec.name,
            if rec.name == CPU { "cpu=N" } else { HEAVY }
        )
    } else {
        String::new()
    };
    if list.is_empty() {
        return format!("held {what}, {tail} (holder pid {}){step}", rec.pid());
    }
    // A grant held through the tool confines nothing by itself: the agent runs its
    // command on these CPUs, sized to them.
    let k = rec.slots.len();
    format!(
        "held {what}: CPUs {list}, {tail} (holder pid {}). Run on them: `systemd-run --user \
         --scope -p AllowedCPUs={list} -- nice -n 19 CMD` (or `taskset -c {list} nice -n 19 \
         CMD`), with CARGO_BUILD_JOBS={k} RAYON_NUM_THREADS={k} GOMAXPROCS={k}{step}",
        rec.pid()
    )
}

/// The lines every call of `agent` (bound to the harness `harness`) starts with while it
/// holds `heavy` or a `cpu` grant: the lock, its purpose, how long it has been held and
/// how many wait, and that it is released when the step ends. Sharper once the hold is
/// past the minutes its holder expected, and sharpest once its processes have used
/// little CPU for several minutes while others wait. Nothing is revoked or paused.
pub fn reminder_lines(
    tier0: &vybelog_graph::machine::Tier0,
    agent: &str,
    harness: Option<i32>,
) -> String {
    let rows = hold::rows(tier0.locks.dir());
    let mut out = String::new();
    for r in rows.iter().filter(|r| {
        (r.record.name == HEAVY || r.record.name == CPU)
            && r.record.state == HoldState::Held
            && matches!(r.status, Status::Held | Status::Orphaned)
            && r.record.agent == agent
            && r.record.harness.as_ref().map(|h| h.pid) == harness
    }) {
        let rec = &r.record;
        let what = match rec.cpu_list() {
            list if list.is_empty() => rec.name.clone(),
            list => format!("cpu (CPUs {list})"),
        };
        let held = rec
            .granted_at
            .map_or_else(String::new, |g| format!(" {}", hold::age(g)));
        let waiting = r.waiting_on(&rows);
        let release = format!("hold(action=\"release\", name=\"{}\")", rec.name);
        let flags = r.flags(&rows);
        let purpose: String = rec.purpose.chars().take(60).collect();
        let line = if flags.iter().any(|f| f.starts_with("IDLE")) {
            format!(
                "IDLE HOLD: you hold {what} and your processes have used little CPU for {} while \
                 {waiting} wait: release it now with {release}; a stack or cluster stays up \
                 without it (hold register). A timed quiet run may hold it on.",
                r.busy_at.map_or_else(String::new, hold::age)
            )
        } else if flags.iter().any(|f| f.starts_with("OVERDUE")) {
            format!(
                "OVERDUE HOLD: you have held {what}{held}, past the {}m you expected ({waiting} \
                 waiting): release it with {release} as soon as this step ends.",
                rec.expect_min.unwrap_or(0)
            )
        } else {
            let wait = if waiting > 0 {
                format!(", {waiting} waiting")
            } else {
                String::new()
            };
            format!(
                "HOLDING {what}{held} for \"{purpose}\"{wait}: release it with {release} when \
                 this step ends."
            )
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

fn not_granted(dir: &std::path::Path, rec: &HoldRecord, kept: bool) -> String {
    let mut out = String::new();
    let why = rec.note.as_deref().unwrap_or("not free");
    let head = if kept { "waiting" } else { "not granted" };
    out.push_str(&format!("{head}: {} {}: {why}\n", rec.name, amount(rec)));
    let holders: Vec<Row> = hold::rows(dir)
        .into_iter()
        .filter(|r| r.record.name == rec.name && r.record.holder != rec.holder)
        .filter(|r| r.status != Status::Dead)
        .collect();
    let all = hold::rows(dir);
    for r in holders.iter().take(HOLDER_LINES) {
        out.push_str("  ");
        out.push_str(&r.describe_in(&all));
        out.push('\n');
    }
    if holders.len() > HOLDER_LINES {
        out.push_str(&format!("  +{} more\n", holders.len() - HOLDER_LINES));
    }
    out.push_str(if kept {
        "call again to keep your place"
    } else {
        "pass wait_s (at most 45) to queue, and call again to keep your place"
    });
    out
}

/// `hold(action="release")`: the caller's own holds, by name or all of them.
async fn release(env: &Env<'_>, req: &HoldRequest) -> Reply {
    let tier0 = env.tier0.ok_or_else(no_tier0)?;
    let dir = tier0.locks.dir().to_path_buf();
    let agent = env.caller.agent.clone();
    let harness = env.caller.harness.as_ref().map(|h| h.pid);
    let name = req.name.clone().filter(|n| !n.trim().is_empty());
    let named = name.clone();
    let gone = tokio::task::spawn_blocking(move || {
        hold::release(&dir, |r| {
            r.agent == agent
                && r.harness.as_ref().map(|h| h.pid) == harness
                && named.as_ref().is_none_or(|n| &r.name == n)
        })
    })
    .await
    .map_err(|e| format!("the release failed: {e}"))?;
    if gone.is_empty() {
        return Ok(match name {
            Some(n) => format!("you hold nothing named {n}"),
            None => "you hold nothing".to_owned(),
        });
    }
    let parts: Vec<String> = gone
        .iter()
        .map(|r| {
            if r.record.capacity.is_some() {
                format!("{} {}", r.record.name, amount(&r.record))
            } else {
                r.record.name.clone()
            }
        })
        .collect();
    Ok(format!("released {}", parts.join(", ")))
}

/// `hold(action="list")`: locks and recorded processes, attention first.
async fn list(env: &Env<'_>, req: &HoldRequest) -> Reply {
    let tier0 = env.tier0.ok_or_else(no_tier0)?.clone();
    let track = match req
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(_) => track_of(env, req)?,
        None => None,
    };
    let only = req
        .name
        .as_deref()
        .filter(|n| !n.trim().is_empty())
        .map(str::to_owned);
    // Whether a track is open is the graph's to say; the rest reads the lock
    // directory and the registry, which fsyncs when it stamps a dead entry, and
    // so does not run on the executor.
    let open = if only.is_none() {
        env.store.open_tracks(env.scope).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    tokio::task::spawn_blocking(move || {
        list_lines(&tier0, track.as_deref(), only.as_deref(), &open)
    })
    .await
    .map_err(|e| format!("the list failed: {e}"))
}

fn list_lines(
    tier0: &vybelog_graph::machine::Tier0,
    track: Option<&str>,
    only: Option<&str>,
    open: &[TrackName],
) -> String {
    let owner = Owner { track, agent: None };
    let mut lines: Vec<MachineLine> = lines_in(&tier0.locks, &owner, only);
    if only.is_none() {
        lines.extend(running::lines(tier0, &owner, &|t| {
            open.iter().any(|o| o.as_str() == t)
        }));
    }
    lines.sort_by_key(|l| !l.attention);
    let mut out = Vec::new();
    if let Some(n) = only {
        out.push(summary(tier0.locks.dir(), n).unwrap_or_else(|| format!("{n}: exclusive")));
        if lines.is_empty() {
            out.push(format!("{n} is free"));
        }
    } else if let Some(s) = cpu_overview(tier0.locks.dir()) {
        out.push(s);
    }
    let total = lines.len();
    let rest = lines.split_off(total.min(LIST_LINES));
    out.extend(lines.into_iter().map(|l| {
        if l.attention {
            format!("! {}", l.text)
        } else {
            l.text
        }
    }));
    if !rest.is_empty() {
        out.push(withheld_line(&rest));
    }
    if out.is_empty() {
        return "nothing is held, and no process is recorded".to_owned();
    }
    out.join("\n")
}

/// `+6 more withheld: build prc-3f2a9b1c4d5e ...`: how many lines were left out
/// and by what id (a lock's name, a process's `prc-` id) to ask for them, within
/// [`WITHHELD_IDS`] ids, saying how many more there are.
fn withheld_line(rest: &[MachineLine]) -> String {
    let mut ids: Vec<&str> = Vec::new();
    for l in rest {
        if !ids.contains(&l.id.as_str()) {
            ids.push(&l.id);
        }
    }
    let shown: Vec<String> = ids
        .iter()
        .take(WITHHELD_IDS)
        .map(|id| id.chars().take(40).collect())
        .collect();
    let more = ids.len().saturating_sub(WITHHELD_IDS);
    let tail = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("+{} more withheld: {}{tail}", rest.len(), shown.join(" "))
}

/// `hold(action="register")`: hand the request to the record of running processes.
///
/// The checks read `/proc` and the record is fsynced, so this runs off the
/// executor.
async fn register(env: &Env<'_>, req: &HoldRequest) -> Reply {
    let Some(tier0) = env.tier0 else {
        return Err("this server has no tier-0 directories to record into; \
             run `vybelog running add` from an unsandboxed shell"
            .to_string());
    };
    let tier0 = tier0.clone();
    let track = track_of(env, req)?;
    let registry = env.registry.cloned();
    let project = env.project.map(str::to_owned);
    let (port, pid, command, purpose) =
        (req.port, req.pid, req.command.clone(), req.purpose.clone());
    let (agent, harness) = (env.caller.agent.clone(), env.caller.harness.clone());
    tokio::task::spawn_blocking(move || {
        let project_dirs = match (&registry, &project) {
            (Some(registry), Some(project)) => registry
                .projects()
                .into_iter()
                .filter(|(_, name)| name == project)
                .map(|(dir, _)| dir)
                .collect(),
            _ => Vec::new(),
        };
        running::register(
            &tier0,
            &RegisterRequest {
                port,
                pid,
                command,
                cwd: None,
                purpose,
                track,
                agent,
                harness,
                project_dirs,
            },
        )
    })
    .await
    .map_err(|e| format!("the registration failed: {e}"))?
}
