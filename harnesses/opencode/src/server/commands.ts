// Commands for the agent (docs/08 §3.8). They are prefixed `vybelog-` so that
// none can shadow an opencode command of the same name.

import type { Cli } from "../cli";

export interface CommandEnv {
  run: Cli;
  project?: string;
  /** The session's writer name, for what the command records. */
  agentOf(sessionID: string): Promise<string>;
  /** Put text in the session's vybelog instructions block. */
  putBlock(sessionID: string, text: string): Promise<void>;
  /** The session works on `track`: its directives join its block. */
  setTrack(sessionID: string, track: string): void;
  /** Add a message the model reads as input; `resume` starts the agent on it. */
  tell(sessionID: string, text: string, resume: boolean): Promise<void>;
}

export interface CommandDef {
  name: string;
  description: string;
  run(sessionID: string, args: string, env: CommandEnv): Promise<void>;
}

const scoped = (env: CommandEnv) => (env.project ? ["--project", env.project] : []);

export const COMMANDS: CommandDef[] = [
  {
    name: "vybelog-resume",
    description: "Put a vybelog track's resume in this session's instructions: /vybelog-resume <track>",
    async run(sessionID, args, env) {
      const track = args.trim();
      if (!track) return env.tell(sessionID, "vybelog: /vybelog-resume needs a track name.", false);
      const out = await env.run(["resume", "--track", track, ...scoped(env)], { timeoutMs: 8000 });
      if (!out.ok || !out.stdout.trim()) {
        return env.tell(sessionID, `vybelog: no resume for track ${track} (is the graph up?).`, false);
      }
      env.setTrack(sessionID, track);
      await env.putBlock(
        sessionID,
        `${out.stdout.trim()}\n\nYour first vybelog call is recall(query="resume", track="${track}"): it binds your writes to the track.`,
      );
      await env.tell(sessionID, `vybelog: the resume of track ${track} is in your instructions; start with recall(query="resume", track="${track}").`, true);
    },
  },
  {
    name: "vybelog-handoff",
    description: "Ask the agent to write its vybelog handoff now",
    async run(sessionID, _args, env) {
      await env.tell(
        sessionID,
        'Write your vybelog handoff now, with vybelog_remember(kind="handoff", ...): what is done, the commits, the very next action under a `## next` line, and what you leave running. Then carry on.',
        true,
      );
    },
  },
  {
    name: "vybelog-owed",
    description: "Record owed work in vybelog: /vybelog-owed <what is owed>",
    async run(sessionID, args, env) {
      const text = args.trim();
      if (!text) return env.tell(sessionID, "vybelog: /vybelog-owed needs the owed work's text.", false);
      const agent = await env.agentOf(sessionID);
      const out = await env.run(["owed", "add", ...scoped(env), "--agent", agent, text], { timeoutMs: 5000 });
      const id = out.stdout.match(/OW-\d+/)?.[0];
      await env.tell(sessionID, id ? `vybelog: recorded ${id}: ${text}` : `vybelog: the owed item was not recorded (is the graph up?).`, false);
    },
  },
  {
    name: "vybelog-ask",
    description: "Have the agent record a question for the user in vybelog: /vybelog-ask <question>",
    async run(sessionID, args, env) {
      const text = args.trim();
      if (!text) return env.tell(sessionID, "vybelog: /vybelog-ask needs the question.", false);
      await env.tell(
        sessionID,
        `Record this as a question in vybelog with vybelog_remember(kind="question", ...), tell me its id, and carry on: ${text}`,
        true,
      );
    },
  },
];

/** The arguments of a command invocation: its prompt's text, without the command itself. */
export function argsOf(name: string, text: string): string {
  const t = text.trim();
  return t.startsWith(`/${name}`) ? t.slice(name.length + 1).trim() : t;
}
