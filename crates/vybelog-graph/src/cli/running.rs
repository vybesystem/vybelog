//! `vybelog running start|add|forget|list` (docs/06 §6).
//!
//! ```text
//! vybelog running start --purpose P [--stop CMD] [--holds 3900,/tmp/g] [--track T] -- <command>
//! vybelog running add --pid N --purpose P [--stop CMD] [--holds ...] [--track T]
//! vybelog running forget <id>
//! vybelog running [list] [--track T] [--all]
//! ```
//!
//! Both recording commands need the host's view of pids and a writable
//! registry, so they run in an unsandboxed shell.

use std::collections::HashMap;
use std::os::unix::process::CommandExt;
use std::time::Duration;

use clap::{Args as ClapArgs, Parser, Subcommand};
use serde_json::Value;
use vybelog_core::track::TrackName;
use vybelog_running::{Entry, NewEntry, Owner as EntryOwner, ProcIdentity, Registry, procs};

use super::Args;
use crate::machine::Owner;
use crate::machine::Tier0;
use crate::machine::running::lines_with;
use crate::queries::Scope;
use crate::store::GraphStore;

#[derive(Parser, Debug)]
#[command(name = "vybelog running", about = "What agents left running")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    #[command(flatten)]
    list: ListArgs,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Record this process, then exec the command, so the recorded pid is exactly its pid.
    Start {
        #[command(flatten)]
        meta: Meta,
        /// The command and its arguments, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Record a process that was started otherwise (a daemonising launcher).
    Add {
        /// The host pid.
        #[arg(long)]
        pid: i32,
        #[command(flatten)]
        meta: Meta,
    },
    /// Forget an entry once its process is stopped.
    Forget {
        /// The entry id (`prc-...`).
        id: String,
    },
    /// List what is recorded (the default).
    List(ListArgs),
}

#[derive(ClapArgs, Debug, Default)]
struct ListArgs {
    /// Only this track's entries.
    #[arg(long)]
    track: Option<String>,
    /// Include dead entries.
    #[arg(long)]
    all: bool,
}

#[derive(ClapArgs, Debug)]
struct Meta {
    /// What it is for.
    #[arg(long)]
    purpose: String,
    /// The command that stops it. Shown, never run. Default `kill <pid>`.
    #[arg(long)]
    stop: Option<String>,
    /// Ports and directories it holds, comma separated.
    #[arg(long, value_delimiter = ',')]
    holds: Vec<String>,
    /// The track it belongs to.
    #[arg(long)]
    track: Option<String>,
    /// The agent that owns it, as the graph names agents.
    #[arg(long, env = "VYBELOG_AGENT")]
    agent: Option<String>,
    /// The owning agent's harness process, if not found among the ancestors.
    #[arg(long)]
    harness_pid: Option<i32>,
}

fn clean_track(raw: &Option<String>) -> anyhow::Result<Option<String>> {
    raw.as_deref()
        .map(|t| {
            TrackName::parse(t)
                .map(|t| t.as_str().to_owned())
                .map_err(|e| anyhow::anyhow!("--track: {e}"))
        })
        .transpose()
}

/// The nearest ancestor that is a harness (`claude`, `agy`), as an identity.
fn find_harness(mut pid: i32) -> Option<ProcIdentity> {
    for _ in 0..32 {
        pid = procs::ppid(pid).filter(|p| *p > 1)?;
        if procs::comm(pid).is_some_and(|c| c == "claude" || c == "agy") {
            return ProcIdentity::of(pid);
        }
    }
    None
}

fn record(
    registry: &Registry,
    pid: i32,
    cmdline: Option<String>,
    meta: &Meta,
) -> anyhow::Result<Entry> {
    let identity =
        ProcIdentity::of(pid).ok_or_else(|| anyhow::anyhow!("no live process with pid {pid}"))?;
    let harness = match meta.harness_pid {
        Some(h) => Some(
            ProcIdentity::of(h)
                .ok_or_else(|| anyhow::anyhow!("--harness-pid {h}: no such process"))?,
        ),
        None => find_harness(pid),
    };
    Ok(registry.add(NewEntry {
        identity: Some(identity),
        cmdline: cmdline.or_else(|| procs::cmdline(pid)).unwrap_or_default(),
        purpose: meta.purpose.clone(),
        stop: meta.stop.clone().unwrap_or_else(|| format!("kill {pid}")),
        holds: meta
            .holds
            .iter()
            .filter(|h| !h.is_empty())
            .cloned()
            .collect(),
        owner: EntryOwner {
            agent: meta.agent.clone().filter(|a| !a.is_empty()),
            track: clean_track(&meta.track)?,
        },
        harness,
    })?)
}

/// The `running` subcommand.
pub async fn main(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("vybelog running".to_owned()).chain(args)) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    let registry = Registry::from_env();
    match cli.cmd {
        Some(Cmd::Start { meta, command }) => {
            let me = i32::try_from(std::process::id())?;
            let (program, rest) = command.split_first().expect("clap requires a command");
            let entry = record(&registry, me, Some(command.join(" ")), &meta)?;
            eprintln!("recorded {} (pid {me}); stop: {}", entry.id, entry.stop);
            let err = std::process::Command::new(program).args(rest).exec();
            let _ = registry.forget(&entry.id);
            Err(anyhow::anyhow!("could not run `{program}`: {err}"))
        }
        Some(Cmd::Add { pid, meta }) => {
            let entry = record(&registry, pid, None, &meta)?;
            println!(
                "recorded {} as pid {pid}: {}\nstop: {} (shown, never run)",
                entry.id, entry.cmdline, entry.stop
            );
            Ok(())
        }
        Some(Cmd::Forget { id }) => {
            if registry.forget(&id)? {
                println!("forgot {id}");
            } else {
                println!("{id} was not recorded");
            }
            Ok(())
        }
        Some(Cmd::List(list)) => show(dolt_url, &registry, &list).await,
        None => show(dolt_url, &registry, &cli.list).await,
    }
}

/// Print the registry, orphaned and dead first.
async fn show(dolt_url: &str, registry: &Registry, list: &ListArgs) -> anyhow::Result<()> {
    let track = clean_track(&list.track)?;
    let machine = Tier0::with_dirs(vybelog_lock::LockManager::new()?, registry.clone());
    let tracks: Vec<String> = registry
        .list()
        .iter()
        .filter_map(|e| e.owner.track.clone())
        .collect();
    let (open, note) = track_states(dolt_url, &tracks).await;
    let owner = Owner {
        track: track.as_deref(),
        agent: None,
    };
    let rows = lines_with(
        &machine,
        &owner,
        &|t| open.get(t).copied().unwrap_or(true),
        list.all,
    );
    if rows.is_empty() {
        println!("nothing recorded as running");
    }
    for row in rows {
        println!("{}", row.text);
    }
    if let Some(note) = note {
        println!("{note}");
    }
    Ok(())
}

/// Whether each named track is open, from the graph. A track the graph does
/// not know, or a graph that cannot be reached, counts as open: telling a
/// coordinator to stop a process on a guess is the worse mistake.
async fn track_states(
    dolt_url: &str,
    tracks: &[String],
) -> (HashMap<String, bool>, Option<String>) {
    let mut open = HashMap::new();
    if tracks.is_empty() {
        return (open, None);
    }
    let store = match GraphStore::connect_waiting(
        dolt_url,
        "vybelog running",
        Duration::from_secs(2),
    )
    .await
    {
        Ok(s) => s,
        Err(_) => {
            return (
                open,
                Some("(graph not reachable: track state not checked)".to_owned()),
            );
        }
    };
    for t in tracks {
        if open.contains_key(t) {
            continue;
        }
        if let Ok(name) = TrackName::parse(t)
            && let Ok(Some(state)) = store.track_state(&Scope::all(), &name).await
        {
            open.insert(t.clone(), state.open);
        }
    }
    (open, None)
}

/// `SubagentStop`: mark this agent's recorded processes as its own to report.
/// Never fails; a process that is still running shows as orphaned afterwards.
pub fn on_subagent_stop(input: &Value) {
    let role = crate::hook::role(input);
    let Some(agent) = crate::hook::agent_name(input, role.as_deref()) else {
        return;
    };
    Registry::from_env().mark_agent_ended(&agent);
}
