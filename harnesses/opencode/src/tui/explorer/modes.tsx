/** @jsxImportSource @opentui/solid */
// The explorer's other panes (docs/08 §7.2): a chain (Lineage, or a path), the
// Map of the neighbourhood, Impact, and a track's story. Each is a list ↑ and ↓
// step through, Enter opening its node in Focus; each says what it left out.

import { TextAttributes } from "@opentui/core";
import type { StoryDto, TraversalDto } from "@vybelog/harness/api";
import type { Entry } from "@vybelog/harness/model/explorer";
import type { MapLayout, Style } from "@vybelog/harness/model/map";
import { age, cut } from "@vybelog/harness/model/text";
import { createMemo, For, Show } from "solid-js";

import { type Color, useEnv } from "../env";

/** A chain of nodes and the edges between: Lineage, or a path. */
export function Chain(props: { entries: Entry[]; selected: number; width: number; height: number; loading: boolean; empty: string }) {
  const pal = useEnv().palette;
  // Each entry's place among the chain's nodes, which is what ↑ and ↓ select.
  const ordinal = createMemo(() => {
    let n = 0;
    return props.entries.map((e) => (e.kind === "node" ? n++ : -1));
  });
  return (
    <box flexDirection="column" height={props.height} overflow="hidden">
      <Show when={!props.loading} fallback={<text fg={pal.faint}>reading…</text>}>
        <Show when={props.entries.length > 1} fallback={<text fg={pal.faint}>{props.empty}</text>}>
          <For each={props.entries}>
            {(e, i) => {
              if (e.kind === "edge") {
                const v = e.voided[0];
                return (
                  <box flexDirection="row" height={1}>
                    <text fg={pal.faint}>│ </text>
                    <text fg={v ? pal.faint : pal.muted} attributes={v ? TextAttributes.STRIKETHROUGH : 0} wrapMode="none">
                      {cut(`${v ? "┄ " : ""}${e.etype}${e.reason ? `: ${e.reason}` : ""}`, Math.floor(props.width * 0.6))}
                    </text>
                    <Show when={v}>
                      <text fg={pal.warning} wrapMode="none">
                        {" "}
                        {cut(`voided: ${v!.reason}${v!.by ? ` (${v!.by})` : ""}`, Math.floor(props.width * 0.4) - 3)}
                      </text>
                    </Show>
                  </box>
                );
              }
              const sel = () => ordinal()[i()] === props.selected;
              return (
                <box flexDirection="row" height={1} backgroundColor={sel() ? pal.selectedBg : undefined}>
                  <text fg={e.focus ? pal.accent : pal.muted}>{e.focus ? "◉ " : "● "}</text>
                  <text fg={sel() ? pal.selectedFg : pal.text} attributes={e.focus ? TextAttributes.BOLD : 0}>
                    {e.id}
                  </text>
                  <text fg={sel() ? pal.selectedFg : pal.muted} wrapMode="none">
                    {" "}
                    {cut(e.text ?? "", props.width - e.id.length - 3)}
                  </text>
                </box>
              );
            }}
          </For>
        </Show>
      </Show>
    </box>
  );
}

/** The neighbourhood drawn: nodes by kind, time left to right, the selected one said below. */
export function MapPane(props: { map: MapLayout; t: TraversalDto; selected: number; width: number; height: number }) {
  const pal = useEnv().palette;
  const colour = (style: Style, nodeType?: string): { fg: Color; bg?: Color; attributes?: number } => {
    switch (style) {
      case "edge":
        return { fg: pal.faint };
      case "node":
        return { fg: pal.kind(nodeType ?? "") };
      case "focus":
        return { fg: pal.accent, attributes: TextAttributes.BOLD };
      case "selected":
        return { fg: pal.selectedFg, bg: pal.selectedBg, attributes: TextAttributes.BOLD };
      default:
        return { fg: pal.text };
    }
  };
  const chosen = () => props.map.placed[props.selected];
  const edgesOf = () => {
    const c = chosen();
    if (!c) return [];
    return props.t.edges.filter((e) => e.src === c.id || e.dst === c.id).map((e) => (e.src === c.id ? `${e.etype} → ${e.dst}` : `${e.src} ${e.etype} →`));
  };
  return (
    <box flexDirection="column" height={props.height}>
      <text fg={pal.muted} wrapMode="none">
        {cut(
          `${props.map.placed.length} of ${props.map.total} nodes${props.map.cut ? ", the nearest" : ""}, ${props.t.depth} hops out · older ← → newer${props.t.timed_out ? " · the read was cut by its time limit" : ""}`,
          props.width,
        )}
      </text>
      <For each={props.map.rows}>
        {(row) => (
          <box flexDirection="row" height={1}>
            <For each={row}>
              {(run) => {
                const c = colour(run.style, run.nodeType);
                return (
                  <text fg={c.fg} bg={c.bg} attributes={c.attributes ?? 0} wrapMode="none">
                    {run.text}
                  </text>
                );
              }}
            </For>
          </box>
        )}
      </For>
      <Show when={chosen()}>
        <text fg={pal.kind(chosen()!.nodeType)} wrapMode="none">
          {cut(`${chosen()!.nodeType} ${chosen()!.id}  ${chosen()!.label}`, props.width)}
        </text>
        <text fg={pal.faint} wrapMode="none">
          {cut(edgesOf().join(" · ") || "no edge drawn", props.width)}
        </text>
      </Show>
    </box>
  );
}

/** What rests on the node, by how far. */
export function ImpactPane(props: { t: TraversalDto; selected: number; width: number; height: number }) {
  const pal = useEnv().palette;
  const rows = () => props.t.nodes.filter((n) => n.depth > 0);
  return (
    <box flexDirection="column" height={props.height} overflow="hidden">
      <text fg={pal.muted} wrapMode="word">
        {rows().length === 0
          ? "Nothing rests on it: nothing it supports or answers, and nothing derived from it."
          : `${rows().length} node${rows().length === 1 ? "" : "s"} rest on it, within ${props.t.depth}: what it supports or answers, onwards, and what is derived from it${props.t.cut ? `; the nearest ${props.t.nodes.length - 1} of ${props.t.reached - 1}` : ""}.`}
      </text>
      <For each={rows()}>
        {(n, i) => {
          const sel = () => i() === props.selected;
          return (
            <box flexDirection="row" height={1} backgroundColor={sel() ? pal.selectedBg : undefined}>
              <text fg={pal.faint}>{`${"  ".repeat(n.depth - 1)}${n.depth} `}</text>
              <text fg={sel() ? pal.selectedFg : pal.kind(n.node_type)}>{n.id}</text>
              <text fg={sel() ? pal.selectedFg : pal.text} wrapMode="none">
                {" "}
                {cut(n.label, props.width - n.id.length - 2 * n.depth - 3)}
              </text>
            </box>
          );
        }}
      </For>
    </box>
  );
}

/** A track's story, oldest first, the selected step in full below. */
export function StoryPane(props: { story: StoryDto; selected: number; width: number; height: number }) {
  const env = useEnv();
  const pal = env.palette;
  const list = () => Math.max(3, props.height - 6);
  const shown = () => {
    const items = props.story.items;
    if (items.length <= list()) return items.map((x, i) => ({ x, i }));
    const start = Math.min(Math.max(0, props.selected - Math.floor(list() / 2)), items.length - list());
    return items.slice(start, start + list()).map((x, j) => ({ x, i: start + j }));
  };
  const chosen = () => props.story.items[props.selected];
  return (
    <box flexDirection="column" height={props.height}>
      <text fg={pal.muted}>
        {`Story of ${props.story.track}: ${props.story.items.length}${props.story.more ? "+" : ""} steps, oldest first`}
      </text>
      <For each={shown()}>
        {({ x, i }) => {
          const sel = () => i === props.selected;
          return (
            <box flexDirection="row" height={1} backgroundColor={sel() ? pal.selectedBg : undefined}>
              <text fg={sel() ? pal.selectedFg : x.mark ? pal.accent : pal.faint}>{(x.mark ?? x.node_type.toLowerCase()).padEnd(10)}</text>
              <text fg={pal.faint}>{age(x.written, env.now()).padStart(4)} </text>
              <text fg={sel() ? pal.selectedFg : pal.kind(x.node_type)}>{x.id}</text>
              <text fg={sel() ? pal.selectedFg : pal.text} wrapMode="none">
                {" "}
                {cut(x.label, props.width - x.id.length - 17)}
              </text>
            </box>
          );
        }}
      </For>
      <Show when={chosen()}>
        <text fg={pal.text} wrapMode="word">
          {cut(chosen()!.label, props.width * 4)}
        </text>
      </Show>
    </box>
  );
}
