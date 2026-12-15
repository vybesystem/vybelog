// End to end: the pane in Claude Code's own TUI
// over a real vybelog-mcp. The views by their hotkeys, the detail following the
// focus ring, the explorer's Focus and Lineage, the finder, and settings with
// compute resources. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";

import { hasTmux, Tmux } from "../../../opencode/test/e2e/tmux";
import { CLAUDE, E2E, Harness, idIn } from "./harness";

const h = new Harness({ db: "vybelog_e2e_claude_pane", mcpPort: 8453, mockPort: 8454, name: "pane", project: "cc-pane", scripts: {} });
const tm = new Tmux(`vybelog-cc-pane-${process.pid}`, "pane");
const ids = { old: "", now: "" };

describe.skipIf(!E2E || !hasTmux)("the pane in Claude Code (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    const cfg = { config_name: "pane", config_values: { repo: "pane" }, agent: "e2e" };
    ids.old = idIn(await h.mcp("remember", { text: "pane: the stub listens on 9100", ...cfg }), "clm");
    ids.now = idIn(
      await h.mcp("remember", { text: "pane: the stub listens on 9200", ...cfg, links: [{ edge: "supersedes", to: ids.old, reason: "the port moved" }] }),
      "clm",
    );
    await h.mcp("remember", { kind: "question", text: "pane: which host?", agent: "e2e" });
    await h.mcp("remember", { kind: "brief", track: "pane-track", text: "## order\nbuild the pane", rationale: "e2e", agent: "lead" });
    await tm.start(`${CLAUDE} ${h.args().join(" ")}`, h.proj, { ...h.env(), TERM: "xterm-256color" });
    await tm.until(/vybelog\s+●\s+\?1/, { ms: 30_000 });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("the views by their hotkeys, and the detail follows the ring", async () => {
    await tm.type("/vybelog", true);
    await tm.until("pane: which host?");
    await tm.keys("2");
    await tm.until("pane-track");
    // Tab walks the ring from the header to the rows; the detail follows it.
    let s = "";
    for (let i = 0; i < 12 && !s.includes("## order"); i++) {
      await tm.keys("Tab");
      s = await tm.screen();
    }
    expect(s).toContain("## order");
    expect(s).toContain("build the pane");
    await tm.keys("4");
    await tm.until(/Machine/);
    await tm.keys("1");
    await tm.until("pane: which host?");
  }, 60_000);

  test("the explorer: /vybelog <id>, Focus with its edges, Lineage, back", async () => {
    await tm.keys("Escape");
    await tm.type(`/vybelog ${ids.now}`, true);
    let s = await tm.until(`Claim ${ids.now}`);
    expect(s).toContain("supersedes (1)");
    expect(s).toContain(ids.old);
    await tm.keys("l");
    s = await tm.until("│ supersedes: the port moved");
    expect(s).toContain(`◉ ${ids.now}`);
    await tm.keys("l");
    await tm.until("out → (");
  }, 40_000);

  test("the finder finds by words, and settings show the schema and compute resources", async () => {
    await tm.keys("f");
    await tm.until("find");
    await tm.type("listens on 9200");
    await tm.until(`${ids.now} pane: the stub listens on 9200`);
    await tm.keys("Escape");
    await tm.type("/vybelog", true);
    await tm.until("pane: which host?");
    await tm.keys("s");
    await tm.until("Connection");
    await tm.keys("r");
    await tm.until("Compute resources");
    await tm.until(/memory\s+\d+ of \d+/, { ms: 10_000 });
    await tm.keys("q");
  }, 60_000);
});
