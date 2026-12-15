// End to end in Claude Code over a real
// vybelog-mcp: the explorer's Map, Impact, a path from the mark and a track's
// story; add to prompt filling the prompt box; a fenced vybelog block in a
// scripted reply drawn as a card; and vybelog:<id> in a prompt reaching the
// model with an account of the node. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";

import { hasTmux, Tmux } from "../../../opencode/test/e2e/tmux";
import { CLAUDE, E2E, Harness, idIn } from "./harness";

// The mock reads its scripts as each request comes; the card's is filled once the node exists.
const scripts: Record<string, string[]> = {};
const h = new Harness({ db: "vybelog_e2e_claude_depth", mcpPort: 8457, mockPort: 8458, name: "depth", project: "cc-depth", scripts });
const tm = new Tmux(`vybelog-cc-depth-${process.pid}`, "depth");
const ids = { claim: "", decision: "" };

describe.skipIf(!E2E || !hasTmux)("depth in Claude Code (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    await h.mcp("remember", { kind: "brief", track: "depth-track", text: "## order\nmeasure the port", rationale: "e2e", agent: "lead" });
    const cfg = { config_name: "depth", config_values: { repo: "depth" }, agent: "worker", track: "depth-track" };
    ids.claim = idIn(await h.mcp("remember", { text: "depth: the stub listens on 9200", ...cfg }), "clm");
    ids.decision = idIn(await h.mcp("remember", { kind: "decision", text: "depth: use 9200", rationale: "free", agent: "lead" }), "dec");
    await h.mcp("link", { edge: "supports", from: ids.claim, to: ids.decision });
    scripts["DEPTH-CARD"] = [`The node you mean:\n\n\`\`\`vybelog\n${ids.claim}\n\`\`\`\n\nThat is all.`];
    await tm.run("new-session", "-d", "-s", "keep");
    await tm.run("set-option", "-g", "focus-events", "on");
    await tm.start(`${CLAUDE} ${h.args().join(" ")}`, h.proj, { ...h.env(), TERM: "xterm-256color" });
    await tm.until(/vybelog\s+●/, { ms: 30_000 });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("the Map, Impact, a path from the mark, and the track's story", async () => {
    await tm.type(`/vybelog ${ids.claim}`, true);
    await tm.until(`Claim ${ids.claim}`);
    await tm.keys("g");
    await tm.until(/\d+ of \d+ nodes, 2 hops out · older ← → newer/);
    await tm.until(`D ${ids.decision.slice(4, 12)}`);
    await tm.keys("g");
    await tm.keys("i");
    await tm.until("1 node rests on it");
    await tm.keys("b");
    await tm.keys("k");
    await tm.until(`◆ marked ${ids.claim}`);
    await tm.keys("Escape");
    await tm.type(`/vybelog ${ids.decision}`, true);
    await tm.until(`Decision ${ids.decision}`);
    await tm.keys("p");
    await tm.until(`From ◆ ${ids.claim}`);
    await tm.until("│ supports →");
    await tm.keys("Escape");
    await tm.type(`/vybelog ${ids.claim}`, true);
    await tm.until(`Claim ${ids.claim}`);
    await tm.keys("t");
    await tm.until("Story of depth-track:");
  }, 60_000);

  test("add to prompt puts vybelog:<id> into Claude Code's prompt box", async () => {
    await tm.keys("t");
    await tm.keys("r");
    await tm.until(new RegExp(`❯\\s*vybelog:${ids.claim}`, "u"));
    // Clear the prompt box for what follows.
    await tm.keys("Escape");
    await tm.keys("C-u");
  }, 30_000);

  test("a fenced vybelog block in a reply is drawn as the node's card", async () => {
    await tm.type("DEPTH-CARD show me", true);
    const s = await tm.until(`Claim ${ids.claim}`, { ms: 30_000 });
    expect(s).toContain("depth: the stub listens on 9200");
    expect(s).toMatch(/╭─+/);
  }, 40_000);

  test("vybelog:<id> in a prompt reaches the model with an account of the node", async () => {
    const r = await h.run(`DEPTH-REF what about vybelog:${ids.claim}`);
    expect(r.code, r.err).toBe(0);
    const seen = h.seen.find((x) => x.user.includes("DEPTH-REF"));
    expect(seen?.user).toContain("<vybelog-references>");
    expect(seen?.user).toContain(`vybelog:${ids.claim} is a Claim`);
    expect(seen?.user).toContain("depth: the stub listens on 9200");
    expect(seen?.user).toContain("On track depth-track.");
  }, 40_000);
});
