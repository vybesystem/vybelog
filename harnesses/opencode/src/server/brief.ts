// The session's instructions block (docs/08 §3.3): what the Claude Code
// SessionStart and SubagentStart hooks inject, put where opencode keeps it for
// the whole session, compactions included.

import type { Cli } from "../cli";
import type { Settings } from "@vybelog/harness/settings";
import type { SessionInfo } from "./sessions";

/** The instructions block's key. */
export const BLOCK = "vybelog";

/**
 * The block's text for a session, or `undefined` for none.
 *
 * A main session gets the briefing `vybelog context` prints, as the
 * SessionStart hook gives it, and nothing when nothing is unresolved. A child
 * gets the subagent text, naming its track when its role is a track's spawn.
 */
export async function blockFor(
  info: SessionInfo,
  settings: Settings,
  run: Cli,
  where: { dir: string; project?: string },
): Promise<string | undefined> {
  const scope = where.project ? ["--project", where.project] : ["--project-dir", where.dir];
  if (info.parentID) {
    if (!settings.agent.subagent_text) return undefined;
    const args = ["hook", "subagent-context", "--harness", "opencode"];
    if (info.description && where.project) args.push("--role", info.description, "--project", where.project);
    const out = await run(args, { timeoutMs: 3000 });
    return out.ok && out.stdout.trim() ? out.stdout.trim() : undefined;
  }
  if (!settings.agent.briefing) return undefined;
  const out = await run(["context", "--max-tokens", String(settings.agent.briefing_tokens), ...scope], {
    timeoutMs: 5000,
  });
  const text = out.stdout.trim();
  if (!out.ok || !text || text.includes("nothing unresolved")) return undefined;
  return text;
}
