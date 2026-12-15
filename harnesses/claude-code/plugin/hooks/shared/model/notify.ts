// What raises a notice (docs/08 §7.1), apart from showing it: each event the
// person chose in settings, and no other, once each. Graph events come from the
// stream; machine events from reading the machine, where a condition that
// clears and comes back is told again.

import type { CpuDto, EventDto, MachineDto } from "../api";

export type NoticeKind =
  | "question"
  | "directive"
  | "contradiction"
  | "my-answer"
  | "hold-overdue"
  | "hold-idle"
  | "queue-wait"
  | "heat-gate"
  | "orphaned";

export interface Notice {
  kind: NoticeKind;
  /** The same condition has the same key. */
  key: string;
  title: string;
  message: string;
  /** The node it is about, to open. */
  id?: string;
}

/** The person, and the questions they asked, as far as this interface has seen. */
export interface Me {
  person: string;
  asked: Set<string>;
}

/** What one node written to the graph raises. */
export function nodeNotices(e: EventDto, me: Me): Notice[] {
  const out: Notice[] = [];
  const mine = e.writer === me.person;
  if (e.kind === "question") {
    if (mine) me.asked.add(e.id);
    else out.push({ kind: "question", key: `q:${e.id}`, title: "Open question", message: e.text, id: e.id });
  }
  if (e.mark === "directive")
    out.push({ kind: "directive", key: `d:${e.id}`, title: `Directive${e.track ? ` to ${e.track}` : ""}`, message: e.text, id: e.id });
  if (e.edges.some((x) => x.etype === "contradicts"))
    out.push({ kind: "contradiction", key: `c:${e.id}`, title: "Contradiction", message: e.text, id: e.id });
  for (const x of e.edges)
    if (x.etype === "answers" && me.asked.has(x.to) && !mine)
      out.push({ kind: "my-answer", key: `a:${e.id}`, title: "Your question was answered", message: e.text, id: e.id });
  return out;
}

/** What the machine's state raises now. */
export function machineNotices(m: MachineDto, cpu: CpuDto | null | undefined, now: number, queueWaitMin: number): Notice[] {
  const out: Notice[] = [];
  for (const h of m.holds) {
    const what = `${h.name} by ${h.agent}: ${h.purpose}`;
    for (const f of h.flags) {
      if (f.startsWith("OVERDUE")) out.push({ kind: "hold-overdue", key: `overdue:${h.holder}`, title: "Hold overdue", message: `${what}. ${f}` });
      if (f.startsWith("IDLE")) out.push({ kind: "hold-idle", key: `idle:${h.holder}`, title: "Hold idle", message: `${what}. ${f}` });
    }
    if (h.status === "orphaned")
      out.push({ kind: "orphaned", key: `orphaned:${h.holder}`, title: "Hold orphaned", message: `${what}: its harness ended` });
    const waited = (now - Date.parse(h.since)) / 60_000;
    if (h.state === "waiting" && h.status !== "dead" && waited >= queueWaitMin)
      out.push({
        kind: "queue-wait",
        key: `wait:${h.holder}`,
        title: "Waiting for a lock",
        message: `${what}, ${Math.floor(waited)} min${h.note ? `: ${h.note}` : ""}`,
      });
  }
  if (cpu && cpu.max_temp_c > 0 && cpu.temp_c != null && cpu.temp_c >= cpu.max_temp_c)
    out.push({
      kind: "heat-gate",
      key: "heat",
      title: "Heat gate closed",
      message: `The package is at ${Math.round(cpu.temp_c)} °C; no new cpu grant at ${cpu.max_temp_c} °C or more`,
    });
  return out;
}

/**
 * Notices told once each, of the kinds `chosen` names. A graph event is told
 * once ever; a machine condition is told when it appears, and again when it
 * comes back after clearing.
 */
export class Notifier {
  private told = new Set<string>();
  private standing = new Set<string>();

  constructor(
    private readonly chosen: () => readonly string[],
    private readonly tell: (n: Notice) => void,
  ) {}

  events(notices: Notice[]) {
    for (const n of notices) this.once(n);
  }

  /** The machine's conditions now: the new ones are told; the cleared forgotten. */
  machine(notices: Notice[]) {
    const now = new Set(notices.map((n) => n.key));
    for (const key of this.standing) if (!now.has(key)) this.told.delete(key);
    this.standing = now;
    for (const n of notices) this.once(n);
  }

  private once(n: Notice) {
    if (!this.chosen().includes(n.kind) || this.told.has(n.key)) return;
    this.told.add(n.key);
    this.tell(n);
  }
}
