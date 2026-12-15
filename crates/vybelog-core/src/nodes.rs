//! Typed payloads for the nine node types, each computing its own
//! content-addressed identifier.
//!
//! ## Declared status vs effective status
//!
//! `Claim`, `Decision`, `Question` and `Experiment` carry a `status` field. The
//! graph is insert-only (append-only, nothing ever deleted), so a stored status can never be updated — which means a claim
//! stored as `active` stays `active` in its row forever, even after something
//! supersedes it.
//!
//! Storing only that would reproduce the exact weakness of document-centric
//! stores: nothing enforces that a superseded claim is marked as such. So the schema keeps both, and names them apart:
//!
//! * **declared status** — the column, frozen at write time: what the author
//!   asserted when they wrote it.
//! * **effective status** — computed by the `*_effective` SQL views from the
//!   lifecycle edges: what is true now.
//!
//! Every read of status uses the effective status, so it cannot go
//! stale. The declared column survives because it records what the author
//! believed at the time, which is itself evidence.

use serde::{Deserialize, Serialize};

use crate::id::{ContentHasher, NodeId};
use crate::node::{ClaimKind, NodeType};

/// A choice made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    /// What was decided.
    pub text: String,
    /// Why.
    pub rationale: String,
    /// Declared disposition at write time.
    pub status: DecisionStatus,
}

/// Declared disposition of a [`Decision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DecisionStatus {
    /// Put forward, not yet settled.
    Proposed,
    /// Settled and in force.
    Accepted,
    /// Considered and declined.
    Rejected,
}

impl DecisionStatus {
    /// All values, for schema generation.
    pub const ALL: [DecisionStatus; 3] = [Self::Proposed, Self::Accepted, Self::Rejected];

    /// SQL spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
        }
    }
}

impl Decision {
    /// This decision's content-addressed id.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Decision)
            .field(&self.text)
            .field(&self.rationale)
            .field(self.status.as_str())
            .finish()
    }
}

/// A belief held.
///
/// `config_id` is mandatory and has no default: `under-config` is a
/// schema-level requirement because the same experiment can give *opposite*
/// answers under two configurations, so a claim without its
/// configuration is not incomplete, it is **misleading**.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    /// The belief itself.
    pub text: String,
    /// Whether this is a finding or a caveat.
    pub kind: ClaimKind,
    /// Declared status at write time; see the module docs.
    pub status: ClaimStatus,
    /// The configuration this claim holds under. Mandatory.
    pub config_id: NodeId,
    /// Structured confidence, carried on the claim so `n < 5` is a query.
    #[serde(flatten)]
    pub confidence: Confidence,
}

/// Declared status of a [`Claim`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ClaimStatus {
    /// Believed at the time of writing.
    Active,
    /// Written already knowing something replaces it.
    Superseded,
    /// Written already knowing it was withdrawn.
    Retracted,
}

impl ClaimStatus {
    /// All values, for schema generation.
    pub const ALL: [ClaimStatus; 3] = [Self::Active, Self::Superseded, Self::Retracted];

    /// SQL spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Retracted => "retracted",
        }
    }
}

/// Structured confidence attached directly to a [`Claim`].
///
/// The point is queryability: *"show me every active claim with n < 5"* must be
/// a query, not a re-read of prose.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Confidence {
    /// Sample size.
    pub n: Option<i64>,
    /// What was measured.
    pub metric: Option<String>,
    /// The value measured.
    pub value: Option<f64>,
    /// Standard deviation or equivalent spread.
    pub sigma: Option<f64>,
    /// How it was established.
    pub method: Option<String>,
}

impl Claim {
    /// This claim's content-addressed id.
    ///
    /// The configuration is part of the identity: the same sentence asserted
    /// under two configurations is two different claims, which is the whole
    /// point of the mandatory `under-config`.
    pub fn id(&self) -> NodeId {
        let c = &self.confidence;
        ContentHasher::new(NodeType::Claim)
            .field(&self.text)
            .field(self.kind.as_str())
            .field(self.config_id.as_str())
            .num(c.n.map(|n| n as f64))
            .opt(c.metric.as_deref())
            .num(c.value)
            .num(c.sigma)
            .opt(c.method.as_deref())
            .finish()
    }
}

/// An open unknown.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// What is unknown.
    pub text: String,
}

impl Question {
    /// This question's content-addressed id.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Question)
            .field(&self.text)
            .finish()
    }
}

/// A procedure, planned or executed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Experiment {
    /// Short name.
    pub name: String,
    /// What is done, in enough detail to repeat.
    pub protocol: String,
    /// Declared status at write time.
    pub status: ExperimentStatus,
    /// The configuration it runs under. Mandatory, same rule as [`Claim`].
    pub config_id: NodeId,
}

/// Declared status of an [`Experiment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExperimentStatus {
    /// Designed, not yet run.
    Planned,
    /// In flight.
    Running,
    /// Finished; evidence is in its `yields` edges.
    Done,
    /// Abandoned before producing evidence.
    Abandoned,
}

impl ExperimentStatus {
    /// All values, for schema generation.
    pub const ALL: [ExperimentStatus; 4] =
        [Self::Planned, Self::Running, Self::Done, Self::Abandoned];

    /// SQL spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Running => "running",
            Self::Done => "done",
            Self::Abandoned => "abandoned",
        }
    }
}

impl Experiment {
    /// This experiment's content-addressed id.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Experiment)
            .field(&self.name)
            .field(&self.protocol)
            .field(self.config_id.as_str())
            .finish()
    }
}

/// One number with units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    /// What was measured.
    pub metric: String,
    /// The value.
    pub value: f64,
    /// Units, so a number is never bare.
    pub units: String,
    /// Sample size.
    pub n: Option<i64>,
    /// Spread.
    pub sigma: Option<f64>,
}

impl Measurement {
    /// This measurement's content-addressed id.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Measurement)
            .field(&self.metric)
            .num(Some(self.value))
            .field(&self.units)
            .num(self.n.map(|n| n as f64))
            .num(self.sigma)
            .finish()
    }
}

/// A commit, trace, log or fixture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Artifact {
    /// What sort of artifact, e.g. `commit`, `trace`, `log`, `fixture`.
    pub kind: String,
    /// A path on the host or a content hash.
    pub path_or_sha: String,
}

impl Artifact {
    /// This artifact's content-addressed id.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Artifact)
            .field(&self.kind)
            .field(&self.path_or_sha)
            .finish()
    }
}

/// A durable identity.
///
/// Agents address each other by `Agent` id, which is stable, durable and in
/// the graph; resolving that to a live endpoint is not this layer's job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Agent {
    /// Stable name.
    pub name: String,
    /// Capability tags, e.g. `role:reviewer`, `tool:websearch`.
    pub capabilities: Vec<String>,
}

impl Agent {
    /// This agent's content-addressed id.
    ///
    /// Derived from the name alone: capabilities change over an agent's life,
    /// and an identity that changed when a capability was added would not be
    /// durable, which is the one thing an identity must be.
    pub fn id(&self) -> NodeId {
        ContentHasher::new(NodeType::Agent)
            .field(&self.name)
            .finish()
    }
}

/// One container or session instance. Immutable once ended.
///
/// Over MCP a Run is one write call. A Run was meant as a session, but the MCP
/// transport stopped having sessions (SEP-2567), and a server that keys a Run
/// on something the protocol no longer carries writes one per request anyway —
/// which is what the live graph showed: 927 runs for 925 nodes, all attributed
/// to one agent. So the write call is the unit, and it carries what a session
/// would have: who wrote (`ran-as`), when (`started`), and for which project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    /// RFC 3339 start time.
    pub started: String,
    /// RFC 3339 end time, absent while the run is in flight.
    pub ended: Option<String>,
    /// Image or binary identity the run executed.
    pub image: String,
    /// Host it ran on.
    pub host: String,
    /// The project the run worked on, when the writer was registered for one.
    ///
    /// One graph serves every project on the machine. This is what lets a read
    /// default to the reader's own project instead of briefing a session on
    /// another repository's beliefs.
    pub project: Option<String>,
    /// The track the write belongs to (docs/06 §2.1). Provenance, fixed at write time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// The part the write plays in its track.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<RunMark>,
}

/// The part a write plays in a track; the `CHECK` on `run.mark` is generated
/// from [`RunMark::ALL`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMark {
    /// Opens or rebriefs a track.
    Brief,
    /// The state of a track for the next agent.
    Handoff,
    /// Closes a track.
    Close,
    /// An instruction addressed to a track's agents.
    Directive,
    /// A ready-to-push entry.
    Push,
    /// How a finished step went.
    Outcome,
}

impl RunMark {
    /// All values, for schema generation.
    pub const ALL: [RunMark; 6] = [
        Self::Brief,
        Self::Handoff,
        Self::Close,
        Self::Directive,
        Self::Push,
        Self::Outcome,
    ];

    /// SQL and wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Brief => "brief",
            Self::Handoff => "handoff",
            Self::Close => "close",
            Self::Directive => "directive",
            Self::Push => "push",
            Self::Outcome => "outcome",
        }
    }
}

impl std::str::FromStr for RunMark {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|m| m.as_str() == s).ok_or(())
    }
}

impl Run {
    /// This run's content-addressed id.
    ///
    /// `ended` is deliberately excluded: a run's identity must not change when
    /// it finishes, or every `produced-by` edge written mid-run would dangle.
    /// A `Run` is immutable once ended; recording the end is the one
    /// permitted mutation, and it is applied as an UPDATE by the writer rather
    /// than producing a second node.
    ///
    /// `project` is mixed in only when present, so a run written before
    /// projects existed keeps the id it has always had.
    pub fn id(&self) -> NodeId {
        let mut hasher = ContentHasher::new(NodeType::Run);
        hasher
            .field(&self.started)
            .field(&self.image)
            .field(&self.host);
        if let Some(project) = &self.project {
            hasher.field(project);
        }
        // Likewise `track` and `mark`: only when set, so every existing Run
        // keeps its id. A fixed tag keeps `track` and `mark` apart when only
        // one of them is set.
        if let Some(track) = &self.track {
            hasher.field("track").field(track);
        }
        if let Some(mark) = self.mark {
            hasher.field("mark").field(mark.as_str());
        }
        hasher.finish()
    }
}

/// A configuration that claims hold under.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Short name, e.g. `ekf2-baseline`.
    pub name: String,
    /// The key/value pairs that define it.
    pub values: Vec<(String, String)>,
}

impl Config {
    /// This configuration's content-addressed id.
    ///
    /// Keys are sorted before hashing so that two agents listing the same pairs
    /// in different orders produce the same `Config` node rather than two rival
    /// ones that would silently partition every claim written under them.
    pub fn id(&self) -> NodeId {
        let mut sorted = self.values.clone();
        sorted.sort();
        let mut hasher = ContentHasher::new(NodeType::Config);
        hasher.field(&self.name);
        for (k, v) in &sorted {
            hasher.field(k).field(v);
        }
        hasher.finish()
    }
}
