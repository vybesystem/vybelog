/** @jsxImportSource @opentui/solid */
// The sidebar (docs/08 §7.1): this session's agent name and track, with how the
// track was decided; the track's next step and the age of its last handoff; and
// the claims this session has written, newest first, as they land.

import { TextAttributes } from "@opentui/core";
import { createResource, For, Show } from "solid-js";

import type { AgentTrackDto, ClaimDto, Page, TrackDto } from "@vybelog/harness/api";
import { useEnv } from "./env";
import { age, cut, nextStep } from "@vybelog/harness/model/text";

/** Claims listed; the count says how many there are past them. */
const LISTED = 5;

export function Sidebar(props: { agent: string; width?: number }) {
  const env = useEnv();
  const pal = env.palette;
  const width = () => props.width ?? 36;
  const key = () => ({ v: env.live.version(), agent: props.agent, project: env.project() });

  const [track] = createResource(key, (k) =>
    env.api.read<AgentTrackDto>(`/agents/${encodeURIComponent(k.agent)}/track`, { project: k.project }),
  );
  const trackName = () => {
    const r = track.latest;
    return r?.ok ? (r.value.track ?? undefined) : undefined;
  };
  const [detail] = createResource(
    () => (trackName() ? { name: trackName()!, v: env.live.version() } : undefined),
    (k) => env.api.read<TrackDto>(`/tracks/${k.name.split("/").map(encodeURIComponent).join("/")}`),
  );
  const [written] = createResource(key, (k) =>
    env.api.read<Page<ClaimDto>>(`/claims/agent/${encodeURIComponent(k.agent)}`, { project: k.project, limit: 50 }),
  );

  const handoff = () => {
    const r = detail.latest;
    return r?.ok ? r.value.handoffs.at(-1) : undefined;
  };
  const claims = () => {
    const r = written.latest;
    return r?.ok ? r.value.items : [];
  };
  const down = () => {
    const r = track.latest;
    return r && !r.ok ? r : undefined;
  };

  return (
    <box flexDirection="column" width={width()}>
      <text fg={pal.muted} attributes={TextAttributes.BOLD}>
        vybelog
      </text>
      <Show
        when={!down()}
        fallback={
          <text fg={pal.faint} wrapMode="word">
            {down()!.status === undefined ? "not answering" : "the graph did not answer"}
          </text>
        }
      >
        <text fg={pal.text} wrapMode="none">
          {cut(props.agent, width())}
        </text>
        <Show
          when={trackName()}
          fallback={
            <text fg={pal.faint} wrapMode="word">
              no track
            </text>
          }
        >
          <text fg={pal.accent} wrapMode="none">
            {cut(trackName()!, width())}
          </text>
          <Show when={track.latest?.ok && track.latest.value.source}>
            <text fg={pal.faint} wrapMode="none">
              {cut((track.latest as { value: AgentTrackDto }).value.source, width())}
            </text>
          </Show>
          <Show when={handoff()}>
            <text fg={pal.muted} wrapMode="none">
              handoff {age(handoff()!.written, env.now())} ago
            </text>
            <text fg={pal.text} wrapMode="word">
              {cut(`next: ${nextStep(handoff()!.text)}`, width() * 3)}
            </text>
          </Show>
        </Show>
        <Show when={claims().length > 0}>
          <text fg={pal.muted} wrapMode="none">
            written here: {claims().length}
          </text>
          <For each={claims().slice(0, LISTED)}>
            {(c) => (
              <box flexDirection="row" height={1} onMouseDown={() => env.open(c.id)}>
                <text fg={pal.kind("Claim")}>{c.id}</text>
                <text fg={pal.text} wrapMode="none">
                  {" "}
                  {cut(c.text, width() - c.id.length - 1)}
                </text>
              </box>
            )}
          </For>
        </Show>
      </Show>
    </box>
  );
}
