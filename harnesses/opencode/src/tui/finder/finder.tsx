/** @jsxImportSource @opentui/solid */
// The node finder (docs/08 §7.2): type an id or its start, an `OW-` number, or
// words; ↑↓ choose, enter opens. Tab reads every project instead of this one.

import { TextAttributes } from "@opentui/core";
import { type Accessor, createEffect, createSignal, For, on, onCleanup, Show } from "solid-js";

import { useEnv } from "../env";
import { useKeys } from "../keys";
import { cut } from "@vybelog/harness/model/text";
import { classify, type Found, find } from "@vybelog/harness/model/finder";

export function Finder(props: {
  width: number;
  height: number;
  /** Already typed when it opens. */
  initial?: string;
  takesKeys?: Accessor<boolean>;
  onPick(id: string): void;
  onBack(): void;
}) {
  const env = useEnv();
  const pal = env.palette;
  const [q, setQ] = createSignal(props.initial ?? "");
  const [every, setEvery] = createSignal(env.project() === undefined);
  const [found, setFound] = createSignal<Found>({ hits: [], more: false });
  const [sel, setSel] = createSignal(0);
  const [busy, setBusy] = createSignal(false);

  // Read after a pause in typing; an answer to an older query is dropped.
  let asked = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  createEffect(
    on([q, every], ([text, all]) => {
      if (timer) clearTimeout(timer);
      const n = ++asked;
      if (classify(text).kind === "none") {
        setFound({ hits: [], more: false });
        setBusy(false);
        return;
      }
      setBusy(true);
      timer = setTimeout(async () => {
        const f = await find(env.api, text, all ? undefined : env.project());
        if (n !== asked) return;
        setFound(f);
        setSel(0);
        setBusy(false);
      }, 150);
    }),
  );
  onCleanup(() => timer && clearTimeout(timer));

  const rows = () => Math.max(1, props.height - 4);
  useKeys(
    env.keys,
    (a) => {
      const n = found().hits.length;
      switch (a) {
        case "up":
          setSel((s) => Math.max(0, s - 1));
          return true;
        case "down":
          setSel((s) => Math.min(Math.max(0, n - 1), s + 1));
          return true;
        case "open": {
          const hit = found().hits[sel()];
          if (hit) props.onPick(hit.id);
          return true;
        }
        case "back":
          props.onBack();
          return true;
        case "mode":
          if (env.project() !== undefined) setEvery((e) => !e);
          return true;
        default:
          return false;
      }
    },
    () => props.takesKeys?.() ?? true,
    () => "line",
  );

  const scope = () => (every() ? "every project" : `project ${env.project()}`);
  return (
    <box flexDirection="column" width={props.width}>
      <box flexDirection="row" height={1}>
        <text fg={pal.accent} attributes={TextAttributes.BOLD}>
          find{" "}
        </text>
        <input
          focused={props.takesKeys?.() ?? true}
          value={props.initial ?? ""}
          width={Math.max(10, props.width - 6)}
          placeholder="an id or its start, OW-12, or words"
          onInput={(v: string) => setQ(v)}
        />
      </box>
      <text fg={pal.faint} wrapMode="none">
        {cut(`${scope()}${env.project() !== undefined ? ` · tab: ${every() ? "this project" : "every project"}` : ""} · ↑↓ enter · esc`, props.width)}
      </text>
      <Show when={found().error}>
        <text fg={pal.error} wrapMode="word">
          {found().error}
        </text>
      </Show>
      <Show when={!busy() && q().trim() && !found().error && found().hits.length === 0}>
        <text fg={pal.muted}>Nothing found in {scope()}.</text>
      </Show>
      <For each={found().hits.slice(Math.max(0, sel() - rows() + 1), Math.max(0, sel() - rows() + 1) + rows())}>
        {(h) => {
          const selected = () => found().hits[sel()]?.id === h.id;
          return (
            <box flexDirection="row" height={1} backgroundColor={selected() ? pal.selectedBg : undefined}>
              <text fg={selected() ? pal.selectedFg : pal.kind(h.nodeType)}>{h.id}</text>
              <text fg={selected() ? pal.selectedFg : pal.text} wrapMode="none">
                {" "}
                {cut(h.text, props.width - h.id.length - 1)}
              </text>
            </box>
          );
        }}
      </For>
      <Show when={found().more}>
        <text fg={pal.faint}>more than these: type more of it</text>
      </Show>
    </box>
  );
}
