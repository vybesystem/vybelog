/** @jsxImportSource @opentui/solid */
// The interface's components against a real vybelog-mcp and graph (docs/08 §7):
// the status item's counts are the API's, Focus and Lineage show a real
// supersession, the finder finds by id prefix, OW- number and words, and the
// compute resources section reads the lock table with the graph down as well as
// up. Run with `bun run e2e`.

import { afterAll, afterEach, beforeAll, describe, expect, test } from "bun:test";
import { SQL } from "bun";
import { writeFileSync } from "node:fs";
import { join } from "node:path";

import type { StatusDto } from "@vybelog/harness/api";
import { Api } from "@vybelog/harness/api-client";
import { Explorer } from "../../src/tui/explorer/state";
import { ExplorerView } from "../../src/tui/explorer/view";
import { Finder } from "../../src/tui/finder/finder";
import { SettingsScreen } from "../../src/tui/settings/screen";
import { StatusItem } from "../../src/tui/status";
import { makeEnv, show } from "../tui/render";
import { E2E, Harness, idIn } from "./harness";

const PROJECT = "oc-tui";
const DB = "vybelog_e2e_opencode_tui";
const h = new Harness({ db: DB, mcpPort: 8435, mockPort: 8436, name: "tui", project: PROJECT, scripts: {} });
const ids = { old: "", now: "", dec: "", qst: "", ow: "" };

let cleanup: (() => void)[] = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
});

function envFor() {
  const { env } = makeEnv(new Api(`http://127.0.0.1:8435`));
  env.project = () => PROJECT;
  return env;
}

async function render(...args: Parameters<typeof show>) {
  const s = await show(...args);
  cleanup.push(s.done);
  return s;
}

describe.skipIf(!E2E)("the first interface against vybelog (docs/08 §7)", () => {
  beforeAll(async () => {
    await h.start();
    const cfg = { config_name: "tui-e2e", config_values: { repo: "tui" }, agent: "tui-e2e" };
    ids.old = idIn(await h.mcp("remember", { text: "tuie2e: the stub listens on 9100", ...cfg }), "clm");
    ids.now = idIn(
      await h.mcp("remember", {
        text: "tuie2e: the stub listens on 9200",
        ...cfg,
        links: [{ edge: "supersedes", to: ids.old, reason: "the port moved" }],
      }),
      "clm",
    );
    ids.dec = idIn(await h.mcp("remember", { kind: "decision", text: "tuie2e: use port 9200 for the stub", rationale: "it is free", agent: "tui-e2e" }), "dec");
    await h.mcp("link", { edge: "supports", from: ids.now, to: ids.dec });
    ids.qst = idIn(await h.mcp("remember", { kind: "question", text: "tuie2e: which port should the stub use?", agent: "tui-e2e" }), "qst");
    const owed = await h.mcp("remember", { kind: "owed", text: "tuie2e: drop the shim", config_values: { areas: "tui" }, agent: "tui-e2e" });
    ids.ow = owed.match(/OW-\d+/)?.[0] ?? "";
    for (const [k, v] of Object.entries(ids)) expect(v, k).not.toBe("");
  }, 60_000);
  afterAll(() => h.stop());

  test("the status item's counts are the API's", async () => {
    const status = (await (await fetch(`http://127.0.0.1:8435/api/v1/status?project=${PROJECT}`)).json()) as StatusDto;
    expect(status.open_questions).toBeGreaterThan(0);
    expect(status.owed_open).toBeGreaterThan(0);
    const s = await render(envFor(), () => <StatusItem />, 60, 2);
    const f = await s.until(`?${status.open_questions}`);
    expect(f).toContain(`vybelog ● ?${status.open_questions}`);
    expect(f).toContain(`OW${status.owed_open}`);
  });

  test("Focus and Lineage show a real supersession, with its reason", async () => {
    const ex = new Explorer(ids.now);
    const env = envFor();
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={24} onLeave={env.leave} />, 140, 24);
    let f = await s.until("tuie2e: the stub listens on 9200");
    expect(f).toContain("supersedes (1)");
    expect(f).toContain(ids.old);
    expect(f).toContain("supports (1)");
    await s.press("tab");
    f = await s.until("the port moved");
    expect(f).toMatch(new RegExp(`◉ ${ids.now}[\\s\\S]*│ supersedes: the port moved[\\s\\S]*● ${ids.old}`));
    // Enter on the older opens it, where the edge is now in.
    await s.press("down");
    await s.press("enter");
    f = await s.until("tuie2e: the stub listens on 9100");
    expect(ex.current()).toBe(ids.old);
    expect(f).toContain(`${ids.now} › ${ids.old}`);
  });

  test("the finder finds by id prefix, by OW- number and by words", async () => {
    const env = envFor();
    const picked: string[] = [];
    const s = await render(env, () => <Finder width={100} height={12} onPick={(id) => picked.push(id)} onBack={() => {}} />, 100, 12);
    await s.type(ids.dec.slice(0, 7));
    await s.until(ids.dec);
    await s.press("enter");
    expect(picked).toEqual([ids.dec]);
    for (let i = 0; i < 7; i++) await s.press("backspace");
    await s.type(ids.ow);
    await s.until("tuie2e: drop the shim");
    for (let i = 0; i < ids.ow.length; i++) await s.press("backspace");
    await s.type("tuie2e stub");
    await s.until("tuie2e: the stub listens on 9200");
  });

  test("compute resources read the lock table, with the graph up and down", async () => {
    const file = join(h.tier0.VYBELOG_LOCK_DIR!, "resources.toml");
    const env = envFor();
    const settings = await render(env, () => <SettingsScreen width={120} height={30} onLeave={() => {}} />, 120, 30);
    await settings.until("vybelog settings");
    await settings.press("left");
    // No file: the built-in table, with the CPU pool by core and the heat gate.
    let f = await settings.until("cpu pool");
    // The path wraps rather than being cut.
    expect(f).toContain(`table: built-in (no ${file.slice(0, 60)}`);
    expect(f).toMatch(/memory\s+0 of 48 GB/);
    expect(f).toMatch(/0:\d+(\+\d+)*/);
    expect(f).toContain("heat gate: no new grant at");

    writeFileSync(file, '[vm]\ncapacity = 3\nunit = "guest"\n');
    env.live.bump();
    f = await settings.until("0 of 3 guest");
    expect(f).toContain(`table: ${file.slice(0, 60)}`);

    // The graph down: the status item says so, and the table still reads.
    const admin = new SQL(process.env.VYBELOG_TEST_MYSQL_URL!.replace(/\/+$/, ""));
    await admin.unsafe(`DROP DATABASE IF EXISTS ${DB}`);
    await admin.close();
    const item = await render(envFor(), () => <StatusItem />, 60, 2);
    await item.until("● graph down");
    writeFileSync(join(h.tier0.VYBELOG_LOCK_DIR!, "resources.toml"), '[vm]\ncapacity = 5\nunit = "guest"\n');
    env.live.bump();
    f = await settings.until("0 of 5 guest");
  });
});
