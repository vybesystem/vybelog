// Chat to graph (docs/08 §7.5, docs/09 §6): a fenced `vybelog` block in a reply is
// drawn as a card for each node it names (an id, or an OW- number), with its kind,
// state and first line, the reply's text around it drawn as Markdown. While the
// reply streams and the fence is open, the engine draws it. A node not yet read is
// read by a timer the render hook starts, since a render hook may not write state;
// the write draws the card again. A stream event reads the cards again.

import type { EngineInterface, On } from "claude-code";
import { atom, read, update } from "claude-code";

import { settingsOf } from "./config";
import { apiFor } from "./host";
import { ended } from "./live";
import type { NodeView } from "./shared/api";
import { cut } from "./shared/model/text";
import type { VybelogCard } from "../types";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const cards = atom({ plugin: "vybelog", key: "cards" } as const, {}, { shape: "cards-1" });

const REF = /^(?:vybelog:)?([a-z]{3}-[0-9a-f]{12}|OW-\d+)$/;
/** At most this many cards are kept, and read again on a graph event. */
const KEPT = 40;

type Part = { kind: "text"; text: string } | { kind: "refs"; refs: string[] };

/** A reply's text in parts: Markdown, and the references of each closed `vybelog` fence. Undefined while one is open. */
export function parts(text: string): Part[] | undefined {
  const out: Part[] = [];
  const fence = /```vybelog[ \t]*\n([\s\S]*?)```/g;
  let at = 0;
  for (const m of text.matchAll(fence)) {
    if (m.index! > at) out.push({ kind: "text", text: text.slice(at, m.index) });
    const refs = m[1]!
      .split(/[\s,]+/)
      .map((x) => x.trim().match(REF)?.[1])
      .filter((x): x is string => !!x);
    out.push({ kind: "refs", refs: [...new Set(refs)] });
    at = m.index! + m[0].length;
  }
  const rest = text.slice(at);
  if (rest.includes("```vybelog")) return undefined;
  if (rest) out.push({ kind: "text", text: rest });
  return out;
}

/** Read the nodes `refs` name into the cards. */
export async function loadCards($: EngineInterface, refs: string[]): Promise<void> {
  const c = await read($, config);
  const s = await read($, session);
  if (!c || !refs.length) return;
  const api = apiFor($, settingsOf(c).connection.server);
  const read1 = async (ref: string): Promise<VybelogCard> => {
    const r = await api.read<NodeView>(`/nodes/${encodeURIComponent(ref)}`, { project: s?.project ?? undefined }, 2000);
    if (!r.ok) return { ref, id: null, kind: "", state: "", label: "", error: r.status === undefined ? r.error : "not in the graph" };
    const n = r.value.node;
    return { ref, id: n.id, kind: n.node_type, state: n.state.join("; "), label: n.label, error: null };
  };
  const got = await Promise.all(refs.slice(0, KEPT).map(read1));
  await update($, cards, (all) => {
    const next = { ...(all ?? {}) };
    for (const x of got) next[x.ref] = x;
    const keys = Object.keys(next);
    for (const k of keys.slice(0, Math.max(0, keys.length - KEPT))) delete next[k];
    return next;
  });
}

/** After a graph event: read the cards again, so a superseded node says so. */
export async function refreshCards($: EngineInterface): Promise<void> {
  const all = await read($, cards);
  await loadCards($, Object.keys(all));
}

export function cardHooks(on: On) {
  on("ui.render", { component: "AssistantMessage" }, async ($, e, next) => {
    const props = e.props as { text: string; isFirstOfReply?: boolean };
    if (!props.text.includes("```vybelog")) return next(e);
    const ps = parts(props.text);
    if (!ps) return next(e);
    const known = await read($, cards);
    const missing = ps.flatMap((p) => (p.kind === "refs" ? p.refs.filter((r) => !known[r]) : []));
    if (missing.length) $.clock.after(0, () => void loadCards($, missing).catch(ended));
    const { Box, Text, Markdown } = $.ui.resolve(e);
    const width = Math.max(20, e.viewport?.columns ?? 80);
    const body = (
      <Box flexDirection="column">
        {ps.map((p) =>
          p.kind === "text" ? (
            p.text.trim() ? <Markdown text={p.text.trim()} /> : null
          ) : (
            <Box flexDirection="column">
              {p.refs.map((ref) => {
                const c = known[ref];
                return (
                  <Box flexDirection="column" borderStyle="round" paddingX={1}>
                    {!c ? (
                      <Text dimColor>{`reading vybelog:${ref}…`}</Text>
                    ) : c.error ? (
                      <Text color="warning">{`vybelog:${ref}: ${c.error}`}</Text>
                    ) : (
                      <Box flexDirection="column">
                        <Text bold>{cut(`${c.kind} ${c.id}${c.state ? ` · ${c.state}` : ""}`, width - 6)}</Text>
                        <Text>{cut(c.label, (width - 6) * 3)}</Text>
                      </Box>
                    )}
                  </Box>
                );
              })}
            </Box>
          ),
        )}
      </Box>
    );
    // The bullet a reply begins with, which the engine draws when it draws the text itself.
    return props.isFirstOfReply ? (
      <Box flexDirection="row">
        <Text>{"● "}</Text>
        {body}
      </Box>
    ) : (
      body
    );
  });
}
