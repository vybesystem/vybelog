// One explorer's state: the route has one and the session panel another, each
// kept for as long as the TUI runs, so leaving and coming back finds it as it was.

import { back, EMPTY, forward, go, type Lens, type Nav } from "@vybelog/harness/model/explorer";
import { type Accessor, batch, createSignal, type Setter } from "solid-js";

/**
 * What the explorer shows of the node (docs/08 §7.2): its edges (Focus), its
 * supersession chain (Lineage), its neighbourhood drawn (Map), the path from the
 * marked node, what rests on it (Impact), or its track's story.
 */
export type Mode = "focus" | "lineage" | "map" | "path" | "impact" | "story";
export type SideName = "in" | "out";

export interface Selection {
  in: number;
  out: number;
  /** The row of Lineage, the Map, a path, Impact or a story. */
  list: number;
}

const NONE: Selection = { in: 0, out: 0, list: 0 };

export class Explorer {
  readonly nav: Accessor<Nav>;
  readonly mode: Accessor<Mode>;
  /** The side ↑ and ↓ move in. */
  readonly side: Accessor<SideName>;
  readonly sel: Accessor<Selection>;
  readonly lens: Accessor<Lens>;
  /** The node marked, from which a path is drawn. */
  readonly mark: Accessor<string | undefined>;
  /** The track whose story is shown. */
  readonly track: Accessor<string | undefined>;
  private readonly setNav: Setter<Nav>;
  private readonly setModeRaw: Setter<Mode>;
  readonly setSide: Setter<SideName>;
  readonly setSel: Setter<Selection>;
  readonly setLens: Setter<Lens>;
  readonly setMark: Setter<string | undefined>;
  readonly setTrack: Setter<string | undefined>;

  constructor(start?: string, lens: Lens = "coordinator") {
    [this.nav, this.setNav] = createSignal<Nav>(start ? go(EMPTY, start) : EMPTY);
    [this.mode, this.setModeRaw] = createSignal<Mode>("focus");
    [this.side, this.setSide] = createSignal<SideName>("out");
    [this.sel, this.setSel] = createSignal<Selection>(NONE);
    [this.lens, this.setLens] = createSignal<Lens>(lens);
    [this.mark, this.setMark] = createSignal<string>();
    [this.track, this.setTrack] = createSignal<string>();
  }

  current(): string | undefined {
    return this.nav().current;
  }

  /** Show `mode`, its selection from the top. */
  setMode(mode: Mode) {
    batch(() => {
      this.setModeRaw(mode);
      this.setSel((s) => ({ ...s, list: 0 }));
    });
  }

  private moved(nav: Nav | undefined): boolean {
    if (!nav) return false;
    batch(() => {
      this.setNav(nav);
      this.setSel(NONE);
      this.setSide("out");
    });
    return true;
  }

  go(id: string) {
    this.moved(go(this.nav(), id));
  }

  /** False when there is nowhere to go back to. */
  back(): boolean {
    return this.moved(back(this.nav()));
  }

  forward(): boolean {
    return this.moved(forward(this.nav()));
  }
}
