// The pane (docs/09 §6): one pane, `vybelog`, opened by `/vybelog` and the
// band's button with the keys, so its hotkeys work at once. Esc hands the keys back
// to the prompt and leaves it open; `q` closes it. It draws the views (Inbox,
// Tracks, Owed, Machine), the finder, the explorer and settings, from what
// screens.ts put in $.state; a list's rows are Buttons, so the focused row is the
// selected one, and the focus hook keeps the detail beside it.

import type { EngineInterface, On } from "claude-code";
import { atom, read } from "claude-code";

import { begin, cancel, closeMenu, editAgain, editTable, mainAction, openMenu, setField, submit, unconfirm } from "./actions";
import { COLOR } from "./band";
import { ended } from "./live";
import {
  dropDraft,
  focusRow,
  loadView,
  openNode,
  PANE,
  saveDraft,
  search,
  setFocused,
  cycleLens,
  inspectEdge,
  markNode,
  setMode,
  showFind,
  showSettings,
  showView,
  stage,
  storyMode,
} from "./screens";
import type { NeighbourDto, NodeView, PathDto, ResourcesDto, StoryDto, TraversalDto } from "./shared/api";
import { type Entry, lines as sideLines, pathEntries, sides } from "./shared/model/explorer";
import { layout, type Run } from "./shared/model/map";
import { age, cut } from "./shared/model/text";
import { TITLES } from "./shared/model/views";
import { SCHEMA, type Settings } from "./shared/settings";
import { EMPTY_BAND, START_UI } from "./state";
import type { VybelogLine, VybelogTone } from "../types";

const band = atom({ plugin: "vybelog", key: "band" } as const, EMPTY_BAND, { shape: "band-1" });
const session = atom({ plugin: "vybelog", key: "session" } as const, null, { shape: "session-2" });
const config = atom({ plugin: "vybelog", key: "config" } as const, null, { shape: "config-1" });
const ui = atom({ plugin: "vybelog", key: "ui" } as const, START_UI, { shape: "ui-3" });
const page = atom({ plugin: "vybelog", key: "page" } as const, null, { shape: "page-1" });
const detail = atom({ plugin: "vybelog", key: "detail" } as const, null, { shape: "detail-1" });
const node = atom({ plugin: "vybelog", key: "node" } as const, null, { shape: "node-1" });
const found = atom({ plugin: "vybelog", key: "found" } as const, null, { shape: "found-1" });
const draft = atom({ plugin: "vybelog", key: "draft" } as const, {}, { shape: "draft-1" });
const resources = atom({ plugin: "vybelog", key: "resources" } as const, null, { shape: "resources-1" });
const form = atom({ plugin: "vybelog", key: "form" } as const, null, { shape: "form-1" });
const menu = atom({ plugin: "vybelog", key: "menu" } as const, null, { shape: "menu-1" });
const depth = atom({ plugin: "vybelog", key: "depth" } as const, null, { shape: "depth-1" });

export { PANE };

/** A node type's colour, as the transcript's theme can say it. */
const KIND: Record<string, VybelogTone> = {
  Claim: "text",
  Decision: "accent",
  Question: "warning",
  Measurement: "success",
  Experiment: "success",
  Artifact: "muted",
  Config: "muted",
  Run: "muted",
  Agent: "muted",
};
const kindColor = (t: string | undefined) => COLOR[KIND[t ?? ""] ?? "text"];

export async function openPane($: EngineInterface) {
  const u = await read($, ui);
  if (u.screen === "views") await loadView($);
  return $.ui.open({ id: PANE, title: "vybelog", focus: true });
}

export async function registerCommands($: EngineInterface): Promise<void> {
  await $.command.register({
    name: "vybelog",
    description: "vybelog: the views, the graph explorer and settings",
    argumentHint: "[node id]",
  });
  await $.command.register({ name: "vybelog-merge", description: "vybelog: merge a graph branch into main (advanced.branch_merge)" });
}

export function paneHooks(on: On) {
  on("command.run", { command: "vybelog" }, async ($, e) => {
    const id = e.args.trim();
    if (id) {
      await openNode($, id);
      await $.ui.open({ id: PANE, title: "vybelog", focus: true });
      return { text: `vybelog opened at ${id}.` };
    }
    // `/vybelog` opens the views (docs/08 §7.4); the band's button returns to where the pane was.
    await showView($, (await read($, ui)).view);
    await $.ui.open({ id: PANE, title: "vybelog", focus: true });
    return { text: "vybelog opened." };
  });

  on("command.run", { command: "vybelog-merge" }, async ($) => {
    const c = await read($, config);
    if (!(c?.settings as unknown as Settings | undefined)?.advanced.branch_merge) return { text: "Merging a branch is off: advanced.branch_merge in /vybelog settings." };
    await begin($, { key: "merge", title: "Merge a branch into main", action: "merge", ref: {} });
    await $.ui.open({ id: PANE, title: "vybelog", focus: true });
    return { text: "vybelog: choose the branch to merge." };
  });

  // The focused row is the selected one: the detail follows the ring.
  on("ui.focus", { component: "Pane", requestId: PANE }, async ($, e, next) => {
    if (e.element?.startsWith("row:")) await focusRow($, e.element.slice(4)).catch(ended);
    // An edge (for the inspector and void), and a node on the Map (drawn as the one selected).
    else if (e.element?.startsWith("nb:") || e.element?.startsWith("map:")) await setFocused($, e.element).catch(ended);
    return next(e);
  });

  on("ui.render", { component: "Pane", requestId: PANE }, async ($, e) => {
    if (e.surface === "mobile") {
      const { Text } = $.ui.resolve(e);
      return <Text>vybelog's pane needs a keyboard: open it in a terminal or the desktop app.</Text>;
    }
    const { Box, Text, Button, Input } = $.ui.resolve(e);
    const width = Math.max(20, (e.props as { bodyColumns?: number }).bodyColumns ?? 80);
    const rows = (e.props as { scroll?: { bodyRows?: number } }).scroll?.bodyRows ?? e.viewport?.rows ?? 40;
    const u = await read($, ui);
    const s = await read($, session);
    const b = await read($, band);
    const c = await read($, config);
    const settings = c?.settings as unknown as Settings | undefined;

    const text = (l: VybelogLine) => (
      <Text color={l.color ? COLOR[l.color] : undefined} bold={l.bold} dimColor={l.dim}>
        {l.text}
      </Text>
    );
    const go = (work: Promise<unknown>) => void work.catch(ended);
    const f = await read($, form);
    const mn = await read($, menu);

    const header = (
      <Box flexDirection="column">
        <Box flexDirection="row" gap={1} flexWrap="wrap">
          {(["inbox", "tracks", "owed", "machine"] as const).map((v, i) => (
            <Button
              key={`view:${v}`}
              plain
              hotkey={String(i + 1)}
              label={TITLES[v]}
              variant={u.screen === "views" && u.view === v ? "primary" : undefined}
              onPress={() => go(showView($, v))}
            />
          ))}
          <Button key="find" plain hotkey="f" label="find" variant={u.screen === "find" ? "primary" : undefined} onPress={() => go(showFind($))} />
          <Button key="settings" plain hotkey="s" label="settings" variant={u.screen === "settings" ? "primary" : undefined} onPress={() => go(showSettings($))} />
          <Button key="close" plain hotkey="q" label="close" onPress={() => go($.ui.close({ id: PANE }))} />
        </Box>
        {!f && !mn && (u.screen === "views" || u.screen === "explore") ? (
          <Box flexDirection="row" gap={1}>
            {u.screen === "views" ? <Button key="act" plain hotkey="a" label="act" onPress={() => go(mainAction($))} /> : null}
            <Button key="actions" plain hotkey="x" label="actions" onPress={() => go(openMenu($))} />
          </Box>
        ) : null}
        <Text dimColor>
          {cut(
            [
              b.health === "up" ? "●" : b.health === "slow" ? "◔ slow" : b.health === "graph-down" ? "● graph down" : b.health === "down" ? "○ down" : "○",
              s?.project ? `project ${s.project}` : "every project",
              s?.agent,
            ]
              .filter(Boolean)
              .join(" · "),
            width,
          )}
        </Text>
      </Box>
    );

    // ---- the views ----
    const views = async () => {
      const p = await read($, page);
      const d = await read($, detail);
      if (!p || p.view !== u.view) return <Text dimColor>reading…</Text>;
      if (p.error) return <Text color="warning">{p.error}</Text>;
      const rows = p.rows.filter((r) => !r.heading).length;
      return (
        <Box flexDirection="column">
          {rows === 0 ? <Text dimColor>Nothing here.</Text> : null}
          {p.rows.map((r) =>
            r.heading ? (
              <Text bold color={COLOR.accent}>
                {cut(r.text, width)}
              </Text>
            ) : (
              <Button key={`row:${r.key}`} plain onPress={() => (r.id ? go(openNode($, r.id)) : undefined)}>
                <Text color={kindColor(r.nodeType)}>{r.kind}</Text> {cut([r.id, r.age, r.author, r.text].filter(Boolean).join(" "), width - r.kind.length - 2)}
                {r.mark ? <Text dimColor> {r.mark.text}</Text> : null}
              </Button>
            ),
          )}
          {p.more ? <Button key="next" plain hotkey="n" label="next page" onPress={() => go(loadView($, p.cursor ?? undefined))} /> : null}
          {d ? (
            <Box flexDirection="column" marginTop={1} borderStyle="single" paddingX={1}>
              {d.lines.map(text)}
            </Box>
          ) : null}
        </Box>
      );
    };

    // ---- the explorer ----
    const explore = async () => {
      const n = await read($, node);
      const crumbs = [...u.back.slice(-3), u.current ?? ""].filter(Boolean).join(" › ");
      const id = u.current ?? "";
      const modeKey = (key: string, hotkey: string, label: string, mode: typeof u.mode) => (
        <Button key={key} plain hotkey={hotkey} label={label} variant={u.mode === mode ? "primary" : undefined} onPress={() => go(setMode($, mode))} />
      );
      const nav = (
        <Box flexDirection="column">
          <Box flexDirection="row" gap={1} flexWrap="wrap">
            {/* In a mode, `b` leaves it for Focus; in Focus, it goes back. */}
            <Button
              key="back"
              plain
              hotkey="b"
              label="back"
              onPress={() => go(u.mode === "focus" ? openNode($, undefined, "back") : setMode($, "focus"))}
            />
            {modeKey("lineage", "l", "lineage", "lineage")}
            {modeKey("map", "g", "map", "map")}
            {modeKey("impact", "i", "impact", "impact")}
            <Button key="mark" plain hotkey="k" label="mark" onPress={() => go(markNode($))} />
            {modeKey("path", "p", "path", "path")}
            <Button key="story" plain hotkey="t" label="story" variant={u.mode === "story" ? "primary" : undefined} onPress={() => go(storyMode($))} />
            <Button key="lens" plain hotkey="n" label={`lens ${u.lens}`} onPress={() => go(cycleLens($))} />
            <Button key="edge" plain hotkey="e" label="edge" onPress={() => go(inspectEdge($))} />
            <Button
              key="copy"
              plain
              hotkey="y"
              label="copy"
              onPress={() => go($.ui.copy({ text: `vybelog:${id}`, surface: e.surface }).then((r) => $.ui.toast(r.isCopied ? `vybelog: copied vybelog:${id}` : `vybelog: not copied: ${r.reason}`)))}
            />
            <Button
              key="prompt"
              plain
              hotkey="r"
              label="to prompt"
              onPress={() => go($.prompt.fill({ text: `vybelog:${id} `, mode: "insert" }).then(() => $.ui.toast(`vybelog: vybelog:${id} is in the prompt; Esc to write there`)))}
            />
          </Box>
          <Text dimColor>{cut(`${crumbs}${u.mark ? ` · ◆ marked ${u.mark}` : ""}`, width)}</Text>
        </Box>
      );
      if (!n || n.id !== u.current) {
        return (
          <Box flexDirection="column">
            {nav}
            <Text dimColor>reading…</Text>
          </Box>
        );
      }
      if (!n.view) {
        return (
          <Box flexDirection="column">
            {nav}
            <Text color="warning">{n.error ?? "not found"}</Text>
          </Box>
        );
      }
      const view = n.view as unknown as NodeView;
      const v = view.node;
      const state = v.state.join("; ");
      const head = (
        <Box flexDirection="column" marginBottom={1}>
          <Text bold color={kindColor(v.node_type)}>
            {cut(`${v.node_type} ${v.id}${state ? ` · ${state}` : ""}`, width)}
          </Text>
          <Text>{v.label}</Text>
          {v.detail.map((x) => (
            <Text dimColor>{cut(x, width)}</Text>
          ))}
          {view.tracks.length ? <Text dimColor>{cut(`track ${view.tracks.join(", ")}`, width)}</Text> : null}
        </Box>
      );
      if (u.mode === "lineage") {
        const entries = (n.lineage ?? []) as unknown as Entry[];
        return (
          <Box flexDirection="column">
            {nav}
            {head}
            <Text bold>Lineage</Text>
            {entries.length <= 1 ? <Text dimColor>Nothing replaced it, and it replaced nothing.</Text> : null}
            {entries.length > 1
              ? entries.map((x, i) =>
                  x.kind === "edge" ? (
                    <Text dimColor strikethrough={x.voided.length > 0}>
                      {cut(`│ ${x.etype}${x.reason ? `: ${x.reason}` : ""}${x.voided.length ? ` (voided: ${x.voided[0]!.reason})` : ""}`, width)}
                    </Text>
                  ) : (
                    <Button key={`lin:${i}:${x.id}`} plain onPress={() => go(openNode($, x.id))}>
                      {x.focus ? "◉ " : "● "}
                      {cut(`${x.id} ${x.text ?? ""}`, width - 3)}
                    </Button>
                  ),
                )
              : null}
          </Box>
        );
      }
      if (u.mode !== "focus") {
        const d = await read($, depth);
        const frame = (...body: JSX.Element[]) => (
          <Box flexDirection="column">
            {nav}
            {head}
            {...body}
          </Box>
        );
        if (!d || d.id !== id || d.mode !== u.mode) return frame(<Text dimColor>reading…</Text>);
        if (!d.data) return frame(<Text color="warning">{d.error ?? "nothing read"}</Text>);
        if (u.mode === "map") {
          const t = d.data as unknown as TraversalDto;
          const selected = u.focused?.startsWith("map:") ? u.focused.slice(4) : undefined;
          const m = layout(t, id, width, Math.min(18, Math.max(8, rows - 16)), selected);
          const style = (r: Run) =>
            r.style === "edge" ? { color: COLOR.muted } : r.style === "focus" ? { color: COLOR.accent, bold: true } : r.style === "selected" ? { inverse: true, bold: true } : { color: kindColor(r.nodeType) };
          return frame(
            <Text dimColor>
              {cut(`${m.placed.length} of ${m.total} nodes${m.cut ? ", the nearest" : ""}, ${t.depth} hops out · older ← → newer${t.timed_out ? " · cut by its time limit" : ""}`, width)}
            </Text>,
            <Box flexDirection="column">
              {m.rows.map((row) => (
                <Box flexDirection="row">
                  {row.map((r) => (
                    <Text {...style(r)}>{r.text}</Text>
                  ))}
                </Box>
              ))}
            </Box>,
            <Box flexDirection="column" marginTop={1}>
              {m.placed.map((p) => (
                <Button key={`map:${p.id}`} plain onPress={() => go(openNode($, p.id))}>
                  <Text color={kindColor(p.nodeType)}>{p.id}</Text> {cut(p.label, width - p.id.length - 2)}
                </Button>
              ))}
            </Box>,
          );
        }
        if (u.mode === "impact") {
          const t = d.data as unknown as TraversalDto;
          const rest = t.nodes.filter((x) => x.depth > 0);
          return frame(
            <Text dimColor>
              {rest.length === 0
                ? "Nothing rests on it: nothing it supports or answers, and nothing derived from it."
                : `${rest.length} node${rest.length === 1 ? " rests" : "s rest"} on it, within ${t.depth}${t.cut ? `; the nearest ${t.nodes.length - 1} of ${t.reached - 1}` : ""}.`}
            </Text>,
            ...rest.map((x) => (
              <Button key={`imp:${x.id}`} plain onPress={() => go(openNode($, x.id))}>
                {`${"  ".repeat(x.depth - 1)}${x.depth} `}
                <Text color={kindColor(x.node_type)}>{x.id}</Text> {cut(x.label, width - x.id.length - 2 * x.depth - 3)}
              </Button>
            )),
          );
        }
        if (u.mode === "path") {
          const p = d.data as unknown as PathDto;
          if (!p.found) return frame(<Text dimColor>{`No path from ${u.mark} within ${p.max_depth} steps${p.timed_out ? " (cut by its time limit)" : ""}.`}</Text>);
          return frame(
            <Text bold>{`From ◆ ${u.mark}`}</Text>,
            ...pathEntries(p).map((x, i) =>
              x.kind === "edge" ? (
                <Text dimColor>{`│ ${x.etype}`}</Text>
              ) : (
                <Button key={`path:${i}:${x.id}`} plain onPress={() => go(openNode($, x.id))}>
                  {x.focus ? "◉ " : "● "}
                  {cut(`${x.id} ${x.text ?? ""}`, width - 3)}
                </Button>
              ),
            ),
          );
        }
        const st = d.data as unknown as StoryDto;
        const now = await $.clock.now();
        return frame(
          <Text bold>{`Story of ${st.track}: ${st.items.length}${st.more ? "+" : ""} steps, oldest first`}</Text>,
          ...st.items.map((x) => (
            <Button key={`story:${x.id}`} plain onPress={() => go(openNode($, x.id))}>
              <Text color={x.mark ? COLOR.accent : COLOR.muted}>{(x.mark ?? x.node_type.toLowerCase()).padEnd(10)}</Text>
              {`${age(x.written, now).padStart(4)} `}
              <Text color={kindColor(x.node_type)}>{x.id}</Text> {cut(x.label, width - x.id.length - 17)}
            </Button>
          )),
        );
      }
      const both = sides(view, settings?.advanced.voided_edges ?? false, u.lens);
      const side = (name: "in" | "out", label: string) => {
        const ls = sideLines(both[name]);
        return (
          <Box flexDirection="column">
            <Text bold>{`${label} (${both[name].rows.length})`}</Text>
            {ls.length === 0 ? <Text dimColor>none</Text> : null}
            {ls.map((l) =>
              l.kind === "head" ? (
                <Text dimColor>{`${l.group.folded ? "▸ " : ""}${l.group.etype} (${l.group.count})`}</Text>
              ) : l.kind === "more" ? (
                <Text dimColor>{`  +${l.group.notShown} not shown`}</Text>
              ) : (
                <Button key={`nb:${name}:${l.index}`} plain onPress={() => go(openNode($, (l.row as NeighbourDto).other.id))}>
                  {"  "}
                  <Text color={kindColor(l.row.other.node_type)} strikethrough={!!l.row.voided}>
                    {l.row.other.id}
                  </Text>{" "}
                  {cut(l.row.other.label, width - l.row.other.id.length - 4)}
                </Button>
              ),
            )}
          </Box>
        );
      };
      return (
        <Box flexDirection="column">
          {nav}
          {head}
          {side("in", "← in")}
          {side("out", "out →")}
        </Box>
      );
    };

    // ---- the finder ----
    const finder = async () => {
      const f = await read($, found);
      const hits = f && f.query === u.query ? f.hits : [];
      return (
        <Box flexDirection="column">
          <Input
            key="query"
            label="find"
            placeholder="an id, the start of one, OW-12, or words"
            value={u.query}
            autoFocus
            onInput={(v: string) => go(search($, v))}
            onSubmit={(v: string) => go(search($, v))}
          />
          <Text dimColor>{s?.project ? `in project ${s.project}` : "in every project"}</Text>
          {f?.error ? <Text color="warning">{f.error}</Text> : null}
          {f && f.query === u.query && !f.error && hits.length === 0 && u.query.trim() ? <Text dimColor>Nothing found.</Text> : null}
          {hits.map((x) => (
            <Button key={`hit:${x.id}`} plain onPress={() => go(openNode($, x.id))}>
              <Text color={kindColor(x.nodeType)}>{x.id}</Text> {cut(x.text, width - x.id.length - 2)}
            </Button>
          ))}
          {f?.more ? <Text dimColor>more were found than are shown: add words</Text> : null}
        </Box>
      );
    };

    // ---- settings ----
    const settingsScreen = async () => {
      const d = await read($, draft);
      if (!c || !settings) return <Text dimColor>reading…</Text>;
      const valueOf = (sk: string, fk: string) => {
        const key = `${sk}.${fk}`;
        return key in d ? d[key] : (settings[sk as keyof Settings] as unknown as Record<string, unknown>)[fk];
      };
      const changed = Object.keys(d).length;
      return (
        <Box flexDirection="column">
          <Text dimColor>{cut(c.path, width)}</Text>
          {c.problems.map((p) => (
            <Text color="warning">{p}</Text>
          ))}
          <Box flexDirection="row" gap={1}>
            <Button key="write" plain hotkey="w" label={changed ? `write ${changed} change${changed === 1 ? "" : "s"}` : "write"} onPress={() => go(saveDraft($))} />
            {changed ? <Button key="discard" plain hotkey="c" label="discard" onPress={() => go(dropDraft($))} /> : null}
            <Button key="resources" plain hotkey="r" label="compute resources" onPress={() => go(showSettings($, "resources"))} />
          </Box>
          {SCHEMA.map((sec) => (
            <Box flexDirection="column" marginTop={1}>
              <Text bold>{sec.title}</Text>
              <Text dimColor>{cut(sec.help, width)}</Text>
              {sec.fields.map((f) => {
                const key = `${sec.key}.${f.key}`;
                const value = valueOf(sec.key, f.key);
                const star = key in d ? " *" : "";
                const spec = f.spec;
                if (spec.type === "bool") {
                  return <Button key={`set:${key}`} plain label={`${f.label}: ${value ? "on" : "off"}${star}`} onPress={() => go(stage($, key, !value))} />;
                }
                if (spec.type === "enum") {
                  const nextOpt = spec.options[(spec.options.indexOf(String(value)) + 1) % spec.options.length];
                  return <Button key={`set:${key}`} plain label={`${f.label}: ${String(value)}${star}`} onPress={() => go(stage($, key, nextOpt))} />;
                }
                if (spec.type === "set") {
                  const chosen = (value as string[]) ?? [];
                  return (
                    <Box flexDirection="column">
                      <Text>{`${f.label}${star}`}</Text>
                      {spec.options.map((o) => (
                        <Button
                          key={`set:${key}:${o}`}
                          plain
                          label={`  [${chosen.includes(o) ? "x" : " "}] ${o}`}
                          onPress={() => go(stage($, key, chosen.includes(o) ? chosen.filter((x) => x !== o) : spec.options.filter((x) => x === o || chosen.includes(x))))}
                        />
                      ))}
                    </Box>
                  );
                }
                return (
                  <Input
                    key={`in:${key}`}
                    label={`${f.label}${star}`}
                    value={String(value ?? "")}
                    placeholder={spec.type === "string" ? spec.placeholder : undefined}
                    onSubmit={(v: string) => {
                      if (spec.type !== "int") go(stage($, key, v));
                      else if (Number.isInteger(Number(v)) && Number(v) >= spec.min && Number(v) <= spec.max) go(stage($, key, Number(v)));
                      else $.ui.toast(`vybelog: ${f.label} is a whole number from ${spec.min} to ${spec.max}`);
                    }}
                  />
                );
              })}
            </Box>
          ))}
        </Box>
      );
    };

    // ---- compute resources (docs/08 §7.6) ----
    const resourcesScreen = async () => {
      const r = await read($, resources);
      return (
        <Box flexDirection="column">
          <Box flexDirection="row" gap={1}>
            <Button key="general" plain hotkey="g" label="settings" onPress={() => go(showSettings($, "general"))} />
            <Button key="edit" plain hotkey="e" label="edit the table" onPress={() => go(editTable($))} />
            <Text bold>Compute resources</Text>
          </Box>
          {!r ? <Text dimColor>reading the lock table…</Text> : null}
          {r?.error ? <Text color="warning">{r.error}</Text> : null}
          {r?.table ? resourcesLines(r.table as unknown as ResourcesDto, width).map(text) : null}
        </Box>
      );
    };

    // ---- a menu of actions, and a write being made ----
    const menuView = () => (
      <Box flexDirection="column">
        <Text bold>{`Actions on ${mn!.title}`}</Text>
        {mn!.items.map((it, i) => (
          <Button key={`menu:${it.key}`} plain autoFocus={i === 0 ? true : undefined} label={it.title} onPress={() => go(begin($, it))} />
        ))}
        <Button key="cancel" plain hotkey="c" label="cancel" onPress={() => go(closeMenu($))} />
      </Box>
    );
    const formView = () => {
      const x = f!;
      return (
        <Box flexDirection="column">
          <Text bold>{cut(x.title, width)}</Text>
          {x.note.map(text)}
          {x.review ? x.review.lines.map(text) : null}
          {x.confirm ? (
            <Box flexDirection="column" borderStyle="round" paddingX={1}>
              <Text bold>Write to the graph?</Text>
              <Text>{x.confirm}</Text>
              <Box flexDirection="row" gap={1}>
                <Button key="yes" plain hotkey="y" variant="primary" label="yes, write it" onPress={() => go(submit($))} />
                <Button key="no" plain hotkey="n" label="no" onPress={() => go(unconfirm($))} />
              </Box>
            </Box>
          ) : (
            <Box flexDirection="column">
              {(x.review ? x.fields.filter((fl) => fl.key !== "text") : x.fields).map((fl, i) => (
                <Box flexDirection="column">
                  <Input
                    key={`field:${fl.key}`}
                    label={`${fl.label}${fl.required ? "" : " (optional)"}`}
                    placeholder={fl.help}
                    value={fl.value}
                    rows={fl.rows}
                    autoFocus={i === 0 ? true : undefined}
                    onInput={(v: string) => go(setField($, fl.key, v))}
                    onSubmit={(v: string) => go(setField($, fl.key, v))}
                  />
                </Box>
              ))}
              <Box flexDirection="row" gap={1}>
                {x.action === "inspect" ? null : <Button
                  key="write"
                  plain
                  hotkey="w"
                  variant="primary"
                  label={x.action === "table" && !x.review ? "check" : x.action === "release" || x.action === "break" ? x.title.split(" ")[0]!.toLowerCase() : "write"}
                  onPress={() => go(submit($))}
                />}
                {x.review ? <Button key="again" plain hotkey="e" label="edit again" onPress={() => go(editAgain($))} /> : null}
                <Button key="cancel" plain hotkey="c" label="cancel" onPress={() => go(cancel($))} />
              </Box>
            </Box>
          )}
        </Box>
      );
    };

    const body = f
      ? formView()
      : mn
        ? menuView()
        : u.screen === "explore"
          ? await explore()
          : u.screen === "find"
            ? await finder()
            : u.screen === "settings"
              ? u.part === "resources"
                ? await resourcesScreen()
                : await settingsScreen()
              : await views();
    return (
      <Box flexDirection="column">
        {header}
        {body}
      </Box>
    );
  });
}

/** The lock table, read-only (docs/08 §7.6): each resource, the CPU pool and the heat gate. */
export function resourcesLines(r: ResourcesDto, width: number): VybelogLine[] {
  const out: VybelogLine[] = [{ text: cut(`${r.path} · hash ${r.hash.slice(0, 12)}`, width), dim: true }];
  if (r.problem) out.push({ text: `The file does not parse, so every lock request fails: ${r.problem}`, color: "error" });
  const nameWidth = Math.max(8, ...r.resources.map((x) => x.name.length));
  out.push({ text: `${"name".padEnd(nameWidth)}  held          free  queued  holders`, bold: true });
  for (const x of r.resources) {
    const held = `${x.held} of ${x.capacity}${x.unit ? ` ${x.unit}` : ""}`.padEnd(14);
    out.push({
      text: cut(`${x.name.padEnd(nameWidth)}  ${held}${String(x.free).padEnd(6)}${String(x.queued).padEnd(8)}${x.holders.join(", ")}`, width),
      color: x.over > 0 ? "error" : x.queued > 0 ? "warning" : undefined,
    });
  }
  if (r.cpu) {
    const ranges = (xs: number[]) => (xs.length ? `${Math.min(...xs)}-${Math.max(...xs)} (${xs.length})` : "none");
    out.push({ text: cut(`cpu pool ${ranges(r.cpu.pool)} · reserved ${ranges(r.cpu.reserved)}`, width) });
    const gate = r.cpu.max_temp_c;
    const now = r.cpu.temp_c != null ? `${Math.round(r.cpu.temp_c)} °C` : "unknown";
    if (gate > 0) {
      out.push({ text: `heat gate: no new grant at ${gate} °C or more · package now ${now}`, color: r.cpu.temp_c != null && r.cpu.temp_c >= gate ? "warning" : undefined, dim: true });
    }
  }
  for (const d of r.described) out.push({ text: cut(d, width), dim: true });
  return out;
}
