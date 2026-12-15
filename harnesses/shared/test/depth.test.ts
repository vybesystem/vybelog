// The explorer's depth apart from drawing it (docs/08 §7.2, §7.5): lenses, a path drawn
// as a chain, the Map's layout, and `vybelog:<id>` references in a prompt.

import { describe, expect, test } from "bun:test";

import type { NeighbourDto, NodeView, TraversalDto } from "../src/api";
import { lines, pathEntries, sides } from "../src/model/explorer";
import { layout, MAP_CAP } from "../src/model/map";
import { account, referenceBlock, refsIn } from "../src/model/refs";

const node = (id: string, node_type = "Claim") => ({ id, label: `${id} text`, node_type, state: [], detail: [] });
const nb = (etype: string, direction: string, id: string): NeighbourDto => ({ etype, direction, other: node(id) });

const VIEW: NodeView = {
  at: "c",
  node: node("clm-000000000001"),
  more_available: false,
  withheld: [],
  tracks: ["t1"],
  groups: [
    { etype: "produced-by", direction: "out", count: 1, items: [nb("produced-by", "out", "run-1")] },
    { etype: "supports", direction: "out", count: 1, items: [nb("supports", "out", "dec-1")] },
    { etype: "under-config", direction: "out", count: 1, items: [nb("under-config", "out", "cfg-1")] },
    { etype: "answers", direction: "out", count: 1, items: [nb("answers", "out", "qst-1")] },
    { etype: "derived-from", direction: "in", count: 2, items: [nb("derived-from", "in", "clm-2"), nb("derived-from", "in", "clm-3")] },
  ],
};

describe("lenses (docs/08 §7.2)", () => {
  test("the lens's groups show first and open; the rest fold, provenance last", () => {
    const heads = (lens: "coordinator" | "researcher" | "everything") =>
      lines(sides(VIEW, false, lens).out).map((l) => (l.kind === "head" ? `${l.group.etype}${l.group.folded ? "▸" : ""}` : l.kind === "row" ? "·" : "+"));
    expect(heads("coordinator")).toEqual(["answers", "·", "supports▸", "under-config▸", "produced-by▸"]);
    expect(heads("researcher")).toEqual(["under-config", "·", "supports", "·", "answers▸", "produced-by▸"]);
    expect(heads("everything")).toEqual(["supports", "·", "under-config", "·", "answers", "·", "produced-by", "·"]);
    // A folded group's rows are not selectable.
    expect(sides(VIEW, false, "coordinator").out.rows.map((r) => r.other.id)).toEqual(["qst-1"]);
    expect(sides(VIEW, false, "researcher").in.rows.length).toBe(2);
  });
});

describe("a path (docs/08 §7.2)", () => {
  test("is drawn from its start, each step's edge between, against its direction marked", () => {
    const entries = pathEntries({
      from: node("clm-a"),
      found: true,
      max_depth: 6,
      timed_out: false,
      steps: [
        { id: "clm-b", node_type: "Claim", label: "b", etype: "contradicts", forward: true },
        { id: "clm-c", node_type: "Claim", label: "c", etype: "derived-from", forward: false },
      ],
    });
    expect(entries.map((e) => (e.kind === "node" ? e.id : e.etype))).toEqual(["clm-a", "contradicts →", "clm-b", "← derived-from", "clm-c"]);
  });
});

const reached = (n: number): TraversalDto => ({
  nodes: Array.from({ length: n }, (_, i) => ({
    id: `clm-${String(i).padStart(12, "0")}`,
    node_type: i % 3 === 0 ? "Decision" : "Claim",
    label: `node ${i}`,
    depth: i === 0 ? 0 : 1 + (i % 2),
    written: `2026-12-${String(1 + i).padStart(2, "0")}T00:00:00Z`,
  })),
  edges: Array.from({ length: n - 1 }, (_, i) => ({ src: `clm-${"0".repeat(12)}`, dst: `clm-${String(i + 1).padStart(12, "0")}`, etype: "supports" })),
  reached: n,
  cut: false,
  timed_out: false,
  depth: 2,
  cap: 200,
});

describe("the Map (docs/08 §7.2)", () => {
  test("at most its cap, time left to right, the edges drawn under the labels, and the cut said", () => {
    const t = reached(40);
    const m = layout(t, t.nodes[0]!.id, 120, 30);
    expect(m.placed.length).toBe(MAP_CAP);
    expect(m.cut).toBe(true);
    expect(m.total).toBe(40);
    // Time left to right: a node written earlier never sits right of a later one.
    const at = new Map(m.placed.map((p) => [p.id, p.x]));
    const kept = t.nodes.slice(0, MAP_CAP);
    for (const a of kept) for (const b of kept) if (a.written! < b.written!) expect(at.get(a.id)!).toBeLessThanOrEqual(at.get(b.id)!);
    const text = m.rows.map((r) => r.map((x) => x.text).join(""));
    expect(text.every((row) => row.length === 120)).toBe(true);
    expect(text.join("\n")).toMatch(/[─│┌┐└┘├┤┬┴┼]/);
    expect(text.join("\n")).toContain("D 00000000");
    expect(m.rows.flat().some((r) => r.style === "focus")).toBe(true);
  });

  test("a small neighbourhood is drawn whole, and nothing is said to be cut", () => {
    const t = reached(4);
    const m = layout(t, t.nodes[0]!.id, 80, 12, t.nodes[2]!.id);
    expect(m.placed.length).toBe(4);
    expect(m.cut).toBe(false);
    expect(m.rows.flat().filter((r) => r.style === "selected").map((r) => r.text.trim())).toEqual(["C 00000000"]);
  });
});

describe("references in a prompt (docs/08 §7.5)", () => {
  test("found once each, at most five, ids and OW- numbers", () => {
    expect(refsIn("see vybelog:clm-0123456789ab and vybelog:OW-12, again vybelog:clm-0123456789ab")).toEqual(["clm-0123456789ab", "OW-12"]);
    expect(refsIn("vybelog:clm-0123456789abc is not one; nor is clm-0123456789ab")).toEqual([]);
    const many = Array.from({ length: 8 }, (_, i) => `vybelog:clm-${String(i).padStart(12, "0")}`).join(" ");
    expect(refsIn(many).length).toBe(5);
  });

  test("each told in at most 600 characters, and one that cannot be read said so", async () => {
    const long: NodeView = { ...VIEW, node: { ...VIEW.node, label: "x".repeat(2000), state: ["finding, active"] } };
    expect(account("clm-000000000001", VIEW)).toBe("vybelog:clm-000000000001 is a Claim: clm-000000000001 text. On track t1.");
    expect(account("OW-3", VIEW)).toStartWith("vybelog:OW-3, clm-000000000001 is a Claim");
    expect(account("clm-000000000001", long).length).toBe(600);
    const block = await referenceBlock("look at vybelog:clm-000000000001 and vybelog:clm-ffffffffffff", async (r) => (r === "clm-000000000001" ? VIEW : undefined));
    expect(block).toBe(
      "\n\n<vybelog-references>\nvybelog:clm-000000000001 is a Claim: clm-000000000001 text. On track t1.\nvybelog:clm-ffffffffffff could not be read from the graph.\n</vybelog-references>",
    );
    expect(await referenceBlock("nothing here", async () => VIEW)).toBeUndefined();
  });
});
