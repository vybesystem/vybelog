// When a session's step ends (docs/08 §3.4): let go of what its agent held, and
// record the step when it is a track's spawn. Both are `vybelog hook
// subagent-stop`, which releases with neither the graph nor the server up.

import type { SessionInfo } from "./sessions";

/** The hook's JSON for a session whose step ended. */
export function endInput(info: SessionInfo, where: { dir: string; project?: string }, now: number): string {
  const input: Record<string, unknown> = { agent_id: info.id, harness: "opencode", cwd: where.dir };
  if (where.project) input.project = where.project;
  // Only a child's step is an outcome: a main session is the person's.
  if (info.parentID && info.description) {
    input.description = info.description;
    if (info.model) {
      input.summary = {
        model: info.model,
        steps: info.toolCalls,
        ...(info.contextTokens === undefined ? {} : { context_tokens: info.contextTokens }),
        wall_min: Math.round(((now - info.startedAt) / 60_000) * 100) / 100,
      };
    }
  }
  return JSON.stringify(input);
}

/** Whether an event ends a session's step, for the plugin's purposes. */
export function endsStep(type: string, info: SessionInfo | undefined): boolean {
  if (type === "session.deleted") return true;
  // A child goes idle when its work is done, and its parent gets the report; a
  // main session going idle is the person's turn, and its holds stay.
  const done = type === "session.execution.succeeded" || type === "session.execution.failed" || type === "session.execution.interrupted";
  return done && !!info?.parentID;
}

/** Input and cache tokens of a step, as Claude Code's transcript reader counts context. */
export function contextTokens(tokens: unknown): number | undefined {
  const t = tokens as { input?: number; cache?: { read?: number; write?: number } } | undefined;
  if (!t || typeof t.input !== "number") return undefined;
  return t.input + (t.cache?.read ?? 0) + (t.cache?.write ?? 0);
}
