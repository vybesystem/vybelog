// vybelog in Claude Code (docs/09): the band above the prompt, one pane for the
// views, the graph explorer and settings, and what the shell hooks cannot do. The
// session integration itself stays in the hooks.

import type { Register } from "claude-code";

import { bandHooks } from "./band";
import { cardHooks } from "./card";
import { ended, startLive } from "./live";
import { paneHooks, registerCommands } from "./pane";
import { promptHooks } from "./prompt";
import { registerAgentCommands, sessionHooks } from "./session";

export const register: Register = (on) => {
  on("session.start", async ($, e, next) => {
    // The band and the stream first: a refused command takes nothing else with it.
    await startLive($);
    await registerCommands($).catch(ended);
    await registerAgentCommands($).catch(ended);
    return next(e);
  });
  paneHooks(on);
  bandHooks(on);
  cardHooks(on);
  promptHooks(on);
  sessionHooks(on);
};
