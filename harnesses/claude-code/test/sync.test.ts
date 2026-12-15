// The plugin carries a copy of the shared package (docs/09 §5), since a hooks
// module imports only its own files. The copy is committed; this fails when it
// differs from harnesses/shared/src, and `bun run sync` writes it again.

import { expect, test } from "bun:test";

import { readFileSync } from "node:fs";

import { present, SKILL_TO, wanted, wantedSkill } from "../scripts/sync-shared";

test("the plugin's copy of the shared package is current (bun run sync)", () => {
  const want = wanted();
  const have = present();
  expect([...have.keys()].sort()).toEqual([...want.keys()].sort());
  for (const [rel, text] of want) expect({ rel, text: have.get(rel) }).toEqual({ rel, text });
});

test("the plugin's skill is the opencode plugin's, with Claude Code's tool names (bun run sync)", () => {
  const skill = readFileSync(SKILL_TO, "utf8");
  expect(skill).toBe(wantedSkill());
  expect(skill).toContain("mcp__vybelog__recall");
  expect(skill).not.toMatch(/\bvybelog_recall\b/);
});
