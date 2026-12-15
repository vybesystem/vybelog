// The end-to-end harness (docs/09 §7): real `claude`
// sessions with this mod loaded by --plugin-dir, the scripted Messages-API mock
// (no paid model), this worktree's vybelog-mcp and CLI, a fresh database on the
// tests' Dolt, a private CLAUDE_CONFIG_DIR, and private lock, running and XDG
// directories. Each test file sets up its own, on its own ports and database, and
// is skipped unless VYBELOG_E2E=1.

import { expect } from "bun:test";
import { SQL } from "bun";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

import { type Seen, startMock, type Step } from "./messages-mock";

export const E2E = process.env.VYBELOG_E2E === "1";
export const REPO = resolve(import.meta.dir, "../../../..");
export const PLUGIN = resolve(import.meta.dir, "../../plugin");
export const BIN = process.env.VYBELOG_E2E_BIN ?? join(REPO, "target/debug/vybelog");
const MCP_BIN = process.env.VYBELOG_E2E_MCP_BIN ?? join(REPO, "target/debug/vybelog-mcp");
export const CLAUDE = process.env.CLAUDE_BIN ?? "claude";
const DOLT = (process.env.VYBELOG_TEST_MYSQL_URL ?? "").replace(/\/+$/, "");
/** The mock's key: Claude Code approves a custom key by its last 20 characters. */
const KEY = "sk-ant-mock-0000000000000000000000";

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
   * The mod as `install.sh --claude-mod` leaves it: installed in the private
   * configuration rather than loaded by --plugin-dir, and the settings file left to
   * the installer. Default: loaded by --plugin-dir, with this harness's settings.
   */
  installed?: boolean;
}

export class Harness {
  readonly root: string;
  readonly proj: string;
  readonly graph: string;
  readonly config: string;
  readonly xdg: Record<string, string>;
  readonly tier0: Record<string, string>;
  mock!: ReturnType<typeof startMock>;
  private server?: ReturnType<typeof Bun.spawn>;

  constructor(readonly o: HarnessOptions) {
    this.root = process.env.VYBELOG_E2E_DIR
      ? join(process.env.VYBELOG_E2E_DIR, o.name)
      : join(homedir(), ".local/state/vybelog-e2e/claude-code", o.name);
    this.proj = join(this.root, "work", o.project);
    this.graph = `${DOLT}/${o.db}`;
    this.config = join(this.root, "claude");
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

  get base(): string {
    return `http://127.0.0.1:${this.o.mcpPort}`;
  }

  /** What a `claude` of this harness runs with. */
  env(extra: Record<string, string> = {}): Record<string, string> {
    return {
      ...(process.env as Record<string, string>),
      ...this.xdg,
      ...this.tier0,
      CLAUDE_CONFIG_DIR: this.config,
      ANTHROPIC_BASE_URL: `http://127.0.0.1:${this.o.mockPort}`,
      ANTHROPIC_API_KEY: KEY,
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      DISABLE_AUTOUPDATER: "1",
      // MCP tools listed with their schemas, not behind ToolSearch, which a scripted model never calls.
      ENABLE_TOOL_SEARCH: "false",
      VYBELOG_BIN: BIN,
      VYBELOG_DOLT_URL: this.graph,
      ...extra,
    };
  }

  async start() {
    if (!DOLT) throw new Error("VYBELOG_TEST_MYSQL_URL names the tests' Dolt, as for the Rust tests");
    rmSync(this.root, { recursive: true, force: true });
    for (const d of [this.proj, this.config, ...Object.values(this.xdg), ...Object.values(this.tier0)]) mkdirSync(d, { recursive: true, mode: 0o700 });

    const admin = new SQL(DOLT);
    await admin.unsafe(`DROP DATABASE IF EXISTS ${this.o.db}`);
    await admin.close();
    expect(await Bun.spawn([BIN, "--dolt-url", this.graph, "migrate"], { stdout: "ignore", stderr: "inherit" }).exited).toBe(0);

    // The registry is the private config's, never the person's ~/.claude.json.
    const registry = join(this.config, ".claude.json");
    this.seedConfig(registry);
    this.server = Bun.spawn(
      [MCP_BIN, "--bind", `127.0.0.1:${this.o.mcpPort}`, "--dolt-url", this.graph, "--agent-name", "e2e-server", "--registry", registry],
      { env: { ...process.env, ...this.tier0 }, stdout: "ignore", stderr: "ignore" },
    );
    const up = await until(async () => {
      const r = await fetch(`${this.base}/health`).catch(() => undefined);
      return r?.ok ? true : undefined;
    });
    expect(up).toBe(true);
    this.mock = startMock(this.o.mockPort, this.o.scripts);

    for (const args of [["init", "-q", "--initial-branch=main"], ["config", "user.name", "e2e"], ["config", "user.email", "e2e@localhost"]]) {
      expect(await Bun.spawn(["git", "-C", this.proj, ...args]).exited).toBe(0);
    }
    if (!this.o.installed) this.settings();
  }

  /** A first-run config: onboarding done, the folder trusted, the mock's key approved. */
  private seedConfig(path: string) {
    const version = Bun.spawnSync([CLAUDE, "--version"]).stdout.toString().trim().split(" ")[0] ?? "";
    writeFileSync(
      path,
      JSON.stringify({
        hasCompletedOnboarding: true,
        lastOnboardingVersion: version,
        theme: "dark",
        customApiKeyResponses: { approved: [KEY.slice(-20)], rejected: [] },
        projects: { [this.proj]: { hasTrustDialogAccepted: true, allowedTools: [] } },
      }),
    );
  }

  stop() {
    this.mock?.stop();
    this.server?.kill();
  }

  /** The settings file: this harness's server and CLI, then `extra`. */
  settings(extra = "", server = this.base) {
    const dir = join(this.xdg.XDG_CONFIG_HOME!, "vybelog");
    mkdirSync(dir, { recursive: true });
    writeFileSync(join(dir, "harness.toml"), `[connection]\nserver = "${server}"\nvybelog_bin = "${BIN}"\n${extra}`);
  }

  /**
   * The arguments every `claude` of this harness takes: the mod; vybelog's MCP
   * server at this project's endpoint, as register-project.sh registers it; and no
   * auto mode.
   */
  args(): string[] {
    const mcp = JSON.stringify({ mcpServers: { vybelog: { type: "http", url: `${this.base}/mcp/${this.o.project}` } } });
    return [
      ...(this.o.installed ? [] : ["--plugin-dir", PLUGIN]),
      "--mcp-config",
      `'${mcp}'`,
      "--permission-mode",
      "default",
      "--allowedTools=Bash,Agent,mcp__vybelog",
    ];
  }

  /** A `claude -p` run: its exit code and output. */
  async run(prompt: string, env: Record<string, string> = {}) {
    const started = performance.now();
    const child = Bun.spawn([CLAUDE, "-p", prompt, ...this.args().map((a) => a.replace(/^'(.*)'$/s, "$1"))], {
      cwd: this.proj,
      env: this.env(env),
      stdin: "ignore",
      stdout: "pipe",
      stderr: "pipe",
    });
    const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
    return { code, out, err, wallMs: performance.now() - started };
  }

  /** A tool call through vybelog-mcp's streamable HTTP endpoint, for fixtures. */
  async mcp(tool: string, args: Record<string, unknown>): Promise<string> {
    const url = `${this.base}/mcp/${this.o.project}`;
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
}

export async function until<T>(f: () => Promise<T | undefined> | T | undefined, ms = 10_000): Promise<T | undefined> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f();
    if (v !== undefined || Date.now() > end) return v;
    await Bun.sleep(150);
  }
}

export const idIn = (text: string, prefix: string) => text.match(new RegExp(`${prefix}-[0-9a-f]{12}`))?.[0] ?? "";
