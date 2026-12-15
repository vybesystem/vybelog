// The values the mod's drawings read (docs/09 §5). The engine reads each file's
// $.state references from that file's own source, so every file that reads or
// writes a value declares its atom itself, with the same key and shape tag:
//   band    "band-1"     the band above the prompt
//   session "session-2"  who this session is, where it reads, whom writes are by
//   config  "config-1"   the settings, and what was wrong with the file
//   ui      "ui-3"       where the pane stands
//   page    "page-1"     a view's rows
//   detail  "detail-1"   what the detail says of the focused row
//   node    "node-1"     the explorer's node and its lineage
//   found   "found-1"    the finder's answer
//   draft   "draft-1"    settings changed and not yet written
//   resources "resources-1" the compute resources read
//   form    "form-1"     a write being made
//   menu    "menu-1"     the actions offered for a row or a node
//   memory  "memory-1"   what notifications have told
//   depth   "depth-1"    what the explorer's mode read: hops, impact, a path, a story
//   cards   "cards-1"    nodes as the transcript's cards draw them
//   agents  "agents-1"   who asked what, whether the main loop is busy, what was pushed
// This file holds what they start from.

import type { VybelogBand, VybelogUi } from "../types";

export const EMPTY_BAND: VybelogBand = { health: "unknown", mark: null, items: [], track: null, problems: 0, quiet: false };

export const START_UI: VybelogUi = {
  screen: "views",
  view: "inbox",
  focused: null,
  back: [],
  current: null,
  forward: [],
  mode: "focus",
  lens: "coordinator",
  query: "",
  part: "general",
  mark: null,
  track: null,
};

export const EMPTY_MEMORY = { told: [] as string[], standing: [] as string[], asked: [] as string[] };

export const EMPTY_AGENTS = { asked: {} as Record<string, string>, busy: false, told: [] as string[] };
