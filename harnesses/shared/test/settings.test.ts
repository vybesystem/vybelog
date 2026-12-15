// The settings (docs/08 §6.2): one schema with a default for every key, a file
// read over the defaults with each wrong value reported, a save that keeps what
// the schema does not name, and a settings screen's model of a key.

import { describe, expect, test } from "bun:test";

import { linesOf, pressed, ranges, selectable, typed } from "../src/model/settings";
import { defaults, invalid, SCHEMA, toToml } from "../src/settings";
import { loadSettings, type SaveIo, saveSettings, settingsPath } from "../src/settings-file";

describe("the settings file (docs/08 §6.2)", () => {
  test("no file is the defaults", () => {
    const missing = () => {
      throw Object.assign(new Error("gone"), { code: "ENOENT" });
    };
    const { settings, problems } = loadSettings({}, missing, "/home/u");
    expect(settings).toEqual(defaults("/home/u"));
    expect(problems).toEqual([]);
  });

  test("the file overrides, a wrong type is reported and defaulted, VYBELOG_BIN wins", () => {
    const toml = '[connection]\nserver = "http://127.0.0.1:9000"\n[agent]\nbriefing_tokens = "many"\nwake_on_answer = "always"\ncommit_seeding = false\n[interface]\nrows = 5\n';
    const { settings, problems } = loadSettings({ VYBELOG_BIN: "/opt/vybelog" }, () => toml, "/home/u");
    expect(settings.connection.server).toBe("http://127.0.0.1:9000");
    expect(settings.connection.vybelog_bin).toBe("/opt/vybelog");
    expect(settings.agent.commit_seeding).toBe(false);
    expect(settings.agent.briefing_tokens).toBe(400);
    expect(settings.agent.wake_on_answer).toBe("idle");
    expect(problems.length).toBe(2);
  });

  test("a file that does not parse is reported, and the defaults stand", () => {
    const { settings, problems } = loadSettings({}, () => "[connection\nserver = ", "/home/u");
    expect(settings).toEqual(defaults("/home/u"));
    expect(problems.length).toBe(1);
    expect(problems[0]).toStartWith("/home/u/.config/vybelog/harness.toml: ");
  });

  test("the file is harness.toml, under XDG_CONFIG_HOME when it is absolute", () => {
    expect(settingsPath({ XDG_CONFIG_HOME: "/x/cfg" }, "/home/u")).toBe("/x/cfg/vybelog/harness.toml");
    expect(settingsPath({ XDG_CONFIG_HOME: "rel" }, "/home/u")).toBe("/home/u/.config/vybelog/harness.toml");
  });
});

describe("the settings schema (docs/08 §6.2)", () => {
  test("every key of the schema has a default it allows, and every default a key", () => {
    const d = defaults("/home/u") as unknown as Record<string, Record<string, unknown>>;
    for (const s of SCHEMA) {
      for (const f of s.fields) expect(invalid(f.spec, d[s.key]![f.key])).toBeUndefined();
      expect(Object.keys(d[s.key]!).sort()).toEqual(s.fields.map((f) => f.key).sort());
    }
    expect(Object.keys(d).sort()).toEqual(SCHEMA.map((s) => s.key as string).sort());
  });

  test("a value outside its key's range or choices is reported, and its default stands", () => {
    const toml = '[interface]\nexplorer_depth = 9\ndensity = "roomy"\nviews = ["owed", "inbox", "bogus"]\n[ambient]\nstatus_items = ["holds", "health"]\n';
    const { settings, problems } = loadSettings({}, () => toml, "/home/u");
    expect(settings.interface.explorer_depth).toBe(2);
    expect(settings.interface.density).toBe("comfortable");
    expect(settings.interface.views).toEqual(["inbox", "tracks", "owed", "machine"]);
    // A set is kept in the schema's order.
    expect(settings.ambient.status_items).toEqual(["health", "holds"]);
    expect(problems.length).toBe(3);
  });

  test("a save writes the changes and keeps what the schema does not name", () => {
    const files = new Map<string, string>();
    const io: SaveIo = {
      read: (p) => {
        const t = files.get(p);
        if (t === undefined) throw Object.assign(new Error("gone"), { code: "ENOENT" });
        return t;
      },
      write: (p, t) => void files.set(p, t),
    };
    const env = { XDG_CONFIG_HOME: "/x" };
    files.set("/x/vybelog/harness.toml", '[connection]\nserver = "http://127.0.0.1:9"\n[opencode]\nkept = "yes"\nnested = { a = 1 }\n');
    const path = saveSettings({ "scope.all_projects": true, "notify.events": ["question"], "agent.briefing_tokens": 800 }, env, "/home/u", io);
    expect(path).toBe("/x/vybelog/harness.toml");
    const text = files.get(path)!;
    const back = Bun.TOML.parse(text) as Record<string, Record<string, unknown>>;
    expect(back.connection!.server).toBe("http://127.0.0.1:9");
    expect(back.scope!.all_projects).toBe(true);
    expect(back.notify!.events).toEqual(["question"]);
    expect(back.opencode).toEqual({ kept: "yes", nested: { a: 1 } });
    const { settings, problems } = loadSettings(env, (p) => io.read(p), "/home/u");
    expect(problems).toEqual([]);
    expect(settings.agent.briefing_tokens).toBe(800);
    expect(() => saveSettings({ "interface.rows": 2 }, env, "/home/u", io)).toThrow(/from 5 to 500/);
    expect(() => saveSettings({ "nope.key": 1 }, env, "/home/u", io)).toThrow(/not a setting/);
    expect(toToml({ a: { "odd key": "x" } })).toContain('"odd key" = "x"');
  });
});

describe("a settings screen's model of a key (docs/08 §7.6)", () => {
  test("the lines a section shows, and what a press makes of a value", () => {
    const notify = SCHEMA.find((s) => s.key === "notify")!;
    const ls = linesOf(notify);
    expect(ls[0]).toMatchObject({ kind: "label" });
    expect(ls.filter((l) => l.kind === "option").length).toBe(9);
    expect(selectable(ls)).not.toContain(0);
    expect(pressed({ type: "bool" }, true)).toBe(false);
    expect(pressed({ type: "enum", options: ["a", "b", "c"] }, "c")).toBe("a");
    expect(pressed({ type: "set", options: ["a", "b", "c"] }, ["c"], "a")).toEqual(["a", "c"]);
    expect(pressed({ type: "set", options: ["a", "b"] }, ["a", "b"], "a")).toEqual(["b"]);
    expect(typed({ type: "int", min: 1, max: 9 }, " 7 ")).toBe(7);
    expect(typed({ type: "int", min: 1, max: 9 }, "seven")).toBeUndefined();
    expect(ranges([13, 2, 3, 4, 5, 10, 11, 12, 0])).toBe("0,2-5,10-13");
    expect(ranges([])).toBe("");
  });
});
