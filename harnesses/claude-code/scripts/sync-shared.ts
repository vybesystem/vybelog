// Writes the plugin's copy of the shared package (docs/09 §5). A hooks module
// imports only its own files, so harnesses/shared/src travels inside the plugin,
// as plugin/hooks/shared. It writes the plugin's skill too: the opencode plugin's,
// with Claude Code's names for vybelog's tools (docs/09 §3). Both are committed;
// test/sync.test.ts fails when either differs from its source. Run with `bun run sync`.

import { mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";

export const FROM = resolve(import.meta.dir, "../../shared/src");
export const TO = resolve(import.meta.dir, "../plugin/hooks/shared");
export const SKILL_FROM = resolve(import.meta.dir, "../../opencode/skill/vybelog/SKILL.md");
// Named `guide`, so it is /vybelog:guide: a skill named after the plugin would take
// /vybelog from the plugin's own command.
export const SKILL_TO = resolve(import.meta.dir, "../plugin/skills/guide/SKILL.md");
/** What runs on Bun alone, and what is not code. */
const LEFT_OUT = new Set(["settings-file.ts", "api.schema.json"]);

function walk(dir: string): string[] {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? walk(path) : [path];
  });
}

/** What the copy holds: each file's path under the copy, and its text. */
export function wanted(): Map<string, string> {
  const out = new Map<string, string>();
  for (const path of walk(FROM)) {
    const rel = relative(FROM, path);
    if (!LEFT_OUT.has(rel) && rel.endsWith(".ts")) out.set(rel, readFileSync(path, "utf8"));
  }
  return out;
}

/** What the copy holds now. */
export function present(): Map<string, string> {
  const out = new Map<string, string>();
  try {
    for (const path of walk(TO)) out.set(relative(TO, path), readFileSync(path, "utf8"));
  } catch {
    // No copy yet.
  }
  return out;
}

/** The skill as Claude Code's agents read it: its tools are `mcp__vybelog__<tool>`. */
export function wantedSkill(): string {
  return readFileSync(SKILL_FROM, "utf8")
    .replace(/^name: vybelog$/m, "name: guide")
    .replace(/\bvybelog_(recall|remember|link|hold|branch)\b/g, "mcp__vybelog__$1");
}

export function sync(): number {
  rmSync(TO, { recursive: true, force: true });
  const files = wanted();
  for (const [rel, text] of files) {
    mkdirSync(dirname(join(TO, rel)), { recursive: true });
    writeFileSync(join(TO, rel), text);
  }
  mkdirSync(dirname(SKILL_TO), { recursive: true });
  writeFileSync(SKILL_TO, wantedSkill());
  return files.size + 1;
}

if (import.meta.main) console.log(`wrote ${sync()} files to ${relative(process.cwd(), TO)}`);
