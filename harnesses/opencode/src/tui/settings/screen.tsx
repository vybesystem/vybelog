/** @jsxImportSource @opentui/solid */
// The settings screen (docs/08 §7.6), drawn from the settings schema: a section at
// a time, each key with its value, and the compute resources section, whose table
// `e` edits. Changes are kept until `s` saves them; leaving with changes unsaved
// asks first.

import { TextAttributes } from "@opentui/core";
import type { ResourcesDto } from "@vybelog/harness/api";
import { type Line, linesOf, pressed, selectable, shown, typed } from "@vybelog/harness/model/settings";
import { cut } from "@vybelog/harness/model/text";
import { type Field, invalid, SCHEMA, type Settings } from "@vybelog/harness/settings";
import { createMemo, createSignal, For, Show } from "solid-js";

import { useEnv } from "../env";
import { viewKey } from "../explorer/view";
import { type Action, useKeys } from "../keys";
import { ResourceEditor } from "./editor";
import { ResourcesBlock } from "./resources";

const RESOURCES = "Compute resources";
const TITLES = [...SCHEMA.map((s) => s.title), RESOURCES];

/** Below this many columns the section list is left out. */
const NARROW = 80;

export function SettingsScreen(props: { width: number; height: number; takesKeys?: () => boolean; onLeave(): void }) {
  const env = useEnv();
  const pal = env.palette;
  const [loaded, setLoaded] = createSignal(env.loadSettings());
  const [draft, setDraft] = createSignal<Settings>(structuredClone(loaded().settings));
  const [changes, setChanges] = createSignal<Record<string, unknown>>({});
  const [sec, setSec] = createSignal(0);
  const [at, setAt] = createSignal(0);
  // While a prompt or a confirmation is open, the keys are its.
  const [asking, setAsking] = createSignal(false);
  // The lock table being edited, as it was read when the edit began.
  const [editing, setEditing] = createSignal<ResourcesDto>();

  const edit = async () => {
    const r = await env.api.read<ResourcesDto>("/resources");
    if (!r.ok) return env.toast(`The table cannot be read: ${r.error}`, "error");
    setEditing(r.value);
  };

  const section = () => SCHEMA[sec()];
  const lines = createMemo((): Line[] => (section() ? linesOf(section()!) : []));
  const choices = createMemo(() => selectable(lines()));
  const line = () => lines()[choices()[at()] ?? -1];
  const valueOf = (f: Field): unknown => (draft()[section()!.key] as Record<string, unknown>)[f.key];
  const dirty = () => Object.keys(changes()).length;

  const set = (f: Field, value: unknown) => {
    const s = section()!.key;
    const dotted = `${s}.${f.key}`;
    setDraft((d) => ({ ...d, [s]: { ...(d[s] as object), [f.key]: value } }));
    const was = (loaded().settings[s] as Record<string, unknown>)[f.key];
    setChanges((c) => {
      const next = { ...c };
      if (JSON.stringify(was) === JSON.stringify(value)) delete next[dotted];
      else next[dotted] = value;
      return next;
    });
  };

  const change = async () => {
    const l = line();
    if (!l || l.kind === "label") return;
    const spec = l.field.spec;
    if (spec.type === "bool" || spec.type === "enum" || l.kind === "option") {
      set(l.field, pressed(spec, valueOf(l.field), l.kind === "option" ? l.option : undefined));
      return;
    }
    setAsking(true);
    try {
      const text = await env.prompt(l.field.label, String(valueOf(l.field) ?? ""), l.field.help);
      if (text === undefined) return;
      const value = typed(spec, text);
      const why = value === undefined ? "not a whole number" : invalid(spec, value);
      if (why) env.toast(`${l.field.label}: ${why}`, "error");
      else set(l.field, value);
    } finally {
      setAsking(false);
    }
  };

  const save = () => {
    if (!dirty()) {
      env.toast("Nothing to save", "info");
      return;
    }
    try {
      const path = env.saveSettings(changes());
      const again = env.loadSettings();
      setLoaded(again);
      setDraft(structuredClone(again.settings));
      setChanges({});
      env.toast(`Saved to ${path}. The agents' settings apply when opencode next starts.`, "success");
    } catch (err) {
      env.toast(`Not saved: ${String((err as Error)?.message ?? err)}`, "error");
    }
  };

  const leave = async () => {
    if (dirty()) {
      setAsking(true);
      const go = await env.confirm("Leave settings?", `${dirty()} unsaved change${dirty() === 1 ? "" : "s"} will be lost.`);
      setAsking(false);
      if (!go) return;
    }
    props.onLeave();
  };

  const toSection = (i: number) => {
    setSec((i + TITLES.length) % TITLES.length);
    setAt(0);
  };

  useKeys(
    env.keys,
    (a: Action) => {
      switch (a) {
        case "up":
          setAt((i) => Math.max(0, i - 1));
          return true;
        case "down":
          setAt((i) => Math.min(Math.max(0, choices().length - 1), i + 1));
          return true;
        case "left":
          toSection(sec() - 1);
          return true;
        case "right":
        case "mode":
          toSection(sec() + 1);
          return true;
        case "toggle":
        case "open":
          void change();
          return true;
        case "save":
          save();
          return true;
        case "back":
          void leave();
          return true;
        case "find":
          env.find();
          return true;
        case "edit":
          if (!section()) void edit();
          return true;
        default:
          return viewKey(env, a);
      }
    },
    () => (props.takesKeys?.() ?? true) && !asking() && !editing(),
  );

  const narrow = () => props.width < NARROW;
  const paneWidth = () => (narrow() ? props.width - 2 : props.width - 26);
  const labelWidth = 18;

  return (
    <box flexDirection="column" width={props.width} height={props.height} paddingLeft={1} paddingRight={1}>
      <box flexDirection="row" height={1}>
        <text fg={pal.text} attributes={TextAttributes.BOLD}>
          vybelog settings
        </text>
        <Show when={dirty()}>
          <text fg={pal.warning}> · {dirty()} unsaved</text>
        </Show>
      </box>
      <For each={loaded().problems}>
        {(p) => (
          <text fg={pal.warning} wrapMode="word">
            {p}; its default stands
          </text>
        )}
      </For>
      <box flexDirection="row" flexGrow={1} gap={2}>
        <Show when={!narrow()}>
          <box flexDirection="column" width={22}>
            <For each={TITLES}>
              {(t, i) => (
                <text fg={i() === sec() ? pal.accent : pal.muted} attributes={i() === sec() ? TextAttributes.BOLD : 0}>
                  {i() === sec() ? "› " : "  "}
                  {t}
                </text>
              )}
            </For>
          </box>
        </Show>
        <box flexDirection="column" width={paneWidth()}>
          <text fg={pal.accent} attributes={TextAttributes.BOLD}>
            {narrow() ? `‹ ${TITLES[sec()]} ›` : TITLES[sec()]}
          </text>
          <Show
            when={section()}
            fallback={
              <Show when={editing()} fallback={<ResourcesBlock width={paneWidth()} />}>
                <ResourceEditor table={editing()!} width={paneWidth()} height={props.height - 4} onDone={() => setEditing(undefined)} />
              </Show>
            }
          >
            <text fg={pal.faint} wrapMode="word">
              {section()!.help}
            </text>
            <For each={lines()}>
              {(l, i) => {
                const selected = () => choices()[at()] === i();
                const changed = () => `${section()!.key}.${l.field.key}` in changes();
                const fg = () => (selected() ? pal.selectedFg : pal.text);
                return (
                  <box flexDirection="row" height={1} backgroundColor={selected() ? pal.selectedBg : undefined}>
                    <Show when={l.kind === "option"} fallback={<text fg={fg()}>{cut(l.field.label, labelWidth).padEnd(labelWidth)}</text>}>
                      <text fg={fg()}>{`    [${(valueOf(l.field) as string[]).includes((l as { option: string }).option) ? "x" : " "}] `}</text>
                      <text fg={fg()}>{(l as { option: string }).option}</text>
                    </Show>
                    <Show when={l.kind === "field"}>
                      <text fg={selected() ? pal.selectedFg : valueOf(l.field) === "" ? pal.faint : pal.accent} wrapMode="none">
                        {cut(
                          valueOf(l.field) === "" && l.field.spec.type === "string"
                            ? (l.field.spec.placeholder ?? "")
                            : shown(l.field.spec, valueOf(l.field)),
                          paneWidth() - labelWidth - 3,
                        )}
                      </text>
                    </Show>
                    <Show when={l.kind !== "option" && changed()}>
                      <text fg={pal.warning}> •</text>
                    </Show>
                  </box>
                );
              }}
            </For>
            <Show when={line()}>
              <text fg={pal.faint} wrapMode="word">
                {line()!.field.help}
              </text>
            </Show>
          </Show>
        </box>
      </box>
      <text fg={pal.faint} wrapMode="none">
        {cut(
          section() ? "↑↓ key · ←→ section · space change · s save · esc back" : "e edit the table · ←→ section · esc back",
          props.width - 2,
        )}
      </text>
    </box>
  );
}
