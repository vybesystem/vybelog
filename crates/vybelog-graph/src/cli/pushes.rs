//! `vybelog pushes [--track T] [--max-tokens N]` (docs/06 §7).
//!
//! Prints what `recall(query="pushes")` returns. Reads git, never writes it.

use clap::Parser;
use vybelog_core::track::TrackName;

use super::Args;
use crate::budget::Budget;
use crate::queries::Scope;
use crate::store::GraphStore;

#[derive(Parser, Debug)]
#[command(
    name = "vybelog pushes",
    about = "Ready-to-push entries not yet on their upstream, in a safe order"
)]
struct Cli {
    /// Only this track's entries.
    #[arg(long)]
    track: Option<String>,
    /// Only this project's entries (default: every project).
    #[arg(long)]
    project: Option<String>,
    /// Reply budget in tokens.
    #[arg(long)]
    max_tokens: Option<usize>,
}

/// The `pushes` subcommand.
pub async fn main(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    let cli = match Cli::try_parse_from(std::iter::once("vybelog pushes".to_owned()).chain(args)) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
    let track = cli
        .track
        .as_deref()
        .map(TrackName::parse)
        .transpose()
        .map_err(|e| anyhow::anyhow!("--track: {e}"))?;
    let scope = cli.project.map_or_else(Scope::all, Scope::project);
    let budget = cli.max_tokens.map_or_else(Budget::default, Budget::new);
    let store = GraphStore::connect(dolt_url, "vybelog pushes").await?;
    let report = store.push_report(&scope, track.as_ref(), budget).await?;
    print!("{}", crate::pushes::render(&report, track.as_ref()));
    Ok(())
}
