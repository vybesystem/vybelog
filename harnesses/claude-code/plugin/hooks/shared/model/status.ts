// The status item every harness draws (docs/08 §7.1, docs/09 §6):
// `vybelog ● ?2 ⚑1 ✕1 OW14 heavy`. Health, open questions, directives in force for
// the session's track, contradictions, open owed items, and `heavy` or a `cpu`
// grant the session holds. A count of nothing is not shown.

import type { StatusDto } from "../api";
import type { Health } from "../api-client";

export type ItemTone = "text" | "muted" | "error" | "warning" | "success" | "accent";

export interface Item {
  text: string;
  color: ItemTone;
}

/** What the item shows for a status read, by the settings' choice of items. */
export function items(s: StatusDto, chosen: string[]): Item[] {
  const out: Item[] = [];
  const on = (k: string) => chosen.includes(k);
  if (on("questions") && s.open_questions > 0) out.push({ text: `?${s.open_questions}`, color: "warning" });
  if (on("directives") && s.directives > 0) out.push({ text: `⚑${s.directives}`, color: "accent" });
  if (on("contradictions") && s.contradictions > 0) out.push({ text: `✕${s.contradictions}`, color: "error" });
  if (on("owed") && (s.owed_open ?? 0) > 0) out.push({ text: `OW${s.owed_open}`, color: "muted" });
  if (on("holds")) for (const h of s.holds.filter((h) => h === "heavy" || h === "cpu")) out.push({ text: h, color: "text" });
  return out;
}

/** The health mark: shown when `health` is chosen, and always when vybelog is not up. */
export function healthMark(health: Health | undefined, chosen: string[]): Item | undefined {
  if (health === "up" && !chosen.includes("health")) return undefined;
  switch (health) {
    case "down":
      return { text: "○ down", color: "error" };
    case "graph-down":
      return { text: "● graph down", color: "warning" };
    case "slow":
      return { text: "◔ slow", color: "warning" };
    case "up":
      return { text: "●", color: "success" };
    default:
      return { text: "○", color: "muted" };
  }
}
