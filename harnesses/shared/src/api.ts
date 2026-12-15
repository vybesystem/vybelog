// GENERATED FILE - do not edit. `bun run gen:api` writes it from api.schema.json,
// which vybelog-mcp's tests/api_schema.rs writes from the JSON API's types.

/** One page of a list, read at the commit `at`. */
export interface Page<T> {
  /** The commit every page of this list is read at. */
  at: string;
  items: T[];
  /** On the last page: whether the read's window held more than it returned. */
  more_available: boolean;
  /** The cursor of the next page, or `null` on the last. */
  next?: string | null;
  /** On the last page: ids the window fetched but could not hold. */
  withheld: string[];
}

/** The track an agent's writes land on, decided as a write's would be. */
export interface AgentTrackDto {
  agent: string;
  role: string;
  /** Which rule decided it: `bound by resume`, `matched to your role`, `none`. */
  source: string;
  track?: string | null;
}

/** A claim, decision or open question that matched a search. */
export interface BeliefDto {
  id: string;
  kind?: string | null;
  method?: string | null;
  n?: number | null;
  node_type: string;
  rationale?: string | null;
  sigma?: number | null;
  text: string;
  written?: string | null;
}

export interface BranchDto {
  ahead?: number | null;
  name: string;
}

/** What breaking a lock did, or would do without `force`. */
export interface BrokenDto {
  /** A holder was left alone whatever `force` said. */
  left_alone: boolean;
  /** One line for each holder: cleared, cut off, would be cut off, left alone. */
  lines: string[];
  /** A live holder was not cut off, for want of `force`. */
  refused: boolean;
}

/** A proposed table, checked by the lock crate's own parser. */
export interface CheckDto {
  cpu?: CpuDto | null;
  described: string[];
  effect: EffectDto[];
  resources: ResourceDto[];
}

export interface ClaimDto {
  config_id: string;
  id: string;
  kind: string;
  method?: string | null;
  metric?: string | null;
  n?: number | null;
  sigma?: number | null;
  /** Derived: `active`, `superseded`, `retracted`, ... */
  status: string;
  text: string;
  value?: number | null;
  written?: string | null;
}

export interface ContradictionDto {
  claim_a: string;
  claim_b: string;
  config_a: string;
  config_b: string;
  /** The two sides hold under different configurations. */
  cross_config: boolean;
  reason?: string | null;
  text_a: string;
  text_b: string;
}

/** `cpu`'s pool, by core. */
export interface CpuDto {
  /** The machine's cores, each as its CPUs. */
  cores: number[][];
  /** No new grant at this package temperature or more; 0 is no gate. */
  max_temp_c: number;
  pool: number[];
  reserved: number[];
  temp_c?: number | null;
}

/** A directive standing for a track: shown until the track's next handoff. */
export interface DirectiveDto {
  id: string;
  text: string;
  track: string;
}

/** An edge, with its reason and its voidings (the explorer's edge inspector). */
export interface EdgeDto {
  dst: string;
  etype: string;
  reason?: string | null;
  src: string;
  /** Each time it was voided as a mistake: none while it stands. */
  voidings: VoidingDto[];
}

/** A node's edges of one type and direction. */
export interface EdgeGroup {
  /** How many there are, of which at most [`GROUP_SHOWN`] are listed. */
  count: number;
  direction: string;
  etype: string;
  items: NeighbourDto[];
}

/** An edge a watched node asserted that changes how another is read. */
export interface EdgeRef {
  etype: string;
  to: string;
}

/** What a proposed table would do to the holds and requests there are now. */
export interface EffectDto {
  capacity: number;
  /** Waiting requests the new table could grant at once. */
  could_grant: string[];
  held: number;
  name: string;
  /** Waiting requests the new table can never grant: they end. */
  never: string[];
  /** Held above the new capacity: no new grant until holders let go. */
  over: number;
}

/** What a refused or failed request returns. */
export interface ErrorDto {
  error: string;
}

/** A node as the event stream reports it (`event: node`). */
export interface EventDto {
  edges: EdgeRef[];
  id: string;
  kind: string;
  /** `brief`, `handoff`, `close`, `directive`, `push` or `outcome`. */
  mark?: string | null;
  project?: string | null;
  text: string;
  track?: string | null;
  writer?: string | null;
  written: string;
}

export interface EvidenceDto {
  detail: string;
  id: string;
  node_type: string;
  via: string;
}

/** One step of a supersession chain (the explorer's Lineage). */
export interface HistoryStepDto {
  /** Negative towards newer beliefs, positive towards older ones. */
  depth: number;
  etype: string;
  newer_id: string;
  older_id: string;
  older_text: string;
  reason: string;
  voided: VoidingDto[];
}

/** One holding or request on the machine (docs/06 §5). */
export interface HoldDto {
  agent: string;
  expect_min?: number | null;
  /** `OVERDUE (...)` past the minutes its holder expected, `IDLE (...)` while others wait: the lock crate's own flags, as `vybelog lock list` marks them. */
  flags: string[];
  holder: string;
  name: string;
  /** What a waiting request waits on. */
  note?: string | null;
  purpose: string;
  /** When it was granted, or asked for while it waits. */
  since: string;
  /** `held` or `waiting`. */
  state: string;
  /** `held`, `waiting`, `dead`, `orphaned` or `unknown` (another pid namespace). */
  status: string;
  track?: string | null;
  weight: number;
}

/** What needs a person (the Inbox). */
export interface InboxDto {
  contradictions: Page<ContradictionDto>;
  directives: DirectiveDto[];
  pushes: PushDto[];
  questions: Page<QuestionDto>;
}

/** A holding that began, changed or ended (`event: lock`, without an id: tier-0 is read where it lives, not replayed). */
export interface LockEventDto {
  agent: string;
  holder: string;
  name: string;
  purpose: string;
  /** `held`, `waiting` or `released`. */
  state: string;
  weight: number;
}

/** The machine: holds, recorded processes, and the counted resources' summaries. */
export interface MachineDto {
  holds: HoldDto[];
  /** `lock list`'s lines, OVERDUE, IDLE, DEAD and ORPHANED marked. */
  lines: string[];
  lock_dir: string;
  /** `vybelog running`'s lines; a stop command is shown, never run. */
  running: string[];
  running_dir?: string | null;
  /** A line per counted resource, the figure held never capped (OW-1). */
  summaries: string[];
}

/** One edge touching a node. */
export interface NeighbourDto {
  /** `out` when the node is the source, `in` when it is the destination. */
  direction: string;
  etype: string;
  other: NodeDto;
  reason?: string | null;
  /** Why it was voided, when it was asserted by mistake. */
  voided?: string | null;
}

/** A node, as a reader recognises it. */
export interface NodeDto {
  detail: string[];
  id: string;
  label: string;
  node_type: string;
  /** Its lifecycle: `active`, `superseded`, `retracted`, `open`, `answered`, ... */
  state: string[];
}

/** A node and its edges, grouped (the explorer's Focus). */
export interface NodeView {
  at: string;
  groups: EdgeGroup[];
  /** Whether the node has more edges than the read fetched. */
  more_available: boolean;
  node: NodeDto;
  /** The tracks it was written on: where its story is. */
  tracks: string[];
  withheld: string[];
}

export interface NoteDto {
  id: string;
  text: string;
  writer: string;
  written: string;
}

/** An owed item (docs/07), with its state derived. */
export interface OwedDto {
  areas: string[];
  id: string;
  left_by?: string | null;
  n: number;
  /** `OW-<n>`. */
  ow: string;
  /** `open`, `returned`, `on-track`, `waiting`, `done`, `closed` or `replaced`. */
  state: string;
  /** What the state names: the tracks, what it waits on, what did or closed it. */
  state_detail: string[];
  text: string;
  tracks: string[];
  trigger?: string | null;
}

/** The shortest path between two nodes, within its depth. */
export interface PathDto {
  found: boolean;
  from: NodeDto;
  max_depth: number;
  /** From the first step after `from` to `to`. */
  steps: PathStepDto[];
  timed_out: boolean;
}

/** One step of a path. */
export interface PathStepDto {
  /** The edge stepped along to reach it. */
  etype: string;
  /** Along the edge, source to destination; false is against it. */
  forward: boolean;
  id: string;
  label: string;
  node_type: string;
}

/** An entry ready to push. */
export interface PushDto {
  after: string[];
  beyond?: number | null;
  branch: string;
  checks: string;
  commit: string;
  cycle: boolean;
  id: string;
  repo: string;
  /** `pending`, `pushed`, `moved` (with `beyond`), or `unknown`. */
  state: string;
  track?: string | null;
  waits: string[];
  writer: string;
}

export interface QuestionDto {
  id: string;
  text: string;
  written?: string | null;
}

/** A node a traversal reached (docs/08 §4.4). */
export interface ReachedDto {
  /** Hops from the start: its least. */
  depth: number;
  id: string;
  label: string;
  node_type: string;
  written?: string | null;
}

/** Holdings a release ended, as `vybelog lock release` prints them. */
export interface ReleasedDto {
  released: string[];
}

/** One declared resource, resolved for this machine, with its use now. */
export interface ResourceDto {
  capacity: number;
  /** Granted only while MemAvailable covers the weight plus `reserve`. */
  check_available: boolean;
  free: number;
  /** Held now, not capped at the capacity. */
  held: number;
  /** The agents holding it. */
  holders: string[];
  name: string;
  /** Held above the capacity, after a cut. */
  over: number;
  queued: number;
  reserve: number;
  unit: string;
}

/** The lock table in force (docs/08 §5.3). */
export interface ResourcesDto {
  /** The built-in table as the text of a file: where an edit starts when there is no file, since a file replaces the built-in table whole. */
  builtin_text: string;
  cpu?: CpuDto | null;
  /** `vybelog lock check`'s lines. */
  described: string[];
  /** The file's content hash, which a write names; `none` for no file. */
  hash: string;
  lock_dir: string;
  path: string;
  /** Why the file is not in force, when it does not parse. */
  problem?: string | null;
  resources: ResourceDto[];
  running_dir?: string | null;
  /** `file`, or `built-in` where there is none. */
  source: string;
  text?: string | null;
}

/** A marked section of a brief: `## constraints`, `## order`, ... */
export interface SectionDto {
  body: string;
  name?: string | null;
}

/** The counts the status item shows. */
export interface StatusDto {
  /** The agent asked about, and its track. */
  agent?: string | null;
  /** The head commit: a watch started here sees what is written next. */
  at: string;
  contradictions: number;
  /** Directives standing for that track. */
  directives: number;
  /** What that agent holds now, by name (`heavy`, `cpu`, `vm`, ...). */
  holds: string[];
  open_questions: number;
  /** Open owed items; only for a project. */
  owed_open?: number | null;
  project?: string | null;
  /** The graph answered. */
  ready: boolean;
  track?: string | null;
}

/** A track's nodes, oldest first. */
export interface StoryDto {
  items: StoryItemDto[];
  /** There were more than were read. */
  more: boolean;
  track: string;
}

/** A node of a track's story. */
export interface StoryItemDto {
  id: string;
  label: string;
  /** `brief`, `handoff`, `close`, `directive`, `push` or `outcome`. */
  mark?: string | null;
  node_type: string;
  written: string;
}

/** One track in full. */
export interface TrackDto {
  brief?: NoteDto | null;
  closed_by?: NoteDto | null;
  directives: DirectiveDto[];
  /** Oldest first. */
  handoffs: NoteDto[];
  name: string;
  open: boolean;
  /** The brief's marked sections. */
  sections: SectionDto[];
}

/** One open track, in a list. */
export interface TrackSummaryDto {
  brief?: string | null;
  handoffs: number;
  last_handoff?: string | null;
  last_handoff_at?: string | null;
  last_write?: string | null;
  name: string;
  open_questions: number;
}

/** What a traversal reached, nearest first, and what it left out. */
export interface TraversalDto {
  cap: number;
  /** The cap left some out: the farthest. */
  cut: boolean;
  depth: number;
  edges: WalkedDto[];
  nodes: ReachedDto[];
  /** How many it reached before the cap. */
  reached: number;
  /** The time limit cut it: nothing was read. */
  timed_out: boolean;
}

export interface VoidingDto {
  at: string;
  by?: string | null;
  reason: string;
}

/** An edge between two nodes a traversal reached. */
export interface WalkedDto {
  dst: string;
  etype: string;
  src: string;
}

/** A table written: the decision recording it, and the new hash. */
export interface WriteDto {
  decision: string;
  effect: EffectDto[];
  hash: string;
}

/** A graph write from the interface: the tool's own text, and the node it wrote. */
export interface WrittenDto {
  /** The node the write made, when it made one. */
  id?: string | null;
  /** What the tool said, as a model calling it would read it. */
  text: string;
}

// What each read returns.
export type AgentTrackResponse = AgentTrackDto;
export type BranchesResponse = BranchDto[];
export type BrokenResponse = BrokenDto;
export type ClaimsResponse = Page<ClaimDto>;
export type ContradictionsResponse = Page<ContradictionDto>;
export type EdgesResponse = EdgeDto[];
export type ErrorResponse = ErrorDto;
export type EventResponse = EventDto;
export type EvidenceResponse = Page<EvidenceDto>;
export type HistoryResponse = Page<HistoryStepDto>;
export type HopsResponse = TraversalDto;
export type InboxResponse = InboxDto;
export type LockEventResponse = LockEventDto;
export type MachineResponse = MachineDto;
export type NodeResponse = NodeView;
export type NodesResponse = Page<NodeDto>;
export type OwedResponse = Page<OwedDto>;
export type OwedItemResponse = OwedDto;
export type PathResponse = PathDto;
export type PushesResponse = Page<PushDto>;
export type ReleasedResponse = ReleasedDto;
export type ResourcesResponse = ResourcesDto;
export type ResourcesCheckResponse = CheckDto;
export type ResourcesWriteResponse = WriteDto;
export type SearchResponse = Page<BeliefDto>;
export type StatusResponse = StatusDto;
export type StoryResponse = StoryDto;
export type TrackResponse = TrackDto;
export type TracksResponse = Page<TrackSummaryDto>;
export type WrittenResponse = WrittenDto;
