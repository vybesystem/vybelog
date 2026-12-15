// The node finder's reads (docs/08 §7.2): what a person typed is an `OW-` number,
// an id or the start of one, or words; each is one read.

import type { BeliefDto, NodeDto, NodeView, Page } from "../api";
import type { Api } from "../api-client";

export type Query =
  | { kind: "none" }
  | { kind: "owed"; ow: string }
  | { kind: "prefix"; prefix: string }
  | { kind: "text"; q: string };

export function classify(raw: string): Query {
  const t = raw.trim();
  if (!t) return { kind: "none" };
  const ow = t.match(/^ow-?(\d+)$/i);
  if (ow) return { kind: "owed", ow: `OW-${ow[1]}` };
  if (/^[a-z]{3}-[0-9a-f]{0,16}$/.test(t)) return { kind: "prefix", prefix: t };
  if (t.length < 2) return { kind: "none" };
  return { kind: "text", q: t };
}

export interface Hit {
  id: string;
  nodeType: string;
  text: string;
}

export interface Found {
  hits: Hit[];
  /** There were more than were read. */
  more: boolean;
  /** Why there is no answer. */
  error?: string;
}

/** The finder's rows for `raw`, read in `project` (undefined: every project). */
export async function find(api: Api, raw: string, project: string | undefined, limit = 20): Promise<Found> {
  const q = classify(raw);
  switch (q.kind) {
    case "none":
      return { hits: [], more: false };
    case "owed": {
      const r = await api.read<NodeView>(`/nodes/${encodeURIComponent(q.ow)}`, { project });
      if (!r.ok) return r.status === undefined || r.status >= 500 ? { hits: [], more: false, error: r.error } : { hits: [], more: false };
      return { hits: [hit(r.value.node)], more: false };
    }
    case "prefix": {
      const r = await api.read<Page<NodeDto>>("/nodes", { prefix: q.prefix, project, limit });
      if (!r.ok) return { hits: [], more: false, error: r.error };
      return { hits: r.value.items.map(hit), more: r.value.more_available };
    }
    case "text": {
      const r = await api.read<Page<BeliefDto>>("/search", { q: q.q, project, limit });
      if (!r.ok) return { hits: [], more: false, error: r.error };
      return {
        hits: r.value.items.map((b) => ({ id: b.id, nodeType: b.node_type, text: b.text })),
        more: !!r.value.next || r.value.more_available,
      };
    }
  }
}

function hit(n: NodeDto): Hit {
  return { id: n.id, nodeType: n.node_type, text: n.label };
}
