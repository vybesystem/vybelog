//! The wire surface: every name, description and schema a model is charged for.
//!
//! This file exists as a file because every tool's name, description and JSON
//! schema sits in the context of every session that loads it, on every
//! request: 75 tools is plausibly 10–20k tokens of standing overhead per agent,
//! permanently. Keeping the whole billable surface in one
//! module means the cost can be read in one sitting rather than inferred by
//! grepping for `#[tool]`.
//!
//! Two consequences are visible throughout:
//!
//! * **Doc comments here are shipped.** `schemars` turns them into the
//!   `description` of each property, so every line below is paid for on every
//!   request. They say what a model cannot guess and stop.
//! * **Parameters, not tools.** The reads are one [`RecallRequest::query`]
//!   enum rather than many tools, and four node types into one
//!   [`RememberRequest::kind`].

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use vybelog_core::edge::EdgeType;

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire. A type-level doc that explains an implementation
// choice is exactly the 10-20k tokens of standing overhead the surface is kept small for — it is
// shipped in `$defs` on every request of every session, and no model needs it.
/// What `remember` is being asked to write.
///
/// A `Caveat` is a `Claim` with `kind = caveat` rather than a tenth node type,
/// because the `caveated-by` edge constrains its destination on that column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(description = "")]
#[serde(rename_all = "snake_case")]
pub enum Remembered {
    /// A belief held. Requires a configuration.
    #[default]
    Claim,
    /// A limitation that qualifies other claims. Requires a configuration.
    Caveat,
    /// A choice made. Requires `rationale`.
    Decision,
    /// An open unknown.
    Question,
    /// A commit, trace, log or fixture. `text` is the path or SHA.
    Artifact,
    /// Opens `track`, or rebriefs it (its previous brief is superseded for you). A decision: needs `rationale`. Mark sections `## constraints`, `## order`, `## not yours`, `## profile` (read by `route`).
    Brief,
    /// The state of `track` for the next agent: done, commits, the very next action, what still runs. Supersedes its previous handoff for you. Needs a configuration.
    Handoff,
    /// Closes `track`. Needs `rationale`.
    Close,
    /// Ready to push: `config_values` repo (absolute path), branch, commit, optional `after` (repos to push first); `method`: what ran and passed.
    Push,
    /// How a finished step of `track` went: `config_values` harness, model, effort; `measures` its numbers.
    Outcome,
    /// An instruction to `track`'s agents (pause, re-read the brief), shown on their calls until their next handoff. Needs `rationale` and `track`.
    Directive,
    /// Owed work no running step will do: `config_values` areas (repos), optional trigger. Returns OW-<n>.
    Owed,
}

impl Remembered {
    /// Whether this node type carries a mandatory `under-config`.
    ///
    /// True for exactly the two types the model names. This is not a policy decision
    /// taken here: `Decision` and `Question` have no `config_id` column in
    /// `vybelog-core`, so there is nothing to require. Saying so explicitly keeps
    /// the next reader from mistaking it for the "general escape hatch" the
    /// model forbids.
    pub fn needs_config(self) -> bool {
        matches!(
            self,
            Remembered::Claim
                | Remembered::Caveat
                | Remembered::Handoff
                | Remembered::Push
                | Remembered::Outcome
        )
    }

    /// Wire spelling, for echoing back what was written.
    pub fn as_str(self) -> &'static str {
        match self {
            Remembered::Claim => "claim",
            Remembered::Caveat => "caveat",
            Remembered::Decision => "decision",
            Remembered::Question => "question",
            Remembered::Artifact => "artifact",
            Remembered::Brief => "brief",
            Remembered::Handoff => "handoff",
            Remembered::Close => "close",
            Remembered::Push => "push",
            Remembered::Outcome => "outcome",
            Remembered::Directive => "directive",
            Remembered::Owed => "owed",
        }
    }
}

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire. A type-level doc that explains an implementation
// choice is exactly the 10-20k tokens of standing overhead the surface is kept small for — it is
// shipped in `$defs` on every request of every session, and no model needs it.
/// The edges that can be asserted between two existing nodes.
///
/// `under-config` is absent on purpose. It is an edge of the model but
/// is stored as a `NOT NULL` column, so `GraphStore::link` rejects it; leaving
/// it out of the enum makes that rejection unreachable instead of merely
/// well-explained, and costs nothing a model needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(description = "")]
#[serde(rename_all = "kebab-case")]
pub enum Edge {
    /// Claim/Decision -> Claim/Decision. This belief replaced that one. Needs `reason`.
    Supersedes,
    /// Claim/Decision -> Claim/Decision. This belief withdrew that one. Needs `reason`.
    Retracts,
    /// Claim -> Claim. The two disagree, unresolved. Needs `reason`.
    Contradicts,
    /// Claim -> Claim(kind=caveat). Qualified by a caveat.
    CaveatedBy,
    /// Claim -> Measurement. Rests on a measurement.
    MeasuredBy,
    /// Claim -> Artifact/Measurement/Claim/Decision/Question. Computed from it.
    DerivedFrom,
    /// Experiment -> Measurement. Produced it.
    Yields,
    /// Claim/Decision -> Question. Answers it.
    Answers,
    /// Claim -> Decision. Argues for it.
    Supports,
    /// Experiment -> Claim/Question. Probes it.
    Tests,
    /// Decision -> Claim. A brief takes owed work.
    Takes,
    /// Claim -> Claim/Question. Owed work waits on it.
    WaitsOn,
    /// Any -> Run. Names the run that produced it.
    ProducedBy,
    /// Run -> Agent. The agent that executed the run.
    RanAs,
}

impl From<Edge> for EdgeType {
    fn from(e: Edge) -> EdgeType {
        match e {
            Edge::Supersedes => EdgeType::Supersedes,
            Edge::Retracts => EdgeType::Retracts,
            Edge::Contradicts => EdgeType::Contradicts,
            Edge::CaveatedBy => EdgeType::CaveatedBy,
            Edge::MeasuredBy => EdgeType::MeasuredBy,
            Edge::DerivedFrom => EdgeType::DerivedFrom,
            Edge::Yields => EdgeType::Yields,
            Edge::Answers => EdgeType::Answers,
            Edge::Supports => EdgeType::Supports,
            Edge::Tests => EdgeType::Tests,
            Edge::Takes => EdgeType::Takes,
            Edge::WaitsOn => EdgeType::WaitsOn,
            Edge::ProducedBy => EdgeType::ProducedBy,
            Edge::RanAs => EdgeType::RanAs,
        }
    }
}

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire. A type-level doc that explains an implementation
// choice is exactly the 10-20k tokens of standing overhead the surface is kept small for — it is
// shipped in `$defs` on every request of every session, and no model needs it.
/// An edge to assert from a node `remember` is about to create.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[schemars(description = "")]
pub struct LinkSpec {
    /// Edge type; the new node is the source.
    pub edge: Edge,
    /// Destination node id, which must already exist.
    pub to: String,
    /// Why. Mandatory on supersedes/retracts/contradicts.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Arguments for `remember`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct RememberRequest {
    /// What to write. Defaults to `claim`.
    #[serde(default)]
    pub kind: Remembered,
    /// The belief, caveat, decision or question itself.
    pub text: String,
    /// Why the choice was made. Required when `kind` is `decision`.
    #[serde(default)]
    pub rationale: Option<String>,

    /// Id of an existing Config (`cfg-...`) this claim holds under.
    #[serde(default)]
    pub config_id: Option<String>,
    /// Name of a configuration to create or reuse, e.g. `ekf2-declination-pinned`.
    #[serde(default)]
    pub config_name: Option<String>,
    /// Key/value pairs defining that configuration, e.g. `{"mag_declination": "pinned"}`.
    #[serde(default)]
    pub config_values: BTreeMap<String, String>,

    /// Sample size behind the claim. `recall(query="weak")` finds claims with a low or absent `n`.
    #[serde(default)]
    pub n: Option<i64>,
    /// What was measured, e.g. `convergence_time`.
    #[serde(default)]
    pub metric: Option<String>,
    /// The measured value.
    #[serde(default)]
    pub value: Option<f64>,
    /// Spread: standard deviation or equivalent.
    #[serde(default)]
    pub sigma: Option<f64>,
    /// How it was established, e.g. `A/B batch, t=3.95, complete separation`.
    #[serde(default)]
    pub method: Option<String>,

    /// Kind of `artifact`: `commit`, `trace`, `log` or `fixture`. Defaults to `commit`.
    #[serde(default)]
    pub artifact_kind: Option<String>,

    /// The track this belongs to. Inferred when your role is an open track's spawn or name.
    #[serde(default)]
    pub track: Option<String>,
    /// `outcome` only: metric to number (steps, context_tokens, wall_min, exit_failures, review_rounds, defects).
    #[serde(default)]
    pub measures: BTreeMap<String, f64>,

    /// Edges to assert from the new node once it exists.
    #[serde(default)]
    pub links: Vec<LinkSpec>,

    /// Who is writing. Filled in for you; set it only to write under a role name, e.g. `verify-payments`.
    #[serde(default)]
    pub agent: Option<String>,
    /// Write on this branch instead of main, e.g. `round-br10`. Created on first use.
    #[serde(default)]
    pub branch: Option<String>,
}

/// Arguments for `link`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct LinkRequest {
    /// Edge type.
    pub edge: Edge,
    /// Source node id.
    pub from: String,
    /// Destination node id.
    pub to: String,
    /// Why. Mandatory on supersedes/retracts/contradicts: row history records
    /// what changed, only this records why.
    #[serde(default)]
    pub reason: Option<String>,
    /// Instead of asserting, void the existing `edge` from `from` to `to` as a mistake, with `reason`. Reads then ignore it; history keeps both.
    #[serde(default)]
    pub void: bool,
    /// Who is voiding. Filled in for you.
    #[serde(default)]
    pub agent: Option<String>,
    /// Assert it on this branch instead of main.
    #[serde(default)]
    pub branch: Option<String>,
}

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire, as for the other enums here.
/// What `branch` is being asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(description = "")]
#[serde(rename_all = "snake_case")]
pub enum BranchAction {
    /// Bring a branch's writes into main. Requires `name`.
    Merge,
    /// Every branch and how far ahead of main it is.
    List,
}

/// Arguments for `branch`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct BranchRequest {
    /// What to do.
    pub action: BranchAction,
    /// Branch name. Required for `merge`.
    #[serde(default)]
    pub name: Option<String>,
}

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire. A type-level doc that explains an implementation
// choice is exactly the 10-20k tokens of standing overhead the surface is kept small for — it is
// shipped in `$defs` on every request of every session, and no model needs it.
/// Which read to run. One enum instead of seven tools; see the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(description = "")]
#[serde(rename_all = "snake_case")]
pub enum Query {
    /// Active claims and decisions and open questions containing every word of `subject`, newest first.
    Believe,
    /// What displaced `node_id` and what it displaced, with the reasons.
    History,
    /// Measurements and artifacts under claim `node_id`.
    Evidence,
    /// Claim pairs recorded as contradicting, still unresolved.
    Contradictions,
    /// Active claims with sample size below `n_below` (default 5), weakest first.
    Weak,
    /// Active claims holding under `config_id`.
    UnderConfig,
    /// Contradictions whose two sides sit under *different* configurations.
    Divergence,
    /// Claims produced by runs that `agent` executed, newest first.
    ByAgent,
    /// One node by id, with every edge touching it. Use this on an id another
    /// read reported but did not show.
    Node,
    /// Nodes written after cursor `since`, oldest first, and the next cursor. No `since`: from now.
    Watch,
    /// Wait up to `timeout_s` for question `node_id` to be answered.
    AwaitAnswer,
    /// Start here on a track: its brief's marked sections, latest handoff, open questions and answers, locks and processes held. Pass `track`.
    Resume,
    /// Open tracks; with `track`, its briefs, handoffs and directives in order.
    Tracks,
    /// Ready-to-push entries not yet on their upstream, in a safe order, with their checks.
    Pushes,
    /// Owed items by `subject` (words; open, waiting, done, closed, replaced, counts) and `track`; `node_id` OW-<n> in full.
    Owed,
    /// Model, effort and harness for `track`'s next step, with the rule and past outcomes behind it.
    Route,
}

/// Arguments for `recall`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct RecallRequest {
    /// Which read to run.
    pub query: Query,
    /// Words to match, case-insensitive. Required for `believe`.
    #[serde(default)]
    pub subject: Option<String>,
    /// Node id, for `node`, `history`, `evidence`, `await_answer`.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Config id (`cfg-...`). Required for `under_config`.
    #[serde(default)]
    pub config_id: Option<String>,
    /// Whose claims: a role (the description an agent was spawned with, or its leading words) or an agent id. Required for `by_agent`.
    #[serde(default)]
    pub agent: Option<String>,
    /// Set by a hook. Leave unset.
    #[serde(default)]
    pub caller: Option<String>,
    /// `watch`: the cursor it returned (an RFC 3339 time only to catch up). `by_agent`: RFC 3339 lower bound.
    #[serde(default)]
    pub since: Option<String>,
    /// `await_answer`'s wait in seconds, at most 50 (the default); call again to wait longer.
    #[serde(default)]
    pub timeout_s: Option<u64>,
    /// Sample-size threshold for `weak`. Defaults to 5.
    #[serde(default)]
    pub n_below: Option<i64>,
    /// Token cap on the reply. Default 1500 (100..=20000); `resume` 4000 (1000..=8000); `route` 600.
    #[serde(default)]
    pub max_tokens: Option<usize>,
    /// Track, for `resume`, `tracks`, `route`; narrows `watch`, `believe`, `pushes`.
    #[serde(default)]
    pub track: Option<String>,
    /// Read this branch instead of main.
    #[serde(default)]
    pub branch: Option<String>,
    /// Search every project, not only the one this endpoint is registered for.
    #[serde(default)]
    pub all_projects: bool,
}

// The `///` below is house style and rustdoc; the `schemars(description = "")`
// keeps it off the wire, as for the other enums here.
/// What `hold` is being asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[schemars(description = "")]
#[serde(rename_all = "snake_case")]
pub enum HoldAction {
    /// Take lock `name`; `weight` units of a counted one (`memory` in GB, `cpu` in CPUs).
    Acquire,
    /// Give back lock `name`.
    Release,
    /// Locks and recorded processes, dead and orphaned ones marked; `name` or `track` narrows.
    List,
    /// Record a process you left running: by `port` it listens on, or `pid` with `command`.
    Register,
}

/// Arguments for `hold`.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct HoldRequest {
    /// What to do.
    pub action: HoldAction,
    /// `heavy`, `cpu`, `memory`, `vm`, `merge:<repo>`, ...
    #[serde(default)]
    pub name: Option<String>,
    /// Default 1.
    #[serde(default)]
    pub weight: Option<u32>,
    /// Seconds to wait, at most 45; 0 (default) refuses at once. Call again to keep your place.
    #[serde(default)]
    pub wait_s: Option<u64>,
    /// `acquire`: minutes you expect to hold it; past them you are reminded.
    #[serde(default)]
    pub expect_min: Option<u32>,
    /// Shown to whoever finds it held.
    #[serde(default)]
    pub purpose: Option<String>,
    /// Default yours; `list` shows every track.
    #[serde(default)]
    pub track: Option<String>,
    /// Filled in for you.
    #[serde(default)]
    pub agent: Option<String>,
    /// `register`: its listening port.
    #[serde(default)]
    pub port: Option<u16>,
    /// `register`: its host pid.
    #[serde(default)]
    pub pid: Option<i32>,
    /// `register`: its command line.
    #[serde(default)]
    pub command: Option<String>,
}
