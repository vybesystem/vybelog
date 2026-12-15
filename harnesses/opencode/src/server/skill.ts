// The `vybelog` skill (docs/08 §3.8): the protocols the agy rules file carries,
// loaded by the model when it needs them instead of paid for in every prompt.

import { readFileSync } from "node:fs";
import { join } from "node:path";

/** Where the skill's file is, in this package. */
export const SKILL_FILE = join(import.meta.dir, "../../skill/vybelog/SKILL.md");

export interface SkillValue {
  id: string;
  name: string;
  description: string;
  path: string;
  content: string;
}

/** The skill as opencode's `Skill.Info` takes it: the frontmatter's description, the body as content. */
export function skillInfo(path: string, text: string): SkillValue | undefined {
  const m = text.match(/^---\n([\s\S]*?)\n---\n([\s\S]*)$/);
  if (!m) return undefined;
  const description = m[1].match(/^description:\s*(.+)$/m)?.[1]?.trim();
  const content = m[2].trim();
  if (!description || !content) return undefined;
  return { id: "vybelog", name: "vybelog", description, path, content };
}

export function loadSkill(path = SKILL_FILE): SkillValue | undefined {
  try {
    return skillInfo(path, readFileSync(path, "utf8"));
  } catch {
    return undefined;
  }
}
