// What the pane shows, read (docs/09 §6): each screen's data, read from the API
// into $.state by press handlers, the focus ring and stream events. The pane's
// render hook only reads it. Every list is bounded as docs/08 §7.7 says.

import type { EngineInterface } from "claude-code";
import { atom, read, update } from "claude-code";

import { saveSettings, settingsOf } from "./config";
import { apiFor } from "./host";
import { reloadSettings } from "./live";
import type {
  AgentTrackDto,
  ClaimDto,
  EdgeDto,
  HistoryStepDto,
  InboxDto,
  MachineDto,
  NodeView,
  OwedDto,
  Page,
  PathDto,
  ResourcesDto,
  StoryDto,
  TrackDto,
  TrackSummaryDto,
  TraversalDto,
} from "./shared/api";
import { back, forward, go, LENSES, lineage, type Nav, sides } from "./shared/model/explorer";
import { find } from "./shared/model/finder";
import { age, cut, nextStep } from "./shared/model/text";
import { inboxRows, machineRows, owedRows, type Row, trackRows } from "./shared/model/views";
import { START_UI } from "./state";
import type { VybelogLine, VybelogUi } from "../types";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const ui = atom({ plugin: "vybelog", key: "ui" } as const, START_UI, { shape: "ui-3" });
const page = atom({ plugin: "vybelog", key: "page" } as const, null, { shape: "page-1" });
const detail = atom({ plugin: "vybelog", key: "detail" } as const, null, { shape: "detail-1" });
const node = atom({ plugin: "vybelog", key: "node" } as const, null, { shape: "node-1" });
const found = atom({ plugin: "vybelog", key: "found" } as const, null, { shape: "found-1" });
const draft = atom({ plugin: "vybelog", key: "draft" } as const, {}, { shape: "draft-1" });
const resources = atom({ plugin: "vybelog", key: "resources" } as const, null, { shape: "resources-1" });
const depth = atom({ plugin: "vybelog", key: "depth" } as const, null, { shape: "depth-1" });
const form = atom({ plugin: "vybelog", key: "form" } as const, null, { shape: "form-1" });

export const PANE = "vybelog";

const enc = (id: string) => encodeURIComponent(id);

/** What every read needs: the client, the project, the settings. */
async function context($: EngineInterface) {
  const c = await read($, config);
  if (!c) return undefined;
  const s = await read($, session);
  const settings = settingsOf(c);
  return { api: apiFor($, settings.connection.server), project: s?.project ?? undefined, settings };
}

/**
 * Give the pane the keys again, and the ring to `key`. A drawing that drops the
 * focused element (a form in place of a list) hands the keys back to the prompt.
 */
export async function grab($: EngineInterface, key?: string): Promise<void> {
  await $.ui.open({ id: PANE, title: "vybelog", focus: true });
  if (key) await $.ui.focus({ requestId: PANE, key }).catch(() => undefined);
}

/** Whether the pane is open: nothing is read for a pane nobody sees. */
export async function paneOpen($: EngineInterface): Promise<boolean> {
  return (await $.ui.panes()).some((p) => p.id === PANE);
}

// ---- views ---------------------------------------------------------------------

export async function showView($: EngineInterface, view: VybelogUi["view"]): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), screen: "views", view, focused: null }));
  await update($, detail, () => null);
  await loadView($);
}

/** Read the view's page again: its first, or from `cursor`. */
export async function loadView($: EngineInterface, cursor?: string): Promise<void> {
  const u = await read($, ui);
  const k = await context($);
  if (!k) return;
  const now = await $.clock.now();
  const limit = k.settings.interface.rows;
  const at = { project: k.project, limit, cursor };
  let rows: Row[] = [];
  let more = false;
  let next: string | null = null;
  let error: string | null = null;
  switch (u.view) {
    case "inbox": {
      const r = await k.api.read<InboxDto>("/inbox", at);
      if (r.ok) rows = inboxRows(r.value, now);
      else error = r.error;
      // opencode's sidebar, as the Inbox's first block (docs/09 §6).
      if (r.ok && k.settings.ambient.sidebar) rows = [...(await sessionRows($, now)), ...rows];
      break;
    }
    case "tracks": {
      const r = await k.api.read<Page<TrackSummaryDto>>("/tracks", at);
      if (r.ok) [rows, more, next] = [trackRows(r.value, now), r.value.more_available || !!r.value.next, r.value.next ?? null];
      else error = r.error;
      break;
    }
    case "owed": {
      const r = await k.api.read<Page<OwedDto>>("/owed", at);
      if (r.ok) [rows, more, next] = [owedRows(r.value), r.value.more_available || !!r.value.next, r.value.next ?? null];
      else error = r.error;
      break;
    }
    case "machine": {
      const r = await k.api.read<MachineDto>("/machine", {});
      if (r.ok) rows = machineRows(r.value, now);
      else error = r.error;
      break;
    }
  }
  await update($, page, () => ({ view: u.view, rows, more, cursor: next, error }));
  // A row that left the list (answered, released) takes its detail with it.
  const d = await read($, detail);
  if (d && !rows.some((r) => r.key === d.key)) await update($, detail, () => null);
}

/** This session: its agent and track, the track's next step, and the nodes it wrote. */
async function sessionRows($: EngineInterface, now: number): Promise<Row[]> {
  const k = await context($);
  const s = await read($, session);
  if (!k || !s) return [];
  const t = await k.api.read<AgentTrackDto>(`/agents/${enc(s.agent)}/track`, { project: k.project });
  const track = t.ok ? t.value.track : null;
  const out: Row[] = [
    { key: "h:me", kind: "", text: `This session: ${s.agent}${track ? ` · track ${track} (${t.ok ? t.value.source : ""})` : " · no track"}`, heading: true },
  ];
  if (track) {
    const tr = await k.api.read<TrackDto>(`/tracks/${track.split("/").map(enc).join("/")}`, { project: k.project });
    const h = tr.ok ? tr.value.handoffs.at(-1) : undefined;
    if (h) out.push({ key: "me:next", kind: "next", age: age(h.written, now), text: nextStep(h.text) });
  }
  const c = await k.api.read<Page<ClaimDto>>(`/claims/agent/${enc(s.agent)}`, { project: k.project, limit: 10 });
  for (const x of c.ok ? c.value.items : []) {
    out.push({ key: `me:${x.id}`, id: x.id, kind: x.kind, nodeType: "Claim", age: x.written ? age(x.written, now) : undefined, text: x.text });
  }
  return out;
}

const TONE: Record<string, VybelogLine["color"]> = { warning: "warning", error: "error", muted: "muted", success: "success", accent: "accent" };

/** What a row says of itself, before anything is read for it. */
export function rowLines(row: Row): VybelogLine[] {
  const head = [row.kind, row.id, row.age && `${row.age} ago`, row.author && `by ${row.author}`].filter(Boolean).join(" · ");
  const out: VybelogLine[] = [{ text: head, bold: true }, { text: row.text }];
  if (row.mark) out.push({ text: row.mark.text, color: TONE[row.mark.tone] ?? "muted" });
  for (const l of row.lines ?? []) out.push({ text: l, dim: true });
  return out;
}

/** The ring moved to an element that is not a row: an edge in the explorer, a setting. */
export async function setFocused($: EngineInterface, key: string | null): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), focused: key }));
}

/** The ring moved to `key`: the detail says what that row is, and reads more for a track or an owed item. */
export async function focusRow($: EngineInterface, key: string): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), focused: key }));
  const p = await read($, page);
  const row = p?.rows.find((r) => r.key === key) as Row | undefined;
  if (!row) return;
  const lines = rowLines(row);
  await update($, detail, () => ({ key, lines }));
  const k = await context($);
  if (!k) return;
  const now = await $.clock.now();
  const more: VybelogLine[] = [];
  if (p?.view === "tracks" && row.ref?.track) {
    const r = await k.api.read<TrackDto>(`/tracks/${row.ref.track.split("/").map(enc).join("/")}`, { project: k.project });
    if (!r.ok) more.push({ text: r.error, color: "warning" });
    else {
      for (const s of r.value.sections) more.push({ text: s.name ? `## ${s.name}` : "brief", color: "accent" }, { text: cut(s.body, 600) });
      if (r.value.directives.length) more.push({ text: "directives in force", color: "accent" });
      for (const d of r.value.directives) more.push({ text: `${d.id} ${d.text}` });
      more.push({ text: `handoffs (${r.value.handoffs.length})`, color: "accent" });
      for (const h of r.value.handoffs.slice(0, 5)) more.push({ text: `${age(h.written, now)} ${h.writer}: ${cut(h.text, 200)}`, dim: true });
    }
  }
  if (p?.view === "owed" && row.ref?.item) {
    const r = await k.api.read<OwedDto>(`/owed/${row.ref.item.replace(/^OW-/, "")}`, { project: k.project });
    if (!r.ok) more.push({ text: r.error, color: "warning" });
    else {
      for (const d of r.value.state_detail) more.push({ text: d, dim: true });
      if (r.value.areas.length) more.push({ text: `areas: ${r.value.areas.join(", ")}`, dim: true });
      if (r.value.trigger) more.push({ text: `trigger: ${r.value.trigger}`, dim: true });
      if (r.value.tracks.length) more.push({ text: `tracks: ${r.value.tracks.join(", ")}`, dim: true });
    }
  }
  if (more.length) await update($, detail, (d) => (d?.key === key ? { key, lines: [...lines, ...more] } : d));
}

// ---- the explorer ---------------------------------------------------------------

const navOf = (u: VybelogUi): Nav => ({ back: u.back, current: u.current ?? undefined, forward: u.forward });

/** Show `id` in the explorer; `how` says whether it is a step forward or back through the way here. */
export async function openNode($: EngineInterface, id: string | undefined, how: "go" | "back" | "forward" = "go"): Promise<boolean> {
  const u = await read($, ui);
  const nav = navOf(u);
  const moved = how === "go" && id ? go(nav, id) : how === "back" ? back(nav) : how === "forward" ? forward(nav) : undefined;
  if (!moved?.current) return false;
  await update($, ui, (x): VybelogUi => ({
    ...(x ?? START_UI),
    screen: "explore",
    back: moved.back,
    current: moved.current ?? null,
    forward: moved.forward,
    focused: null,
  }));
  await loadNode($);
  return true;
}

/** Read the explorer's node again, and its lineage in that mode. */
export async function loadNode($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  const k = await context($);
  if (!k || !u.current) return;
  const id = u.current;
  const r = await k.api.read<NodeView>(`/nodes/${enc(id)}`, { project: k.project });
  let entries: Record<string, unknown>[] | null = null;
  if (r.ok && u.mode === "lineage") {
    const h = await k.api.read<Page<HistoryStepDto>>(`/nodes/${enc(id)}/history`, { project: k.project, limit: 16 });
    entries = h.ok ? (lineage(r.value.node, h.value.items) as unknown as Record<string, unknown>[]) : [];
  }
  await update($, node, () => ({
    id,
    view: r.ok ? (r.value as unknown as Record<string, unknown>) : null,
    lineage: entries,
    error: r.ok ? null : r.error,
  }));
  if (r.ok && DEPTH.includes(u.mode)) await loadDepth($, r.value);
}

/** The modes that read more than the node: the Map, Impact, a path, a story (docs/08 §7.2). */
const DEPTH: VybelogUi["mode"][] = ["map", "impact", "path", "story"];

/** Read what the explorer's mode shows of its node. */
async function loadDepth($: EngineInterface, view: NodeView): Promise<void> {
  const u = await read($, ui);
  const k = await context($);
  if (!k || !u.current) return;
  const id = u.current;
  let r: { ok: true; value: unknown } | { ok: false; error: string };
  switch (u.mode) {
    case "map":
      r = await k.api.read<TraversalDto>(`/nodes/${enc(id)}/hops`, { project: k.project, depth: k.settings.interface.explorer_depth });
      break;
    case "impact":
      r = await k.api.read<TraversalDto>(`/nodes/${enc(id)}/impact`, { project: k.project });
      break;
    case "path":
      r = u.mark ? await k.api.read<PathDto>("/path", { project: k.project, from: u.mark, to: id }) : { ok: false, error: "Mark a node first, with k." };
      break;
    default: {
      const track = u.track && view.tracks.includes(u.track) ? u.track : view.tracks[0];
      r = track
        ? await k.api.read<StoryDto>(`/story/${track.split("/").map(enc).join("/")}`, { project: k.project })
        : { ok: false, error: "It was written on no track." };
    }
  }
  await update($, depth, () => ({
    mode: u.mode,
    id,
    data: r.ok ? (r.value as Record<string, unknown>) : null,
    error: r.ok ? null : r.error,
  }));
}

/** Show `mode`; in it again, back to Focus (docs/08 §7.2: a mode's key leaves it, as Esc did in opencode). */
export async function setMode($: EngineInterface, mode: VybelogUi["mode"]): Promise<void> {
  const u = await read($, ui);
  const next = u.mode === mode && mode !== "focus" ? "focus" : mode;
  if (next === "path" && !u.mark) return void $.ui.toast("vybelog: mark a node first, with k");
  await update($, ui, (x): VybelogUi => ({ ...(x ?? START_UI), mode: next, focused: null }));
  await update($, depth, () => null);
  await loadNode($);
}

/** `n`: the next lens. */
export async function cycleLens($: EngineInterface): Promise<void> {
  await update($, ui, (u): VybelogUi => {
    const x = u ?? START_UI;
    return { ...x, lens: LENSES[(LENSES.indexOf(x.lens) + 1) % LENSES.length]! };
  });
}

/** `k`: the node paths are drawn from. */
export async function markNode($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  if (!u.current) return;
  await update($, ui, (x): VybelogUi => ({ ...(x ?? START_UI), mark: u.current }));
  $.ui.toast(`vybelog: marked ${u.current}; p draws the path from it`);
}

/** `t`: the story of the node's track; again, of its next track, then back to Focus. */
export async function storyMode($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  const n = await read($, node);
  const tracks = ((n?.view as unknown as NodeView | undefined)?.tracks ?? []) as string[];
  if (!tracks.length) return void $.ui.toast("vybelog: it was written on no track");
  if (u.mode === "story") {
    const i = tracks.indexOf(u.track ?? "");
    if (i < 0 || i === tracks.length - 1) return setMode($, "focus");
    await update($, ui, (x): VybelogUi => ({ ...(x ?? START_UI), track: tracks[i + 1]! }));
    return loadNode($);
  }
  await update($, ui, (x): VybelogUi => ({ ...(x ?? START_UI), track: tracks[0]! }));
  await setMode($, "story");
}

/** `e` on an edge: its reason and its voidings, by whom and when (docs/08 §7.2). */
export async function inspectEdge($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  const n = await read($, node);
  const view = n?.view as unknown as NodeView | undefined;
  const m = u.focused?.match(/^nb:(in|out):(\d+)$/);
  if (!view || !m) return void $.ui.toast("vybelog: move to an edge first (Tab)");
  const c = await read($, config);
  const showVoided = c ? settingsOf(c).advanced.voided_edges : false;
  const e = sides(view, showVoided, u.lens)[m[1] as "in" | "out"].rows[Number(m[2])];
  const k = await context($);
  if (!e || !k) return;
  const [src, dst] = e.direction === "out" ? [view.node.id, e.other.id] : [e.other.id, view.node.id];
  const r = await k.api.read<EdgeDto[]>("/edges", { project: k.project, src, dst, etype: e.etype });
  const lines: VybelogLine[] = [];
  if (!r.ok) lines.push({ text: r.error, color: "warning" });
  else if (!r.value.length) lines.push({ text: "No such edge is recorded.", dim: true });
  for (const x of r.ok ? r.value : []) {
    lines.push({ text: `${x.src} ${x.etype} ${x.dst}`, bold: true }, { text: x.reason ? `reason: ${x.reason}` : "no reason recorded" });
    for (const v of x.voidings) lines.push({ text: `voided ${v.at}${v.by ? ` by ${v.by}` : ""}: ${v.reason}`, color: "warning" });
  }
  lines.push({ text: "An edge records no writer or time of its own: the node it was written with does.", dim: true });
  await update($, form, () => ({ action: "inspect", title: `The edge ${src} ${e.etype} ${dst}`, ref: {}, fields: [], note: lines, confirm: null, review: null }));
  await grab($, "cancel");
}

// ---- the finder -----------------------------------------------------------------

export async function showFind($: EngineInterface): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), screen: "find", focused: null }));
}

export async function search($: EngineInterface, query: string): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), query }));
  const k = await context($);
  if (!k) return;
  const f = await find(k.api, query, k.project, 20);
  // A later search may have finished first: keep the answer to the words now standing.
  const now = (await read($, ui)).query;
  if (now !== query) return;
  await update($, found, () => ({ query, hits: f.hits, more: f.more, error: f.error ?? null }));
}

// ---- settings -------------------------------------------------------------------

export async function showSettings($: EngineInterface, part: VybelogUi["part"] = "general"): Promise<void> {
  await update($, ui, (u): VybelogUi => ({ ...(u ?? START_UI), screen: "settings", part, focused: null }));
  if (part === "resources") await loadResources($);
}

export async function loadResources($: EngineInterface): Promise<void> {
  const k = await context($);
  if (!k) return;
  const r = await k.api.read<ResourcesDto>("/resources", {});
  await update($, resources, () => ({ table: r.ok ? (r.value as unknown as Record<string, unknown>) : null, error: r.ok ? null : r.error }));
}

/** A change on the settings screen, held until it is written. */
export async function stage($: EngineInterface, key: string, value: unknown): Promise<void> {
  await update($, draft, (d) => ({ ...(d ?? {}), [key]: value }));
}

/** Write what the screen changed, and load the settings again. */
export async function saveDraft($: EngineInterface): Promise<void> {
  const d = await read($, draft);
  if (!Object.keys(d).length) {
    $.ui.toast("vybelog: nothing to write");
    return;
  }
  try {
    const path = await saveSettings($, d);
    await update($, draft, () => ({}));
    await reloadSettings($);
    $.ui.toast(`vybelog: settings written to ${path}`);
  } catch (err) {
    $.ui.toast(`vybelog: ${String((err as Error)?.message ?? err)}`);
  }
}

export async function dropDraft($: EngineInterface): Promise<void> {
  await update($, draft, () => ({}));
}

// ---- events ---------------------------------------------------------------------

/** After a stream event: read again what the open pane shows. */
export async function refreshScreen($: EngineInterface): Promise<void> {
  if (!(await paneOpen($))) return;
  const u = await read($, ui);
  if (u.screen === "views") await loadView($);
  else if (u.screen === "explore") await loadNode($);
}
