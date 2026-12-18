// The harnesses' client of vybelog's JSON API (docs/08 §4), over loopback HTTP.
// Every call has a timeout and answers `undefined` on failure:
// vybelog down is silence, never an error in a session. It needs only `fetch`,
// which a harness without a global one hands in.

import type { AgentTrackResponse, ErrorDto, EventDto, LockEventDto } from "./api";

export type Params = Record<string, string | number | boolean | undefined>;

/**
 * A read's answer, or why there is none: `status` is the server's when it
 * answered (a 5xx is the graph not answering it), and absent when it did not;
 * `late` when the read's bound ran out first, so vybelog may be up but slow.
 */
export type Read<T> = { ok: true; value: T } | { ok: false; status?: number; late?: boolean; error: string };

/** Whether vybelog and its graph answered a read, and in time. */
export type Health = "up" | "slow" | "graph-down" | "down";

export function healthOf(r: Read<unknown>): Health {
  if (r.ok) return "up";
  if (r.late) return "slow";
  if (r.status === undefined) return "down";
  return r.status >= 500 ? "graph-down" : "up";
}

/**
 * What a `FetchFn` throws when its bound runs out: named as the platform's own
 * timeout is, so a read tells a late answer from a refused connection.
 */
export class NoAnswerInTime extends Error {
  constructor(ms: number) {
    super(`no answer in ${ms} ms`);
    this.name = "TimeoutError";
  }
}

/**
 * How a harness sends a request: `fetch`, or the host's own where there is no
 * global one. `timeoutMs` is the request's bound, for a host whose requests take
 * no signal (a Claude Code mod's: docs/09 §4).
 */
export type FetchFn = (url: string, init: RequestInit, timeoutMs: number) => Promise<Response>;

/** A signal that aborts after `ms`, where the platform has one. */
function deadline(ms: number): AbortSignal | undefined {
  const timeout = (globalThis.AbortSignal as { timeout?: (ms: number) => AbortSignal } | undefined)?.timeout;
  return typeof timeout === "function" ? timeout.call(AbortSignal, ms) : undefined;
}

export class Api {
  constructor(
    readonly base: string,
    private readonly fetchFn: FetchFn = (url, init) => fetch(url, init),
  ) {}

  url(path: string, params: Params = {}): string {
    const q = Object.entries(params)
      .filter(([, v]) => v !== undefined)
      .map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(String(v))}`)
      .join("&");
    return `${this.base.replace(/\/+$/, "")}/api/v1${path}${q ? `?${q}` : ""}`;
  }

  async get<T>(path: string, params: Params = {}, timeoutMs = 3000): Promise<T | undefined> {
    const r = await this.read<T>(path, params, timeoutMs);
    return r.ok ? r.value : undefined;
  }

  /** [`get`], saying why when there is no answer. Never throws. */
  async read<T>(path: string, params: Params = {}, timeoutMs = 3000): Promise<Read<T>> {
    return this.send<T>(this.url(path, params), { signal: deadline(timeoutMs) }, timeoutMs);
  }

  /**
   * A write (docs/08 §4.3), by `person`, from `client`: the two headers the API
   * asks of a write, which a web page cannot send. Never throws.
   */
  async write<T>(
    method: "POST" | "PUT",
    path: string,
    body: unknown,
    who: { person: string; client: string },
    params: Params = {},
    timeoutMs = 15_000,
  ): Promise<Read<T>> {
    return this.send<T>(this.url(path, params), {
      method,
      headers: { "content-type": "application/json", "x-vybelog-client": who.client, "x-vybelog-agent": who.person },
      body: JSON.stringify(body),
      signal: deadline(timeoutMs),
    }, timeoutMs);
  }

  private async send<T>(url: string, init: RequestInit, timeoutMs: number): Promise<Read<T>> {
    let r: Response;
    try {
      r = await this.fetchFn(url, init, timeoutMs);
    } catch (err) {
      if ((err as Error)?.name === "TimeoutError") {
        return { ok: false, late: true, error: `vybelog did not answer at ${this.base} within ${timeoutMs} ms` };
      }
      return { ok: false, error: `vybelog is not answering at ${this.base}` };
    }
    try {
      if (r.ok) return { ok: true, value: (await r.json()) as T };
      const body = (await r.json().catch(() => undefined)) as ErrorDto | undefined;
      return { ok: false, status: r.status, error: body?.error ?? `${r.status} ${r.statusText}` };
    } catch (err) {
      return { ok: false, status: r.status, error: String((err as Error)?.message ?? err) };
    }
  }

  /** The track `agent`'s writes land on, as the server would decide it. */
  async trackOf(agent: string, project: string | undefined): Promise<string | undefined> {
    const r = await this.get<AgentTrackResponse>(`/agents/${encodeURIComponent(agent)}/track`, { project });
    return r?.track ?? undefined;
  }
}

/** One server-sent event frame. */
export interface Frame {
  id?: string;
  event: string;
  data: string;
}

/** Split SSE text into complete frames, and the incomplete rest. */
export function parseFrames(text: string): { frames: Frame[]; rest: string } {
  const parts = text.replace(/\r\n/g, "\n").split("\n\n");
  const rest = parts.pop() ?? "";
  const frames: Frame[] = [];
  for (const part of parts) {
    let id: string | undefined;
    let event = "message";
    const data: string[] = [];
    for (const line of part.split("\n")) {
      if (line.startsWith(":")) continue;
      const at = line.indexOf(":");
      const field = at < 0 ? line : line.slice(0, at);
      const value = at < 0 ? "" : line.slice(at + 1).replace(/^ /, "");
      if (field === "id") id = value;
      else if (field === "event") event = value;
      else if (field === "data") data.push(value);
    }
    if (data.length) frames.push({ id, event, data: data.join("\n") });
  }
  return { frames, rest };
}

export interface FollowOptions {
  /** Resume after this event id; default: from the head, what is written from now on. */
  lastId?: string;
  /** How often the server looks at the graph, in ms. */
  pollMs?: number;
  /** Longest wait between reconnections, in ms. */
  maxBackoffMs?: number;
  /** Each lock event (a hold begun, changed or ended); they carry no id. */
  onLock?: (event: LockEventDto) => void;
  /** Whether the stream is connected, each time that changes. */
  onConnected?: (connected: boolean) => void;
}

/**
 * Follow the event stream until `signal` aborts, handing each node event to
 * `on`. It reconnects after any failure, from the last event it handed on, so
 * nothing is lost or handed on twice.
 */
export async function follow(
  api: Api,
  params: Params,
  on: (event: EventDto, id: string | undefined) => Promise<void> | void,
  signal: AbortSignal,
  options: FollowOptions = {},
  fetchFn: typeof fetch = fetch,
): Promise<void> {
  let lastId = options.lastId;
  let backoff = 1000;
  while (!signal.aborted) {
    try {
      const headers: Record<string, string> = { accept: "text/event-stream" };
      if (lastId) headers["last-event-id"] = lastId;
      const r = await fetchFn(api.url("/events", { ...params, poll_ms: options.pollMs }), { headers, signal });
      if (!r.ok || !r.body) throw new Error(`events: ${r.status}`);
      backoff = 1000;
      options.onConnected?.(true);
      const reader = r.body.getReader();
      const decoder = new TextDecoder();
      let buffer = "";
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        const { frames, rest } = parseFrames(buffer);
        buffer = rest;
        for (const f of frames) {
          if (f.event === "lock") {
            try {
              options.onLock?.(JSON.parse(f.data) as LockEventDto);
            } catch {
              // As for a node event: one that fails does not stop the others.
            }
            continue;
          }
          if (f.event !== "node") continue;
          try {
            await on(JSON.parse(f.data) as EventDto, f.id);
          } catch {
            // One event that fails does not stop the others.
          }
          if (f.id) lastId = f.id;
        }
      }
    } catch {
      // Down, or closed: wait, and reconnect from the last event handed on.
    }
    options.onConnected?.(false);
    if (signal.aborted) return;
    await new Promise((done) => setTimeout(done, backoff));
    backoff = Math.min(backoff * 2, options.maxBackoffMs ?? 30_000);
  }
}
