//! The five tools.
//!
//! Every tool's name, description and JSON schema sits in the context of every
//! session that loads it, on every request, so the surface is kept small: three
//! verbs on the graph, a fourth that had to be reachable from where the work
//! happens, and the machine state beside the graph:
//!
//! | tool | verb |
//! |---|---|
//! | `remember` | write a node, with its configuration and its links |
//! | `recall`   | run one of the reads, selected by a `query` enum |
//! | `link`     | assert an edge, with the reason |
//! | `branch`   | merge a round's branch into main, or list branches |
//! | `hold`     | machine state beside the graph: locks, and the processes left running |
//!
//! `hold` is docs/06 §2.5's fifth tool. The kinds, queries and actions that
//! docs/06 adds to the other four are served by one function each in `mcp/`.
//!
//! `branch` is the one addition since the surface was fixed at three, and
//! `docs/01-schema-and-tools.md` §4.1 carries its justification and its
//! measured cost. In short: an orchestrator's shell is sandboxed off loopback,
//! so a merge that exists only as a CLI command is a merge nobody runs, and
//! findings left on an unmerged branch are worse than no branches.
//!
//! ## Which failures come back on which channel
//!
//! `rmcp` draws a line that matters here. A protocol error (`Err(ErrorData)`)
//! is rendered opaquely by MCP clients — "tool result missing due to internal
//! error" — so its message does **not** reliably reach the model. A tool-level
//! error (`Ok(CallToolResult::error(..))`) is rendered as content, so it does.
//!
//! These rejections have to *teach*. A claim refused for want of a
//! configuration must say that the same experiment gave opposite answers under
//! two estimator configurations, or the model learns only that the call failed
//! and retries it unchanged. Hence [`Refusal`]:
//!
//! * **`Refusal::Content`** — no configuration, illegal endpoint, missing
//!   reason, unknown node, malformed id, a value too long for its column, a
//!   branch that will not merge. Returned as tool content carrying the
//!   `GraphError`/`VocabError` message verbatim, because those messages were
//!   written to explain the rule rather than to name it.
//! * **`Refusal::Protocol`** — `recall` without the companion parameter its
//!   `query` requires: `invalid_params`, which is what `-32602` means, and a
//!   database fault: `internal_error`, which the caller cannot act on.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::http::request::Parts;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerInfo};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use vybelog_core::EdgeType;
use vybelog_core::id::NodeId;
use vybelog_core::node::{ClaimKind, NodeType};
use vybelog_core::nodes::{
    Claim, ClaimStatus, Confidence, Config, Decision, DecisionStatus, Question, RunMark,
};
use vybelog_graph::machine::{Machine, NoMachine, Tier0};
use vybelog_graph::project::project_name;
use vybelog_graph::routing::Router;
use vybelog_graph::{Budget, Cursor, GraphError, GraphStore, Scope, WatchFilter};

use crate::caller::{Bindings, Caller, Offered};
use crate::clock;
use crate::mcp::{self, Env};
use crate::registry::{self, Registry};
use crate::render;
use crate::tools::{
    BranchAction, BranchRequest, HoldRequest, LinkRequest, LinkSpec, Query, RecallRequest,
    RememberRequest, Remembered,
};

/// What a model is told about this server once, at `initialize`.
///
/// Standing context like the tool descriptions, so it earns its length the same
/// way. It used to describe the data model and leave the working practice to be
/// discovered, and what was discovered then had to be retold: orchestrators
/// pasted "how to use the graph" into the prompt of nearly every subagent they
/// spawned. So this states the practice — when to read, what to write, how to
/// hand work over — which is the part no JSON schema can express, and which
/// nobody should have to type.
const INSTRUCTIONS: &str = "\
Shared, durable memory for every agent on this project: what was decided, what was found, what \
is still open, and what replaced what.

Before starting work, see what is already settled: recall(query=\"believe\", subject=...) \
searches claims, decisions and open questions. Given a node id (dec-, clm-, qst-), read it with \
recall(query=\"node\"). To hand work to another agent, record the decision or question and give \
it the id rather than a copy of the text; what it finds comes back as nodes you read the same way. \
An agent that cannot message its coordinator writes its question, carries on, and calls \
recall(query=\"await_answer\") before relying on its own recommendation; a coordinator follows \
new nodes with recall(query=\"watch\") or `vybelog watch`, and answers with an `answers` link.

Record what someone else will need and could not cheaply rederive: a decision with its \
rationale, a finding as a claim under the configuration it holds for (repository, branch, \
commit), an unknown as a question. Open each with its point in one sentence of at most 25 words, \
a question with its ask: lists and notices show people only the first line. Nothing is deleted: \
when something changes, write the new node and link it `supersedes` the old one, with the reason.

Writes are attributed for you. A subagent's role is the description you spawn it with, so give \
each a short one that says what it is for; recall(query=\"by_agent\", agent=<that description, \
its leading words, or the id its spawn returned>) then lists what it concluded. Writes are tagged \
with this project, and reads list this project's nodes unless `all_projects` is set; a node id \
resolves from anywhere.

The server records when each node was written, and reads show it. Do not write clock times into \
the text (\"until 01:45\", \"at 05:49 UTC\"): yours is a guess, and a wrong time read as fact \
misleads. Say how long, or cite the node. Cite a node id only from the write that returned it.

Work comes in tracks. An agent given a track calls recall(query=\"resume\", track=...) first, and \
ends its step with remember(kind=\"handoff\", track=...): what is done, the commits, the very next \
action under a `## next` line, and what it leaves running; each handoff replaces the last. Take a shared machine resource \
with hold(action=\"acquire\"), or `vybelog lock run --lock <name> -- <command>` for one command; \
a lock is released when you end.

Hold `heavy` or a `cpu` grant for one CPU-heavy step (a build, a suite, an e2e pass) and release it \
the moment the step ends; queue again for the next. A step that is one command takes it with \
`vybelog lock run --lock heavy -- <command>` (or `--lock cpu=2..8`), which ends with the command. A \
stack, a cluster or guests kept up between steps need neither: register them with \
hold(action=\"register\"). Only a timed run that needs a quiet machine holds `heavy` across its \
whole stretch. While you hold one, every call here says so.

Owed work, a gap or stopgap that no running step will do, is recorded with remember(kind=\"owed\"), \
its text opening with what to do in at most 20 words; it returns its id OW-<n>. An OW id works \
wherever a node id does, and recall(query=\"owed\") lists the project's items. A claim that supersedes an item records it done (name the commit in \
config_values repo, branch and commit), a decision that retracts it closes it, and a new owed item \
that supersedes it replaces it. A track's brief takes an item with a `takes` link; an item waits on \
a question or another item with a `waits-on` link. Void a link to undo it.";

/// The MCP server.
///
/// Cheap to build and to clone: `GraphStore` wraps a connection pool.
/// `StreamableHttpService` calls the factory once per session on a legacy
/// client and once per *request* on a current one, since the protocol dropped
/// sessions (SEP-2567), so nothing a write needs may live here across calls.
#[derive(Clone)]
pub struct GraphServer {
    store: GraphStore,
    tool_router: ToolRouter<GraphServer>,
    /// Identity a write is attributed to when the caller names none.
    agent_name: String,
    /// Where a write through the bare `/mcp` endpoint finds its project from
    /// the client's roots. `None` derives nothing.
    registry: Option<Registry>,
    /// Refuse a write that lands in no project, rather than warn.
    refuse_unscoped: bool,
    /// Locks and recorded processes, for reads. Nothing, until the server is
    /// given its tier-0 directories.
    machine: Arc<dyn Machine>,
    /// The tier-0 directories themselves, for the writes that need them.
    tier0: Option<Arc<Tier0>>,
    /// The router; none until one is set.
    router: Option<Arc<dyn Router>>,
    /// Tracks callers bound themselves to. The server is rebuilt per request,
    /// so this is shared, not owned.
    bindings: Arc<Bindings>,
}

/// What one call resolved: where it acts, who it is, and what it can see.
struct Resolved {
    store: GraphStore,
    caller: Caller,
    scope: Scope,
    project: Option<String>,
}

#[tool_router]
impl GraphServer {
    /// What the JSON API shares with the tools (docs/08 §4.1): the store, the
    /// bindings `resume` makes, and the name an unnamed write is given.
    pub(crate) fn api_state(&self) -> crate::api::ApiState {
        crate::api::ApiState::new(
            self.clone(),
            self.store.clone(),
            Arc::clone(&self.bindings),
            &self.agent_name,
            self.tier0.clone(),
        )
    }

    /// Wrap a connected store. Writes that name no `agent` are attributed to
    /// `agent_name`.
    pub fn new(store: GraphStore, agent_name: impl Into<String>) -> Self {
        GraphServer {
            store,
            tool_router: Self::tool_router(),
            agent_name: agent_name.into(),
            registry: None,
            refuse_unscoped: false,
            machine: Arc::new(NoMachine),
            tier0: None,
            router: None,
            bindings: Arc::new(Bindings::default()),
        }
    }

    /// Read locks and processes from the machine's tier-0 directories.
    pub fn with_tier0(mut self, tier0: Arc<Tier0>) -> Self {
        self.machine = tier0.clone();
        self.tier0 = Some(tier0);
        self
    }

    /// Read locks and processes from `machine`, for tests.
    pub fn with_machine(mut self, machine: Arc<dyn Machine>) -> Self {
        self.machine = machine;
        self
    }

    /// Route with `router`.
    pub fn with_router(mut self, router: Arc<dyn Router>) -> Self {
        self.router = Some(router);
        self
    }

    /// What a part's function sees of this call.
    fn env<'a>(&'a self, r: &'a Resolved, budget: Budget) -> Env<'a> {
        Env {
            store: &r.store,
            caller: &r.caller,
            scope: &r.scope,
            project: r.project.as_deref(),
            machine: &self.machine,
            tier0: self.tier0.as_deref(),
            registry: self.registry.as_ref(),
            router: self.router.as_deref(),
            bindings: &self.bindings,
            server_agent: &self.agent_name,
            budget,
        }
    }

    /// Resolve the caller of a call (docs/06 §2.3). A write offers the opencode
    /// session its request names (docs/08 §3.2); a read does not, and stays
    /// anonymous unless it names itself.
    async fn resolve_caller(
        &self,
        call: &Call<'_>,
        agent: Option<&str>,
        track: Option<&str>,
        scope: &Scope,
        write: bool,
    ) -> Result<Caller, Refusal> {
        let offered = Offered {
            agent,
            track,
            parts: call.parts,
            session: if write { call.session() } else { None },
            server_agent: &self.agent_name,
        };
        Caller::resolve(offered, &self.store, scope, &self.bindings)
            .await
            .map_err(Refusal::content)
    }

    /// The lines a call of a track agent starts with while a directive to its
    /// track stands (docs/06 §9.2). Empty for a caller in no track, and when
    /// anything about the lookup fails: a missing notice is not a failed call.
    ///
    /// Takes the caller the call already resolved: resolving it again would
    /// pay the role lookup a second time.
    async fn lead_for(&self, caller: &Caller, scope: &Scope) -> String {
        let holding = self.holding_lines(caller).await;
        let directives = match &caller.track {
            Some(t) => mcp::directive::lines_for(&self.store, scope, t).await,
            None => String::new(),
        };
        format!("{holding}{directives}")
    }

    /// The line a call starts with while its caller holds `heavy` or a `cpu` grant
    /// ([`mcp::hold::reminder_lines`]): the rule that they are released between steps,
    /// put where the agent acts. Empty without tier-0 directories, for a caller that
    /// names no agent, and when the read fails.
    async fn holding_lines(&self, caller: &Caller) -> String {
        let Some(tier0) = self.tier0.clone() else {
            return String::new();
        };
        if caller.agent == self.agent_name {
            return String::new();
        }
        let agent = caller.agent.clone();
        let harness = caller.harness.as_ref().map(|h| h.pid);
        tokio::task::spawn_blocking(move || mcp::hold::reminder_lines(&tier0, &agent, harness))
            .await
            .unwrap_or_default()
    }

    /// [`Self::lead_for`] for a call that has not resolved its caller.
    async fn standing_lines(
        &self,
        call: &Call<'_>,
        agent: Option<&str>,
        track: Option<&str>,
    ) -> String {
        let scope = match call.project() {
            Ok(Some(project)) => Scope::project(project),
            _ => Scope::all(),
        };
        // Only `link` asks for these lines, and a `link` is a write.
        let Ok(caller) = self.resolve_caller(call, agent, track, &scope, true).await else {
            return String::new();
        };
        self.lead_for(&caller, &scope).await
    }

    /// Derive the project of a write through `/mcp` from the client's roots,
    /// as `registry` registers directories.
    pub fn with_registry(mut self, registry: Registry) -> Self {
        self.registry = Some(registry);
        self
    }

    /// Refuse a write that would land in no project, instead of writing it
    /// with a warning. Off by default: sessions that use the machine-wide
    /// `/mcp` deliberately would otherwise be refused.
    pub fn refusing_unscoped_writes(mut self, refuse: bool) -> Self {
        self.refuse_unscoped = refuse;
        self
    }

    /// The tool manifest, exactly as a client receives it in `tools/list`.
    ///
    /// Exposed so the standing context cost of this server can be asserted in a
    /// test rather than assumed. The tool surface is
    /// paid for on every request of every session; a number nobody checks drifts.
    pub fn tool_manifest() -> Vec<rmcp::model::Tool> {
        Self::tool_router().list_all()
    }

    /// The instructions every session receives, exactly as `initialize` sends
    /// them.
    ///
    /// Exposed for the documentation's snapshot (`tests/tools_snapshot.rs`): a
    /// copy of this text made by hand would stop being what agents are told the
    /// first time it changed.
    pub fn instructions() -> &'static str {
        INSTRUCTIONS
    }

    /// Attach `produced-by` to a freshly written node, creating the `Run` it
    /// points at and that run's `ran-as` edge.
    ///
    /// Provenance is automatic rather than something the model assembles. The
    /// model requires the chain `Claim --produced-by--> Run --ran-as--> Agent`, and a
    /// chain the model has to remember to build is a chain that will be missing
    /// exactly when it matters — which is what made "what did the other agent
    /// conclude while I was busy?" unanswerable in the motivating session.
    ///
    /// One run per write. A run was meant to be a session, but the transport no
    /// longer has sessions to key it on, and keying it on one anyway produced a
    /// run per write regardless, all of them under this server's own name. So
    /// the write is the unit and it carries what the session would have: when
    /// (`started`), for which project, and as whom — the `agent` the caller
    /// gave, which is the only place a subagent's identity can come from.
    ///
    /// Failure is non-fatal: a claim without provenance is still worth far more
    /// than a refused write.
    pub(crate) async fn record_provenance(
        &self,
        store: &GraphStore,
        id: &NodeId,
        agent: &str,
        project: Option<&str>,
        track: Option<&str>,
        mark: Option<RunMark>,
    ) -> Option<String> {
        let written = async {
            let run = new_run(store, agent, project, track, mark).await?;
            store.link(EdgeType::ProducedBy, id, &run, None).await?;
            Ok::<_, GraphError>(run)
        };
        match written.await {
            Ok(run) => Some(format!("  produced-by {run} ({agent})\n")),
            Err(e) => {
                tracing::warn!("could not record provenance for {id}: {e}");
                None
            }
        }
    }

    #[tool(
        description = "Write a claim, caveat, decision or question into the graph, and optionally \
                       link it. A claim or caveat MUST name the configuration it holds under — \
                       `config_id` for an existing one, or `config_name` plus `config_values` to \
                       create one — because the same experiment gives opposite answers under \
                       different configurations. Confidence (`n`, `sigma`, `method`) is stored as \
                       columns so it stays queryable; prose does not. When it was written is \
                       recorded for you: keep clock times out of the text. Returns the new node id."
    )]
    async fn remember(
        &self,
        Parameters(req): Parameters<RememberRequest>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        self.remember_in(req, &Call::mcp(&ctx)).await
    }

    #[tool(
        description = "Read the graph. `query` selects one of sixteen reads, each taking its own \
                       companion parameter. Output is capped by `max_tokens`; when anything is \
                       withheld the reply says so and lists the withheld ids so you can ask for \
                       them specifically."
    )]
    async fn recall(
        &self,
        Parameters(req): Parameters<RecallRequest>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let call = Call::mcp(&ctx);
        let budget = req.max_tokens.map_or_else(Budget::default, Budget::new);
        // Who is asking: `caller` when the hook filled it,
        // else `agent` as before. On `by_agent` and `watch` `agent` is the
        // subject of the read and never the asker.
        let caller_arg = req.caller.as_deref().filter(|c| !c.trim().is_empty());
        let asker = caller_arg.or_else(|| {
            req.agent
                .as_deref()
                .filter(|_| !matches!(req.query, Query::ByAgent | Query::Watch))
        });

        // The caller is resolved once for the whole call: the role lookup
        // behind it is the dearest part, and `resume`, `tracks`, `pushes` and
        // `route` used to pay it twice. It resolves in the caller's project,
        // whatever `all_projects` widens the read to, and `track` of
        // `believe` and `watch` narrows the read; it is not the asker's.
        let caller = {
            let scope = match call.project() {
                Ok(Some(project)) => Scope::project(project),
                _ => Scope::all(),
            };
            let track = req
                .track
                .as_deref()
                .filter(|_| !matches!(req.query, Query::Believe | Query::Watch));
            self.resolve_caller(&call, asker, track, &scope, false)
                .await
                .map_err(|r| r.message())
        };
        let lead_scope = match call.project() {
            Ok(Some(project)) => Scope::project(project),
            _ => Scope::all(),
        };

        let rendered = async {
            // An id is a handle and resolves from anywhere; only the reads
            // that *list* nodes are narrowed to the caller's project.
            let scope = match call.project()? {
                Some(project) if !req.all_projects => Scope::project(project),
                _ => Scope::all(),
            };
            let store = self.store_for(req.branch.as_deref(), false).await?;
            if matches!(
                req.query,
                Query::Resume | Query::Tracks | Query::Pushes | Query::Route | Query::Owed
            ) {
                let caller = caller.clone().map_err(Refusal::content)?;
                let resolved = Resolved {
                    store,
                    caller,
                    project: scope.project_name().map(str::to_owned),
                    scope,
                };
                let env = self.env(&resolved, budget);
                let done = match req.query {
                    Query::Resume => mcp::track::resume(&env, &req).await,
                    Query::Tracks => mcp::track::tracks(&env, &req).await,
                    Query::Pushes => mcp::push::pushes(&env, &req).await,
                    Query::Owed => mcp::owed::read(&env, &req).await,
                    _ => mcp::route::route(&env, &req).await,
                };
                return done.map_err(Refusal::content);
            }
            // A wait ends early when a directive lands for the caller's track.
            let directed = if req.query == Query::AwaitAnswer {
                caller.as_ref().ok().and_then(|c| c.track.clone())
            } else {
                None
            };
            self.run_query(&store, &req, &scope, budget, directed).await
        };
        match rendered.await {
            // Already within the budget: each read lays out its note first and
            // gives its rows the rest. Clamping again here could only cut the
            // note back off.
            Ok(text) if req.query == Query::Resume => {
                let holding = match &caller {
                    Ok(c) => self.holding_lines(c).await,
                    Err(_) => String::new(),
                };
                Ok(reply(format!("{holding}{text}")))
            }
            Ok(text) => {
                // A coordinator reading a worker's notes is not told the
                // worker's directives as its own: the narrowing `track` of
                // `believe` and `watch` was kept out of the caller above.
                let lead = match &caller {
                    Ok(c) => self.lead_for(c, &lead_scope).await,
                    Err(_) => String::new(),
                };
                Ok(reply(format!("{lead}{text}")))
            }
            Err(r) => refuse(r),
        }
    }

    #[tool(
        description = "Assert an edge between two nodes that already exist. `supersedes`, `retracts` \
                       and `contradicts` require `reason`: version history records what changed, only \
                       the reason records why, and that is the half worth keeping. The configuration \
                       a claim holds under is not an edge — set it with `remember`. An edge asserted \
                       by mistake is never deleted: call again with `void` and a `reason`."
    )]
    async fn link(
        &self,
        Parameters(req): Parameters<LinkRequest>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        self.link_in(req, &Call::mcp(&ctx)).await
    }

    #[tool(
        description = "Publish or inspect a round's branch. `remember` and `link` given a `branch` \
                       write there, unseen by readers of main, so unchecked findings stay out of \
                       what everyone else believes. `merge` brings a branch's writes into main once \
                       they have been verified; `list` shows each branch and how far ahead it is."
    )]
    async fn branch(
        &self,
        Parameters(req): Parameters<BranchRequest>,
    ) -> Result<CallToolResult, McpError> {
        let done = async {
            match req.action {
                BranchAction::List => {
                    let branches = self.store.branches().await?;
                    if branches.is_empty() {
                        return Ok("no branches: everything is on main".to_string());
                    }
                    let mut out = String::new();
                    for b in branches {
                        let state = match b.ahead {
                            Some(0) => "merged".to_string(),
                            Some(n) => format!("unmerged ({n} commits ahead of main)"),
                            None => "not a branch this server made".to_string(),
                        };
                        out.push_str(&format!("{}  {state}\n", b.name));
                    }
                    Ok(out)
                }
                BranchAction::Merge => {
                    let name = trimmed(req.name.as_deref()).ok_or_else(|| {
                        Refusal::content("branch(action=\"merge\") requires `name`.")
                    })?;
                    let merged = self.store.merge_branch(name).await?;
                    Ok::<_, Refusal>(format!(
                        "merged {name} into main: {} nodes, {} edges",
                        merged.nodes, merged.edges
                    ))
                }
            }
        };
        match done.await {
            Ok(text) => Ok(reply(render::clamp(text, Budget::default()))),
            Err(r) => refuse(r),
        }
    }

    #[tool(
        description = "Machine state beside the graph: locks on shared resources, and the \
                       processes agents left running. A lock is released when its holder ends. \
                       Hold `heavy` or `cpu` for one step and release it when the step ends; for \
                       a one-command step use `vybelog lock run` instead."
    )]
    async fn hold(
        &self,
        Parameters(req): Parameters<HoldRequest>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let call = Call::mcp(&ctx);
        let done = async {
            let scope = match call.project()? {
                Some(project) => Scope::project(project),
                None => Scope::all(),
            };
            let caller = self
                .resolve_caller(
                    &call,
                    req.agent.as_deref(),
                    req.track.as_deref(),
                    &scope,
                    true,
                )
                .await?;
            let resolved = Resolved {
                store: self.store.clone(),
                caller,
                project: scope.project_name().map(str::to_owned),
                scope,
            };
            let env = self.env(&resolved, Budget::default());
            let text = mcp::hold::hold(&env, &req)
                .await
                .map_err(Refusal::content)?;
            let lead = self.lead_for(&resolved.caller, &resolved.scope).await;
            Ok::<_, Refusal>((lead, text))
        };
        match done.await {
            Ok((lead, text)) => Ok(reply(format!(
                "{lead}{}",
                render::clamp(text, Budget::default())
            ))),
            Err(r) => refuse(r),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for GraphServer {
    fn get_info(&self) -> ServerInfo {
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build())
            // `Implementation::from_build_env()` reports `rmcp`'s own crate
            // name, because it expands inside `rmcp`. Name the server here so a
            // client's server list says `vybelog-mcp`.
            .with_server_info(Implementation::new(
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }
}

// ---------------------------------------------------------------------------
// Query dispatch and write helpers.
//
// Kept out of the `#[tool_router]` block on purpose: that block is the billable
// surface, and anything in it that is not one of the tools is a standing
// invitation to add another.
// ---------------------------------------------------------------------------

impl GraphServer {
    /// `remember`, for a call from MCP or from the JSON API's writes (docs/08 §4.3).
    pub(crate) async fn remember_in(
        &self,
        req: RememberRequest,
        call: &Call<'_>,
    ) -> Result<CallToolResult, McpError> {
        let text = req.text.trim();
        if text.is_empty() {
            return refuse(Refusal::content(
                "`text` is empty: there is nothing to remember.",
            ));
        }
        // The caller's name is resolved below: an argument, then what the
        // request declares, then the server's own.
        let agent = trimmed(req.agent.as_deref());
        // Everything that can be refused is refused before the first insert. A
        // node written and then found to be unconfigured, or half described,
        // could not be taken back — the graph is append-only, nothing is ever
        // deleted — so the only place to stop it is in front of the insert.
        let checked = async {
            fits("agent", agent, 191)?;
            fits("metric", req.metric.as_deref(), 191)?;
            fits("config_name", req.config_name.as_deref(), 255)?;
            fits("artifact_kind", req.artifact_kind.as_deref(), 32)?;
            for key in req.config_values.keys() {
                fits("a `config_values` key", Some(key), 191)?;
            }
            let landing = self.landing(call).await?;
            if matches!(landing, Landing::Nowhere) && self.refuse_unscoped {
                return Err(Refusal::content(format!(
                    "refused, and nothing was written: {NOWHERE} This server refuses such writes \
                     (--refuse-unscoped-writes)."
                )));
            }
            let store = self.store_for(req.branch.as_deref(), true).await?;
            let config_id = self.resolve_config(&store, &req).await?;
            Ok::<_, Refusal>((landing, store, config_id))
        };
        let (landing, store, config_id) = match checked.await {
            Ok(v) => v,
            Err(r) => return refuse(r),
        };
        let scope = landing
            .project()
            .map_or_else(Scope::all, |p| Scope::project(p.to_owned()));
        let caller = match self
            .resolve_caller(call, agent, req.track.as_deref(), &scope, true)
            .await
        {
            Ok(c) => c,
            Err(r) => return refuse(r),
        };
        let agent = caller.agent.as_str();

        // The kinds docs/06 adds are written by their own modules.
        let resolved = Resolved {
            store: store.clone(),
            caller: caller.clone(),
            scope,
            project: landing.project().map(str::to_owned),
        };
        let env = self.env(&resolved, Budget::default());
        let by_lane = match req.kind {
            Remembered::Brief | Remembered::Handoff | Remembered::Close => {
                Some(mcp::track::write(&env, req.kind, &req).await)
            }
            Remembered::Push => Some(mcp::push::write(&env, &req).await),
            Remembered::Outcome => Some(mcp::route::write_outcome(&env, &req).await),
            Remembered::Directive => Some(mcp::directive::write(&env, &req).await),
            Remembered::Owed => Some(mcp::owed::write(&env, &req).await),
            Remembered::Claim
            | Remembered::Caveat
            | Remembered::Decision
            | Remembered::Question
            | Remembered::Artifact => None,
        };
        if let Some(done) = by_lane {
            return match done {
                Ok(text) => {
                    // The directive itself is the one reply that does not
                    // repeat the standing ones.
                    let lead = if req.kind == Remembered::Directive {
                        String::new()
                    } else {
                        self.lead_for(&resolved.caller, &resolved.scope).await
                    };
                    let prose = [
                        Some(req.text.as_str()),
                        req.rationale.as_deref(),
                        req.method.as_deref(),
                    ];
                    let prose: Vec<&str> = prose.into_iter().flatten().collect();
                    let cites = mcp::cites::unresolved_note(&store, &prose, None).await;
                    Ok(reply(format!(
                        "{lead}{}{cites}",
                        render::clamp(text, Budget::default())
                    )))
                }
                Err(why) => refuse(Refusal::content(why)),
            };
        }

        let written = match req.kind {
            Remembered::Claim | Remembered::Caveat => {
                let Some(config_id) = config_id.clone() else {
                    return refuse(Refusal::content(MISSING_CONFIG));
                };
                let kind = match req.kind {
                    Remembered::Caveat => ClaimKind::Caveat,
                    _ => ClaimKind::Finding,
                };
                store
                    .put_claim(&Claim {
                        text: text.to_owned(),
                        kind,
                        // The stored status is frozen at write time and the
                        // effective status is computed from the edges, so
                        // letting a caller declare a claim already superseded
                        // buys nothing — and a status enum in the schema is
                        // paid for on every request of every session. Write
                        // what is being asserted; retire it later with a
                        // `supersedes` link, which also records why.
                        status: ClaimStatus::Active,
                        config_id,
                        confidence: Confidence {
                            n: req.n,
                            metric: req.metric.clone(),
                            value: req.value,
                            sigma: req.sigma,
                            method: req.method.clone(),
                        },
                    })
                    .await
            }
            Remembered::Decision => {
                let rationale = req
                    .rationale
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty());
                let Some(rationale) = rationale else {
                    return refuse(Refusal::content(
                        "a Decision needs `rationale`. vybelog keeps the reason on the node for the same \
                         reason it keeps one on every `supersedes` edge: version history can say what \
                         was decided, it cannot say why, and the why is the valuable half.",
                    ));
                };
                store
                    .put_decision(&Decision {
                        text: text.to_owned(),
                        rationale: rationale.to_owned(),
                        // Same argument as `ClaimStatus::Active` above: a
                        // decision being recorded is one that was taken, and a
                        // reversal is a `supersedes` edge, not a status edit.
                        status: DecisionStatus::Accepted,
                    })
                    .await
            }
            Remembered::Question => {
                store
                    .put_question(&Question {
                        text: text.to_owned(),
                    })
                    .await
            }
            Remembered::Artifact => {
                store
                    .put_artifact(&vybelog_core::nodes::Artifact {
                        kind: req
                            .artifact_kind
                            .clone()
                            .unwrap_or_else(|| "commit".to_string()),
                        path_or_sha: text.to_owned(),
                    })
                    .await
            }
            // Served above, by their own modules.
            Remembered::Brief
            | Remembered::Handoff
            | Remembered::Close
            | Remembered::Push
            | Remembered::Outcome
            | Remembered::Directive
            | Remembered::Owed => {
                return refuse(Refusal::content("served by its own module"));
            }
        };

        let id = match written {
            Ok(id) => id,
            Err(e) => return refuse(Refusal::from(e)),
        };

        // A write nobody's reads will find says so first, where it cannot be
        // cut by the budget or missed under the edges.
        let mut out = match &landing {
            Landing::Nowhere => format!("NOT IN ANY PROJECT: {NOWHERE}\n"),
            _ => String::new(),
        };
        out.push_str(&format!("{id}  {} written", req.kind.as_str()));
        if let Some(cfg) = &config_id {
            out.push_str(&format!(" under {cfg}"));
        }
        if let Some(branch) = trimmed(req.branch.as_deref()) {
            out.push_str(&format!(" on branch {branch}"));
        }
        if let Landing::Root { project, root } = &landing {
            out.push_str(&format!(
                " in project {project}, whose registered directory holds your root {}",
                root.display()
            ));
        }
        out.push('\n');

        let track = caller.track.as_ref().map(|t| t.as_str());
        if let Some(line) = self
            .record_provenance(&store, &id, agent, landing.project(), track, None)
            .await
        {
            out.push_str(&line);
        }
        // Which rule decided the track, on the line of the write it applied to.
        if let Some(t) = track {
            out.push_str(&format!("  track {t} ({})\n", caller.track_source.as_str()));
        }
        let prose = [Some(text), req.rationale.as_deref(), req.method.as_deref()];
        if let Some(time) = prose.into_iter().flatten().find_map(clock::clock_time) {
            out.push_str(&format!(
                "  note: \"{time}\" reads as a clock time. The server records when each node is \
                 written (it is {} now) and reads show it; a time in the text is a guess that \
                 goes stale. Say how long, or cite the node.\n",
                chrono::Utc::now().format("%Y-%m-%d %H:%M UTC")
            ));
        }

        let cited: Vec<&str> = prose.into_iter().flatten().collect();
        out.push_str(&mcp::cites::unresolved_note(&store, &cited, Some(&id)).await);

        // Links are asserted after the node exists, and each reports its own
        // outcome: the node is already durably written, so one bad edge must
        // not read as a total failure and provoke a retry that would only
        // re-derive the same id.
        for spec in &req.links {
            match self.apply_link(&store, landing.project(), &id, spec).await {
                Ok(line) | Err(line) => out.push_str(&line),
            }
            out.push('\n');
        }

        let lead = self.lead_for(&resolved.caller, &resolved.scope).await;
        Ok(reply(format!(
            "{lead}{}",
            render::clamp(out, Budget::default())
        )))
    }

    /// `branch`, for the JSON API's merge (docs/08 §4.3): the tool reads nothing
    /// of its request, so there is nothing else to pass.
    pub(crate) async fn branch_in(&self, req: BranchRequest) -> Result<CallToolResult, McpError> {
        self.branch(Parameters(req)).await
    }

    /// `link`, for a call from MCP or from the JSON API's writes (docs/08 §4.3).
    pub(crate) async fn link_in(
        &self,
        req: LinkRequest,
        call: &Call<'_>,
    ) -> Result<CallToolResult, McpError> {
        let store = match self.store_for(req.branch.as_deref(), true).await {
            Ok(store) => store,
            Err(r) => return refuse(r),
        };
        // An `OW-<n>` names an item of the caller's project (docs/07 §3.4).
        // Only a call that names one asks where the caller is: finding the
        // project can mean a round trip to the client for its roots.
        let names_owed = [&req.from, &req.to]
            .into_iter()
            .any(|raw| vybelog_core::RegisterId::parse(raw).is_some());
        let project = if names_owed {
            match self.landing(call).await {
                Ok(landing) => landing.project().map(str::to_owned),
                Err(r) => return refuse(r),
            }
        } else {
            None
        };
        let from = match resolve_id(&store, project.as_deref(), &req.from, "from").await {
            Ok(id) => id,
            Err(r) => return refuse(r),
        };
        let lead = self.standing_lines(call, req.agent.as_deref(), None).await;
        if req.void {
            return match self
                .void_link(&store, project.as_deref(), &from, &req, call)
                .await
            {
                Ok(line) => Ok(reply(format!(
                    "{lead}{}",
                    render::clamp(line, Budget::default())
                ))),
                Err(r) => refuse(r),
            };
        }
        let spec = LinkSpec {
            edge: req.edge,
            to: req.to,
            reason: req.reason,
        };
        // Unlike `remember`, this tool has nothing else to report: a refused
        // edge is a failed call and must be flagged as one, or a model reads
        // `isError: false` and believes the edge exists.
        match self
            .apply_link(&store, project.as_deref(), &from, &spec)
            .await
        {
            Ok(line) => Ok(reply(format!(
                "{lead}{}",
                render::clamp(line, Budget::default())
            ))),
            Err(why) => refuse(Refusal::content(why)),
        }
    }

    /// Which project a write lands in, and how that was decided.
    ///
    /// The endpoint's path decides when it names one. Through the bare `/mcp`
    /// a client that offers MCP roots is asked for them, and a root inside a
    /// registered project's directory decides; see [`Registry`].
    async fn landing(&self, call: &Call<'_>) -> Result<Landing, Refusal> {
        if let Some(project) = call.project()? {
            return Ok(Landing::Endpoint(project));
        }
        let Some(registry) = &self.registry else {
            return Ok(Landing::Nowhere);
        };
        let found = call
            .roots()
            .await
            .iter()
            .filter_map(|root| Some((registry.project_for(root)?, root.clone())))
            .max_by_key(|((_, dir), _)| dir.components().count());
        Ok(match found {
            Some(((project, _), root)) => Landing::Root { project, root },
            None => Landing::Nowhere,
        })
    }

    /// The store a call acts on: main, or the branch it named.
    ///
    /// A write may create its branch; a read may not, so that asking about a
    /// branch nobody has written to is answered with "no such branch" rather
    /// than by making one.
    async fn store_for(&self, branch: Option<&str>, create: bool) -> Result<GraphStore, Refusal> {
        match trimmed(branch) {
            None => Ok(self.store.clone()),
            Some(name) => Ok(self.store.on_branch(name, create).await?),
        }
    }

    /// Run the read named by `query`, rendered and within `budget`.
    async fn run_query(
        &self,
        store: &GraphStore,
        req: &RecallRequest,
        scope: &Scope,
        budget: Budget,
        directed: Option<vybelog_core::track::TrackName>,
    ) -> Result<String, Refusal> {
        // `req.track` narrows `believe` and `watch`.
        let track = match trimmed(req.track.as_deref()) {
            Some(raw) => Some(
                vybelog_core::track::TrackName::parse(raw)
                    .map_err(|e| Refusal::content(e.to_string()))?,
            ),
            None => None,
        };
        let text = match req.query {
            Query::Believe => {
                let subject = need(
                    req.subject.as_deref(),
                    "subject",
                    "believe",
                    "words to match",
                )?;
                // Owed items that match are named, not quoted: one line each, the id and how to read it, in at most a
                // third of the budget, the rest counted. The beliefs have the
                // rest of it.
                let owed = owed_lines(store, scope, subject, budget.max_chars() / 3).await?;
                let budget = Budget::new(
                    budget
                        .max_tokens()
                        .saturating_sub(owed.len().div_ceil(4))
                        .max(100),
                );
                let r = store
                    .believe_about_track(subject, scope, track.as_ref(), budget)
                    .await?;
                let empty = match scope.project_name() {
                    Some(project) => format!(
                        "nothing active in project {project} mentions all of that; \
                         `all_projects` widens the search"
                    ),
                    None => "nothing active mentions all of that".to_string(),
                };
                let mut text = render::lines(&r, budget, &empty, |b| b.summary());
                if !owed.is_empty() {
                    if !text.ends_with('\n') {
                        text.push('\n');
                    }
                    text.push_str(&owed);
                }
                text
            }
            Query::History => {
                let id = need_any_id(store, scope, req.node_id.as_deref(), "history").await?;
                let r = store.history_of(&id, budget).await?;
                render::lines(
                    &r,
                    budget,
                    "nothing has displaced that node and it displaced nothing",
                    |h| h.summary(),
                )
            }
            Query::Evidence => {
                let id = need_any_id(store, scope, req.node_id.as_deref(), "evidence").await?;
                let r = store.evidence_for(&id, budget).await?;
                render::lines(
                    &r,
                    budget,
                    "no measurement or artifact is linked to that claim: it is asserted, not evidenced",
                    |e| e.summary(),
                )
            }
            Query::Contradictions => {
                let r = store.open_contradictions(scope, budget).await?;
                render::lines(&r, budget, "no open contradictions", |c| c.summary())
            }
            Query::Weak => {
                // The model's own worked example is "show me every active claim
                // with n < 5", so that is the default rather than a threshold the
                // caller has to invent.
                let n_below = req.n_below.unwrap_or(5);
                let r = store.weak_claims(n_below, scope, budget).await?;
                render::lines(
                    &r,
                    budget,
                    &format!("no active claim has n below {n_below}"),
                    |c| c.summary(),
                )
            }
            Query::UnderConfig => {
                let id = need_node_id(req.config_id.as_deref(), "config_id", "under_config")?;
                let r = store.holds_under(&id, budget).await?;
                render::lines(&r, budget, "nothing holds under that configuration", |c| {
                    c.summary()
                })
            }
            Query::Divergence => {
                let r = store.config_divergence(scope, budget).await?;
                render::lines(
                    &r,
                    budget,
                    "no contradiction crosses a configuration boundary",
                    |c| c.summary(),
                )
            }
            Query::ByAgent => {
                let agent = need(req.agent.as_deref(), "agent", "by_agent", "agent name")?;
                let (r, note) = store
                    .concluded_by_noted(agent, req.since.as_deref(), scope, budget)
                    .await?;
                let mut out =
                    render::lines(&r, budget, "that agent has concluded nothing here", |c| {
                        c.summary()
                    });
                if let Some(note) = note {
                    out.push_str(&format!("-- {note}\n"));
                }
                out
            }
            Query::Watch => {
                let mut ahead = None;
                let since = match trimmed(req.since.as_deref()) {
                    None => None,
                    Some(raw) => Some(match raw.parse::<Cursor>() {
                        Ok(cursor) => cursor,
                        Err(not_a_cursor) => {
                            let cursor = store
                                .watch_from_time(raw)
                                .await
                                .map_err(|_| Refusal::from(not_a_cursor))?;
                            ahead = ahead_of_now(raw, chrono::Utc::now());
                            cursor
                        }
                    }),
                };
                let filter = WatchFilter {
                    agent: trimmed(req.agent.as_deref()).map(str::to_owned),
                    kind: None,
                    track: track.as_ref().map(|t| t.as_str().to_owned()),
                };
                let mut out = render_watch(store, since, scope, &filter, budget).await?;
                if let Some((raw, by, now)) = ahead {
                    // After the cursor line, which a reader takes first.
                    let at = out.find('\n').map_or(out.len(), |i| i + 1);
                    out.insert_str(
                        at,
                        &format!(
                            "  note: since=\"{raw}\" is about {} ahead of the server's clock (it is {} \
                             now), so this starts from now, not from then: anything written \
                             between the two is not listed. Pass back the cursor a watch \
                             returned; a time is a guess.\n",
                            humane(by),
                            now.format("%Y-%m-%d %H:%M UTC")
                        ),
                    );
                }
                out
            }
            Query::AwaitAnswer => {
                let id = need_any_id(store, scope, req.node_id.as_deref(), "await_answer").await?;
                id.expect_type(NodeType::Question)
                    .map_err(|e| Refusal::content(e.to_string()))?;
                let (wait, capped) = answer_wait(req.timeout_s);
                let directives = directed.map(|t| (t, scope));
                await_answer(store, &id, wait, capped, budget, directives).await?
            }
            // Served by their own modules, before this is reached.
            Query::Resume | Query::Tracks | Query::Pushes | Query::Route | Query::Owed => {
                return Err(Refusal::content("served by its own module"));
            }
            // The drill-down every other read depends on. A capped read reports
            // the ids it withheld; without a query that accepts one, those ids
            // would be a list of things the reader is told about and cannot
            // look at, which turns the cap into a dead end rather than a tier.
            Query::Node => {
                let id = need_any_id(store, scope, req.node_id.as_deref(), "node").await?;
                let (brief, hood) = store.neighbourhood(&id, budget).await?;
                match brief {
                    None => format!(
                        "no node {id}. If you expected it, it may not be written yet: an id is \
                         known only from the write that returned it, so do not cite one before \
                         its write, and re-read it from the write's reply."
                    ),
                    Some(b) => {
                        // An owed item is named by its register first, with
                        // its state (docs/07 §3.4).
                        let mut out = owed_head(store, scope, &id).await?;
                        out.push_str(&b.summary());
                        out.push('\n');
                        if hood.items.is_empty() && hood.elided_ids.is_empty() {
                            out.push_str("  (no edges)\n");
                        }
                        for n in &hood.items {
                            out.push_str(&format!("  {}\n", n.summary()));
                        }
                        render::finish(out, &hood, budget)
                    }
                }
            }
        };
        Ok(text)
    }

    /// Resolve the configuration a claim will hold under.
    ///
    /// `Ok(None)` means none was offered; the caller decides whether that is
    /// fatal, because `Decision` and `Question` have no `config_id` to require.
    async fn resolve_config(
        &self,
        store: &GraphStore,
        req: &RememberRequest,
    ) -> Result<Option<NodeId>, Refusal> {
        if !req.kind.needs_config() {
            return Ok(None);
        }

        if let Some(raw) = trimmed(req.config_id.as_deref()) {
            let id = parse_id(raw, "config_id")?;
            id.expect_type(NodeType::Config)
                .map_err(|e| Refusal::content(e.to_string()))?;
            // Checked here rather than left to the foreign key, because the
            // database reports a violated constraint by number and this reports
            // what to do about it.
            if !exists(store, &id).await? {
                return Err(Refusal::content(format!(
                    "no Config {id} exists. Pass `config_name` and `config_values` to create one, or \
                     `recall(query=\"divergence\")` to see the configurations already in use."
                )));
            }
            return Ok(Some(id));
        }

        let Some(name) = trimmed(req.config_name.as_deref()) else {
            return Ok(None);
        };
        // `put_config` is idempotent over the content hash, so naming the same
        // configuration twice converges on one node rather than partitioning
        // every claim written under it across two rival ones.
        let cfg = Config {
            name: name.to_owned(),
            values: req
                .config_values
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        };
        Ok(Some(store.put_config(&cfg).await?))
    }

    /// Assert one edge, reporting the outcome as a single line either way.
    ///
    /// `Err` is a refusal to render, not a call to abort. `remember` may be
    /// part way through a batch when one edge is refused, and the node it
    /// already wrote cannot be taken back (the graph is append-only), so it reports
    /// the refusal alongside the edges that worked; `link` has nothing else to
    /// report and turns the same string into a failed call.
    async fn apply_link(
        &self,
        store: &GraphStore,
        project: Option<&str>,
        from: &NodeId,
        spec: &LinkSpec,
    ) -> Result<String, String> {
        let to = resolve_id(store, project, &spec.to, "to")
            .await
            .map_err(|r| format!("link refused: {}", r.message()))?;
        // Both endpoints are checked first for the same reason as the config
        // above: a foreign-key error names a violated constraint, this names
        // the node that is missing and what to do about it.
        for (label, id) in [("from", from), ("to", &to)] {
            match exists(store, id).await {
                Ok(true) => {}
                Ok(false) => {
                    return Err(format!(
                        "link refused: `{label}` node {id} does not exist — write it with `remember` first"
                    ));
                }
                Err(e) => return Err(format!("link refused: {e}")),
            }
        }

        let etype = spec.edge.into();
        let reason = trimmed(spec.reason.as_deref());
        let edge = match store.link(etype, from, &to, reason).await {
            // The underlying message names the offending endpoint, the legal
            // ones, or the missing reason. Restating it would only make it
            // vaguer.
            Err(e) => return Err(format!("link refused: {e}")),
            Ok(edge) => edge,
        };
        let mut line = format!("linked: {from} --{etype}--> {to}");
        // The same edge with the same reason is the same row, so asserting a
        // voided edge again changes nothing. Saying so is the difference
        // between a writer who knows and one who believes it took effect.
        match store.voiding_of(&edge).await {
            Ok(Some(why)) => line.push_str(&format!(
                " — but this exact edge was voided ({why}), so it still counts for nothing; \
                 assert it with a different `reason` to restore it"
            )),
            Ok(None) => {}
            Err(e) => tracing::warn!("could not check {edge} for a voiding: {e}"),
        }
        Ok(line)
    }

    /// Void the `edge` from `from` to `req.to`, as written by the caller.
    async fn void_link(
        &self,
        store: &GraphStore,
        project: Option<&str>,
        from: &NodeId,
        req: &LinkRequest,
        call: &Call<'_>,
    ) -> Result<String, Refusal> {
        let to = resolve_id(store, project, &req.to, "to").await?;
        let etype: EdgeType = req.edge.into();
        let reason = trimmed(req.reason.as_deref()).ok_or_else(|| {
            Refusal::content(
                "voiding an edge requires `reason`: the edge stays in history, and the reason is \
                 what tells its next reader it was a mistake",
            )
        })?;
        // A voiding names its writer as a write does: the argument, then the
        // opencode session the request names (docs/08 §3.2), then the server.
        let by_session = call.session().map(crate::caller::session::agent_name);
        let agent = trimmed(req.agent.as_deref())
            .or(by_session.as_deref())
            .unwrap_or(&self.agent_name);
        fits("agent", Some(agent), 191)?;
        let landing = self.landing(call).await?;
        if matches!(landing, Landing::Nowhere) && self.refuse_unscoped {
            return Err(Refusal::content(format!(
                "refused, and nothing was voided: {NOWHERE} This server refuses such writes \
                 (--refuse-unscoped-writes)."
            )));
        }
        // Everything that can be refused is refused before the run is
        // written, so a refusal leaves nothing behind.
        if !etype.is_voidable() {
            return Err(GraphError::Void(format!(
                "`{etype}` edges cannot be voided: provenance is written by the server, and it is \
                 what says who voided anything"
            ))
            .into());
        }
        if store.count_edges(etype, from, &to).await? == 0 {
            return Err(Refusal::content(format!(
                "there is no `{etype}` edge from {from} to {to} to void. \
                 recall(query=\"node\", node_id=\"{from}\") lists the edges it has"
            )));
        }
        let run = new_run(store, agent, landing.project(), None, None).await?;
        let voided = store.void_edges(etype, from, &to, reason, &run).await?;
        let count = match voided.len() {
            1 => String::new(),
            n => format!(" ({n} edges, every reason it was asserted with)"),
        };
        Ok(format!(
            "voided: {from} --{etype}--> {to}{count}, by {agent}. Status reads now ignore it; \
             recall(query=\"history\") still shows it, with this reason"
        ))
    }
}

/// Write the `Run` one call is, `ran-as` the agent that made it.
///
/// See [`GraphServer::record_provenance`] for why the call is the unit. A
/// voiding needs one too: it is the voiding's mandatory record of who.
///
/// `track` and `mark` are the track the write belongs to and the part it plays
/// in it (docs/06 §2.1); the lanes that write briefs, handoffs and the rest
/// call this with theirs.
pub(crate) async fn new_run(
    store: &GraphStore,
    agent: &str,
    project: Option<&str>,
    track: Option<&str>,
    mark: Option<RunMark>,
) -> Result<NodeId, GraphError> {
    let agent_id = store
        .put_agent(&vybelog_core::nodes::Agent {
            name: agent.to_owned(),
            capabilities: vec!["role:graph-writer".to_string()],
        })
        .await?;
    let run = store
        .put_run(&vybelog_core::nodes::Run {
            started: chrono::Utc::now().to_rfc3339(),
            ended: None,
            image: concat!("vybelog-mcp ", env!("CARGO_PKG_VERSION")).to_string(),
            host: host_name(),
            project: project.map(str::to_owned),
            track: track.map(str::to_owned),
            mark,
        })
        .await?;
    store.link(EdgeType::RanAs, &run, &agent_id, None).await?;
    Ok(run)
}

/// Whether a node with this id exists, by its spine row.
async fn exists(store: &GraphStore, id: &NodeId) -> Result<bool, GraphError> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT 1 FROM `node` WHERE id = ?")
        .bind(id.as_str())
        .fetch_optional(store.pool())
        .await?;
    Ok(row.is_some())
}

/// The longest one `await_answer` call waits, in seconds; also its default.
///
/// Under the 60 s after which Claude Code's HTTP client gives up on a call.
/// With a cap of 600, every wait past a minute came back to the agent as "The
/// operation timed out" rather than "no answer yet", while the server polled
/// on for a client that had gone. A longer wait is the agent calling again.
const MAX_WAIT_S: u64 = 50;
const _: () = assert!(
    MAX_WAIT_S < 60,
    "one wait must end before the client gives up"
);

/// How long one `await_answer` call waits for the `timeout_s` it was given,
/// and whether that is less than was asked.
fn answer_wait(timeout_s: Option<u64>) -> (Duration, bool) {
    let asked = timeout_s.unwrap_or(MAX_WAIT_S);
    (
        Duration::from_secs(asked.clamp(1, MAX_WAIT_S)),
        asked > MAX_WAIT_S,
    )
}

/// How often `await_answer` looks for an answer.
const ANSWER_POLL: Duration = Duration::from_secs(1);

/// `since` as a time, with how far it is ahead of `now`, if it is ahead.
///
/// A watch from a time starts at the last commit at or before it, so a time in
/// the future starts from now and says "nothing written since", true of the
/// cursor but read as true of the time. An agent guessed the time it passed
/// sixteen minutes ahead and missed seven nodes. A minute of slack keeps a
/// time read from a clock a little fast out of it.
fn ahead_of_now(
    since: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<(String, Duration, chrono::DateTime<chrono::Utc>)> {
    let since = since.trim();
    let at = chrono::DateTime::parse_from_rfc3339(since)
        .map(|t| t.with_timezone(&chrono::Utc))
        .or_else(|_| {
            ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
                .iter()
                .find_map(|f| chrono::NaiveDateTime::parse_from_str(since, f).ok())
                .map(|t| t.and_utc())
                .ok_or(())
        })
        .ok()?;
    let by = (at - now).to_std().ok()?.as_secs();
    // To the minute past two, as `humane` shows it.
    let by = if by >= 120 { (by + 30) / 60 * 60 } else { by };
    (by > 60).then(|| (since.to_owned(), Duration::from_secs(by), now))
}

/// The `watch` read: the cursor first, where the budget cannot cut it, then
/// one line per node written since.
async fn render_watch(
    store: &GraphStore,
    since: Option<Cursor>,
    scope: &Scope,
    filter: &WatchFilter,
    budget: Budget,
) -> Result<String, Refusal> {
    let Some(since) = since else {
        let head = store.watch_head().await?;
        return Ok(format!(
            "cursor {head}\nwatching from now: nothing is listed until something is written. \
             Call again with since=\"{head}\"."
        ));
    };
    let page = store.watch(&since, scope, filter, budget).await?;
    let mut out = format!("cursor {}\n", page.cursor);
    let scoped = match scope.project_name() {
        Some(project) => format!(" in project {project}"),
        None => String::new(),
    };
    if page.items.is_empty() {
        out.push_str(&format!("nothing written{scoped} since {since}\n"));
    } else if page.more {
        out.push_str(&format!(
            "{} written{scoped} since {since}, and more: the budget withheld the rest of this \
             window. Call again with since=\"{}\" for them.\n",
            page.items.len(),
            page.cursor
        ));
    } else {
        out.push_str(&format!(
            "{} written{scoped} since {since}, oldest first:\n",
            page.items.len()
        ));
    }
    for item in &page.items {
        out.push_str(&item.summary());
        out.push('\n');
    }
    Ok(out)
}

/// The `await_answer` read: the question's standing answers as soon as it has
/// any, or its state once `wait` has passed.
///
/// Polls with one short read at a time and holds no transaction between them,
/// so a long wait costs the database nothing but the reads, and an answer
/// committed by any writer is seen by the next one. A client that cancels the
/// call ends the wait; one that just goes away leaves it to run to its
/// timeout, a read a second. `capped` says the caller asked for longer than
/// one call waits, so the reply can tell it to call again.
async fn await_answer(
    store: &GraphStore,
    question: &NodeId,
    wait: Duration,
    capped: bool,
    budget: Budget,
    directives: Option<(vybelog_core::track::TrackName, &Scope)>,
) -> Result<String, Refusal> {
    let started = tokio::time::Instant::now();
    let deadline = started + wait;
    // The directives already standing were shown on earlier calls; the wait
    // ends early for one that lands during it (docs/06 §9.2).
    let standing = |found: Vec<(NodeId, String)>| -> Vec<NodeId> {
        found.into_iter().map(|(id, _)| id).collect()
    };
    let before = match &directives {
        Some((t, scope)) => standing(
            store
                .standing_directives(scope, t)
                .await
                .unwrap_or_default(),
        ),
        None => Vec::new(),
    };
    loop {
        if let Some((t, scope)) = &directives {
            let now = store
                .standing_directives(scope, t)
                .await
                .unwrap_or_default();
            if now.iter().any(|(id, _)| !before.contains(id)) {
                let mut out = format!(
                    "{question} is not answered yet, but a directive has landed for your \
                     track:\n"
                );
                out.push_str(&mcp::directive::lines_for(store, scope, t).await);
                out.push_str(
                    "Act on it, then call await_answer again if you still need the answer.\n",
                );
                return Ok(render::clamp(out, budget));
            }
        }
        let Some(answers) = store.answers_to(question).await? else {
            return Ok(format!("no question {question}"));
        };
        if !answers.items.is_empty() {
            let mut out = format!(
                "{question} is answered ({} after the wait began):\n",
                humane(started.elapsed())
            );
            if answers.more {
                out.push_str(&format!(
                    "(the newest {} answers; recall(query=\"node\") lists every edge)\n",
                    answers.items.len()
                ));
            }
            for a in &answers.items {
                out.push_str(&format!("[{}] via {}", a.id, a.via));
                if let Some(writer) = &a.writer {
                    out.push_str(&format!(" by {writer}"));
                }
                if let Some(written) = &a.written {
                    out.push_str(&format!(" {}", written.get(..19).unwrap_or(written)));
                }
                out.push_str(&format!("\n  {}\n", a.text));
            }
            return Ok(render::clamp(out, budget));
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }
        tokio::time::sleep(ANSWER_POLL.min(deadline - now)).await;
    }
    let mut out = if capped {
        format!(
            "no answer yet: nothing answers {question} after {}, the most one call waits. \
             To wait longer, call again; or carry on with your own recommendation.\n",
            humane(wait)
        )
    } else {
        format!(
            "no answer yet: nothing answers {question} after {}. Carry on with your own \
             recommendation, or wait again.\n",
            humane(wait)
        )
    };
    if let Some(brief) = store.node_brief(question).await? {
        out.push_str(&brief.summary());
        out.push('\n');
    }
    Ok(render::clamp(out, budget))
}

/// A duration as a person would say it: `45 s`, `10 min`.
fn humane(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 120 && s.is_multiple_of(60) {
        format!("{} min", s / 60)
    } else {
        format!("{s} s")
    }
}

/// Where a write lands.
enum Landing {
    /// The endpoint's path named the project.
    Endpoint(String),
    /// The endpoint named none, and one of the client's roots lies in this
    /// project's registered directory.
    Root {
        /// The project.
        project: String,
        /// The client's root that decided it.
        root: PathBuf,
    },
    /// Nothing names a project: the write is untagged, and only unscoped
    /// reads will find it.
    Nowhere,
}

impl Landing {
    /// The project, if the write has one.
    fn project(&self) -> Option<&str> {
        match self {
            Landing::Endpoint(project) | Landing::Root { project, .. } => Some(project),
            Landing::Nowhere => None,
        }
    }
}

/// What a write into no project is told, in its first line.
const NOWHERE: &str = "this endpoint (/mcp) names no project and your client offered no root \
inside a registered one, so project-scoped reads (believe, by_agent, the session briefing) will \
not find this. Connect to /mcp/<project> instead; to place what is already written, run \
`vybelog tag-project`.";

/// How long a client is given to answer `roots/list`.
const ROOTS_WAIT: Duration = Duration::from_secs(2);

/// The local directories the client offers as its roots, if it offers any.
///
/// Asked only of a client that declared the capability, and given
/// [`ROOTS_WAIT`] to answer: a write is not held hostage by a client that
/// declared roots and never replies.
///
/// Roots are deprecated by SEP-2577 and will leave `rmcp`. They are still the
/// only thing a client says about where it works, so they are used while a
/// client offers them; when none do, a write through `/mcp` is warned instead.
#[allow(deprecated)]
async fn client_roots(ctx: &RequestContext<RoleServer>) -> Vec<PathBuf> {
    let offers = ctx
        .client_capabilities()
        .is_some_and(|caps| caps.roots.is_some());
    if !offers {
        return Vec::new();
    }
    match tokio::time::timeout(ROOTS_WAIT, ctx.peer.list_roots()).await {
        Ok(Ok(listed)) => listed
            .roots
            .iter()
            .filter_map(|root| registry::root_dir(&root.uri))
            .collect(),
        Ok(Err(e)) => {
            tracing::debug!("the client declared roots but listing them failed: {e}");
            Vec::new()
        }
        Err(_) => {
            tracing::debug!("the client declared roots but did not list them in time");
            Vec::new()
        }
    }
}

/// Where a call comes from, as the tools read it: the HTTP request it arrived
/// in (its path names the project, its headers may name the caller), its
/// `_meta` (an opencode session), and the MCP client, asked for its roots
/// through the bare `/mcp`.
///
/// A tool call makes one from its request. The JSON API's writes (docs/08
/// §4.3) make one with no client, from a request naming the project's endpoint
/// and the person writing, so that they run each tool's own code, with its
/// refusals, and land as that tool's write would.
pub(crate) struct Call<'a> {
    parts: Option<&'a Parts>,
    meta: Option<&'a rmcp::model::JsonObject>,
    client: Option<&'a RequestContext<RoleServer>>,
}

impl<'a> Call<'a> {
    pub(crate) fn mcp(ctx: &'a RequestContext<RoleServer>) -> Self {
        let meta: &rmcp::model::JsonObject = &ctx.meta;
        Self {
            parts: ctx.extensions.get::<Parts>(),
            meta: Some(meta),
            client: Some(ctx),
        }
    }

    /// A call from the JSON API: `parts` as an MCP request to the project's
    /// endpoint would have them, and no client to ask.
    pub(crate) fn api(parts: &'a Parts) -> Self {
        Self {
            parts: Some(parts),
            meta: None,
            client: None,
        }
    }

    fn project(&self) -> Result<Option<String>, Refusal> {
        project_of(self.parts)
    }

    /// The opencode session the request names, if it names one.
    fn session(&self) -> Option<&'a str> {
        crate::caller::session::opencode_session(self.meta?)
    }

    async fn roots(&self) -> Vec<PathBuf> {
        match self.client {
            Some(ctx) => client_roots(ctx).await,
            None => Vec::new(),
        }
    }
}

/// The project the request's endpoint is registered for.
///
/// A project registers `/mcp/<project>` and every call it makes arrives on
/// that path, so the project is known without the model passing it and
/// without a schema field to pay for. The bare `/mcp` endpoint names none:
/// its writes are untagged and its reads unscoped, which is how every
/// endpoint behaved before projects.
///
/// Read from the HTTP request rather than held on the server, because the
/// server is built per request by a factory that never sees one.
fn project_of(parts: Option<&Parts>) -> Result<Option<String>, Refusal> {
    match parts {
        Some(parts) => project_in_path(parts.uri.path()),
        None => Ok(None),
    }
}

/// The project a request path names, if it names one.
fn project_in_path(path: &str) -> Result<Option<String>, Refusal> {
    // The router may or may not have stripped the mount point; either way the
    // project is the segment after it.
    let mut segments = path.split('/').filter(|s| !s.is_empty());
    let project = match segments.next() {
        Some("mcp") => segments.next(),
        other => other,
    };
    match (project, segments.next()) {
        (None, _) => Ok(None),
        (Some(project), None) => Ok(Some(project_name(project)?.to_owned())),
        (Some(_), Some(_)) => Err(Refusal::content(format!(
            "{path} is not an endpoint of this server: use /mcp, or /mcp/<project>"
        ))),
    }
}

// ---------------------------------------------------------------------------
// Failure channels
// ---------------------------------------------------------------------------

/// A failure that has already chosen how it will reach the caller.
///
/// See the module docs for why the choice cannot be left to a single default.
enum Refusal {
    /// Tool content, so the model reads the explanation and can act on it.
    Content(String),
    /// A JSON-RPC error: either the call was unroutable or the server is at
    /// fault, and in both cases there is nothing here to learn from.
    Protocol(McpError),
}

impl Refusal {
    /// A rejection the caller is meant to read.
    fn content(message: impl Into<String>) -> Self {
        Refusal::Content(message.into())
    }

    /// The text, for embedding in a longer line.
    fn message(&self) -> String {
        match self {
            Refusal::Content(m) => m.clone(),
            Refusal::Protocol(e) => e.message.to_string(),
        }
    }
}

impl From<GraphError> for Refusal {
    fn from(e: GraphError) -> Self {
        match e {
            // The one database fault that is the caller's to fix. It reached
            // callers as a bare driver error eighty-five times on the live
            // graph, each one a write that had to be guessed at and retried.
            GraphError::Db(e) if e.to_string().contains("too large for column") => {
                Refusal::Content(format!(
                    "a value is longer than its column allows ({e}). Shorten it and write again; \
                     `text`, `rationale`, `method` and `reason` are unbounded, names and keys are not."
                ))
            }
            // A dead database is not the caller's mistake and their retry will
            // not fix it.
            GraphError::Db(e) => {
                tracing::error!(error = %e, "graph query failed");
                Refusal::Protocol(McpError::internal_error(format!("graph: {e}"), None))
            }
            // Vocabulary, endpoint, branch and missing-node errors already
            // carry the explanation; pass it through untouched.
            other => Refusal::Content(other.to_string()),
        }
    }
}

/// Deliver a refusal on the channel it chose.
fn refuse(r: Refusal) -> Result<CallToolResult, McpError> {
    match r {
        Refusal::Content(m) => Ok(CallToolResult::error(vec![ContentBlock::text(m)])),
        Refusal::Protocol(e) => Err(e),
    }
}

/// A successful tool reply.
fn reply(text: String) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(text)])
}

// ---------------------------------------------------------------------------
// Parameter validation and rendering
// ---------------------------------------------------------------------------

/// Refusal text for the one rule this server exists to hold.
const MISSING_CONFIG: &str = "\
a Claim must name the configuration it holds under. Pass `config_id` for an existing Config, or \
`config_name` and `config_values` to create one.

This is not bookkeeping: the same experiment can give *opposite* answers under two \
configurations, so a claim without its configuration is not incomplete, it is misleading. There is \
no default config and no \"general\" escape hatch. If this claim really is configuration-independent \
it still needs a Config that says so explicitly, e.g. config_name=\"config-independent\", \
config_values={\"scope\": \"any\"}.";

/// A non-empty trimmed view of an optional string.
fn trimmed(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

/// Refuse a value that is longer than the column it is bound for.
///
/// Checked here so the refusal names the field and its limit. Left to the
/// database, the same mistake comes back as a driver error quoting the value.
fn fits(field: &str, value: Option<&str>, max: usize) -> Result<(), Refusal> {
    match value {
        Some(v) if v.chars().count() > max => Err(Refusal::content(format!(
            "{field} is {} characters and the limit is {max}. It names something; put the detail \
             in `text` or `method`, which are unbounded.",
            v.chars().count()
        ))),
        _ => Ok(()),
    }
}

/// A companion parameter the chosen `query` cannot run without.
///
/// `invalid_params` rather than tool content: the call cannot be routed to a
/// code path at all, which is exactly what `-32602` means.
fn need<'a>(
    value: Option<&'a str>,
    param: &str,
    query: &str,
    what: &str,
) -> Result<&'a str, Refusal> {
    trimmed(value).ok_or_else(|| {
        Refusal::Protocol(McpError::invalid_params(
            format!(
                "recall(query=\"{query}\") requires `{param}` ({what}); it was missing or empty"
            ),
            None,
        ))
    })
}

/// A companion parameter that must also parse as a node id.
fn need_node_id(value: Option<&str>, param: &str, query: &str) -> Result<NodeId, Refusal> {
    let raw = need(value, param, query, "a node id such as clm-3f2a9b1c4d5e")?;
    parse_id(raw, param)
}

/// The lines `believe` names matching owed items with:
/// `[OW-12 open] recall(query="node", node_id="OW-12")`, within `cap`
/// characters, then how many more match and the read that lists them.
async fn owed_lines(
    store: &GraphStore,
    scope: &Scope,
    subject: &str,
    cap: usize,
) -> Result<String, GraphError> {
    let matching = store.owed_matching(scope, subject).await?;
    let mut out = String::new();
    let mut more = 0;
    for (label, state) in &matching {
        let line = format!("{}\n", vybelog_graph::owed::id_line(label, state));
        if out.len() + line.len() > cap {
            more += 1;
        } else {
            out.push_str(&line);
        }
    }
    if more > 0 {
        out.push_str(&format!(
            "and {more} more owed items match: recall(query=\"owed\", subject=\"{}\")\n",
            subject.replace('"', "'")
        ));
    }
    Ok(out)
}

/// `OW-12 [open]` and a line break when `id` is an owed item of the reader's
/// project (of any project, qualified, for a reader with none); empty
/// otherwise.
async fn owed_head(store: &GraphStore, scope: &Scope, id: &NodeId) -> Result<String, GraphError> {
    let mut out = String::new();
    for (project, n) in store.owed_names(id).await? {
        let label = match scope.project_name() {
            Some(p) if p == project => format!("OW-{n}"),
            Some(_) => continue,
            None => format!("{project}:OW-{n}"),
        };
        if let Some(item) = store.owed_item(&project, n, false).await? {
            out.push_str(&format!(
                "{label} [{}]\n",
                vybelog_graph::owed::detail(&item.state)
            ));
        }
    }
    Ok(out)
}

/// [`need_node_id`] for a read that also takes `OW-<n>`, resolved in the
/// reader's project, or `<project>:OW-<n>` from anywhere (docs/07 §3.4).
async fn need_any_id(
    store: &GraphStore,
    scope: &Scope,
    value: Option<&str>,
    query: &str,
) -> Result<NodeId, Refusal> {
    let raw = need(
        value,
        "node_id",
        query,
        "a node id such as clm-3f2a9b1c4d5e, or an owed item's OW-<n>",
    )?;
    resolve_id(store, scope.project_name(), raw, "node_id").await
}

/// Read a node id, or an owed item's `OW-<n>` in `project`, keeping the
/// vocabulary error's own wording for a malformed id.
async fn resolve_id(
    store: &GraphStore,
    project: Option<&str>,
    raw: &str,
    param: &str,
) -> Result<NodeId, Refusal> {
    match store.resolve_owed(project, raw).await {
        Ok(id) => Ok(id),
        Err(GraphError::Vocab(e)) => Err(Refusal::content(format!("`{param}`: {e}"))),
        Err(e) => Err(e.into()),
    }
}

/// Parse a node id, keeping the vocabulary error's own wording.
///
/// A malformed id is the caller's mistake and `VocabError` already spells out
/// the `<prefix>-<12 hex>` shape, so it goes back as readable content rather
/// than as a protocol error the client may render as "internal error".
fn parse_id(raw: &str, param: &str) -> Result<NodeId, Refusal> {
    NodeId::parse(raw.trim()).map_err(|e| Refusal::content(format!("`{param}`: {e}")))
}

/// This machine's hostname, for the `Run` record.
///
/// Read from the kernel rather than `$HOSTNAME`, which is a shell variable and
/// is frequently absent in a service environment.
fn host_name() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim().to_string())
        .ok()
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "unknown-host".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(path: &str) -> Option<String> {
        match project_in_path(path) {
            Ok(p) => p,
            Err(r) => panic!("{path} was refused: {}", r.message()),
        }
    }

    /// The mount point is stripped by the router in production and present in
    /// a request made straight to the service; both must name the same project.
    #[test]
    fn a_path_names_its_project_with_or_without_the_mount_point() {
        assert_eq!(project("/"), None);
        assert_eq!(project("/mcp"), None);
        assert_eq!(project("/mcp/"), None);
        assert_eq!(project("/atlas").as_deref(), Some("atlas"));
        assert_eq!(project("/mcp/atlas").as_deref(), Some("atlas"));
        assert_eq!(project("/mcp/atlas/").as_deref(), Some("atlas"));
    }

    /// A path that is not an endpoint is refused rather than read as a
    /// project: writes tagged with a typo would vanish from every scoped read.
    #[test]
    fn a_path_that_is_not_an_endpoint_is_refused() {
        for path in ["/mcp/atlas/extra", "/mcp/Atlas", "/mcp/a%20b", "/mcp/.env"] {
            assert!(project_in_path(path).is_err(), "{path} was accepted");
        }
    }

    /// Time belongs to the server: both what every session is told once and
    /// what `remember` says on every call keep agents' clocks out of the text.
    #[test]
    fn agents_are_told_the_server_keeps_the_time() {
        assert!(INSTRUCTIONS.contains("The server records when each node was written"));
        assert!(INSTRUCTIONS.contains("Do not write clock times into"));
        let remember = GraphServer::tool_manifest()
            .into_iter()
            .find(|t| t.name == "remember")
            .expect("remember");
        let description = remember.description.unwrap_or_default();
        assert!(
            description.contains("keep clock times out of the text"),
            "{description}"
        );
    }

    /// The one-command lock the instructions give must run as written:
    /// `vybelog lock run` requires `--lock`, and without it exits with a usage
    /// error. Each instruction is said once; every session pays for each word.
    #[test]
    fn the_instructions_command_runs_as_written_and_nothing_is_said_twice() {
        assert!(
            INSTRUCTIONS.contains("`vybelog lock run --lock <name> -- <command>`"),
            "{INSTRUCTIONS}"
        );
        assert_eq!(INSTRUCTIONS.matches("Cite a node id only").count(), 1);
    }

    /// People triage and navigate by a node's first line: lists, cards and notices
    /// cut it to one row. So every session is told to put the point first, with an
    /// owed item's what-to-do held to a procedural sentence (docs/03 §3.21).
    #[test]
    fn agents_are_told_to_put_the_point_first() {
        assert!(
            INSTRUCTIONS.contains(
                "Open each with its point in one sentence of at most 25 words, a question with its ask"
            ),
            "{INSTRUCTIONS}"
        );
        assert!(
            INSTRUCTIONS.contains("its text opening with what to do in at most 20 words"),
            "{INSTRUCTIONS}"
        );
    }

    /// A handoff's next step goes under `## next` (docs/06 §2.4): `resume` quotes
    /// that section first when the whole handoff does not fit, and the interfaces
    /// show it as the track's next step.
    #[test]
    fn agents_are_told_to_put_the_next_action_under_a_next_line() {
        assert!(
            INSTRUCTIONS.contains("the very next action under a `## next` line"),
            "{INSTRUCTIONS}"
        );
    }

    /// The length checks name the field and the limit, and count characters.
    #[test]
    fn an_over_long_name_is_refused_before_it_reaches_the_database() {
        assert!(fits("metric", Some(&"é".repeat(191)), 191).is_ok());
        let refused = fits("metric", Some(&"m".repeat(192)), 191).unwrap_err();
        assert!(refused.message().contains("metric is 192 characters"));
        assert!(fits("metric", None, 191).is_ok());
    }

    /// One call waits less than the 60 s a Claude Code client allows it,
    /// whatever it asks for, and knows when it was cut short.
    #[test]
    fn one_wait_ends_before_the_client_gives_up() {
        assert_eq!(answer_wait(None), (Duration::from_secs(MAX_WAIT_S), false));
        assert_eq!(answer_wait(Some(5)), (Duration::from_secs(5), false));
        assert_eq!(answer_wait(Some(0)), (Duration::from_secs(1), false));
        assert_eq!(
            answer_wait(Some(MAX_WAIT_S)),
            (Duration::from_secs(MAX_WAIT_S), false)
        );
        for asked in [240, 300, 600] {
            assert_eq!(
                answer_wait(Some(asked)),
                (Duration::from_secs(MAX_WAIT_S), true),
                "{asked}"
            );
        }
    }

    /// A watch from a time ahead of the server's clock is told so; one in
    /// the past, or close enough to now, is not.
    #[test]
    fn a_since_ahead_of_the_clock_is_noticed() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-10-21T23:14:27Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let ahead = |since| ahead_of_now(since, now).map(|(_, by, _)| humane(by));
        // What an agent passed, sixteen minutes ahead.
        assert_eq!(ahead("2026-10-21T23:30:00Z").as_deref(), Some("16 min"));
        assert_eq!(
            ahead("2026-10-21T23:30:00.5+00:00").as_deref(),
            Some("16 min")
        );
        assert_eq!(ahead("2026-10-21 23:30:00").as_deref(), Some("16 min"));
        assert_eq!(ahead("2026-10-21T23:16:00Z").as_deref(), Some("93 s"));
        for since in [
            "2026-10-21T23:05:00Z",
            "2026-10-21T23:15:00Z",
            "2026-10-18T00:00:00Z",
            "not a time",
        ] {
            assert_eq!(ahead(since), None, "{since}");
        }
    }
}
