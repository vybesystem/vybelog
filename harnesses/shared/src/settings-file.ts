// The settings file, read and written on a harness that runs on Bun (docs/08 §6.2).
// What the file means is settings.ts's; this only reads it, parses its TOML and
// writes it back whole, in one rename.

import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname } from "node:path";

import { type Env, fromRaw, type Loaded, settingsPath as pathOf, toToml, withChanges } from "./settings";

export function settingsPath(env: Env = process.env, home = homedir()): string {
  return pathOf(env, home);
}

/** Read the settings: the file over the defaults, then `$VYBELOG_BIN`. Never throws. */
export function loadSettings(
  env: Env = process.env,
  read: (path: string) => string = (p) => readFileSync(p, "utf8"),
  home = homedir(),
): Loaded {
  const path = pathOf(env, home);
  let raw: unknown;
  let unreadable: string | undefined;
  try {
    raw = Bun.TOML.parse(read(path));
  } catch (err) {
    if ((err as NodeJS.ErrnoException)?.code !== "ENOENT") unreadable = `${path}: ${String((err as Error)?.message ?? err)}`;
  }
  const loaded = fromRaw(raw, env, home);
  return { settings: loaded.settings, problems: unreadable ? [unreadable, ...loaded.problems] : loaded.problems };
}

export interface SaveIo {
  read: (path: string) => string;
  write: (path: string, text: string) => void;
}

const fileIo: SaveIo = {
  read: (p) => readFileSync(p, "utf8"),
  write: (p, text) => {
    mkdirSync(dirname(p), { recursive: true, mode: 0o700 });
    const scratch = `${p}.${process.pid}.tmp`;
    writeFileSync(scratch, text, { mode: 0o600 });
    renameSync(scratch, p);
  },
};

/**
 * Write `changes` ("section.key" → value) into the file, whole, and answer its
 * path. Throws with the reason when a value is not one its key may hold, or the
 * file there does not parse (it is not overwritten then).
 */
export function saveSettings(
  changes: Record<string, unknown>,
  env: Env = process.env,
  home = homedir(),
  io: SaveIo = fileIo,
): string {
  const path = pathOf(env, home);
  let text: string | undefined;
  try {
    text = io.read(path);
  } catch (err) {
    if ((err as NodeJS.ErrnoException)?.code !== "ENOENT") throw err;
  }
  const raw = (text === undefined ? {} : Bun.TOML.parse(text)) as Record<string, unknown>;
  io.write(path, toToml(withChanges(raw, changes)));
  return path;
}
