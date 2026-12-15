/** @jsxImportSource @opentui/solid */
// Editing the lock table (docs/08 §5.3, §7.6): the text, from the file or, with
// none, the built-in table, since a file replaces it whole. Ctrl+S checks it with
// the lock crate's own parser; the review shows the diff and what the table
// would do to what is held and queued; Enter asks for a reason and writes. The
// write is refused when the file changed after it was read, and when the graph
// is down, since each edit is recorded in it first.

import type { TextareaRenderable } from "@opentui/core";
import { TextAttributes } from "@opentui/core";
import type { CheckDto, ResourcesDto, WriteDto } from "@vybelog/harness/api";
import { changed, type DiffLine, diffLines } from "@vybelog/harness/model/diff";
import { cut } from "@vybelog/harness/model/text";
import { createSignal, For, onMount, Show } from "solid-js";

import { useEnv } from "../env";
import { type Action, useKeys } from "../keys";
import { ask, CLIENT } from "../write";

type Stage = { kind: "edit"; problem?: string } | { kind: "review"; text: string; diff: DiffLine[]; check: CheckDto };

export function ResourceEditor(props: { table: ResourcesDto; width: number; height: number; onDone(): void }) {
  const env = useEnv();
  const pal = env.palette;
  const start = props.table.text ?? props.table.builtin_text;
  const [stage, setStage] = createSignal<Stage>({ kind: "edit" });
  const [text, setText] = createSignal(start);
  const [busy, setBusy] = createSignal(false);
  let area: TextareaRenderable | undefined;
  const current = () => area?.plainText ?? text();
  const review = (): Extract<Stage, { kind: "review" }> | undefined => {
    const s = stage();
    return s.kind === "review" ? s : undefined;
  };
  const who = () => ({ person: env.person(), client: CLIENT });

  const check = async () => {
    const t = current();
    setText(t);
    setBusy(true);
    const r = await env.api.write<CheckDto>("POST", "/resources/check", { text: t }, who());
    setBusy(false);
    if (!r.ok) return setStage({ kind: "edit", problem: r.error });
    const diff = diffLines(props.table.text ?? "", t);
    if (props.table.text != null && !changed(diff)) return setStage({ kind: "edit", problem: "Nothing is changed." });
    setStage({ kind: "review", text: t, diff, check: r.value });
  };

  const save = async (s: Extract<Stage, { kind: "review" }>) => {
    const reason = await ask(env, "Why is the table changed?", "Recorded, with the old and new tables, as a decision in the graph");
    if (!reason) return;
    setBusy(true);
    const r = await env.api.write<WriteDto>("PUT", "/resources", { text: s.text, if_match: props.table.hash, reason }, who());
    setBusy(false);
    if (r.ok) {
      env.toast(`The lock table is written, and recorded as ${r.value.decision}`, "success");
      env.live.bump();
      return props.onDone();
    }
    if (r.status === 409) env.toast("The table changed after it was read: open it again to edit what is there now", "error");
    else if (r.status === 503)
      env.toast(`Not written: saving needs the graph, which records each edit first. ${r.error}`, "error");
    else env.toast(`Not written: ${r.error}`, "error");
  };

  useKeys(
    env.keys,
    (a: Action) => {
      const s = stage();
      if (busy()) return true;
      if (s.kind === "edit") {
        if (a === "save") void check();
        else if (a === "back") {
          const leave = current() === start ? Promise.resolve(true) : env.confirm("Leave the editor?", "The edit is not written.");
          void leave.then((go) => go && props.onDone());
        } else return false;
        return true;
      }
      if (a === "open") void save(s);
      else if (a === "back") setStage({ kind: "edit" });
      else if (a === "up" || a === "down") return true;
      else return false;
      return true;
    },
    () => true,
    () => (stage().kind === "edit" ? "text" : false),
  );

  onMount(() => area?.focus());

  return (
    <box flexDirection="column" width={props.width} height={props.height}>
      <text fg={pal.muted} wrapMode="char">
        {props.table.source === "file" ? `editing ${props.table.path}` : `no file: editing the built-in table, to write ${props.table.path}`}
      </text>
      <Show
        when={review()}
        fallback={
          <>
            <textarea
              ref={(r: TextareaRenderable) => (area = r)}
              initialValue={text()}
              focused={stage().kind === "edit"}
              width={props.width}
              height={Math.max(4, props.height - 4)}
              onContentChange={() => {}}
            />
            <Show when={(stage() as { problem?: string }).problem}>
              <text fg={pal.error} wrapMode="word">
                {(stage() as { problem?: string }).problem}
              </text>
            </Show>
            <text fg={pal.faint}>{busy() ? "checking…" : "ctrl+s check · esc leave"}</text>
          </>
        }
      >
        <Review stage={review()!} width={props.width} height={props.height - 3} busy={busy()} />
      </Show>
    </box>
  );
}

function Review(props: { stage: Extract<Stage, { kind: "review" }>; width: number; height: number; busy: boolean }) {
  const pal = useEnv().palette;
  const effect = () => props.stage.check.effect;
  // Changed lines, with a line of context either side.
  const shown = () => {
    const d = props.stage.diff;
    const keep = new Set<number>();
    d.forEach((l, i) => {
      if (l.kind !== "same") for (const j of [i - 1, i, i + 1]) if (j >= 0 && j < d.length) keep.add(j);
    });
    return d.filter((_, i) => keep.has(i));
  };
  return (
    <box flexDirection="column">
      <text fg={pal.accent} attributes={TextAttributes.BOLD}>
        The change
      </text>
      <For each={shown().slice(0, Math.max(3, props.height - 8 - effect().length))}>
        {(l) => (
          <text fg={l.kind === "add" ? pal.success : l.kind === "del" ? pal.error : pal.faint} wrapMode="none">
            {cut(`${l.kind === "add" ? "+ " : l.kind === "del" ? "- " : "  "}${l.text}`, props.width)}
          </text>
        )}
      </For>
      <text fg={pal.accent} attributes={TextAttributes.BOLD}>
        What it does now
      </text>
      <Show when={effect().length > 0} fallback={<text fg={pal.muted}>Nothing held or queued is affected.</text>}>
        <For each={effect()}>
          {(e) => (
            <box flexDirection="column">
              <text fg={e.over > 0 ? pal.error : pal.text} wrapMode="word">
                {`${e.name}: ${e.held} held against a capacity of ${e.capacity}${e.over > 0 ? `, ${e.over} over: no new grant until holders let go` : ""}`}
              </text>
              <Show when={e.could_grant.length}>
                <text fg={pal.success} wrapMode="word">
                  granted at once: {e.could_grant.join(", ")}
                </text>
              </Show>
              <Show when={e.never.length}>
                <text fg={pal.warning} wrapMode="word">
                  can never be granted, so their waits end: {e.never.join(", ")}
                </text>
              </Show>
            </box>
          )}
        </For>
      </Show>
      <text fg={pal.faint}>{props.busy ? "writing…" : "enter write, with a reason · esc back to the text"}</text>
    </box>
  );
}
