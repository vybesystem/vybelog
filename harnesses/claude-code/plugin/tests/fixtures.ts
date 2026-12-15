// What the API answers in the pane's tests: the same graph the opencode plugin's
// tests read (harnesses/opencode/test/tui), so the two interfaces are held to one
// set of answers.

import type {
  HistoryStepDto,
  InboxDto,
  MachineDto,
  NeighbourDto,
  NodeDto,
  NodeView,
  OwedDto,
  Page,
  ResourcesDto,
  TrackDto,
  TrackSummaryDto,
} from "../hooks/shared/api";

export const page = <T,>(items: T[], next: string | null = null): Page<T> => ({ at: "c", items, more_available: false, next, withheld: [] });

export const Q = "qst-0000000000a1";
export const FOCUS = "clm-f0c050000001";
export const NEW = "clm-0e0000000002";
export const OLD = (i: number) => `clm-01d0000000${String(i).padStart(2, "0")}`;
export const DEC = "dec-dec000000003";
export const ASK = "qst-a5c000000004";

export const INBOX: InboxDto = {
  questions: page([{ id: Q, text: "which port should the stub use?", written: "2026-12-12T11:00:00Z" }]),
  contradictions: page([
    { claim_a: "clm-0000000000b1", claim_b: "clm-0000000000b2", config_a: "c", config_b: "c", cross_config: false, text_a: "9100", text_b: "9200" },
  ]),
  directives: [{ id: "dec-0000000000c1", text: "pause and re-read the brief", track: "t1" }],
  pushes: [],
};

export const TRACKS = (cursor: string | null): Page<TrackSummaryDto> =>
  cursor
    ? page([{ name: "t3", handoffs: 0, open_questions: 0 }])
    : page(
        [
          { name: "t1", brief: "the interface", handoffs: 2, last_handoff_at: "2026-12-12T10:00:00Z", open_questions: 1 },
          { name: "t2", handoffs: 1, open_questions: 0 },
        ],
        "c2",
      );

export const TRACK: TrackDto = {
  name: "t1",
  open: true,
  brief: { id: "dec-0000000000e1", text: "build the interface", writer: "lead", written: "2026-12-12T09:00:00Z" },
  closed_by: null,
  directives: [{ id: "dec-0000000000c1", text: "pause and re-read the brief", track: "t1" }],
  handoffs: [{ id: "clm-0000000000e2", text: "views done; next the explorer", writer: "worker", written: "2026-12-12T10:00:00Z" }],
  sections: [{ name: "order", body: "1. the views\n2. the explorer" }],
} as unknown as TrackDto;

export const OWED: Page<OwedDto> = page([
  { id: "clm-0000000000d1", ow: "OW-1", n: 1, areas: ["api"], state: "open", state_detail: ["open since today"], text: "drop the shim", tracks: [] },
]);

export const MACHINE: MachineDto = {
  holds: [
    {
      agent: "a@1",
      holder: "h-1",
      name: "vm",
      purpose: "suite",
      since: "2026-12-12T10:00:00Z",
      state: "held",
      status: "held",
      weight: 1,
      flags: ["OVERDUE (held 2h, expected 30m)"],
      expect_min: 30,
    },
  ],
  lines: [],
  running: ["prc-1 dolt sql-server, pid 9 (stop: kill 9)"],
  lock_dir: "/l",
  summaries: [],
} as unknown as MachineDto;

const brief = (id: string, label: string, node_type = "Claim", state: string[] = []): NodeDto => ({ id, label, node_type, state, detail: [] });
const nb = (etype: string, direction: string, other: NodeDto, extra: Partial<NeighbourDto> = {}): NeighbourDto => ({ etype, direction, other, ...extra });

export function viewOf(id: string): NodeView {
  if (id === FOCUS)
    return {
      at: "c1",
      more_available: false,
      withheld: [],
      tracks: ["t1"],
      node: { ...brief(FOCUS, "the stub listens on 9200"), state: ["finding, active; n=3"], detail: ["method: probe"] },
      groups: [
        {
          etype: "supersedes",
          direction: "out",
          count: 23,
          items: Array.from({ length: 20 }, (_, i) => nb("supersedes", "out", brief(OLD(i), `old port ${i}`, "Claim", ["finding, superseded"]))),
        },
        { etype: "supports", direction: "out", count: 1, items: [nb("supports", "out", brief(DEC, "use 9200", "Decision"))] },
        { etype: "answers", direction: "in", count: 1, items: [nb("answers", "in", brief(ASK, "which port?", "Question"))] },
      ],
    };
  // An OW- number names its item's claim, as the API answers it.
  if (id === "OW-1") return { at: "c1", more_available: false, withheld: [], tracks: [], node: { ...brief("clm-0000000000d1", "drop the shim"), state: ["owed, open"] }, groups: [] };
  const type = id.startsWith("dec-") ? "Decision" : id.startsWith("qst-") ? "Question" : "Claim";
  return { at: "c1", more_available: false, withheld: [], tracks: [], node: brief(id, `node ${id}`, type), groups: [] };
}

export const HISTORY: HistoryStepDto[] = [
  { depth: -1, etype: "supersedes", newer_id: NEW, older_id: FOCUS, older_text: "the stub listens on 9200", reason: "moved again", voided: [] },
  {
    depth: 1,
    etype: "supersedes",
    newer_id: FOCUS,
    older_id: OLD(0),
    older_text: "old port 0",
    reason: "the port moved",
    voided: [{ at: "2026-12-12T10:00:00Z", reason: "asserted by mistake", by: "ada" }],
  },
];

export const RESOURCES: ResourcesDto = {
  source: "file",
  path: "/home/u/.local/state/vybelog/locks/resources.toml",
  hash: "abc",
  text: '[vm]\ncapacity = 2\nunit = "guest"\n',
  builtin_text: "[memory]\ncapacity = 48\n",
  problem: null,
  lock_dir: "/home/u/.local/state/vybelog/locks",
  described: [],
  resources: [
    { name: "memory", capacity: 48, unit: "GB", check_available: true, reserve: 4, held: 26, free: 22, over: 0, queued: 0, holders: ["main@a"] },
    { name: "vm", capacity: 2, unit: "guest", check_available: false, reserve: 0, held: 3, free: 0, over: 1, queued: 1, holders: ["x@1", "y@2"] },
  ],
  cpu: { pool: [2, 3, 4, 5, 10, 11, 12, 13], reserved: [0, 1, 8, 9], cores: [[0, 8], [1, 9], [2, 10], [3, 11]], max_temp_c: 85, temp_c: 54.4 },
} as unknown as ResourcesDto;

const reached = (id: string, node_type: string, label: string, depth: number, written: string) => ({ id, node_type, label, depth, written });

/** FOCUS's neighbourhood, two hops out. */
export const HOPS = {
  nodes: [
    reached(FOCUS, "Claim", "the stub listens on 9200", 0, "2026-12-12T10:00:00Z"),
    reached(OLD(0), "Claim", "old port 0", 1, "2026-12-11T10:00:00Z"),
    reached(DEC, "Decision", "use 9200", 1, "2026-12-12T11:00:00Z"),
    reached(ASK, "Question", "which port?", 1, "2026-12-10T10:00:00Z"),
  ],
  edges: [
    { src: FOCUS, dst: OLD(0), etype: "supersedes" },
    { src: FOCUS, dst: DEC, etype: "supports" },
    { src: ASK, dst: FOCUS, etype: "answers" },
  ],
  reached: 4,
  cut: false,
  timed_out: false,
  depth: 2,
  cap: 200,
};

export const IMPACT = { ...HOPS, nodes: [HOPS.nodes[0], reached(DEC, "Decision", "use 9200", 1, "2026-12-12T11:00:00Z")], edges: [], reached: 2, depth: 4 };

export const PATH = {
  from: brief(FOCUS, "the stub listens on 9200"),
  found: true,
  max_depth: 6,
  timed_out: false,
  steps: [{ id: DEC, node_type: "Decision", label: "use 9200", etype: "supports", forward: true }],
};

export const STORY = {
  track: "t1",
  more: false,
  items: [
    { id: "dec-0000000000e1", node_type: "Decision", label: "build the interface", mark: "brief", written: "2026-12-12T09:00:00Z" },
    { id: FOCUS, node_type: "Claim", label: "the stub listens on 9200", mark: null, written: "2026-12-12T10:00:00Z" },
  ],
};

export const EDGES = [
  {
    id: "e1",
    etype: "supersedes",
    src: FOCUS,
    dst: OLD(0),
    reason: "the port moved",
    voidings: [{ at: "2026-12-12T10:00:00Z", reason: "asserted by mistake", by: "ada" }],
  },
];

/** The graph the fixtures above make, as the API answers a GET of `path`. */
export function graph(raw: string, url: string): { status: number; body: unknown } {
  const path = decodeURIComponent(raw);
  const q = new URL(url).searchParams;
  if (path === "/agents/main@sess0001/track") return { status: 200, body: { agent: "main@sess0001", role: "main", source: "bound by resume", track: "t1" } };
  if (path === "/claims/agent/main@sess0001")
    return { status: 200, body: page([{ id: "clm-0000000000e5", kind: "finding", config_id: "cfg-1", status: "active", text: "the views draw", written: "2026-12-12T11:00:00Z" }]) };
  if (path === `/nodes/${FOCUS}/hops`) return { status: 200, body: HOPS };
  if (path === `/nodes/${FOCUS}/impact`) return { status: 200, body: IMPACT };
  if (path === "/path") return { status: 200, body: q.get("from") === FOCUS && q.get("to") === DEC ? PATH : { ...PATH, found: false, steps: [] } };
  if (path === "/story/t1") return { status: 200, body: STORY };
  if (path === "/edges") return { status: 200, body: q.get("src") === FOCUS && q.get("dst") === OLD(0) ? EDGES : [] };
  if (path === "/inbox") return { status: 200, body: INBOX };
  if (path === "/tracks") return { status: 200, body: TRACKS(q.get("cursor")) };
  if (path === "/tracks/t1") return { status: 200, body: TRACK };
  if (path === "/owed") return { status: 200, body: OWED };
  if (path === "/owed/1") return { status: 200, body: OWED.items[0] };
  if (path === "/machine") return { status: 200, body: MACHINE };
  if (path === "/resources") return { status: 200, body: RESOURCES };
  if (path === "/search") return { status: 200, body: page([{ id: FOCUS, node_type: "Claim", text: "the stub listens on 9200" }]) };
  if (path === "/nodes") return { status: 200, body: page([brief(FOCUS, "the stub listens on 9200")]) };
  const hist = path.match(/^\/nodes\/([^/]+)\/history$/);
  if (hist) return { status: 200, body: page(decodeURIComponent(hist[1]!) === FOCUS ? HISTORY : []) };
  const n = path.match(/^\/nodes\/([^/]+)$/);
  if (n) return { status: 200, body: viewOf(decodeURIComponent(n[1]!)) };
  return { status: 404, body: { error: `no ${path}` } };
}
