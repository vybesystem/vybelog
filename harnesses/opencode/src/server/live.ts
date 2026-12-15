// Live directives and waking agents (docs/08 §3.6), from vybelog's event stream.
//
// Each session's instructions block is its base (the briefing, the subagent
// text, or a resume put there by /vybelog-resume), then the directives standing
// for its track, then the answers to its own questions. A directive is added
// when it lands and dropped at the track's next handoff, as it stands until
// then. An answer to a question the session asked is added to its block; if the
// session is idle it is woken with a message naming the answer, and if it is
// busy it is never interrupted: it reads the answer at its next step, and is
// woken on going idle only if it went idle without one.

import type { EventDto } from "@vybelog/harness/api";
import type { Settings } from "@vybelog/harness/settings";

export interface LiveEffects {
  /** Write the session's block (an empty text removes it). */
  putBlock(sessionID: string, text: string): Promise<void>;
  /** Add a message the model reads as input; `resume` starts the agent on it. */
  tell(sessionID: string, text: string, resume: boolean): Promise<void>;
  /** The track an agent's writes land on, as the server decides it. */
  trackOf(agent: string): Promise<string | undefined>;
}

interface Answer {
  question: string;
  by: string;
  text: string;
}

interface State {
  agent: string;
  base: string;
  /** Set by /vybelog-resume for a main session; a child's is asked of the server. */
  track?: string;
  directives: Map<string, { track: string; text: string }>;
  answers: Answer[];
  /** Answers that landed since its last step, which it has not read. */
  unseen: Answer[];
  idle: boolean;
}

/** The most answers a block keeps. */
const ANSWERS_KEPT = 5;

export class Live {
  private sessions = new Map<string, State>();
  private askedBy = new Map<string, string>();

  constructor(
    private settings: Settings,
    private effects: LiveEffects,
  ) {}

  /** A session the plugin knows, with its writer name. */
  known(sessionID: string, agent: string) {
    if (!this.sessions.has(sessionID)) {
      this.sessions.set(sessionID, { agent, base: "", directives: new Map(), answers: [], unseen: [], idle: false });
    }
  }

  async setBase(sessionID: string, text: string) {
    const s = this.sessions.get(sessionID);
    if (!s) return;
    s.base = text;
    await this.write(sessionID, s);
  }

  setTrack(sessionID: string, track: string) {
    const s = this.sessions.get(sessionID);
    if (s) s.track = track;
  }

  /** The session asked `question`. */
  asked(question: string, sessionID: string) {
    this.askedBy.set(question, sessionID);
  }

  /** The session is making a model request: it reads its block now. */
  step(sessionID: string) {
    const s = this.sessions.get(sessionID);
    if (!s) return;
    s.unseen = [];
    s.idle = false;
  }

  busy(sessionID: string) {
    const s = this.sessions.get(sessionID);
    if (s) s.idle = false;
  }

  /** The session is about to go idle: wake it if an answer landed that it has not read. */
  async idle(sessionID: string) {
    const s = this.sessions.get(sessionID);
    if (!s) return;
    s.idle = true;
    if (s.unseen.length && this.settings.agent.wake_on_answer === "idle") {
      const a = s.unseen[s.unseen.length - 1];
      s.unseen = [];
      s.idle = false;
      await this.effects.tell(sessionID, wakeText(a), true);
    }
  }

  forget(sessionID: string) {
    this.sessions.delete(sessionID);
    for (const [q, sid] of this.askedBy) if (sid === sessionID) this.askedBy.delete(q);
  }

  async onEvent(ev: EventDto) {
    if (ev.mark === "directive" && ev.track && this.settings.agent.live_directives) {
      for (const [sid, s] of this.sessions) {
        const track = s.track ?? (await this.effects.trackOf(s.agent));
        if (track !== ev.track) continue;
        s.directives.set(ev.id, { track: ev.track, text: ev.text });
        await this.write(sid, s);
      }
    }
    if (ev.mark === "handoff" && ev.track) {
      for (const [sid, s] of this.sessions) {
        let dropped = false;
        for (const [id, d] of s.directives) {
          if (d.track === ev.track) {
            s.directives.delete(id);
            dropped = true;
          }
        }
        if (dropped) await this.write(sid, s);
      }
    }
    for (const e of ev.edges) {
      if (e.etype !== "answers") continue;
      const sid = this.askedBy.get(e.to);
      const s = sid ? this.sessions.get(sid) : undefined;
      if (!sid || !s) continue;
      const answer = { question: e.to, by: ev.id, text: ev.text };
      s.answers = [...s.answers, answer].slice(-ANSWERS_KEPT);
      await this.write(sid, s);
      if (s.idle && this.settings.agent.wake_on_answer === "idle") {
        s.idle = false;
        await this.effects.tell(sid, wakeText(answer), true);
      } else {
        s.unseen.push(answer);
      }
    }
  }

  /** The block as it stands. */
  block(sessionID: string): string | undefined {
    const s = this.sessions.get(sessionID);
    return s ? compose(s) : undefined;
  }

  private async write(sessionID: string, s: State) {
    await this.effects.putBlock(sessionID, compose(s));
  }
}

function compose(s: State): string {
  const parts = [s.base.trim()];
  for (const [id, d] of s.directives) {
    parts.push(`DIRECTIVE ${id} for track ${d.track}, until your next handoff: ${d.text}`);
  }
  for (const a of s.answers) parts.push(`ANSWERED ${a.question} by ${a.by}: ${a.text}`);
  return parts.filter(Boolean).join("\n\n");
}

export function wakeText(a: Answer): string {
  return `vybelog: your question ${a.question} was answered by ${a.by}: ${a.text.slice(0, 300)}`;
}

/** The question id a `remember(kind="question")` result names, if it wrote one. */
export function questionWritten(tool: string, input: unknown, output: unknown): string | undefined {
  if (tool !== "vybelog_remember") return undefined;
  if ((input as { kind?: unknown } | undefined)?.kind !== "question") return undefined;
  const text = typeof output === "string" ? output : JSON.stringify(output ?? "");
  return text.match(/(qst-[0-9a-f]{12})\s+question written/)?.[1];
}
