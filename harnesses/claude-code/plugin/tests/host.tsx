// The host a test stands for (docs/09 §7): what the mod asks of Claude Code,
// answered from fixtures. Each hook here sits beneath the plugin, as the engine.

import { mock, type TestBody } from "claude-code/testing";

/** The `on` a test is handed. */
type On = Parameters<TestBody>[1];

export const HOME = "/home/p";
export const SETTINGS = `${HOME}/.config/vybelog/harness.toml`;

export const STATUS = {
  project: "proj",
  ready: true,
  at: "c1",
  open_questions: 2,
  contradictions: 1,
  owed_open: 14,
  agent: "main@sess0001",
  track: "build/x",
  directives: 1,
  holds: ["heavy"],
};

export interface Sent {
  method: string;
  path: string;
  body: unknown;
  headers: Record<string, string>;
}

export interface HostOptions {
  /** The settings file's text; absent, there is none. */
  settings?: string;
  /**
   * The API's answer to a request for `path` (after /api/v1); "down" refuses the
   * connection, and "late" never answers.
   */
  api?: (path: string, url: string, sent?: Sent) => { status: number; body: unknown } | "down" | "late";
  /** Every write the mod sent: method, path, body, headers. */
  sent?: Sent[];
  /** The stream's text, handed to the curl child as it starts; nothing when absent. */
  stream?: string[];
  /** Every URL the mod fetched. */
  fetched?: string[];
  /** Every text the mod wrote to the settings file. */
  written?: string[];
  /** Every pane the mod opened. */
  opened?: unknown[];
  /** Every toast the mod raised. */
  toasts?: string[];
  /** The CLI's output for a command line; `vybelog project-name` answers "proj" otherwise. */
  run?: (argv: readonly string[]) => string | undefined;
  /** Every command line the mod ran. */
  ran?: string[][];
}

export function host(on: On, o: HostOptions = {}) {
  // Time moves only when a test moves it: the stream's waits and timers are held.
  const clock = mock.clock(on);
  mock.env(on, { HOME, USER: "p" });
  // The stream's curl child: it ends at once, and the reader waits on the clock.
  on("process.spawn", async function* () {
    for (const text of o.stream ?? []) yield { stream: "stdout" as const, text };
    o.stream = [];
    return { value: { code: 0, signal: null } };
  });
  // The settings file: what a test gave, then what the mod wrote.
  let file = o.settings;
  on("fs.exists", (_$, e) => ({ value: file !== undefined && e.path === SETTINGS }));
  on("fs.read", () => ({ value: file ?? "" }));
  on("fs.write", (_$, e) => {
    if (e.path === SETTINGS) file = e.text;
    o.written?.push(e.text);
    return { value: undefined };
  });
  // The pane is open whenever a test has mounted it.
  on("ui.panes", () => ({ value: [{ id: "vybelog", title: "vybelog", isShown: true, isFocused: true, isPlaced: true }] }));
  on("ui.open", (_$, e) => {
    o.opened?.push(e);
    return { value: { isPlaced: true } };
  });
  // The ring lands where it was asked to: the engine's own answer to a move.
  on("ui.focus", () => ({}));
  on("ui.toast", (_$, e) => {
    o.toasts?.push(String((e as { text?: string }).text ?? e));
    return { value: undefined };
  });
  on("session.cwd", () => ({ value: "/work/proj" }));
  on("session.id", () => ({ value: "sess0001-aaaa-bbbb-cccc" }));
  on("process.run", (_$, e) => {
    o.ran?.push([...e.argv]);
    const stdout = o.run?.(e.argv) ?? "proj\n";
    return { value: { exitCode: 0, stdout, stderr: "", isStdoutTruncated: false, isStderrTruncated: false } };
  });
  on("command.register", () => ({ value: { command: "vybelog" } }));
  on("session.start", (_$, e) => ({ cwd: e.cwd }));
  on("http.fetch", (_$, e) => {
    o.fetched?.push(e.url);
    const path = new URL(e.url).pathname.replace(/^\/api\/v1/, "");
    const method = e.init?.method ?? "GET";
    const sent: Sent | undefined =
      method === "GET" ? undefined : { method, path, body: e.init?.body ? JSON.parse(e.init.body) : undefined, headers: e.init?.headers ?? {} };
    if (sent) o.sent?.push(sent);
    const a = o.api ? o.api(path, e.url, sent) : path === "/status" ? { status: 200, body: STATUS } : { status: 404, body: { error: "not found" } };
    if (a === "down") return { deny: "connection refused" };
    if (a === "late") return new Promise<never>(() => {});
    return { value: { status: a.status, ok: a.status < 300, headers: {}, text: JSON.stringify(a.body) } };
  });
  return clock;
}

export const START = { cwd: "/work/proj", surface: "terminal", isInteractive: true } as const;

export const PANE_SITE = {
  plugin: "vybelog",
  component: "Pane",
  requestId: "vybelog",
  props: { title: "vybelog", isFocused: true, bodyColumns: 80, placement: "dock", scroll: { offset: 0, bodyRows: 80 }, view: {} },
} as const;

export const BAND = {
  plugin: "vybelog",
  component: "AbovePrompt",
  requestId: "above-prompt",
  props: { hasSurvey: false, isWorking: false, maxRows: 3, bodyColumns: 100, scroll: { offset: 0, bodyRows: 3 }, view: {} },
} as const;

/** Wait, up to a second of real time, for work the mod left running (the stream's reader) to make `done` true. */
export async function settle(done: () => boolean): Promise<void> {
  for (let i = 0; i < 100 && !done(); i++) await new Promise((r) => setTimeout(r, 10));
}
