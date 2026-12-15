/** @jsxImportSource @opentui/solid */
// The interface's components (docs/08 §7), rendered with OpenTUI's testRender
// against a fake API: what each shows, and what each key does.

import { afterEach, describe, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import type { HistoryStepDto, NeighbourDto, NodeDto, NodeView, Page, ResourcesDto, StatusDto } from "@vybelog/harness/api";
import { loadSettings, saveSettings } from "@vybelog/harness/settings-file";
import { Explorer } from "../../src/tui/explorer/state";
import { ExplorerView } from "../../src/tui/explorer/view";
import { Finder } from "../../src/tui/finder/finder";
import { SettingsScreen } from "../../src/tui/settings/screen";
import { Sidebar } from "../../src/tui/sidebar";
import { StatusItem } from "../../src/tui/status";
import { fakeApi, makeEnv, type Reply, show } from "./render";

let cleanup: (() => void)[] = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
});
async function render(...args: Parameters<typeof show>) {
  const s = await show(...args);
  cleanup.push(s.done);
  return s;
}

const FOCUS = "clm-f0c050000001";
const NEW = "clm-0e0000000002";
const OLD = (i: number) => `clm-01d0000000${String(i).padStart(2, "0")}`;
const DEC = "dec-dec000000003";
const ASK = "qst-a5c000000004";

const brief = (id: string, label: string, node_type = "Claim", state: string[] = []): NodeDto => ({ id, label, node_type, state, detail: [] });
const nb = (etype: string, direction: string, other: NodeDto, extra: Partial<NeighbourDto> = {}): NeighbourDto => ({ etype, direction, other, ...extra });

function viewOf(id: string): NodeView {
  if (id === FOCUS)
    return {
      at: "c1",
      more_available: false,
      withheld: [], tracks: [],
      node: { ...brief(FOCUS, "the stub listens on 9200"), state: ["finding, active; n=3"], detail: ["method: probe"] },
      groups: [
        {
          etype: "supersedes",
          direction: "out",
          count: 23,
          items: Array.from({ length: 20 }, (_, i) => nb("supersedes", "out", brief(OLD(i), `old port ${i}`, "Claim", ["finding, superseded"]))),
        },
        { etype: "supports", direction: "out", count: 1, items: [nb("supports", "out", brief(DEC, "use 9200", "Decision"))] },
        { etype: "answers", direction: "in", count: 1, items: [nb("answers", "in", brief(ASK, "which port?", "Question"))] },
      ],
    };
  return { at: "c1", more_available: false, withheld: [], tracks: [], node: brief(id, `node ${id}`), groups: [] };
}

const HISTORY: HistoryStepDto[] = [
  { depth: -1, etype: "supersedes", newer_id: NEW, older_id: FOCUS, older_text: "the stub listens on 9200", reason: "moved again", voided: [] },
  {
    depth: 1,
    etype: "supersedes",
    newer_id: FOCUS,
    older_id: OLD(0),
    older_text: "old port 0",
    reason: "the port moved",
    voided: [{ at: "2026-12-12T10:00:00Z", reason: "asserted by mistake", by: "ada" }],
  },
];

const page = <T,>(items: T[], more = false): Page<T> => ({ at: "c1", items, more_available: more, next: null, withheld: [] });

function graph(url: URL): Reply | undefined {
  const p = url.pathname.replace("/api/v1", "");
  const m = p.match(/^\/nodes\/([^/]+)(\/history)?$/);
  if (m) {
    const id = decodeURIComponent(m[1]!);
    if (id === "OW-3") return { body: viewOf(NEW) };
    if (!id.match(/^[a-z]{3}-/)) return { status: 400, body: { error: `not an id: ${id}` } };
    return m[2] ? { body: page(id === FOCUS ? HISTORY : []) } : { body: viewOf(id) };
  }
  if (p === "/nodes") return { body: page([brief(FOCUS, "the stub listens on 9200"), brief(NEW, "the stub listens on 9300")], true) };
  if (p === "/search") return { body: page([{ id: DEC, node_type: "Decision", text: "use 9200 for the stub" }]) };
  return undefined;
}

describe("the status item (docs/08 §7.1)", () => {
  const status: StatusDto = { at: "c", ready: true, open_questions: 2, directives: 1, contradictions: 1, owed_open: 14, holds: ["heavy"], agent: "main@s1" };

  test("its counts are the status read's, for the session's agent", async () => {
    const { api, asked } = fakeApi((u) => (u.pathname.endsWith("/status") ? { body: status } : undefined));
    const { env } = makeEnv(api);
    const s = await render(env, () => <StatusItem agent="main@s1" />, 60, 2);
    const f = await s.until("?2");
    expect(f).toContain("vybelog ● ?2 ⚑1 ✕1 OW14 heavy");
    expect(asked[0]!.searchParams.get("agent")).toBe("main@s1");
    expect(asked[0]!.searchParams.get("project")).toBe("proj");
  });

  test("it says when the graph is down, and when vybelog is", async () => {
    let reply: Reply = { status: 500, body: { error: "database: connection refused" } };
    const { api } = fakeApi(() => reply);
    const { env } = makeEnv(api);
    const s = await render(env, () => <StatusItem />, 60, 2);
    await s.until("● graph down");
    expect(env.live.health()).toBe("graph-down");
    reply = "down";
    env.live.bump();
    await s.until("○ down");
    expect(env.live.health()).toBe("down");
  });
});

describe("the explorer (docs/08 §7.2)", () => {
  test("Focus groups edges by type with counts and the cut, and follows them", async () => {
    const { api } = fakeApi(graph);
    const { env, calls } = makeEnv(api);
    const ex = new Explorer(FOCUS, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={30} onLeave={env.leave} />);
    let f = await s.until("the stub listens on 9200");
    expect(f).toContain("supersedes (23)");
    expect(f).toContain("+3 not shown");
    expect(f).toContain("supports (1)");
    expect(f).toContain("answers (1)");
    expect(f).toContain("finding, active; n=3");
    expect(f).toContain("Focus");

    // ↓ then → follows the second edge out; the breadcrumb shows the path.
    await s.press("down");
    await s.press("right");
    f = await s.until(`node ${OLD(1)}`);
    expect(f).toContain(`${FOCUS} › ${OLD(1)}`);
    // Back, then Forward.
    await s.press("escape");
    await s.until("supersedes (23)");
    expect(ex.current()).toBe(FOCUS);
    await s.press("]");
    await s.until(`node ${OLD(1)}`);
    await s.press("escape");
    await s.until("supersedes (23)");

    // ← chooses the side in; ← again follows its edge.
    await s.press("left");
    await s.press("left");
    await s.until(`node ${ASK}`);
    expect(ex.nav().back).toEqual([FOCUS]);
    // Back at the start of the path leaves the explorer.
    await s.press("escape");
    await s.press("escape");
    expect(calls.left).toBe(1);
  });

  test("Lineage shows the chain with its reasons, and a voided step marked", async () => {
    const { api } = fakeApi(graph);
    const { env } = makeEnv(api);
    const ex = new Explorer(FOCUS, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={30} onLeave={env.leave} />);
    await s.until("supersedes (23)");
    await s.press("tab");
    const f = await s.until("moved again");
    expect(f).toMatch(new RegExp(`● ${NEW}[\\s\\S]*│ supersedes: moved again[\\s\\S]*◉ ${FOCUS}[\\s\\S]*┄ supersedes: the port moved[\\s\\S]*voided: asserted by mistake \\(ada\\)[\\s\\S]*● ${OLD(0)}`));
    // Enter on the newest opens it in Focus.
    await s.press("enter");
    await s.until(`node ${NEW}`);
    expect(ex.mode()).toBe("focus");
  });

  test("below 100 columns the sides stack under the node", async () => {
    const { api } = fakeApi(graph);
    const { env } = makeEnv(api);
    const ex = new Explorer(FOCUS, "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={80} height={30} onLeave={env.leave} />, 80, 30);
    const f = await s.until("← in (1) · out → (21)");
    expect(f).toContain("supersedes (23)");
    await s.press("left");
    await s.until("answers (1)");
  });

  test("a node that is not there, and the graph down, are said", async () => {
    const { api } = fakeApi((u) => (u.pathname.includes("dec-") ? { status: 500, body: { error: "database: gone" } } : { status: 404, body: { error: "no node clm-ffffffffffff" } }));
    const { env } = makeEnv(api);
    const ex = new Explorer("clm-ffffffffffff");
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={20} onLeave={env.leave} />);
    await s.until("No node clm-ffffffffffff");
    ex.go("dec-000000000000");
    await s.until("The graph did not answer: database: gone");
  });
});

describe("the node finder (docs/08 §7.2)", () => {
  test("by id prefix, by OW- number and by words; enter opens", async () => {
    const { api, asked } = fakeApi(graph);
    const { env } = makeEnv(api);
    const picked: string[] = [];
    const s = await render(env, () => <Finder width={100} height={12} onPick={(id) => picked.push(id)} onBack={() => picked.push("back")} />, 100, 12);
    await s.type("clm-0");
    let f = await s.until("the stub listens on 9300");
    expect(f).toContain("more than these");
    expect(asked.at(-1)!.searchParams.get("prefix")).toBe("clm-0");
    await s.press("down");
    await s.press("enter");
    expect(picked).toEqual([NEW]);

    for (let i = 0; i < 5; i++) await s.press("backspace");
    await s.type("ow-3");
    f = await s.until(`node ${NEW}`);
    expect(asked.at(-1)!.pathname).toBe("/api/v1/nodes/OW-3");

    for (let i = 0; i < 4; i++) await s.press("backspace");
    await s.type("stub port");
    await s.until("use 9200 for the stub");
    expect(asked.at(-1)!.searchParams.get("q")).toBe("stub port");
    expect(asked.at(-1)!.searchParams.get("project")).toBe("proj");
    // Tab reads every project.
    await s.press("tab");
    await s.until("every project ·");
    await Bun.sleep(200);
    expect(asked.at(-1)!.searchParams.has("project")).toBe(false);
    await s.press("escape");
    expect(picked.at(-1)).toBe("back");
  });
});

const RESOURCES: ResourcesDto = {
  source: "file",
  path: "/home/u/.local/state/vybelog/locks/resources.toml",
  hash: "abc",
  text: '[vm]\ncapacity = 2\nunit = "guest"\n',
  builtin_text: "[memory]\ncapacity = 48\n",
  problem: null,
  lock_dir: "/home/u/.local/state/vybelog/locks",
  described: [],
  resources: [
    { name: "memory", capacity: 48, unit: "GB", check_available: true, reserve: 4, held: 26, free: 22, over: 0, queued: 0, holders: ["main@a"] },
    { name: "vm", capacity: 2, unit: "guest", check_available: false, reserve: 0, held: 3, free: 0, over: 1, queued: 1, holders: ["x@1", "y@2"] },
  ],
  cpu: { pool: [2, 3, 4, 5, 10, 11, 12, 13], reserved: [0, 1, 8, 9], cores: [[0, 8], [1, 9], [2, 10], [3, 11]], max_temp_c: 85, temp_c: 54.4 },
};

describe("the settings screen (docs/08 §7.6)", () => {
  test("it is drawn from the schema and saves to its file", async () => {
    const dir = mkdtempSync(join(tmpdir(), "vybelog-settings-"));
    cleanup.push(() => rmSync(dir, { recursive: true, force: true }));
    const xdg = { XDG_CONFIG_HOME: dir };
    const { api } = fakeApi(() => undefined);
    const { env, calls } = makeEnv(api, {
      loadSettings: () => loadSettings(xdg, undefined, "/home/u"),
      saveSettings: (c) => saveSettings(c, xdg, "/home/u"),
      prompt: async () => "250",
    });
    const s = await render(env, () => <SettingsScreen width={120} height={34} onLeave={env.leave} />, 120, 34);
    let f = await s.until("vybelog settings");
    for (const title of ["Connection", "Scope", "Identity", "Agents", "Notifications", "Interface", "Always visible", "Advanced", "Compute resources"])
      expect(f).toContain(title);
    expect(f).toContain("http://127.0.0.1:8377");

    // Scope › All projects: a switch.
    await s.press("right");
    for (let i = 0; i < 3; i++) await s.press("down");
    await s.press("space");
    f = await s.until("1 unsaved");
    expect(f).toMatch(/All projects\s+on •/);
    // Interface › Rows: typed through a prompt.
    for (let i = 0; i < 4; i++) await s.press("right");
    await s.until("Rows a list reads at a time", true);
    for (let i = 0; i < 6; i++) await s.press("down");
    await s.press("space");
    await s.until("2 unsaved");
    await s.press("s");
    await s.until("unsaved", true);
    expect(calls.toasts.at(-1)).toContain(join(dir, "vybelog/harness.toml"));
    const file = Bun.TOML.parse(readFileSync(join(dir, "vybelog/harness.toml"), "utf8")) as Record<string, Record<string, unknown>>;
    expect(file.scope!.all_projects).toBe(true);
    expect(file.interface!.rows).toBe(250);
    expect(loadSettings(xdg, undefined, "/home/u").settings.interface.rows).toBe(250);
  });

  test("compute resources: the table in force, use now, the CPU pool by core, the heat gate", async () => {
    let reply: Reply = { body: RESOURCES };
    const { api } = fakeApi((u) => (u.pathname.endsWith("/resources") ? reply : undefined));
    const { env } = makeEnv(api);
    const s = await render(env, () => <SettingsScreen width={120} height={34} onLeave={env.leave} />, 120, 34);
    await s.until("vybelog settings");
    await s.press("left");
    const f = await s.until("26 of 48 GB");
    expect(f).toContain("table: /home/u/.local/state/vybelog/locks/resources.toml");
    expect(f).toMatch(/vm\s+3 of 2 guest\s+0\s+1\s+1 over · x@1, y@2/);
    expect(f).toContain("cpu pool 2-5,10-13 · reserved 0-1,8-9");
    expect(f).toContain("0:0+8");
    expect(f).toContain("3:3+11");
    expect(f).toContain("heat gate: no new grant at 85 °C or more · package now 54 °C");
    expect(f).toContain("e edits the table here");
    reply = "down";
    env.live.bump();
    await s.until("vybelog is not answering, and this table is read through it");
  });

  test("leaving with changes unsaved asks first", async () => {
    const asked: string[] = [];
    let answer = false;
    const { api } = fakeApi(() => undefined);
    const { env, calls } = makeEnv(api, {
      confirm: async (t) => {
        asked.push(t);
        return answer;
      },
    });
    const s = await render(env, () => <SettingsScreen width={120} height={34} onLeave={env.leave} />, 120, 34);
    await s.until("vybelog settings");
    await s.press("right");
    for (let i = 0; i < 3; i++) await s.press("down");
    await s.press("space");
    await s.press("escape");
    await Bun.sleep(20);
    expect(asked).toEqual(["Leave settings?"]);
    expect(calls.left).toBe(0);
    answer = true;
    await s.press("escape");
    await Bun.sleep(20);
    expect(calls.left).toBe(1);
  });
});

describe("the sidebar (docs/08 §7.1)", () => {
  test("the agent, its track and how it was decided, the next step, and its writes", async () => {
    const { api } = fakeApi((u) => {
      const p = u.pathname.replace("/api/v1", "");
      if (p.startsWith("/agents/")) return { body: { agent: "main@s1", role: "main", source: "bound by resume", track: "vybelog/opencode" } };
      if (p === "/tracks/vybelog/opencode")
        return {
          body: {
            name: "vybelog/opencode",
            open: true,
            directives: [],
            sections: [],
            handoffs: [{ id: "clm-h", writer: "w", written: "2026-12-12T09:00:00Z", text: "Step 4 done.\nVery next action: Step 5, the first interface." }],
          },
        };
      if (p.startsWith("/claims/agent/")) return { body: page([{ id: "clm-c1aa00000001", config_id: "cfg", kind: "finding", status: "active", text: "the panel renders" }]) };
      return undefined;
    });
    const { env } = makeEnv(api);
    const s = await render(env, () => <Sidebar agent="main@s1" width={40} />, 40, 14);
    const f = await s.until("the panel renders");
    expect(f).toContain("main@s1");
    expect(f).toContain("vybelog/opencode");
    expect(f).toContain("bound by resume");
    expect(f).toContain("handoff 3h ago");
    expect(f).toContain("next: Step 5, the first interface.");
    expect(f).toContain("written here: 1");
  });
});
