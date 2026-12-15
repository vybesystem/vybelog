// `scripts/install.sh --claude-mod`, run in a
// home and a Claude Code configuration of their own and never the person's, adds
// the folder marketplace and installs the mod read from this checkout; a `claude`
// session then loads it with no --plugin-dir; `--remove-claude-mod` takes it out.
// The installer builds the release binaries, so a first run takes minutes. Run
// with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

import { CLAUDE, E2E, Harness, idIn, PLUGIN, REPO } from "./harness";

const h = new Harness({ db: "vybelog_e2e_claude_install", mcpPort: 8463, mockPort: 8464, name: "install", project: "cc-install", scripts: {}, installed: true });
const home = () => join(h.root, "home");
const settings = () => join(h.xdg.XDG_CONFIG_HOME!, "vybelog/harness.toml");
let node = "";

/** The installer, as a user whose home is the harness's, Claude Code's hooks and MCP left out. */
async function install(args: string[]) {
  const p = Bun.spawn(["bash", join(REPO, "scripts/install.sh"), ...args], {
    cwd: REPO,
    env: {
      ...h.env(),
      HOME: home(),
      // The toolchains and caches stay where they are: only what is installed moves.
      CARGO_HOME: process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
      RUSTUP_HOME: process.env.RUSTUP_HOME ?? join(homedir(), ".rustup"),
      MCP_BIND: `127.0.0.1:${h.o.mcpPort}`,
    },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [out, err, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
  return { code, out: `${out}${err}` };
}

async function plugins(): Promise<string> {
  const p = Bun.spawn([CLAUDE, "plugin", "list"], { env: h.env(), stdout: "pipe", stderr: "pipe" });
  return new Response(p.stdout).text();
}

/** A session with no --plugin-dir: whether the installed mod expanded the reference. */
async function expanded(marker: string): Promise<boolean> {
  const r = await h.run(`${marker} what about vybelog:${node}`);
  expect(r.code, r.err).toBe(0);
  return !!h.seen.find((x) => x.user.includes(marker))?.user.includes("<vybelog-references>");
}

describe.skipIf(!E2E)("install.sh --claude-mod (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    mkdirSync(home(), { recursive: true, mode: 0o700 });
    node = idIn(await h.mcp("remember", { text: "install: the stub listens on 9200", config_name: "install", config_values: { repo: "install" }, agent: "e2e" }), "clm");
  }, 60_000);

  afterAll(() => h.stop());

  test("installs the mod from the checkout, names the server in the settings; again, it changes nothing", async () => {
    const r = await install(["--claude-mod", "--no-hooks", "--no-mcp"]);
    expect(r.code, r.out).toBe(0);
    expect(r.out).toContain(`installed vybelog@vybelog-local, read from ${PLUGIN}`);
    expect(r.out).not.toContain("the mod is built against");
    const listed = await plugins();
    expect(listed).toContain("vybelog@vybelog-local");
    expect(listed).toContain(`Read from: ${PLUGIN}`);
    expect(readFileSync(settings(), "utf8")).toContain('server = "http://127.0.0.1:8463"');
    // The person's own Claude Code configuration is not where it went.
    expect(existsSync(join(home(), ".claude"))).toBe(false);
    const again = await install(["--claude-mod", "--no-hooks", "--no-mcp", "--no-build"]);
    expect(again.code, again.out).toBe(0);
    expect(again.out).toContain(`kept ${settings()} as it is`);
  }, 1_200_000);

  test("a session with no --plugin-dir loads the installed mod", async () => {
    expect(await expanded("INSTALL-ONE")).toBe(true);
  }, 60_000);

  test("--remove-claude-mod takes it out, and twice is harmless; sessions then run without it", async () => {
    const r = await install(["--remove-claude-mod"]);
    expect(r.code, r.out).toBe(0);
    expect(r.out).toContain("uninstalled vybelog@vybelog-local");
    expect(await plugins()).not.toContain("vybelog@vybelog-local");
    expect(existsSync(settings())).toBe(true);
    const twice = await install(["--remove-claude-mod"]);
    expect(twice.code, twice.out).toBe(0);
    expect(twice.out).toContain("was not installed");
    expect(await expanded("INSTALL-TWO")).toBe(false);
  }, 60_000);
});
