// The API client and its generated types (docs/08 §4): the types are what the
// generator writes from the committed schema; the stream's frames parse; a read's
// failure says whether vybelog or its graph did not answer.

import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";

import { generate, OUTPUT, SCHEMA } from "../scripts/gen-api";
import { healthOf, parseFrames } from "../src/api-client";

describe("the API's generated types (docs/08 §4.5)", () => {
  test("api.ts is what gen:api writes from the committed schema", () => {
    const fresh = generate(JSON.parse(readFileSync(SCHEMA, "utf8")));
    expect(readFileSync(OUTPUT, "utf8")).toBe(fresh);
  });
});

describe("the event stream's frames", () => {
  test("complete frames are parsed and the rest is kept", () => {
    const { frames, rest } = parseFrames('id: a\nevent: node\ndata: {"x":1}\n\n: keep-alive\n\nid: b\nevent: node\ndata: {"x"');
    expect(frames).toEqual([{ id: "a", event: "node", data: '{"x":1}' }]);
    expect(rest).toBe('id: b\nevent: node\ndata: {"x"');
  });
});

describe("health", () => {
  test("from a read: answered, the graph down, or vybelog down", () => {
    expect(healthOf({ ok: true, value: 1 })).toBe("up");
    expect(healthOf({ ok: false, status: 500, error: "database" })).toBe("graph-down");
    expect(healthOf({ ok: false, error: "refused" })).toBe("down");
    expect(healthOf({ ok: false, late: true, error: "no answer in 2000 ms" })).toBe("slow");
    expect(healthOf({ ok: false, status: 404, error: "no node" })).toBe("up");
  });
});

describe("what a harness that is not Bun can load", () => {
  // A Claude Code mod has neither Bun nor Node: of the shared sources only the
  // settings file's reader may use them.
  test("no shared source but settings-file.ts uses Bun or Node", () => {
    const src = `${import.meta.dir}/../src`;
    const found: string[] = [];
    for (const f of new Bun.Glob("**/*.ts").scanSync({ cwd: src })) {
      if (f === "settings-file.ts") continue;
      const text = readFileSync(`${src}/${f}`, "utf8");
      if (/\bBun\.|from "node:|process\./.test(text)) found.push(f);
    }
    expect(found).toEqual([]);
  });
});
