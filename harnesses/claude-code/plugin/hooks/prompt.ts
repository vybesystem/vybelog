// Graph to chat (docs/08 §7.5, docs/09 §3): a `vybelog:<id>` (or `vybelog:OW-<n>`)
// in a prompt the person sends gets a short account of that node added for the
// model, by the shared referenceBlock: at most five, 600 characters each. Its reads
// race 2 s together; past that, or on any failure, the prompt goes on as typed.

import type { On } from "claude-code";
import { atom, read } from "claude-code";

import { settingsOf } from "./config";
import { apiFor, bounded } from "./host";
import type { NodeView } from "./shared/api";
import { referenceBlock } from "./shared/model/refs";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });

export function promptHooks(on: On) {
  on("prompt.submit", async ($, e, next) => {
    // A slash command's line and a prompt nobody typed are not the person's words to the model.
    if (e.command || e.isMeta || !e.text.includes("vybelog:")) return next(e);
    const c = await read($, config);
    if (!c) return next(e);
    const s = await read($, session);
    const api = apiFor($, settingsOf(c).connection.server);
    const block = await bounded(
      $,
      referenceBlock(e.text, (ref) => api.get<NodeView>(`/nodes/${encodeURIComponent(ref)}`, { project: s?.project ?? undefined }, 2000)),
      2000,
    );
    return next(block ? { ...e, text: `${e.text}${block}` } : e);
  }).catch((_$, e, next) => next(e));
}
