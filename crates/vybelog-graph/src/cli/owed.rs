//! `vybelog owed`: the owed register for the coordinator and for people
//! (docs/07 §4.2).
//!
//! Each write is one existing node or edge, written as the MCP tools write it:
//! an item is `record_owed`; taking is a `takes` edge from the track's brief;
//! a wait is a `waits-on` edge; done is a claim that supersedes the item, with
//! the commit in its configuration; closing is a decision that retracts it;
//! replacing is a `supersedes` from the new items; undoing voids the edge.
//! Every write has a run of its own, so it is dated and attributed.

use std::path::{Path, PathBuf};

use anyhow::{Context, anyhow, bail};
use clap::{Parser, Subcommand};
use vybelog_core::id::NodeId;
use vybelog_core::nodes::{
    Agent, Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Question, Run,
};
use vybelog_core::track::TrackName;
use vybelog_core::{ClaimKind, EdgeType, Register, RegisterId};

use super::Args;
use crate::budget::Budget;
use crate::graph::git;
use crate::owed::{OwedDraft, OwedQuery, OwedState};
use crate::project::{project_name, project_of};
use crate::queries::Scope;
use crate::store::GraphStore;

#[derive(Parser, Debug)]
#[command(
    name = "vybelog owed",
    about = "The owed register: work no running step will do"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
    /// The project (default: the one the working directory maps to).
    #[arg(long, global = true)]
    project: Option<String>,
    /// Write as this agent (default: `<user>-cli`).
    #[arg(long, global = true)]
    agent: Option<String>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// The items, one line each, newest first: by default those still owed.
    List {
        /// Words that must all appear in an item, and state words: open,
        /// waiting, taken, returned, done, unpushed, closed, replaced, all.
        words: Vec<String>,
        /// Only items in this area (a word of their areas).
        #[arg(long)]
        area: Option<String>,
        /// The items this track takes, left, or could reach by its areas.
        #[arg(long)]
        track: Option<String>,
        /// Reply budget in tokens.
        #[arg(long)]
        max_tokens: Option<usize>,
    },
    /// One item in full: its state, scope and text.
    Show {
        /// The item.
        item: String,
    },
    /// How many items are in each state.
    Counts,
    /// Import a register file, its ids kept (docs/07 §8).
    Import {
        /// The file.
        file: PathBuf,
        /// Report what would be written, and every row the rules cannot
        /// classify; write nothing.
        #[arg(long)]
        dry_run: bool,
        /// Area names: the repositories directly inside this directory.
        #[arg(long)]
        areas_from: Option<PathBuf>,
        /// Area names, separated by commas.
        #[arg(long, value_delimiter = ',')]
        areas: Vec<String>,
        /// What to do with rows the rules cannot classify: `open` imports
        /// them as open, flagged. Without it the import refuses.
        #[arg(long, value_parser = ["open"])]
        unclassified: Option<String>,
    },
    /// The whole register as Markdown, grouped by state, on stdout.
    Export {
        /// Markdown (the one format).
        #[arg(long)]
        markdown: bool,
        /// Do not ask git whether done items are pushed.
        #[arg(long)]
        no_git: bool,
    },
    /// Record an item; prints its OW-<n>.
    Add {
        /// What is owed.
        text: String,
        /// A repository or area it touches; repeat, or separate with commas.
        #[arg(long = "area")]
        areas: Vec<String>,
        /// Its trigger or condition ("with the next generator change").
        #[arg(long)]
        trigger: Option<String>,
        /// A question or owed item it waits on; repeatable.
        #[arg(long)]
        waits: Vec<String>,
        /// A node it came from; repeatable.
        #[arg(long)]
        source: Vec<String>,
        /// The track that left it, when one did.
        #[arg(long)]
        track: Option<String>,
    },
    /// The track's current brief takes the items.
    Take {
        /// The items, OW-<n>.
        #[arg(required = true)]
        items: Vec<String>,
        /// The track.
        #[arg(long)]
        track: String,
    },
    /// The item waits on a question or another item, or on a question put to
    /// the user now.
    Wait {
        /// The item.
        item: String,
        /// What it waits on: a question or an owed item.
        #[arg(long, conflicts_with = "ask", required_unless_present = "ask")]
        on: Option<String>,
        /// A question for the user, written now, that it waits on.
        #[arg(long)]
        ask: Option<String>,
    },
    /// The item is done: by a commit, or by a claim already written.
    Done {
        /// The item.
        item: String,
        /// The repository holding the commit.
        #[arg(long, requires = "commit")]
        repo: Option<PathBuf>,
        /// The commit that did it.
        #[arg(long, requires = "repo")]
        commit: Option<String>,
        /// The branch whose upstream decides pushed (default: the one checked out).
        #[arg(long, requires = "repo")]
        branch: Option<String>,
        /// A claim that already records the work.
        #[arg(long, conflicts_with_all = ["repo", "commit", "branch"])]
        claim: Option<String>,
        /// What was done.
        note: Option<String>,
    },
    /// The item is closed without a build: a decision, with its reason.
    Close {
        /// The item.
        item: String,
        /// Why.
        #[arg(long)]
        reason: String,
    },
    /// The items are replaced by others: merged into one, or split into several.
    Replace {
        /// The items replaced.
        #[arg(required = true)]
        items: Vec<String>,
        /// The items that replace them.
        #[arg(long, required = true, num_args = 1..)]
        by: Vec<String>,
        /// Why.
        #[arg(long)]
        reason: String,
    },
    /// Void a taking, a wait or a discharge recorded by mistake.
    Undo {
        /// The item.
        item: String,
        /// Which edges: `takes` into it, `waits-on` from it, or `discharge`
        /// (whatever done, closed or replaced it).
        #[arg(long, value_parser = ["takes", "waits-on", "discharge"])]
        edge: String,
        /// Why it was a mistake.
        #[arg(long)]
        reason: String,
    },
}

/// The `owed` subcommand.
pub async fn main(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("vybelog owed".to_owned()).chain(args)) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    let project = match &cli.project {
        Some(p) => project_name(p)?.to_owned(),
        None => {
            let cwd = std::env::current_dir()?.canonicalize()?;
            project_of(&cwd).with_context(|| {
                format!(
                    "{} has no usable project name: pass --project",
                    cwd.display()
                )
            })?
        }
    };
    let agent = cli.agent.clone().unwrap_or_else(|| {
        format!(
            "{}-cli",
            std::env::var("USER").unwrap_or_else(|_| "vybelog".into())
        )
    });
    let store = GraphStore::connect(dolt_url, "vybelog owed").await?;
    let w = Writer {
        store: &store,
        project: &project,
        agent: &agent,
    };
    match cli.cmd {
        Cmd::List {
            words,
            area,
            track,
            max_tokens,
        } => {
            let track = track
                .as_deref()
                .map(TrackName::parse)
                .transpose()
                .map_err(|e| anyhow!("--track: {e}"))?;
            let subject: Vec<String> = words.into_iter().chain(area).collect();
            let q = OwedQuery::parse(Some(&subject.join(" ")));
            let budget = max_tokens.map_or_else(Budget::default, Budget::new);
            print!(
                "{}",
                store
                    .owed_list_text(&project, &q, track.as_ref(), budget)
                    .await?
            );
            Ok(())
        }
        Cmd::Show { item } => {
            let (_, label) = w.item(&item).await?;
            let text = store
                .owed_show_text(&project, id_number(&label)?)
                .await?
                .unwrap_or_default();
            print!("{text}");
            Ok(())
        }
        Cmd::Counts => {
            println!("{}", store.owed_counts(&project).await?.line(&project));
            Ok(())
        }
        Cmd::Import {
            file,
            dry_run,
            areas_from,
            mut areas,
            unclassified,
        } => {
            let text = std::fs::read_to_string(&file)
                .with_context(|| format!("reading {}", file.display()))?;
            if let Some(dir) = areas_from {
                areas.extend(
                    crate::owed::import::areas_in(&dir)
                        .with_context(|| format!("reading {}", dir.display()))?,
                );
            }
            areas.retain(|a| !a.trim().is_empty());
            let opts = crate::owed::import::ImportOptions {
                project: project.clone(),
                file_name: file
                    .file_name()
                    .map_or_else(|| "register".into(), |f| f.to_string_lossy().into_owned()),
                areas,
                unclassified_open: unclassified.is_some(),
                dry_run,
            };
            let report = store.owed_import(&text, &opts).await?;
            if dry_run {
                println!("dry run: nothing written");
            }
            print!("{}", report.text());
            if report.refused.is_some() {
                bail!("the import was refused");
            }
            Ok(())
        }
        Cmd::Export {
            markdown: _,
            no_git,
        } => {
            print!("{}", store.owed_export_markdown(&project, !no_git).await?);
            Ok(())
        }
        Cmd::Add {
            text,
            areas,
            trigger,
            waits,
            source,
            track,
        } => w.add(text, areas, trigger, waits, source, track).await,
        Cmd::Take { items, track } => w.take(&items, &track).await,
        Cmd::Wait { item, on, ask } => w.wait(&item, on, ask).await,
        Cmd::Done {
            item,
            repo,
            commit,
            branch,
            claim,
            note,
        } => w.done(&item, repo, commit, branch, claim, note).await,
        Cmd::Close { item, reason } => w.close(&item, &reason).await,
        Cmd::Replace { items, by, reason } => w.replace(&items, &by, &reason).await,
        Cmd::Undo { item, edge, reason } => w.undo(&item, &edge, &reason).await,
    }
}

/// Who writes, where.
struct Writer<'a> {
    store: &'a GraphStore,
    project: &'a str,
    agent: &'a str,
}

impl Writer<'_> {
    /// `raw` as a node: `OW-<n>` of this project, or a node id.
    async fn resolve(&self, raw: &str) -> anyhow::Result<NodeId> {
        Ok(self.store.resolve_owed(Some(self.project), raw).await?)
    }

    /// `raw` as an owed item of this project: its node and its `OW-<n>`.
    async fn item(&self, raw: &str) -> anyhow::Result<(NodeId, String)> {
        let id = self.resolve(raw).await?;
        let n = self
            .store
            .owed_number(self.project, &id)
            .await?
            .ok_or_else(|| anyhow!("{raw} is not an owed item of project {}", self.project))?;
        Ok((id, RegisterId::new(Register::Owed, n).to_string()))
    }

    /// A run of this writer, in this project, and in `track` when given.
    async fn run(&self, track: Option<&str>) -> anyhow::Result<NodeId> {
        let agent = self
            .store
            .put_agent(&Agent {
                name: self.agent.to_owned(),
                capabilities: Vec::new(),
            })
            .await?;
        let run = self
            .store
            .put_run(&Run {
                started: chrono::Utc::now().to_rfc3339(),
                ended: None,
                image: concat!("vybelog owed ", env!("CARGO_PKG_VERSION")).into(),
                host: host_name(),
                project: Some(self.project.to_owned()),
                track: track.map(str::to_owned),
                mark: None,
            })
            .await?;
        self.store.link(EdgeType::RanAs, &run, &agent, None).await?;
        Ok(run)
    }

    /// Mark `id` as produced by a new run of this writer.
    async fn produced(&self, id: &NodeId, track: Option<&str>) -> anyhow::Result<()> {
        let run = self.run(track).await?;
        self.store
            .link(EdgeType::ProducedBy, id, &run, None)
            .await?;
        Ok(())
    }

    async fn add(
        &self,
        text: String,
        areas: Vec<String>,
        trigger: Option<String>,
        waits: Vec<String>,
        sources: Vec<String>,
        track: Option<String>,
    ) -> anyhow::Result<()> {
        if let Some(t) = &track {
            TrackName::parse(t).map_err(|e| anyhow!("--track: {e}"))?;
        }
        let draft = OwedDraft {
            text,
            areas: areas
                .iter()
                .flat_map(|a| a.split(','))
                .map(str::to_owned)
                .collect(),
            trigger,
            extra: Vec::new(),
        };
        let rec = self.store.record_owed(self.project, &draft).await?;
        self.produced(&rec.id, track.as_deref()).await?;
        let label = RegisterId::new(Register::Owed, rec.n);
        if rec.new {
            println!("{label}  {}  recorded in project {}", rec.id, self.project);
        } else {
            println!(
                "{label}  {}  already recorded in project {}: the same text and scope keep their id",
                rec.id, self.project
            );
        }
        for (etype, raw) in waits
            .iter()
            .map(|w| (EdgeType::WaitsOn, w))
            .chain(sources.iter().map(|s| (EdgeType::DerivedFrom, s)))
        {
            let to = self.resolve(raw).await?;
            self.store.link(etype, &rec.id, &to, None).await?;
            println!("  {label} --{etype}--> {raw}");
        }
        Ok(())
    }

    async fn take(&self, items: &[String], track: &str) -> anyhow::Result<()> {
        let name = TrackName::parse(track).map_err(|e| anyhow!("--track: {e}"))?;
        let notes = self
            .store
            .track_notes(&Scope::project(self.project.to_owned()), &name)
            .await?
            .ok_or_else(|| {
                anyhow!(
                    "no track {track} has been briefed in project {}",
                    self.project
                )
            })?;
        if !notes.open {
            bail!("track {track} is closed: a new brief reopens it, and can take the items");
        }
        let brief = notes
            .brief
            .ok_or_else(|| anyhow!("track {track} has no standing brief to take the items"))?;
        for raw in items {
            let (id, label) = self.item(raw).await?;
            self.store
                .link(EdgeType::Takes, &brief.id, &id, None)
                .await?;
            println!("{label}  taken by track {track} (brief {})", brief.id);
        }
        Ok(())
    }

    async fn wait(&self, raw: &str, on: Option<String>, ask: Option<String>) -> anyhow::Result<()> {
        let (id, label) = self.item(raw).await?;
        let target = match (on, ask) {
            (Some(on), _) => self.resolve(&on).await?,
            (None, Some(question)) => {
                let q = self
                    .store
                    .put_question(&Question { text: question })
                    .await?;
                self.produced(&q, None).await?;
                println!("{q}  question written");
                q
            }
            (None, None) => bail!("pass --on or --ask"),
        };
        self.store
            .link(EdgeType::WaitsOn, &id, &target, None)
            .await?;
        println!("{label}  waits on {target}");
        Ok(())
    }

    async fn done(
        &self,
        raw: &str,
        repo: Option<PathBuf>,
        commit: Option<String>,
        branch: Option<String>,
        claim: Option<String>,
        note: Option<String>,
    ) -> anyhow::Result<()> {
        let (id, label) = self.item(raw).await?;
        let note = note.unwrap_or_default();
        let reason = if note.trim().is_empty() {
            "done".to_owned()
        } else {
            format!("done: {}", note.trim())
        };
        let by = match (claim, repo, commit) {
            (Some(c), _, _) => self.resolve(&c).await?,
            (None, repo, commit) => {
                let mut values = Vec::new();
                let mut what = String::new();
                if let (Some(repo), Some(commit)) = (repo, commit) {
                    let (top, branch, commit) = check_commit(&repo, branch, &commit)?;
                    what = format!(" in {} {}", repo_name(&top), &commit[..commit.len().min(7)]);
                    values = vec![
                        ("repo".to_owned(), top),
                        ("branch".to_owned(), branch),
                        ("commit".to_owned(), commit),
                    ];
                }
                let config_id = self
                    .store
                    .put_config(&Config {
                        name: crate::owed::DONE_CONFIG.into(),
                        values,
                    })
                    .await?;
                let text = if note.trim().is_empty() {
                    format!("{label} done{what}")
                } else {
                    format!("{label} done{what}: {}", note.trim())
                };
                let c = self
                    .store
                    .put_claim(&Claim {
                        text,
                        kind: ClaimKind::Finding,
                        status: ClaimStatus::Active,
                        config_id,
                        confidence: Confidence::default(),
                    })
                    .await?;
                self.produced(&c, None).await?;
                c
            }
        };
        self.store
            .link(EdgeType::Supersedes, &by, &id, Some(&reason))
            .await?;
        println!("{label}  done by {by}");
        Ok(())
    }

    async fn close(&self, raw: &str, reason: &str) -> anyhow::Result<()> {
        let (id, label) = self.item(raw).await?;
        let reason = reason.trim();
        if reason.is_empty() {
            bail!("--reason is empty: a closing says why");
        }
        let d = self
            .store
            .put_decision(&Decision {
                text: format!("{label} closed without a build"),
                rationale: reason.to_owned(),
                status: DecisionStatus::Accepted,
            })
            .await?;
        self.produced(&d, None).await?;
        self.store
            .link(EdgeType::Retracts, &d, &id, Some(reason))
            .await?;
        println!("{label}  closed by {d}");
        Ok(())
    }

    async fn replace(&self, items: &[String], by: &[String], reason: &str) -> anyhow::Result<()> {
        let mut new = Vec::new();
        for raw in by {
            new.push(self.item(raw).await?);
        }
        for raw in items {
            let (id, label) = self.item(raw).await?;
            for (by_id, by_label) in &new {
                self.store
                    .link(EdgeType::Supersedes, by_id, &id, Some(reason))
                    .await?;
                println!("{label}  replaced by {by_label}");
            }
        }
        Ok(())
    }

    async fn undo(&self, raw: &str, edge: &str, reason: &str) -> anyhow::Result<()> {
        let (id, label) = self.item(raw).await?;
        // The standing edges of that kind, as (type, from, to).
        let (sql, outward) = match edge {
            "takes" => ("e.etype = 'takes' AND e.dst_id = ?", false),
            "waits-on" => ("e.etype = 'waits-on' AND e.src_id = ?", true),
            _ => (
                "e.etype IN ('supersedes', 'retracts') AND e.dst_id = ?",
                false,
            ),
        };
        let rows: Vec<(String, String, String)> = sqlx::query_as(&format!(
            "SELECT DISTINCT e.etype, e.src_id, e.dst_id FROM `edge` e \
               LEFT JOIN `edge_void` v ON v.edge_id = e.id \
              WHERE v.edge_id IS NULL AND {sql}"
        ))
        .bind(id.as_str())
        .fetch_all(self.store.pool())
        .await?;
        if rows.is_empty() {
            bail!("{label} has no standing {edge} to undo");
        }
        let run = self.run(None).await?;
        for (etype, src, dst) in rows {
            let etype: EdgeType = etype.parse()?;
            let (src, dst) = (NodeId::parse(&src)?, NodeId::parse(&dst)?);
            self.store
                .void_edges(etype, &src, &dst, reason, &run)
                .await?;
            let other = if outward { &dst } else { &src };
            println!(
                "{label}  voided {etype} {} {other}",
                if outward { "to" } else { "from" }
            );
        }
        let state = self
            .store
            .owed_item(self.project, id_number(&label)?, false)
            .await?
            .map(|i| i.state);
        if let Some(s) = state {
            println!("{label}  now {}", state_word(&s));
        }
        Ok(())
    }
}

/// `n` of `OW-<n>`.
fn id_number(label: &str) -> anyhow::Result<u32> {
    RegisterId::parse(label)
        .map(|r| r.n)
        .ok_or_else(|| anyhow!("{label} is not an owed id"))
}

/// The state's word, and the track for one on a track or returned.
fn state_word(s: &OwedState) -> String {
    match s {
        OwedState::OnTrack { tracks } => format!("on track {}", tracks.join(", ")),
        OwedState::Returned { track } => format!("open, returned by {track}"),
        other => other.word().to_owned(),
    }
}

/// The repository's top, the branch (the given one, or the one checked out)
/// and the full commit, as git reads them; refused when git cannot.
fn check_commit(
    repo: &Path,
    branch: Option<String>,
    commit: &str,
) -> anyhow::Result<(String, String, String)> {
    let branch = match branch {
        Some(b) => b,
        None => {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
                .output()
                .context("running git")?;
            if !out.status.success() {
                bail!(
                    "{} has no branch checked out: pass --branch",
                    repo.display()
                );
            }
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        }
    };
    let checked = git::check(repo, &branch, commit).map_err(|e| anyhow!(e))?;
    Ok((checked.top, branch, checked.commit))
}

/// A repository's name: its directory's.
fn repo_name(top: &str) -> String {
    crate::pushes::repo_name(Path::new(top))
}

/// This machine's hostname, for the run record.
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "unknown-host".to_string())
}
