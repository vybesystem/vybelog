/** @jsxImportSource @opentui/solid */
// The views (docs/08 §7.3): Inbox, Tracks, Owed and Machine, each a list and a
// detail pane, the detail below the list on a narrow terminal. Rows are one line;
// `a` is the selected row's main action, `x` all of them; Enter opens its node.
// A list pages on as the selection reaches its end, and reads again after each
// burst of events.

import { TextAttributes } from "@opentui/core";
import type { InboxDto, MachineDto, OwedDto, Page, TrackSummaryDto } from "@vybelog/harness/api";
import type { Read } from "@vybelog/harness/api-client";
import { cut } from "@vybelog/harness/model/text";
import {
  inboxRows,
  machineRows,
  owedRows,
  type Row,
  selectable,
  TITLES,
  trackRows,
  type ViewName,
} from "@vybelog/harness/model/views";
import { type Accessor, createEffect, createSignal, For, on, Show } from "solid-js";

import { mainAction, rowActions } from "../actions";
import { type Palette, useEnv } from "../env";
import { type Action, useKeys } from "../keys";
import { Detail } from "./detail";

/** Below this many columns the detail goes under the list. */
export const NARROW = 100;

interface Loaded {
  rows: Row[];
  next?: string;
  error?: string;
}

async function load(
  read: <T>(path: string, params: Record<string, string | number | undefined>) => Promise<Read<T>>,
  view: ViewName,
  limit: number,
  now: number,
  cursor?: string,
): Promise<Loaded> {
  const fail = (r: Read<unknown>): Loaded => ({ rows: [], error: r.ok ? undefined : r.error });
  switch (view) {
    case "inbox": {
      const r = await read<InboxDto>("/inbox", { limit });
      return r.ok ? { rows: inboxRows(r.value, now) } : fail(r);
    }
    case "tracks": {
      const r = await read<Page<TrackSummaryDto>>("/tracks", { limit, cursor });
      return r.ok ? { rows: trackRows(r.value, now), next: r.value.next ?? undefined } : fail(r);
    }
    case "owed": {
      const r = await read<Page<OwedDto>>("/owed", { limit, cursor });
      return r.ok ? { rows: owedRows(r.value), next: r.value.next ?? undefined } : fail(r);
    }
    case "machine": {
      const r = await read<MachineDto>("/machine", {});
      return r.ok ? { rows: machineRows(r.value, now) } : fail(r);
    }
  }
}

const TONE = (pal: Palette, tone: NonNullable<Row["mark"]>["tone"]) =>
  ({ warning: pal.warning, error: pal.error, muted: pal.muted, success: pal.success, accent: pal.accent })[tone];

export function ViewsScreen(props: {
  view: Accessor<ViewName>;
  setView(v: ViewName): void;
  width: number;
  height: number;
  takesKeys?: Accessor<boolean>;
  onLeave(): void;
}) {
  const env = useEnv();
  const pal = env.palette;
  const views = () => env.settings().interface.views as ViewName[];
  const [list, setList] = createSignal<Loaded>({ rows: [] });
  const [loading, setLoading] = createSignal(true);
  const [at, setAt] = createSignal(0);
  // Rows read, in order; asked reads that arrive late are dropped.
  let asked = 0;
  const read = <T,>(path: string, params: Record<string, string | number | undefined>) =>
    env.api.read<T>(path, { project: env.project(), ...params });

  const reload = async (view: ViewName) => {
    const n = ++asked;
    const keep = list().rows[selectable(list().rows)[at()] ?? -1]?.key;
    const got = await load(read, view, env.settings().interface.rows, env.now());
    if (n !== asked) return;
    setList(got);
    setLoading(false);
    // The same row stays selected across a reread, where it is still there.
    const places = selectable(got.rows);
    const again = places.findIndex((i) => got.rows[i]!.key === keep);
    setAt(again >= 0 ? again : Math.min(at(), Math.max(0, places.length - 1)));
  };
  createEffect(
    on([props.view, () => env.live.version(), () => env.project()], ([view]) => {
      void reload(view);
    }),
  );
  createEffect(on(props.view, () => (setAt(0), setLoading(true), setList({ rows: [] }))));

  const more = async () => {
    const l = list();
    if (!l.next) return;
    const n = ++asked;
    const got = await load(read, props.view(), env.settings().interface.rows, env.now(), l.next);
    if (n !== asked) return;
    setList({ rows: [...l.rows, ...got.rows], next: got.next, error: got.error });
  };

  const places = () => selectable(list().rows);
  const selected = (): Row | undefined => list().rows[places()[at()] ?? -1];

  const run = async (act: Promise<void> | undefined) => {
    if (act) await act;
  };

  useKeys(
    env.keys,
    (a: Action) => {
      const row = selected();
      switch (a) {
        case "up":
          setAt((i) => Math.max(0, i - 1));
          return true;
        case "down":
          if (at() >= places().length - 1) void more();
          setAt((i) => Math.min(Math.max(0, places().length - 1), i + 1));
          return true;
        case "open":
          if (row?.id) env.open(row.id);
          return true;
        case "act": {
          const act = row && mainAction(env, props.view(), row);
          if (act) void run(act.run());
          return true;
        }
        case "more": {
          if (!row) return true;
          const acts = rowActions(env, props.view(), row);
          if (acts.length === 0) {
            env.toast("Nothing to do to this row", "info");
            return true;
          }
          void env.choose(cut(row.text, 60), acts.map((x, i) => ({ title: x.title, value: i }))).then((i) => {
            if (i !== undefined) void run(acts[i]!.run());
          });
          return true;
        }
        case "mode": {
          const i = views().indexOf(props.view());
          props.setView(views()[(i + 1) % views().length]!);
          return true;
        }
        case "view1":
        case "view2":
        case "view3":
        case "view4": {
          const v = views()[Number(a.slice(4)) - 1];
          if (v) props.setView(v);
          return true;
        }
        case "back":
          props.onLeave();
          return true;
        case "find":
          env.find();
          return true;
        case "settings":
          env.openSettings();
          return true;
        default:
          return false;
      }
    },
    () => props.takesKeys?.() ?? true,
  );

  const narrow = () => props.width < NARROW;
  const feedRows = () => (props.view() === "inbox" ? Math.min(6, Math.max(0, Math.floor(props.height / 5))) : 0);
  const body = () => Math.max(3, props.height - 3 - (feedRows() ? feedRows() + 1 : 0));
  const listWidth = () => (narrow() ? props.width - 2 : Math.floor((props.width - 3) * 0.58));
  const listHeight = () => (narrow() ? Math.max(3, body() - 8) : body());

  const shown = () => {
    const rows = list().rows;
    const h = listHeight();
    if (rows.length <= h) return rows;
    const sel = places()[at()] ?? 0;
    const start = Math.min(Math.max(0, sel - Math.floor(h / 2)), rows.length - h);
    return rows.slice(start, start + h);
  };

  const hints = () => {
    const row = selected();
    const act = row?.action ? `a ${row.action} · ` : "";
    return `↑↓ · ${row?.id ? "enter open · " : ""}${act}x actions · 1–${views().length} views · / find · esc`;
  };

  return (
    <box flexDirection="column" width={props.width} height={props.height}>
      <box flexDirection="row" height={1} paddingLeft={1} paddingRight={1}>
        <text fg={pal.muted} attributes={TextAttributes.BOLD}>
          vybelog{"  "}
        </text>
        <For each={views()}>
          {(v, i) => (
            <text fg={v === props.view() ? pal.accent : pal.faint} attributes={v === props.view() ? TextAttributes.BOLD : 0}>
              {`${i() + 1} ${TITLES[v]}${i() < views().length - 1 ? " · " : ""}`}
            </text>
          )}
        </For>
        <box flexGrow={1} />
        <text fg={pal.faint}>{env.project() ? `project ${env.project()}` : "every project"}</text>
      </box>
      <box flexDirection={narrow() ? "column" : "row"} height={body()} paddingLeft={1} paddingRight={1} gap={narrow() ? 0 : 1}>
        <box flexDirection="column" width={listWidth()} height={listHeight()}>
          <Show when={list().error}>
            <text fg={pal.error} wrapMode="word">
              {list().error}
            </text>
          </Show>
          <Show when={!list().error && !loading() && places().length === 0}>
            <text fg={pal.muted}>{props.view() === "inbox" ? "Nothing needs you." : "Nothing here."}</text>
          </Show>
          <For each={shown()}>{(r) => <RowLine row={r} selected={selected()?.key === r.key} width={listWidth()} />}</For>
          <Show when={list().next}>
            <text fg={pal.faint}>↓ more</text>
          </Show>
        </box>
        <Show when={selected()}>
          <box flexDirection="column" flexGrow={1} borderColor={pal.border} border={narrow() ? ["top"] : ["left"]} paddingLeft={1}>
            <Detail view={props.view()} row={selected()!} width={narrow() ? props.width - 3 : props.width - listWidth() - 5} />
          </box>
        </Show>
      </box>
      <Show when={feedRows() > 0}>
        <Feed rows={feedRows()} width={props.width - 2} />
      </Show>
      <text fg={pal.faint} paddingLeft={1} wrapMode="none">
        {cut(hints(), props.width - 2)}
      </text>
    </box>
  );
}

function RowLine(props: { row: Row; selected: boolean; width: number }) {
  const pal = useEnv().palette;
  const r = () => props.row;
  const fg = (c: Palette["text"]) => (props.selected ? pal.selectedFg : c);
  return (
    <Show
      when={!r().heading}
      fallback={
        <text fg={pal.muted} attributes={TextAttributes.BOLD} wrapMode="none">
          {cut(r().text, props.width)}
        </text>
      }
    >
      <box flexDirection="row" height={1} backgroundColor={props.selected ? pal.selectedBg : undefined}>
        <text fg={fg(r().nodeType ? pal.kind(r().nodeType!) : pal.muted)} wrapMode="none">
          {cut(r().kind, 14).padEnd(15)}
        </text>
        <text fg={fg(pal.faint)} wrapMode="none">
          {(r().age ?? "").padStart(3)}{" "}
        </text>
        <text fg={fg(pal.text)} wrapMode="none" flexGrow={1}>
          {cut(`${r().author ? `${r().author}: ` : ""}${r().text}`, props.width - 20 - (r().mark ? r().mark!.text.length + 1 : 0))}
        </text>
        <Show when={r().mark}>
          <text fg={props.selected ? pal.selectedFg : TONE(pal, r().mark!.tone)} wrapMode="none">
            {" "}
            {r().mark!.text}
          </text>
        </Show>
      </box>
    </Show>
  );
}

function Feed(props: { rows: number; width: number }) {
  const env = useEnv();
  const pal = env.palette;
  return (
    <box flexDirection="column" height={props.rows + 1} paddingLeft={1}>
      <text fg={pal.muted} attributes={TextAttributes.BOLD}>
        Live
      </text>
      <Show when={env.live.feed().length > 0} fallback={<text fg={pal.faint}>What is written from now on shows here.</text>}>
        <For each={env.live.feed().slice(0, props.rows)}>
          {(e) => (
            <box flexDirection="row" height={1}>
              <text fg={pal.faint}>{cut(e.kind, 10).padEnd(11)}</text>
              <text fg={pal.muted}>{e.id} </text>
              <text fg={pal.text} wrapMode="none">
                {cut(`${e.writer ? `${e.writer}: ` : ""}${e.text}`, props.width - e.id.length - 13)}
              </text>
            </box>
          )}
        </For>
      </Show>
    </box>
  );
}
