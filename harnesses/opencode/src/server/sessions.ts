// What the plugin knows of each session (docs/08 §3.2-§3.4): who it is to
// vybelog, whether it is a child, and the measures of its step. Kept per project
// location, as the plugin instance is; rebuilt from opencode's session API when a
// location loads again.

import { agentName, descriptionOf, slug } from "@vybelog/harness/names";

export interface SessionInfo {
  id: string;
  /** Set for a child session: one a subagent runs in. */
  parentID?: string;
  /** `main`, or the slug of the description the child was spawned with. */
  role: string;
  /** `<role>@<id>`: whom vybelog attributes the session's writes to. */
  agent: string;
  /** A child's whole description, as its spawn named it. */
  description?: string;
  /** When the plugin first saw it, in ms. */
  startedAt: number;
  /** Tool calls so far: a step's `steps`, as Claude Code's transcript counts them. */
  toolCalls: number;
  /** `provider/model` of its last model request. */
  model?: string;
  /** Input and cache tokens of its last step. */
  contextTokens?: number;
  /** Whether its instructions block has been written. */
  briefed: boolean;
}

/** The little of opencode's session API this needs. */
export interface SessionSource {
  get(sessionID: string): Promise<{ parentID?: string | null; agent?: string; title?: string } | undefined>;
}

export class Sessions {
  private known = new Map<string, SessionInfo>();
  /** Descriptions learned from the subagent tool before the child was looked up. */
  private spawned = new Map<string, string>();

  constructor(
    private source: SessionSource,
    private now: () => number = Date.now,
  ) {}

  /** The session's info, looked up once. A lookup that fails makes a main session. */
  async info(sessionID: string): Promise<SessionInfo> {
    const had = this.known.get(sessionID);
    if (had) return had;
    const s = await this.source.get(sessionID).catch(() => undefined);
    const parentID = s?.parentID ?? undefined;
    const description = parentID ? descriptionOf(this.spawned.get(sessionID) ?? s?.title) : undefined;
    const role = parentID ? slug(description ?? "") || "subagent" : "main";
    const info: SessionInfo = {
      id: sessionID,
      parentID,
      role,
      agent: agentName(role, sessionID),
      description,
      startedAt: this.now(),
      toolCalls: 0,
      briefed: false,
    };
    // Another hook may have looked it up while this one waited.
    const raced = this.known.get(sessionID);
    if (raced) return raced;
    this.known.set(sessionID, info);
    return info;
  }

  /** The cached info, without a lookup. */
  peek(sessionID: string): SessionInfo | undefined {
    return this.known.get(sessionID);
  }

  /** The subagent tool named this child's description (its `execute.after`). */
  noteSpawn(childID: string, description: string | undefined) {
    if (description) this.spawned.set(childID, description);
  }

  forget(sessionID: string) {
    this.known.delete(sessionID);
    this.spawned.delete(sessionID);
  }
}
