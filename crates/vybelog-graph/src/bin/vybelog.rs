//! `vybelog` — the graph's command line.
//!
//! Each subcommand earns its place:
//!
//! * `seed` — derive nodes from git commit messages, which are often the
//!   agents' actual working channel. Idempotent, because identifiers are
//!   content hashes.
//! * `context` — a bounded briefing for a session that is starting cold. This is
//!   what a `SessionStart` hook calls.
//! * `project-name` — the project a directory belongs to, so a hook and an
//!   endpoint registration derive the same name.
//! * `hook` — answer a Claude Code hook: say who is writing, or tell a
//!   subagent the graph exists. Reads the hook's JSON on stdin.
//! * `branch` — list a graph's branches, or merge one into `main`.
//! * `tag-project` — place nodes written before projects existed.
//! * `watch` — print each node as it is written, for a coordinator's Monitor.
//! * `lock`, `running`, `tracks`, `resume`, `pushes`, `route` — the coordination
//!   commands of docs/06, each in its own module of `vybelog_graph::cli`.
//! * `migrate` — create the database and apply the schema.
//! * `schema` — print the generated DDL.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use clap::Parser;
use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{Agent, Run};
use vybelog_graph::commits::{CommitRecord, Mode, parse, split_message};
use vybelog_graph::project::{project_name, project_of};
use vybelog_graph::{Budget, GraphStore, Scope};

/// Command line for the vybelog graph.
#[derive(Parser, Debug)]
#[command(name = "vybelog", version, about = "Graph memory for coding agents")]
struct Cli {
    /// Dolt connection URL.
    #[arg(
        long,
        env = "VYBELOG_DOLT_URL",
        default_value = "mysql://root@127.0.0.1:3399/vybelog"
    )]
    dolt_url: String,

    #[command(subcommand)]
    command: Cmd,
}

#[derive(clap::Subcommand, Debug)]
enum Cmd {
    /// Derive Claims, Decisions and Artifacts from git commit messages.
    Seed(SeedArgs),
    /// Print a bounded briefing of what is currently believed and unresolved.
    Context(ContextArgs),
    /// Print the project name a directory maps to.
    ProjectName {
        /// The project's root directory.
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Answer a Claude Code hook from its JSON input on stdin.
    #[command(subcommand)]
    Hook(HookCmd),
    /// List the graph's branches, or merge one into `main`.
    #[command(subcommand)]
    Branch(BranchCmd),
    /// Tag the runs that produced the listed nodes with a project.
    TagProject(TagProjectArgs),
    /// Print each node as it is written, one line each, until stopped.
    Watch(WatchArgs),
    /// Locks on shared machine resources: hold one for a command, list, release or break them.
    #[command(disable_help_flag = true)]
    Lock(Forwarded),
    /// What agents left running: record, list and forget processes.
    #[command(disable_help_flag = true)]
    Running(Forwarded),
    /// Open tracks, or one track's briefs and handoffs.
    #[command(disable_help_flag = true)]
    Tracks(Forwarded),
    /// Where to start on a track: its brief, last handoff, open questions and what it holds.
    #[command(disable_help_flag = true)]
    Resume(Forwarded),
    /// Entries ready to push, in a safe order.
    #[command(disable_help_flag = true)]
    Pushes(Forwarded),
    /// The owed register: record, take, discharge and close owed work.
    #[command(disable_help_flag = true)]
    Owed(Forwarded),
    /// The model, effort and harness for a track's next step.
    #[command(disable_help_flag = true)]
    Route(Forwarded),
    /// Create the database and apply the schema. Safe to re-run.
    Migrate,
    /// Print the generated DDL.
    Schema,
}

/// The words after a coordination subcommand, handed to its module verbatim.
///
/// The enum entries are shared; each module parses its own flags from
/// these (`Parser::try_parse_from`), so adding a flag never touches this file.
#[derive(clap::Args, Debug)]
struct Forwarded {
    /// Everything after the subcommand.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    args: Vec<String>,
}

#[derive(clap::Subcommand, Debug)]
enum HookCmd {
    /// `SubagentStop`: let go of what the agent held (locks, processes).
    SubagentStop,
    /// `PreToolUse` on `remember`: fill in who is writing.
    Identity,
    /// `SubagentStart`: tell a subagent the graph exists.
    SubagentContext(SubagentContextArgs),
    /// `PostToolUse` on a shell command: fold the commit it made into the graph.
    PostCommit,
    /// Print a line if subagents are being named by type instead of role.
    Status,
}

/// Which harness a subagent's text is for.
#[derive(clap::Args, Debug)]
struct SubagentContextArgs {
    /// `opencode` prints the opencode plugin's text (docs/08 §3.3) as plain
    /// text, and reads no hook JSON; without it, Claude Code's hook reply.
    #[arg(long, value_parser = ["claude-code", "opencode"])]
    harness: Option<String>,

    /// opencode: the description the subagent was spawned with. With a project,
    /// the text names the open track whose brief names it as its spawn.
    #[arg(long, requires = "harness")]
    role: Option<String>,

    #[command(flatten)]
    project: ProjectArgs,
}

#[derive(clap::Subcommand, Debug)]
enum BranchCmd {
    /// Every branch other than `main`, and how far ahead of it each is.
    List,
    /// Merge a branch into `main`. The branch is kept.
    Merge {
        /// The branch to merge.
        name: String,
    },
}

/// Which project a command acts for.
///
/// Flattened into each command that is scoped, so the name is spelled the same
/// everywhere and a hook can hand over the directory it was given without
/// working out the name itself.
#[derive(clap::Args, Debug, Default)]
struct ProjectArgs {
    /// Project name, as in the `/mcp/<project>` endpoint.
    #[arg(long, conflicts_with = "project_dir")]
    project: Option<String>,

    /// Derive the project from this directory instead of naming it.
    #[arg(long)]
    project_dir: Option<PathBuf>,
}

impl ProjectArgs {
    /// The project named or derived, if either was given.
    fn name(&self) -> anyhow::Result<Option<String>> {
        if let Some(name) = &self.project {
            return Ok(Some(project_name(name)?.to_string()));
        }
        match &self.project_dir {
            Some(dir) => Ok(Some(project_for(dir)?)),
            None => Ok(None),
        }
    }
}

/// What `vybelog watch` follows.
#[derive(clap::Args, Debug)]
struct WatchArgs {
    /// Resume after this cursor (the last `watch: cursor` line on stderr), or
    /// start from an RFC 3339 time. Default: now.
    #[arg(long)]
    since: Option<String>,

    #[command(flatten)]
    project: ProjectArgs,

    /// Only nodes this agent wrote: a role, its leading words, or an id, as
    /// `recall(query="by_agent")` matches them.
    #[arg(long)]
    agent: Option<String>,

    /// Only nodes of this kind.
    #[arg(long, value_parser = ["claim", "caveat", "decision", "question", "artifact"])]
    kind: Option<String>,

    /// Only nodes written under this track, as `recall(query="watch",
    /// track=...)` narrows.
    #[arg(long)]
    track: Option<String>,

    /// Seconds between looks.
    #[arg(long, default_value_t = 5)]
    interval: u64,

    /// Print what was written since the cursor, then exit.
    #[arg(long)]
    once: bool,
}

/// The project a directory maps to.
fn project_for(dir: &Path) -> anyhow::Result<String> {
    let dir = dir
        .canonicalize()
        .with_context(|| format!("resolving {}", dir.display()))?;
    project_of(&dir).with_context(|| format!("{} has no usable name", dir.display()))
}

/// Tag existing runs with a project.
///
/// A one-off for a graph that predates projects. Nodes written then were
/// produced by runs with no project, so a scoped read cannot see them; this
/// places them. It is the second mutation in an otherwise insert-only store
/// (closing a `Run` is the first), which is why it is a command a person runs
/// with a list they have looked at, and not something any write path does.
#[derive(clap::Args, Debug)]
struct TagProjectArgs {
    /// The project to tag with.
    #[arg(long)]
    project: String,

    /// File of node ids, one per line. Blank lines and `#` comments are skipped.
    #[arg(long)]
    ids_file: PathBuf,

    /// Count what would change, without changing it.
    #[arg(long)]
    dry_run: bool,
}

/// A briefing for a session starting cold.
///
/// Deliberately terse and hard-capped. This runs on every session start, so a
/// verbose version would tax every session forever — the same standing-cost
/// argument that keeps the tool schemas small.
#[derive(clap::Args, Debug)]
struct ContextArgs {
    /// Token budget for the whole briefing.
    #[arg(long, default_value_t = 400)]
    max_tokens: usize,

    /// Treat measurements with fewer than this many samples as thin.
    #[arg(long, default_value_t = 5)]
    weak_below: i64,

    /// Brief on this project only. Without it the briefing covers the whole
    /// graph, which on a machine with several projects is mostly other
    /// projects' business.
    #[command(flatten)]
    project: ProjectArgs,
}

/// Seed the graph from a git repository's commit messages.
#[derive(clap::Args, Debug)]
struct SeedArgs {
    /// Repository to read. Read-only: nothing is ever written to it.
    #[arg(long, default_value = ".")]
    repo: String,

    /// How many commits to read, newest first.
    #[arg(long, default_value_t = 200)]
    limit: usize,

    /// Only read commits reachable from this revision.
    #[arg(long, default_value = "HEAD")]
    rev: String,

    /// Also treat each subject line as a claim, and lift an `n=` prefix.
    ///
    /// Off by default: the graph records what was believed, and a parser that
    /// guesses would manufacture beliefs nobody asserted.
    #[arg(long)]
    infer: bool,

    /// Configuration name for claims whose commit does not name one.
    ///
    /// There is deliberately no built-in default. The model forbids a "general"
    /// escape hatch, so claims with no configuration are reported and skipped
    /// rather than filed under a fiction.
    #[arg(long)]
    config: Option<String>,

    /// Parse and print what would be written, without writing it.
    #[arg(long)]
    dry_run: bool,

    /// Apply the schema before seeding.
    #[arg(long)]
    migrate: bool,

    /// The project the seeded nodes belong to.
    #[command(flatten)]
    project: ProjectArgs,
}

/// Read commits via `git log`, using record separators that cannot occur in a
/// commit message.
///
/// Reads the raw message (`%B`) and splits it with
/// [`split_message`], which explains why `%s`/`%b` are not used.
fn read_commits(repo: &str, rev: &str, limit: usize) -> anyhow::Result<Vec<CommitRecord>> {
    const REC: &str = "\x1e";
    const FIELD: &str = "\x1f";
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args([
            "log",
            &format!("--max-count={limit}"),
            &format!("--format={REC}%H{FIELD}%B"),
            rev,
        ])
        .output()
        .with_context(|| format!("running git log in {repo}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        // A repository with no commits is the common first-run case, and git's
        // own message for it ("ambiguous argument 'HEAD'") sends the reader
        // looking for a typo in a revision they never typed.
        if stderr.contains("unknown revision") || stderr.contains("does not have any commits") {
            bail!(
                "{repo} has no commits yet, so there is nothing to seed from. Commit something \
                 first, or point --repo at a repository that has history."
            );
        }
        bail!("git log failed in {repo}: {}", stderr.trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .split(REC)
        .filter(|c| !c.trim().is_empty())
        .filter_map(|chunk| {
            let (sha, message) = chunk.split_once(FIELD)?;
            let (subject, body) = split_message(message);
            Some(CommitRecord {
                sha: sha.trim().to_string(),
                subject: subject.to_string(),
                body: body.to_string(),
            })
        })
        .collect())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let cli = Cli::parse();

    match cli.command {
        Cmd::Schema => {
            for stmt in vybelog_graph::schema::statements() {
                println!("{stmt}\n");
            }
            Ok(())
        }
        Cmd::Migrate => {
            // Setting up a graph should not require a repository to seed from.
            let store = GraphStore::connect_creating(&cli.dolt_url, "vybelog migrate").await?;
            store.migrate().await?;
            println!("schema applied to {}", cli.dolt_url);
            Ok(())
        }
        Cmd::Context(args) => context(&cli.dolt_url, args).await,
        Cmd::Seed(args) => seed(&cli.dolt_url, args).await,
        Cmd::ProjectName { dir } => {
            println!("{}", project_for(&dir)?);
            Ok(())
        }
        Cmd::Hook(HookCmd::PostCommit) => {
            post_commit(&cli.dolt_url).await;
            Ok(())
        }
        Cmd::Hook(HookCmd::SubagentContext(args))
            if args.harness.as_deref() == Some("opencode") =>
        {
            opencode_subagent_context(&cli.dolt_url, &args).await;
            Ok(())
        }
        Cmd::Hook(cmd) => {
            hook(cmd);
            Ok(())
        }
        Cmd::Branch(cmd) => branch(&cli.dolt_url, cmd).await,
        Cmd::TagProject(args) => tag_project(&cli.dolt_url, args).await,
        Cmd::Watch(args) => watch(&cli.dolt_url, args).await,
        Cmd::Lock(f) => vybelog_graph::cli::lock::main(&cli.dolt_url, f.args).await,
        Cmd::Running(f) => vybelog_graph::cli::running::main(&cli.dolt_url, f.args).await,
        Cmd::Tracks(f) => vybelog_graph::cli::tracks::tracks(&cli.dolt_url, f.args).await,
        Cmd::Resume(f) => vybelog_graph::cli::tracks::resume(&cli.dolt_url, f.args).await,
        Cmd::Pushes(f) => vybelog_graph::cli::pushes::main(&cli.dolt_url, f.args).await,
        Cmd::Owed(f) => vybelog_graph::cli::owed::main(&cli.dolt_url, f.args).await,
        Cmd::Route(f) => vybelog_graph::cli::route::main(&cli.dolt_url, f.args).await,
    }
}

/// Answer a hook: print its reply, or nothing.
///
/// Nothing is the answer to everything unexpected — input that is not JSON, an
/// event this was not written for, a field that is missing. A hook that prints
/// nothing leaves the session exactly as it was, and that is the only failure
/// a hook on every write may have. It never touches the database: `identity`
/// reads one small file beside the session transcript and notes in another
/// whether it found a role there, which is what `status` reports on.
fn hook(cmd: HookCmd) {
    let state = vybelog_graph::hook::state_file();
    if let HookCmd::Status = cmd {
        // The one hook command with no input: it reports on the others.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Some(line) = state.and_then(|s| vybelog_graph::hook::status(&s, now)) {
            println!("{line}");
        }
        return;
    }

    let mut input = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).is_err() {
        return;
    }
    let Ok(input) = serde_json::from_str::<serde_json::Value>(&input) else {
        return;
    };
    let reply = match cmd {
        HookCmd::Identity => vybelog_graph::hook::identity(&input, state.as_deref()),
        HookCmd::SubagentContext(_) => vybelog_graph::hook::subagent_context(&input),
        HookCmd::SubagentStop => {
            vybelog_graph::cli::on_subagent_stop(&input);
            None
        }
        // Both are answered in `main`, where the graph can be reached.
        HookCmd::PostCommit | HookCmd::Status => None,
    };
    if let Some(reply) = reply {
        println!("{reply}");
    }
}

/// `vybelog hook post-commit`: seed the commit a shell command just made
/// ([`vybelog_graph::hook::commit_repos`]), for Claude Code's hook and the
/// opencode plugin alike.
///
/// Prints nothing and fails open, as every hook does. Each repository is seeded
/// by this binary's own `seed --limit 1`, run apart with its output dropped and
/// cut off after 15 s, exactly as `hooks/vybelog-post-commit.sh` ran it: only the
/// commit just made, and only explicit trailers (strict mode).
async fn post_commit(dolt_url: &str) {
    let mut input = String::new();
    if std::io::Read::read_to_string(&mut std::io::stdin(), &mut input).is_err() {
        return;
    }
    let Ok(input) = serde_json::from_str::<serde_json::Value>(&input) else {
        return;
    };
    let env_dir = std::env::var_os("CLAUDE_PROJECT_DIR").map(PathBuf::from);
    let Some(found) =
        vybelog_graph::hook::commit_repos(&input, env_dir.as_deref(), std::time::SystemTime::now())
    else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    for repo in found.repos {
        let child = tokio::process::Command::new(&exe)
            .arg("--dolt-url")
            .arg(dolt_url)
            .args(["seed", "--limit", "1", "--repo"])
            .arg(&repo)
            .arg("--project-dir")
            .arg(&found.project_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .status();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(15), child).await;
    }
}

/// `vybelog hook subagent-context --harness opencode`: the opencode plugin's text
/// for a child session (docs/08 §3.3), as plain text.
///
/// With a role and a project it names the open track whose brief names that role
/// as its spawn. The lookup is given 300 ms to reach the graph and 2 s in all, and
/// a lookup that fails or runs out leaves the line out: the text is printed either
/// way.
async fn opencode_subagent_context(dolt_url: &str, args: &SubagentContextArgs) {
    let track = match (args.role.as_deref(), args.project.name().ok().flatten()) {
        (Some(role), Some(project)) => {
            let look = async {
                let store = GraphStore::connect_waiting(
                    dolt_url,
                    "vybelog hook subagent-context",
                    std::time::Duration::from_millis(300),
                )
                .await
                .ok()?;
                vybelog_graph::routing::track_of_description(&store, &Scope::project(project), role)
                    .await
                    .ok()
                    .flatten()
            };
            tokio::time::timeout(std::time::Duration::from_secs(2), look)
                .await
                .ok()
                .flatten()
        }
        _ => None,
    };
    println!(
        "{}",
        vybelog_graph::hook::opencode_subagent_text(track.as_ref().map(|t| t.as_str()))
    );
}

/// List branches or merge one.
async fn branch(dolt_url: &str, cmd: BranchCmd) -> anyhow::Result<()> {
    let store = GraphStore::connect(dolt_url, "vybelog branch").await?;
    match cmd {
        BranchCmd::List => {
            let branches = store.branches().await?;
            if branches.is_empty() {
                println!("no branches: everything is on main");
            }
            for b in branches {
                match b.ahead {
                    Some(0) => println!("{}  merged", b.name),
                    Some(n) => println!("{}  unmerged ({n} commits ahead of main)", b.name),
                    None => println!("{}  (not a branch this tool made)", b.name),
                }
            }
        }
        BranchCmd::Merge { name } => {
            let merged = store.merge_branch(&name).await?;
            println!(
                "merged {name} into main: {} nodes, {} edges",
                merged.nodes, merged.edges
            );
        }
    }
    Ok(())
}

/// Tag the runs behind a list of nodes with a project.
async fn tag_project(dolt_url: &str, args: TagProjectArgs) -> anyhow::Result<()> {
    let project = project_name(&args.project)?;
    let text = std::fs::read_to_string(&args.ids_file)
        .with_context(|| format!("reading {}", args.ids_file.display()))?;
    let mut ids = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        ids.push(NodeId::parse(line).with_context(|| format!("in {}", args.ids_file.display()))?);
    }

    let store = GraphStore::connect(dolt_url, "vybelog tag-project").await?;
    // Only runs with no project: a run is tagged once, and a node two
    // projects wrote keeps both through its two runs.
    let untagged = "SELECT r.id FROM `run` r WHERE r.project IS NULL AND EXISTS \
         (SELECT 1 FROM `edge` pb WHERE pb.etype = 'produced-by' AND pb.dst_id = r.id AND pb.src_id = ?)";
    // One transaction, so the whole tagging is one Dolt commit that can be
    // found in `dolt_log` and reverted as a unit.
    let mut tx = store.pool().begin().await?;
    // A set, because one run can stand behind several of the listed nodes and
    // a dry run, which tags nothing, would otherwise count it once for each.
    let mut runs = std::collections::HashSet::new();
    for id in &ids {
        let found: Vec<(String,)> = sqlx::query_as(untagged)
            .bind(id.as_str())
            .fetch_all(&mut *tx)
            .await?;
        runs.extend(found.iter().map(|(run,)| run.clone()));
        if args.dry_run {
            continue;
        }
        for (run,) in &found {
            sqlx::query("UPDATE `run` SET project = ? WHERE id = ? AND project IS NULL")
                .bind(project)
                .bind(run)
                .execute(&mut *tx)
                .await?;
        }
    }
    if args.dry_run {
        tx.rollback().await?;
    } else {
        tx.commit().await?;
    }
    let verb = if args.dry_run { "would tag" } else { "tagged" };
    println!(
        "{verb} {} runs behind {} nodes with project {project}",
        runs.len(),
        ids.len()
    );
    Ok(())
}

/// One briefing row, cut to a length a briefing can afford.
///
/// A row is a pointer here, not the content: it opens with the node's id, and
/// `recall(query="node")` returns the rest. Uncut, three rows of a thousand
/// characters each were twice the whole briefing's budget.
fn clip(row: &str) -> String {
    const MAX: usize = 280;
    let row = row.replace('\n', " ");
    if row.len() <= MAX {
        return row;
    }
    let mut cut = MAX;
    while !row.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{}…", &row[..cut])
}

/// Print what a session starting cold most needs to know.
///
/// Ordered by what actually bit in the motivating session: unresolved
/// contradictions first (two agents reached opposite conclusions and neither
/// noticed), then open questions, then measurements resting on a thin sample.
async fn context(dolt_url: &str, args: ContextArgs) -> anyhow::Result<()> {
    let store = GraphStore::connect(dolt_url, "vybelog context").await?;
    let scope = match args.project.name()? {
        Some(project) => Scope::project(project),
        None => Scope::all(),
    };
    // Split the budget across the three sections so one cannot crowd out the
    // others; a briefing that is all contradictions is not a briefing.
    let slice = Budget::new(args.max_tokens / 3);

    let contradictions = store.open_contradictions(&scope, slice).await?;
    if !contradictions.items.is_empty() {
        println!(
            "UNRESOLVED CONTRADICTIONS ({}):",
            contradictions.items.len()
        );
        for c in &contradictions.items {
            let cross = if c.cross_config {
                "  [different configurations]"
            } else {
                ""
            };
            println!(
                "  - {} <> {}{}",
                clip(&format!("[{}] {}", c.claim_a, c.text_a)),
                clip(&format!("[{}] {}", c.claim_b, c.text_b)),
                cross
            );
        }
        if let Some(note) = contradictions.note() {
            println!("  ({note})");
        }
        println!();
    }

    let questions = store.open_questions(&scope, slice).await?;
    if !questions.items.is_empty() {
        println!("OPEN QUESTIONS ({}):", questions.items.len());
        for q in &questions.items {
            println!("  - {}", clip(&q.summary()));
        }
        if let Some(note) = questions.note() {
            println!("  ({note})");
        }
        println!();
    }

    let thin = store
        .thin_measurements(args.weak_below, &scope, slice)
        .await?;
    if !thin.items.is_empty() {
        println!("MEASUREMENTS ON A THIN SAMPLE (n < {}):", args.weak_below);
        for c in &thin.items {
            println!("  - {}", clip(&c.summary()));
        }
        if let Some(note) = thin.note() {
            println!("  ({note})");
        }
        println!();
    }

    // The owed register's counts, one line, without git (docs/07 §7).
    let mut owed = false;
    if let Some(project) = scope.project_name() {
        let counts = store.owed_counts(project).await?;
        if counts.total() > 0 {
            owed = true;
            println!("OWED: {}: recall(query=\"owed\")", counts.line(project));
        }
    }
    if contradictions.items.is_empty()
        && questions.items.is_empty()
        && thin.items.is_empty()
        && !owed
    {
        println!("graph: nothing unresolved, no open questions, no thin measurements");
    }
    Ok(())
}

/// Print each node as it is written: one line on stdout per node, flushed,
/// so that a Claude Code Monitor turns each into a notification.
///
/// Everything else goes to stderr: where to resume (`watch: cursor ...`), and
/// the graph going away and coming back. An unreachable graph, at the start or
/// later, is waited out rather than fatal.
async fn watch(dolt_url: &str, args: WatchArgs) -> anyhow::Result<()> {
    use std::io::Write;
    use vybelog_graph::watch::{Followed, follow};
    use vybelog_graph::{Cursor, WatchFilter};

    let scope = match args.project.name()? {
        Some(project) => Scope::project(project),
        None => Scope::all(),
    };
    let track = match args
        .track
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    {
        Some(raw) => Some(vybelog_core::track::TrackName::parse(raw)?.to_string()),
        None => None,
    };
    let filter = WatchFilter {
        agent: args.agent,
        kind: args.kind,
        track,
    };
    let interval = std::time::Duration::from_secs(args.interval.max(1));
    let unreachable = |e: &dyn std::fmt::Display| {
        eprintln!("watch: the graph cannot be read ({e}); trying again every {interval:?}");
    };

    // Connecting, and placing the cursor, wait for the graph like any look.
    let (store, cursor) = loop {
        let started = async {
            // Wait for a connection no longer than a look's own interval (a
            // few seconds at least), so an outage is reported when it begins.
            let wait = interval.max(std::time::Duration::from_secs(3));
            let store = GraphStore::connect_waiting(dolt_url, "vybelog watch", wait).await?;
            let cursor = match args.since.as_deref() {
                None => store.watch_head().await?,
                Some(raw) => match raw.parse::<Cursor>() {
                    Ok(cursor) => cursor,
                    Err(e) => store.watch_from_time(raw).await.map_err(|_| e)?,
                },
            };
            Ok::<_, vybelog_graph::GraphError>((store, cursor))
        };
        match started.await {
            Ok(ready) => break ready,
            Err(e @ vybelog_graph::GraphError::Watch(_)) => return Err(e.into()),
            Err(e) if args.once => return Err(e.into()),
            Err(e) => unreachable(&e),
        }
        tokio::time::sleep(interval).await;
    };
    eprintln!("watch: from cursor {cursor}");

    if args.once {
        let mut cursor = cursor;
        let mut out = std::io::stdout().lock();
        loop {
            let page = store
                .watch(&cursor, &scope, &filter, Budget::new(20_000))
                .await?;
            for item in &page.items {
                writeln!(out, "{}", item.summary())?;
            }
            cursor = page.cursor;
            if !page.more {
                break;
            }
        }
        out.flush()?;
        eprintln!("watch: cursor {cursor}");
        return Ok(());
    }

    follow(&store, cursor, &scope, &filter, interval, |event| {
        match event {
            Followed::Node(item) => {
                let mut out = std::io::stdout().lock();
                writeln!(out, "{}", item.summary())?;
                out.flush()?;
            }
            Followed::Cursor(cursor) => eprintln!("watch: cursor {cursor}"),
            Followed::Unreachable(e) => unreachable(e),
            Followed::Reachable => eprintln!("watch: the graph can be read again"),
        }
        Ok(())
    })
    .await?;
    Ok(())
}

/// Read a repository's history and write what its commits asserted.
async fn seed(dolt_url: &str, args: SeedArgs) -> anyhow::Result<()> {
    let mode = if args.infer {
        Mode::Infer
    } else {
        Mode::Trailers
    };

    let commits = read_commits(&args.repo, &args.rev, args.limit)?;
    println!("read {} commits from {}", commits.len(), args.repo);

    let parsed: Vec<_> = commits
        .iter()
        .map(|c| (c, parse(c, mode)))
        .filter(|(_, p)| !p.is_empty())
        .collect();
    println!("{} commits assert something", parsed.len());

    if args.dry_run {
        for (commit, p) in &parsed {
            println!(
                "\n{} {}",
                &commit.sha[..commit.sha.len().min(8)],
                commit.subject
            );
            for c in &p.claims {
                let n = c
                    .confidence
                    .n
                    .map(|n| format!(" n={n}"))
                    .unwrap_or_default();
                println!("  claim ({}){}: {}", c.kind, n, c.text);
            }
            for (t, _) in &p.decisions {
                println!("  decision: {t}");
            }
            for q in &p.questions {
                println!("  question: {q}");
            }
            for raw in &p.owed_done {
                println!("  owed done: {raw}");
            }
            for o in &p.owed {
                println!("  owed: {}", o.text);
            }
            for l in &p.lifecycle {
                println!(
                    "  {} {} - {}",
                    l.edge,
                    l.target,
                    l.reason.as_deref().unwrap_or("(no reason)")
                );
            }
        }
        return Ok(());
    }

    // `--migrate` means "set this up", so it may create the database too.
    let store = if args.migrate {
        let store = GraphStore::connect_creating(dolt_url, "vybelog seed").await?;
        store.migrate().await?;
        store
    } else {
        GraphStore::connect(dolt_url, "vybelog seed").await?
    };

    let default_config = match &args.config {
        Some(name) => Some(
            store
                .put_config(&vybelog_core::nodes::Config {
                    name: name.clone(),
                    values: vec![],
                })
                .await?,
        ),
        None => None,
    };

    // One run for the whole seeding, so what it wrote is dated and belongs to
    // a project like anything written over MCP. Nothing to write, no run.
    let run = if parsed.is_empty() {
        None
    } else {
        let agent = store
            .put_agent(&Agent {
                name: "vybelog-seed".into(),
                capabilities: vec!["role:commit-seeder".into()],
            })
            .await?;
        let run = store
            .put_run(&Run {
                started: chrono::Utc::now().to_rfc3339(),
                ended: None,
                image: concat!("vybelog seed ", env!("CARGO_PKG_VERSION")).into(),
                host: host_name(),
                project: args.project.name()?,
                track: None,
                mark: None,
            })
            .await?;
        store.link(EdgeType::RanAs, &run, &agent, None).await?;
        Some(run)
    };

    let (mut claims, mut decisions, mut questions, mut skipped) =
        (0usize, 0usize, 0usize, Vec::new());
    // Where the commits were made, for a discharge to name (docs/07 §6.2).
    let place = commit_place(&args.repo);
    let project = args.project.name()?;
    let (mut discharged, mut recorded) = (Vec::new(), Vec::new());
    for (commit, p) in &parsed {
        let ing = store
            .ingest_commit(commit, p, default_config.as_ref(), run.as_ref())
            .await
            .with_context(|| format!("ingesting {}", commit.sha))?;
        claims += ing.claims.len();
        decisions += ing.decisions.len();
        questions += ing.questions.len();
        skipped.extend(ing.skipped);
        if let Some(artifact) = &ing.artifact {
            let owed = store
                .ingest_owed(
                    commit,
                    p,
                    artifact,
                    place.as_ref(),
                    project.as_deref(),
                    run.as_ref(),
                )
                .await
                .with_context(|| format!("owed trailers of {}", commit.sha))?;
            discharged.extend(owed.discharged);
            recorded.extend(owed.recorded);
            skipped.extend(owed.skipped);
        }
    }

    println!("wrote {claims} claims, {decisions} decisions, {questions} questions");
    if !discharged.is_empty() {
        println!("owed items done: {}", discharged.join(", "));
    }
    if !recorded.is_empty() {
        println!("owed items recorded: {}", recorded.join(", "));
    }
    if !skipped.is_empty() {
        println!("\n{} assertions skipped:", skipped.len());
        for s in skipped.iter().take(20) {
            println!("  - {s}");
        }
        if skipped.len() > 20 {
            println!("  ... and {} more", skipped.len() - 20);
        }
    }
    Ok(())
}

/// The top of the repository at `repo` and the branch checked out there, or
/// `None` when git cannot say (a detached head, or not a repository).
fn commit_place(repo: &str) -> Option<vybelog_graph::commits::CommitPlace> {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    Some(vybelog_graph::commits::CommitPlace {
        repo: git(&["rev-parse", "--show-toplevel"])?,
        branch: git(&["symbolic-ref", "--quiet", "--short", "HEAD"])?,
    })
}

/// This machine's hostname, for the `Run` record.
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "unknown-host".to_string())
}
