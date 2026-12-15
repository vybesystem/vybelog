// The interface's one follower of the event stream (docs/08 §4.6, §7.7). Each burst
// of events bumps `version`, once, and so does every half minute: a read that
// tracks it reads again then, and at no other time. What is not drawn listens
// too: notifications take each node, and look at the machine on each bump.

import { type Accessor, batch, createSignal } from "solid-js";

import type { EventDto, LockEventDto } from "@vybelog/harness/api";
import { type Api, follow, type Health, type Params } from "@vybelog/harness/api-client";

/** The events kept for the live feed (docs/08 §7.7). */
const FEED = 200;

export class LiveHub {
  readonly version: Accessor<number>;
  readonly health: Accessor<Health>;
  readonly feed: Accessor<EventDto[]>;
  private readonly setVersion: (f: (v: number) => number) => void;
  private readonly setHealth: (h: Health) => void;
  private readonly setFeed: (f: (e: EventDto[]) => EventDto[]) => void;
  private timer?: ReturnType<typeof setTimeout>;
  private nodeListeners: ((e: EventDto) => void)[] = [];
  private bumpListeners: (() => void)[] = [];

  constructor(
    private readonly burstMs = 300,
    private readonly everyMs = 30_000,
  ) {
    const [version, setVersion] = createSignal(0);
    const [health, setHealth] = createSignal<Health>("up");
    const [feed, setFeed] = createSignal<EventDto[]>([]);
    this.version = version;
    this.health = health;
    this.feed = feed;
    this.setVersion = setVersion;
    this.setHealth = setHealth;
    this.setFeed = setFeed;
  }

  /** Read again, once, after the burst this belongs to. */
  bump() {
    if (this.timer) return;
    this.timer = setTimeout(() => {
      this.timer = undefined;
      this.setVersion((v) => v + 1);
      for (const f of this.bumpListeners) f();
    }, this.burstMs);
  }

  /** `f` with each node written, as it arrives. */
  onNode(f: (e: EventDto) => void) {
    this.nodeListeners.push(f);
  }

  /** `f` each time the reads read again, until the returned function is called. */
  onBump(f: () => void): () => void {
    this.bumpListeners.push(f);
    return () => {
      this.bumpListeners = this.bumpListeners.filter((g) => g !== f);
    };
  }

  /** What the last read said of vybelog and its graph. */
  noteHealth(h: Health) {
    if (h !== this.health()) this.setHealth(h);
  }

  node(e: EventDto) {
    batch(() => {
      this.setFeed((f) => [e, ...f].slice(0, FEED));
      this.bump();
    });
    for (const f of this.nodeListeners) f(e);
  }

  lock(_e: LockEventDto) {
    this.bump();
  }

  /** Follow the stream for `params` until the returned function is called. */
  start(api: Api, params: Params): () => void {
    const stop = new AbortController();
    void follow(api, params, (e) => this.node(e), stop.signal, {
      onLock: (e) => this.lock(e),
      onConnected: () => this.bump(),
    });
    const tick = setInterval(() => this.bump(), this.everyMs);
    return () => {
      stop.abort();
      clearInterval(tick);
      if (this.timer) clearTimeout(this.timer);
    };
  }
}
