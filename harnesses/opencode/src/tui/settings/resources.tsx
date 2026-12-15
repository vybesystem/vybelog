/** @jsxImportSource @opentui/solid */
// The settings screen's compute resources section (docs/08 §5.3, §7.6), read-only
// in this step: the lock table in force and where it comes from, each resource's
// use now, the CPU pool by core, and the heat gate. It is read from tier-0 through
// the server, so it answers with the graph down.

import { TextAttributes } from "@opentui/core";
import { createResource, For, Show } from "solid-js";

import type { CpuDto, ResourcesDto } from "@vybelog/harness/api";
import { useEnv } from "../env";
import { cut } from "@vybelog/harness/model/text";
import { ranges } from "@vybelog/harness/model/settings";

export function ResourcesBlock(props: { width: number }) {
  const env = useEnv();
  const pal = env.palette;
  const [res] = createResource(
    () => env.live.version(),
    () => env.api.read<ResourcesDto>("/resources"),
  );
  const r = () => {
    const x = res.latest;
    return x?.ok ? x.value : undefined;
  };
  const failed = () => {
    const x = res.latest;
    return x && !x.ok ? x : undefined;
  };
  const col = (s: string, n: number) => cut(s, n).padEnd(n);
  // As wide as the longest name, so that none is cut.
  const nameWidth = () => Math.min(28, Math.max(10, ...(r()?.resources ?? []).map((x) => x.name.length + 2)));

  return (
    <box flexDirection="column" width={props.width}>
      <Show when={!res.latest}>
        <text fg={pal.faint}>reading the lock table…</text>
      </Show>
      <Show when={failed()}>
        <text fg={pal.error} wrapMode="word">
          {failed()!.status === undefined
            ? "vybelog is not answering, and this table is read through it. `vybelog lock check` reads it without the server."
            : `The table could not be read: ${failed()!.error}`}
        </text>
      </Show>
      <Show when={r()}>
        <text fg={pal.muted} wrapMode="char">
          {r()!.source === "file" ? `table: ${r()!.path}` : `table: built-in (no ${r()!.path})`}
        </text>
        <Show when={r()!.problem}>
          <text fg={pal.error} wrapMode="word">
            The file does not parse, so every lock request fails: {r()!.problem}
          </text>
        </Show>
        <text fg={pal.faint} attributes={TextAttributes.BOLD} wrapMode="none">
          {`${col("resource", nameWidth())}${col("held", 14)}${col("free", 6)}${col("queued", 7)}holders`}
        </text>
        <For each={r()!.resources}>
          {(x) => (
            <box flexDirection="row" height={1}>
              <text fg={pal.text}>{col(x.name, nameWidth())}</text>
              <text fg={x.over > 0 ? pal.error : pal.text}>{col(`${x.held} of ${x.capacity}${x.unit ? ` ${x.unit}` : ""}`, 14)}</text>
              <text fg={pal.text}>{col(String(x.free), 6)}</text>
              <text fg={x.queued > 0 ? pal.warning : pal.text}>{col(String(x.queued), 7)}</text>
              <text fg={pal.muted} wrapMode="none">
                {cut(`${x.over > 0 ? `${x.over} over · ` : ""}${x.holders.join(", ") || "—"}`, Math.max(8, props.width - nameWidth() - 27))}
              </text>
            </box>
          )}
        </For>
        <Show when={r()!.cpu}>
          <Cpu cpu={r()!.cpu!} width={props.width} />
        </Show>
        <text fg={pal.faint} wrapMode="word">
          e edits the table here: it is checked as every request will read it, and each edit is recorded in the graph.
          With the graph down, edit {r()!.path} by hand, and check it with `vybelog lock check`.
        </text>
      </Show>
    </box>
  );
}

function Cpu(props: { cpu: CpuDto; width: number }) {
  const pal = useEnv().palette;
  const gate = () => props.cpu.max_temp_c;
  const hot = () => gate() > 0 && props.cpu.temp_c != null && props.cpu.temp_c >= gate();
  const core = (cpus: number[], i: number) => `${i}:${cpus.join("+")}`;
  return (
    <box flexDirection="column">
      <text fg={pal.text} wrapMode="none">
        {cut(`cpu pool ${ranges(props.cpu.pool) || "none"} · reserved ${ranges(props.cpu.reserved) || "none"}`, props.width)}
      </text>
      <box flexDirection="row" flexWrap="wrap" width={props.width}>
        <For each={props.cpu.cores}>
          {(cpus, i) => {
            const pooled = () => cpus.some((c) => props.cpu.pool.includes(c));
            return <text fg={pooled() ? pal.text : pal.faint}>{`${core(cpus, i())}  `}</text>;
          }}
        </For>
      </box>
      <text fg={hot() ? pal.warning : pal.muted} wrapMode="none">
        {gate() > 0
          ? `heat gate: no new grant at ${gate()} °C or more · package now ${props.cpu.temp_c != null ? `${Math.round(props.cpu.temp_c)} °C` : "unknown"}${hot() ? " · closed" : ""}`
          : "no heat gate"}
      </text>
    </box>
  );
}
