//! `vybelog lock run|list|release|break` (docs/06 §5), and the `SubagentStop`
//! half of locks.
//!
//! Tier-0: none of this opens the graph. `run` is the holder of what it takes:
//! the locks live in this process, so they end with it, and the command's own
//! exit code is passed through.

use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use clap::{Args as ClapArgs, Parser, Subcommand};
use serde_json::Value;
use vybelog_lock::cpu::{self, CPU};
use vybelog_lock::hold::{self, HEAVY, HoldSpec, Wait};
use vybelog_lock::{LockManager, Resources};

use super::Args;
use crate::machine::locks::{cpu_overview, lines_in, summary};
use crate::machine::{MachineLine, Owner};

/// What `run` exits with when it could not take the locks in time. The command
/// never ran. (The bash lock this replaces used 8 for the same thing.)
pub const EXIT_BUSY: i32 = 8;

/// The scope's swap ceiling: a command that outgrows its weight is stopped, not
/// pushed into swap where it slows the whole desktop.
const SWAP_MAX: &str = "MemorySwapMax=0";

/// The nice level a command holding `cpu` runs at unless `--nice` says otherwise: the
/// pool is shared, and the desktop and the reserve's work come first.
const CPU_NICE: i32 = 19;

/// The variables a command holding `cpu` is given, each set to the number of CPUs it
/// was granted, so that the tools that size themselves by these do so to the grant.
const SIZED_BY: [&str; 4] = [
    "VYBELOG_CPUS",
    "CARGO_BUILD_JOBS",
    "RAYON_NUM_THREADS",
    "GOMAXPROCS",
];

#[derive(Debug, Parser)]
#[command(
    name = "vybelog lock",
    about = "Machine-wide locks: counted, weighted, and bound to their holder"
)]
struct LockCli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Take locks, run a command, release when it ends.
    ///
    /// The default for a step that is one command: the locks last exactly as long as the
    /// step. `heavy` and `cpu` are held for one CPU-heavy step and released when it ends
    /// (a build, a suite, an e2e pass); a stack, a cluster or guests kept up between steps
    /// need neither, and are registered instead. Only a timed run that needs a quiet
    /// machine holds `heavy` across its whole stretch.
    Run(RunArgs),
    /// Locks held or waited for, dead and orphaned ones marked.
    List(ListArgs),
    /// End holdings: yours by --agent, or one by --holder or --pid.
    Release(ReleaseArgs),
    /// Cut off a holder. Signals a live one only with --force.
    Break(BreakArgs),
    /// Check a lock table with the parser every request uses, and print it resolved for
    /// this machine: the lock directory's `resources.toml`, or FILE.
    Check(CheckArgs),
}

#[derive(Debug, ClapArgs)]
struct CheckArgs {
    /// The table to check. Default: the lock directory's `resources.toml`, or the
    /// built-in table where there is none.
    file: Option<std::path::PathBuf>,
}

#[derive(Debug, ClapArgs)]
struct RunArgs {
    /// A lock to take, `NAME`, `NAME=WEIGHT` or `cpu=MIN..MAX` (`vm`, `memory=26`,
    /// `cpu=2..8`; `cpu=4` is exactly 4). Repeat for several; they are taken in a fixed
    /// order: other names, then `heavy` or `cpu`, then `memory` last.
    #[arg(long = "lock", required = true)]
    locks: Vec<String>,
    /// Seconds to wait for all of them.
    #[arg(long, default_value_t = 600)]
    wait: u64,
    /// Shown to whoever finds the lock held.
    #[arg(long)]
    purpose: Option<String>,
    /// Who is asking. Default: $VYBELOG_AGENT_NAME, or `cli`.
    #[arg(long)]
    agent: Option<String>,
    /// The track, for reporting.
    #[arg(long)]
    track: Option<String>,
    /// Do not cap the command's memory at its declared `memory` weight, nor confine it
    /// to the CPUs of its `cpu` grant (it is still told how many it has).
    #[arg(long)]
    no_cap: bool,
    /// The nice level to run the command at. With `cpu`, 19 unless given.
    #[arg(long, allow_hyphen_values = true)]
    nice: Option<i32>,
    /// Minutes the step is expected to take; past them `lock list` flags the hold overdue.
    #[arg(long, value_name = "MINUTES")]
    expect: Option<u32>,
    /// The command, after `--`.
    #[arg(last = true, required = true)]
    command: Vec<String>,
}

#[derive(Debug, ClapArgs)]
struct ListArgs {
    /// Only this resource.
    name: Option<String>,
}

#[derive(Debug, ClapArgs)]
struct ReleaseArgs {
    /// Only holdings of this resource.
    name: Option<String>,
    /// The holder's id: the end of its record's file name.
    #[arg(long)]
    holder: Option<String>,
    /// The holder's pid.
    #[arg(long)]
    pid: Option<i32>,
    /// Every holding of this agent.
    #[arg(long)]
    agent: Option<String>,
}

#[derive(Debug, ClapArgs)]
struct BreakArgs {
    /// The resource.
    name: String,
    /// Signal a holder that is alive.
    #[arg(long)]
    force: bool,
}

/// The `lock` subcommand.
pub async fn main(_dolt_url: &str, args: Args) -> Result<()> {
    let parsed = match LockCli::try_parse_from(std::iter::once("lock".to_owned()).chain(args)) {
        Ok(p) => p,
        Err(e) if !e.use_stderr() => {
            print!("{e}");
            return Ok(());
        }
        Err(e) => bail!("{e}"),
    };
    let mgr = LockManager::new().context("opening the lock directory")?;
    match parsed.cmd {
        Cmd::Run(a) => run(&mgr, a).await,
        Cmd::List(a) => {
            list(&mgr, a.name.as_deref());
            Ok(())
        }
        Cmd::Release(a) => release(&mgr, &a),
        Cmd::Break(a) => break_lock(&mgr, &a),
        Cmd::Check(a) => check(&mgr, &a),
    }
}

/// `vybelog lock check`: parse a table as every request will, and say what it
/// resolves to here. A table that does not parse exits 1 with the parser's message:
/// in the lock directory it would fail every request.
fn check(mgr: &LockManager, a: &CheckArgs) -> Result<()> {
    let path = a
        .file
        .clone()
        .unwrap_or_else(|| mgr.dir().join(vybelog_lock::RESOURCES_FILE));
    let res = match std::fs::read_to_string(&path) {
        Ok(text) => match Resources::parse(&text) {
            Ok(r) => {
                println!(
                    "{}: the table parses; on this machine it is:",
                    path.display()
                );
                r
            }
            Err(why) => {
                eprintln!("{}: {why}", path.display());
                std::process::exit(1);
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && a.file.is_none() => {
            println!(
                "{}: no file; the built-in table is in force:",
                path.display()
            );
            Resources::builtin()
        }
        Err(e) => bail!("reading {}: {e}", path.display()),
    };
    for line in res.describe() {
        println!("  {line}");
    }
    Ok(())
}

fn list(mgr: &LockManager, only: Option<&str>) {
    let lines: Vec<MachineLine> = lines_in(mgr, &Owner::default(), only);
    let head = match only {
        Some(n) => summary(mgr.dir(), n),
        None => cpu_overview(mgr.dir()),
    };
    if let Some(s) = head {
        println!("{s}");
    }
    if lines.is_empty() {
        println!("nothing is held");
    }
    for l in lines {
        println!("{}{}", if l.attention { "! " } else { "" }, l.text);
    }
}

fn release(mgr: &LockManager, a: &ReleaseArgs) -> Result<()> {
    if a.name.is_none() && a.holder.is_none() && a.pid.is_none() && a.agent.is_none() {
        bail!("say what to release: a NAME, --holder, --pid or --agent");
    }
    let gone = hold::release(mgr.dir(), |r| {
        a.name.as_ref().is_none_or(|n| &r.name == n)
            && a.holder.as_ref().is_none_or(|h| &r.holder == h)
            && a.pid.is_none_or(|p| r.pid() == p)
            && a.agent.as_ref().is_none_or(|g| &r.agent == g)
    });
    if gone.is_empty() {
        println!("nothing matched");
    }
    for r in gone {
        println!("released {}", r.describe());
    }
    Ok(())
}

fn break_lock(mgr: &LockManager, a: &BreakArgs) -> Result<()> {
    let broken = crate::machine::locks::break_lock(mgr, &a.name, a.force);
    for line in &broken.lines {
        println!("{line}");
    }
    if broken.refused {
        bail!("nothing was signalled; pass --force to cut off a live holder");
    }
    if broken.left_alone {
        bail!("nothing was signalled or cleared for the holder(s) left alone above");
    }
    Ok(())
}

/// One `--lock`: a name, the most of it, and the least that will do where a range was
/// asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Want {
    name: String,
    min: Option<u32>,
    weight: u32,
}

/// `NAME`, `NAME=WEIGHT` or `NAME=MIN..MAX`.
fn parse_lock(raw: &str) -> Result<Want> {
    let whole = |n: &str, w: &str| -> Result<u32> {
        w.trim()
            .parse()
            .with_context(|| format!("weight of {n} is not a whole number: {w}"))
    };
    match raw.split_once('=') {
        None => Ok(Want {
            name: raw.to_owned(),
            min: None,
            weight: 1,
        }),
        Some((n, w)) => match w.split_once("..") {
            Some((lo, hi)) => Ok(Want {
                name: n.to_owned(),
                min: Some(whole(n, lo)?),
                weight: whole(n, hi)?,
            }),
            None => Ok(Want {
                name: n.to_owned(),
                min: None,
                weight: whole(n, w)?,
            }),
        },
    }
}

/// The fixed order locks are taken in, so that two `run`s cannot each hold what the
/// other waits for: the other names by name, then `heavy` or `cpu`, then `memory` last.
/// `heavy` and `cpu` exclude each other (a waiting `heavy` holds back new cpu grants, and
/// waits for the running ones), so they share one place in the order: a holder of
/// either then waits only for `memory`, whose holders wait for nothing. An agent taking
/// locks through the tool should keep the same order.
fn order(locks: &mut [Want]) {
    let rank = |n: &str| match n {
        "memory" => 2,
        CPU | HEAVY => 1,
        _ => 0,
    };
    locks.sort_by(|a, b| (rank(&a.name), &a.name).cmp(&(rank(&b.name), &b.name)));
}

async fn run(mgr: &LockManager, a: RunArgs) -> Result<()> {
    let res = Resources::load(mgr.dir()).map_err(anyhow::Error::msg)?;
    let mut locks = a
        .locks
        .iter()
        .map(|l| parse_lock(l))
        .collect::<Result<Vec<_>>>()?;
    order(&mut locks);
    if locks.windows(2).any(|w| w[0].name == w[1].name) {
        bail!("a lock is named twice");
    }
    if [CPU, HEAVY]
        .iter()
        .all(|n| locks.iter().any(|l| l.name == *n))
    {
        bail!(
            "heavy is the whole machine for a timed run, and no cpu grant is made beside it: \
             ask for heavy alone, or for cpu"
        );
    }
    for l in &locks {
        hold::validate_range(&res, &l.name, l.min, l.weight).map_err(anyhow::Error::msg)?;
    }
    let agent = a
        .agent
        .clone()
        .or_else(|| {
            std::env::var("VYBELOG_AGENT_NAME")
                .ok()
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "cli".to_owned());
    let purpose = a
        .purpose
        .clone()
        .unwrap_or_else(|| a.command.join(" ").chars().take(80).collect());

    let deadline = Instant::now() + Duration::from_secs(a.wait);
    let mut claims = Vec::new();
    let mut cpus: Option<Vec<u32>> = None;
    for Want { name, min, weight } in &locks {
        let mut spec = HoldSpec::new(mgr.dir(), name, *weight, &agent, &purpose);
        spec.min = *min;
        spec.expect_min = a.expect;
        spec.track.clone_from(&a.track);
        let mut said = false;
        let asked = match min {
            Some(m) if m != weight => format!("{m}..{weight}"),
            _ => weight.to_string(),
        };
        let started = Instant::now();
        let wait = hold::acquire_with(mgr, &res, &spec, || {
            if !std::mem::replace(&mut said, true) {
                eprintln!("vybelog lock: waiting for {name} ({asked})");
            }
            (Instant::now() >= deadline).then(|| "timed out".to_owned())
        })?;
        match wait {
            Wait::Granted(c) => {
                if name == CPU && res.get(CPU).is_some() {
                    let got = c.record().slots.clone();
                    eprintln!(
                        "vybelog lock: cpu {} ({}) after {} s",
                        got.len(),
                        cpu::format_list(&got),
                        started.elapsed().as_secs()
                    );
                    cpus = Some(got);
                }
                claims.push(c);
            }
            Wait::Gave(why) => {
                drop(claims);
                for l in lines_in(mgr, &Owner::default(), Some(name)).iter().take(5) {
                    eprintln!("  {}", l.text);
                }
                eprintln!("vybelog lock: {why} waiting for {name}; the command did not run");
                std::process::exit(EXIT_BUSY);
            }
        }
    }

    let code = run_command(&a, &locks, &res, cpus.as_deref(), &claims).await;
    drop(claims);
    std::process::exit(code?);
}

/// The command line that runs `command` capped and pinned as its locks say: in a user
/// scope with `MemoryMax=` where it holds `memory`, and `AllowedCPUs=` where it holds
/// `cpu` (by `taskset` where the cpuset controller is not delegated), at its nice level.
/// What could not be applied is said on stderr, unless `--no-cap`.
fn command_line(a: &RunArgs, memory: Option<u32>, cpus: Option<&[u32]>) -> Vec<String> {
    let mut props: Vec<String> = Vec::new();
    let mut taskset = None;
    if !a.no_cap {
        if let Some(gb) = memory {
            match cap_support() {
                Ok(()) => props.extend([format!("MemoryMax={gb}G"), SWAP_MAX.to_owned()]),
                Err(why) => eprintln!(
                    "vybelog lock: the command's memory is NOT capped at {gb} GB: {why} \
                     (--no-cap silences this)"
                ),
            }
        }
        if let Some(list) = cpus.map(cpu::format_list) {
            match cpuset_support(&list) {
                Ok(()) => props.push(format!("AllowedCPUs={list}")),
                Err(why) => {
                    eprintln!(
                        "vybelog lock: the command is NOT confined to CPUs {list} by a cgroup: \
                         {why}; it is pinned by affinity only (taskset), which it could undo \
                         (--no-cap silences this)"
                    );
                    taskset = Some(list);
                }
            }
        }
    }
    let mut argv: Vec<String> = Vec::new();
    if !props.is_empty() {
        argv.extend(["systemd-run", "--user", "--scope", "--quiet"].map(str::to_owned));
        for p in props {
            argv.extend(["-p".to_owned(), p]);
        }
        argv.push("--".to_owned());
    }
    if let Some(list) = taskset {
        argv.extend(["taskset".to_owned(), "-c".to_owned(), list]);
    }
    if let Some(n) = a.nice.or(cpus.map(|_| CPU_NICE)) {
        argv.extend(["nice".to_owned(), "-n".to_owned(), n.to_string()]);
    }
    argv.extend(a.command.iter().cloned());
    argv
}

/// Run the command, capped and pinned as its locks say ([`command_line`]); its exit
/// code, or 128 plus the signal that ended it.
async fn run_command(
    a: &RunArgs,
    locks: &[Want],
    res: &Resources,
    cpus: Option<&[u32]>,
    claims: &[Box<hold::Claim>],
) -> Result<i32> {
    let memory = locks
        .iter()
        .find(|l| l.name == "memory" && res.get(&l.name).is_some())
        .map(|l| l.weight);
    let argv = command_line(a, memory, cpus);
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(c) = cpus {
        let k = c.len().to_string();
        env.extend(SIZED_BY.iter().map(|v| ((*v).to_owned(), k.clone())));
        env.push(("VYBELOG_CPU_LIST".to_owned(), cpu::format_list(c)));
    }
    let mut child = tokio::process::Command::new(&argv[0])
        .args(&argv[1..])
        .envs(env)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("starting {}", argv[0]))?;
    let pid = child.id().and_then(|p| i32::try_from(p).ok());

    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let mut hup = signal(SignalKind::hangup())?;
    // This process and the command under it are the holder's tree: measured, so that
    // `lock list` can say when a hold has stopped being used.
    let mut meter = hold::ActivityMeter::new(i32::try_from(std::process::id()).unwrap_or(0));
    let _ = meter.sample();
    for c in claims {
        c.mark_busy();
    }
    let every = hold::SAMPLE_EVERY;
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
    let status = loop {
        tokio::select! {
            s = child.wait() => break s?,
            _ = term.recv() => forward(pid),
            _ = int.recv() => forward(pid),
            _ = hup.recv() => forward(pid),
            _ = tick.tick() => {
                if meter.sample() == Some(true) {
                    for c in claims {
                        c.mark_busy();
                    }
                }
            }
        }
    };
    use std::os::unix::process::ExitStatusExt;
    Ok(status
        .code()
        .or_else(|| status.signal().map(|s| 128 + s))
        .unwrap_or(1))
}

/// A signal for this process is for the command: pass it on and let it end, so
/// the locks are let go of by a process that ended normally.
fn forward(pid: Option<i32>) {
    if let Some(p) = pid {
        hold::terminate(p);
    }
}

/// Whether a command can be run under a user cgroup with a memory ceiling here:
/// the user manager has the `memory` controller delegated and `systemd-run
/// --user --scope` works. The error says what is missing.
pub fn cap_support() -> Result<(), String> {
    scope_support("memory", &["MemoryMax=64M", SWAP_MAX])
}

/// Whether a command can be confined to the CPUs `list` by a user cgroup here: the
/// user manager has the `cpuset` controller delegated and a scope with `AllowedCPUs=`
/// starts. The error says what is missing.
pub fn cpuset_support(list: &str) -> Result<(), String> {
    let prop = format!("AllowedCPUs={list}");
    scope_support("cpuset", &[prop.as_str()])
}

/// Whether the user manager has `controller` delegated and `systemd-run --user --scope`
/// with `props` runs `true`.
fn scope_support(controller: &str, props: &[&str]) -> Result<(), String> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| e.to_string())?;
    let path = cgroup
        .lines()
        .find_map(|l| l.strip_prefix("0::"))
        .ok_or("this is not a cgroup v2 system")?;
    let manager = path
        .find(".service/")
        .map(|i| &path[..i + ".service".len()])
        .filter(|p| p.contains("/user@"))
        .ok_or("this process is not under a systemd user manager (user@UID.service)")?;
    let controllers =
        std::fs::read_to_string(format!("/sys/fs/cgroup{manager}/cgroup.controllers"))
            .map_err(|e| format!("cannot read the user manager's controllers: {e}"))?;
    if !controllers.split_whitespace().any(|c| c == controller) {
        return Err(format!(
            "the {controller} controller is not delegated to the user manager \
             (see systemd.resource-control: Delegate={controller})"
        ));
    }
    let mut args = vec!["--user", "--scope", "--quiet"];
    for p in props {
        args.extend(["-p", *p]);
    }
    args.push("true");
    let probe = std::process::Command::new("systemd-run")
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("systemd-run is not usable: {e}"))?;
    if probe.status.success() {
        Ok(())
    } else {
        Err(format!(
            "`systemd-run --user --scope` failed: {}",
            String::from_utf8_lossy(&probe.stderr).trim()
        ))
    }
}

/// Signal the holders this agent's locks live in: the `SubagentStop` hook names the
/// agent's id, and every holding recorded under `<role>@<id>` ends. Never fails.
pub fn on_subagent_stop(input: &Value) {
    let Some(id) = input.get("agent_id").and_then(Value::as_str) else {
        return;
    };
    let Ok(mgr) = LockManager::new() else {
        return;
    };
    hold::release(mgr.dir(), |r| hold::agent_matches_id(&r.agent, id));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn want(name: &str, min: Option<u32>, weight: u32) -> Want {
        Want {
            name: name.to_owned(),
            min,
            weight,
        }
    }

    #[test]
    fn locks_are_taken_in_a_fixed_order_with_memory_last() {
        let mut l = vec![
            want("memory", None, 26),
            want("vm", None, 1),
            want("android-emulator", None, 1),
        ];
        order(&mut l);
        let names: Vec<_> = l.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["android-emulator", "vm", "memory"]);
        assert_eq!(
            parse_lock("memory=26").expect("parses"),
            want("memory", None, 26)
        );
        assert_eq!(parse_lock("vm").expect("parses"), want("vm", None, 1));
        assert!(parse_lock("memory=lots").is_err());
    }

    /// `heavy` and `cpu` share one place, after the other names and before `memory`.
    #[test]
    fn cpu_and_heavy_come_after_the_other_names_and_before_memory() {
        let mut l = vec![
            want("memory", None, 8),
            want("cpu", Some(2), 8),
            want("vm", None, 1),
            want("android-emulator", None, 1),
        ];
        order(&mut l);
        let names: Vec<_> = l.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["android-emulator", "vm", "cpu", "memory"]);
        let mut l = vec![
            want("vm", None, 1),
            want("heavy", None, 1),
            want("memory", None, 4),
        ];
        order(&mut l);
        let names: Vec<_> = l.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["vm", "heavy", "memory"]);
        assert_eq!(
            parse_lock("cpu=2..8").expect("parses"),
            want("cpu", Some(2), 8)
        );
        assert_eq!(parse_lock("cpu=4").expect("parses"), want("cpu", None, 4));
        assert!(parse_lock("cpu=2..").is_err());
        assert!(parse_lock("cpu=..8").is_err());
    }

    fn run_args(extra: &[&str]) -> RunArgs {
        let argv = ["lock", "run", "--lock", "cpu=2"]
            .into_iter()
            .chain(extra.iter().copied())
            .chain(["--", "make", "-j"]);
        match LockCli::try_parse_from(argv).expect("parses").cmd {
            Cmd::Run(a) => a,
            other => panic!("not run: {other:?}"),
        }
    }

    /// With `--no-cap` nothing confines the command and nothing is said; it still runs
    /// at nice 19 when it holds cpu, or at the level given.
    #[test]
    fn the_command_line_runs_at_nice_19_with_cpu_unless_told() {
        let line = command_line(&run_args(&["--no-cap"]), Some(4), Some(&[2, 3]));
        assert_eq!(line, ["nice", "-n", "19", "make", "-j"]);
        let line = command_line(&run_args(&["--no-cap", "--nice", "5"]), None, Some(&[2]));
        assert_eq!(line, ["nice", "-n", "5", "make", "-j"]);
        let line = command_line(&run_args(&["--no-cap"]), Some(4), None);
        assert_eq!(line, ["make", "-j"]);
    }
}
