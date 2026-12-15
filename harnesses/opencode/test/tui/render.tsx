/** @jsxImportSource @opentui/solid */
// Rendering the interface's components with OpenTUI's testRender, against a fake
// API or a real one. Keys reach them as opencode's key layer hands them on: each
// press is read as an action, by the same table, and dispatched to the screen
// that takes the keys.

import { testRender, useKeyboard } from "@opentui/solid";
import type { JSX } from "solid-js";

import { Api } from "@vybelog/harness/api-client";
import { defaults, type Loaded } from "@vybelog/harness/settings";
import { saveSettings } from "@vybelog/harness/settings-file";
import { type Env, EnvContext, PLAIN } from "../../src/tui/env";
import { actionOf, KeyHub } from "../../src/tui/keys";
import { LiveHub } from "../../src/tui/live";

export type Reply = { status?: number; body: unknown } | "down";

/** A write the interface sent. */
export interface Sent {
  method: string;
  path: string;
  params: URLSearchParams;
  headers: Record<string, string>;
  body: Record<string, unknown>;
}

/**
 * An Api whose requests `route` answers: every URL asked is kept in `asked`, and
 * every write, with its headers and body, in `sent`.
 */
export function fakeApi(route: (url: URL, sent?: Sent) => Reply | undefined) {
  const asked: URL[] = [];
  const sent: Sent[] = [];
  const fetchFn = (async (input: string | URL | Request, init?: RequestInit) => {
    const url = new URL(String(input));
    asked.push(url);
    let write: Sent | undefined;
    if (init?.method && init.method !== "GET") {
      write = {
        method: init.method,
        path: url.pathname.replace("/api/v1", ""),
        params: url.searchParams,
        headers: (init.headers ?? {}) as Record<string, string>,
        body: JSON.parse(String(init.body ?? "{}")),
      };
      sent.push(write);
    }
    const r = route(url, write) ?? { status: 404, body: { error: `no fake for ${url.pathname}` } };
    if (r === "down") throw new TypeError("fetch failed: connection refused");
    return new Response(JSON.stringify(r.body), { status: r.status ?? 200, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
  return { api: new Api("http://127.0.0.1:1", fetchFn), asked, sent };
}

export interface Calls {
  opened: string[];
  toasts: string[];
  left: number;
  found: number;
  settings: number;
  views: (string | undefined)[];
  /** Each choice offered: its title and its options' titles. */
  choices: { title: string; options: string[] }[];
  copied: string[];
  informed: { title: string; message: string }[];
}

/**
 * The person's answers, in order, for prompts and choices: a string is typed into
 * the next prompt, a choice's title picks it; `undefined` cancels.
 */
export function scripted(answers: (string | undefined)[]) {
  return () => answers.shift();
}

export function makeEnv(api: Api, over: Partial<Env> = {}, answer: () => string | undefined = () => undefined): { env: Env; calls: Calls } {
  const calls: Calls = { opened: [], toasts: [], left: 0, found: 0, settings: 0, views: [], choices: [], copied: [], informed: [] };
  let loaded: Loaded = { settings: defaults("/home/u"), problems: [] };
  const env: Env = {
    api,
    project: () => "proj",
    settings: () => loaded.settings,
    palette: PLAIN,
    live: new LiveHub(5, 1_000_000),
    keys: new KeyHub(),
    home: () => {},
    open: (id) => void calls.opened.push(id),
    find: () => void calls.found++,
    openSettings: () => void calls.settings++,
    leave: () => void calls.left++,
    toast: (m) => void calls.toasts.push(m),
    prompt: async () => answer(),
    confirm: async () => true,
    choose: async (title, options) => {
      calls.choices.push({ title, options: options.map((o) => o.title) });
      const pick = answer();
      return options.find((o) => o.title === pick)?.value;
    },
    views: (v) => void calls.views.push(v),
    person: () => "ada",
    copy: (text) => (calls.copied.push(text), true),
    inform: async (title, message) => void calls.informed.push({ title, message }),
    loadSettings: () => loaded,
    saveSettings: (c) => saveSettings(c),
    now: () => Date.parse("2026-12-12T12:00:00Z"),
    ...over,
  };
  if (over.loadSettings) loaded = over.loadSettings();
  return { env, calls };
}

function Keys(props: { hub: KeyHub }) {
  useKeyboard((k) => {
    const a = actionOf(k.name, props.hub.typing(), k.ctrl, k.shift);
    if (a) props.hub.dispatch(a);
  });
  return null;
}

const NAMED = { up: "ARROW_UP", down: "ARROW_DOWN", left: "ARROW_LEFT", right: "ARROW_RIGHT" } as const;

export async function show(env: Env, ui: () => JSX.Element, width = 140, height = 30) {
  const t = await testRender(
    () => (
      <EnvContext.Provider value={env}>
        <Keys hub={env.keys} />
        {ui()}
      </EnvContext.Provider>
    ),
    { width, height },
  );
  const frame = () => t.captureCharFrame();
  /** Render until `text` is on screen (or `gone` is not), for up to two seconds. */
  const until = async (text: string | RegExp, gone = false) => {
    const end = Date.now() + 2000;
    for (;;) {
      await t.renderOnce();
      const f = frame();
      const has = typeof text === "string" ? f.includes(text) : text.test(f);
      if (has !== gone) return f;
      if (Date.now() > end) throw new Error(`${gone ? "still" : "never"} on screen: ${text}\n${f}`);
      await Bun.sleep(15);
    }
  };
  const press = async (key: keyof typeof NAMED | "enter" | "escape" | "tab" | "space" | "backspace" | string) => {
    if (key in NAMED) t.mockInput.pressArrow(key as keyof typeof NAMED);
    else if (key === "enter") t.mockInput.pressEnter();
    else if (key === "escape") t.mockInput.pressEscape();
    else if (key === "tab") t.mockInput.pressTab();
    else if (key === "space") t.mockInput.pressKey(" ");
    else if (key === "backspace") t.mockInput.pressBackspace();
    else t.mockInput.pressKey(key);
    // A lone escape is told from the start of a sequence only after a pause.
    await Bun.sleep(key === "escape" ? 60 : 5);
    await t.renderOnce();
  };
  const type = async (text: string) => {
    await t.mockInput.typeText(text);
    await t.renderOnce();
  };
  return { t, frame, until, press, type, done: () => t.renderer.destroy() };
}
