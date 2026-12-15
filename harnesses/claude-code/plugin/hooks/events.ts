// What an event from the stream touches besides the band (docs/09 §4): each burst
// of frames comes here, and this hands it to what each part of the mod keeps.
// The engine follows `$` only into functions it can see, so each is named here.

import type { EngineInterface } from "claude-code";

import { refreshCards } from "./card";
import { machineEvents, nodeEvents } from "./notify";
import { refreshScreen } from "./screens";
import { sessionEvents } from "./session";
import type { Frame } from "./shared/api-client";

export async function onEvents($: EngineInterface, frames: Frame[]): Promise<void> {
  await sessionEvents($, frames);
  await nodeEvents($, frames);
  if (frames.some((f) => f.event === "node")) await refreshCards($);
  if (frames.some((f) => f.event === "lock")) await machineEvents($);
  await refreshScreen($);
}
