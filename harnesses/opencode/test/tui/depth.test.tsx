/** @jsxImportSource @opentui/solid */
// The explorer's depth (docs/08 §7.2, §7.5), rendered with OpenTUI's testRender
// against a fake API: lenses, Map, Impact, a path from a marked node, a track's
// story, the edge inspector, copying a reference, impact offered before a
// supersede, and a node card in chat.

import { afterEach, describe, expect, test } from "bun:test";
import type { NodeView, PathDto, StoryDto, TraversalDto } from "@vybelog/harness/api";
import { testRender } from "@opentui/solid";

import { nodeCards } from "../../src/tui/card";
import { Explorer } from "../../src/tui/explorer/state";
import { ExplorerView } from "../../src/tui/explorer/view";
import { fakeApi, makeEnv, type Reply, scripted, show } from "./render";

let cleanup: (() => void)[] = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
});
async function render(...args: Parameters<typeof show>) {
  const s = await show(...args);
  cleanup.push(s.done);
  return s;
}

const A = "clm-aaaa00000001";
const D = "dec-dddd00000002";
const Q = "qst-0000000000a3";
const B = "clm-bbbb00000004";
const n = (id: string, node_type: string, label: string) => ({ id, node_type, label, state: [], detail: [] });

function viewOf(id: string): NodeView {
  const base = { at: "c", more_available: false, withheld: [], tracks: id === A ? ["t1"] : [] };
  if (id === A)
    return {
      ...base,
      node: n(A, "Claim", "the stub listens on 9200"),
      groups: [
        { etype: "supports", direction: "out", count: 1, items: [{ etype: "supports", direction: "out", other: n(D, "Decision", "use 9200"), reason: "it fits" }] },
        { etype: "answers", direction: "out", count: 1, items: [{ etype: "answers", direction: "out", other: n(Q, "Question", "which port?") }] },
        { etype: "produced-by", direction: "out", count: 1, items: [{ etype: "produced-by", direction: "out", other: n("run-000000000009", "Run", "a run") }] },
      ],
    };
  return { ...base, node: n(id, id.startsWith("dec") ? "Decision" : "Claim", `node ${id}`), groups: [] };
}

const HOPS: TraversalDto = {
  nodes: [
    { id: A, node_type: "Claim", label: "the stub listens on 9200", depth: 0, written: "2026-12-10T00:00:00Z" },
    { id: D, node_type: "Decision", label: "use 9200", depth: 1, written: "2026-12-11T00:00:00Z" },
    { id: Q, node_type: "Question", label: "which port?", depth: 2, written: "2026-12-09T00:00:00Z" },
  ],
  edges: [
    { src: A, dst: D, etype: "supports" },
    { src: D, dst: Q, etype: "answers" },
  ],
  reached: 9,
  cut: true,
  timed_out: false,
  depth: 2,
  cap: 200,
};

const IMPACT: TraversalDto = { ...HOPS, nodes: HOPS.nodes.map((x) => ({ ...x, depth: x.id === A ? 0 : x.id === D ? 1 : 2 })), reached: 3, cut: false, depth: 4 };

const PATH: PathDto = {
  from: n(B, "Claim", "the client dials 9200"),
  found: true,
  max_depth: 6,
  timed_out: false,
  steps: [
    { id: A, node_type: "Claim", label: "the stub listens on 9200", etype: "derived-from", forward: true },
    { id: D, node_type: "Decision", label: "use 9200", etype: "supports", forward: true },
  ],
};

const STORY: StoryDto = {
  track: "t1",
  more: false,
  items: [
    { id: "dec-0000000000b1", node_type: "Decision", label: "the brief", mark: "brief", written: "2026-12-12T08:00:00Z" },
    { id: A, node_type: "Claim", label: "the stub listens on 9200", written: "2026-12-12T09:00:00Z" },
    { id: "clm-0000000000h1", node_type: "Claim", label: "done; next: ship", mark: "handoff", written: "2026-12-12T10:00:00Z" },
  ],
};

function server(over: (p: string, u: URL) => Reply | undefined = () => undefined) {
  return fakeApi((url, w) => {
    const p = url.pathname.replace("/api/v1", "");
    const o = over(p, url);
    if (o) return o;
    if (w) return { body: { id: "clm-00000000ffff", text: "written" } };
    const m = p.match(/^\/nodes\/([^/]+)(\/(hops|impact|history))?$/);
    if (m) {
      if (m[3] === "hops") return { body: HOPS };
      if (m[3] === "impact") return { body: m[1] === A ? IMPACT : { ...IMPACT, nodes: [IMPACT.nodes[0]], reached: 1 } };
      if (m[3] === "history") return { body: { at: "c", items: [], more_available: false, next: null, withheld: [] } };
      return { body: viewOf(decodeURIComponent(m[1]!)) };
    }
    if (p === "/path") return { body: PATH };
    if (p === "/story/t1") return { body: STORY };
    if (p === "/edges") return { body: [{ etype: "supports", src: A, dst: D, reason: "it fits", voidings: [{ reason: "asserted by mistake", by: "ada", at: "2026-12-12T11:00:00Z" }] }] };
    return undefined;
  });
}

describe("the explorer's depth (docs/08 §7.2)", () => {
  test("L cycles the lens: the coordinator folds supports, the researcher answers, everything folds nothing", async () => {
    const { api } = server();
    const { env } = makeEnv(api);
    const ex = new Explorer(A);
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={24} onLeave={() => {}} />, 140, 24);
    let f = await s.until("lens coordinator");
    expect(f).toContain("answers (1)");
    expect(f).toContain("▸ supports (1)");
    expect(f).toContain("▸ produced-by (1)");
    await s.press("L");
    f = await s.until("lens researcher");
    expect(f).toContain("▸ answers (1)");
    expect(f).not.toContain("▸ supports");
    await s.press("L");
    f = await s.until("lens everything");
    expect(f).not.toContain("▸");
  });

  test("M draws the Map, says the cut, and opens the node selected", async () => {
    const { api } = server();
    const { env } = makeEnv(api);
    const ex = new Explorer(A, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={120} height={28} onLeave={() => {}} />, 120, 28);
    await s.until("supports (1)");
    await s.press("M");
    const f = await s.until("3 of 9 nodes, the nearest, 2 hops out · older ← → newer");
    expect(f).toContain("Q 00000000");
    expect(f).toContain("C aaaa0000");
    expect(f).toMatch(/[─│┌┐└┘├┤]/);
    // Older to newer: the question, the claim, the decision.
    const column = (label: string) => f.split("\n").find((l) => l.includes(label))!.indexOf(label);
    expect(column("Q 00000000")).toBeLessThan(column("C aaaa0000"));
    expect(column("C aaaa0000")).toBeLessThan(column("D dddd0000"));
    await s.press("down");
    await s.press("down");
    await s.press("enter");
    await s.until(`node ${D}`);
    expect(ex.mode()).toBe("focus");
  });

  test("i shows what rests on the node, and supersede offers it first", async () => {
    const { api, sent } = server();
    const asked: string[] = [];
    const { env } = makeEnv(api, { confirm: async (t) => (asked.push(t), false) }, scripted(["Supersede it with a new belief"]));
    const ex = new Explorer(A, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={120} height={24} onLeave={() => {}} />, 120, 24);
    await s.until("supports (1)");
    await s.press("i");
    const f = await s.until("2 nodes rest on it, within 4");
    expect(f).toContain(`1 ${D}`);
    expect(f).toContain(`  2 ${Q}`);
    await s.press("escape");
    await s.until("supports (1)");
    await s.press("x");
    await Bun.sleep(80);
    expect(asked).toEqual([`2 nodes rest on ${A}`]);
    expect(sent).toHaveLength(0);
  });

  test("m marks a node; p at another draws the path; t steps through the track's story", async () => {
    const { api, asked } = server();
    const { env, calls } = makeEnv(api);
    const ex = new Explorer(B, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={120} height={24} onLeave={() => {}} />, 120, 24);
    await s.until(`node ${B}`);
    await s.press("p");
    expect(calls.toasts.at(-1)).toBe("Mark a node first, with m");
    await s.press("m");
    await s.until(`◆ marked ${B}`);
    ex.go(A);
    await s.until("supports (1)");
    await s.press("p");
    let f = await s.until("derived-from →");
    expect(f).toMatch(new RegExp(`◉ ${B}[\\s\\S]*derived-from →[\\s\\S]*● ${A}[\\s\\S]*supports →[\\s\\S]*● ${D}`));
    expect(asked.some((u) => u.pathname.endsWith("/path") && u.searchParams.get("from") === B && u.searchParams.get("to") === A)).toBe(true);

    await s.press("escape");
    await s.press("t");
    f = await s.until("Story of t1: 3 steps, oldest first");
    expect(f).toMatch(/brief[\s\S]*claim[\s\S]*handoff/);
    await s.press("n");
    await s.press("n");
    f = await s.until("done; next: ship");
    await s.press("p");
    await s.press("enter");
    await s.until("supports (1)");
    expect(ex.current()).toBe(A);
  });

  test("e inspects the selected edge, with its voidings; y copies the node's reference", async () => {
    const { api } = server();
    const { env, calls } = makeEnv(api);
    const ex = new Explorer(A, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={120} height={24} onLeave={() => {}} />, 120, 24);
    await s.until("supports (1)");
    await s.press("e");
    await Bun.sleep(50);
    expect(calls.informed[0]!.title).toBe(`${A} supports ${D}`);
    expect(calls.informed[0]!.message).toContain("why: it fits");
    expect(calls.informed[0]!.message).toContain("voided by ada, 2026-12-12T11:00:00Z: asserted by mistake");
    await s.press("y");
    expect(calls.copied).toEqual([`vybelog:${A}`]);
    expect(calls.toasts.at(-1)).toBe(`Copied vybelog:${A}`);
  });
});

describe("a node in chat (docs/08 §7.5)", () => {
  test("a fenced vybelog block is drawn as a card for each node it names", async () => {
    const { api } = server();
    const { env } = makeEnv(api);
    const t = await testRender(() => <box />, { width: 70, height: 10 });
    cleanup.push(() => t.renderer.destroy());
    const draw = nodeCards(t.renderer, env);
    const card = draw({ text: `vybelog:${A}\n${D}`, lang: "vybelog", info: "vybelog", closed: true } as never);
    expect(card).toBeTruthy();
    t.renderer.root.add(card!);
    const end = Date.now() + 2000;
    let f = "";
    while (Date.now() < end) {
      await t.renderOnce();
      f = t.captureCharFrame();
      if (f.includes("use 9200")) break;
      await Bun.sleep(20);
    }
    expect(f).toContain(`Claim ${A}`);
    expect(f).toContain("the stub listens on 9200");
    expect(f).toContain(`Decision ${D}`);
    expect(draw({ text: "no id here", lang: "vybelog", info: "", closed: true } as never)).toBeUndefined();
  });
});
