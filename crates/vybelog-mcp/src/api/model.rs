//! The API's contract (docs/08 §4.2, §4.5): what each read returns, converted
//! from the graph's rows. Each type derives `JsonSchema`; the schema is written
//! to `harnesses/shared/src/api.schema.json` by `tests/api_schema.rs`, and the
//! harnesses' TypeScript types are generated from it.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use schemars::JsonSchema;
use serde::Serialize;
use vybelog_graph::GraphError;
use vybelog_graph::pushes::{PushRow, PushState};
use vybelog_graph::queries::{
    Belief, ClaimRow, ContradictionRow, EvidenceRow, HistoryStep, NeighbourRow, NodeBrief,
    QuestionRow, Voiding,
};
use vybelog_graph::tracks::{Note, Section};

/// One page of a list, read at the commit `at`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    /// The cursor of the next page, or `null` on the last.
    pub next: Option<String>,
    /// On the last page: whether the read's window held more than it returned.
    pub more_available: bool,
    /// On the last page: ids the window fetched but could not hold.
    pub withheld: Vec<String>,
    /// The commit every page of this list is read at.
    pub at: String,
}

/// A node, as a reader recognises it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct NodeDto {
    pub id: String,
    pub node_type: String,
    pub label: String,
    /// Its lifecycle: `active`, `superseded`, `retracted`, `open`, `answered`, ...
    pub state: Vec<String>,
    pub detail: Vec<String>,
}

impl From<NodeBrief> for NodeDto {
    fn from(b: NodeBrief) -> Self {
        NodeDto {
            id: b.id,
            node_type: b.node_type,
            label: b.label,
            state: b.state,
            detail: b.detail,
        }
    }
}

/// One edge touching a node.
#[derive(Debug, Serialize, JsonSchema)]
pub struct NeighbourDto {
    /// `out` when the node is the source, `in` when it is the destination.
    pub direction: String,
    pub etype: String,
    pub other: NodeDto,
    pub reason: Option<String>,
    /// Why it was voided, when it was asserted by mistake.
    pub voided: Option<String>,
}

impl From<NeighbourRow> for NeighbourDto {
    fn from(n: NeighbourRow) -> Self {
        NeighbourDto {
            direction: n.direction.to_owned(),
            etype: n.etype,
            other: n.other.into(),
            reason: n.reason,
            voided: n.voided,
        }
    }
}

/// A node's edges of one type and direction.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EdgeGroup {
    pub etype: String,
    pub direction: String,
    /// How many there are, of which at most [`GROUP_SHOWN`] are listed.
    pub count: usize,
    pub items: Vec<NeighbourDto>,
}

/// The most edges of one group a node read lists.
pub const GROUP_SHOWN: usize = 20;

/// A node and its edges, grouped (the explorer's Focus).
#[derive(Debug, Serialize, JsonSchema)]
pub struct NodeView {
    pub node: NodeDto,
    pub groups: Vec<EdgeGroup>,
    /// Whether the node has more edges than the read fetched.
    pub more_available: bool,
    pub withheld: Vec<String>,
    pub at: String,
    /// The tracks it was written on: where its story is.
    pub tracks: Vec<String>,
}

/// A node a traversal reached (docs/08 §4.4).
#[derive(Debug, Serialize, JsonSchema)]
pub struct ReachedDto {
    pub id: String,
    pub node_type: String,
    pub label: String,
    /// Hops from the start: its least.
    pub depth: u32,
    pub written: Option<String>,
}

/// An edge between two nodes a traversal reached.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WalkedDto {
    pub src: String,
    pub dst: String,
    pub etype: String,
}

/// What a traversal reached, nearest first, and what it left out.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TraversalDto {
    pub nodes: Vec<ReachedDto>,
    pub edges: Vec<WalkedDto>,
    /// How many it reached before the cap.
    pub reached: usize,
    /// The cap left some out: the farthest.
    pub cut: bool,
    /// The time limit cut it: nothing was read.
    pub timed_out: bool,
    pub depth: u32,
    pub cap: usize,
}

/// One step of a path.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PathStepDto {
    pub id: String,
    pub node_type: String,
    pub label: String,
    /// The edge stepped along to reach it.
    pub etype: String,
    /// Along the edge, source to destination; false is against it.
    pub forward: bool,
}

/// The shortest path between two nodes, within its depth.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PathDto {
    pub from: NodeDto,
    pub found: bool,
    /// From the first step after `from` to `to`.
    pub steps: Vec<PathStepDto>,
    pub max_depth: u32,
    pub timed_out: bool,
}

/// A node of a track's story.
#[derive(Debug, Serialize, JsonSchema)]
pub struct StoryItemDto {
    pub id: String,
    pub node_type: String,
    pub label: String,
    /// `brief`, `handoff`, `close`, `directive`, `push` or `outcome`.
    pub mark: Option<String>,
    pub written: String,
}

/// A track's nodes, oldest first.
#[derive(Debug, Serialize, JsonSchema)]
pub struct StoryDto {
    pub track: String,
    pub items: Vec<StoryItemDto>,
    /// There were more than were read.
    pub more: bool,
}

/// An edge, with its reason and its voidings (the explorer's edge inspector).
#[derive(Debug, Serialize, JsonSchema)]
pub struct EdgeDto {
    pub etype: String,
    pub src: String,
    pub dst: String,
    pub reason: Option<String>,
    /// Each time it was voided as a mistake: none while it stands.
    pub voidings: Vec<VoidingDto>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct VoidingDto {
    pub reason: String,
    pub by: Option<String>,
    pub at: String,
}

impl From<Voiding> for VoidingDto {
    fn from(v: Voiding) -> Self {
        VoidingDto {
            reason: v.reason,
            by: v.by,
            at: v.at,
        }
    }
}

/// One step of a supersession chain (the explorer's Lineage).
#[derive(Debug, Serialize, JsonSchema)]
pub struct HistoryStepDto {
    /// Negative towards newer beliefs, positive towards older ones.
    pub depth: i32,
    pub etype: String,
    pub newer_id: String,
    pub older_id: String,
    pub older_text: String,
    pub reason: String,
    pub voided: Vec<VoidingDto>,
}

impl From<HistoryStep> for HistoryStepDto {
    fn from(h: HistoryStep) -> Self {
        HistoryStepDto {
            depth: h.depth,
            etype: h.etype,
            newer_id: h.newer_id,
            older_id: h.older_id,
            older_text: h.older_text,
            reason: h.reason,
            voided: h.voided.into_iter().map(Into::into).collect(),
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct EvidenceDto {
    pub via: String,
    pub id: String,
    pub node_type: String,
    pub detail: String,
}

impl From<EvidenceRow> for EvidenceDto {
    fn from(e: EvidenceRow) -> Self {
        EvidenceDto {
            via: e.via,
            id: e.id,
            node_type: e.node_type,
            detail: e.detail,
        }
    }
}

/// A claim, decision or open question that matched a search.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BeliefDto {
    pub id: String,
    pub node_type: String,
    pub text: String,
    pub kind: Option<String>,
    pub rationale: Option<String>,
    pub n: Option<i64>,
    pub sigma: Option<f64>,
    pub method: Option<String>,
    pub written: Option<String>,
}

impl From<Belief> for BeliefDto {
    fn from(b: Belief) -> Self {
        BeliefDto {
            id: b.id,
            node_type: b.node_type,
            text: b.text,
            kind: b.kind,
            rationale: b.rationale,
            n: b.n,
            sigma: b.sigma,
            method: b.method,
            written: b.written,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct QuestionDto {
    pub id: String,
    pub text: String,
    pub written: Option<String>,
}

impl From<QuestionRow> for QuestionDto {
    fn from(q: QuestionRow) -> Self {
        QuestionDto {
            id: q.id,
            text: q.text,
            written: q.written,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ContradictionDto {
    pub claim_a: String,
    pub text_a: String,
    pub config_a: String,
    pub claim_b: String,
    pub text_b: String,
    pub config_b: String,
    pub reason: Option<String>,
    /// The two sides hold under different configurations.
    pub cross_config: bool,
}

impl From<ContradictionRow> for ContradictionDto {
    fn from(c: ContradictionRow) -> Self {
        ContradictionDto {
            claim_a: c.claim_a,
            text_a: c.text_a,
            config_a: c.config_a,
            claim_b: c.claim_b,
            text_b: c.text_b,
            config_b: c.config_b,
            reason: c.reason,
            cross_config: c.cross_config,
        }
    }
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct ClaimDto {
    pub id: String,
    pub text: String,
    pub kind: String,
    /// Derived: `active`, `superseded`, `retracted`, ...
    pub status: String,
    pub config_id: String,
    pub n: Option<i64>,
    pub metric: Option<String>,
    pub value: Option<f64>,
    pub sigma: Option<f64>,
    pub method: Option<String>,
    pub written: Option<String>,
}

impl From<ClaimRow> for ClaimDto {
    fn from(c: ClaimRow) -> Self {
        ClaimDto {
            id: c.id,
            text: c.text,
            kind: c.kind,
            status: c.effective_status,
            config_id: c.config_id,
            n: c.n,
            metric: c.metric,
            value: c.value,
            sigma: c.sigma,
            method: c.method,
            written: c.written,
        }
    }
}

/// A directive standing for a track: shown until the track's next handoff.
#[derive(Debug, Serialize, JsonSchema)]
pub struct DirectiveDto {
    pub id: String,
    pub track: String,
    pub text: String,
}

/// An entry ready to push.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PushDto {
    pub id: String,
    pub repo: String,
    pub branch: String,
    pub commit: String,
    pub checks: String,
    pub after: Vec<String>,
    /// `pending`, `pushed`, `moved` (with `beyond`), or `unknown`.
    pub state: String,
    pub beyond: Option<u32>,
    pub writer: String,
    pub track: Option<String>,
    pub waits: Vec<String>,
    pub cycle: bool,
}

impl From<PushRow> for PushDto {
    fn from(p: PushRow) -> Self {
        let (state, beyond) = match p.state {
            PushState::Pending => ("pending", None),
            PushState::Pushed => ("pushed", None),
            PushState::Moved { beyond } => ("moved", Some(beyond)),
            PushState::Unknown(_) => ("unknown", None),
        };
        PushDto {
            id: p.id.to_string(),
            repo: p.repo.display().to_string(),
            branch: p.branch,
            commit: p.commit,
            checks: p.checks,
            after: p.after,
            state: state.to_owned(),
            beyond,
            writer: p.writer,
            track: p.track,
            waits: p.waits,
            cycle: p.cycle,
        }
    }
}

/// What needs a person (the Inbox).
#[derive(Debug, Serialize, JsonSchema)]
pub struct InboxDto {
    pub questions: Page<QuestionDto>,
    pub contradictions: Page<ContradictionDto>,
    pub directives: Vec<DirectiveDto>,
    pub pushes: Vec<PushDto>,
}

/// The counts the status item shows.
#[derive(Debug, Serialize, JsonSchema)]
pub struct StatusDto {
    pub project: Option<String>,
    /// The graph answered.
    pub ready: bool,
    /// The head commit: a watch started here sees what is written next.
    pub at: String,
    pub open_questions: usize,
    pub contradictions: usize,
    /// Open owed items; only for a project.
    pub owed_open: Option<usize>,
    /// The agent asked about, and its track.
    pub agent: Option<String>,
    pub track: Option<String>,
    /// Directives standing for that track.
    pub directives: usize,
    /// What that agent holds now, by name (`heavy`, `cpu`, `vm`, ...).
    pub holds: Vec<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct NoteDto {
    pub id: String,
    pub text: String,
    pub written: String,
    pub writer: String,
}

impl From<Note> for NoteDto {
    fn from(n: Note) -> Self {
        NoteDto {
            id: n.id.to_string(),
            text: n.text,
            written: n.written,
            writer: n.writer,
        }
    }
}

/// A marked section of a brief: `## constraints`, `## order`, ...
#[derive(Debug, Serialize, JsonSchema)]
pub struct SectionDto {
    pub name: Option<String>,
    pub body: String,
}

impl From<Section> for SectionDto {
    fn from(s: Section) -> Self {
        SectionDto {
            name: s.name,
            body: s.body,
        }
    }
}

/// One open track, in a list.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackSummaryDto {
    pub name: String,
    pub brief: Option<String>,
    pub last_handoff: Option<String>,
    pub last_handoff_at: Option<String>,
    pub handoffs: usize,
    pub open_questions: usize,
    pub last_write: Option<String>,
}

/// One track in full.
#[derive(Debug, Serialize, JsonSchema)]
pub struct TrackDto {
    pub name: String,
    pub open: bool,
    pub brief: Option<NoteDto>,
    /// The brief's marked sections.
    pub sections: Vec<SectionDto>,
    /// Oldest first.
    pub handoffs: Vec<NoteDto>,
    pub closed_by: Option<NoteDto>,
    pub directives: Vec<DirectiveDto>,
}

/// An owed item (docs/07), with its state derived.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OwedDto {
    pub n: u32,
    /// `OW-<n>`.
    pub ow: String,
    pub id: String,
    pub text: String,
    pub areas: Vec<String>,
    pub trigger: Option<String>,
    /// `open`, `returned`, `on-track`, `waiting`, `done`, `closed` or `replaced`.
    pub state: String,
    /// What the state names: the tracks, what it waits on, what did or closed it.
    pub state_detail: Vec<String>,
    pub tracks: Vec<String>,
    pub left_by: Option<String>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct BranchDto {
    pub name: String,
    pub ahead: Option<i64>,
}

/// The track an agent's writes land on, decided as a write's would be.
#[derive(Debug, Serialize, JsonSchema)]
pub struct AgentTrackDto {
    pub agent: String,
    pub role: String,
    pub track: Option<String>,
    /// Which rule decided it: `bound by resume`, `matched to your role`, `none`.
    pub source: String,
}

/// An edge a watched node asserted that changes how another is read.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EdgeRef {
    pub etype: String,
    pub to: String,
}

/// A node as the event stream reports it (`event: node`).
#[derive(Debug, Serialize, JsonSchema)]
pub struct EventDto {
    pub id: String,
    pub kind: String,
    pub writer: Option<String>,
    pub project: Option<String>,
    pub written: String,
    pub text: String,
    pub track: Option<String>,
    /// `brief`, `handoff`, `close`, `directive`, `push` or `outcome`.
    pub mark: Option<String>,
    pub edges: Vec<EdgeRef>,
}

/// One holding or request on the machine (docs/06 §5).
#[derive(Debug, Serialize, JsonSchema)]
pub struct HoldDto {
    pub name: String,
    pub holder: String,
    pub agent: String,
    pub track: Option<String>,
    pub purpose: String,
    pub weight: u32,
    /// `held` or `waiting`.
    pub state: String,
    /// `held`, `waiting`, `dead`, `orphaned` or `unknown` (another pid namespace).
    pub status: String,
    /// When it was granted, or asked for while it waits.
    pub since: String,
    pub expect_min: Option<u32>,
    /// What a waiting request waits on.
    pub note: Option<String>,
    /// `OVERDUE (...)` past the minutes its holder expected, `IDLE (...)` while
    /// others wait: the lock crate's own flags, as `vybelog lock list` marks them.
    pub flags: Vec<String>,
}

/// The machine: holds, recorded processes, and the counted resources' summaries.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MachineDto {
    pub holds: Vec<HoldDto>,
    /// `lock list`'s lines, OVERDUE, IDLE, DEAD and ORPHANED marked.
    pub lines: Vec<String>,
    /// `vybelog running`'s lines; a stop command is shown, never run.
    pub running: Vec<String>,
    /// A line per counted resource, the figure held never capped (OW-1).
    pub summaries: Vec<String>,
    pub lock_dir: String,
    pub running_dir: Option<String>,
}

/// One declared resource, resolved for this machine, with its use now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ResourceDto {
    pub name: String,
    pub capacity: u32,
    pub unit: String,
    /// Granted only while MemAvailable covers the weight plus `reserve`.
    pub check_available: bool,
    pub reserve: u32,
    /// Held now, not capped at the capacity.
    pub held: u32,
    pub free: u32,
    /// Held above the capacity, after a cut.
    pub over: u32,
    pub queued: usize,
    /// The agents holding it.
    pub holders: Vec<String>,
}

/// `cpu`'s pool, by core.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CpuDto {
    pub pool: Vec<u32>,
    pub reserved: Vec<u32>,
    /// The machine's cores, each as its CPUs.
    pub cores: Vec<Vec<u32>>,
    /// No new grant at this package temperature or more; 0 is no gate.
    pub max_temp_c: u32,
    pub temp_c: Option<f64>,
}

/// The lock table in force (docs/08 §5.3).
#[derive(Debug, Serialize, JsonSchema)]
pub struct ResourcesDto {
    /// `file`, or `built-in` where there is none.
    pub source: String,
    pub path: String,
    /// The file's content hash, which a write names; `none` for no file.
    pub hash: String,
    pub text: Option<String>,
    /// The built-in table as the text of a file: where an edit starts when there
    /// is no file, since a file replaces the built-in table whole.
    pub builtin_text: String,
    /// Why the file is not in force, when it does not parse.
    pub problem: Option<String>,
    pub resources: Vec<ResourceDto>,
    pub cpu: Option<CpuDto>,
    /// `vybelog lock check`'s lines.
    pub described: Vec<String>,
    pub lock_dir: String,
    pub running_dir: Option<String>,
}

/// What a proposed table would do to the holds and requests there are now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct EffectDto {
    pub name: String,
    pub held: u32,
    pub capacity: u32,
    /// Held above the new capacity: no new grant until holders let go.
    pub over: u32,
    /// Waiting requests the new table could grant at once.
    pub could_grant: Vec<String>,
    /// Waiting requests the new table can never grant: they end.
    pub never: Vec<String>,
}

/// A proposed table, checked by the lock crate's own parser.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CheckDto {
    pub resources: Vec<ResourceDto>,
    pub cpu: Option<CpuDto>,
    pub described: Vec<String>,
    pub effect: Vec<EffectDto>,
}

/// A table written: the decision recording it, and the new hash.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WriteDto {
    pub decision: String,
    pub hash: String,
    pub effect: Vec<EffectDto>,
}

/// A holding that began, changed or ended (`event: lock`, without an id: tier-0
/// is read where it lives, not replayed).
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LockEventDto {
    pub name: String,
    pub holder: String,
    pub agent: String,
    pub purpose: String,
    pub weight: u32,
    /// `held`, `waiting` or `released`.
    pub state: String,
}

/// Every type the API returns, for the schema (`tests/api_schema.rs`).
#[derive(Debug, Serialize, JsonSchema)]
pub struct ApiSchema {
    pub status: StatusDto,
    pub search: Page<BeliefDto>,
    pub node: NodeView,
    pub nodes: Page<NodeDto>,
    pub history: Page<HistoryStepDto>,
    pub evidence: Page<EvidenceDto>,
    pub inbox: InboxDto,
    pub claims: Page<ClaimDto>,
    pub contradictions: Page<ContradictionDto>,
    pub tracks: Page<TrackSummaryDto>,
    pub track: TrackDto,
    pub owed: Page<OwedDto>,
    pub owed_item: OwedDto,
    pub pushes: Page<PushDto>,
    pub branches: Vec<BranchDto>,
    pub agent_track: AgentTrackDto,
    pub event: EventDto,
    pub lock_event: LockEventDto,
    pub machine: MachineDto,
    pub resources: ResourcesDto,
    pub resources_check: CheckDto,
    pub resources_write: WriteDto,
    pub written: WrittenDto,
    pub released: ReleasedDto,
    pub broken: BrokenDto,
    pub hops: TraversalDto,
    pub path: PathDto,
    pub story: StoryDto,
    pub edges: Vec<EdgeDto>,
    pub error: ErrorDto,
}

/// A graph write from the interface: the tool's own text, and the node it wrote.
#[derive(Debug, Serialize, JsonSchema)]
pub struct WrittenDto {
    /// The node the write made, when it made one.
    pub id: Option<String>,
    /// What the tool said, as a model calling it would read it.
    pub text: String,
}

/// Holdings a release ended, as `vybelog lock release` prints them.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ReleasedDto {
    pub released: Vec<String>,
}

/// What breaking a lock did, or would do without `force`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BrokenDto {
    /// One line for each holder: cleared, cut off, would be cut off, left alone.
    pub lines: Vec<String>,
    /// A live holder was not cut off, for want of `force`.
    pub refused: bool,
    /// A holder was left alone whatever `force` said.
    pub left_alone: bool,
}

/// What a refused or failed request returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ErrorDto {
    pub error: String,
}

/// A request that failed: its status and why.
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl ApiError {
    pub fn bad(why: impl Into<String>) -> Self {
        ApiError(StatusCode::BAD_REQUEST, why.into())
    }
    pub fn missing(why: impl Into<String>) -> Self {
        ApiError(StatusCode::NOT_FOUND, why.into())
    }
}

impl From<GraphError> for ApiError {
    fn from(e: GraphError) -> Self {
        match e {
            GraphError::Vocab(_) | GraphError::Branch(_) => ApiError::bad(e.to_string()),
            other => ApiError(StatusCode::INTERNAL_SERVER_ERROR, other.to_string()),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorDto { error: self.1 })).into_response()
    }
}
