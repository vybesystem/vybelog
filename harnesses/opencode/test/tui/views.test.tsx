/** @jsxImportSource @opentui/solid */
// The views and the writes made from the interface (docs/08 §4.3, §7.3, §7.6),
// rendered with OpenTUI's testRender against a fake API: what each view lists,
// what `a` and `x` write, as whom, after asking, and the lock table's editor.

import { afterEach, describe, expect, test } from "bun:test";
import type { InboxDto, MachineDto, NodeView, OwedDto, Page, ResourcesDto, TrackSummaryDto } from "@vybelog/harness/api";
import type { ViewName } from "@vybelog/harness/model/views";
import { defaults } from "@vybelog/harness/settings";
import { createSignal } from "solid-js";

import { Explorer } from "../../src/tui/explorer/state";
import { ExplorerView } from "../../src/tui/explorer/view";
import { SettingsScreen } from "../../src/tui/settings/screen";
import { ViewsScreen } from "../../src/tui/views/screen";
import { fakeApi, makeEnv, type Reply, scripted, type Sent, show } from "./render";

let cleanup: (() => void)[] = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
});
async function render(...args: Parameters<typeof show>) {
  const s = await show(...args);
  cleanup.push(s.done);
  return s;
}

const page = <T,>(items: T[], next: string | null = null): Page<T> => ({ at: "c", items, more_available: false, next, withheld: [] });
const Q = "qst-0000000000a1";

const INBOX: InboxDto = {
  questions: page([{ id: Q, text: "which port should the stub use?", written: "2026-12-12T11:00:00Z" }]),
  contradictions: page([
    { claim_a: "clm-0000000000b1", claim_b: "clm-0000000000b2", config_a: "c", config_b: "c", cross_config: false, text_a: "9100", text_b: "9200" },
  ]),
  directives: [{ id: "dec-0000000000c1", text: "pause and re-read the brief", track: "t1" }],
  pushes: [],
};

const TRACKS = (cursor: string | null): Page<TrackSummaryDto> =>
  cursor
    ? page([{ name: "t3", handoffs: 0, open_questions: 0 }])
    : page(
        [
          { name: "t1", brief: "the interface", handoffs: 2, last_handoff_at: "2026-12-12T10:00:00Z", open_questions: 1 },
          { name: "t2", handoffs: 1, open_questions: 0 },
        ],
        "c2",
      );

const OWED: Page<OwedDto> = page([{ id: "clm-0000000000d1", ow: "OW-1", n: 1, areas: ["api"], state: "open", state_detail: ["open since today"], text: "drop the shim", tracks: [] }]);

const MACHINE: MachineDto = {
  holds: [
    { agent: "a@1", holder: "h-1", name: "vm", purpose: "suite", since: "2026-12-12T10:00:00Z", state: "held", status: "held", weight: 1, flags: ["OVERDUE (held 2h, expected 30m)"], expect_min: 30 },
  ],
  lines: [],
  running: ["prc-1 dolt sql-server, pid 9 (stop: kill 9)"],
  lock_dir: "/l",
  summaries: [],
};

function server(over: (path: string, sent?: Sent) => Reply | undefined = () => undefined) {
  return fakeApi((url, sent) => {
    const p = url.pathname.replace("/api/v1", "");
    const o = over(p, sent);
    if (o) return o;
    if (sent) return { body: { id: "dec-00000000ffff", text: "dec-00000000ffff  decision written" } };
    if (p === "/inbox") return { body: INBOX };
    if (p === "/tracks") return { body: TRACKS(url.searchParams.get("cursor")) };
    if (p === "/tracks/t1") return { body: { name: "t1", open: true, directives: [], sections: [{ name: "order", body: "Build the views." }], handoffs: [] } };
    if (p === "/owed") return { body: OWED };
    if (p === "/owed/1") return { body: OWED.items[0] };
    if (p === "/machine") return { body: MACHINE };
    return undefined;
  });
}

function Views(props: { start: ViewName }) {
  const [view, setView] = createSignal<ViewName>(props.start);
  return <ViewsScreen view={view} setView={setView} width={130} height={30} onLeave={() => {}} />;
}

describe("the views (docs/08 §7.3)", () => {
  test("the inbox lists what needs a person, with its live feed, and `a` answers in place", async () => {
    const { api, sent } = server();
    const { env, calls } = makeEnv(api, {}, scripted(["use 9200", "it is free"]));
    const s = await render(env, () => <Views start="inbox" />, 130, 30);
    let f = await s.until("which port should the stub use?");
    expect(f).toContain("Open questions (1)");
    expect(f).toContain("9100 ✕ 9200");
    expect(f).toContain("pause and re-read the brief");
    expect(f).toContain("1 Inbox · 2 Tracks · 3 Owed · 4 Machine");
    expect(f).toContain("Live");
    env.live.node({ id: "clm-0000000000e1", kind: "claim", text: "a finding just written", edges: [], written: "now", writer: "w@1" });
    f = await s.until("a finding just written");

    await s.press("a");
    await s.until("1h", false);
    await Bun.sleep(50);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ method: "POST", path: "/answers", body: { question: Q, text: "use 9200", rationale: "it is free" } });
    expect(sent[0]!.headers["x-vybelog-agent"]).toBe("ada");
    expect(sent[0]!.headers["x-vybelog-client"]).toBe("vybelog-opencode");
    expect(sent[0]!.params.get("project")).toBe("proj");
    expect(calls.toasts.at(-1)).toBe(`Answer to ${Q}: dec-00000000ffff`);
  });

  test("tracks page on, show their brief, take a directive; 1–4 switch views", async () => {
    const { api, asked, sent } = server();
    const { env } = makeEnv(api, {}, scripted(["pause", "the plan changed"]));
    const s = await render(env, () => <Views start="tracks" />, 130, 30);
    let f = await s.until("t1  the interface");
    expect(f).toContain("?1");
    expect(f).toContain("## order");
    expect(f).toContain("Build the views.");
    await s.press("down");
    await s.press("down");
    f = await s.until("t3");
    expect(asked.some((u) => u.pathname.endsWith("/tracks") && u.searchParams.get("cursor") === "c2")).toBe(true);
    await s.press("up");
    await s.press("up");
    await s.press("a");
    await Bun.sleep(50);
    expect(sent[0]).toMatchObject({ path: "/directives", body: { track: "t1", text: "pause", rationale: "the plan changed" } });

    await s.press("4");
    f = await s.until("suite");
    expect(f).toContain("OVERDUE");
    await s.press("3");
    await s.until("drop the shim");
  });

  test("owed: `x` offers take, done and close; close records why", async () => {
    const { api, sent } = server();
    const { env, calls } = makeEnv(api, {}, scripted(["Close OW-1 without a build", "not needed after all"]));
    const s = await render(env, () => <Views start="owed" />, 130, 30);
    const f = await s.until("drop the shim");
    expect(f).toContain("open since today");
    await s.press("x");
    await Bun.sleep(50);
    expect(calls.choices[0]!.options).toEqual(["Take OW-1 on a track", "Mark OW-1 done", "Close OW-1 without a build"]);
    expect(sent[0]).toMatchObject({ path: "/owed/OW-1/close", body: { reason: "not needed after all" } });
  });

  test("machine: release a hold; break only when the settings offer it, asking first, naming whom", async () => {
    const asks: string[] = [];
    const { api, sent } = server((p, w) =>
      p === "/locks/break"
        ? { body: w!.body.force ? { lines: ["cutting off vm by a@1"], refused: false, left_alone: false } : { lines: ["would cut off vm by a@1"], refused: true, left_alone: false } }
        : p === "/locks/release"
          ? { body: { released: ["vm by a@1"] } }
          : undefined,
    );
    const settings = defaults("/home/u");
    const { env, calls } = makeEnv(api, { confirm: async (t, m) => (asks.push(`${t}|${m}`), true), settings: () => settings }, scripted([undefined, "Break vm"]));
    const s = await render(env, () => <Views start="machine" />, 130, 30);
    const f = await s.until("suite");
    expect(f).toContain("stop: kill 9");
    expect(f).toContain("OVERDUE (held 2h, expected 30m)");
    await s.press("down");
    await s.until("never run from here");
    await s.press("up");
    await s.press("a");
    await Bun.sleep(50);
    expect(sent[0]).toMatchObject({ path: "/locks/release", body: { holder: "h-1" } });
    expect(calls.toasts.at(-1)).toBe("Released vm by a@1");

    // Not offered until the setting is on.
    await s.press("x");
    await Bun.sleep(30);
    expect(calls.choices[0]!.options).toEqual(["Release vm"]);
    settings.advanced.lock_break = true;
    await s.press("x");
    await Bun.sleep(80);
    expect(calls.choices[1]!.options).toEqual(["Release vm", "Break vm"]);
    expect(sent.slice(1).map((x) => [x.path, x.body.force ?? false])).toEqual([
      ["/locks/break", false],
      ["/locks/break", true],
    ]);
    expect(asks.at(-1)).toBe("Cut off the holders of vm?|would cut off vm by a@1");
  });

  test("a refused write says the refusal; a declined one writes nothing", async () => {
    const { api, sent } = server((p, w) => (w && p === "/directives" ? { status: 422, body: { error: "no track t1 has been briefed" } } : undefined));
    let ok = false;
    const { env, calls } = makeEnv(api, { confirm: async () => ok }, scripted(["pause", "why", "pause", "why"]));
    const s = await render(env, () => <Views start="tracks" />, 130, 30);
    await s.until("t1  the interface");
    await s.press("a");
    await Bun.sleep(50);
    expect(sent).toHaveLength(0);
    ok = true;
    await s.press("a");
    await Bun.sleep(50);
    expect(sent).toHaveLength(1);
    expect(calls.toasts.at(-1)).toBe("Refused: no track t1 has been briefed");
  });
});

describe("writes from the explorer (docs/08 §4.3)", () => {
  test("`x` offers supersede, retract, link, and voiding the selected edge", async () => {
    const view: NodeView = {
      at: "c",
      more_available: false,
      withheld: [], tracks: [],
      node: { id: "clm-0000000000f1", label: "the stub listens on 9200", node_type: "Claim", state: [], detail: [] },
      groups: [
        { etype: "supports", direction: "out", count: 1, items: [{ etype: "supports", direction: "out", other: { id: "dec-0000000000f2", label: "use 9200", node_type: "Decision", state: [], detail: [] } }] },
        { etype: "under-config", direction: "out", count: 1, items: [{ etype: "under-config", direction: "out", other: { id: "cfg-0000000000f3", label: "c", node_type: "Config", state: [], detail: [] } }] },
      ],
    };
    const { api, sent } = server((p) => (p.startsWith("/nodes/clm-0000000000f1") ? { body: p.endsWith("/history") ? page([]) : view } : undefined));
    const { env, calls } = makeEnv(api, {}, scripted(["Void the edge clm-0000000000f1 supports dec-0000000000f2", "asserted by mistake"]));
    const ex = new Explorer("clm-0000000000f1", "everything");
    const s = await render(env, () => <ExplorerView ex={ex} width={140} height={24} onLeave={() => {}} />, 140, 24);
    await s.until("supports (1)");
    await s.press("x");
    await Bun.sleep(60);
    expect(calls.choices[0]!.options).toEqual([
      "Supersede it with a new belief",
      "Retract it",
      "Link it to another node",
      "Void the edge clm-0000000000f1 supports dec-0000000000f2",
    ]);
    expect(sent[0]).toMatchObject({
      path: "/links",
      body: { edge: "supports", from: "clm-0000000000f1", to: "dec-0000000000f2", void: true, reason: "asserted by mistake" },
    });
  });
});

describe("editing the lock table (docs/08 §7.6)", () => {
  const TABLE: ResourcesDto = {
    source: "file",
    path: "/l/resources.toml",
    hash: "h1",
    text: '[vm]\ncapacity = 8\nunit = "guest"\n',
    builtin_text: "",
    problem: null,
    lock_dir: "/l",
    described: [],
    resources: [{ name: "vm", capacity: 8, unit: "guest", check_available: false, reserve: 0, held: 3, free: 5, over: 0, queued: 0, holders: [] }],
    cpu: null,
  };

  test("checked, shown as a diff with its effect, confirmed with a reason, written against what was read", async () => {
    let put: Reply = { status: 409, body: { error: "the lock table changed after it was read" } };
    const { api, sent } = server((p, w) =>
      p === "/resources" && !w
        ? { body: TABLE }
        : p === "/resources/check"
          ? { body: { resources: [], described: [], effect: [{ name: "vm", held: 3, capacity: 2, over: 1, could_grant: [], never: ["b@2 (4 of vm)"] }] } }
          : p === "/resources" && w
            ? put
            : undefined,
    );
    const { env, calls } = makeEnv(api, {}, scripted(["a smaller machine", "a smaller machine"]));
    const s = await render(env, () => <SettingsScreen width={120} height={34} onLeave={() => {}} />, 120, 34);
    await s.until("vybelog settings");
    await s.press("left");
    await s.until("e edits the table here");
    await s.press("e");
    await s.until("editing /l/resources.toml");
    // Edit in place: the capacity's 8 becomes 2.
    await s.press("down");
    for (let i = 0; i < 12; i++) await s.press("right");
    await s.press("backspace");
    await s.type("2");
    s.t.mockInput.pressKey("s", { ctrl: true });
    let f = await s.until("What it does now");
    expect(f).toContain("- capacity = 8");
    expect(f).toContain("+ capacity = 2");
    expect(f).toContain("vm: 3 held against a capacity of 2, 1 over");
    expect(f).toContain("can never be granted, so their waits end: b@2 (4 of vm)");
    expect(sent.find((x) => x.path === "/resources/check")!.body.text).toContain("capacity = 2");

    await s.press("enter");
    await Bun.sleep(50);
    const write = sent.find((x) => x.method === "PUT")!;
    expect(write.body).toMatchObject({ if_match: "h1", reason: "a smaller machine" });
    expect(write.headers["x-vybelog-agent"]).toBe("ada");
    expect(calls.toasts.at(-1)).toBe("The table changed after it was read: open it again to edit what is there now");

    put = { body: { decision: "dec-00000000abcd", hash: "h2", effect: [] } };
    await s.press("enter");
    await Bun.sleep(50);
    expect(calls.toasts.at(-1)).toBe("The lock table is written, and recorded as dec-00000000abcd");
    f = await s.until("e edits the table here");
  });
});
