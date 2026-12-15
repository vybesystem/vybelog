// The writes a person makes from the interface (docs/08 §4.3, §7.3), each from
// where it belongs: a row's main action on `a`, every action of a row or of the
// node the explorer shows on `x`. Each asks for what it needs, then writes
// through write(), which confirms, attributes and reports.

import type { BranchDto, BrokenDto, NeighbourDto, NodeView, ReleasedDto, TraversalDto } from "@vybelog/harness/api";
import { cut } from "@vybelog/harness/model/text";
import type { Row, ViewName } from "@vybelog/harness/model/views";

import type { Env } from "./env";
import { ask, CLIENT, write } from "./write";

export interface Action {
  title: string;
  run(): Promise<void>;
}

const answer = (env: Env, question: string, text: string): Action => ({
  title: "Answer the question",
  run: async () => {
    const said = await ask(env, "Answer", text);
    if (!said) return;
    const rationale = await ask(env, "Why", "The reason the answer holds");
    if (!rationale) return;
    await write(env, "/answers", { question, text: said, rationale }, `Answer to ${question}`);
  },
});

const directive = (env: Env, track: string): Action => ({
  title: `Write a directive to ${track}`,
  run: async () => {
    const text = await ask(env, `Directive to ${track}`, "Shown to the track's agents on their calls until their next handoff");
    if (!text) return;
    const rationale = await ask(env, "Why", "The reason for the directive");
    if (!rationale) return;
    await write(env, "/directives", { track, text, rationale }, `Directive to ${track}`);
  },
});

const owed = (env: Env, item: string): Action[] => [
  {
    title: `Take ${item} on a track`,
    run: async () => {
      const track = await ask(env, `Which track takes ${item}?`, "Its standing brief takes the item", env.settings().scope.track);
      if (track) await write(env, `/owed/${item}/take`, { track }, `${item} taken by ${track}`);
    },
  },
  {
    title: `Mark ${item} done`,
    run: async () => {
      const note = await ask(env, `What did ${item}?`, "A line saying what was done");
      if (!note) return;
      const claim = await ask(env, "A claim that records it", "Its id, or leave it empty to write one");
      await write(env, `/owed/${item}/done`, { note, claim }, `${item} done`);
    },
  },
  {
    title: `Close ${item} without a build`,
    run: async () => {
      const reason = await ask(env, `Why is ${item} closed?`, "Recorded as a decision that retracts it");
      if (reason) await write(env, `/owed/${item}/close`, { reason }, `${item} closed`);
    },
  },
];

const locks = (env: Env, holder: string, name: string, text: string): Action[] => {
  const out: Action[] = [
    {
      title: `Release ${name}`,
      run: async () => {
        if (!(await env.confirm(`Release ${name}?`, text))) return;
        const r = await env.api.write<ReleasedDto>("POST", "/locks/release", { holder }, { person: env.person(), client: CLIENT });
        if (!r.ok) return env.toast(`Not released: ${r.error}`, "error");
        env.toast(r.value.released.length ? `Released ${r.value.released.join("; ")}` : "Nothing matched: it had ended", "success");
        env.live.bump();
      },
    },
  ];
  // Cutting off another's holding is for when it is stuck; the setting offers it.
  if (env.settings().advanced.lock_break)
    out.push({
      title: `Break ${name}`,
      run: async () => {
        const who = { person: env.person(), client: CLIENT };
        const dry = await env.api.write<BrokenDto>("POST", "/locks/break", { name }, who);
        if (!dry.ok) return env.toast(`Not broken: ${dry.error}`, "error");
        if (!dry.value.refused) {
          env.toast(dry.value.lines.join("; "), "info");
          return env.live.bump();
        }
        if (!(await env.confirm(`Cut off the holders of ${name}?`, dry.value.lines.join("\n")))) return;
        const done = await env.api.write<BrokenDto>("POST", "/locks/break", { name, force: true }, who);
        if (!done.ok) return env.toast(`Not broken: ${done.error}`, "error");
        env.toast(done.value.lines.join("; "), done.value.left_alone ? "warning" : "success");
        env.live.bump();
      },
    });
  return out;
};

/** Every action of a view's row; the first is its main one, when it has one. */
export function rowActions(env: Env, _view: ViewName, row: Row): Action[] {
  const r = row.ref ?? {};
  const out: Action[] = [];
  if (r.question) out.push(answer(env, r.question, row.text));
  if (r.track) out.push(directive(env, r.track));
  if (r.item) out.push(...owed(env, r.item));
  if (r.holder && r.name && row.action === "release") out.push(...locks(env, r.holder, r.name, `${row.author}: ${row.text}`));
  return out;
}

/** What `a` does to a row: its main action, if it has one. */
export function mainAction(env: Env, view: ViewName, row: Row): Action | undefined {
  return row.action ? rowActions(env, view, row)[0] : undefined;
}

/** The edge types a person may assert from the interface: `link`'s, less provenance. */
export const EDGES = [
  "supersedes",
  "retracts",
  "contradicts",
  "caveated-by",
  "measured-by",
  "derived-from",
  "yields",
  "answers",
  "supports",
  "tests",
  "takes",
  "waits-on",
] as const;
const NEEDS_REASON = new Set(["supersedes", "retracts", "contradicts"]);

/**
 * What rests on `id`, offered before it is superseded or retracted (docs/08
 * §7.2): true to go on, as when nothing does.
 */
async function goOn(env: Env, id: string): Promise<boolean> {
  const r = await env.api.read<TraversalDto>(`/nodes/${encodeURIComponent(id)}/impact`, { project: env.project() });
  const rest = r.ok ? r.value.nodes.filter((x) => x.depth > 0) : [];
  if (rest.length === 0) return true;
  const named = rest.slice(0, 8).map((x) => `${x.id} ${cut(x.label, 60)}`);
  if (rest.length > 8) named.push(`… and ${rest.length - 8} more`);
  return env.confirm(
    `${rest.length} node${rest.length === 1 ? " rests" : "s rest"} on ${id}`,
    `${named.join("\n")}\n\nThey stay as they are, resting on what is replaced. Go on?`,
  );
}

/** The writes on the node the explorer shows, and on its selected edge. */
export function nodeActions(env: Env, view: NodeView, edge: NeighbourDto | undefined): Action[] {
  const n = view.node;
  const config = view.groups.find((g) => g.etype === "under-config" && g.direction === "out")?.items[0]?.other.id;
  const out: Action[] = [];
  if (n.node_type === "Claim" || n.node_type === "Decision")
    out.push(
      {
        title: "Supersede it with a new belief",
        run: async () => {
          if (!(await goOn(env, n.id))) return;
          const text = await ask(env, "The new belief", n.label);
          if (!text) return;
          const reason = await ask(env, "Why it replaces this one");
          if (!reason) return;
          const link = { edge: "supersedes", to: n.id, reason };
          const body =
            n.node_type === "Decision"
              ? { kind: "decision", text, rationale: reason, links: [link] }
              : { kind: "claim", text, config_id: config, links: [link] };
          await write(env, "/nodes", body, `${n.id} superseded`);
        },
      },
      {
        title: "Retract it",
        run: async () => {
          if (!(await goOn(env, n.id))) return;
          const reason = await ask(env, `Why is ${n.id} withdrawn?`, "Recorded as a decision that retracts it");
          if (!reason) return;
          await write(
            env,
            "/nodes",
            { kind: "decision", text: `${n.id} retracted`, rationale: reason, links: [{ edge: "retracts", to: n.id, reason }] },
            `${n.id} retracted`,
          );
        },
      },
    );
  out.push({
    title: "Link it to another node",
    run: async () => {
      const etype = await env.choose(
        `An edge from ${n.id}`,
        EDGES.map((e) => ({ title: e, value: e })),
      );
      if (!etype) return;
      const to = await ask(env, `${n.id} ${etype} …`, "A node id, or OW-<n>");
      if (!to) return;
      const reason = await ask(env, "Why", NEEDS_REASON.has(etype) ? "Required for this edge" : "Optional");
      if (NEEDS_REASON.has(etype) && !reason) return;
      await write(env, "/links", { edge: etype, from: n.id, to, reason }, `${n.id} ${etype} ${to}`);
    },
  });
  if (edge && !edge.voided) {
    const [from, to] = edge.direction === "out" ? [n.id, edge.other.id] : [edge.other.id, n.id];
    out.push({
      title: `Void the edge ${from} ${edge.etype} ${to}`,
      run: async () => {
        const reason = await ask(env, "Why was it asserted by mistake?", "The edge stays in history, marked void");
        if (!reason) return;
        await write(env, "/links", { edge: edge.etype, from, to, void: true, reason }, `${from} ${edge.etype} ${to} voided`);
      },
    });
  }
  return out;
}

/** A branch's writes merged into main, when the settings offer it. */
export async function mergeBranch(env: Env): Promise<void> {
  const r = await env.api.read<BranchDto[]>("/branches");
  if (!r.ok) return env.toast(r.error, "error");
  if (r.value.length === 0) return env.toast("No branch to merge", "info");
  const name = await env.choose(
    "Merge a branch into main",
    r.value.map((b) => ({ title: b.name, value: b.name, description: b.ahead != null ? `${b.ahead} ahead` : undefined })),
  );
  if (name) await write(env, `/branches/${encodeURIComponent(name)}/merge`, {}, `${name} merged into main`);
}
