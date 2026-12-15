// What the shell hooks cannot do (docs/09 §3), for this session's agents: the main
// loop, named main@<first 8 of the session id>, and each running subagent, named
// <slug of its description>@<its id>, as the identity hook names them.
// - A directive for the track an agent writes on is appended to its conversation,
//   which it reads at its next step.
// - An answer to a question an agent asked is appended to it too; an idle main
//   session is woken with it instead, by a prompt Claude Code starts only when the
//   session is idle, unless `agent.wake_on_answer` is off.
// - The agent commands: /vybelog-resume, /vybelog-handoff, /vybelog-owed, /vybelog-ask.

import type { EngineInterface, On } from "claude-code";
import { atom, read, update } from "claude-code";

import { settingsOf } from "./config";
import { apiFor } from "./host";
import { ended } from "./live";
import type { AgentTrackDto, EventDto } from "./shared/api";
import type { Frame } from "./shared/api-client";
import { slug } from "./shared/names";
import { EMPTY_AGENTS } from "./state";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const agents = atom({ plugin: "vybelog", key: "agents" } as const, EMPTY_AGENTS, { shape: "agents-1" });

/** The words that wake an agent, or reach it, with an answer. */
export const answered = (question: string, id: string, text: string) => `vybelog: ${question} was answered by ${id}: ${text.slice(0, 300)}`;

/** This session's agents to vybelog: the main loop ("") and each running subagent, by name. */
async function loops($: EngineInterface): Promise<{ loop: string; agent: string }[]> {
  const s = await read($, session);
  if (!s) return [];
  const out = [{ loop: "", agent: s.agent }];
  for (const a of await $.agent.list().catch(() => [])) {
    if (a.status === "running") out.push({ loop: a.id, agent: `${slug(a.description) || slug(a.type) || "agent"}@${a.id}` });
  }
  return out;
}

/** A row the agent of `loop` reads at its next step. */
async function tell($: EngineInterface, loop: string, text: string): Promise<void> {
  await $.session.append({ message: { type: "user", content: [{ type: "text", text }] }, ...(loop ? { agentId: loop } : {}) } as never);
}

/** Once per node and loop, across reloads. */
async function first($: EngineInterface, key: string): Promise<boolean> {
  if ((await read($, agents)).told.includes(key)) return false;
  await update($, agents, (a) => ({ ...(a ?? EMPTY_AGENTS), told: [...(a?.told ?? []), key].slice(-500) }));
  return true;
}

/** A burst of the stream's frames: directives for this session's tracks, answers to its questions. */
export async function sessionEvents($: EngineInterface, frames: Frame[]): Promise<void> {
  const c = await read($, config);
  const s = await read($, session);
  if (!c || !s) return;
  const settings = settingsOf(c);
  const events = frames.flatMap((f) => {
    if (f.event !== "node") return [];
    try {
      return [JSON.parse(f.data) as EventDto];
    } catch {
      return [];
    }
  });
  for (const ev of events) {
    if (ev.mark === "directive" && ev.track && settings.agent.live_directives) {
      const api = apiFor($, settings.connection.server);
      for (const l of await loops($)) {
        const r = await api.read<AgentTrackDto>(`/agents/${encodeURIComponent(l.agent)}/track`, { project: s.project ?? undefined }, 2000);
        if (!r.ok || r.value.track !== ev.track) continue;
        if (await first($, `${ev.id}@${l.loop}`)) {
          await tell($, l.loop, `vybelog: directive ${ev.id} for track ${ev.track}: ${ev.text.slice(0, 300)}. It stands until your next handoff.`);
        }
      }
    }
    for (const e of ev.edges) {
      if (e.etype !== "answers") continue;
      const asked = (await read($, agents)).asked;
      const loop = asked[e.to];
      if (loop === undefined || !(await first($, `${ev.id}@${loop}`))) continue;
      const words = answered(e.to, ev.id, ev.text);
      const busy = (await read($, agents)).busy;
      // An idle main session is woken; a busy one, or a subagent, reads it at its next step.
      if (loop === "" && !busy && settings.agent.wake_on_answer === "idle") await $.prompt.submit({ text: words } as never);
      else await tell($, loop, words);
    }
  }
}

const scoped = (project: string | null | undefined) => (project ? ["--project", project] : []);

export async function registerAgentCommands($: EngineInterface): Promise<void> {
  await $.command.register({ name: "vybelog-resume", description: "vybelog: put a track's resume before the agent", argumentHint: "<track>" });
  await $.command.register({ name: "vybelog-handoff", description: "vybelog: ask the agent to write its handoff now" });
  await $.command.register({ name: "vybelog-owed", description: "vybelog: record owed work", argumentHint: "<what is owed>" });
  await $.command.register({ name: "vybelog-ask", description: "vybelog: have the agent record a question and carry on", argumentHint: "<question>" });
}

export function sessionHooks(on: On) {
  // Which questions this session's agents asked: a question's answer finds its asker here.
  on("tool.call", { tool: "mcp__vybelog__remember" }, async ($, e, next) => {
    const result = await next(e);
    if ((e as { kind?: string }).kind === "question") {
      const id = JSON.stringify(result).match(/qst-[0-9a-f]{12}/)?.[0];
      const loop = (e as { agentId?: string }).agentId ?? "";
      if (id) await update($, agents, (a) => ({ ...(a ?? EMPTY_AGENTS), asked: { ...(a?.asked ?? {}), [id]: loop } }));
    }
    return result;
  });

  // Whether the main loop is busy: a busy one is never woken.
  on("turn.start", async ($, e, next) => {
    if (!(e as { agentId?: string }).agentId) await update($, agents, (a) => ({ ...(a ?? EMPTY_AGENTS), busy: true }));
    return next(e);
  });
  on("turn.complete", async ($, e, next) => {
    if (!(e as { agentId?: string }).agentId) await update($, agents, (a) => ({ ...(a ?? EMPTY_AGENTS), busy: false }));
    return next(e);
  });

  on("command.run", { command: "vybelog-resume" }, async ($, e) => {
    const track = e.args.trim();
    if (!track) return { text: "vybelog: /vybelog-resume needs a track name." };
    const c = await read($, config);
    const s = await read($, session);
    if (!c) return { text: "vybelog: not started yet." };
    const r = await $.process
      .run([settingsOf(c).connection.vybelog_bin, "resume", "--track", track, ...scoped(s?.project)], { timeoutMs: 8000 })
      .catch(() => undefined);
    if (!r || r.exitCode !== 0 || !r.stdout.trim()) return { text: `vybelog: no resume for track ${track} (is the graph up?).` };
    return { text: `${r.stdout.trim()}\n\nYour first vybelog call is recall(query="resume", track="${track}"): it binds your writes to the track.` };
  });

  // A prompt submitted from a command's own hook would wait on the turn that hook holds:
  // it is submitted from a timer, once the command has answered.
  on("command.run", { command: "vybelog-handoff" }, async ($) => {
    const text =
      'Write your vybelog handoff now, with remember(kind="handoff", ...): what is done, the commits, the very next action under a `## next` line, and what you leave running. Then carry on.';
    $.clock.after(0, () => void $.prompt.submit({ text } as never).catch(ended));
    return { text: "vybelog: the agent is asked for its handoff." };
  });

  on("command.run", { command: "vybelog-owed" }, async ($, e) => {
    const text = e.args.trim();
    if (!text) return { text: "vybelog: /vybelog-owed needs the owed work's text." };
    const c = await read($, config);
    const s = await read($, session);
    if (!c || !s) return { text: "vybelog: not started yet." };
    const r = await $.process
      .run([settingsOf(c).connection.vybelog_bin, "owed", "add", ...scoped(s.project), "--agent", s.agent, text], { timeoutMs: 5000 })
      .catch(() => undefined);
    const id = r?.stdout.match(/OW-\d+/)?.[0];
    return { text: id ? `vybelog: recorded ${id}: ${text}` : "vybelog: the owed item was not recorded (is the graph up?)." };
  });

  on("command.run", { command: "vybelog-ask" }, async ($, e) => {
    const text = e.args.trim();
    if (!text) return { text: "vybelog: /vybelog-ask needs the question." };
    const ask = `Record this as a question in vybelog with remember(kind="question", ...), tell me its id, and carry on: ${text}`;
    $.clock.after(0, () => void $.prompt.submit({ text: ask } as never).catch(ended));
    return { text: "vybelog: the agent is asked to record the question." };
  });
}
