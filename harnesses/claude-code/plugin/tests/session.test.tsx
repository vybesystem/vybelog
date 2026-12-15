// The session additions (docs/09 §3): a directive for the track an agent
// writes on is appended to its conversation, the main loop's or a running
// subagent's, once; an answer to a question an agent asked wakes an idle main
// session, and reaches a busy one or a subagent at its next step; and the agent
// commands.

import { expect, mock, test, type TestBody } from "claude-code/testing";

import { graph } from "./fixtures";
import { host, settle, START, STATUS } from "./host";

type On = Parameters<TestBody>[1];

let n = 0;
const frame = (data: Record<string, unknown>) =>
  `event: node\nid: s${++n}\ndata: ${JSON.stringify({ edges: [], project: "proj", written: "2026-12-13T00:00:00Z", track: null, mark: null, writer: "lead", ...data })}\n\n`;

/** The API: each agent's track as `tracks` says, else none. */
const api = (tracks: Record<string, string>) => (path: string, url: string) => {
  if (path === "/status") return { status: 200, body: STATUS };
  const m = path.match(/^\/agents\/(.+)\/track$/);
  if (m) return { status: 200, body: { agent: decodeURIComponent(m[1]!), track: tracks[decodeURIComponent(m[1]!)] ?? null } };
  return graph(path, url);
};

/** A running subagent, as $.agent.list answers it. */
function subagent(on: On) {
  on("agent.list", () => ({ value: [{ id: "a1", description: "probe child", type: "general-purpose", status: "running" }] }) as never);
}

const texts = (rows: readonly { message: { content: unknown } }[]) =>
  rows.map((r) => (Array.isArray(r.message.content) ? (r.message.content as { text?: string }[]).map((b) => b.text).join("") : String(r.message.content)));

const DIRECTIVE = frame({ id: "dec-00000000d001", kind: "decision", mark: "directive", track: "t1", text: "pause and re-read the brief" });

test("a directive for the main session's track is appended to it, once", async ($, on) => {
  const session = mock.session(on);
  on("agent.list", () => ({ value: [] }) as never);
  host(on, { api: api({ "main@sess0001": "t1" }), stream: [DIRECTIVE, DIRECTIVE, frame({ id: "dec-00000000d002", kind: "decision", mark: "directive", track: "t2", text: "not yours" })] });
  await $.session.start(START);
  await settle(() => session.appended().length >= 1);
  await settle(() => false);
  expect(texts(session.appended())).toEqual(["vybelog: directive dec-00000000d001 for track t1: pause and re-read the brief. It stands until your next handoff."]);
  expect((session.appended()[0] as { agentId?: string }).agentId).toBeUndefined();
});

test("a directive for a running subagent's track reaches that subagent alone", async ($, on) => {
  const session = mock.session(on);
  subagent(on);
  host(on, { api: api({ "probe-child@a1": "t1" }), stream: [DIRECTIVE] });
  await $.session.start(START);
  await settle(() => session.appended().length >= 1);
  expect(session.appended().map((r) => (r as { agentId?: string }).agentId)).toEqual(["a1"]);
});

test("with live directives off, nothing is appended", async ($, on) => {
  const session = mock.session(on);
  on("agent.list", () => ({ value: [] }) as never);
  host(on, { api: api({ "main@sess0001": "t1" }), settings: "[agent]\nlive_directives = false\n", stream: [DIRECTIVE] });
  await $.session.start(START);
  await settle(() => false);
  expect(session.appended()).toEqual([]);
});

/** The agent asks a question through vybelog's remember, as the model's call would. */
async function ask($: Parameters<TestBody>[0], on: On, agentId?: string) {
  on("tool.call", () => ({ result: { text: "qst-0000000000c9  question written" } }) as never);
  await $.tool.call({ tool: "mcp__vybelog__remember", kind: "question", text: "which port?", ...(agentId ? { agentId } : {}) } as never);
}

const ANSWER = frame({ id: "dec-00000000c010", kind: "decision", text: "9200", edges: [{ etype: "answers", to: "qst-0000000000c9" }] });

test("an answer to the idle main session's question wakes it", async ($, on) => {
  const submitted: string[] = [];
  on("prompt.submit", (_$, e) => {
    submitted.push(e.text);
    return { text: e.text } as never;
  });
  on("agent.list", () => ({ value: [] }) as never);
  const stream: string[] = [];
  host(on, { api: api({}), stream });
  await ask($, on);
  stream.push(ANSWER);
  await $.session.start(START);
  await settle(() => submitted.length >= 1);
  expect(submitted).toEqual(["vybelog: qst-0000000000c9 was answered by dec-00000000c010: 9200"]);
});

test("a busy main session is never woken: the answer reaches it at its next step", async ($, on) => {
  const session = mock.session(on);
  const submitted: string[] = [];
  on("prompt.submit", (_$, e) => {
    submitted.push(e.text);
    return { text: e.text } as never;
  });
  on("turn.start", (_$, e) => ({ turnId: (e as { turnId: string }).turnId }) as never);
  on("agent.list", () => ({ value: [] }) as never);
  const stream: string[] = [];
  host(on, { api: api({}), stream });
  await ask($, on);
  await $.turn.start({ turnId: "turn-1" } as never);
  stream.push(ANSWER);
  await $.session.start(START);
  await settle(() => session.appended().length >= 1);
  expect(submitted).toEqual([]);
  expect(texts(session.appended())).toEqual(["vybelog: qst-0000000000c9 was answered by dec-00000000c010: 9200"]);
});

test("a subagent's question: its answer reaches that subagent", async ($, on) => {
  const session = mock.session(on);
  subagent(on);
  const stream: string[] = [];
  host(on, { api: api({}), stream });
  await ask($, on, "a1");
  stream.push(ANSWER);
  await $.session.start(START);
  await settle(() => session.appended().length >= 1);
  expect(session.appended().map((r) => (r as { agentId?: string }).agentId)).toEqual(["a1"]);
});

test("the agent commands: resume, owed, handoff and ask", async ($, on) => {
  const submitted: string[] = [];
  const ran: string[][] = [];
  on("prompt.submit", (_$, e) => {
    submitted.push(e.text);
    return { text: e.text } as never;
  });
  on("agent.list", () => ({ value: [] }) as never);
  // The CLI's resume and owed add; project-name answers "proj".
  const clock = host(on, {
    api: api({}),
    ran,
    run: (argv) => (argv[1] === "resume" ? "## brief\nbuild it" : argv[1] === "owed" ? "OW-7  clm-0000000000a7  recorded" : undefined),
  });
  await $.session.start(START);
  const resume = JSON.stringify(await $.command.run({ command: "vybelog-resume", args: "t1" } as never));
  expect(resume).toContain("## brief");
  expect(resume).toContain('recall(query=\\"resume\\", track=\\"t1\\")');
  expect(ran.find((a) => a[1] === "resume")).toEqual(["/home/p/.local/bin/vybelog", "resume", "--track", "t1", "--project", "proj"]);
  const owed = JSON.stringify(await $.command.run({ command: "vybelog-owed", args: "drop the shim" } as never));
  expect(owed).toContain("recorded OW-7: drop the shim");
  expect(ran.find((a) => a[1] === "owed")).toContain("main@sess0001");
  await $.command.run({ command: "vybelog-handoff", args: "" } as never);
  await $.command.run({ command: "vybelog-ask", args: "which host?" } as never);
  // Each is submitted by a timer once its command has answered.
  await clock.advance(1);
  await settle(() => submitted.length >= 2);
  expect(submitted[0]).toContain('remember(kind="handoff"');
  expect(submitted[1]).toContain("carry on: which host?");
  expect(JSON.stringify(await $.command.run({ command: "vybelog-owed", args: "" } as never))).toContain("needs the owed work's text");
});
