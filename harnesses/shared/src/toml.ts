// A TOML reader for the settings file, for a harness with no TOML parser of its
// own (a Claude Code mod: docs/09 §4). It reads what the settings writer emits and
// what a person writes by hand in such a file: tables and dotted tables, bare,
// quoted and dotted keys, strings of all four kinds, integers, floats, booleans,
// arrays and inline tables, with comments anywhere a comment may stand. Dates and
// arrays of tables are refused by name. A file it cannot read throws, saying the
// line.

type Table = Record<string, unknown>;

export function parseToml(text: string): Table {
  return new Reader(text).document();
}

class Reader {
  private at = 0;
  private readonly root: Table = {};
  private readonly defined = new Set<Table>();

  constructor(private readonly s: string) {}

  document(): Table {
    let table = this.root;
    for (;;) {
      this.blank();
      if (this.at >= this.s.length) return this.root;
      if (this.s[this.at] === "[") {
        if (this.s[this.at + 1] === "[") this.fail("arrays of tables are not read");
        this.at++;
        this.space();
        const path = this.key();
        this.space();
        this.expect("]");
        table = this.open(this.root, path, true);
        this.endLine();
        continue;
      }
      const path = this.key();
      this.space();
      this.expect("=");
      this.space();
      this.assign(table, path, this.value());
      this.endLine();
    }
  }

  private fail(why: string): never {
    const line = this.s.slice(0, this.at).split("\n").length;
    throw new Error(`line ${line}: ${why}`);
  }

  private expect(c: string) {
    if (this.s[this.at] !== c) this.fail(`expected "${c}", found ${this.s[this.at] === undefined ? "the end" : JSON.stringify(this.s[this.at])}`);
    this.at++;
  }

  /** Spaces and tabs. */
  private space() {
    while (this.s[this.at] === " " || this.s[this.at] === "\t") this.at++;
  }

  /** Blank lines and comment lines. */
  private blank() {
    for (;;) {
      this.space();
      const c = this.s[this.at];
      if (c === "#") this.comment();
      else if (c === "\n" || c === "\r") this.at++;
      else return;
    }
  }

  private comment() {
    while (this.at < this.s.length && this.s[this.at] !== "\n") this.at++;
  }

  /** What may end a line: spaces, a comment, the newline. */
  private endLine() {
    this.space();
    if (this.s[this.at] === "#") this.comment();
    if (this.s[this.at] === "\r") this.at++;
    if (this.at < this.s.length && this.s[this.at] !== "\n") this.fail(`expected the end of the line, found ${JSON.stringify(this.s[this.at])}`);
    this.at++;
  }

  /** Whitespace, newlines and comments, as an array or inline table may hold between values. */
  private gap() {
    for (;;) {
      this.space();
      const c = this.s[this.at];
      if (c === "#") this.comment();
      else if (c === "\n" || c === "\r") this.at++;
      else return;
    }
  }

  private key(): string[] {
    const path = [this.simpleKey()];
    for (;;) {
      this.space();
      if (this.s[this.at] !== ".") return path;
      this.at++;
      this.space();
      path.push(this.simpleKey());
    }
  }

  private simpleKey(): string {
    const c = this.s[this.at];
    if (c === '"') return this.basic();
    if (c === "'") return this.literal();
    const start = this.at;
    while (/[A-Za-z0-9_-]/.test(this.s[this.at] ?? "")) this.at++;
    if (this.at === start) this.fail("expected a key");
    return this.s.slice(start, this.at);
  }

  /** The table `path` names under `from`, made where missing. */
  private open(from: Table, path: string[], header: boolean): Table {
    let t = from;
    for (const k of path) {
      const next = t[k];
      if (next === undefined) t = t[k] = {} as Table;
      else if (next && typeof next === "object" && !Array.isArray(next)) t = next as Table;
      else this.fail(`${path.join(".")}: ${k} is already a value`);
    }
    if (header) {
      if (this.defined.has(t)) this.fail(`[${path.join(".")}] is defined twice`);
      this.defined.add(t);
    }
    return t;
  }

  private assign(table: Table, path: string[], value: unknown) {
    const last = path[path.length - 1]!;
    const into = this.open(table, path.slice(0, -1), false);
    if (last in into) this.fail(`${path.join(".")} is set twice`);
    into[last] = value;
  }

  private value(): unknown {
    const s = this.s;
    const c = s[this.at];
    if (c === '"') return s.startsWith('"""', this.at) ? this.multiBasic() : this.basic();
    if (c === "'") return s.startsWith("'''", this.at) ? this.multiLiteral() : this.literal();
    if (c === "[") return this.array();
    if (c === "{") return this.inline();
    if (s.startsWith("true", this.at) && !/[A-Za-z0-9_]/.test(s[this.at + 4] ?? "")) {
      this.at += 4;
      return true;
    }
    if (s.startsWith("false", this.at) && !/[A-Za-z0-9_]/.test(s[this.at + 5] ?? "")) {
      this.at += 5;
      return false;
    }
    return this.number();
  }

  private number(): number {
    const rest = this.s.slice(this.at);
    const special = /^[+-]?(inf|nan)\b/.exec(rest);
    if (special) {
      this.at += special[0].length;
      return special[1] === "nan" ? Number.NaN : special[0].startsWith("-") ? -Infinity : Infinity;
    }
    if (/^\d{4}-\d{2}-\d{2}/.test(rest) || /^\d{2}:\d{2}/.test(rest)) this.fail("dates and times are not read");
    const based = /^0([xob])([0-9A-Fa-f_]+)/.exec(rest);
    if (based) {
      this.at += based[0].length;
      const radix = { x: 16, o: 8, b: 2 }[based[1] as "x" | "o" | "b"];
      return Number.parseInt(based[2]!.replace(/_/g, ""), radix);
    }
    const m = /^[+-]?(\d[\d_]*)(\.\d[\d_]*)?([eE][+-]?\d[\d_]*)?/.exec(rest);
    if (!m || m[0] === "") this.fail(`expected a value, found ${JSON.stringify(rest.slice(0, 12))}`);
    if (/^[+-]?0\d/.test(m[0])) this.fail(`a number may not start with 0: ${m[0]}`);
    this.at += m[0].length;
    return Number(m[0].replace(/_/g, ""));
  }

  private basic(): string {
    this.expect('"');
    let out = "";
    for (;;) {
      const c = this.s[this.at];
      if (c === undefined || c === "\n") this.fail("a string is not closed");
      this.at++;
      if (c === '"') return out;
      out += c === "\\" ? this.escape() : c;
    }
  }

  private multiBasic(): string {
    this.at += 3;
    if (this.s[this.at] === "\n") this.at++;
    else if (this.s.startsWith("\r\n", this.at)) this.at += 2;
    let out = "";
    for (;;) {
      if (this.at >= this.s.length) this.fail("a string is not closed");
      if (this.s.startsWith('"""', this.at)) {
        // Up to two quotes may stand before the closing three.
        let n = 3;
        while (this.s[this.at + n] === '"' && n < 5) n++;
        out += '"'.repeat(n - 3);
        this.at += n;
        return out;
      }
      const c = this.s[this.at++]!;
      if (c !== "\\") {
        out += c;
        continue;
      }
      // A backslash at a line's end joins it to the next, past the whitespace.
      if (/^[ \t]*\r?\n/.test(this.s.slice(this.at))) {
        while (/[ \t\r\n]/.test(this.s[this.at] ?? "")) this.at++;
        continue;
      }
      out += this.escape();
    }
  }

  private escape(): string {
    const c = this.s[this.at++];
    switch (c) {
      case "b":
        return "\b";
      case "t":
        return "\t";
      case "n":
        return "\n";
      case "f":
        return "\f";
      case "r":
        return "\r";
      case "e":
        return "\x1b";
      case '"':
        return '"';
      case "\\":
        return "\\";
      case "u":
      case "U": {
        const n = c === "u" ? 4 : 8;
        const hex = this.s.slice(this.at, this.at + n);
        if (!new RegExp(`^[0-9A-Fa-f]{${n}}$`).test(hex)) this.fail(`a \\${c} escape needs ${n} hex digits`);
        this.at += n;
        return String.fromCodePoint(Number.parseInt(hex, 16));
      }
      default:
        this.fail(`unknown escape \\${c ?? ""}`);
    }
  }

  private literal(): string {
    this.expect("'");
    const end = this.s.indexOf("'", this.at);
    const nl = this.s.indexOf("\n", this.at);
    if (end < 0 || (nl >= 0 && nl < end)) this.fail("a string is not closed");
    const out = this.s.slice(this.at, end);
    this.at = end + 1;
    return out;
  }

  private multiLiteral(): string {
    this.at += 3;
    if (this.s[this.at] === "\n") this.at++;
    else if (this.s.startsWith("\r\n", this.at)) this.at += 2;
    const end = this.s.indexOf("'''", this.at);
    if (end < 0) this.fail("a string is not closed");
    let close = end + 3;
    while (this.s[close] === "'" && close - end < 5) close++;
    const out = this.s.slice(this.at, close - 3);
    this.at = close;
    return out;
  }

  private array(): unknown[] {
    this.expect("[");
    const out: unknown[] = [];
    for (;;) {
      this.gap();
      if (this.s[this.at] === "]") {
        this.at++;
        return out;
      }
      out.push(this.value());
      this.gap();
      if (this.s[this.at] === ",") this.at++;
      else if (this.s[this.at] !== "]") this.fail("expected \",\" or \"]\" in an array");
    }
  }

  private inline(): Table {
    this.expect("{");
    const out: Table = {};
    this.space();
    if (this.s[this.at] === "}") {
      this.at++;
      return out;
    }
    for (;;) {
      this.space();
      const path = this.key();
      this.space();
      this.expect("=");
      this.space();
      this.assign(out, path, this.value());
      this.space();
      if (this.s[this.at] === ",") {
        this.at++;
        continue;
      }
      this.expect("}");
      return out;
    }
  }
}
