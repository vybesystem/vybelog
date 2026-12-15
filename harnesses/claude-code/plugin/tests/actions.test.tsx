// The writes from the pane (docs/09 §6): a row's main action and its menu,
// each a form written through the API's writes as the person, confirmed when the
// settings ask; the node's actions with what rests on it said first; and the lock
// table checked, reviewed and written against the hash it was read at.

import { type Engine, expect, test } from "claude-code/testing";

import { DEC, FOCUS, graph, OLD, Q } from "./fixtures";
import { host, PANE_SITE, type Sent, START, STATUS } from "./host";

const SURFACES = ["terminal", "desktop"] as const;
const focus = (element: string) => ({ component: "Pane", requestId: "vybelog", element, origin: { kind: "person" } }) as never;

/** The graph, with answers to the writes and the impact of FOCUS. */
function api(path: string, url: string, sent?: Sent): { status: number; body: unknown } {
  if (path === "/status") return { status: 200, body: STATUS };
  if (sent) {
    if (path === "/locks/release") return { status: 200, body: { released: ["vm by a@1"] } };
    if (path === "/locks/break") {
      const force = (sent.body as { force?: boolean }).force;
      return { status: 200, body: force ? { refused: false, lines: ["cut off a@1's vm"], left_alone: false } : { refused: true, lines: ["it would cut off a@1"], left_alone: false } };
    }
    if (path === "/owed/OW-1/close") return { status: 422, body: { error: "OW-1 is already closed" } };
    if (path === "/resources/check")
      return { status: 200, body: { described: [], resources: [], effect: [{ name: "vm", held: 3, capacity: 4, over: 0, could_grant: ["y@2"], never: [] }] } };
    if (path === "/resources") return (sent.body as { if_match: string }).if_match === "abc" ? { status: 200, body: { decision: "dec-0000000000f1", effect: [], hash: "def" } } : { status: 409, body: { error: "stale" } };
    return { status: 200, body: { id: "clm-0000000000f0", text: "written" } };
  }
  if (path === `/nodes/${FOCUS}/impact`)
    return {
      status: 200,
      body: { nodes: [{ id: FOCUS, depth: 0, label: "focus", node_type: "Claim" }, { id: DEC, depth: 1, label: "use 9200", node_type: "Decision" }], edges: [], reached: 2, cut: false, timed_out: false, depth: 4, cap: 200 },
    };
  return graph(path, url);
}

async function open($: Engine, args = "") {
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args } as never);
}

test("a question answered from the Inbox: the form, the confirmation, the write as the person", async ($, on) => {
  const sent: Sent[] = [];
  host(on, { api, sent });
  await $.session.start(START);
  for (const surface of SURFACES) {
    sent.length = 0;
    await $.command.run({ command: "vybelog", args: "" } as never);
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    await $.ui.focus(focus(`row:${Q}`));
    await ui.press({ key: "act" });
    expect(await ui.find({ type: "Text", text: "Answer the question" })).toBeDefined();
    await ui.input({ key: "field:text", text: "9200", kind: "change" } as never);
    await ui.input({ key: "field:rationale", text: "it is free", kind: "change" } as never);
    await ui.press({ key: "write" });
    // identity.confirm_writes is on by default: nothing is sent before the yes.
    expect(sent.length).toBe(0);
    expect((await ui.find({ type: "Text", text: /Answer to qst-0000000000a1: 9200/ }))?.text).toContain("As p.");
    await ui.press({ key: "yes" });
    expect(sent).toEqual([
      {
        method: "POST",
        path: "/answers",
        body: { question: Q, text: "9200", rationale: "it is free" },
        headers: { "content-type": "application/json", "x-vybelog-client": "vybelog-claude-code", "x-vybelog-agent": "p" },
      },
    ]);
    // The form is gone: the Inbox again.
    expect(await ui.find({ key: "field:text" })).toBeUndefined();
    await ui.unmount();
  }
});

test("a directive from a track's menu, unconfirmed when the settings say so; a refused write keeps its form", async ($, on) => {
  const sent: Sent[] = [];
  const toasts: string[] = [];
  host(on, { api, sent, toasts, settings: "[identity]\nconfirm_writes = false\n" });
  await open($);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "desktop" });
  await ui.press({ key: "view:tracks" });
  await $.ui.focus(focus("row:t1"));
  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:directive" });
  await ui.input({ key: "field:text", text: "pause", kind: "change" } as never);
  await ui.input({ key: "field:rationale", text: "the brief changed", kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(sent.map((x) => [x.path, x.body])).toEqual([["/directives", { track: "t1", text: "pause", rationale: "the brief changed" }]]);
  expect(toasts.at(-1)).toBe("vybelog: Directive to t1: clm-0000000000f0");

  await ui.press({ key: "view:owed" });
  await $.ui.focus(focus("row:OW-1"));
  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:close" });
  await ui.input({ key: "field:reason", text: "kept as built", kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(toasts.at(-1)).toBe("vybelog: refused: OW-1 is already closed");
  expect((await ui.find({ key: "field:reason" }))).toBeDefined();
  await ui.press({ key: "cancel" });
  await ui.unmount();
});

test("a hold released from Machine; breaking one is offered only by the setting, and asks naming whom it cuts off", async ($, on) => {
  const sent: Sent[] = [];
  host(on, { api, sent, settings: "[identity]\nconfirm_writes = false\n[advanced]\nlock_break = true\n" });
  await open($);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  await ui.press({ key: "view:machine" });
  await $.ui.focus(focus("row:h-1"));
  await ui.press({ key: "act" });
  await ui.press({ key: "write" });
  expect(sent.map((x) => [x.path, x.body])).toEqual([["/locks/release", { holder: "h-1" }]]);
  await $.ui.focus(focus("row:h-1"));
  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:break" });
  expect(await ui.find({ type: "Text", text: "it would cut off a@1" })).toBeDefined();
  await ui.press({ key: "write" });
  expect(sent.map((x) => [x.path, x.body]).slice(1)).toEqual([
    ["/locks/break", { name: "vm" }],
    ["/locks/break", { name: "vm", force: true }],
  ]);
  await ui.unmount();
});

test("the node's actions: supersede says what rests on it first; link checks its edge; an edge voided", async ($, on) => {
  const sent: Sent[] = [];
  const toasts: string[] = [];
  host(on, { api, sent, toasts, settings: "[identity]\nconfirm_writes = false\n" });
  await open($, FOCUS);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "desktop" });
  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:supersede" });
  expect(await ui.find({ type: "Text", text: `1 node rests on ${FOCUS}:` })).toBeDefined();
  expect(await ui.find({ type: "Text", text: `${DEC} use 9200` })).toBeDefined();
  await ui.input({ key: "field:text", text: "the stub listens on 9300", kind: "change" } as never);
  await ui.input({ key: "field:reason", text: "moved again", kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(sent.at(-1)).toMatchObject({
    path: "/nodes",
    body: { kind: "claim", text: "the stub listens on 9300", links: [{ edge: "supersedes", to: FOCUS, reason: "moved again" }] },
  });

  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:link" });
  await ui.input({ key: "field:edge", text: "contradicts", kind: "change" } as never);
  await ui.input({ key: "field:to", text: DEC, kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(toasts.at(-1)).toBe("vybelog: contradicts needs a reason");
  await ui.input({ key: "field:edge", text: "blesses", kind: "change" } as never);
  await ui.input({ key: "field:reason", text: "x", kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(toasts.at(-1)).toContain("vybelog: the edge is one of supersedes");
  await ui.press({ key: "cancel" });

  // The first edge out, under the coordinator's lens, is `supersedes` to OLD(0).
  await $.ui.focus(focus("nb:out:0"));
  await ui.press({ key: "actions" });
  await ui.press({ key: "menu:void" });
  await ui.input({ key: "field:reason", text: "asserted by mistake", kind: "change" } as never);
  await ui.press({ key: "write" });
  expect(sent.at(-1)).toMatchObject({ path: "/links", body: { edge: "supersedes", from: FOCUS, to: OLD(0), void: true, reason: "asserted by mistake" } });
  await ui.unmount();
});

test("the lock table: edited, checked, reviewed with its diff and effect, written with a reason against its hash", async ($, on) => {
  const sent: Sent[] = [];
  const toasts: string[] = [];
  host(on, { api, sent, toasts });
  await open($);
  for (const surface of SURFACES) {
    sent.length = 0;
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    await ui.press({ key: "settings" });
    await ui.press({ key: "resources" });
    await ui.press({ key: "edit" });
    expect((await ui.find({ key: "field:text" }))?.text).toContain("capacity = 2");
    await ui.press({ key: "write" });
    expect(await ui.find({ type: "Text", text: "Nothing is changed." })).toBeDefined();
    await ui.input({ key: "field:text", text: '[vm]\ncapacity = 4\nunit = "guest"', kind: "change" } as never);
    await ui.press({ key: "write" });
    for (const text of ["- capacity = 2", "+ capacity = 4", "vm: 3 held against a capacity of 4", "granted at once: y@2"]) {
      expect(await ui.find({ type: "Text", text })).toBeDefined();
    }
    await ui.press({ key: "write" });
    expect(toasts.at(-1)).toBe("vybelog: Why the table is changed is needed");
    await ui.input({ key: "field:reason", text: "a second guest fits", kind: "change" } as never);
    await ui.press({ key: "write" });
    expect(sent.map((x) => [x.method, x.path])).toEqual([
      ["POST", "/resources/check"],
      ["POST", "/resources/check"],
      ["PUT", "/resources"],
    ]);
    expect(sent.at(-1)!.body).toEqual({ text: '[vm]\ncapacity = 4\nunit = "guest"\n', if_match: "abc", reason: "a second guest fits" });
    expect(toasts.at(-1)).toBe("vybelog: the lock table is written, and recorded as dec-0000000000f1");
    await ui.unmount();
  }
});
