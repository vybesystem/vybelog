// The harnesses' settings (docs/08 §6.2): one file, ~/.config/vybelog/harness.toml,
// beside vybelog's route tables, read by every harness. Every key has a default,
// so a missing file is a valid configuration; a file that does not parse or holds
// a wrong value is reported and the defaults stand for what it got wrong. A key
// only one harness reads goes in a section named for that harness.
//
// One schema, `SCHEMA`, drives a settings screen, the validation and the file the
// screen writes: a key the schema does not name is kept as it was, never dropped.
//
// Nothing here touches a file or the host: a harness reads and writes the file
// its own way (settings-file.ts, for one that runs on Bun) and hands it here.

export type WakeOnAnswer = "off" | "idle";

export interface Settings {
  connection: {
    /** vybelog-mcp's address: the MCP endpoint the plugin registers, and the API. */
    server: string;
    /** The vybelog CLI the plugin runs. `$VYBELOG_BIN` wins, as it does for the hooks. */
    vybelog_bin: string;
  };
  scope: {
    /** Empty: from the directory, as `vybelog project-name` derives it. */
    project: string;
    track: string;
    branch: string;
    all_projects: boolean;
  };
  identity: {
    /** Who the interface's writes are attributed to; empty: `$USER`. */
    name: string;
    confirm_writes: boolean;
  };
  agent: {
    briefing: boolean;
    briefing_tokens: number;
    subagent_text: boolean;
    live_directives: boolean;
    wake_on_answer: WakeOnAnswer;
    commit_seeding: boolean;
    shell_identity: boolean;
    mcp_timeout_s: number;
  };
  notify: {
    events: string[];
    queue_wait_min: number;
    desktop_when_unfocused: boolean;
  };
  interface: {
    default_view: string;
    views: string[];
    density: string;
    rows: number;
    lens: string;
    explorer_depth: number;
  };
  ambient: {
    status_items: string[];
    sidebar: boolean;
  };
  advanced: {
    voided_edges: boolean;
    raw_configs: boolean;
    branch_merge: boolean;
    lock_break: boolean;
  };
}

export const NOTIFY_EVENTS = [
  "question",
  "directive",
  "contradiction",
  "my-answer",
  "hold-overdue",
  "hold-idle",
  "queue-wait",
  "heat-gate",
  "orphaned",
] as const;
export const VIEWS = ["inbox", "tracks", "owed", "machine"] as const;
export const STATUS_ITEMS = ["health", "questions", "directives", "contradictions", "owed", "holds"] as const;

export function defaults(home: string): Settings {
  return {
    connection: { server: "http://127.0.0.1:8377", vybelog_bin: `${home}/.local/bin/vybelog` },
    scope: { project: "", track: "", branch: "main", all_projects: false },
    identity: { name: "", confirm_writes: true },
    agent: {
      briefing: true,
      briefing_tokens: 400,
      subagent_text: true,
      live_directives: true,
      wake_on_answer: "idle",
      commit_seeding: true,
      shell_identity: true,
      mcp_timeout_s: 120,
    },
    notify: { events: [...NOTIFY_EVENTS], queue_wait_min: 10, desktop_when_unfocused: true },
    interface: {
      default_view: "inbox",
      views: [...VIEWS],
      density: "comfortable",
      rows: 100,
      lens: "coordinator",
      explorer_depth: 2,
    },
    ambient: { status_items: [...STATUS_ITEMS], sidebar: true },
    advanced: { voided_edges: false, raw_configs: false, branch_merge: false, lock_break: false },
  };
}

/** What a key holds, and what it may hold. */
export type Spec =
  | { type: "bool" }
  | { type: "int"; min: number; max: number }
  | { type: "string"; placeholder?: string }
  | { type: "enum"; options: readonly string[] }
  /** Any subset of `options`, kept in their order. */
  | { type: "set"; options: readonly string[] };

export interface Field {
  key: string;
  label: string;
  help: string;
  spec: Spec;
}

export interface Section {
  key: keyof Settings;
  title: string;
  help: string;
  fields: Field[];
}

const bool: Spec = { type: "bool" };

/** Every key of the file, in the order the screen shows them. */
export const SCHEMA: Section[] = [
  {
    key: "connection",
    title: "Connection",
    help: "Where vybelog is. Both parts of the plugin read these when opencode starts.",
    fields: [
      { key: "server", label: "Server", help: "vybelog-mcp's address, for MCP and the API", spec: { type: "string" } },
      { key: "vybelog_bin", label: "CLI", help: "The vybelog binary; $VYBELOG_BIN wins", spec: { type: "string" } },
    ],
  },
  {
    key: "scope",
    title: "Scope",
    help: "What the interface reads: one project, or all of them.",
    fields: [
      {
        key: "project",
        label: "Project",
        help: "Empty: the directory's, as `vybelog project-name` derives it",
        spec: { type: "string", placeholder: "from the directory" },
      },
      { key: "track", label: "Track", help: "Empty: every track", spec: { type: "string", placeholder: "every track" } },
      { key: "branch", label: "Branch", help: "The graph branch read", spec: { type: "string" } },
      { key: "all_projects", label: "All projects", help: "Read every project, not only this one", spec: bool },
    ],
  },
  {
    key: "identity",
    title: "Identity",
    help: "Who the interface's own writes are attributed to.",
    fields: [
      { key: "name", label: "Name", help: "Empty: $USER", spec: { type: "string", placeholder: "$USER" } },
      { key: "confirm_writes", label: "Confirm writes", help: "Ask before each write to the graph", spec: bool },
    ],
  },
  {
    key: "agent",
    title: "Agents",
    help: "What sessions are given and what is done for them. Read when opencode starts.",
    fields: [
      { key: "briefing", label: "Briefing", help: "The project's open work in each session's instructions", spec: bool },
      { key: "briefing_tokens", label: "Briefing size", help: "Tokens the briefing may take", spec: { type: "int", min: 100, max: 4000 } },
      { key: "subagent_text", label: "Subagent text", help: "A subagent's track and step in its instructions", spec: bool },
      { key: "live_directives", label: "Live directives", help: "A directive reaches a running session's instructions", spec: bool },
      {
        key: "wake_on_answer",
        label: "Wake on answer",
        help: "Wake an idle session when its question is answered",
        spec: { type: "enum", options: ["idle", "off"] },
      },
      { key: "commit_seeding", label: "Commit seeding", help: "Record commits made through the shell", spec: bool },
      { key: "shell_identity", label: "Shell identity", help: "Name the agent in shell commands' environment", spec: bool },
      { key: "mcp_timeout_s", label: "MCP timeout", help: "Seconds a vybelog tool call may take", spec: { type: "int", min: 1, max: 3600 } },
    ],
  },
  {
    key: "notify",
    title: "Notifications",
    help: "What raises a toast, and a desktop notice when the terminal is not focused.",
    fields: [
      { key: "events", label: "Events", help: "The events that notify", spec: { type: "set", options: NOTIFY_EVENTS } },
      { key: "queue_wait_min", label: "Queue wait", help: "Minutes waiting for a lock before it notifies", spec: { type: "int", min: 1, max: 240 } },
      { key: "desktop_when_unfocused", label: "Desktop", help: "Also a desktop notice when the terminal is not focused", spec: bool },
    ],
  },
  {
    key: "interface",
    title: "Interface",
    help: "The views and the explorer.",
    fields: [
      { key: "default_view", label: "Default view", help: "What /vybelog opens", spec: { type: "enum", options: VIEWS } },
      { key: "views", label: "Views", help: "The views offered, in this order", spec: { type: "set", options: VIEWS } },
      { key: "density", label: "Density", help: "Space between rows", spec: { type: "enum", options: ["comfortable", "compact"] } },
      { key: "rows", label: "Rows", help: "Rows a list reads at a time", spec: { type: "int", min: 5, max: 500 } },
      {
        key: "lens",
        label: "Lens",
        help: "Which edges the explorer shows first",
        spec: { type: "enum", options: ["coordinator", "researcher", "everything"] },
      },
      { key: "explorer_depth", label: "Explorer depth", help: "Hops the explorer reads out", spec: { type: "int", min: 1, max: 3 } },
    ],
  },
  {
    key: "ambient",
    title: "Always visible",
    help: "The status item and the sidebar.",
    fields: [
      { key: "status_items", label: "Status item", help: "What the status item shows", spec: { type: "set", options: STATUS_ITEMS } },
      { key: "sidebar", label: "Sidebar", help: "The session's agent, track and writes in the sidebar", spec: bool },
    ],
  },
  {
    key: "advanced",
    title: "Advanced",
    help: "Off by default.",
    fields: [
      { key: "voided_edges", label: "Voided edges", help: "Show edges voided as mistakes", spec: bool },
      { key: "raw_configs", label: "Raw configs", help: "Show configurations' raw values", spec: bool },
      { key: "branch_merge", label: "Branch merge", help: "Offer merging a graph branch", spec: bool },
      { key: "lock_break", label: "Lock break", help: "Offer breaking a dead holder's lock", spec: bool },
    ],
  },
];

export type Env = Record<string, string | undefined>;

/** `$XDG_CONFIG_HOME/vybelog/harness.toml`, else `~/.config/vybelog/harness.toml`. */
export function settingsPath(env: Env, home: string): string {
  const base = env.XDG_CONFIG_HOME && env.XDG_CONFIG_HOME.startsWith("/") ? env.XDG_CONFIG_HOME : `${home}/.config`;
  return `${base}/vybelog/harness.toml`;
}

export interface Loaded {
  settings: Settings;
  /** What was wrong with the file, if anything; the defaults stand for it. */
  problems: string[];
}

/**
 * The settings a parsed file holds over the defaults, then `$VYBELOG_BIN`, and
 * what was wrong with it. `raw` is the file as parsed; undefined is no file.
 */
export function fromRaw(raw: unknown, env: Env, home: string): Loaded {
  const settings = defaults(home);
  const problems: string[] = [];
  if (raw && typeof raw === "object") {
    for (const section of SCHEMA) {
      const table = (raw as Record<string, unknown>)[section.key];
      if (table === undefined) continue;
      if (!table || typeof table !== "object" || Array.isArray(table)) {
        problems.push(`${section.key}: a table`);
        continue;
      }
      const into = settings[section.key] as Record<string, unknown>;
      for (const field of section.fields) {
        const value = (table as Record<string, unknown>)[field.key];
        if (value === undefined) continue;
        const why = invalid(field.spec, value);
        if (why) problems.push(`${section.key}.${field.key}: ${why}`);
        else into[field.key] = field.spec.type === "set" ? ordered(field.spec.options, value as string[]) : value;
      }
    }
  }
  if (env.VYBELOG_BIN) settings.connection.vybelog_bin = env.VYBELOG_BIN;
  return { settings, problems };
}

/** Why `value` cannot be held by a key of `spec`; undefined when it can. */
export function invalid(spec: Spec, value: unknown): string | undefined {
  const shown = JSON.stringify(value);
  switch (spec.type) {
    case "bool":
      return typeof value === "boolean" ? undefined : `true or false, not ${shown}`;
    case "string":
      return typeof value === "string" ? undefined : `a string, not ${shown}`;
    case "int":
      return Number.isInteger(value) && (value as number) >= spec.min && (value as number) <= spec.max
        ? undefined
        : `a whole number from ${spec.min} to ${spec.max}, not ${shown}`;
    case "enum":
      return spec.options.includes(value as string) ? undefined : `${spec.options.map((o) => `"${o}"`).join(" or ")}, not ${shown}`;
    case "set":
      if (!Array.isArray(value)) return `a list, not ${shown}`;
      for (const v of value) if (!spec.options.includes(v)) return `each one of ${spec.options.join(", ")}; not ${JSON.stringify(v)}`;
      return undefined;
  }
}

function ordered(options: readonly string[], chosen: string[]): string[] {
  return options.filter((o) => chosen.includes(o));
}

/**
 * The parsed file with `changes` ("section.key" → value) made: what it held and
 * the schema does not name is kept. Throws with the reason when a key is not a
 * setting, or a value is not one its key may hold.
 */
export function withChanges(raw: Record<string, unknown>, changes: Record<string, unknown>): Record<string, unknown> {
  const out = structuredClone(raw);
  for (const [dotted, value] of Object.entries(changes)) {
    const [section = "", key = ""] = dotted.split(".");
    const field = SCHEMA.find((s) => s.key === section)?.fields.find((f) => f.key === key);
    if (!field) throw new Error(`${dotted}: not a setting`);
    const why = invalid(field.spec, value);
    if (why) throw new Error(`${dotted}: ${why}`);
    const table = (out[section] ??= {}) as Record<string, unknown>;
    table[key] = value;
  }
  return out;
}

/** The file's text: the schema's sections and keys first, in its order, then the rest. */
export function toToml(raw: Record<string, unknown>): string {
  const lines = ["# vybelog's harness settings (docs/08 §6.2). A settings screen writes this file whole."];
  const isTable = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
  const name = (k: string) => (/^[A-Za-z0-9_-]+$/.test(k) ? k : JSON.stringify(k));
  const scalar = (v: unknown): string =>
    Array.isArray(v)
      ? `[${v.map(scalar).join(", ")}]`
      : isTable(v)
        ? `{ ${Object.entries(v).map(([k, x]) => `${name(k)} = ${scalar(x)}`).join(", ")} }`
        : typeof v === "string"
          ? JSON.stringify(v)
          : String(v);
  for (const [k, v] of Object.entries(raw)) if (!isTable(v)) lines.push(`${name(k)} = ${scalar(v)}`);
  const known = SCHEMA.map((s) => s.key as string);
  const tables = [...known.filter((k) => isTable(raw[k])), ...Object.keys(raw).filter((k) => !known.includes(k) && isTable(raw[k]))];
  for (const t of tables) {
    const table = raw[t] as Record<string, unknown>;
    const order = SCHEMA.find((s) => s.key === t)?.fields.map((f) => f.key) ?? [];
    const keys = [...order.filter((k) => k in table), ...Object.keys(table).filter((k) => !order.includes(k))];
    lines.push("", `[${name(t)}]`);
    for (const k of keys) lines.push(`${name(k)} = ${scalar(table[k])}`);
  }
  return `${lines.join("\n")}\n`;
}
