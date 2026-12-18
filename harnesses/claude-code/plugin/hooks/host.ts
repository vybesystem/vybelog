// Reaching vybelog from a hook (docs/09 §4). The shared client runs over the host's
// fetch, and every request races its bound: a call on $ in flight does not count
// against a hook's budget, and the host's fetch takes no timeout.

import type { EngineInterface } from "claude-code";

import { Api, NoAnswerInTime, type FetchFn } from "./shared/api-client";

const LATE = Symbol("late");

/** `work`, or `undefined` once `ms` has passed. */
export async function bounded<T>($: EngineInterface, work: Promise<T>, ms: number): Promise<T | undefined> {
  const stop = new AbortController();
  const late = $.clock.sleep(ms, { signal: stop.signal }).then(
    () => LATE,
    () => LATE,
  );
  try {
    const won = await Promise.race([work, late]);
    return won === LATE ? undefined : (won as T);
  } finally {
    stop.abort();
  }
}

/** The shared client, sending through the host. */
export function apiFor($: EngineInterface, server: string): Api {
  const send: FetchFn = async (url, init, timeoutMs) => {
    const headers = (init.headers ?? {}) as Record<string, string>;
    const body = typeof init.body === "string" ? init.body : undefined;
    const r = await bounded($, $.http.fetch(url, { method: init.method ?? "GET", headers, body }), timeoutMs);
    if (!r) throw new NoAnswerInTime(timeoutMs);
    return { ok: r.ok, status: r.status, statusText: "", json: async () => JSON.parse(r.text) } as unknown as Response;
  };
  return new Api(server, send);
}

/** The project a directory maps to, as `vybelog project-name` derives it. */
export async function projectOf($: EngineInterface, bin: string, dir: string): Promise<string | undefined> {
  try {
    const r = await $.process.run([bin, "project-name", dir], { timeoutMs: 2000 });
    const name = r.stdout.trim();
    return r.exitCode === 0 && name ? name : undefined;
  } catch {
    return undefined;
  }
}
