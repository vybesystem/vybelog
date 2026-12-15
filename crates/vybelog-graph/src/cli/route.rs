//! `vybelog route` (docs/06 §8).
//!
//! * `vybelog route --track T` prints the route of T's next step, as
//!   `recall(query="route")` does.
//! * `vybelog route outcome --track T --model M --verdict "..." --measure k=v`
//!   records how T's last step went, as `remember(kind="outcome")` does.
//! * `vybelog route seed` writes the first claim of every rule that has none.
//! * `vybelog route check` reads the project's table file and says what it holds.

use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args as ClapArgs, Parser, Subcommand};
use vybelog_core::track::TrackName;

use super::Args;
use crate::project::{project_name, project_of};
use crate::queries::Scope;
use crate::routing::TableRouter;
use crate::routing::table;
use crate::store::GraphStore;

#[derive(Parser, Debug)]
#[command(
    name = "vybelog route",
    about = "The model, effort and harness for a track's next step, and how steps went",
    args_conflicts_with_subcommands = true
)]
struct RouteArgs {
    #[command(flatten)]
    show: ShowArgs,

    #[command(subcommand)]
    cmd: Option<Sub>,
}

#[derive(ClapArgs, Debug)]
struct Common {
    /// Project name, as in the `/mcp/<project>` endpoint.
    #[arg(long, conflicts_with_all = ["project_dir", "all_projects"])]
    project: Option<String>,

    /// Derive the project from this directory (also the repository whose commits
    /// are read). Default: the current directory.
    #[arg(long, conflicts_with = "all_projects")]
    project_dir: Option<PathBuf>,

    /// Every project, not only this directory's.
    #[arg(long)]
    all_projects: bool,

    /// Where project tables are. Default: $VYBELOG_ROUTE_DIR, else ~/.config/vybelog/route.
    #[arg(long)]
    route_dir: Option<PathBuf>,
}

#[derive(ClapArgs, Debug)]
struct ShowArgs {
    /// The track whose next step to route.
    #[arg(long)]
    track: Option<String>,

    #[command(flatten)]
    common: Common,
}

#[derive(Subcommand, Debug)]
enum Sub {
    /// Record how a track's last step went.
    Outcome {
        /// The track.
        #[arg(long)]
        track: String,
        /// The model the step ran on.
        #[arg(long)]
        model: String,
        /// The harness it ran on.
        #[arg(long, default_value = "claude-code")]
        harness: String,
        /// Its effort.
        #[arg(long)]
        effort: Option<String>,
        /// A one-line verdict.
        #[arg(long)]
        verdict: String,
        /// A number, `metric=value` (steps, context_tokens, wall_min, exit_failures,
        /// review_rounds, defects); repeat for more.
        #[arg(long = "measure", value_name = "METRIC=VALUE")]
        measures: Vec<String>,
        /// The rule that routed it, where it is not the track's current one.
        #[arg(long)]
        rule: Option<String>,
        /// Who records it.
        #[arg(long, default_value = "vybelog-route-cli")]
        agent: String,
        #[command(flatten)]
        common: Common,
    },
    /// Write the first claim of every rule that has none.
    Seed {
        /// Who writes them.
        #[arg(long, default_value = "vybelog-route-cli")]
        agent: String,
        #[command(flatten)]
        common: Common,
    },
    /// Read the project's table file and say what it holds.
    Check {
        #[command(flatten)]
        common: Common,
    },
}

fn setup(c: &Common) -> anyhow::Result<(Scope, TableRouter)> {
    let dir = match &c.project_dir {
        Some(d) => d.clone(),
        None => std::env::current_dir()?,
    };
    let dir = dir.canonicalize()?;
    let scope = if c.all_projects {
        Scope::all()
    } else if let Some(name) = &c.project {
        Scope::project(project_name(name)?)
    } else {
        match project_of(&dir) {
            Some(p) => Scope::project(p),
            None => Scope::all(),
        }
    };
    let router = match &c.route_dir {
        Some(d) => TableRouter::with_dir(d),
        None => TableRouter::from_env(),
    };
    let repo = dir.clone();
    Ok((
        scope,
        router.with_repos(Arc::new(move |_| Some(repo.clone()))),
    ))
}

fn track(raw: &str) -> anyhow::Result<TrackName> {
    TrackName::parse(raw).map_err(|e| anyhow::anyhow!("{e}"))
}

/// The `route` subcommand.
pub async fn main(dolt_url: &str, args: Args) -> anyhow::Result<()> {
    // Help and a usage error leave as clap leaves them: help on stdout with
    // success, not as an error.
    let args = RouteArgs::try_parse_from(std::iter::once("vybelog route".to_string()).chain(args))
        .unwrap_or_else(|e| e.exit());
    match args.cmd {
        None => {
            let (scope, router) = setup(&args.show.common)?;
            let Some(raw) = args.show.track.as_deref() else {
                anyhow::bail!("pass --track: the track whose next step to route");
            };
            let t = track(raw)?;
            let store = GraphStore::connect(dolt_url, "vybelog route").await?;
            match router.route_track(&store, &scope, &t).await? {
                Some(r) => print!("{}", r.text(&t)),
                None => println!("track {t} has not been briefed, so there is no step to route."),
            }
        }
        Some(Sub::Outcome {
            track: raw,
            model,
            harness,
            effort,
            verdict,
            measures,
            rule,
            agent,
            common,
        }) => {
            let (scope, router) = setup(&common)?;
            let t = track(&raw)?;
            let mut m = std::collections::BTreeMap::new();
            for kv in &measures {
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| anyhow::anyhow!("--measure {kv:?}: write metric=value"))?;
                m.insert(k.trim().to_string(), v.trim().parse::<f64>()?);
            }
            let store = GraphStore::connect(dolt_url, "vybelog route outcome").await?;
            let (rec, rule) = router
                .record_outcome(
                    &store,
                    &scope,
                    &t,
                    &agent,
                    &harness,
                    &model,
                    effort.as_deref(),
                    &verdict,
                    &m,
                    rule.as_deref(),
                )
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            println!(
                "{} step of track {t} under {harness} / {model}{}; rule {rule}: {} now measures {} \
                 step(s), {} passed first time{}",
                rec.experiment,
                if rec.added_to_step { " (added to)" } else { "" },
                rec.claim,
                rec.n,
                rec.passed,
                rec.superseded
                    .map(|s| format!(" (supersedes {s})"))
                    .unwrap_or_default(),
            );
        }
        Some(Sub::Seed { agent, common }) => {
            let (scope, router) = setup(&common)?;
            let store = GraphStore::connect(dolt_url, "vybelog route seed").await?;
            for (id, claim) in router
                .seed_claims(&store, scope.project_name(), &agent)
                .await?
            {
                match claim {
                    Some(c) => println!("rule {id}: wrote {c}"),
                    None => println!("rule {id}: has a claim already"),
                }
            }
        }
        Some(Sub::Check { common }) => {
            let (scope, router) = setup(&common)?;
            let d = table::defaults();
            println!(
                "defaults version {}: {} rules ({})",
                d.version,
                d.rules.len(),
                d.rules
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            match router.project_table(scope.project_name())? {
                None => println!("no table of the project's own"),
                Some(t) => {
                    println!(
                        "project table version {}: {} rule(s){}",
                        t.version,
                        t.rules.len(),
                        t.pin
                            .map(|p| format!(
                                ", pinned to {} / {} except {}",
                                p.harness,
                                p.model,
                                if p.except.is_empty() {
                                    "nothing".to_string()
                                } else {
                                    p.except.join(", ")
                                }
                            ))
                            .unwrap_or_default()
                    );
                }
            }
        }
    }
    Ok(())
}
