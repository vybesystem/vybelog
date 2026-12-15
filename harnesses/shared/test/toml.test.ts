// The settings file's TOML reader (docs/09 §4), against Bun's own parser: what the
// settings writer emits, what a person writes by hand, and what it refuses.

import { describe, expect, test } from "bun:test";

import { defaults, toToml, withChanges } from "../src/settings";
import { parseToml } from "../src/toml";

const same = (text: string) => expect(parseToml(text)).toEqual(Bun.TOML.parse(text) as Record<string, unknown>);

describe("the TOML reader (docs/09 §4)", () => {
  test("reads what the settings writer emits as Bun does", () => {
    same(toToml(defaults("/home/p") as unknown as Record<string, unknown>));
    const changed = withChanges({ connection: { server: "http://127.0.0.1:9" }, extra: { kept: [1, 2] } }, {
      "notify.events": ["question", "directive"],
      "agent.wake_on_answer": "off",
      "interface.rows": 40,
    });
    same(toToml(changed));
  });

  test("reads a file written by hand: comments, dotted keys, every string, arrays over lines, inline tables", () => {
    same(`# the harnesses' settings
[connection]
server = "http://127.0.0.1:8377"   # the default
vybelog_bin = '/home/p/.local/bin/vybelog'

[scope]
project = ""
"quoted key" = "a \\"quoted\\" value and \\u00e9"
dotted.inner = 3
all_projects = false

[notify]
events = [
  "question",   # one
  "directive",
]
queue_wait_min = 1_000
ratio = 0.25
big = 1e3
neg = -7

[interface.nested]
inline = { a = 1, b = "two", c = [true, false] }
raw = '''no \\escapes here'''
`);
  });

  test("follows the spec where Bun's parser does not: a multi-line string's first newline, a line-ending backslash, \\t", () => {
    // Bun keeps the newline after the opening quotes, keeps the joined line's
    // whitespace, and reads \t as a form feed; the settings writer emits none of them.
    expect(parseToml('multi = """\nfirst line\nsecond \\\n   joined"""\ntab = "a\\tb"\n')).toEqual({
      multi: "first line\nsecond joined",
      tab: "a\tb",
    });
  });

  test("an empty file and a file of comments are empty tables", () => {
    expect(parseToml("")).toEqual({});
    expect(parseToml("# nothing\n\n   # more\n")).toEqual({});
  });

  test("refuses, saying the line, what it cannot read", () => {
    expect(() => parseToml('[a]\nx = "open\n')).toThrow(/line 2: a string is not closed/);
    expect(() => parseToml("[a]\nx = 1\nx = 2\n")).toThrow(/line 3: x is set twice/);
    expect(() => parseToml("[a]\n[a]\n")).toThrow(/line 2: \[a\] is defined twice/);
    expect(() => parseToml("[[a]]\n")).toThrow(/arrays of tables are not read/);
    expect(() => parseToml("when = 2026-12-13\n")).toThrow(/dates and times are not read/);
    expect(() => parseToml("x = 1 y = 2\n")).toThrow(/line 1: expected the end of the line/);
    expect(() => parseToml("x = [1 2]\n")).toThrow(/in an array/);
    expect(() => parseToml("x = 012\n")).toThrow(/may not start with 0/);
  });
});
