// A write to the graph from the interface (docs/08 §4.3): said in words first and
// confirmed when the settings ask for it, attributed to the person, and its
// result, or the tool's refusal word for word, told in a toast.

import type { WrittenDto } from "@vybelog/harness/api";
import type { Params } from "@vybelog/harness/api-client";

import type { Env } from "./env";

/** The client header the interface's writes carry. */
export const CLIENT = "vybelog-opencode";

/**
 * Post `body` to `path` once the person confirms `summary`; the result, or
 * undefined when they decline or the write is refused (which is said).
 */
export async function write<T = WrittenDto>(
  env: Env,
  path: string,
  body: unknown,
  summary: string,
  params: Params = {},
): Promise<T | undefined> {
  if (env.settings().identity.confirm_writes && !(await env.confirm("Write to the graph?", `${summary}\n\nAs ${env.person()}.`)))
    return undefined;
  const r = await env.api.write<T>("POST", path, body, { person: env.person(), client: CLIENT }, { project: env.project(), ...params });
  if (!r.ok) {
    env.toast(r.status === undefined ? r.error : `Refused: ${r.error}`, "error");
    return undefined;
  }
  const id = (r.value as { id?: string | null }).id;
  env.toast(id ? `${summary}: ${id}` : summary, "success");
  env.live.bump();
  return r.value;
}

/** Ask for a line; undefined when the person cancels or leaves it empty. */
export async function ask(env: Env, title: string, description?: string, value = ""): Promise<string | undefined> {
  const text = (await env.prompt(title, value, description))?.trim();
  return text ? text : undefined;
}
