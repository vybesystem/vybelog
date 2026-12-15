// Live features (docs/08 §3.6), end to end: a directive refreshes
// the block of a session on its track; an answer wakes an idle asker and never a
// busy one. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";

import { E2E, Harness, idIn, until } from "./harness";
import type { Step } from "./mock-model";

const PROJECT = "oc-live";
const SPAWN = "e2e watch for directives";
const TRACK = "e2e-live";
const DIRECTIVE = "e2e: pause and re-read the brief";

const scripts: Record<string, Step[]> = {
  // First: a child's report quotes its words, and a wake message is its own turn.
  "<background-result": ["the child is done"],
  "was answered by": ["woken: I have the answer"],
  "E2E-DIRECTIVE": [{ tool: /^subagent$/, args: { agent: "general", description: SPAWN, prompt: "CHILD-DIRECTIVE" } }, "waiting for the child"],
  "CHILD-DIRECTIVE": [{ tool: /^shell$/, args: { command: "sleep 6; echo slept" } }, "child done"],
  "E2E-BUSY": [
    { tool: /^vybelog_remember$/, args: { kind: "question", text: "e2e: the busy session's question?" } },
    { tool: /^shell$/, args: { command: "sleep 6; echo slept" } },
    "busy done",
  ],
  "E2E-WAKE": [
    { tool: /^vybelog_remember$/, args: { kind: "question", text: "e2e: the idle session's question?" } },
    { tool: /^subagent$/, args: { agent: "general", description: "e2e sleep a while", prompt: "CHILD-SLEEP" } },
    "waiting for the child",
  ],
  "CHILD-SLEEP": [{ tool: /^shell$/, args: { command: "sleep 12; echo slept" } }, "child slept"],
};

const h = new Harness({ db: "vybelog_e2e_opencode_live", mcpPort: 8433, mockPort: 8434, name: "live", project: PROJECT, scripts });

async function answer(question: string, text: string) {
  const out = await h.mcp("remember", {
    kind: "decision",
    text,
    rationale: "the e2e answer",
    agent: "e2e-coordinator",
    links: [{ edge: "answers", to: question }],
  });
  expect(idIn(out, "dec")).not.toBe("");
}

describe.skipIf(!E2E)("live directives and waking (docs/08 §3.6)", () => {
  beforeAll(async () => {
    await h.start();
    await h.mcp("remember", {
      kind: "brief",
      track: TRACK,
      text: `## constraints\nStay in scope.\n\n## profile\nspawn: ${SPAWN}`,
      rationale: "the e2e fixture",
      agent: "e2e-coordinator",
    });
  }, 120_000);

  afterAll(() => h.stop());

  test("a directive for a session's track reaches its next step, and no other session's", async () => {
    const run = h.spawn("E2E-DIRECTIVE");
    // The child has asked for its shell command, and is running it.
    const started = await until(() => h.seen.find((s) => s.user.includes("CHILD-DIRECTIVE") && s.answered === 0), 30_000);
    expect(started).toBeDefined();
    await h.mcp("remember", { kind: "directive", track: TRACK, text: DIRECTIVE, rationale: "the plan changed", agent: "e2e-coordinator" });
    const r = await run.done;
    expect(r.code).toBe(0);
    // A block that changes after a session's first request reaches it as a
    // `<system-update>` message, not in the system prompt.
    const next = h.seen.find((s) => s.user.includes("CHILD-DIRECTIVE") && s.answered === 1);
    expect(next?.all).toContain(`for track ${TRACK}, until your next handoff: ${DIRECTIVE}`);
    // The parent is on no track: nothing it is sent holds the directive.
    const parent = h.seen.filter((s) => s.user.includes("<background-result")).pop();
    expect(parent?.all).toBeDefined();
    expect(parent?.all).not.toContain(DIRECTIVE);
  }, 120_000);

  test("an answer reaches a busy asker's next step and never interrupts it", async () => {
    const run = h.spawn("E2E-BUSY");
    const asked = await until(() => h.seen.find((s) => s.user.includes("E2E-BUSY") && s.answered === 1), 30_000);
    const question = idIn(asked?.lastTool ?? "", "qst");
    expect(question).not.toBe("");
    // It is now running its 6-second shell command.
    await answer(question, "e2e: the busy answer");
    const r = await run.done;
    expect(r.code).toBe(0);
    const after = h.seen.find((s) => s.user.includes("E2E-BUSY") && s.answered === 2);
    expect(after?.all).toContain(`ANSWERED ${question} by dec-`);
    expect(h.seen.some((s) => s.user.includes(`${question} was answered by`))).toBe(false);
  }, 120_000);

  test("an answer wakes an idle asker", async () => {
    const run = h.spawn("E2E-WAKE");
    const asked = await until(() => h.seen.find((s) => s.user.includes("E2E-WAKE") && s.answered === 1), 30_000);
    const question = idIn(asked?.lastTool ?? "", "qst");
    expect(question).not.toBe("");
    // The parent has spawned its child, said it waits, and gone idle.
    expect(await until(() => h.seen.find((s) => s.user.includes("E2E-WAKE") && s.answered === 2), 30_000)).toBeDefined();
    await Bun.sleep(1000);
    await answer(question, "e2e: the idle answer");
    const woken = await until(() => h.seen.findIndex((s) => s.user.includes(`${question} was answered by`)), 15_000);
    const r = await run.done;
    expect(r.code).toBe(0);
    const at = h.seen.findIndex((s) => s.user.includes(`${question} was answered by`));
    expect(at).toBeGreaterThanOrEqual(0);
    expect(woken).toBeDefined();
    expect(h.seen[at].user).toContain("e2e: the idle answer");
    // Woken while its child still slept: before the child's report came back.
    const report = h.seen.findIndex((s) => s.user.includes("<background-result") && s.user.includes("child slept"));
    expect(report).toBeGreaterThan(at);
  }, 120_000);
});
