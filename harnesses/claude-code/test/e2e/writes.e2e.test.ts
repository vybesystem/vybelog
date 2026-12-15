// End to end in Claude Code's own TUI over a
// real vybelog-mcp: a question answered from the Inbox lands in the graph as the
// person's; a question written elsewhere is told as a toast; the lock table is
// edited, checked, reviewed and written into the harness's own lock directory,
// and recorded as a decision. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

import { hasTmux, Tmux } from "../../../opencode/test/e2e/tmux";
import { CLAUDE, E2E, Harness, idIn, until } from "./harness";

const h = new Harness({ db: "vybelog_e2e_claude_writes", mcpPort: 8455, mockPort: 8456, name: "writes", project: "cc-writes", scripts: {} });
const tm = new Tmux(`vybelog-cc-writes-${process.pid}`, "writes");
let question = "";

describe.skipIf(!E2E || !hasTmux)("writes from the pane in Claude Code (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    question = idIn(await h.mcp("remember", { kind: "question", text: "writes: which port?", agent: "e2e" }), "qst");
    // Focus events on before Claude Code starts, or its own notice about them holds the toast bar.
    await tm.run("new-session", "-d", "-s", "keep");
    await tm.run("set-option", "-g", "focus-events", "on");
    await tm.start(`${CLAUDE} ${h.args().join(" ")}`, h.proj, { ...h.env({ USER: "e2e-person" }), TERM: "xterm-256color" });
    await tm.until(/vybelog\s+●\s+\?1/, { ms: 30_000 });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("a question answered from the Inbox lands in the graph, by the person", async () => {
    await tm.type("/vybelog", true);
    await tm.until("writes: which port?");
    // The ring to the question's row, then its main action.
    for (let i = 0; i < 12; i++) {
      await tm.keys("Tab");
      if ((await tm.screen()).includes(`question · ${question}`)) break;
    }
    await tm.keys("a");
    await tm.until("Answer the question");
    await tm.type("9200");
    await tm.keys("Tab");
    await tm.type("it is free");
    await tm.keys("Tab");
    await tm.keys("Enter");
    await tm.until("Write to the graph?");
    await tm.keys("y");
    // The answer is in the graph, by the person; the question has left the Inbox and the band.
    const answered = await until(async () => {
      const node = await h.mcp("recall", { query: "node", node_id: question });
      return /answers/.test(node) ? node : undefined;
    });
    const answer = idIn(answered ?? "", "dec");
    expect(answer).not.toBe("");
    expect(await h.mcp("recall", { query: "node", node_id: answer })).toContain("e2e-person");
    await tm.until("Nothing here.", { ms: 10_000 });
    await tm.until(/vybelog\s+●\s+o: open/, { ms: 10_000 });
  }, 60_000);

  test("a question written elsewhere is told as a toast", async () => {
    await h.mcp("remember", { kind: "question", text: "writes: and which host?", agent: "elsewhere" });
    // The toast stands at the top right, its text wrapped to its box.
    await tm.until(/vybelog: Open question: writes: and/, { ms: 10_000 });
  }, 20_000);

  test("the lock table edited, checked, reviewed and written, and recorded as a decision", async () => {
    await tm.keys("s");
    await tm.until("Connection");
    await tm.keys("r");
    await tm.until("Compute resources");
    await tm.keys("e");
    await tm.until("The lock table");
    // The caret stands at the table's end: a comment on its last line is a change.
    await tm.type(" # e2e");
    await tm.keys("Tab");
    await tm.keys("Enter");
    await tm.until("What it does now", { ms: 10_000 });
    // The ring is on the reason already.
    await tm.type("the e2e test");
    await tm.keys("Tab");
    await tm.keys("Enter");
    const file = join(h.tier0.VYBELOG_LOCK_DIR!, "resources.toml");
    expect(await until(() => (existsSync(file) ? true : undefined))).toBe(true);
    expect(readFileSync(file, "utf8")).toContain("# e2e");
    // The edit is recorded as a decision, which says why.
    // The table is the machine's, not a project's: its decision is in no project.
    const found = await h.mcp("recall", { query: "believe", subject: "the e2e test", all_projects: true });
    expect(found).toMatch(/dec-[0-9a-f]{12}/);
  }, 60_000);
});
