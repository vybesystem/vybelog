// The settings every harness shares (docs/08 §6.2, docs/09 §4), read and written
// through the host: one file, ~/.config/vybelog/harness.toml. A file that does not
// parse, or a key with a wrong value, is reported, and the defaults stand for it.

import type { EngineInterface } from "claude-code";

import { type Env, fromRaw, type Settings, settingsPath, toToml, withChanges } from "./shared/settings";
import { parseToml } from "./shared/toml";
import type { VybelogConfig } from "../types";

/** The variables the settings depend on; each is read by its literal name, so the engine can list them. */
export async function environment($: EngineInterface): Promise<{ env: Env; home: string }> {
  const env: Env = {
    HOME: await $.env.get("HOME"),
    XDG_CONFIG_HOME: await $.env.get("XDG_CONFIG_HOME"),
    VYBELOG_BIN: await $.env.get("VYBELOG_BIN"),
    USER: await $.env.get("USER"),
  };
  return { env, home: env.HOME ?? "" };
}

async function readRaw($: EngineInterface, path: string): Promise<Record<string, unknown> | undefined> {
  if (!(await $.fs.exists(path))) return undefined;
  return parseToml(String(await $.fs.read(path)));
}

export async function loadSettings($: EngineInterface): Promise<VybelogConfig> {
  const { env, home } = await environment($);
  const path = settingsPath(env, home);
  const problems: string[] = [];
  let raw: Record<string, unknown> | undefined;
  try {
    raw = await readRaw($, path);
  } catch (err) {
    problems.push(`${path}: ${String((err as Error)?.message ?? err)}`);
  }
  const loaded = fromRaw(raw, env, home);
  return { settings: loaded.settings as unknown as Record<string, unknown>, problems: [...problems, ...loaded.problems], path };
}

/** The settings in a loaded config, typed. */
export const settingsOf = (c: VybelogConfig): Settings => c.settings as unknown as Settings;

/**
 * Write `changes` ("section.key" → value) into the file, keeping what it held
 * that the schema does not name. Throws with the reason when one is refused.
 */
export async function saveSettings($: EngineInterface, changes: Record<string, unknown>): Promise<string> {
  const { env, home } = await environment($);
  const path = settingsPath(env, home);
  const raw = (await readRaw($, path)) ?? {};
  await $.fs.write(path, toToml(withChanges(raw, changes)));
  return path;
}
