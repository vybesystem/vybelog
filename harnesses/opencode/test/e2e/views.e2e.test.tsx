/** @jsxImportSource @opentui/solid */
// The views and the interface's writes against a real vybelog-mcp and graph
// (docs/08 §7.3): each write reads back as the tool's write, attributed to
// the person; owed items move through take, done and close; a hold is released;
// and the lock table is checked, written and recorded, and refused when stale.
// Run with `bun run e2e`.

import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import type { MachineDto, NodeView, OwedDto, Page } from "@vybelog/harness/api";
import { Api } from "@vybelog/harness/api-client";
import { machineRows, owedRows, type ViewName } from "@vybelog/harness/model/views";
import { createSignal } from "solid-js";

import { rowActions } from "../../src/tui/actions";
import { Explorer } from "../../src/tui/explorer/state";
import { ExplorerView } from "../../src/tui/explorer/view";
import { SettingsScreen } from "../../src/tui/settings/screen";
import { ViewsScreen } from "../../src/tui/views/screen";
import { makeEnv, scripted, show } from "../tui/render";
import { E2E, Harness, idIn } from "./harness";

const PROJECT = "oc-views";
const BASE = "http://127.0.0.1:8441";
const h = new Harness({ db: "vybelog_e2e_opencode_views", mcpPort: 8441, mockPort: 8442, name: "views", project: PROJECT, scripts: {} });

let cleanup: (() => void)[] = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
});

function envFor(answers: (string | undefined)[] = []) {
  const made = makeEnv(new Api(BASE), {}, scripted(answers));
  made.env.project = () => PROJECT;
  return made;
}

const get = async <T,>(path: string): Promise<T> => (await (await fetch(`${BASE}/api/v1${path}`)).json()) as T;
const says = (v: NodeView, words: string) => v.node.state.some((s) => s.includes(words));

describe.skipIf(!E2E)("the views and the interface's writes against vybelog (docs/08 §7.3)", () => {
  beforeAll(async () => {
    await h.start();
  }, 60_000);
  afterAll(() => h.stop());

  test("an answer from the inbox is the tool's write, by the person", async () => {
    const q = idIn(await h.mcp("remember", { kind: "question", text: "viewse2e: which port?", agent: "asker" }), "qst");
    const { env, calls } = envFor(["use 9200", "it is free"]);
    function Views() {
      const [view, setView] = createSignal<ViewName>("inbox");
      return <ViewsScreen view={view} setView={setView} width={130} height={30} onLeave={() => {}} />;
    }
    const s = await show(env, () => <Views />, 130, 30);
    cleanup.push(s.done);
    await s.until("viewse2e: which port?");
    await s.press("a");
    for (let i = 0; i < 40 && !calls.toasts.length; i++) await Bun.sleep(50);
    const dec = calls.toasts.at(-1)?.match(/dec-[0-9a-f]{12}/)?.[0];
    expect(dec, calls.toasts.join("; ")).toBeDefined();
    const answer = await get<NodeView>(`/nodes/${dec}?project=${PROJECT}`);
    expect(says(answer, `by ada (${PROJECT})`)).toBe(true);
    expect(answer.groups.find((g) => g.etype === "answers")?.items[0]?.other.id).toBe(q);
    expect(says(await get<NodeView>(`/nodes/${q}?project=${PROJECT}`), "answered")).toBe(true);
  });

  test("owed items move through take, done and close as the register's tools move them", async () => {
    await h.mcp("remember", { kind: "brief", track: "viewse2e-track", text: "## order\nDo it.", rationale: "planned", agent: "lead" });
    for (const t of ["take me", "finish me", "close me"])
      await h.mcp("remember", { kind: "owed", text: `viewse2e: ${t}`, config_values: { areas: "views" }, agent: "lead" });
    const rows = owedRows(await get<Page<OwedDto>>(`/owed?project=${PROJECT}`));
    const row = (t: string) => rows.find((r) => r.text === `viewse2e: ${t}`)!;
    const act = async (t: string, i: number, answers: string[]) => {
      const { env, calls } = envFor(answers);
      await rowActions(env, "owed", row(t))[i]!.run();
      return calls.toasts;
    };
    await act("take me", 0, ["viewse2e-track"]);
    await act("finish me", 1, ["removed in the refactor", ""]);
    const refused = await act("close me", 2, ["not needed after all"]);
    expect(refused.at(-1)).toContain("closed");
    const states = (await get<Page<OwedDto>>(`/owed?project=${PROJECT}`)).items
      .filter((o) => o.text.startsWith("viewse2e:"))
      .map((o) => `${o.text.slice(10)}=${o.state}`)
      .sort();
    expect(states).toEqual(["close me=closed", "finish me=done", "take me=on-track"]);
  });

  test("a hold is released from the machine view", async () => {
    const out = await h.mcp("hold", { action: "acquire", name: "vm", weight: 1, wait_s: 5, purpose: "viewse2e hold", agent: "viewse2e@1" });
    expect(out).toContain("held vm");
    const held = () => get<MachineDto>("/machine").then((m) => m.holds.filter((x) => x.purpose === "viewse2e hold" && x.status !== "dead"));
    const row = machineRows(await get<MachineDto>("/machine"), Date.now()).find((r) => r.text.includes("viewse2e hold"))!;
    const { env, calls } = envFor();
    await rowActions(env, "machine", row)[0]!.run();
    expect(calls.toasts.at(-1)).toContain("Released vm");
    expect(await held()).toEqual([]);
  });

  test("the lock table is checked, written whole and recorded, and refused when it changed after it was read", async () => {
    const file = join(h.tier0.VYBELOG_LOCK_DIR!, "resources.toml");
    const { env, calls } = envFor(["one GPU box now", "a second try"]);
    const s = await show(env, () => <SettingsScreen width={120} height={34} onLeave={() => {}} />, 120, 34);
    cleanup.push(s.done);
    await s.until("vybelog settings");
    await s.press("left");
    await s.until("e edits the table here");
    await s.press("e");
    await s.until("no file: editing the built-in table");
    await s.type("[gpu0]\ncapacity = 1\n\n");
    s.t.mockInput.pressKey("s", { ctrl: true });
    const f = await s.until("What it does now");
    expect(f).toContain("+ [gpu0]");
    await s.press("enter");
    for (let i = 0; i < 40 && !calls.toasts.some((t) => t.includes("recorded as")); i++) await Bun.sleep(50);
    const dec = calls.toasts.at(-1)?.match(/dec-[0-9a-f]{12}/)?.[0];
    expect(dec, calls.toasts.join("; ")).toBeDefined();
    expect(readFileSync(file, "utf8")).toContain("[gpu0]");
    const decision = await get<NodeView>(`/nodes/${dec}`);
    expect(decision.node.label).toContain("resources.toml");
    expect(says(decision, "by ada")).toBe(true);

    // Opened, then changed by hand before the write: refused, and the hand edit stands.
    await s.until("e edits the table here");
    await s.press("e");
    await s.until("editing ");
    writeFileSync(file, '[vm]\ncapacity = 2\nunit = "guest"\n');
    await s.type("# a comment\n");
    s.t.mockInput.pressKey("s", { ctrl: true });
    await s.until("What it does now");
    await s.press("enter");
    for (let i = 0; i < 40 && !calls.toasts.at(-1)?.includes("changed after it was read"); i++) await Bun.sleep(50);
    expect(calls.toasts.at(-1)).toContain("changed after it was read");
    expect(readFileSync(file, "utf8")).toBe('[vm]\ncapacity = 2\nunit = "guest"\n');
    expect(existsSync(file)).toBe(true);
  });

  test("the explorer's Map, Impact, path and story read the real graph", async () => {
    await h.mcp("remember", { kind: "brief", track: "viewse2e-story", text: "## order\nFind the port.", rationale: "planned", agent: "lead" });
    const cfg = { config_name: "viewse2e", config_values: { repo: "views" }, agent: "worker" };
    const a = idIn(await h.mcp("remember", { text: "viewse2e: the stub listens on 9200", track: "viewse2e-story", ...cfg }), "clm");
    const d = idIn(await h.mcp("remember", { kind: "decision", text: "viewse2e: use 9200", rationale: "free", agent: "lead" }), "dec");
    await h.mcp("link", { edge: "supports", from: a, to: d });
    const b = idIn(await h.mcp("remember", { text: "viewse2e: the client dials 9200", links: [{ edge: "derived-from", to: a }], ...cfg }), "clm");

    const { env } = envFor();
    const ex = new Explorer(a, "everything");
    const s = await show(env, () => <ExplorerView ex={ex} width={130} height={28} onLeave={() => {}} />, 130, 28);
    cleanup.push(s.done);
    await s.until("viewse2e: the stub listens on 9200");
    await s.press("M");
    let f = await s.until("older ← → newer");
    expect(f).toContain(`C ${a.slice(4, 12)}`);
    expect(f).toContain(`D ${d.slice(4, 12)}`);
    expect(f).toContain(`C ${b.slice(4, 12)}`);
    await s.press("escape");
    await s.press("i");
    f = await s.until("2 nodes rest on it");
    expect(f).toContain(d);
    expect(f).toContain(b);
    await s.press("escape");
    await s.press("m");
    ex.go(d);
    await s.until("viewse2e: use 9200");
    await s.press("p");
    f = await s.until("supports →");
    expect(f).toMatch(new RegExp(`◉ ${a}[\\s\\S]*supports →[\\s\\S]*● ${d}`));
    await s.press("escape");
    ex.go(a);
    await s.until("viewse2e: the stub listens on 9200");
    await s.press("t");
    f = await s.until("Story of viewse2e-story");
    expect(f).toMatch(/brief[\s\S]*claim/);
  });
});
