// Small text rules the interface shares: rows are one line, cut to fit.

/** `text` on one line, at most `width` columns, with `…` where it was cut. */
export function cut(text: string, width: number): string {
  const one = text.replace(/\s+/g, " ").trim();
  if (width <= 0) return "";
  return one.length <= width ? one : `${one.slice(0, Math.max(0, width - 1))}…`;
}

/** How long ago `iso` was, as a person says it: `40s`, `12m`, `3h`, `5d`. */
export function age(iso: string | null | undefined, now: number): string {
  if (!iso) return "";
  const t = Date.parse(iso.includes("T") || iso.endsWith("Z") ? iso : `${iso.replace(" ", "T")}Z`);
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  if (s < 86_400) return `${Math.round(s / 3600)}h`;
  return `${Math.round(s / 86_400)}d`;
}

/**
 * The first line of a handoff's `## next` section (docs/06 §2.4: a heading at the
 * start of a line, its name matched without regard to case), its bullet or number
 * dropped; undefined when there is no such section, or nothing under it.
 */
function nextSection(handoff: string): string | undefined {
  const lines = handoff.split("\n").map((l) => l.replace(/\r$/, ""));
  const at = lines.findIndex((l) => /^##[ \t]+next[ \t]*$/i.test(l));
  if (at < 0) return undefined;
  for (const line of lines.slice(at + 1)) {
    if (/^##[ \t]/.test(line)) return undefined;
    const text = line.trim().replace(/^(?:[-*+]|\d+[.)])\s+/, "");
    if (text) return text;
  }
  return undefined;
}

/** The step a handoff names next: its `## next` section, else a labelled line ("Next:"), else its first line. */
export function nextStep(handoff: string): string {
  const section = nextSection(handoff);
  if (section) return section;
  const m = handoff.match(/(?:very\s+)?next(?:\s+(?:action|step))?\s*(?:is|:|—|-)\s*(.+)/i);
  const line = (m?.[1] ?? handoff.split("\n").find((l) => l.trim()) ?? "").trim();
  return line;
}

/** Whether a node's state lines say it is no longer believed. */
export function stateOf(state: string[]): "superseded" | "retracted" | undefined {
  const s = state.join(" ");
  if (/\bretracted\b/.test(s)) return "retracted";
  if (/\bsuperseded\b/.test(s)) return "superseded";
  return undefined;
}
