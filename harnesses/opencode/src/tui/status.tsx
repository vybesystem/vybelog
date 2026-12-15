/** @jsxImportSource @opentui/solid */
// The status item (docs/08 §7.1), in the prompt's and the home screen's footer:
// `vybelog ● ?2 ⚑1 ✕1 OW14 heavy`. Health, open questions, directives in force for
// the session's track, contradictions, open owed items, and `heavy` or a `cpu`
// grant the session holds. A count of nothing is not shown. It reads once per
// burst of events and at least every half minute; selecting it opens vybelog.

import { createEffect, createResource, For, Show } from "solid-js";

import type { StatusDto } from "@vybelog/harness/api";
import { healthOf } from "@vybelog/harness/api-client";
import { healthMark, items } from "@vybelog/harness/model/status";
import { type Color, useEnv } from "./env";

export { type Item, items } from "@vybelog/harness/model/status";

export function StatusItem(props: { agent?: string }) {
  const env = useEnv();
  const pal = env.palette;
  const [status] = createResource(
    () => ({ v: env.live.version(), agent: props.agent, project: env.project() }),
    (k) => env.api.read<StatusDto>("/status", { project: k.project, agent: k.agent }),
  );
  const health = () => {
    const r = status.latest;
    return r ? healthOf(r) : undefined;
  };
  createEffect(() => {
    const h = health();
    if (h) env.live.noteHealth(h);
  });
  const chosen = () => env.settings().ambient.status_items;
  const shown = () => {
    const r = status.latest;
    return r?.ok ? items(r.value, chosen()) : [];
  };
  const dot = (): { text: string; color: Color } | undefined => {
    const m = healthMark(health(), chosen());
    return m && { text: m.text, color: m.color === "muted" ? pal.faint : pal[m.color] };
  };
  return (
    <box flexDirection="row" gap={1} height={1} onMouseDown={() => env.home()}>
      <text fg={pal.muted}>vybelog</text>
      <Show when={dot()}>
        <text fg={dot()!.color}>{dot()!.text}</text>
      </Show>
      <For each={shown()}>{(i) => <text fg={pal[i.color]}>{i.text}</text>}</For>
    </box>
  );
}
