// A node in chat (docs/08 §7.5): a fenced `vybelog` block in a reply, holding
// ids or `OW-` numbers, is drawn as a card for each node, its kind, state and
// first line, read from the graph and read again as the graph changes.
// opencode's Markdown asks for an OpenTUI renderable at once, so the card is
// built that way, and filled in when its read answers.

import { BoxRenderable, type MarkdownCodeBlock, type RenderContext, TextRenderable } from "@opentui/core";
import type { NodeView } from "@vybelog/harness/api";
import { cut } from "@vybelog/harness/model/text";

import type { Env } from "./env";

/** The most nodes one block draws. */
const MOST = 5;
const REF = /^(?:vybelog:)?([a-z]{3}-[0-9a-f]{12}|OW-\d+)$/i;

/** The references a block holds, each once, at most five. */
export function blockRefs(text: string): string[] {
  const out: string[] = [];
  for (const word of text.split(/[\s,]+/)) {
    const m = word.match(REF);
    if (m && !out.includes(m[1]!)) out.push(m[1]!);
  }
  return out.slice(0, MOST);
}

/** The renderer opencode's Markdown takes for the `vybelog` language. */
export function nodeCards(ctx: RenderContext, env: Env) {
  return (block: MarkdownCodeBlock) => {
    const refs = blockRefs(block.text);
    // No reference: the block is drawn as any code is.
    if (refs.length === 0) return undefined;
    const pal = env.palette;
    const box = new BoxRenderable(ctx, {
      flexDirection: "column",
      border: true,
      borderStyle: "rounded",
      borderColor: pal.border,
      paddingLeft: 1,
      paddingRight: 1,
    });
    const fill = () => {
      if (box.isDestroyed) return;
      for (const [i, ref] of refs.entries()) {
        void env.api.read<NodeView>(`/nodes/${encodeURIComponent(ref)}`, { project: env.project() }).then((r) => {
          if (box.isDestroyed) return;
          const head = heads[i]!;
          const body = bodies[i]!;
          if (!r.ok) {
            head.content = `${ref} · ${r.status === undefined ? "vybelog is not answering" : r.error}`;
            head.fg = pal.warning;
            return;
          }
          const n = r.value.node;
          head.content = `${n.node_type} ${n.id}${n.state[0] ? ` · ${n.state[0]}` : ""}`;
          head.fg = pal.kind(n.node_type);
          body.content = cut(n.label.split("\n")[0] ?? "", 200);
        });
      }
    };
    const heads: TextRenderable[] = [];
    const bodies: TextRenderable[] = [];
    for (const ref of refs) {
      const head = new TextRenderable(ctx, { content: `${ref} · reading…`, fg: pal.muted });
      const body = new TextRenderable(ctx, { content: "", fg: pal.text, wrapMode: "word" });
      heads.push(head);
      bodies.push(body);
      box.add(head);
      box.add(body);
    }
    fill();
    const off = env.live.onBump(() => (box.isDestroyed ? off() : fill()));
    return box;
  };
}
