// Keys inside the interface (docs/08 §7.4). They are opencode key-layer commands,
// active only while a vybelog screen is shown, so nothing of opencode's is
// shadowed elsewhere, and each can be rebound by its command id
// (`vybelog.key.<action>`). The screen shown last takes them: a dialog's over a
// route's. While a screen takes typing, only the keys that cannot be text reach
// it: on a line (the finder's input) the arrows, Enter, Tab and Esc; in a text
// editor (the lock table's) only Esc and the chords.

import { type Accessor, createEffect, createSignal, onCleanup } from "solid-js";

export type Action =
  | "up"
  | "down"
  | "left"
  | "right"
  | "open"
  | "back"
  | "forward"
  | "mode"
  | "find"
  | "settings"
  | "toggle"
  | "save"
  | "act"
  | "more"
  | "edit"
  | "view1"
  | "view2"
  | "view3"
  | "view4"
  | "lens"
  | "map"
  | "impact"
  | "mark"
  | "path"
  | "story"
  | "next"
  | "copy";

/** What a screen takes as text: nothing, a line, or lines. */
export type Typing = false | "line" | "text";

export interface Binding {
  /** opencode's binding syntax: alternatives, comma separated. */
  keys: string;
  title: string;
  /** A key that can also be text: off while a screen takes typing. */
  text: boolean;
}

export const BINDINGS: Record<Action, Binding> = {
  up: { keys: "up,k", title: "Up", text: false },
  down: { keys: "down,j", title: "Down", text: false },
  left: { keys: "left,h", title: "Left: follow an edge in", text: false },
  right: { keys: "right,l", title: "Right: follow an edge out", text: false },
  open: { keys: "return", title: "Open", text: false },
  back: { keys: "escape,backspace", title: "Back", text: false },
  forward: { keys: "]", title: "Forward", text: true },
  mode: { keys: "tab", title: "Focus, Lineage", text: false },
  find: { keys: "/", title: "Find a node", text: true },
  settings: { keys: ",", title: "Settings", text: true },
  toggle: { keys: "space", title: "Change", text: true },
  save: { keys: "s,ctrl+s", title: "Save, or check an edit", text: true },
  act: { keys: "a", title: "The selected row's action", text: true },
  more: { keys: "x", title: "More actions", text: true },
  edit: { keys: "e", title: "Edit", text: true },
  view1: { keys: "1", title: "The first view", text: true },
  view2: { keys: "2", title: "The second view", text: true },
  view3: { keys: "3", title: "The third view", text: true },
  view4: { keys: "4", title: "The fourth view", text: true },
  lens: { keys: "shift+l", title: "The next lens", text: true },
  map: { keys: "shift+m", title: "Map", text: true },
  impact: { keys: "i", title: "Impact: what rests on the node", text: true },
  mark: { keys: "m", title: "Mark the node, for a path", text: true },
  path: { keys: "p", title: "The path from the marked node; in a story, the step before", text: true },
  story: { keys: "t", title: "The track's story", text: true },
  next: { keys: "n", title: "In a story, the next step", text: true },
  copy: { keys: "y", title: "Copy the node's vybelog:<id>", text: true },
};

/** Letters a line keeps as text, though their action is not a text one. */
const LETTERS = new Set(["k", "j", "h", "l", "backspace"]);

export const ACTIONS = Object.keys(BINDINGS) as Action[];

/** The keys of `a` that reach a screen that takes `typing`. */
export function keysOf(a: Action, typing: Typing): string[] {
  const keys = BINDINGS[a].keys.split(",");
  if (typing === "text") return keys.filter((k) => k === "escape" || k.startsWith("ctrl+"));
  if (typing === "line") return keys.filter((k) => !LETTERS.has(k) && (!BINDINGS[a].text || k.startsWith("ctrl+")));
  return keys;
}

/** What a key press is, to a screen; undefined when it is nothing. A capital is shift and its letter. */
export function actionOf(name: string, typing: Typing, ctrl = false, shift = false): Action | undefined {
  const capital = /^[A-Z]$/.test(name);
  const key = `${ctrl ? "ctrl+" : ""}${shift || capital ? "shift+" : ""}${name.toLowerCase()}`;
  return ACTIONS.find((a) => keysOf(a, typing).includes(key));
}

/** A screen's answer to a key: whether it used it. */
export type Handler = (a: Action) => boolean;

interface Taker {
  handler: Handler;
  typing: Accessor<Typing>;
}

/** Which screen takes the keys: the one shown last. */
export class KeyHub {
  private takers: Taker[] = [];
  private readonly count: Accessor<number>;
  private readonly setCount: (n: number) => void;

  constructor() {
    const [count, setCount] = createSignal(0);
    this.count = count;
    this.setCount = setCount;
  }

  /** Take the keys until the returned function is called. */
  take(handler: Handler, typing: Accessor<Typing> = () => false): () => void {
    const t = { handler, typing };
    this.takers.push(t);
    this.setCount(this.takers.length);
    return () => {
      this.takers = this.takers.filter((x) => x !== t);
      this.setCount(this.takers.length);
    };
  }

  /** Whether a screen takes keys now. Reactive. */
  active(): boolean {
    return this.count() > 0;
  }

  /** What the screen taking keys takes as text. Reactive. */
  typing(): Typing {
    this.count();
    return this.takers.at(-1)?.typing() ?? false;
  }

  dispatch(a: Action): boolean {
    return this.takers.at(-1)?.handler(a) ?? false;
  }
}

/** Take the keys while `when` holds and the calling component is shown. */
export function useKeys(hub: KeyHub, handler: Handler, when: Accessor<boolean> = () => true, typing?: Accessor<Typing>) {
  createEffect(() => {
    if (when()) onCleanup(hub.take(handler, typing));
  });
}
