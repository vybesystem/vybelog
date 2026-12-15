//! The locks half of [`super::Machine`] (docs/06 §5).
//!
//! Read from the lock directory at the moment of asking, never stored: the
//! records the holders wrote, judged against `/proc`, and any lock held through
//! the plain interface that no record accounts for.

use std::path::Path;

use vybelog_lock::cpu::CPU;
use vybelog_lock::hold::{self, HEAVY, Row};
use vybelog_lock::{LockInfo, LockManager, LockState, Resources};

use super::{MachineLine, Owner, Tier0};

/// The locks `owner` holds or waits for: those of its track or of its agent. An
/// owner with neither is everyone, and then locks nobody recorded are shown too.
pub fn lines(machine: &Tier0, owner: &Owner<'_>) -> Vec<MachineLine> {
    lines_in(&machine.locks, owner, None)
}

/// [`lines`], for one resource name when `only` is given.
pub fn lines_in(mgr: &LockManager, owner: &Owner<'_>, only: Option<&str>) -> Vec<MachineLine> {
    let everyone = owner.track.is_none() && owner.agent.is_none();
    let all = hold::rows(mgr.dir());
    let mut out: Vec<MachineLine> = all
        .iter()
        .filter(|r| only.is_none_or(|n| r.record.name == n))
        .filter(|r| everyone || is_theirs(r, owner))
        .map(|r| MachineLine {
            id: r.record.name.clone(),
            text: r.describe_in(&all),
            // An overdue or idle hold is the one a coordinator looks at first.
            attention: r.attention() || !r.flags(&all).is_empty(),
        })
        .collect();
    if everyone {
        for info in hold::unrecorded(mgr, &all) {
            if only.is_some_and(|n| info.name.as_str() != n) {
                continue;
            }
            out.push(plain_line(&info));
        }
    }
    // Attention first; the order within each is the order the rows came in.
    out.sort_by_key(|l| !l.attention);
    out
}

fn is_theirs(row: &Row, owner: &Owner<'_>) -> bool {
    let r = &row.record;
    owner.track.is_some_and(|t| r.track.as_deref() == Some(t))
        || owner.agent.is_some_and(|a| r.agent == a)
}

fn plain_line(info: &LockInfo) -> MachineLine {
    let text: String = info
        .to_string()
        .chars()
        .take(MachineLine::MAX_TEXT)
        .collect();
    MachineLine {
        id: info.name.as_str().to_owned(),
        text,
        attention: info.state() == LockState::HeldUnattributed,
    }
}

/// `memory: 26 of 48 GB held, 22 free`, for a counted resource; nothing for an
/// exclusive one. For `cpu`, four lines ([`hold::cpu_summary`]), after a second's
/// measurement.
pub fn summary(dir: &Path, name: &str) -> Option<String> {
    let res = Resources::load(dir).ok()?;
    let r = res.get(name)?;
    if name == CPU {
        return Some(hold::cpu_summary(&hold::rows(dir), r));
    }
    // Not capped at the capacity: after a cut, more is held than there is, and
    // that is said (OW-1).
    let held = hold::held_weight(&hold::rows(dir), name);
    let unit = if r.unit.is_empty() {
        String::new()
    } else {
        format!(" {}", r.unit)
    };
    Some(format!(
        "{name}: {held} of {}{unit} held, {} free{}",
        r.capacity,
        r.capacity.saturating_sub(held),
        hold::overrun(held, r.capacity)
    ))
}

/// What breaking a lock did, line by line, as `vybelog lock break` prints it.
#[derive(Debug, Default)]
pub struct Broken {
    /// What was done, or would be, to each holder.
    pub lines: Vec<String>,
    /// A live holder was not cut off, for want of `force`.
    pub refused: bool,
    /// A holder was left alone whatever `force` said: recorded in another pid
    /// namespace, or a pid that no longer names the holder.
    pub left_alone: bool,
}

/// Cut off the holders of `name`: dead records are cleared; a live holder is
/// withdrawn, and a plain lock's process signalled, only with `force`; a holder
/// this pid namespace cannot judge is left alone. Without `force` it says whom
/// it would cut off, so that a person can be asked first.
pub fn break_lock(mgr: &LockManager, name: &str, force: bool) -> Broken {
    let mut out = Broken::default();
    let rows: Vec<_> = hold::rows(mgr.dir())
        .into_iter()
        .filter(|r| r.record.name == name)
        .collect();
    for r in &rows {
        match r.status {
            hold::Status::Dead => {
                hold::withdraw(mgr.dir(), &r.record);
                out.lines
                    .push(format!("cleared a dead record: {}", r.describe()));
            }
            // Recorded in another pid namespace: its pid names some other process
            // here, or none. Its live lock may say it is alive, but neither clearing
            // it nor signalling it is ours to do from here.
            _ if r.status == hold::Status::Unknown || r.foreign => {
                out.lines.push(format!(
                    "left alone, unknown from this pid namespace (run this from the holder's own \
                     namespace): {}",
                    r.describe()
                ));
                out.left_alone = true;
            }
            _ if force => {
                out.lines.push(format!("cutting off {}", r.describe()));
                hold::withdraw(mgr.dir(), &r.record);
            }
            _ => {
                out.lines.push(format!("would cut off {}", r.describe()));
                out.refused = true;
            }
        }
    }
    for info in hold::unrecorded(mgr, &hold::rows(mgr.dir())) {
        if info.name.as_str() != name {
            continue;
        }
        out.lines.push(info.to_string());
        match plain_target(&info) {
            Target::Live(pid) if force => {
                out.lines.push(format!("signalling pid {pid}"));
                hold::terminate(pid);
            }
            Target::Live(_) | Target::Nobody => out.refused = true,
            Target::Unknown(pid) => {
                out.lines.push(format!(
                    "not signalling pid {pid}: its owner file was written in another pid \
                     namespace, where that number means another process"
                ));
                out.left_alone = true;
            }
            Target::NotTheHolder(pid) => {
                out.lines.push(format!(
                    "not signalling pid {pid}: the process now running under that number is not \
                     the one that took the lock (it ended and the number was reused)"
                ));
                out.left_alone = true;
            }
        }
    }
    if rows.is_empty() && !out.refused && !out.left_alone {
        out.lines.push(format!("{name} is not held"));
    }
    out
}

/// Whom a forced break of a plain lock may signal.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// The owner file's process, checked against the live one: the same pid,
    /// start time, boot and pid namespace.
    Live(i32),
    /// Written in another pid namespace: the pid says nothing here.
    Unknown(i32),
    /// The pid is gone or has been reused by another process.
    NotTheHolder(i32),
    /// The lock names no holder at all.
    Nobody,
}

fn plain_target(info: &LockInfo) -> Target {
    match &info.holder {
        Some(h) if h.live => Target::Live(h.pid),
        Some(h) if h.unknown => Target::Unknown(h.pid),
        Some(h) => Target::NotTheHolder(h.pid),
        None => Target::Nobody,
    }
}

/// The `cpu` summary for a list of everything, where `cpu` is declared and anything is
/// held or waited for under it, or a `heavy` waits or is held (its turnstile); nothing
/// otherwise, so that a list with no cpu in it does not wait a second to measure.
pub fn cpu_overview(dir: &Path) -> Option<String> {
    let in_play = hold::rows(dir).iter().any(|r| {
        r.status != hold::Status::Dead && (r.record.name == CPU || r.record.name == HEAVY)
    });
    if in_play { summary(dir, CPU) } else { None }
}
