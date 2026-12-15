//! `vybelog tracks` and `vybelog resume` (docs/06 §3 and §4).

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use vybelog_core::track::TrackName;

use super::Args;
use crate::budget::Budget;
use crate::machine::{Machine, NoMachine, Tier0};
use crate::project::{project_name, project_of};
use crate::queries::Scope;
use crate::store::GraphStore;

/// `vybelog tracks`: the open tracks, or one track's history.
#[derive(Parser, Debug)]
#[command(
    name = "vybelog tracks",
    about = "Open tracks, or one track's briefs and handoffs"
)]
struct TracksArgs {
    /// Show this track's history instead of the open tracks.
    #[arg(long)]
    track: Option<String>,

    /// Project name, as in the `/mcp/<project>` endpoint.
    #[arg(long, conflicts_with_all = ["project_dir", "all_projects"])]
    project: Option<String>,

    /// Derive the project from this directory. Default: the current directory.
    #[arg(long, conflicts_with = "all_projects")]
    project_dir: Option<PathBuf>,

    /// Every project, not only this directory's.
    #[arg(long)]
    all_projects: bool,

    /// Token cap on the output.
    #[arg(long, default_value_t = 1500)]
    max_tokens: usize,
}

/// The `tracks` subcommand.
pub async fn tracks(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    let args =
        TracksArgs::try_parse_from(std::iter::once("vybelog tracks".to_string()).chain(args))
            .unwrap_or_else(|e| e.exit());
    let scope = scope_of(args.all_projects, args.project.as_deref(), args.project_dir)?;
    let track = args
        .track
        .as_deref()
        .map(TrackName::parse)
        .transpose()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let store = GraphStore::connect(dolt_url, "vybelog tracks").await?;
    let tier0 = Tier0::from_env().ok();
    let machine: Arc<dyn Machine> = match tier0 {
        Some(t) => Arc::new(t),
        None => Arc::new(NoMachine),
    };
    let text = crate::tracks::tracks_text(
        &store,
        &scope,
        track.as_ref(),
        &machine,
        Budget::new(args.max_tokens),
    )
    .await?;
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    Ok(())
}

/// The scope a command reads: every project, a named one, or the one a
/// directory (default: the current) belongs to.
fn scope_of(
    all_projects: bool,
    project: Option<&str>,
    project_dir: Option<PathBuf>,
) -> anyhow::Result<Scope> {
    if all_projects {
        return Ok(Scope::all());
    }
    if let Some(name) = project {
        return Ok(Scope::project(project_name(name)?));
    }
    let dir = match project_dir {
        Some(d) => d,
        None => std::env::current_dir()?,
    };
    let dir = dir.canonicalize()?;
    Ok(match project_of(&dir) {
        Some(p) => Scope::project(p),
        None => Scope::all(),
    })
}

/// `vybelog resume`: where to start on a track.
#[derive(Parser, Debug)]
#[command(
    name = "vybelog resume",
    about = "A track's brief, latest handoff, open questions, locks and processes, in one bounded read"
)]
struct ResumeArgs {
    /// The track. Without one, the open tracks are listed.
    #[arg(long)]
    track: Option<String>,

    /// Project name, as in the `/mcp/<project>` endpoint.
    #[arg(long, conflicts_with_all = ["project_dir", "all_projects"])]
    project: Option<String>,

    /// Derive the project from this directory. Default: the current directory.
    #[arg(long, conflicts_with = "all_projects")]
    project_dir: Option<PathBuf>,

    /// Every project, not only this directory's.
    #[arg(long)]
    all_projects: bool,

    /// Token cap on the output, 1,000 to 8,000.
    #[arg(long, default_value_t = 4000)]
    max_tokens: usize,
}

/// The `resume` subcommand: `recall(query="resume")` for a shell.
pub async fn resume(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    let args =
        ResumeArgs::try_parse_from(std::iter::once("vybelog resume".to_string()).chain(args))
            .unwrap_or_else(|e| e.exit());
    let scope = scope_of(
        args.all_projects,
        args.project.as_deref(),
        args.project_dir.clone(),
    )?;
    let track = args
        .track
        .as_deref()
        .map(TrackName::parse)
        .transpose()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let budget = Budget::new(args.max_tokens.clamp(1_000, 8_000));
    let store = GraphStore::connect(dolt_url, "vybelog resume").await?;
    let tier0 = Tier0::from_env().ok();
    let machine: Arc<dyn Machine> = match tier0 {
        Some(t) => Arc::new(t),
        None => Arc::new(NoMachine),
    };
    // The route line of the header, as the MCP `resume` shows it: the table
    // router, reading commits in the directory the command is run for.
    let repo = match &args.project_dir {
        Some(d) => d.clone(),
        None => std::env::current_dir()?,
    };
    let router = crate::routing::TableRouter::from_env()
        .with_repos(std::sync::Arc::new(move |_| Some(repo.clone())));
    let text = match &track {
        Some(t) => {
            crate::resume::resume(&store, &scope, t, &machine, Some(&router), budget).await?
        }
        None => crate::tracks::tracks_text(&store, &scope, None, &machine, budget).await?,
    };
    print!("{text}");
    if !text.ends_with('\n') {
        println!();
    }
    Ok(())
}
