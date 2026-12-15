// End to end: the band in Claude Code's own TUI,
// kept current by the event stream, `/vybelog` opening the pane, and a session
// with vybelog down running as if the mod were absent. Run with `bun run e2e`.

import { afterAll, beforeAll, describe, expect, test } from "bun:test";

import { hasTmux, Tmux } from "../../../opencode/test/e2e/tmux";
import { CLAUDE, E2E, Harness } from "./harness";

const h = new Harness({
  db: "vybelog_e2e_claude_band",
  mcpPort: 8451,
  mockPort: 8452,
  name: "band",
  project: "cc-band",
  scripts: { "BAND-HELLO": ["hello from the mock"] },
});
const tm = new Tmux(`vybelog-cc-band-${process.pid}`, "band");

describe.skipIf(!E2E || !hasTmux)("the band and the pane in Claude Code (docs/09)", () => {
  beforeAll(async () => {
    await h.start();
    await h.mcp("remember", { kind: "question", text: "band: which port?", agent: "e2e" });
    await tm.start(`${CLAUDE} ${h.args().join(" ")}`, h.proj, { ...h.env(), TERM: "xterm-256color" });
  }, 60_000);

  afterAll(async () => {
    await tm.kill();
    h.stop();
  });

  test("the band shows the open question, and the stream keeps it current", async () => {
    const s = await tm.until(/vybelog\s+●\s+\?1/, { ms: 30_000 });
    expect(s).toContain("open");
    await h.mcp("remember", { kind: "question", text: "band: and which host?", agent: "e2e" });
    await tm.until(/vybelog\s+●\s+\?2/, { ms: 8_000 });
  }, 45_000);

  test("/vybelog opens the pane with the keys, and q closes it", async () => {
    await tm.type("/vybelog", true);
    const s = await tm.until("● · project cc-band · main@");
    expect(s).toContain("q: close");
    await tm.keys("q");
    await tm.until("● · project cc-band · main@", { gone: true });
  }, 30_000);

  test("with vybelog down, a session runs as if the mod were absent", async () => {
    h.settings("", "http://127.0.0.1:1");
    try {
      const r = await h.run("BAND-HELLO are you there");
      expect(r.code, r.err).toBe(0);
      expect(r.out).toContain("hello from the mock");
      expect(r.wallMs).toBeLessThan(20_000);
    } finally {
      h.settings();
    }
  }, 40_000);
});
