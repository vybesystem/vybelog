// The explorer's logic, apart from drawing it (docs/08 §7.2): where it has been,
// what Focus lists on each side of a node, and how Lineage lays out a chain.

import type { EdgeGroup, HistoryStepDto, NeighbourDto, NodeDto, NodeView, PathDto, VoidingDto } from "../api";

/** Back, the node shown, Forward. */
export interface Nav {
  back: string[];
  current?: string;
  forward: string[];
}

export const EMPTY: Nav = { back: [], forward: [] };

export function go(nav: Nav, id: string): Nav {
  if (id === nav.current) return nav;
  return { back: nav.current ? [...nav.back, nav.current] : nav.back, current: id, forward: [] };
}

export function back(nav: Nav): Nav | undefined {
  const to = nav.back.at(-1);
  if (to === undefined) return undefined;
  return { back: nav.back.slice(0, -1), current: to, forward: nav.current ? [nav.current, ...nav.forward] : nav.forward };
}

export function forward(nav: Nav): Nav | undefined {
  const to = nav.forward[0];
  if (to === undefined) return undefined;
  return { back: nav.current ? [...nav.back, nav.current] : nav.back, current: to, forward: nav.forward.slice(1) };
}

/** The path to the node shown, as the breadcrumb shows it: the last `n` steps. */
export function crumbs(nav: Nav, n = 4): { cut: boolean; ids: string[] } {
  const all = nav.current ? [...nav.back, nav.current] : nav.back;
  return { cut: all.length > n, ids: all.slice(-n) };
}

/** One group of edges on one side, as Focus lists it. */
export interface Group {
  etype: string;
  /** How many edges of this type there are, voided ones too. */
  count: number;
  rows: NeighbourDto[];
  /** Fetched past the server's cut: "+N not shown". */
  notShown: number;
  /** Voided edges left out, because the setting hides them. */
  voidedHidden: number;
  /** Outside the lens: its heading only, its rows not listed. */
  folded: boolean;
}

/** Which edge groups show first and open, and which fold (docs/08 §7.2). */
export type Lens = "coordinator" | "researcher" | "everything";
export const LENSES: readonly Lens[] = ["coordinator", "researcher", "everything"];

/** Each lens's edge types, in the order they show. */
export const LENS_TYPES: Record<Exclude<Lens, "everything">, readonly string[]> = {
  coordinator: ["takes", "waits-on", "answers", "supersedes", "retracts", "contradicts"],
  researcher: ["measured-by", "under-config", "derived-from", "yields", "tests", "caveated-by", "supports", "contradicts"],
};

/** Provenance: folded in every lens but `everything`. */
export const BOOKKEEPING = new Set(["produced-by", "ran-as"]);

/** Whether a group of `etype` folds under `lens`, and where it sorts. */
function placed(etype: string, lens: Lens): { folded: boolean; rank: number } {
  if (lens === "everything") return { folded: false, rank: BOOKKEEPING.has(etype) ? 1 : 0 };
  const i = LENS_TYPES[lens].indexOf(etype);
  return i >= 0 ? { folded: false, rank: i } : { folded: true, rank: 100 + (BOOKKEEPING.has(etype) ? 1 : 0) };
}

export interface Side {
  groups: Group[];
  /** Every row, in the order shown: what ↑ and ↓ move through. */
  rows: NeighbourDto[];
}

/**
 * The edges in and out of a node, grouped by type with exact counts: the lens's
 * groups first, in its order, then the rest folded. The server's order holds
 * within each.
 */
export function sides(view: NodeView, showVoided: boolean, lens: Lens = "everything"): { in: Side; out: Side } {
  const side = (direction: string): Side => {
    const groups = view.groups
      .filter((g: EdgeGroup) => g.direction === direction)
      .map((g, i) => {
        const rows = showVoided ? g.items : g.items.filter((x) => !x.voided);
        const p = placed(g.etype, lens);
        return {
          group: {
            etype: g.etype,
            count: g.count,
            rows: p.folded ? [] : rows,
            notShown: p.folded ? 0 : g.count - g.items.length,
            voidedHidden: g.items.length - rows.length,
            folded: p.folded,
          },
          order: [p.rank, i] as const,
          kept: rows.length > 0 || g.count > g.items.length,
        };
      })
      .filter((x) => x.kept)
      .sort((a, b) => a.order[0] - b.order[0] || a.order[1] - b.order[1])
      .map((x) => x.group);
    return { groups, rows: groups.flatMap((g) => g.rows) };
  };
  return { in: side("in"), out: side("out") };
}

/** One line of a side, as drawn: a group's heading, an edge, or the cut. */
export type Line =
  | { kind: "head"; group: Group }
  | { kind: "row"; row: NeighbourDto; index: number }
  | { kind: "more"; group: Group };

export function lines(s: Side): Line[] {
  const out: Line[] = [];
  let index = 0;
  for (const group of s.groups) {
    out.push({ kind: "head", group });
    for (const row of group.rows) out.push({ kind: "row", row, index: index++ });
    if (group.notShown > 0) out.push({ kind: "more", group });
  }
  return out;
}

/** The lines that fit in `height`, keeping the selected row in view. */
export function window<T extends Line>(all: T[], selected: number, height: number): T[] {
  if (all.length <= height) return all;
  const at = Math.max(
    0,
    all.findIndex((l) => l.kind === "row" && l.index === selected),
  );
  const start = Math.min(Math.max(0, at - Math.floor(height / 2)), all.length - height);
  return all.slice(start, start + height);
}

/**
 * A path drawn as Lineage draws a chain: from the start to the end, each step's
 * edge between, marked when it was walked against its direction.
 */
export function pathEntries(p: PathDto): Entry[] {
  const out: Entry[] = [{ kind: "node", id: p.from.id, text: p.from.label, focus: true }];
  for (const s of p.steps) {
    out.push({ kind: "edge", etype: s.forward ? `${s.etype} →` : `← ${s.etype}`, reason: "", voided: [] });
    out.push({ kind: "node", id: s.id, text: s.label, focus: false });
  }
  return out;
}

/** One entry of Lineage: a node of the chain, or the edge between two. */
export type Entry =
  | { kind: "node"; id: string; text?: string; focus: boolean }
  | { kind: "edge"; etype: string; reason: string; voided: VoidingDto[] };

/**
 * A supersession chain drawn newest first, as `git log --graph` draws history:
 * each node once, each step between two with its reason, voided steps kept and
 * marked (docs/08 §7.2).
 */
export function lineage(focus: NodeDto, steps: HistoryStepDto[]): Entry[] {
  const texts = new Map<string, string>([[focus.id, focus.label]]);
  for (const s of steps) texts.set(s.older_id, s.older_text);
  const ordered = [...steps].sort((a, b) => a.depth - b.depth || a.newer_id.localeCompare(b.newer_id));
  const out: Entry[] = [];
  // A chain names each node once; where it branches, the node it branches from
  // is named again above each branch.
  const node = (id: string) => {
    const last = out.at(-1);
    if (last?.kind === "node" && last.id === id) return;
    out.push({ kind: "node", id, text: texts.get(id), focus: id === focus.id });
  };
  for (const s of ordered) {
    node(s.newer_id);
    out.push({ kind: "edge", etype: s.etype, reason: s.reason, voided: s.voided });
    node(s.older_id);
  }
  if (out.length === 0) node(focus.id);
  return out;
}

/** The node entries of a lineage, in order: what ↑ and ↓ move through. */
export function lineageNodes(entries: Entry[]): string[] {
  return entries.flatMap((e) => (e.kind === "node" ? [e.id] : []));
}
