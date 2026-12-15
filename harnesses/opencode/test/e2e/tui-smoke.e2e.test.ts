// The TUI smoke run (docs/08 §9): real opencode, its TUI in a private tmux, with
// this plugin, the scripted mock model and a private vybelog. It opens the
// interface: the status item, settings with compute resources, the finder, the
// explorer as a route and as the session panel, and the sidebar; and it checks
// that the interface's keys stay out of opencode's dialogs. Run with
// `bun run e2e`; skipped without tmux.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { homedir } from "node:os";
import { join } from "node:path";

import { BIN, E2E, Harness, idIn } from "./harness";
import { hasTmux, Tmux } from "./tmux";

const OPENCODE = process.env.OPENCODE_BIN ?? join(homedir(), ".opencode/bin/opencode");
const SOCKET = `vybelog-smoke-${process.pid}`;
// The mock reads its scripts as each request comes; the card's is filled once the node exists.
const scripts: Record<string, string[]> = { "SMOKE-HELLO": ["hello from the mock"] };
const h = new Harness({
  db: "vybelog_e2e_opencode_smoke",
  mcpPort: 8437,
  mockPort: 8438,
  name: "smoke",
  project: "oc-smoke",
  scripts,
});
const ids = { old: "", now: "" };
const tm = new Tmux(SOCKET, "smoke");
const { until, keys, type, screen } = tm;

const count = (s: string, needle: string) => s.split(needle).length - 1;

describe.skipIf(!E2E || !hasTmux)("the TUI in opencode (docs/08 §9)", () => {
  beforeAll(async () => {
    await h.start();
    const cfg = { config_name: "smoke", config_values: { repo: "smoke" }, agent: "smoke" };
    ids.old = idIn(await h.mcp("remember", { text: "smoke: the stub listens on 9100", ...cfg }), "clm");
    ids.now = idIn(
      await h.mcp("remember", { text: "smoke: the stub listens on 9200", ...cfg, links: [{ edge: "supersedes", to: ids.old, reason: "the port moved" }] }),
      "clm",
    );
    await h.mcp("remember", { kind: "question", text: "smoke: which port?", agent: "smoke" });
    scripts["SMOKE-CARD"] = [`The node you mean:\n\n\`\`\`vybelog\n${ids.now}\n\`\`\`\n`];
    const env = { ...h.xdg, ...h.tier0, VYBELOG_BIN: BIN, VYBELOG_DOLT_URL: h.graph, TERM: "xterm-256color", COLORTERM: "truecolor" };
    await tm.start(`${OPENCODE} --standalone`, h.proj, env);
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("one status item on the home screen, with the open question, kept current by the stream", async () => {
    const s = await until("vybelog ● ?1", { ms: 30_000 });
    expect(count(s, "vybelog ●")).toBe(1);
    await h.mcp("remember", { kind: "question", text: "smoke: and which host?", agent: "smoke" });
    await until("vybelog ● ?2", { ms: 5_000 });
  }, 45_000);

  test("settings: drawn from the schema, compute resources live, opencode's dialogs keep their keys", async () => {
    await type("/vybelog-settings", true);
    let s = await until("vybelog settings");
    expect(s).toContain("http://127.0.0.1:8437");
    await keys("Left");
    s = await until("cpu pool");
    expect(s).toContain("heat gate");
    // The command palette over settings takes its own typing, and its own escape.
    await keys("C-p");
    await type("jk");
    s = await screen();
    expect(s).toContain("jk");
    expect(s).toContain("› Compute resources");
    await keys("Escape");
    await until("vybelog settings");
    await keys("Escape");
    await until("vybelog settings", { gone: true });
  }, 40_000);

  test("the finder opens the explorer, which follows, shows Lineage and goes back", async () => {
    await type("/vybelog-find", true);
    await until("an id or its start");
    await type(ids.now.slice(0, 8));
    await until(ids.now);
    await keys("Enter");
    let s = await until("smoke: the stub listens on 9200");
    expect(s).toContain("supersedes (1)");
    await keys("Right");
    s = await until(`${ids.now} › ${ids.old}`);
    expect(s).toContain("superseded");
    await keys("Escape");
    await until(`${ids.now} › ${ids.old}`, { gone: true });
    await keys("Tab");
    await until("supersedes: the port moved");
    // Esc leaves Lineage for Focus, then the explorer.
    await keys("Escape");
    await until("lens coordinator");
    await keys("Escape");
    await until("vybelog ● ?2");
  }, 60_000);

  test("in a session: the prompt's status item, the sidebar, and the explorer as the panel", async () => {
    await type("SMOKE-HELLO", true);
    await until("hello from the mock", { ms: 30_000 });
    let s = await until(/main@ses_/);
    expect(s).toContain("vybelog ● ?2");
    await type(`/vybelog-panel ${ids.now}`, true);
    s = await until("smoke: the stub listens on 9200");
    expect(s).toContain("SMOKE-HELLO");
    // Esc goes back, then closes the panel.
    await keys("Escape");
    await until("smoke: the stub listens on 9200", { gone: true });
  }, 60_000);

  test("on a narrow terminal the panel takes the whole screen", async () => {
    await tm.resize(110, 40);
    await Bun.sleep(800);
    await type(`/vybelog-panel ${ids.now}`, true);
    const s = await until("smoke: the stub listens on 9200");
    expect(s).not.toContain("SMOKE-HELLO");
    await keys("Escape");
    await until("SMOKE-HELLO");
  }, 40_000);

  test("the views: /vybelog opens the Inbox, the number keys switch, `a` answers through opencode's dialogs", async () => {
    await tm.resize(160, 45);
    await Bun.sleep(800);
    // A command that takes arguments keeps itself in the prompt until the line is sent.
    await type("/vybelog", true);
    await keys("Enter");
    let s = await until("1 Inbox · 2 Tracks · 3 Owed · 4 Machine");
    expect(s).toContain("smoke: which port?");
    await keys("4");
    await until(/Nothing here\.|Locks and requests/);
    await keys("1");
    await until("Open questions (2)");
    // The newest question first: answer the other one, which is second.
    await keys("Down");
    await until(/│ smoke: which port\?/);
    await keys("a");
    await until("Answer");
    await type("use 9200", true);
    await until("Why");
    await type("it is free", true);
    await until("Write to the graph?");
    await keys("Enter");
    s = await until("Open questions (1)", { ms: 10_000 });
    expect(s).not.toContain("smoke: which port?");
    await keys("Escape");
  }, 60_000);

  test("a question written elsewhere raises a notice", async () => {
    await h.mcp("remember", { kind: "question", text: "smoke: a third question, for the notice", agent: "elsewhere@1" });
    // The toast's own title, which nothing else on screen says.
    await until("vybelog: Open question", { ms: 10_000 });
  }, 20_000);

  test("a vybelog block in a reply is drawn as the node's card (docs/08 §7.5)", async () => {
    await type("SMOKE-CARD", true);
    const s = await until(`Claim ${ids.now}`, { ms: 30_000 });
    expect(s).toContain("smoke: the stub listens on 9200");
    expect(s).toMatch(/╭─+/);
  }, 40_000);

  test("the explorer draws the Map, and L changes the lens", async () => {
    await type(`/vybelog ${ids.now}`, true);
    await until("supersedes (1)");
    await keys("L");
    await until("lens researcher");
    await keys("M");
    const s = await until("older ← → newer");
    expect(s).toContain(`C ${ids.now.slice(4, 12)}`);
    expect(s).toContain(`C ${ids.old.slice(4, 12)}`);
    await keys("Escape");
    await until("lens researcher");
    await keys("Escape");
  }, 40_000);
});
