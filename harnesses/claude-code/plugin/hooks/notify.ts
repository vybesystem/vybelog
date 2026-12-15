// Notifications (docs/08 §7.1, docs/09 §6): the events `notify.events` chooses, and
// no others, each told once, as a toast, and by the person's own notification
// channel while `notify.desktop_when_unfocused` is on. Graph events come from the
// stream; machine conditions from reading the machine, where one that clears and
// comes back is told again. What was told is kept in $.state, so a reload does not
// tell it twice: the shared Notifier's rule, with its memory outside the module.

import type { EngineInterface } from "claude-code";
import { atom, read, update } from "claude-code";

import { settingsOf } from "./config";
import { apiFor } from "./host";
import type { CpuDto, EventDto, MachineDto, ResourcesDto } from "./shared/api";
import type { Frame } from "./shared/api-client";
import { machineNotices, type Notice, nodeNotices } from "./shared/model/notify";
import { EMPTY_MEMORY } from "./state";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const memory = atom({ plugin: "vybelog", key: "memory" } as const, EMPTY_MEMORY, { shape: "memory-1" });

const MACHINE_KINDS = ["hold-overdue", "hold-idle", "queue-wait", "heat-gate", "orphaned"];

async function tell($: EngineInterface, notices: Notice[], chosen: readonly string[], desktop: boolean): Promise<void> {
  const told = new Set((await read($, memory)).told);
  const fresh = notices.filter((n) => chosen.includes(n.kind) && !told.has(n.key));
  if (!fresh.length) return;
  await update($, memory, (m) => ({ ...(m ?? EMPTY_MEMORY), told: [...(m?.told ?? []), ...fresh.map((n) => n.key)].slice(-500) }));
  for (const n of fresh) {
    $.ui.toast(`vybelog: ${n.title}: ${n.message}${n.id ? ` (${n.id})` : ""}`);
    if (desktop) await $.ui.notify(n.message, { title: `vybelog: ${n.title}` }).catch(() => undefined);
  }
}

/** The graph events in a burst of the stream's frames. */
export async function nodeEvents($: EngineInterface, frames: Frame[]): Promise<void> {
  const c = await read($, config);
  const s = await read($, session);
  if (!c || !s) return;
  const settings = settingsOf(c);
  const mem = await read($, memory);
  const me = { person: s.person, asked: new Set(mem.asked) };
  const notices: Notice[] = [];
  for (const f of frames) {
    if (f.event !== "node") continue;
    try {
      notices.push(...nodeNotices(JSON.parse(f.data) as EventDto, me));
    } catch {
      // A frame that does not parse raises nothing.
    }
  }
  if (me.asked.size !== mem.asked.length) await update($, memory, (m) => ({ ...(m ?? EMPTY_MEMORY), asked: [...me.asked].slice(-200) }));
  await tell($, notices, settings.notify.events, settings.notify.desktop_when_unfocused);
}

/** The machine's conditions now: the new ones are told, the cleared ones forgotten so they can be told again. */
export async function machineEvents($: EngineInterface): Promise<void> {
  const c = await read($, config);
  if (!c) return;
  const settings = settingsOf(c);
  const chosen = settings.notify.events;
  if (!chosen.some((k) => MACHINE_KINDS.includes(k))) return;
  const api = apiFor($, settings.connection.server);
  const m = await api.read<MachineDto>("/machine", {}, 2000);
  if (!m.ok) return;
  let cpu: CpuDto | null | undefined;
  if (chosen.includes("heat-gate")) {
    const r = await api.read<ResourcesDto>("/resources", {}, 2000);
    cpu = r.ok ? r.value.cpu : undefined;
  }
  const notices = machineNotices(m.value, cpu, await $.clock.now(), settings.notify.queue_wait_min);
  const now = new Set(notices.map((n) => n.key));
  const mem = await read($, memory);
  const cleared = new Set(mem.standing.filter((k) => !now.has(k)));
  await update($, memory, (x) => ({ ...(x ?? EMPTY_MEMORY), told: (x?.told ?? []).filter((k) => !cleared.has(k)), standing: [...now] }));
  await tell($, notices, chosen, settings.notify.desktop_when_unfocused);
}
