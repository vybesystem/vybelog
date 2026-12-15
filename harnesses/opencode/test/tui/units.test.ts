// The opencode interface's own logic (docs/08 §7): its keys, the status item's
// counts, and the rules for how opencode loads its modules. The logic every
// harness shares is tested in harnesses/shared.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";

import type { StatusDto } from "@vybelog/harness/api";
import { actionOf, BINDINGS, KeyHub, keysOf } from "../../src/tui/keys";
import { items } from "../../src/tui/status";

describe("keys (docs/08 §7.4)", () => {
  test("each action's keys, and a typing screen keeps text keys as text", () => {
    expect(actionOf("j", false)).toBe("down");
    expect(actionOf("down", false)).toBe("down");
    expect(actionOf("return", false)).toBe("open");
    expect(actionOf("escape", false)).toBe("back");
    expect(actionOf("/", false)).toBe("find");
    expect(actionOf("2", false)).toBe("view2");
    expect(actionOf("a", false)).toBe("act");
    // On a line: arrows, enter, esc and tab still act; letters are text.
    expect(actionOf("j", "line")).toBeUndefined();
    expect(actionOf("s", "line")).toBeUndefined();
    expect(actionOf("1", "line")).toBeUndefined();
    expect(actionOf("backspace", "line")).toBeUndefined();
    expect(actionOf("down", "line")).toBe("down");
    expect(actionOf("escape", "line")).toBe("back");
    expect(keysOf("find", "line")).toEqual([]);
    // In lines of text only Esc and the chords act: the arrows and Enter edit.
    expect(actionOf("down", "text")).toBeUndefined();
    expect(actionOf("return", "text")).toBeUndefined();
    expect(actionOf("escape", "text")).toBe("back");
    expect(actionOf("s", "text", true)).toBe("save");
    expect(actionOf("s", "text")).toBeUndefined();
    for (const b of Object.values(BINDINGS)) expect(b.keys).not.toContain(" ");
  });

  test("the screen shown last takes the keys, and gives them back", () => {
    const hub = new KeyHub();
    const seen: string[] = [];
    const a = hub.take((x) => (seen.push(`a:${x}`), true));
    expect(hub.active()).toBe(true);
    const b = hub.take((x) => (seen.push(`b:${x}`), true), () => "line");
    expect(hub.typing()).toBe("line");
    hub.dispatch("up");
    b();
    hub.dispatch("down");
    a();
    expect(hub.dispatch("open")).toBe(false);
    expect(hub.active()).toBe(false);
    expect(seen).toEqual(["b:up", "a:down"]);
  });
});

describe("the status item (docs/08 §7.1)", () => {
  const status: StatusDto = {
    at: "c",
    ready: true,
    open_questions: 2,
    directives: 1,
    contradictions: 0,
    owed_open: 14,
    holds: ["vm", "heavy"],
  };
  test("its counts, a count of nothing left out, and heavy or cpu held", () => {
    const all = ["health", "questions", "directives", "contradictions", "owed", "holds"];
    expect(items(status, all).map((i) => i.text)).toEqual(["?2", "⚑1", "OW14", "heavy"]);
    expect(items(status, ["questions"]).map((i) => i.text)).toEqual(["?2"]);
  });
});

describe("modules as opencode loads them (docs/08 §6.1)", () => {
  // opencode maps `solid-js` and `@opentui/*` to its own copies only in the `.tsx`
  // files it compiles; a `.ts` file importing them gets the plugin's own copies,
  // and then nothing it makes reaches the screen.
  test("every module that imports Solid or OpenTUI at run time is .tsx", () => {
    const src = join(import.meta.dir, "../../src");
    const found: string[] = [];
    for (const f of new Bun.Glob("**/*.ts").scanSync({ cwd: src })) {
      for (const line of readFileSync(join(src, f), "utf8").split("\n")) {
        if (/^import (?!type\b)/.test(line) && /from "(solid-js|@opentui\/)/.test(line)) found.push(`${f}: ${line}`);
      }
    }
    expect(found).toEqual([]);
  });

  // No host renderables (docs/08 §6.1): of opencode's packages the interface
  // imports only types; what it draws is OpenTUI's own elements.
  test("the interface imports nothing of opencode's at run time", () => {
    const src = join(import.meta.dir, "../../src/tui");
    const found: string[] = [];
    for (const f of new Bun.Glob("**/*.{ts,tsx}").scanSync({ cwd: src })) {
      for (const line of readFileSync(join(src, f), "utf8").split("\n")) {
        if (/^import (?!type\b)/.test(line) && /from "@opencode\//.test(line)) found.push(`${f}: ${line}`);
      }
    }
    expect(found).toEqual([]);
  });
});
