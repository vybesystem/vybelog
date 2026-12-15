// End to end: the harness integration under
// real `opencode --standalone` sessions. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { SQL } from "bun";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

import { slug } from "@vybelog/harness/names";
import { DEAD, E2E, Harness, idIn, type Tool, until } from "./harness";
import type { Step } from "./mock-model";

const PROJECT = "oc-e2e";
const SPAWN = "e2e audit the lock table";
const TRACK = "e2e-lock";

const scripts: Record<string, Step[]> = {
  "E2E-WRITE": [{ tool: /^vybelog_remember$/, args: { kind: "question", text: "e2e: who wrote this question?" } }],
  "E2E-SHELL": [
    {
      tool: /^shell$/,
      args: {
        command: "env | grep -E '^VYBELOG_(AGENT|AGENT_NAME|SESSION)=' | sort; git commit -q --allow-empty -F .git/e2e-msg && echo COMMITTED",
      },
    },
  ],
  "E2E-SUBAGENT": [{ tool: /^subagent$/, args: { agent: "general", description: SPAWN, prompt: "CHILD-HOLD" } }, "waiting for the child"],
  // Before CHILD-HOLD: the child's report quotes its last words.
  "<background-result": [{ tool: /^shell$/, args: { command: 'sleep 2; "$VYBELOG_BIN" lock list vm' } }],
  "CHILD-HOLD": [
    { tool: /^vybelog_hold$/, args: { action: "acquire", name: "vm", purpose: "e2e child hold" } },
    { tool: /^vybelog_remember$/, args: { kind: "question", text: "e2e: the child's question" } },
  ],
  "E2E-TIMEOUT": [{ tool: /^vybelog_recall$/, args: { query: "await_answer", node_id: "", timeout_s: 20 } }],
};

const h = new Harness({ db: "vybelog_e2e_opencode", mcpPort: 8431, mockPort: 8432, name: "server", project: PROJECT, scripts });

/** The parent's `lock list vm`, run after the child ended: a real listing, without the child's hold. */
function expectReleased(tools: Tool[]) {
  const list = tools.filter((t) => t.tool === "shell").pop()?.output ?? "";
  expect(list).toMatch(/vm: \d+ of 8 guest held/);
  expect(list).not.toContain("e2e child hold");
}

describe.skipIf(!E2E)("the server part under opencode (docs/08)", () => {
  beforeAll(async () => {
    await h.start();
    // A track whose brief names the child's description as its spawn, and an
    // open question for the main session's briefing.
    await h.mcp("remember", {
      kind: "brief",
      track: TRACK,
      text: `## constraints\nStay in scope.\n\n## profile\nspawn: ${SPAWN}`,
      rationale: "the e2e fixture",
      agent: "e2e-coordinator",
    });
    const q = await h.mcp("remember", { kind: "question", text: "e2e: which port does the stub use?", agent: "e2e-coordinator" });
    const questionID = q.match(/qst-[0-9a-f]{12}/)?.[0] ?? "";
    expect(questionID).not.toBe("");
    (scripts["E2E-TIMEOUT"][0] as { args: Record<string, unknown> }).args.node_id = questionID;
    writeFileSync(join(h.proj, ".git/e2e-msg"), `Accept the shim\n\nOwed: e2e drop the shim once opencode has the API\nOwed-area: ${PROJECT}\n`);
  }, 120_000);

  afterAll(() => h.stop());

  test("a main session is briefed, and its write lands in the project as main@<session>", async () => {
    const r = await h.run("E2E-WRITE");
    expect(r.code).toBe(0);
    const write = r.tools.find((t) => t.tool === "vybelog_remember");
    expect(write?.output).toContain("question written");
    expect(write?.output).toMatch(/\(main@ses_[A-Za-z0-9]+\)/);
    expect(write?.output).not.toContain("NOT IN ANY PROJECT");
    const first = h.seen.filter((s) => s.user.includes("E2E-WRITE") && s.answered === 0)[0];
    expect(first?.system).toContain("e2e: which port does the stub use?");
    expect(first?.tools).toContain("vybelog_recall");
  }, 120_000);

  test("a child gets the subagent text, is named by its spawn, binds its track, records its step and lets go of its hold", async () => {
    const r = await h.run("E2E-SUBAGENT");
    expect(r.code).toBe(0);
    const childFirst = h.seen.filter((s) => s.user.includes("CHILD-HOLD") && s.answered === 0)[0];
    expect(childFirst?.system).toContain("vybelog_recall");
    expect(childFirst?.system).toContain(`track ${TRACK}`);
    const held = h.seen.filter((s) => s.user.includes("CHILD-HOLD") && s.answered === 1)[0];
    expect(held?.lastTool).toContain("held vm");
    const wrote = h.seen.filter((s) => s.user.includes("CHILD-HOLD") && s.answered === 2)[0];
    expect(wrote?.lastTool).toMatch(new RegExp(`\\(${slug(SPAWN)}@ses_[A-Za-z0-9]+\\)`));
    expect(wrote?.lastTool).toContain(`track ${TRACK} (matched to your role)`);
    // Two seconds after the child's end, from inside the parent's session (so
    // not by opencode exiting): its hold is gone.
    expectReleased(r.tools);
    // Its step is recorded on its track.
    const db = new SQL(h.graph);
    const [{ n }] = await db.unsafe("SELECT COUNT(*) AS n FROM `node_track` WHERE `track` = ? AND `mark` = 'outcome'", [TRACK]);
    await db.close();
    expect(Number(n)).toBeGreaterThanOrEqual(1);
  }, 180_000);

  test("a child's hold is released with the graph down", async () => {
    const before = h.seen.length;
    const r = await h.run("E2E-SUBAGENT", { VYBELOG_DOLT_URL: DEAD });
    expect(r.code).toBe(0);
    const held = h.seen.slice(before).find((s) => s.user.includes("CHILD-HOLD") && s.answered === 1);
    expect(held?.lastTool).toContain("held vm");
    expectReleased(r.tools);
  }, 180_000);

  test("a shell command knows its session, and its commit is seeded", async () => {
    const r = await h.run("E2E-SHELL");
    expect(r.code).toBe(0);
    const out = r.tools.find((t) => t.tool === "shell")?.output ?? "";
    expect(out).toMatch(/VYBELOG_AGENT_NAME=main@ses_[A-Za-z0-9]+/);
    expect(out).toMatch(/VYBELOG_SESSION=ses_[A-Za-z0-9]+/);
    expect(out).toContain("COMMITTED");
    const owed = await until(async () => {
      const list = await h.cli(["owed", "list", "--project", PROJECT]);
      return list.includes("e2e drop the shim") ? list : undefined;
    });
    expect(owed).toBeDefined();
  }, 120_000);

  test("the MCP timeout is in milliseconds", async () => {
    h.settings("[agent]\nmcp_timeout_s = 3\n");
    try {
      const r = await h.run("E2E-TIMEOUT");
      expect(r.code).toBe(0);
      // await_answer was asked to wait 20 s; a 3-second execution timeout cut it.
      expect(r.wallMs).toBeLessThan(15_000);
    } finally {
      h.settings();
    }
  }, 120_000);

  test("a vybelog:<id> in a prompt reaches the model with an account of the node (docs/08 §7.5)", async () => {
    const id = idIn(await h.mcp("remember", { kind: "decision", text: "e2e: use port 9200", rationale: "it is free", agent: "e2e" }), "dec");
    const r = await h.run(`E2E-REF what about vybelog:${id} and vybelog:OW-999?`);
    expect(r.code).toBe(0);
    const seen = h.seen.find((s) => s.user.includes("E2E-REF"))!;
    expect(seen.user).toContain("<vybelog-references>");
    expect(seen.user).toContain(`vybelog:${id} is a Decision`);
    expect(seen.user).toContain("e2e: use port 9200");
    expect(seen.user).toContain("vybelog:OW-999 could not be read from the graph.");
  }, 120_000);

  test("with vybelog down, a session runs as if the plugin were absent", async () => {
    h.settings("", "http://127.0.0.1:8499");
    try {
      const r = await h.run("just say hello", { VYBELOG_DOLT_URL: DEAD });
      expect(r.code).toBe(0);
      expect(r.texts.join(" ")).toContain("hello from the mock");
    } finally {
      h.settings();
    }
  }, 120_000);
});
