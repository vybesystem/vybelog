// The views' rows (docs/08 §7.3), apart from drawing them: what each view lists,
// one line a row, and the one action its `a` key takes. A row that is a node
// opens in the explorer by its id.

import type { InboxDto, MachineDto, OwedDto, Page, TrackSummaryDto } from "../api";
import type { VIEWS } from "../settings";
import { age } from "./text";

export type ViewName = (typeof VIEWS)[number];

export const TITLES: Record<ViewName, string> = { inbox: "Inbox", tracks: "Tracks", owed: "Owed", machine: "Machine" };

/** What the `a` key does to a row. */
export type MainAction = "answer" | "directive" | "take" | "release";

export type Tone = "warning" | "error" | "muted" | "success" | "accent";

export interface Row {
  /** Unique within its list. */
  key: string;
  /** The node it opens in the explorer, when it is one. */
  id?: string;
  /** What the row is, as its first column shows it. */
  kind: string;
  /** The node type, for its colour. */
  nodeType?: string;
  age?: string;
  author?: string;
  text: string;
  mark?: { text: string; tone: Tone };
  action?: MainAction;
  /** More than the line says, for the detail pane. */
  lines?: string[];
  /** What its actions act on: `question`, `track`, `item`, `holder` and `name`. */
  ref?: Record<string, string>;
  /** A heading row, of a list in parts: it is not selected. */
  heading?: boolean;
}

const heading = (key: string, text: string): Row => ({ key: `h:${key}`, kind: "", text, heading: true });

/** What needs a person: open questions, contradictions, directives in force, pushes ready. */
export function inboxRows(inbox: InboxDto, now: number): Row[] {
  const out: Row[] = [];
  const q = inbox.questions;
  if (q.items.length) {
    out.push(heading("q", `Open questions (${q.items.length}${q.next || q.more_available ? "+" : ""})`));
    for (const x of q.items)
      out.push({
        key: x.id,
        id: x.id,
        kind: "question",
        nodeType: "Question",
        age: age(x.written, now),
        text: x.text,
        action: "answer",
        ref: { question: x.id },
      });
  }
  const c = inbox.contradictions;
  if (c.items.length) {
    out.push(heading("c", `Contradictions (${c.items.length}${c.next || c.more_available ? "+" : ""})`));
    for (const x of c.items)
      out.push({
        key: `${x.claim_a}~${x.claim_b}`,
        id: x.claim_a,
        kind: "contradiction",
        nodeType: "Claim",
        text: `${x.text_a} ✕ ${x.text_b}`,
        lines: [`${x.claim_a}: ${x.text_a}`, `${x.claim_b}: ${x.text_b}`, ...(x.reason ? [`why: ${x.reason}`] : [])],
        mark: x.cross_config ? { text: "across configs", tone: "muted" } : { text: "same config", tone: "error" },
      });
  }
  if (inbox.directives.length) {
    out.push(heading("d", `Directives in force (${inbox.directives.length})`));
    for (const x of inbox.directives)
      out.push({
        key: x.id,
        id: x.id,
        kind: "directive",
        nodeType: "Decision",
        text: x.text,
        mark: { text: x.track, tone: "accent" },
        ref: { track: x.track },
      });
  }
  const ready = inbox.pushes.filter((p) => p.state === "ready");
  if (ready.length) {
    out.push(heading("p", `Ready to push (${ready.length})`));
    for (const x of ready)
      out.push({
        key: x.id,
        id: x.id,
        kind: "push",
        nodeType: "Claim",
        author: x.writer,
        text: `${x.repo} ${x.branch} ${x.commit.slice(0, 7)}`,
        mark: { text: x.checks, tone: "success" },
      });
  }
  return out;
}

/** Open tracks: the age of the last handoff, open questions. */
export function trackRows(page: Page<TrackSummaryDto>, now: number): Row[] {
  return page.items.map((t) => ({
    key: t.name,
    kind: "track",
    age: age(t.last_handoff_at, now),
    text: `${t.name}${t.brief ? `  ${t.brief}` : ""}`,
    mark: t.open_questions ? { text: `?${t.open_questions}`, tone: "warning" } : undefined,
    action: "directive",
    ref: { track: t.name },
  }));
}

const OWED_TONE: Record<string, Tone> = { open: "warning", returned: "warning", waiting: "muted", "on-track": "accent", done: "success" };

/** Owed items, by their derived state. */
export function owedRows(page: Page<OwedDto>): Row[] {
  return page.items.map((o) => ({
    key: o.ow,
    id: o.id,
    kind: o.ow,
    nodeType: "Claim",
    author: o.left_by ?? undefined,
    text: o.text,
    mark: { text: o.state, tone: OWED_TONE[o.state] ?? "muted" },
    action: o.state === "open" || o.state === "returned" ? "take" : undefined,
    ref: { item: o.ow },
  }));
}

/** What holds the machine: holds and requests, flagged, and the processes left running. */
export function machineRows(m: MachineDto, now: number): Row[] {
  const out: Row[] = [];
  if (m.holds.length) out.push(heading("holds", `Locks and requests (${m.holds.length})`));
  for (const h of m.holds) {
    const flag = h.flags[0]?.split(" ")[0] ?? (h.status === "dead" ? "DEAD" : h.status === "orphaned" ? "ORPHANED" : undefined);
    out.push({
      key: h.holder,
      kind: h.state === "held" ? "held" : "waiting",
      age: age(h.since, now),
      author: h.agent,
      text: `${h.name}${h.weight > 1 ? ` ×${h.weight}` : ""}: ${h.purpose}`,
      mark: flag ? { text: flag, tone: flag === "DEAD" ? "muted" : "error" } : h.state === "waiting" ? { text: "waiting", tone: "warning" } : undefined,
      action: h.status === "dead" ? undefined : "release",
      lines: [
        ...h.flags,
        `${h.status}${h.track ? ` · track ${h.track}` : ""}${h.expect_min ? ` · expected ${h.expect_min}m` : ""}`,
        ...(h.note ? [h.note] : []),
        `holder ${h.holder}`,
      ],
      ref: { holder: h.holder, name: h.name },
    });
  }
  if (m.running.length) out.push(heading("running", `Left running (${m.running.length})`));
  for (const [i, line] of m.running.entries()) out.push({ key: `run:${i}`, kind: "process", text: line });
  return out;
}

/** The selectable rows' places in a list: every row but a heading. */
export function selectable(rows: Row[]): number[] {
  return rows.flatMap((r, i) => (r.heading ? [] : [i]));
}
