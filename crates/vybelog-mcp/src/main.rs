//! `vybelog-mcp` — serve the graph memory over streamable HTTP on loopback.

#![deny(missing_docs)]

use std::net::SocketAddr;

use anyhow::{Context, Result, bail};
use clap::Parser;
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use tracing_subscriber::EnvFilter;
use vybelog_graph::GraphStore;
use vybelog_mcp::GraphServer;
use vybelog_mcp::registry::Registry;

/// One long-lived server, shared by every agent on the host.
#[derive(Debug, Parser)]
#[command(
    name = "vybelog-mcp",
    version,
    about = "MCP graph memory over streamable HTTP"
)]
struct Cli {
    /// Address to listen on. Loopback unless `--allow-remote` is given.
    #[arg(long, default_value = "127.0.0.1:8377")]
    bind: SocketAddr,

    /// Dolt (MySQL wire) URL of the graph database.
    #[arg(
        long,
        env = "VYBELOG_DOLT_URL",
        default_value = "mysql://root@127.0.0.1:3399/vybelog"
    )]
    dolt_url: String,

    /// Apply the schema before serving. Safe to repeat.
    #[arg(long)]
    migrate: bool,

    /// Identity a write is attributed to when its caller names none.
    ///
    /// One server is shared by every agent on the host, so it cannot know who
    /// is calling: a writer says so with `remember`'s `agent` argument, and
    /// that is what `recall(query="by_agent")` answers "what did the other
    /// agent conclude while I was busy?" from. This is only the
    /// fallback for a write that does not say.
    #[arg(long, env = "VYBELOG_AGENT_NAME", default_value = "vybelog-mcp")]
    agent_name: String,

    /// Permit a non-loopback bind address. See the refusal message for what you
    /// are taking on.
    #[arg(long)]
    allow_remote: bool,

    /// Where registered projects are read from, to place a write through the
    /// bare `/mcp` endpoint by the client's MCP roots. Defaults to
    /// `~/.claude.json`, where `scripts/register-project.sh` registers them.
    /// Read only.
    #[arg(long, env = "VYBELOG_REGISTRY")]
    registry: Option<std::path::PathBuf>,

    /// Refuse a write that would land in no project (through `/mcp`, from a
    /// client with no root in a registered project) instead of writing it
    /// with a warning. Off by default: sessions that use `/mcp` deliberately
    /// would be refused.
    #[arg(long, env = "VYBELOG_REFUSE_UNSCOPED_WRITES")]
    refuse_unscoped_writes: bool,
}

fn main() -> Result<()> {
    // A lock holder is this executable re-executed (docs/06 §5.3): it takes the
    // lock and waits, with no server, no logging and no runtime.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(vybelog_lock::hold::HOLDER_SUBCOMMAND) {
        std::process::exit(vybelog_lock::hold::run_holder(
            &args.next().unwrap_or_default(),
        ));
    }
    let runtime = tokio::runtime::Runtime::new().context("starting the async runtime")?;
    let served = runtime.block_on(serve());
    // Dropping a runtime waits for every blocking thread to return, and a
    // `hold` that waits for a lock sits on one for up to 45 s: the stop would
    // outlast the unit's `TimeoutStopSec` and end in SIGKILL. What is left on
    // a blocking thread is not waited for; a holder it started is a process
    // of its own and lives on.
    runtime.shutdown_timeout(SHUTDOWN_LEFTOVER);
    served
}

/// How long the threads still busy when serving has ended are given.
const SHUTDOWN_LEFTOVER: std::time::Duration = std::time::Duration::from_secs(1);

async fn serve() -> Result<()> {
    // Logs to stderr: stdout belongs to whatever supervises this process, and
    // an operator debugging a wedged server needs `RUST_LOG=debug` to work
    // without a rebuild.
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,vybelog_mcp=debug")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    // No cloud, and no authentication beyond loopback. There is no authentication in this server at all, so the bind address is
    // the entire access-control story — which is why widening it has to be a
    // deliberate flag rather than a config value someone copies.
    if !cli.bind.ip().is_loopback() && !cli.allow_remote {
        bail!(
            "refusing to bind {}: this server is loopback-only by design and has no authentication \
             whatsoever — anything that can reach the port can read and rewrite every belief in the \
             graph. Bind 127.0.0.1, or pass --allow-remote if you have put your own authenticating \
             proxy in front of it.",
            cli.bind
        );
    }

    // `--migrate` means "set this up", so it may create the database as well as
    // the tables. A fresh Dolt repository serves no databases at all, and
    // without this the first run fails with a bare "database not found" that
    // says nothing about what to do next. Matches `vybelog seed --migrate`.
    // The Dolt commit author, so `dolt_log` tells apart agents sharing a graph.
    let author = format!("vybelog-mcp/{}", cli.agent_name);
    let connect = async {
        if cli.migrate {
            GraphStore::connect_creating(&cli.dolt_url, &author).await
        } else {
            GraphStore::connect(&cli.dolt_url, &author).await
        }
    };
    let store = connect.await.with_context(|| {
        format!(
            "connecting to Dolt. Is `dolt sql-server` running, and does the database in the URL \
                 exist? Start one with ./scripts/dolt-bootstrap.sh start ({})",
            redact(&cli.dolt_url)
        )
    })?;

    if cli.migrate {
        store.migrate().await.context("applying the graph schema")?;
        tracing::info!("schema applied");
    }

    let mut config = StreamableHttpServerConfig::default();
    if cli.allow_remote {
        // `rmcp` validates the `Host` header against a loopback allowlist to
        // block DNS rebinding. That allowlist would reject every request once
        // the listener is remote, so widening the bind has to widen this too —
        // the operator has already accepted the consequence above.
        config = config.disable_allowed_hosts();
        tracing::warn!(bind = %cli.bind, "serving off-loopback with no authentication");
    }

    let mut server = GraphServer::new(store.clone(), cli.agent_name)
        .refusing_unscoped_writes(cli.refuse_unscoped_writes);
    // Locks and recorded processes. A server that cannot open its tier-0
    // directories still serves the graph; `hold` then has nothing to read.
    match vybelog_graph::machine::Tier0::from_env() {
        Ok(tier0) => server = server.with_tier0(std::sync::Arc::new(tier0)),
        Err(e) => tracing::warn!(error = %e, "tier-0 directories unavailable; hold is empty"),
    }
    // Routing (docs/06 §8): the rule table, with a project's repository found
    // through the registry so a step's commits can be read.
    let mut routing = vybelog_graph::routing::TableRouter::from_env();
    if let Some(path) = cli.registry.or_else(Registry::default_path) {
        tracing::info!(registry = %path.display(), "projects are read from");
        let registry = Registry::new(path.clone());
        routing = routing.with_repos(std::sync::Arc::new(move |project: &str| {
            Registry::new(path.clone())
                .projects()
                .into_iter()
                .find(|(_, name)| name == project)
                .map(|(dir, _)| dir)
        }));
        server = server.with_registry(registry);
    }
    server = server.with_router(std::sync::Arc::new(routing));
    let router = vybelog_mcp::router(store, server, config);

    let listener = tokio::net::TcpListener::bind(cli.bind)
        .await
        .with_context(|| format!("binding {}", cli.bind))?;
    tracing::info!(
        endpoint = %format!("http://{}/mcp", cli.bind),
        health = %format!("http://{}/health", cli.bind),
        "vybelog-mcp listening"
    );

    // SIGINT and SIGTERM (`systemctl stop`) both stop the server the same way:
    // stop accepting, let in-flight calls finish, then exit. Lock holder
    // processes are not this process's to end; the unit's `KillMode=process`
    // leaves them running, and nothing here signals them.
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    tokio::spawn(async move {
        wait_for_stop_signal().await;
        tracing::info!(grace = ?SHUTDOWN_GRACE, "shutting down");
        let _ = stop_tx.send(true);
    });
    let drained = {
        let mut stop = stop_rx.clone();
        async move {
            // Drain in-flight tool calls rather than cutting sessions mid-write.
            // The graph is append-only, so a half-written batch of links cannot
            // be rolled back by deleting anything.
            let _ = stop.wait_for(|stopped| *stopped).await;
        }
    };
    // Connect info lets a call find the harness process at the other end.
    let serving = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(drained);
    // A streaming call (a wait for an answer, an event stream) does not end by
    // itself, so the drain is given a bounded time, well under the unit's
    // `TimeoutStopSec`, and then the process exits.
    let mut stop = stop_rx;
    tokio::select! {
        served = serving => served.context("serving")?,
        () = async {
            let _ = stop.wait_for(|stopped| *stopped).await;
            tokio::time::sleep(SHUTDOWN_GRACE).await;
        } => tracing::warn!(
            grace = ?SHUTDOWN_GRACE,
            "calls still in flight when the grace period ended; exiting"
        ),
    }
    Ok(())
}

/// How long in-flight calls are given to finish after a stop signal. The unit's
/// `TimeoutStopSec` is 10 seconds, after which systemd kills the process.
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Return when the process is asked to stop: SIGINT or SIGTERM.
async fn wait_for_stop_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let term = signal(SignalKind::terminate());
    let int = signal(SignalKind::interrupt());
    match (term, int) {
        (Ok(mut term), Ok(mut int)) => {
            tokio::select! {
                _ = term.recv() => {}
                _ = int.recv() => {}
            }
        }
        (term, int) => {
            let why = term.err().or(int.err());
            tracing::error!(error = ?why, "cannot listen for shutdown signals");
            std::future::pending::<()>().await;
        }
    }
}

/// Strip any password from a URL before it reaches a log or an error message.
fn redact(url: &str) -> String {
    match (url.find("://"), url.find('@')) {
        (Some(scheme), Some(at)) if at > scheme + 3 => {
            format!("{}://***@{}", &url[..scheme], &url[at + 1..])
        }
        _ => url.to_owned(),
    }
}
