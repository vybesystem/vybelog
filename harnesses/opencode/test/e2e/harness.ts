// The end-to-end harness: real `opencode --standalone`
// sessions with this plugin, a scripted mock model (no paid model), this
// worktree's vybelog-mcp and CLI, a fresh database on the tests' Dolt, and
// private lock, running and XDG directories. Each test file sets up its own,
// on its own ports and database, and is skipped unless VYBELOG_E2E=1.

import { expect } from "bun:test";
import { SQL } from "bun";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

import { type Seen, startMock, type Step } from "./mock-model";

export const E2E = process.env.VYBELOG_E2E === "1";
export const REPO = resolve(import.meta.dir, "../../../..");
export const PLUGIN = resolve(import.meta.dir, "../..");
export const BIN = process.env.VYBELOG_E2E_BIN ?? join(REPO, "target/debug/vybelog");
const MCP_BIN = process.env.VYBELOG_E2E_MCP_BIN ?? join(REPO, "target/debug/vybelog-mcp");
const OPENCODE = process.env.OPENCODE_BIN ?? join(homedir(), ".opencode/bin/opencode");
const DOLT = (process.env.VYBELOG_TEST_MYSQL_URL ?? "").replace(/\/+$/, "");
export const DEAD = "mysql://root@127.0.0.1:1/vybelog";

export interface HarnessOptions {
  /** The database's name on the tests' Dolt. */
  db: string;
  mcpPort: number;
  mockPort: number;
  /** A directory of its own, under the state directory. */
  name: string;
  project: string;
  scripts: Record<string, Step[]>;
  /**
   * The plugin as `install.sh --opencode` leaves it: found by its link in opencode's
   * plugin directory rather than named in opencode's configuration, and the settings
   * file left to the installer. Default: named, with this harness's settings.
   */
  installed?: boolean;
}

export type Tool = { tool: string; output: string };

export class Harness {
  readonly root: string;
  readonly proj: string;
  readonly graph: string;
  readonly xdg: Record<string, string>;
  readonly tier0: Record<string, string>;
  mock!: ReturnType<typeof startMock>;
  private server?: ReturnType<typeof Bun.spawn>;

  constructor(readonly o: HarnessOptions) {
    this.root = process.env.VYBELOG_E2E_DIR
      ? join(process.env.VYBELOG_E2E_DIR, o.name)
      : join(homedir(), ".local/state/vybelog-e2e/opencode", o.name);
    this.proj = join(this.root, "work", o.project);
    this.graph = `${DOLT}/${o.db}`;
    this.xdg = {
      XDG_CONFIG_HOME: join(this.root, "xdg/config"),
      XDG_DATA_HOME: join(this.root, "xdg/data"),
      XDG_STATE_HOME: join(this.root, "xdg/state"),
      XDG_CACHE_HOME: join(this.root, "xdg/cache"),
    };
    this.tier0 = { VYBELOG_LOCK_DIR: join(this.root, "lock"), VYBELOG_RUNNING_DIR: join(this.root, "running") };
  }

  get seen(): Seen[] {
    return this.mock.seen;
  }

  async start() {
    if (!DOLT) throw new Error("VYBELOG_TEST_MYSQL_URL names the tests' Dolt, as for the Rust tests");
    rmSync(this.root, { recursive: true, force: true });
    for (const d of [this.proj, ...Object.values(this.xdg), ...Object.values(this.tier0)]) mkdirSync(d, { recursive: true, mode: 0o700 });

    const admin = new SQL(DOLT);
    await admin.unsafe(`DROP DATABASE IF EXISTS ${this.o.db}`);
    await admin.close();
    expect(await Bun.spawn([BIN, "--dolt-url", this.graph, "migrate"], { stdout: "ignore", stderr: "inherit" }).exited).toBe(0);

    this.server = Bun.spawn(
      [MCP_BIN, "--bind", `127.0.0.1:${this.o.mcpPort}`, "--dolt-url", this.graph, "--agent-name", "e2e-server"],
      { env: { ...process.env, ...this.tier0 }, stdout: "ignore", stderr: "ignore" },
    );
    const up = await until(async () => {
      const r = await fetch(`http://127.0.0.1:${this.o.mcpPort}/health`).catch(() => undefined);
      return r?.ok ? true : undefined;
    });
    expect(up).toBe(true);
    this.mock = startMock(this.o.mockPort, this.o.scripts);

    for (const args of [["init", "-q", "--initial-branch=main"], ["config", "user.name", "e2e"], ["config", "user.email", "e2e@localhost"]]) {
      expect(await Bun.spawn(["git", "-C", this.proj, ...args]).exited).toBe(0);
    }
    mkdirSync(join(this.xdg.XDG_CONFIG_HOME, "opencode"), { recursive: true });
    writeFileSync(
      join(this.xdg.XDG_CONFIG_HOME, "opencode/opencode.jsonc"),
      JSON.stringify({
        model: "mock/check",
        ...(this.o.installed ? {} : { plugins: [PLUGIN] }),
        providers: {
          mock: {
            name: "Scripted mock",
            package: "@opencode/ai/providers/openai-compatible",
            settings: { baseURL: `http://127.0.0.1:${this.o.mockPort}/v1` },
            models: { check: { modelID: "check", capabilities: { tools: true, input: ["text"], output: ["text"] }, limit: { context: 32768, output: 4096 } } },
          },
        },
      }),
    );
    if (!this.o.installed) this.settings();
  }

  stop() {
    this.mock?.stop();
    this.server?.kill();
  }

  /** The plugin's settings file: the server and CLI of this harness, then `extra`. */
  settings(extra = "", server = `http://127.0.0.1:${this.o.mcpPort}`) {
    const dir = join(this.xdg.XDG_CONFIG_HOME, "vybelog");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "harness.toml"), `[connection]\nserver = "${server}"\nvybelog_bin = "${BIN}"\n${extra}`);
  }

  /** Start an `opencode run`; `done` resolves with its events and tool outputs. */
  spawn(message: string, env: Record<string, string> = {}) {
    const started = performance.now();
    const child = Bun.spawn(
      [OPENCODE, "run", "--standalone", "--format", "json", "--auto", "--title", message, "--model", "mock/check", message],
      {
        cwd: this.proj,
        env: { ...process.env, ...this.xdg, ...this.tier0, VYBELOG_BIN: BIN, VYBELOG_DOLT_URL: this.graph, ...env },
        stdout: "pipe",
        stderr: "pipe",
      },
    );
    const done = (async () => {
      const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
      const events = out
        .split("\n")
        .filter((l) => l.trim().startsWith("{"))
        .map((l) => JSON.parse(l));
      const tools: Tool[] = events
        .filter((e) => e.type === "tool_use")
        .map((e) => ({ tool: String(e.part?.tool), output: stringify(e.part?.state?.output ?? e.part?.state) }));
      const texts = events.filter((e) => e.type === "text").map((e) => String(e.part?.text ?? ""));
      return { code, err, tools, texts, wallMs: performance.now() - started };
    })();
    return { child, done };
  }

  run(message: string, env: Record<string, string> = {}) {
    return this.spawn(message, env).done;
  }

  /** A tool call through vybelog-mcp's streamable HTTP endpoint, for fixtures. */
  async mcp(tool: string, args: Record<string, unknown>): Promise<string> {
    const url = `http://127.0.0.1:${this.o.mcpPort}/mcp/${this.o.project}`;
    const base = { "content-type": "application/json", accept: "application/json, text/event-stream" };
    const post = (headers: Record<string, string>, body: unknown) => fetch(url, { method: "POST", headers, body: JSON.stringify(body) });
    const init = await post(base, {
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "e2e", version: "0" } },
    });
    const sid = init.headers.get("mcp-session-id");
    await init.text();
    const headers: Record<string, string> = { ...base, "mcp-protocol-version": "2025-06-18", ...(sid ? { "mcp-session-id": sid } : {}) };
    await (await post(headers, { jsonrpc: "2.0", method: "notifications/initialized" })).text();
    const body = await (await post(headers, { jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: tool, arguments: args } })).text();
    const json = body.includes("data:")
      ? JSON.parse(body.split("\n").filter((l) => l.startsWith("data:")).map((l) => l.slice(5).trim()).filter(Boolean).pop()!)
      : JSON.parse(body);
    return (json.result?.content ?? []).map((c: { text?: string }) => c.text ?? "").join("\n");
  }

  async cli(args: string[], env: Record<string, string> = {}): Promise<string> {
    const p = Bun.spawn([BIN, "--dolt-url", this.graph, ...args], { env: { ...process.env, ...this.tier0, ...env }, stdout: "pipe", stderr: "pipe" });
    const [out] = await Promise.all([new Response(p.stdout).text(), p.exited]);
    return out;
  }
}

const stringify = (v: unknown) => (typeof v === "string" ? v : JSON.stringify(v));

export async function until<T>(f: () => Promise<T | undefined> | T | undefined, ms = 10_000): Promise<T | undefined> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f();
    if (v !== undefined || Date.now() > end) return v;
    await Bun.sleep(150);
  }
}

export const idIn = (text: string, prefix: string) => text.match(new RegExp(`${prefix}-[0-9a-f]{12}`))?.[0] ?? "";
