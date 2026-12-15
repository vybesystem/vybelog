// End to end in Claude Code's own TUI with the
// scripted model and a real vybelog-mcp: a directive written for a running
// subagent's track reaches that subagent at its next step; a question the main
// session asked, answered from elsewhere while it is idle, wakes it; and the
// agent commands record owed work. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";

import { hasTmux, Tmux } from "../../../opencode/test/e2e/tmux";
import { CLAUDE, E2E, Harness, idIn, until } from "./harness";
import type { Step } from "./messages-mock";

const scripts: Record<string, Step[]> = {
  "SESS-SPAWN": [{ tool: /^Agent$/, input: { description: "probe child", prompt: "SESS-CHILD do the work", subagent_type: "general-purpose" } }, "parent done"],
  "SESS-CHILD": [{ tool: /^Bash$/, input: { command: "sleep 12; echo child-slept", description: "sleep" } }, "child done"],
  "SESS-ASK": [{ tool: /^mcp__vybelog__remember$/, input: { kind: "question", text: "sess: which port should the stub use?" } }, "asked; carrying on"],
};
const h = new Harness({ db: "vybelog_e2e_claude_session", mcpPort: 8461, mockPort: 8462, name: "session", project: "cc-session", scripts });
const tm = new Tmux(`vybelog-cc-session-${process.pid}`, "session");

describe.skipIf(!E2E || !hasTmux)("the session additions in Claude Code (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    // A brief that names the subagent's description as its spawn binds the subagent to the track.
    await h.mcp("remember", { kind: "brief", track: "sess-track", text: "## profile\nspawn: probe child\n## order\nsleep", rationale: "e2e", agent: "lead" });
    await tm.run("new-session", "-d", "-s", "keep");
    await tm.run("set-option", "-g", "focus-events", "on");
    await tm.start(`${CLAUDE} ${h.args().join(" ")}`, h.proj, { ...h.env(), TERM: "xterm-256color" });
    await tm.until(/vybelog\s+●/, { ms: 30_000 });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("a directive for a running subagent's track reaches it at its next step", async () => {
    await tm.type("SESS-SPAWN go", true);
    // The child is running its long Bash step.
    expect(await until(() => (h.seen.some((x) => x.user.includes("SESS-CHILD")) ? true : undefined), 20_000)).toBe(true);
    await Bun.sleep(1500);
    const dir = idIn(await h.mcp("remember", { kind: "directive", track: "sess-track", text: "stop and re-read the brief", rationale: "e2e", agent: "lead" }), "dec");
    const reached = await until(
      () => (h.seen.some((x) => x.all.includes(`vybelog: directive ${dir} for track sess-track: stop and re-read the brief`)) ? true : undefined),
      30_000,
    );
    expect(reached).toBe(true);
    // The parent's requests never carried it.
    const parent = h.seen.filter((x) => x.all.includes("SESS-SPAWN go") && !x.all.includes("SESS-CHILD do the work"));
    expect(parent.some((x) => x.all.includes(`directive ${dir}`))).toBe(false);
  }, 60_000);

  test("a question the idle main session asked, answered elsewhere, wakes it", async () => {
    await tm.type("SESS-ASK please", true);
    const asked = await until(() => h.seen.find((x) => x.lastTool?.includes("qst-"))?.lastTool, 20_000);
    const question = idIn(asked ?? "", "qst");
    expect(question).not.toBe("");
    await tm.until("asked; carrying on", { ms: 20_000 });
    await Bun.sleep(1000);
    const answer = idIn(
      await h.mcp("remember", { kind: "decision", text: "use 9200", rationale: "free", agent: "lead", links: [{ edge: "answers", to: question }] }),
      "dec",
    );
    const woke = await until(() => h.seen.find((x) => x.user.includes(`${question} was answered by ${answer}`)), 30_000);
    expect(woke?.user).toContain("use 9200");
  }, 60_000);

  test("/vybelog-owed records owed work as the session's writer", async () => {
    await tm.type("/vybelog-owed drop the e2e shim", true);
    const s = await tm.until(/recorded OW-\d+: drop the e2e shim/, { ms: 15_000 });
    const ow = s.match(/OW-\d+/)![0];
    expect(await h.mcp("recall", { query: "owed", node_id: ow })).toContain("drop the e2e shim");
  }, 30_000);
});
