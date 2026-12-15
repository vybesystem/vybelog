// The writes a person makes from the pane (docs/08 §4.3, docs/09 §6), as opencode's
// interface makes them: a row's main action on `a`, every action of a row or of
// the explorer's node on `x`. Each opens a form in the pane that asks for what it
// needs; `w` writes it, after a yes when `identity.confirm_writes` asks; the result,
// or the tool's refusal word for word, is told in a toast. The lock table's editor
// is a form too: checked, reviewed with its diff and effect, then written against
// the hash it was read at.

import type { EngineInterface } from "claude-code";
import { atom, read, update } from "claude-code";

import { settingsOf } from "./config";
import { apiFor } from "./host";
import { refreshBand } from "./live";
import { grab, loadResources, refreshScreen } from "./screens";
import type { BranchDto, BrokenDto, CheckDto, NodeView, ReleasedDto, ResourcesDto, TraversalDto, WriteDto, WrittenDto } from "./shared/api";
import type { Params } from "./shared/api-client";
import { changed, diffLines } from "./shared/model/diff";
import { type Lens, sides } from "./shared/model/explorer";
import { cut } from "./shared/model/text";
import type { Row } from "./shared/model/views";
import { START_UI } from "./state";
import type { VybelogField, VybelogForm, VybelogLine, VybelogMenu } from "../types";

const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const ui = atom({ plugin: "vybelog", key: "ui" } as const, START_UI, { shape: "ui-3" });
const page = atom({ plugin: "vybelog", key: "page" } as const, null, { shape: "page-1" });
const node = atom({ plugin: "vybelog", key: "node" } as const, null, { shape: "node-1" });
const resources = atom({ plugin: "vybelog", key: "resources" } as const, null, { shape: "resources-1" });
const form = atom({ plugin: "vybelog", key: "form" } as const, null, { shape: "form-1" });
const menu = atom({ plugin: "vybelog", key: "menu" } as const, null, { shape: "menu-1" });

/** The client header the interface's writes carry. */
export const CLIENT = "vybelog-claude-code";

/** The edge types a person may assert from the interface: `link`'s, less provenance. */
export const EDGES = [
  "supersedes",
  "retracts",
  "contradicts",
  "caveated-by",
  "measured-by",
  "derived-from",
  "yields",
  "answers",
  "supports",
  "tests",
  "takes",
  "waits-on",
] as const;
const NEEDS_REASON = new Set(["supersedes", "retracts", "contradicts"]);

type Item = VybelogMenu["items"][number];

async function context($: EngineInterface) {
  const c = await read($, config);
  const s = await read($, session);
  if (!c || !s) return undefined;
  const settings = settingsOf(c);
  return { api: apiFor($, settings.connection.server), project: s.project ?? undefined, settings, person: s.person };
}

const field = (key: string, label: string, help?: string, required = true, value = "", rows?: number): VybelogField => ({
  key,
  label,
  help,
  value,
  required,
  rows,
});

// ---- what is offered -------------------------------------------------------------

/** Every action of a view's row; the first is its main one, when it has one. */
export function rowItems(row: Row, lockBreak: boolean): Item[] {
  const r = row.ref ?? {};
  const out: Item[] = [];
  if (r.question) out.push({ key: "answer", title: "Answer the question", action: "answer", ref: { question: r.question, text: row.text } });
  if (r.track) out.push({ key: "directive", title: `Write a directive to ${r.track}`, action: "directive", ref: { track: r.track } });
  if (r.item) {
    out.push(
      { key: "take", title: `Take ${r.item} on a track`, action: "take", ref: { item: r.item } },
      { key: "done", title: `Mark ${r.item} done`, action: "done", ref: { item: r.item } },
      { key: "close", title: `Close ${r.item} without a build`, action: "close", ref: { item: r.item } },
    );
  }
  if (r.holder && r.name && row.action === "release") {
    const what = `${row.author ?? ""}: ${row.text}`;
    out.push({ key: "release", title: `Release ${r.name}`, action: "release", ref: { holder: r.holder, name: r.name, what } });
    // Cutting off another's holding is for when it is stuck; the setting offers it.
    if (lockBreak) out.push({ key: "break", title: `Break ${r.name}`, action: "break", ref: { name: r.name } });
  }
  return out;
}

/** The writes on the explorer's node, and on its focused edge (keyed as the pane draws the sides). */
export function nodeItems(view: NodeView, edgeKey: string | null, lens: Lens, showVoided: boolean): Item[] {
  const n = view.node;
  const out: Item[] = [];
  if (n.node_type === "Claim" || n.node_type === "Decision") {
    const config = view.groups.find((g) => g.etype === "under-config" && g.direction === "out")?.items[0]?.other.id ?? "";
    out.push(
      { key: "supersede", title: "Supersede it with a new belief", action: "supersede", ref: { id: n.id, type: n.node_type, config, label: n.label } },
      { key: "retract", title: "Retract it", action: "retract", ref: { id: n.id } },
    );
  }
  out.push({ key: "link", title: "Link it to another node", action: "link", ref: { id: n.id } });
  const m = edgeKey?.match(/^nb:(in|out):(\d+)$/);
  if (m) {
    const e = sides(view, showVoided, lens)[m[1] as "in" | "out"].rows[Number(m[2])];
    if (e && !e.voided) {
      const [from, to] = e.direction === "out" ? [n.id, e.other.id] : [e.other.id, n.id];
      out.push({ key: "void", title: `Void the edge ${from} ${e.etype} ${to}`, action: "void", ref: { from, to, etype: e.etype } });
    }
  }
  return out;
}

/** `x`: every action of the focused row, or of the explorer's node. */
export async function openMenu($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  const c = await read($, config);
  const lockBreak = c ? settingsOf(c).advanced.lock_break : false;
  if (u.screen === "views") {
    const p = await read($, page);
    const row = p?.rows.find((r) => r.key === u.focused?.replace(/^row:/, "")) as Row | undefined;
    if (!row) return void $.ui.toast("vybelog: move to a row first (Tab)");
    const items = rowItems(row, lockBreak);
    if (!items.length) return void $.ui.toast("vybelog: nothing to do on this row");
    await update($, menu, () => ({ title: cut(`${row.kind} ${row.id ?? row.text}`, 60), items }));
    await grab($, `menu:${items[0]!.key}`);
  } else if (u.screen === "explore") {
    const n = await read($, node);
    if (!n?.view) return;
    const view = n.view as unknown as NodeView;
    const showVoided = c ? settingsOf(c).advanced.voided_edges : false;
    const items = nodeItems(view, u.focused, u.lens, showVoided);
    await update($, menu, () => ({ title: view.node.id, items }));
    await grab($, `menu:${items[0]!.key}`);
  }
}

/** `a`: the focused row's main action, when it has one. */
export async function mainAction($: EngineInterface): Promise<void> {
  const u = await read($, ui);
  const p = await read($, page);
  const row = p?.rows.find((r) => r.key === u.focused?.replace(/^row:/, "")) as Row | undefined;
  if (!row?.action) return void $.ui.toast("vybelog: this row has no main action");
  const c = await read($, config);
  const first = rowItems(row, c ? settingsOf(c).advanced.lock_break : false)[0];
  if (first) await begin($, first);
}

export async function closeMenu($: EngineInterface): Promise<void> {
  await update($, menu, () => null);
  await grab($);
}

// ---- a form for each action ------------------------------------------------------

/** What rests on `id`, said before it is superseded or retracted (docs/08 §7.2). */
async function impactNote($: EngineInterface, id: string): Promise<VybelogLine[]> {
  const k = await context($);
  if (!k) return [];
  const r = await k.api.read<TraversalDto>(`/nodes/${encodeURIComponent(id)}/impact`, { project: k.project });
  const rest = r.ok ? r.value.nodes.filter((x) => x.depth > 0) : [];
  if (!rest.length) return [];
  const out: VybelogLine[] = [{ text: `${rest.length} node${rest.length === 1 ? " rests" : "s rest"} on ${id}:`, color: "warning", bold: true }];
  for (const x of rest.slice(0, 8)) out.push({ text: `${x.id} ${cut(x.label, 60)}`, dim: true });
  if (rest.length > 8) out.push({ text: `… and ${rest.length - 8} more`, dim: true });
  out.push({ text: "They stay as they are, resting on what is replaced.", color: "warning" });
  return out;
}

/** Open the form for `item`. */
export async function begin($: EngineInterface, item: Item): Promise<void> {
  await update($, menu, () => null);
  const r = item.ref;
  const k = await context($);
  let fields: VybelogField[] = [];
  let note: VybelogLine[] = [];
  switch (item.action) {
    case "answer":
      note = [{ text: r.text ?? "", dim: true }];
      fields = [field("text", "Answer"), field("rationale", "Why", "The reason the answer holds")];
      break;
    case "directive":
      fields = [field("text", "Directive", "Shown to the track's agents on their calls until their next handoff"), field("rationale", "Why")];
      break;
    case "take":
      fields = [field("track", "Track", "Its standing brief takes the item", true, k?.settings.scope.track ?? "")];
      break;
    case "done":
      fields = [field("note", "What was done"), field("claim", "A claim that records it", "Its id, or empty to write one", false)];
      break;
    case "close":
      fields = [field("reason", "Why it is closed", "Recorded as a decision that retracts it")];
      break;
    case "release":
      note = [{ text: r.what ?? "", dim: true }];
      break;
    case "break": {
      // A dry run first: it says whom the break would cut off.
      if (!k) return;
      const dry = await k.api.write<BrokenDto>("POST", "/locks/break", { name: r.name }, { person: k.person, client: CLIENT });
      if (!dry.ok) return void $.ui.toast(`vybelog: not broken: ${dry.error}`);
      if (!dry.value.refused) {
        $.ui.toast(`vybelog: ${dry.value.lines.join("; ")}`);
        return refreshAll($);
      }
      note = [{ text: "Breaking it cuts off:", color: "warning", bold: true }, ...dry.value.lines.map((l) => ({ text: l }))];
      break;
    }
    case "supersede":
      note = await impactNote($, r.id!);
      fields = [field("text", "The new belief", undefined, true, r.label ?? ""), field("reason", "Why it replaces this one")];
      break;
    case "retract":
      note = await impactNote($, r.id!);
      fields = [field("reason", "Why it is withdrawn", "Recorded as a decision that retracts it")];
      break;
    case "link":
      fields = [
        field("edge", "Edge", EDGES.join(", "), true, "supports"),
        field("to", "To", "A node id, or OW-<n>"),
        field("reason", "Why", "Required for supersedes, retracts and contradicts", false),
      ];
      break;
    case "void":
      fields = [field("reason", "Why it was asserted by mistake", "The edge stays in history, marked void")];
      break;
    case "merge": {
      if (!k) return;
      const b = await k.api.read<BranchDto[]>("/branches");
      if (!b.ok) return void $.ui.toast(`vybelog: ${b.error}`);
      if (!b.value.length) return void $.ui.toast("vybelog: no branch to merge");
      note = b.value.map((x) => ({ text: `${x.name}${x.ahead != null ? `, ${x.ahead} ahead` : ""}`, dim: true }));
      fields = [field("branch", "Branch", "One of those above", true, b.value[0]!.name)];
      break;
    }
  }
  await update($, form, () => ({ action: item.action, title: item.title, ref: r, fields, note, confirm: null, review: null }));
  await grab($, fields[0] ? `field:${fields[0].key}` : "write");
}

/** `e` in compute resources: the table's text to edit, or the built-in table's for a first file. */
export async function editTable($: EngineInterface): Promise<void> {
  const r = await read($, resources);
  const t = r?.table as unknown as ResourcesDto | undefined;
  if (!t) return void $.ui.toast("vybelog: the lock table is not read yet");
  await update($, form, () => ({
    action: "table",
    title: t.text != null ? `Edit ${t.path}` : `Write ${t.path}, from the built-in table`,
    ref: { hash: t.hash, before: t.text ?? "" },
    fields: [field("text", "The lock table", "TOML: each resource's capacity, unit and reserve", true, t.text ?? t.builtin_text, 14)],
    note: [],
    confirm: null,
    review: null,
  }));
  await grab($, "field:text");
}

export async function setField($: EngineInterface, key: string, value: string): Promise<void> {
  await update($, form, (f) => (f ? { ...f, fields: f.fields.map((x) => (x.key === key ? { ...x, value } : x)) } : f));
}

export async function cancel($: EngineInterface): Promise<void> {
  await update($, form, () => null);
  await grab($);
}

/** Back from the lock table's review to its text, as it was edited. */
export async function editAgain($: EngineInterface): Promise<void> {
  await update($, form, (f) => (f ? { ...f, review: null, note: [], fields: f.fields.filter((x) => x.key === "text") } : f));
  await grab($, "field:text");
}

/** "No" to the confirmation: back to the form, as it was filled. */
export async function unconfirm($: EngineInterface): Promise<void> {
  await update($, form, (f) => (f ? { ...f, confirm: null } : f));
  await grab($, "write");
}

const valueOf = (f: VybelogForm, key: string) => f.fields.find((x) => x.key === key)?.value.trim() ?? "";

/** What the write is, said in words before it is made. */
function summary(f: VybelogForm): string {
  const r = f.ref;
  switch (f.action) {
    case "answer":
      return `Answer to ${r.question}: ${valueOf(f, "text")}`;
    case "directive":
      return `Directive to ${r.track}: ${valueOf(f, "text")}`;
    case "take":
      return `${r.item} taken by ${valueOf(f, "track")}`;
    case "done":
      return `${r.item} done: ${valueOf(f, "note")}`;
    case "close":
      return `${r.item} closed: ${valueOf(f, "reason")}`;
    case "release":
      return `Release ${r.name}`;
    case "break":
      return `Break ${r.name}`;
    case "supersede":
      return `${r.id} superseded by: ${valueOf(f, "text")}`;
    case "retract":
      return `${r.id} retracted: ${valueOf(f, "reason")}`;
    case "link":
      return `${r.id} ${valueOf(f, "edge")} ${valueOf(f, "to")}`;
    case "void":
      return `${r.from} ${r.etype} ${r.to} voided`;
    case "merge":
      return `${valueOf(f, "branch")} merged into main`;
    default:
      return f.title;
  }
}

/** `w`: write the form, after a yes where one is asked; the lock table is checked first. */
export async function submit($: EngineInterface): Promise<void> {
  const f = await read($, form);
  if (!f) return;
  const missing = f.fields.find((x) => x.required && !x.value.trim());
  if (missing) return void $.ui.toast(`vybelog: ${missing.label} is needed`);
  if (f.action === "link" && NEEDS_REASON.has(valueOf(f, "edge")) && !valueOf(f, "reason")) return void $.ui.toast(`vybelog: ${valueOf(f, "edge")} needs a reason`);
  if (f.action === "link" && !(EDGES as readonly string[]).includes(valueOf(f, "edge"))) return void $.ui.toast(`vybelog: the edge is one of ${EDGES.join(", ")}`);
  if (f.action === "table") return writeTable($, f);
  const k = await context($);
  if (!k) return;
  if (k.settings.identity.confirm_writes && f.confirm === null) {
    await update($, form, (x) => (x ? { ...x, confirm: `${summary(f)}\n\nAs ${k.person}.` } : x));
    await grab($, "yes");
    return;
  }
  await perform($, f);
}

async function post<T = WrittenDto>($: EngineInterface, path: string, body: unknown, said: string, params: Params = {}): Promise<T | undefined> {
  const k = await context($);
  if (!k) return undefined;
  const r = await k.api.write<T>("POST", path, body, { person: k.person, client: CLIENT }, { project: k.project, ...params });
  if (!r.ok) {
    $.ui.toast(`vybelog: ${r.status === undefined ? r.error : `refused: ${r.error}`}`);
    return undefined;
  }
  const id = (r.value as { id?: string | null }).id;
  $.ui.toast(`vybelog: ${id ? `${said}: ${id}` : said}`);
  return r.value;
}

async function perform($: EngineInterface, f: VybelogForm): Promise<void> {
  const r = f.ref;
  const v = (key: string) => valueOf(f, key);
  const said = summary(f);
  let done: unknown;
  switch (f.action) {
    case "answer":
      done = await post($, "/answers", { question: r.question, text: v("text"), rationale: v("rationale") }, `Answer to ${r.question}`);
      break;
    case "directive":
      done = await post($, "/directives", { track: r.track, text: v("text"), rationale: v("rationale") }, `Directive to ${r.track}`);
      break;
    case "take":
      done = await post($, `/owed/${r.item}/take`, { track: v("track") }, said);
      break;
    case "done":
      done = await post($, `/owed/${r.item}/done`, { note: v("note"), claim: v("claim") || undefined }, `${r.item} done`);
      break;
    case "close":
      done = await post($, `/owed/${r.item}/close`, { reason: v("reason") }, `${r.item} closed`);
      break;
    case "release": {
      const k = await context($);
      if (!k) return;
      const x = await k.api.write<ReleasedDto>("POST", "/locks/release", { holder: r.holder }, { person: k.person, client: CLIENT });
      if (!x.ok) $.ui.toast(`vybelog: not released: ${x.error}`);
      else $.ui.toast(`vybelog: ${x.value.released.length ? `released ${x.value.released.join("; ")}` : "nothing matched: it had ended"}`);
      done = x.ok;
      break;
    }
    case "break": {
      const k = await context($);
      if (!k) return;
      const x = await k.api.write<BrokenDto>("POST", "/locks/break", { name: r.name, force: true }, { person: k.person, client: CLIENT });
      $.ui.toast(`vybelog: ${x.ok ? x.value.lines.join("; ") : `not broken: ${x.error}`}`);
      done = x.ok;
      break;
    }
    case "supersede": {
      const link = { edge: "supersedes", to: r.id, reason: v("reason") };
      const body =
        r.type === "Decision"
          ? { kind: "decision", text: v("text"), rationale: v("reason"), links: [link] }
          : { kind: "claim", text: v("text"), config_id: r.config || undefined, links: [link] };
      done = await post($, "/nodes", body, `${r.id} superseded`);
      break;
    }
    case "retract":
      done = await post(
        $,
        "/nodes",
        { kind: "decision", text: `${r.id} retracted`, rationale: v("reason"), links: [{ edge: "retracts", to: r.id, reason: v("reason") }] },
        `${r.id} retracted`,
      );
      break;
    case "link":
      done = await post($, "/links", { edge: v("edge"), from: r.id, to: v("to"), reason: v("reason") || undefined }, said);
      break;
    case "void":
      done = await post($, "/links", { edge: r.etype, from: r.from, to: r.to, void: true, reason: v("reason") }, said);
      break;
    case "merge":
      done = await post($, `/branches/${encodeURIComponent(v("branch"))}/merge`, {}, said);
      break;
  }
  if (done) await update($, form, () => null);
  else await update($, form, (x) => (x ? { ...x, confirm: null } : x));
  await refreshAll($);
  await grab($);
}

/** The lock table: checked and reviewed with its diff and effect, then written with a reason. */
async function writeTable($: EngineInterface, f: VybelogForm): Promise<void> {
  const k = await context($);
  if (!k) return;
  const who = { person: k.person, client: CLIENT };
  const text = valueOf(f, "text") + "\n";
  if (!f.review || f.review.text !== text) {
    const r = await k.api.write<CheckDto>("POST", "/resources/check", { text }, who);
    if (!r.ok) {
      await update($, form, (x): VybelogForm | null => (x ? { ...x, note: [{ text: r.error, color: "error" }], review: null } : x));
      return;
    }
    const diff = diffLines(f.ref.before ?? "", text);
    if (f.ref.before && !changed(diff)) {
      await update($, form, (x): VybelogForm | null => (x ? { ...x, note: [{ text: "Nothing is changed.", color: "warning" }], review: null } : x));
      return;
    }
    const lines: VybelogLine[] = [{ text: "The change", bold: true }];
    for (const d of diff) if (d.kind !== "same") lines.push({ text: `${d.kind === "add" ? "+" : "-"} ${d.text}`, color: d.kind === "add" ? "success" : "error" });
    lines.push({ text: "What it does now", bold: true });
    if (!r.value.effect.length) lines.push({ text: "Nothing held or queued is affected.", dim: true });
    for (const e of r.value.effect) {
      lines.push({
        text: `${e.name}: ${e.held} held against a capacity of ${e.capacity}${e.over > 0 ? `, ${e.over} over: no new grant until holders let go` : ""}`,
        color: e.over > 0 ? "error" : undefined,
      });
      if (e.could_grant.length) lines.push({ text: `granted at once: ${e.could_grant.join(", ")}`, color: "success" });
      if (e.never.length) lines.push({ text: `can never be granted, so their waits end: ${e.never.join(", ")}`, color: "warning" });
    }
    await update($, form, (x) =>
      x
        ? {
            ...x,
            note: [],
            review: { lines, text },
            fields: [...x.fields.filter((y) => y.key === "text"), field("reason", "Why the table is changed", "Recorded, with the old and new tables, as a decision")],
          }
        : x,
    );
    await grab($, "field:reason");
    return;
  }
  const reason = valueOf(f, "reason");
  const r = await k.api.write<WriteDto>("PUT", "/resources", { text, if_match: f.ref.hash, reason }, who);
  if (r.ok) {
    $.ui.toast(`vybelog: the lock table is written, and recorded as ${r.value.decision}`);
    await update($, form, () => null);
    await loadResources($);
    await refreshAll($);
    return grab($);
  }
  if (r.status === 409) $.ui.toast("vybelog: the table changed after it was read: open it again to edit what is there now");
  else if (r.status === 503) $.ui.toast(`vybelog: not written: saving needs the graph, which records each edit first. ${r.error}`);
  else $.ui.toast(`vybelog: not written: ${r.error}`);
}

async function refreshAll($: EngineInterface): Promise<void> {
  await refreshBand($);
  await refreshScreen($);
}
