// The explorer's Map (docs/08 §7.2), laid out apart from drawing it: the nearest
// nodes of a neighbourhood, at most a cap of them, in columns by when each was
// written, oldest at the left, and the edges among them as box-drawing lines
// under their labels. It says when it cut.

import type { TraversalDto } from "../api";

/** The most nodes a Map draws (docs/08 §7.7). */
export const MAP_CAP = 25;

/** A label's width: a kind's letter, a space, eight characters of the id. */
const LABEL = 10;
const GAP = 4;

export type Style = "blank" | "edge" | "node" | "focus" | "selected";

/** A run of cells of one style, as a row is drawn. */
export interface Run {
  text: string;
  style: Style;
  /** The node a node's run is, to colour it by kind. */
  nodeType?: string;
}

export interface Placed {
  id: string;
  nodeType: string;
  label: string;
  x: number;
  y: number;
  focus: boolean;
}

export interface MapLayout {
  rows: Run[][];
  /** The nodes drawn, left to right, then top to bottom: what ↑ and ↓ step through. */
  placed: Placed[];
  /** How many the neighbourhood held, and whether the cap or the room left some out. */
  total: number;
  cut: boolean;
}

const LETTER: Record<string, string> = {
  Claim: "C",
  Decision: "D",
  Question: "Q",
  Experiment: "E",
  Measurement: "M",
  Artifact: "A",
  Config: "G",
};

// A cell's lines: which of its sides a line leaves by.
const N = 1;
const E = 2;
const S = 4;
const W = 8;
const BOX: Record<number, string> = {
  [N | S]: "│",
  [E | W]: "─",
  [N | E]: "└",
  [N | W]: "┘",
  [S | E]: "┌",
  [S | W]: "┐",
  [N | S | E]: "├",
  [N | S | W]: "┤",
  [E | W | N]: "┴",
  [E | W | S]: "┬",
  [N | E | S | W]: "┼",
  [N]: "│",
  [S]: "│",
  [E]: "─",
  [W]: "─",
};

/** The text a node's label shows: its kind's letter and the id after its prefix. */
export function labelOf(id: string, nodeType: string): string {
  return `${LETTER[nodeType] ?? "?"} ${id.slice(4, 4 + LABEL - 2)}`.padEnd(LABEL);
}

/** Lay out `t` in `width` × `height` cells around `focus`, `selected` drawn as such. */
export function layout(t: TraversalDto, focus: string, width: number, height: number, selected?: string, cap = MAP_CAP): MapLayout {
  const cols = Math.max(1, Math.floor((width + GAP) / (LABEL + GAP)));
  const perCol = Math.max(1, Math.floor((height + 1) / 2));
  const room = Math.min(cap, cols * perCol);
  // The nearest first, as the read gives them; the start is always kept.
  const kept = t.nodes.slice(0, room);
  // Time left to right: by when each was written; a node with no time sits with its depth's.
  const byTime = [...kept].sort((a, b) => (a.written ?? "").localeCompare(b.written ?? "") || a.depth - b.depth || a.id.localeCompare(b.id));
  // As many columns as there are nodes, while they fit: each a moment.
  const used = Math.max(1, Math.min(cols, byTime.length));
  const columns: (typeof kept)[] = Array.from({ length: used }, () => []);
  byTime.forEach((n, i) => columns[Math.min(used - 1, Math.floor((i * used) / byTime.length))]!.push(n));
  // Rows in bands by depth: the node at the top, what is one hop out below it, and so on.
  const deepest = Math.max(0, ...kept.map((n) => n.depth));
  const band = Math.max(1, Math.floor(height / (deepest + 1)));
  const placed: Placed[] = [];
  const xStep = used > 1 ? Math.floor((width - LABEL) / (used - 1)) : 0;
  columns.forEach((col, c) => {
    const ordered = [...col].sort((a, b) => a.depth - b.depth || a.id.localeCompare(b.id));
    const inBand = new Map<number, number>();
    for (const n of ordered) {
      const k = inBand.get(n.depth) ?? 0;
      inBand.set(n.depth, k + 1);
      placed.push({
        id: n.id,
        nodeType: n.node_type,
        label: n.label,
        x: used > 1 ? c * xStep : Math.floor((width - LABEL) / 2),
        y: Math.min(height - 1, n.depth * band + Math.min(band - 1, Math.floor(band / 3) + 2 * k)),
        focus: n.id === focus,
      });
    }
  });

  const lines: number[][] = Array.from({ length: height }, () => new Array<number>(width).fill(0));
  const mark = (x: number, y: number, bits: number) => {
    if (y >= 0 && y < height && x >= 0 && x < width) lines[y]![x]! |= bits;
  };
  const hline = (y: number, x1: number, x2: number) => {
    const [a, b] = x1 <= x2 ? [x1, x2] : [x2, x1];
    for (let x = a; x <= b; x++) mark(x, y, (x > a ? W : 0) | (x < b ? E : 0));
  };
  const vline = (x: number, y1: number, y2: number) => {
    const [a, b] = y1 <= y2 ? [y1, y2] : [y2, y1];
    for (let y = a; y <= b; y++) mark(x, y, (y > a ? N : 0) | (y < b ? S : 0));
  };
  const at = new Map(placed.map((p) => [p.id, p]));
  for (const e of t.edges) {
    const a0 = at.get(e.src);
    const b0 = at.get(e.dst);
    if (!a0 || !b0 || a0 === b0) continue;
    const [a, b] = a0.x <= b0.x ? [a0, b0] : [b0, a0];
    if (a.x === b.x) {
      // One column: down its left side.
      const x = Math.max(0, a.x - 1);
      hline(a.y, x, a.x - 1);
      vline(x, a.y, b.y);
      hline(b.y, x, b.x - 1);
      continue;
    }
    const from = a.x + LABEL;
    const to = b.x - 1;
    const mid = Math.floor((from + to) / 2);
    hline(a.y, from, mid);
    vline(mid, a.y, b.y);
    hline(b.y, mid, to);
  }

  const rows: Run[][] = lines.map((row, y) => {
    const cells: { ch: string; style: Style; nodeType?: string }[] = row.map((bits) => ({
      ch: bits ? (BOX[bits] ?? "┼") : " ",
      style: bits ? "edge" : "blank",
    }));
    for (const p of placed.filter((q) => q.y === y)) {
      const text = labelOf(p.id, p.nodeType);
      const style: Style = p.id === selected ? "selected" : p.focus ? "focus" : "node";
      for (let i = 0; i < text.length && p.x + i < width; i++) cells[p.x + i] = { ch: text[i]!, style, nodeType: p.nodeType };
    }
    const runs: Run[] = [];
    for (const c of cells) {
      const last = runs.at(-1);
      if (last && last.style === c.style && last.nodeType === c.nodeType) last.text += c.ch;
      else runs.push({ text: c.ch, style: c.style, nodeType: c.nodeType });
    }
    return runs;
  });
  placed.sort((p, q) => p.x - q.x || p.y - q.y);
  return { rows, placed, total: t.reached, cut: t.cut || t.reached > placed.length };
}
