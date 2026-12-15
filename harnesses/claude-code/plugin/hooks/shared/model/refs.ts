// `vybelog:<id>` in a prompt (docs/08 §7.5): the interface copies a node's
// reference, the person pastes it into a prompt, and the harness adds a short
// account of each node referred to, so the model reads what the person meant.
// At most five, each at most 600 characters.

import type { NodeView } from "../api";
import { cut } from "./text";

export const MAX_REFS = 5;
export const REF_CHARS = 600;

const REF = /vybelog:((?:[a-z]{3}-[0-9a-f]{12})|(?:OW-\d+))(?![0-9a-zA-Z])/g;

/** The references in `text`, each once, in order, at most five. */
export function refsIn(text: string): string[] {
  const out: string[] = [];
  for (const m of text.matchAll(REF)) {
    const ref = m[1]!;
    if (!out.includes(ref)) out.push(ref);
    if (out.length === MAX_REFS) break;
  }
  return out;
}

/** One node, as a model is told of it. */
export function account(ref: string, v: NodeView): string {
  const n = v.node;
  const state = n.state.length ? ` (${n.state.join("; ")})` : "";
  const tracks = v.tracks.length ? ` On track ${v.tracks.join(", ")}.` : "";
  const named = ref === n.id ? n.id : `${ref}, ${n.id}`;
  return cut(`vybelog:${named} is a ${n.node_type}${state}: ${n.label}.${tracks}`, REF_CHARS);
}

/**
 * The block added after the prompt's text: an account of each reference read,
 * and a line for each that could not be. Undefined when there is nothing to add.
 */
export async function referenceBlock(text: string, read: (ref: string) => Promise<NodeView | undefined>): Promise<string | undefined> {
  const refs = refsIn(text);
  if (refs.length === 0) return undefined;
  const lines = await Promise.all(
    refs.map(async (ref) => {
      const v = await read(ref).catch(() => undefined);
      return v ? account(ref, v) : `vybelog:${ref} could not be read from the graph.`;
    }),
  );
  return `\n\n<vybelog-references>\n${lines.join("\n")}\n</vybelog-references>`;
}
