// What every part of the interface is given (docs/08 §7): the API, the scope, the
// settings, the theme's colours, and the few things it asks of opencode. The
// plugin builds one from its context; a test builds one from fakes.
//
// Every module of the interface that imports Solid or OpenTUI is a `.tsx` file,
// this one too: opencode maps those imports to its own copies only in the files
// it compiles as JSX, and a second Solid draws nothing (docs/08 §6.1).

import type { RGBA } from "@opentui/core";
import { createContext, getOwner, useContext } from "solid-js";

import type { Api } from "@vybelog/harness/api-client";
import type { Loaded, Settings } from "@vybelog/harness/settings";
import type { KeyHub } from "./keys";
import type { LiveHub } from "./live";

export type Color = string | RGBA;

/** The theme's semantic colours, as the interface uses them. */
export interface Palette {
  text: Color;
  muted: Color;
  faint: Color;
  accent: Color;
  error: Color;
  warning: Color;
  success: Color;
  border: Color;
  selectedBg: Color;
  selectedFg: Color;
  /** Each node type its own colour (docs/08 §7.2, Styling). */
  kind(nodeType: string): Color;
}

export type ToastVariant = "info" | "success" | "warning" | "error";

export interface Env {
  api: Api;
  /** The project read; undefined is every project. */
  project(): string | undefined;
  settings(): Settings;
  palette: Palette;
  live: LiveHub;
  keys: KeyHub;
  /** vybelog's own screen: `/vybelog`, and selecting the status item. */
  home(): void;
  /** Open the explorer at a node. */
  open(id: string): void;
  /** The node finder, with `initial` already typed. */
  find(initial?: string): void;
  /** The settings screen. */
  openSettings(): void;
  /** Leave the interface's route for where it was opened from. */
  leave(): void;
  toast(message: string, variant?: ToastVariant): void;
  /** A line of text from the person; undefined when they cancel. */
  prompt(title: string, value: string, description?: string): Promise<string | undefined>;
  confirm(title: string, message: string): Promise<boolean>;
  /** One of `options`, chosen by the person; undefined when they cancel. */
  choose<V>(title: string, options: Choice<V>[]): Promise<V | undefined>;
  /** The views (docs/08 §7.3), at `view` or the default one. */
  views(view?: string): void;
  /** Who the interface's writes are attributed to: the settings' name, else `$USER`. */
  person(): string;
  /** Put `text` on the clipboard; whether the terminal took it. */
  copy(text: string): boolean;
  /** Show `message` until the person dismisses it. */
  inform(title: string, message: string): Promise<void>;
  /** The settings file again, as both parts read it. */
  loadSettings(): Loaded;
  /** Write changed settings ("section.key" → value); the path written. Throws why not. */
  saveSettings(changes: Record<string, unknown>): string;
  now(): number;
}

export interface Choice<V> {
  title: string;
  value: V;
  description?: string;
}

export const EnvContext = createContext<Env>();

export function useEnv(): Env {
  const env = useContext(EnvContext);
  if (!env) throw new Error(`the vybelog interface is rendered outside its EnvContext${getOwner() ? "" : ", with no Solid owner"}`);
  return env;
}

const KINDS = ["Claim", "Decision", "Question", "Config", "Run", "Agent", "Track"];

/** Colours for a terminal with no theme to ask: a test, or a theme of another shape. */
export const PLAIN: Palette = {
  text: "#d8dee9",
  muted: "#9aa5b1",
  faint: "#6b7480",
  accent: "#88c0d0",
  error: "#e06c75",
  warning: "#e5c07b",
  success: "#98c379",
  border: "#4c566a",
  selectedBg: "#3b4252",
  selectedFg: "#eceff4",
  kind: (t) => ["#61afef", "#c678dd", "#e5c07b", "#56b6c2", "#9aa5b1", "#98c379", "#d19a66"][KINDS.indexOf(t)] ?? "#9aa5b1",
};

/** The palette from opencode's resolved theme, its semantic tokens only, read defensively. */
export function paletteOf(theme: any): Palette {
  try {
    const cat: any[] = theme.categorical ?? [];
    const p: Palette = {
      text: theme.text.base,
      muted: theme.text.muted,
      faint: theme.text.faint,
      accent: theme.hue?.accent?.[500] ?? theme.text.base,
      error: theme.text.feedback.error.base,
      warning: theme.text.feedback.warning.base,
      success: theme.text.feedback.success.base,
      border: theme.border.base,
      selectedBg: theme.background.selection,
      selectedFg: theme.text.selection,
      kind: (t) => {
        const i = KINDS.indexOf(t);
        return i >= 0 && cat.length ? (cat[i % cat.length][500] ?? theme.text.muted) : theme.text.muted;
      },
    };
    for (const [k, v] of Object.entries(p)) if (v === undefined) throw new Error(`no ${k}`);
    return p;
  } catch {
    return PLAIN;
  }
}
