/** @jsxImportSource @opentui/solid */
// The graph explorer (docs/08 §7.2). Focus: a node with its edges in and out,
// grouped by type, the lens's groups first and open, the rest folded. Lineage:
// its supersession chain. Map: its neighbourhood drawn, time left to right.
// Path: from the marked node to it. Impact: what rests on it. Story: its track's
// nodes in order. The same view is the route `vybelog.explore` and the session
// panel; below 100 columns Focus stacks.

import { TextAttributes } from "@opentui/core";
import type { EdgeDto, HistoryStepDto, NeighbourDto, NodeView, Page, PathDto, StoryDto, TraversalDto } from "@vybelog/harness/api";
import type { Read } from "@vybelog/harness/api-client";
import { crumbs, type Entry, LENSES, type Line, lineage, lineageNodes, lines, pathEntries, sides, window } from "@vybelog/harness/model/explorer";
import { layout } from "@vybelog/harness/model/map";
import { cut, stateOf } from "@vybelog/harness/model/text";
import { type Accessor, createMemo, createResource, For, Match, Show, Switch } from "solid-js";

import { nodeActions } from "../actions";
import { type Color, type Env, useEnv } from "../env";
import { Finder } from "../finder/finder";
import { type Action, useKeys } from "../keys";
import { Chain, ImpactPane, MapPane, StoryPane } from "./modes";
import type { Explorer, Mode, SideName } from "./state";

/** The number keys, from any of the interface's screens: the views, in the settings' order. */
export function viewKey(env: Env, a: Action): boolean {
  const n = { view1: 0, view2: 1, view3: 2, view4: 3 }[a as string];
  if (n === undefined) return false;
  const v = env.settings().interface.views[n];
  if (v) env.views(v);
  return true;
}

/** Below this many columns the three columns stack. */
export const NARROW = 100;

const MODES: { mode: Mode; title: string }[] = [
  { mode: "focus", title: "Focus" },
  { mode: "lineage", title: "Lineage" },
  { mode: "map", title: "Map" },
  { mode: "path", title: "Path" },
  { mode: "impact", title: "Impact" },
  { mode: "story", title: "Story" },
];

const HINTS: Record<Mode, string> = {
  focus: "↑↓ select · ←→ side, again to follow · enter follow · e edge · tab lineage · M map · i impact · m mark · p path · t story · L lens · y copy · x actions · esc back",
  lineage: "↑↓ select · enter open in focus · tab focus · x actions · esc focus",
  map: "↑↓ select · enter open in focus · esc focus",
  path: "↑↓ select · enter open in focus · esc focus",
  impact: "↑↓ select · enter open in focus · esc focus",
  story: "n next · p previous · enter open in focus · esc focus",
};

export function ExplorerView(props: {
  ex: Explorer;
  width: number;
  height: number;
  /** Whether it takes the keys: always on the route, when focused in the panel. */
  takesKeys?: Accessor<boolean>;
  onLeave(): void;
}) {
  const env = useEnv();
  const pal = env.palette;
  const takes = () => props.takesKeys?.() ?? true;
  const id = () => props.ex.current();
  const mode = () => props.ex.mode();
  const key = <E extends object = object>(m: Mode, extra?: E) =>
    id() && mode() === m ? { id: id()!, v: env.live.version(), p: env.project(), ...(extra as E) } : undefined;
  const enc = encodeURIComponent;

  const [view] = createResource(
    () => (id() ? { id: id()!, v: env.live.version(), p: env.project() } : undefined),
    (k) => env.api.read<NodeView>(`/nodes/${enc(k.id)}`, { project: k.p }),
  );
  const [history] = createResource(
    () => key("lineage"),
    (k) => env.api.read<Page<HistoryStepDto>>(`/nodes/${enc(k.id)}/history`, { project: k.p, limit: 16 }),
  );
  const [hops] = createResource(
    () => key("map", { depth: env.settings().interface.explorer_depth }),
    (k) => env.api.read<TraversalDto>(`/nodes/${enc(k.id)}/hops`, { project: k.p, depth: k.depth }),
  );
  const [impact] = createResource(
    () => key("impact"),
    (k) => env.api.read<TraversalDto>(`/nodes/${enc(k.id)}/impact`, { project: k.p }),
  );
  const [path] = createResource(
    () => (props.ex.mark() ? key("path", { from: props.ex.mark()! }) : undefined),
    (k) => env.api.read<PathDto>("/path", { project: k.p, from: k.from, to: k.id }),
  );
  const [story] = createResource(
    () => (props.ex.track() ? key("story", { track: props.ex.track()! }) : undefined),
    (k) => env.api.read<StoryDto>(`/story/${k.track.split("/").map(enc).join("/")}`, { project: k.p }),
  );
  const shown = (): NodeView | undefined => {
    const r = view.latest;
    return r?.ok && r.value.node.id === id() ? r.value : undefined;
  };
  const ok = <T,>(r: Read<T> | undefined): T | undefined => (r?.ok ? r.value : undefined);
  const both = createMemo(() => {
    const v = shown();
    return v ? sides(v, env.settings().advanced.voided_edges, props.ex.lens()) : undefined;
  });
  const chain = createMemo((): Entry[] => {
    const v = shown();
    const h = ok(history.latest);
    return v && h ? lineage(v.node, h.items) : [];
  });
  const route = createMemo((): Entry[] => {
    const p = ok(path.latest);
    return p?.found ? pathEntries(p) : [];
  });
  const mapWidth = () => props.width - 2;
  const mapHeight = () => Math.max(6, props.height - 8);
  const drawn = createMemo(() => {
    const t = ok(hops.latest);
    if (!t || !id()) return undefined;
    const first = layout(t, id()!, mapWidth(), mapHeight());
    const sel = first.placed[props.ex.sel().list]?.id;
    return { t, map: sel ? layout(t, id()!, mapWidth(), mapHeight(), sel) : first };
  });

  /** The ids the selection of a list mode steps through. */
  const listIds = (): string[] => {
    switch (mode()) {
      case "lineage":
        return lineageNodes(chain());
      case "path":
        return lineageNodes(route());
      case "map":
        return drawn()?.map.placed.map((p) => p.id) ?? [];
      case "impact":
        return (ok(impact.latest)?.nodes ?? []).filter((n) => n.depth > 0).map((n) => n.id);
      case "story":
        return (ok(story.latest)?.items ?? []).map((x) => x.id);
      default:
        return [];
    }
  };

  const rowsOf = (s: SideName) => both()?.[s].rows ?? [];
  const selected = (s: SideName): NeighbourDto | undefined => rowsOf(s)[props.ex.sel()[s]];
  const follow = (s: SideName) => {
    const row = selected(s);
    if (row) props.ex.go(row.other.id);
  };
  const move = (by: number) => {
    const sel = props.ex.sel();
    if (mode() === "focus") {
      const s = props.ex.side();
      props.ex.setSel({ ...sel, [s]: clamp(sel[s] + by, rowsOf(s).length) });
    } else props.ex.setSel({ ...sel, list: clamp(sel.list + by, listIds().length) });
  };

  const inspect = async () => {
    const v = shown();
    const row = selected(props.ex.side());
    if (!v || !row) return env.toast("Select an edge to inspect", "info");
    const [src, dst] = row.direction === "out" ? [v.node.id, row.other.id] : [row.other.id, v.node.id];
    const r = await env.api.read<EdgeDto[]>("/edges", { project: env.project(), src, dst, etype: row.etype });
    if (!r.ok) return env.toast(r.error, "error");
    const lines = r.value.map((e) => {
      const why = e.reason ? `why: ${e.reason}` : "No reason was given.";
      const voids = e.voidings.map((x) => `voided${x.by ? ` by ${x.by}` : ""}${x.at ? `, ${x.at}` : ""}: ${x.reason}`);
      return [why, ...(voids.length ? voids : ["It stands: never voided."])].join("\n");
    });
    await env.inform(
      `${src} ${row.etype} ${dst}`,
      `${lines.join("\n\n") || "No such edge."}\n\nAn edge records no writer or time of its own; a voiding does.`,
    );
  };

  const story_ = async () => {
    const v = shown();
    if (!v) return;
    const tracks = v.tracks;
    if (tracks.length === 0) return env.toast(`${v.node.id} was written on no track`, "info");
    const track = tracks.length === 1 ? tracks[0] : await env.choose("Whose story?", tracks.map((t) => ({ title: t, value: t })));
    if (!track) return;
    props.ex.setTrack(track);
    props.ex.setMode("story");
  };

  useKeys(
    env.keys,
    (a: Action) => {
      const ex = props.ex;
      switch (a) {
        case "up":
          move(-1);
          return true;
        case "down":
        case "next":
          move(1);
          return true;
        case "left":
        case "right": {
          if (mode() !== "focus") return true;
          const to: SideName = a === "left" ? "in" : "out";
          // The first press chooses the side; the next follows its selected edge.
          if (ex.side() !== to && rowsOf(to).length > 0) ex.setSide(to);
          else follow(to);
          return true;
        }
        case "open": {
          if (mode() === "focus") {
            follow(ex.side());
            return true;
          }
          const to = listIds()[ex.sel().list];
          if (to) {
            ex.go(to);
            ex.setMode("focus");
          }
          return true;
        }
        case "back":
          if (mode() !== "focus") ex.setMode("focus");
          else if (!ex.back()) props.onLeave();
          return true;
        case "forward":
          ex.forward();
          return true;
        case "mode":
          ex.setMode(mode() === "focus" ? "lineage" : "focus");
          return true;
        case "lens": {
          const i = LENSES.indexOf(ex.lens());
          ex.setLens(LENSES[(i + 1) % LENSES.length]!);
          ex.setSel({ ...ex.sel(), in: 0, out: 0 });
          return true;
        }
        case "map":
          ex.setMode("map");
          return true;
        case "impact":
          ex.setMode("impact");
          return true;
        case "story":
          void story_();
          return true;
        case "mark":
          ex.setMark(id());
          env.toast(`Marked ${id()}: p, at any node, draws the path from it`, "info");
          return true;
        case "path":
          if (mode() === "story") move(-1);
          else if (!ex.mark()) env.toast("Mark a node first, with m", "info");
          else if (ex.mark() === id()) env.toast("This is the marked node: go to another, then p", "info");
          else ex.setMode("path");
          return true;
        case "edit":
          if (mode() === "focus") void inspect();
          return true;
        case "copy": {
          const ref = `vybelog:${id()}`;
          env.toast(env.copy(ref) ? `Copied ${ref}` : `The terminal did not take the copy: ${ref}`, "info");
          return true;
        }
        case "find":
          env.find();
          return true;
        case "settings":
          env.openSettings();
          return true;
        case "more": {
          const v = shown();
          if (!v) return true;
          const acts = nodeActions(env, v, mode() === "focus" ? selected(ex.side()) : undefined);
          void env.choose(cut(`${v.node.id} ${v.node.label}`, 60), acts.map((x, i) => ({ title: x.title, value: i }))).then((i) => {
            if (i !== undefined) void acts[i]!.run();
          });
          return true;
        }
        default:
          return viewKey(env, a);
      }
    },
    () => takes() && !!id(),
  );

  const narrow = () => props.width < NARROW;
  const body = () => Math.max(3, props.height - 3);
  const pending = <T,>(r: Read<T> | undefined) => !r;
  const failed = <T,>(r: Read<T> | undefined) => (r && !r.ok ? r.error : undefined);

  return (
    <box flexDirection="column" width={props.width} height={props.height}>
      <Show
        when={id()}
        fallback={
          <box flexDirection="column" paddingLeft={1}>
            <text fg={pal.muted}>vybelog · find a node to explore</text>
            <Finder width={props.width - 2} height={props.height - 2} takesKeys={takes} onPick={(n) => props.ex.go(n)} onBack={props.onLeave} />
          </box>
        }
      >
        <Header ex={props.ex} width={props.width} />
        <box flexDirection="column" height={body()} paddingLeft={1} paddingRight={1}>
          <Switch>
            <Match when={view.latest && !view.latest.ok}>
              <Problem read={view.latest as Read<unknown>} id={id()!} />
            </Match>
            <Match when={!shown()}>
              <text fg={pal.faint}>reading {id()}…</text>
            </Match>
            <Match when={mode() === "lineage"}>
              <Chain
                entries={chain()}
                selected={props.ex.sel().list}
                width={props.width - 2}
                height={body()}
                loading={pending(history.latest)}
                empty="Nothing supersedes this node, and it supersedes nothing."
              />
            </Match>
            <Match when={mode() === "path"}>
              <Show when={!failed(path.latest)} fallback={<text fg={pal.error}>{failed(path.latest)}</text>}>
                <Show when={ok(path.latest)?.timed_out}>
                  <text fg={pal.warning}>The search was cut by its time limit.</text>
                </Show>
                <Chain
                  entries={route()}
                  selected={props.ex.sel().list}
                  width={props.width - 2}
                  height={body()}
                  loading={pending(path.latest)}
                  empty={`No path from ${props.ex.mark()} within ${ok(path.latest)?.max_depth ?? 6} steps.`}
                />
              </Show>
            </Match>
            <Match when={mode() === "map"}>
              <Show when={drawn()} fallback={<text fg={pal.faint}>{failed(hops.latest) ?? "drawing the neighbourhood…"}</text>}>
                <MapPane map={drawn()!.map} t={drawn()!.t} selected={props.ex.sel().list} width={mapWidth()} height={body()} />
              </Show>
            </Match>
            <Match when={mode() === "impact"}>
              <Show when={ok(impact.latest)} fallback={<text fg={pal.faint}>{failed(impact.latest) ?? "reading what rests on it…"}</text>}>
                <ImpactPane t={ok(impact.latest)!} selected={props.ex.sel().list} width={props.width - 2} height={body()} />
              </Show>
            </Match>
            <Match when={mode() === "story"}>
              <Show when={ok(story.latest)} fallback={<text fg={pal.faint}>{failed(story.latest) ?? "reading the story…"}</text>}>
                <StoryPane story={ok(story.latest)!} selected={props.ex.sel().list} width={props.width - 2} height={body()} />
              </Show>
            </Match>
            <Match when={narrow()}>
              <box flexDirection="column">
                <NodeBlock view={shown()!} width={props.width - 2} height={Math.min(6, Math.floor(body() / 3))} />
                <SideTabs ex={props.ex} counts={{ in: rowsOf("in").length, out: rowsOf("out").length }} />
                <SideList
                  lines={lines(both()![props.ex.side()])}
                  selected={props.ex.sel()[props.ex.side()]}
                  active={true}
                  width={props.width - 2}
                  height={body() - Math.min(6, Math.floor(body() / 3)) - 1}
                />
              </box>
            </Match>
            <Match when={!narrow()}>
              <box flexDirection="row" gap={1}>
                <SideColumn title="in" ex={props.ex} side="in" lines={lines(both()!.in)} width={colWidth(props.width)} height={body()} />
                <NodeBlock view={shown()!} width={props.width - 2 - 2 * colWidth(props.width) - 2} height={body()} />
                <SideColumn title="out" ex={props.ex} side="out" lines={lines(both()!.out)} width={colWidth(props.width)} height={body()} />
              </box>
            </Match>
          </Switch>
        </box>
        <text fg={pal.faint} paddingLeft={1} truncate wrapMode="none">
          {HINTS[mode()]}
        </text>
      </Show>
    </box>
  );
}

function clamp(i: number, n: number): number {
  return n === 0 ? 0 : Math.max(0, Math.min(n - 1, i));
}

function colWidth(width: number): number {
  return Math.floor((width - 4) / 3);
}

function Header(props: { ex: Explorer; width: number }) {
  const pal = useEnv().palette;
  const c = () => crumbs(props.ex.nav());
  return (
    <box flexDirection="column" paddingLeft={1} paddingRight={1} height={2}>
      <box flexDirection="row" height={1}>
        <box flexDirection="row" flexGrow={1}>
          <Show when={c().cut}>
            <text fg={pal.faint}>… › </text>
          </Show>
          <For each={c().ids}>
            {(cid, i) => (
              <>
                <text fg={i() === c().ids.length - 1 ? pal.text : pal.muted} attributes={i() === c().ids.length - 1 ? TextAttributes.BOLD : 0}>
                  {cid}
                </text>
                <Show when={i() < c().ids.length - 1}>
                  <text fg={pal.faint}> › </text>
                </Show>
              </>
            )}
          </For>
        </box>
        <For each={MODES}>
          {(m, i) => (
            <text fg={props.ex.mode() === m.mode ? pal.accent : pal.faint} attributes={props.ex.mode() === m.mode ? TextAttributes.BOLD : 0}>
              {`${m.title}${i() < MODES.length - 1 ? " · " : ""}`}
            </text>
          )}
        </For>
      </box>
      <box flexDirection="row" height={1}>
        <text fg={pal.faint}>lens {props.ex.lens()}</text>
        <Show when={props.ex.mark()}>
          <text fg={pal.warning}> · ◆ marked {props.ex.mark()}</text>
        </Show>
      </box>
    </box>
  );
}

function Problem(props: { read: Read<unknown>; id: string }) {
  const pal = useEnv().palette;
  const r = () => props.read as { ok: false; status?: number; error: string };
  const missing = () => r().status === 404 || r().status === 400;
  return (
    <text fg={missing() ? pal.warning : pal.error} wrapMode="word">
      {r().status === undefined
        ? `vybelog is not answering: ${r().error}`
        : missing()
          ? `No node ${props.id}: ${r().error}`
          : `The graph did not answer: ${r().error}`}
    </text>
  );
}

function NodeBlock(props: { view: NodeView; width: number; height: number }) {
  const pal = useEnv().palette;
  const n = () => props.view.node;
  const gone = () => stateOf(n().state);
  return (
    <box flexDirection="column" width={props.width} height={props.height} overflow="hidden">
      <box flexDirection="row">
        <text fg={pal.kind(n().node_type)} attributes={TextAttributes.BOLD}>
          {n().node_type}
        </text>
        <text fg={pal.muted}> {n().id}</text>
        <Show when={gone()}>
          <text fg={pal.warning}> {gone()}</text>
        </Show>
      </box>
      <text
        fg={gone() ? pal.muted : pal.text}
        attributes={gone() === "retracted" ? TextAttributes.STRIKETHROUGH : gone() ? TextAttributes.DIM : 0}
        wrapMode="word"
      >
        {n().label}
      </text>
      <For each={n().state}>{(s) => <text fg={pal.muted}>{cut(s, props.width)}</text>}</For>
      <For each={n().detail}>{(d) => <text fg={pal.faint}>{cut(d, props.width)}</text>}</For>
      <Show when={props.view.tracks.length}>
        <text fg={pal.faint}>{cut(`track ${props.view.tracks.join(", ")}`, props.width)}</text>
      </Show>
      <Show when={props.view.more_available}>
        <text fg={pal.faint}>more edges than were read: {props.view.withheld.length} withheld</text>
      </Show>
    </box>
  );
}

function SideTabs(props: { ex: Explorer; counts: { in: number; out: number } }) {
  const pal = useEnv().palette;
  const tab = (s: SideName, label: string) => (
    <text fg={props.ex.side() === s ? pal.accent : pal.faint} attributes={props.ex.side() === s ? TextAttributes.BOLD : 0}>
      {label} ({props.counts[s]})
    </text>
  );
  return (
    <box flexDirection="row" height={1}>
      {tab("in", "← in")}
      <text fg={pal.faint}> · </text>
      {tab("out", "out →")}
    </box>
  );
}

function SideColumn(props: { title: string; ex: Explorer; side: SideName; lines: Line[]; width: number; height: number }) {
  const pal = useEnv().palette;
  const active = () => props.ex.side() === props.side;
  return (
    <box flexDirection="column" width={props.width} height={props.height}>
      <text fg={active() ? pal.accent : pal.faint} attributes={TextAttributes.BOLD}>
        {props.side === "in" ? "← in" : "out →"}
      </text>
      <SideList lines={props.lines} selected={props.ex.sel()[props.side]} active={active()} width={props.width} height={props.height - 1} />
    </box>
  );
}

function SideList(props: { lines: Line[]; selected: number; active: boolean; width: number; height: number }) {
  const pal = useEnv().palette;
  return (
    <box flexDirection="column" height={props.height} overflow="hidden">
      <Show when={props.lines.length > 0} fallback={<text fg={pal.faint}>none</text>}>
        <For each={window(props.lines, props.selected, props.height)}>
          {(l) =>
            l.kind === "head" ? (
              <text fg={l.group.folded ? pal.faint : pal.muted} attributes={l.group.folded ? 0 : TextAttributes.BOLD} wrapMode="none">
                {cut(
                  `${l.group.folded ? "▸ " : ""}${l.group.etype} (${l.group.count})${l.group.voidedHidden ? `, ${l.group.voidedHidden} voided hidden` : ""}`,
                  props.width,
                )}
              </text>
            ) : l.kind === "row" ? (
              <Row row={l.row} selected={props.active && l.index === props.selected} width={props.width} />
            ) : (
              <text fg={pal.faint}>  +{l.group.notShown} not shown</text>
            )
          }
        </For>
      </Show>
    </box>
  );
}

function Row(props: { row: NeighbourDto; selected: boolean; width: number }) {
  const pal = useEnv().palette;
  const o = () => props.row.other;
  const gone = () => stateOf(o().state);
  const dim = (): number =>
    (gone() === "retracted" ? TextAttributes.STRIKETHROUGH : 0) | (gone() === "superseded" || props.row.voided ? TextAttributes.DIM : 0);
  const fg = (c: Color): Color => (props.selected ? pal.selectedFg : c);
  return (
    <box flexDirection="row" backgroundColor={props.selected ? pal.selectedBg : undefined} height={1}>
      <text fg={fg(pal.faint)}>{props.row.voided ? "┄ " : "  "}</text>
      <text fg={fg(pal.kind(o().node_type))} attributes={dim()}>
        {o().id}
      </text>
      <text fg={fg(gone() ? pal.muted : pal.text)} attributes={dim()} wrapMode="none">
        {" "}
        {cut(o().label, props.width - o().id.length - 3)}
      </text>
    </box>
  );
}
