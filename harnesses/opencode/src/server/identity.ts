// Who is writing (docs/08 §3.2): what `vybelog hook identity` does for Claude
// Code, done in opencode's `execute.before`. It changes one argument and decides
// nothing: a call that names its writer is sent as the model wrote it.

/** The MCP server's name in opencode, so its tools are `vybelog_<tool>`. */
export const SERVER = "vybelog";

export interface Who {
  /** `<role>@<session id>`. */
  agent: string;
  /** A child session: one a subagent runs in. */
  child: boolean;
}

const blank = (v: unknown) => typeof v !== "string" || v.trim() === "";

/**
 * The input with the writer filled in, or `undefined` to leave the call alone.
 *
 * - `remember`, `hold`: `agent`.
 * - `link`: `agent`, only when it voids; any other link names no writer.
 * - `recall`: `caller`, only in a child session; a main session's reads stay
 *   anonymous, so it is never bound to a track it resumes only to read.
 */
export function fillIdentity(tool: string, input: unknown, who: Who): Record<string, unknown> | undefined {
  if (!tool.startsWith(`${SERVER}_`) || !input || typeof input !== "object" || Array.isArray(input)) return undefined;
  const args = input as Record<string, unknown>;
  switch (tool.slice(SERVER.length + 1)) {
    case "remember":
    case "hold":
      return blank(args.agent) ? { ...args, agent: who.agent } : undefined;
    case "link":
      return args.void === true && blank(args.agent) ? { ...args, agent: who.agent } : undefined;
    case "recall":
      return who.child && blank(args.caller) ? { ...args, caller: who.agent } : undefined;
    default:
      return undefined;
  }
}
