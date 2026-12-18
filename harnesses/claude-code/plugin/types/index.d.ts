// What the vybelog mod keeps in $.state (docs/09 §5): what its drawings read.
// Each value is Shaped, so new code declines what an earlier version stored.

export type VybelogTone = "text" | "muted" | "error" | "warning" | "success" | "accent";

export type VybelogItem = { text: string; color: VybelogTone };

/** The band above the prompt: the status item, ready to draw. */
export type VybelogBand = {
  health: "up" | "slow" | "graph-down" | "down" | "unknown";
  mark: VybelogItem | null;
  items: VybelogItem[];
  track: string | null;
  /** Problems with the settings file, said in the band and listed in the pane. */
  problems: number;
  /** Nothing chosen to show: the band draws nothing. */
  quiet: boolean;
};

/** Who this session is to vybelog, where it reads, and whom the interface's writes are by. */
export type VybelogSession = { id: string; agent: string; project: string | null; cwd: string; person: string };

/** The settings as loaded (the shared Settings), with what was wrong with the file. */
export type VybelogConfig = { settings: Record<string, unknown>; problems: string[]; path: string };

/** One line of text as a drawing shows it. */
export type VybelogLine = { text: string; color?: VybelogTone; bold?: boolean; dim?: boolean };

/** A list row, as the shared views model makes it (shared/model/views.ts `Row`). */
export type VybelogRow = {
  key: string;
  id?: string;
  kind: string;
  nodeType?: string;
  age?: string;
  author?: string;
  text: string;
  mark?: { text: string; tone: string };
  action?: string;
  lines?: string[];
  ref?: Record<string, string>;
  heading?: boolean;
};

export type VybelogScreen = "views" | "find" | "explore" | "settings";

/** Where the pane stands: the screen, the view, the explorer's way here, the finder's words. */
export type VybelogUi = {
  screen: VybelogScreen;
  view: "inbox" | "tracks" | "owed" | "machine";
  /** The key of the element holding the ring: a row, a neighbour, a setting. */
  focused: string | null;
  back: string[];
  current: string | null;
  forward: string[];
  mode: "focus" | "lineage" | "map" | "path" | "impact" | "story";
  lens: "coordinator" | "researcher" | "everything";
  query: string;
  /** Which part of settings shows: the keys of the file, or compute resources. */
  part: "general" | "resources";
  /** The node a path is drawn from. */
  mark: string | null;
  /** The track whose story is shown. */
  track: string | null;
};

/** What a mode of the explorer read for its node: hops, impact, a path or a story (the API's DTO). */
export type VybelogDepth = { mode: string; id: string; data: Record<string, unknown> | null; error: string | null };

/** A node as a card in the transcript draws it, by the reference a reply named. */
export type VybelogCard = { ref: string; id: string | null; kind: string; state: string; label: string; error: string | null };

/** A view's page of rows. */
export type VybelogPage = { view: string; rows: VybelogRow[]; more: boolean; cursor: string | null; error: string | null };

/** What the detail below a list says of the focused row. */
export type VybelogDetail = { key: string; lines: VybelogLine[] };

/** The explorer's node: its view (the API's NodeView) and its lineage (shared Entry[]). */
export type VybelogNode = { id: string; view: Record<string, unknown> | null; lineage: Record<string, unknown>[] | null; error: string | null };

/** The finder's answer for `query`. */
export type VybelogFound = { query: string; hits: { id: string; nodeType: string; text: string }[]; more: boolean; error: string | null };

/** Settings changed on the screen and not yet written: "section.key" to value. */
export type VybelogDraft = Record<string, unknown>;

/** The compute resources read (the API's ResourcesDto), or why there is none. */
export type VybelogResources = { table: Record<string, unknown> | null; error: string | null };

/** One thing a write asks for. */
export type VybelogField = { key: string; label: string; help?: string; value: string; required: boolean; rows?: number };

/**
 * A write being made in the pane (docs/09 §6): what it asks for, what is said
 * above it, and where it stands: filling, confirming, or (the lock table) reviewing.
 */
export type VybelogForm = {
  action: string;
  title: string;
  ref: Record<string, string>;
  fields: VybelogField[];
  note: VybelogLine[];
  /** Waiting for yes: the summary, when `identity.confirm_writes` asks. */
  confirm: string | null;
  /** The lock table's review: its lines, and the text that was checked. */
  review: { lines: VybelogLine[]; text: string } | null;
};

/** The actions offered for a row or a node. */
export type VybelogMenu = { title: string; items: { key: string; title: string; action: string; ref: Record<string, string> }[] };

/** What notifications have told, so each is told once: across reloads too. */
export type VybelogMemory = { told: string[]; standing: string[]; asked: string[] };

/** What the session additions keep (docs/09 §3): who asked which question, whether the main loop is busy, what was pushed. */
export type VybelogAgents = {
  /** A question this session's agents asked: the loop's id, "" for the main one. */
  asked: Record<string, string>;
  busy: boolean;
  /** Directives and answers already told, as "<node>@<loop>". */
  told: string[];
};

declare module "claude-code" {
  interface PluginState {
    vybelog: {
      band: Shaped<VybelogBand>;
      session: Shaped<VybelogSession | null>;
      config: Shaped<VybelogConfig | null>;
      ui: Shaped<VybelogUi>;
      page: Shaped<VybelogPage | null>;
      detail: Shaped<VybelogDetail | null>;
      node: Shaped<VybelogNode | null>;
      found: Shaped<VybelogFound | null>;
      draft: Shaped<VybelogDraft>;
      resources: Shaped<VybelogResources | null>;
      form: Shaped<VybelogForm | null>;
      menu: Shaped<VybelogMenu | null>;
      memory: Shaped<VybelogMemory>;
      depth: Shaped<VybelogDepth | null>;
      cards: Shaped<Record<string, VybelogCard>>;
      agents: Shaped<VybelogAgents>;
    };
  }
}
