// What keeps the mod current (docs/09 §4): at the session's start it loads the
// settings and learns who the session is; then it follows vybelog's event stream
// for the session's life through a curl child, cut into frames by the shared
// parser and resumed with Last-Event-ID, and reads again what an event changes.
// Without curl it reads the status every 5 s instead. A reload ends the child with
// the module, and session.start starts a new one.

import type { EngineInterface } from "claude-code";
import { atom, read, update } from "claude-code";

import { loadSettings, settingsOf } from "./config";
import { apiFor, projectOf } from "./host";
import type { StatusDto } from "./shared/api";
import { onEvents } from "./events";
import { machineEvents } from "./notify";
import { healthOf, parseFrames } from "./shared/api-client";
import { healthMark, items } from "./shared/model/status";
import { EMPTY_BAND, START_UI } from "./state";
import type { VybelogUi } from "../types";

const band = atom({ plugin: "vybelog", key: "band" } as const, EMPTY_BAND, { shape: "band-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const ui = atom({ plugin: "vybelog", key: "ui" } as const, START_UI, { shape: "ui-3" });

/** Work left running ends with the plugin's environment: a reload, or the session's end. */
export function ended(): void {}

/** Read the status again and redraw the band. */
export async function refreshBand($: EngineInterface): Promise<void> {
  const c = await read($, config);
  const s = await read($, session);
  if (!c || !s) return;
  const settings = settingsOf(c);
  const chosen = settings.ambient.status_items;
  const r = await apiFor($, settings.connection.server).read<StatusDto>("/status", { project: s.project ?? undefined, agent: s.agent }, 2000);
  const health = healthOf(r);
  await update($, band, (last) => ({
    health,
    mark: healthMark(health, chosen) ?? null,
    // A late answer is not an absent one: the last read's items and track stand
    // until a read answers in time.
    items: r.ok ? items(r.value, chosen) : health === "slow" ? last.items : [],
    track: r.ok ? (r.value.track ?? null) : health === "slow" ? last.track : null,
    problems: c.problems.length,
    quiet: chosen.length === 0 && c.problems.length === 0,
  }));
}

/** Load the settings again, as a save or a changed file asks. */
export async function reloadSettings($: EngineInterface): Promise<void> {
  const c = await loadSettings($);
  await update($, config, () => c);
  await refreshBand($);
}

async function follow($: EngineInterface, server: string, project: string | null): Promise<void> {
  const url = apiFor($, server).url("/events", { project: project ?? undefined, poll_ms: 1000 });
  let last: string | undefined;
  let wait = 1000;
  for (;;) {
    const argv = ["curl", "-sN", ...(last ? ["-H", `Last-Event-ID: ${last}`] : []), url];
    let rest = "";
    let started = false;
    try {
      for await (const piece of $.process.spawn({ argv })) {
        started = true;
        if (!("text" in piece) || piece.stream !== "stdout") continue;
        const parsed = parseFrames(rest + piece.text);
        rest = parsed.rest;
        if (!parsed.frames.length) continue;
        wait = 1000;
        for (const f of parsed.frames) if (f.id) last = f.id;
        await refreshBand($);
        await onEvents($, parsed.frames).catch(() => undefined);
      }
    } catch {
      // A child that cannot start: no curl. Read the status on a timer instead.
      if (!started) {
        $.clock.every(5000, () => void refreshBand($).catch(ended));
        return;
      }
    }
    await refreshBand($);
    await $.clock.sleep(wait);
    wait = Math.min(30_000, wait * 2);
  }
}

/** At the session's start: the settings, who the session is, and the stream. */
export async function startLive($: EngineInterface): Promise<void> {
  const c = await loadSettings($);
  await update($, config, () => c);
  const settings = settingsOf(c);
  const cwd = await $.session.cwd();
  const id = await $.session.id();
  const project = settings.scope.all_projects ? null : settings.scope.project || ((await projectOf($, settings.connection.vybelog_bin, cwd)) ?? null);
  // The identity hook's name for a main session.
  const person = settings.identity.name || (await $.env.get("USER")) || "person";
  await update($, session, () => ({ id, agent: `main@${id.slice(0, 8)}`, project, cwd, person }));
  // The pane starts where the settings say: the first view, and the explorer's lens.
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), view: settings.interface.default_view as VybelogUi["view"], lens: settings.interface.lens as VybelogUi["lens"] }));
  // The band is right from the first prompt; the read is bounded (2 s).
  await refreshBand($);
  void follow($, settings.connection.server, project).catch(ended);
  // Holds and grants change without a graph event between stream frames; machine
  // conditions (overdue, idle, a long wait, the heat gate) arise from time passing.
  $.clock.every(30_000, () => void refreshBand($).then(() => machineEvents($)).catch(ended));
}
