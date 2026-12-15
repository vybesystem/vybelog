// `scripts/install.sh --opencode`, run into a
// home of its own and never the user's, builds the plugin and links it into
// opencode's plugin directory. opencode then loads both parts from that link
// alone, with no entry in its configuration, and `--remove-opencode` takes it out.
// The installer builds the release binaries, so a first run takes minutes. Run
// with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";
import { existsSync, lstatSync, mkdirSync, readFileSync, readlinkSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

import { E2E, Harness, PLUGIN, REPO } from "./harness";
import { hasTmux, Tmux } from "./tmux";

const OPENCODE = process.env.OPENCODE_BIN ?? join(homedir(), ".opencode/bin/opencode");
const h = new Harness({
  db: "vybelog_e2e_opencode_install",
  mcpPort: 8443,
  mockPort: 8444,
  name: "install",
  project: "oc-install",
  scripts: { "INSTALL-HELLO": ["hello from the mock"] },
  installed: true,
});
const tm = new Tmux(`vybelog-install-${process.pid}`, "install");
const home = () => join(h.root, "home");
const link = () => join(h.xdg.XDG_CONFIG_HOME, "opencode/plugins/vybelog");
const settings = () => join(h.xdg.XDG_CONFIG_HOME, "vybelog/harness.toml");
const linked = () => lstatSync(link(), { throwIfNoEntry: false })?.isSymbolicLink() === true;
/** What a session started as the installed user is run with: the CLI from the settings. */
const asUser = () => ({ HOME: home(), VYBELOG_BIN: "" });

/** The installer, as a user whose home is the harness's, Claude Code's parts left out. */
async function install(args: string[], env: Record<string, string> = {}) {
  const p = Bun.spawn(["bash", join(REPO, "scripts/install.sh"), ...args], {
    cwd: REPO,
    env: {
      ...process.env,
      HOME: home(),
      // The toolchains and caches stay where they are: only what is installed moves.
      CARGO_HOME: process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
      RUSTUP_HOME: process.env.RUSTUP_HOME ?? join(homedir(), ".rustup"),
      BUN_INSTALL_CACHE_DIR: process.env.BUN_INSTALL_CACHE_DIR ?? join(homedir(), ".bun/install/cache"),
      ...h.xdg,
      ...h.tier0,
      MCP_BIND: `127.0.0.1:${h.o.mcpPort}`,
      OPENCODE_BIN: OPENCODE,
      ...env,
    },
    stdout: "pipe",
    stderr: "pipe",
  });
  const [out, err, code] = await Promise.all([new Response(p.stdout).text(), new Response(p.stderr).text(), p.exited]);
  return { code, out: `${out}${err}` };
}

describe.skipIf(!E2E)("install.sh --opencode (docs/08)", () => {
  beforeAll(async () => {
    await h.start();
    mkdirSync(home(), { recursive: true, mode: 0o700 });
    await h.mcp("remember", { kind: "question", text: "install: which port does the stub use?", agent: "e2e" });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("installs the binaries, links the plugin and names the server in the settings; again, it changes nothing", async () => {
    const r = await install(["--opencode", "--no-hooks", "--no-mcp"]);
    expect(r.code, r.out).toBe(0);
    for (const b of ["vybelog", "vybelog-mcp"]) expect(existsSync(join(home(), ".local/bin", b))).toBe(true);
    expect(linked()).toBe(true);
    expect(readlinkSync(link())).toBe(PLUGIN);
    expect(readFileSync(settings(), "utf8")).toBe(`[connection]\nserver = "http://127.0.0.1:8443"\nvybelog_bin = "${home()}/.local/bin/vybelog"\n`);
    expect(r.out).toContain("opencode service restart");
    // The installed opencode is the one the plugin is built against.
    expect(r.out).not.toContain("the plugin is built against");
    // Claude Code's parts were left out, and nothing was written for them.
    expect(existsSync(join(home(), ".claude"))).toBe(false);

    const again = await install(["--opencode", "--no-hooks", "--no-mcp", "--no-build"]);
    expect(again.code, again.out).toBe(0);
    expect(again.out).toContain(`kept ${settings()} as it is`);
    expect(readlinkSync(link())).toBe(PLUGIN);
  }, 1_200_000);

  test("opencode loads the server part from the link alone: the tools and the briefing", async () => {
    const r = await h.run("INSTALL-HELLO", asUser());
    expect(r.code, r.err).toBe(0);
    const first = h.seen.find((s) => s.user.includes("INSTALL-HELLO"));
    expect(first?.tools).toContain("vybelog_recall");
    expect(first?.system).toContain("install: which port does the stub use?");
  }, 60_000);

  test.skipIf(!hasTmux)("and the TUI part: the status item, with the open question", async () => {
    await tm.start(`${OPENCODE} --standalone`, h.proj, {
      ...h.xdg,
      ...h.tier0,
      ...asUser(),
      VYBELOG_DOLT_URL: h.graph,
      TERM: "xterm-256color",
      COLORTERM: "truecolor",
    });
    await tm.until("vybelog ● ?1", { ms: 30_000 });
    await tm.kill();
  }, 45_000);

  test("--remove-opencode takes the link out and keeps the settings; opencode then runs without vybelog", async () => {
    const r = await install(["--remove-opencode"]);
    expect(r.code, r.out).toBe(0);
    expect(linked()).toBe(false);
    expect(existsSync(settings())).toBe(true);
    await h.run("INSTALL-HELLO", asUser());
    const last = h.seen.filter((s) => s.user.includes("INSTALL-HELLO")).at(-1);
    expect(last?.tools.length).toBeGreaterThan(0);
    expect(last?.tools).not.toContain("vybelog_recall");

    // What the installer did not make, it neither removes nor replaces.
    mkdirSync(link());
    expect((await install(["--remove-opencode"])).code).toBe(1);
    expect((await install(["--opencode", "--no-hooks", "--no-mcp", "--no-build"])).code).toBe(1);
    expect(lstatSync(link()).isDirectory()).toBe(true);
  }, 90_000);
});
