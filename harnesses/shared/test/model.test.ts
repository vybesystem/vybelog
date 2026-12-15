// The interface's logic apart from drawing it (docs/08 §7): the explorer's model,
// the finder's reading of a query, and the text rules rows share.

import { describe, expect, test } from "bun:test";

import type { HistoryStepDto, NeighbourDto, NodeView } from "../src/api";
import { back, crumbs, EMPTY, forward, go, lineage, lineageNodes, lines, sides, window } from "../src/model/explorer";
import { classify } from "../src/model/finder";
import { age, cut, nextStep, stateOf } from "../src/model/text";

const node = (id: string, label = `${id} text`, state: string[] = []) => ({ id, label, node_type: "Claim", state, detail: [] });
const edge = (etype: string, direction: string, id: string, extra: Partial<NeighbourDto> = {}): NeighbourDto => ({
  etype,
  direction,
  other: node(id),
  ...extra,
});

describe("the explorer's model (docs/08 §7.2)", () => {
  test("back and forward retrace the path, and going somewhere new drops forward", () => {
    let nav = go(go(go(EMPTY, "a"), "b"), "c");
    expect(crumbs(nav).ids).toEqual(["a", "b", "c"]);
    nav = back(nav)!;
    expect(nav.current).toBe("b");
    nav = forward(nav)!;
    expect(nav.current).toBe("c");
    nav = go(back(back(nav)!)!, "d");
    expect(nav).toEqual({ back: ["a"], current: "d", forward: [] });
    expect(back(go(EMPTY, "x"))).toBeUndefined();
    expect(forward(nav)).toBeUndefined();
    expect(crumbs(go(go(go(go(go(EMPTY, "1"), "2"), "3"), "4"), "5"), 3)).toEqual({ cut: true, ids: ["3", "4", "5"] });
  });

  test("Focus groups each side by type, with exact counts and what the server cut", () => {
    const view: NodeView = {
      at: "c",
      node: node("clm-000000000001"),
      more_available: false,
      withheld: [],
      tracks: [],
      groups: [
        { etype: "supersedes", direction: "out", count: 23, items: Array.from({ length: 20 }, (_, i) => edge("supersedes", "out", `clm-${i}`)) },
        { etype: "supports", direction: "out", count: 2, items: [edge("supports", "out", "dec-1"), edge("supports", "out", "dec-2", { voided: "wrong node" })] },
        { etype: "answers", direction: "in", count: 1, items: [edge("answers", "in", "clm-ans")] },
      ],
    };
    const hidden = sides(view, false);
    expect(hidden.out.groups.map((g) => [g.etype, g.count, g.rows.length, g.notShown, g.voidedHidden])).toEqual([
      ["supersedes", 23, 20, 3, 0],
      ["supports", 2, 1, 0, 1],
    ]);
    expect(hidden.in.rows.map((r) => r.other.id)).toEqual(["clm-ans"]);
    expect(sides(view, true).out.rows.length).toBe(22);
    const ls = lines(hidden.out);
    expect(ls.filter((l) => l.kind === "more").length).toBe(1);
    expect(ls.filter((l) => l.kind === "row").length).toBe(21);
    // A window keeps the selected row in view.
    const w = window(ls, 20, 5);
    expect(w.length).toBe(5);
    expect(w.some((l) => l.kind === "row" && l.index === 20)).toBe(true);
  });

  test("Lineage draws a chain newest first, each node once, voided steps kept", () => {
    const steps: HistoryStepDto[] = [
      { depth: 1, etype: "supersedes", newer_id: "clm-b", older_id: "clm-a", older_text: "the first", reason: "it moved", voided: [] },
      { depth: -1, etype: "supersedes", newer_id: "clm-c", older_id: "clm-b", older_text: "the second", reason: "again", voided: [{ at: "t", reason: "a mistake", by: "x" }] },
    ];
    const entries = lineage(node("clm-b", "the second"), steps);
    expect(entries.map((e) => (e.kind === "node" ? e.id : `${e.etype}:${e.reason}:${e.voided.length}`))).toEqual([
      "clm-c",
      "supersedes:again:1",
      "clm-b",
      "supersedes:it moved:0",
      "clm-a",
    ]);
    expect(entries.find((e) => e.kind === "node" && e.focus)).toMatchObject({ id: "clm-b" });
    expect(lineageNodes(entries)).toEqual(["clm-c", "clm-b", "clm-a"]);
    expect(lineage(node("clm-z"), [])).toEqual([{ kind: "node", id: "clm-z", text: "clm-z text", focus: true }]);
  });
});

describe("the node finder (docs/08 §7.2)", () => {
  test("what was typed is an OW- number, an id or its start, or words", () => {
    expect(classify("OW-12")).toEqual({ kind: "owed", ow: "OW-12" });
    expect(classify("ow12")).toEqual({ kind: "owed", ow: "OW-12" });
    expect(classify("clm-75")).toEqual({ kind: "prefix", prefix: "clm-75" });
    expect(classify("dec-")).toEqual({ kind: "prefix", prefix: "dec-" });
    expect(classify(" lock table ")).toEqual({ kind: "text", q: "lock table" });
    expect(classify("x")).toEqual({ kind: "none" });
    expect(classify("")).toEqual({ kind: "none" });
  });
});

describe("text", () => {
  test("cut, age, the next step, and a node's state", () => {
    expect(cut("a  long\nline of text", 10)).toBe("a long li…");
    expect(cut("short", 10)).toBe("short");
    const now = Date.parse("2026-12-12T12:00:00Z");
    expect(age("2026-12-12T11:59:20Z", now)).toBe("40s");
    expect(age("2026-12-12 09:00:00", now)).toBe("3h");
    expect(age(undefined, now)).toBe("");
    expect(nextStep("Step 4 is done.\nVery next action: Step 5, at the user's word.")).toBe("Step 5, at the user's word.");
    expect(nextStep("Only this line.")).toBe("Only this line.");
    expect(stateOf(["claim, superseded; n=1"])).toBe("superseded");
    expect(stateOf(["retracted"])).toBe("retracted");
    expect(stateOf(["active"])).toBeUndefined();
  });

  test("a handoff's `## next` section comes first: its first line, its bullet dropped (docs/06 §2.4)", () => {
    const marked = "## done\nStep 4.\nNext: not this, the section wins.\n## Next\n\n- Run the e2e suite, then hand back.\n- And more.\n## running\nnothing";
    expect(nextStep(marked)).toBe("Run the e2e suite, then hand back.");
    // A heading with nothing under it says nothing: today's labels, then the first line, stand.
    expect(nextStep("Step 4 is done.\nNext: Step 5.\n## next\n## running\nnothing")).toBe("Step 5.");
    // `## next steps` is another section, not `next`.
    expect(nextStep("Step 4 is done.\n## next steps\nmaybe")).toBe("Step 4 is done.");
  });
});
