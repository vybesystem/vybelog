/** @jsxImportSource @opentui/solid */
// A view's detail pane (docs/08 §7.3): what the selected row is, in full. A track
// shows its brief's marked sections, its handoffs and its directives; an owed
// item its state, scope and trigger; a hold all its record says. A process left
// running shows the command that stops it, which the interface never runs.

import { TextAttributes } from "@opentui/core";
import type { OwedDto, TrackDto } from "@vybelog/harness/api";
import { age, cut } from "@vybelog/harness/model/text";
import type { Row, ViewName } from "@vybelog/harness/model/views";
import { createResource, For, Show } from "solid-js";

import { useEnv } from "../env";

export function Detail(props: { view: ViewName; row: Row; width: number }) {
  const env = useEnv();
  const pal = env.palette;
  const r = () => props.row;
  return (
    <box flexDirection="column" width={props.width}>
      <box flexDirection="row" height={1}>
        <text fg={r().nodeType ? pal.kind(r().nodeType!) : pal.muted} attributes={TextAttributes.BOLD}>
          {r().kind}
        </text>
        <Show when={r().id && r().id !== r().kind}>
          <text fg={pal.muted}> {r().id}</text>
        </Show>
        <Show when={r().age}>
          <text fg={pal.faint}> · {r().age} ago</text>
        </Show>
      </box>
      <Show when={r().author}>
        <text fg={pal.muted}>by {r().author}</text>
      </Show>
      <text fg={pal.text} wrapMode="word">
        {r().text}
      </text>
      <Show when={r().mark && !r().lines}>
        <text fg={pal.muted}>{r().mark!.text}</text>
      </Show>
      <For each={r().lines ?? []}>
        {(l) => (
          <text fg={pal.muted} wrapMode="word">
            {l}
          </text>
        )}
      </For>
      <Show when={r().ref?.track && props.view === "tracks"}>
        <TrackDetail name={r().ref!.track!} width={props.width} />
      </Show>
      <Show when={r().ref?.item}>
        <OwedDetail item={r().ref!.item!} />
      </Show>
      <Show when={r().kind === "process"}>
        <text fg={pal.faint} wrapMode="word">
          The stop command is shown, and never run from here.
        </text>
      </Show>
    </box>
  );
}

function TrackDetail(props: { name: string; width: number }) {
  const env = useEnv();
  const pal = env.palette;
  const [t] = createResource(
    () => ({ name: props.name, v: env.live.version() }),
    (k) => env.api.read<TrackDto>(`/tracks/${k.name.split("/").map(encodeURIComponent).join("/")}`, { project: env.project() }),
  );
  const track = () => (t.latest?.ok ? t.latest.value : undefined);
  return (
    <Show when={track()} fallback={<text fg={pal.faint}>{t.latest && !t.latest.ok ? t.latest.error : "reading the track…"}</text>}>
      <For each={track()!.sections}>
        {(s) => (
          <box flexDirection="column">
            <text fg={pal.accent}>{s.name ? `## ${s.name}` : "brief"}</text>
            <text fg={pal.text} wrapMode="word">
              {cut(s.body, props.width * 3)}
            </text>
          </box>
        )}
      </For>
      <Show when={track()!.directives.length > 0}>
        <text fg={pal.accent}>directives in force</text>
        <For each={track()!.directives}>{(d) => <text fg={pal.text}>{cut(`${d.id} ${d.text}`, props.width)}</text>}</For>
      </Show>
      <text fg={pal.accent}>handoffs ({track()!.handoffs.length})</text>
      <For each={[...track()!.handoffs].reverse().slice(0, 5)}>
        {(h) => (
          <text fg={pal.text} wrapMode="none">
            {cut(`${age(h.written, env.now())} ${h.writer}: ${h.text}`, props.width)}
          </text>
        )}
      </For>
    </Show>
  );
}

function OwedDetail(props: { item: string }) {
  const env = useEnv();
  const pal = env.palette;
  const [o] = createResource(
    () => ({ item: props.item, v: env.live.version() }),
    (k) => env.api.read<OwedDto>(`/owed/${k.item.replace(/^OW-/, "")}`, { project: env.project() }),
  );
  const item = () => (o.latest?.ok ? o.latest.value : undefined);
  return (
    <Show when={item()}>
      <For each={item()!.state_detail}>{(d) => <text fg={pal.muted}>{d}</text>}</For>
      <Show when={item()!.areas.length}>
        <text fg={pal.faint}>areas: {item()!.areas.join(", ")}</text>
      </Show>
      <Show when={item()!.trigger}>
        <text fg={pal.faint} wrapMode="word">
          trigger: {item()!.trigger}
        </text>
      </Show>
      <Show when={item()!.tracks.length}>
        <text fg={pal.faint}>tracks: {item()!.tracks.join(", ")}</text>
      </Show>
    </Show>
  );
}
