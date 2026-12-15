// Generates src/api.ts from src/api.schema.json (docs/08 §4.5), which
// vybelog-mcp's tests/api_schema.rs writes from the API's own types.
// Run: `bun run gen:api`. test/api.test.ts fails while api.ts is stale.
//
// It reads only the shapes schemars writes for this API: objects of named
// properties, arrays, nullable types, `$ref`s into `$defs`, and the generic
// `Page<T>`, which schemars names Page, Page2, ... and which becomes one
// TypeScript generic.

import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

type Schema = {
  type?: string | string[];
  $ref?: string;
  items?: Schema;
  properties?: Record<string, Schema>;
  required?: string[];
  description?: string;
  anyOf?: Schema[];
  oneOf?: Schema[];
  $defs?: Record<string, Schema>;
  enum?: unknown[];
};

const isPage = (name: string) => /^Page\d*$/.test(name);

export function generate(root: Schema): string {
  const defs = root.$defs ?? {};
  const ref = (r: string): string => {
    const name = r.replace("#/$defs/", "");
    if (isPage(name)) return `Page<${ts(defs[name].properties!.items.items!)}>`;
    return name;
  };
  const ts = (s: Schema): string => {
    if (s.$ref) return ref(s.$ref);
    const union = s.anyOf ?? s.oneOf;
    if (union) return union.map(ts).join(" | ");
    if (s.enum) return s.enum.map((v) => JSON.stringify(v)).join(" | ");
    const types = Array.isArray(s.type) ? s.type : s.type ? [s.type] : [];
    if (!types.length) return "unknown";
    return types
      .map((t) => {
        switch (t) {
          case "string":
            return "string";
          case "integer":
          case "number":
            return "number";
          case "boolean":
            return "boolean";
          case "null":
            return "null";
          case "array":
            return s.items ? `${wrap(ts(s.items))}[]` : "unknown[]";
          case "object":
            return s.properties ? inline(s) : "Record<string, unknown>";
          default:
            return "unknown";
        }
      })
      .join(" | ");
  };
  const wrap = (t: string) => (t.includes(" ") ? `(${t})` : t);
  const doc = (d: string | undefined, indent: string) =>
    d ? `${indent}/** ${d.replace(/\*\//g, "*\\/").replace(/\n+/g, ` `)} */\n` : "";
  const fields = (s: Schema, indent: string) =>
    Object.entries(s.properties ?? {})
      .map(([k, v]) => {
        const optional = !(s.required ?? []).includes(k);
        return `${doc(v.description, indent)}${indent}${k}${optional ? "?" : ""}: ${ts(v)};\n`;
      })
      .join("");
  const inline = (s: Schema) => `{\n${fields(s, "    ")}  }`;

  let out =
    "// GENERATED FILE - do not edit. `bun run gen:api` writes it from api.schema.json,\n" +
    "// which vybelog-mcp's tests/api_schema.rs writes from the JSON API's types.\n\n";
  const page = Object.entries(defs).find(([n]) => isPage(n))?.[1];
  if (page) {
    out += `${doc(page.description, "")}export interface Page<T> {\n${fields(page, "  ").replace(/: [A-Za-z<>]+\[\];\n/, ": T[];\n")}}\n\n`;
  }
  for (const [name, s] of Object.entries(defs).sort(([a], [b]) => a.localeCompare(b))) {
    if (isPage(name)) continue;
    out += `${doc(s.description, "")}export interface ${name} {\n${fields(s, "  ")}}\n\n`;
  }
  out += "// What each read returns.\n";
  for (const [k, v] of Object.entries(root.properties ?? {})) {
    const alias = k.replace(/(^|_)([a-z])/g, (_m, _u, c: string) => c.toUpperCase()) + "Response";
    out += `export type ${alias} = ${ts(v)};\n`;
  }
  return out;
}

export const SCHEMA = join(import.meta.dir, "../src/api.schema.json");
export const OUTPUT = join(import.meta.dir, "../src/api.ts");

if (import.meta.main) {
  writeFileSync(OUTPUT, generate(JSON.parse(readFileSync(SCHEMA, "utf8"))));
  console.log(`wrote ${OUTPUT}`);
}
