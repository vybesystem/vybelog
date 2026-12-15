// The shell tool (docs/08 §3.5, §3.7). opencode's `shell.create.before` names the
// command and its directory but not the session that ran it, and the tool's
// `execute.before` names the session but not the directory; a command is matched
// across the two for a few seconds. With that, a shell command gets its session's
// identity in its environment (so `vybelog lock run` and `vybelog running` record
// the right owner), and a commit it made is folded into the graph.

const WINDOW_MS = 10_000;

interface Pending {
  sessionID: string;
  at: number;
  cwd?: string;
}

export class ShellCalls {
  private pending = new Map<string, Pending>();

  constructor(private now: () => number = Date.now) {}

  /** The shell tool is about to run `command` for `sessionID`. */
  called(command: string, sessionID: string) {
    this.sweep();
    this.pending.set(command, { sessionID, at: this.now() });
  }

  /** The shell is being created for `command` in `cwd`: whose it is. */
  created(command: string, cwd: string | undefined): string | undefined {
    const p = this.pending.get(command);
    if (!p || this.now() - p.at > WINDOW_MS) return undefined;
    p.cwd = cwd;
    return p.sessionID;
  }

  /** Where `command` ran, once it has: for the post-commit hook. */
  ranIn(command: string): string | undefined {
    return this.pending.get(command)?.cwd;
  }

  private sweep() {
    const now = this.now();
    for (const [k, p] of this.pending) if (now - p.at > WINDOW_MS * 6) this.pending.delete(k);
  }
}

/** The environment a session's shell command runs with. */
export function shellEnv(agent: string, sessionID: string): Record<string, string> {
  // `vybelog lock run` names its owner from VYBELOG_AGENT_NAME, `vybelog running` from VYBELOG_AGENT.
  return { VYBELOG_AGENT_NAME: agent, VYBELOG_AGENT: agent, VYBELOG_SESSION: sessionID };
}

/**
 * The command, when a finished shell call made a commit; else `undefined`.
 * The filter is the post-commit hook's: `git commit` in the command, and not a
 * failed run. The hook then looks for a HEAD that moved, so a false match costs
 * one read.
 */
export function madeCommit(tool: string, status: string, input: unknown, result: unknown): string | undefined {
  if (tool !== "shell" || status !== "completed") return undefined;
  const command = (input as { command?: unknown } | undefined)?.command;
  if (typeof command !== "string" || !command.includes("git commit")) return undefined;
  const r = result as { output?: { exitCode?: unknown }; metadata?: { exitCode?: unknown } } | undefined;
  const code = r?.output?.exitCode ?? r?.metadata?.exitCode;
  if (typeof code === "number" && code !== 0) return undefined;
  return command;
}
