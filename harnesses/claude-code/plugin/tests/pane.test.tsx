// The pane (docs/09 §6): the views with their rows and the detail beside
// the focused one, the finder, the explorer's Focus and Lineage, and settings
// drawn from the schema with compute resources read-only, on both surfaces.

import { expect, test } from "claude-code/testing";

import { DEC, FOCUS, graph, OLD } from "./fixtures";
import { host, PANE_SITE, START, STATUS } from "./host";

const SURFACES = ["terminal", "desktop"] as const;
const api = (path: string, url: string) => (path === "/status" ? { status: 200, body: STATUS } : graph(path, url));

test("the views: Inbox's rows, the others by their keys, and a page past the first", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  for (const surface of SURFACES) {
    await $.command.run({ command: "vybelog", args: "" } as never);
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    expect(await ui.find({ type: "Button", text: /which port should the stub use\?/ })).toBeDefined();
    expect(await ui.find({ type: "Button", text: /pause and re-read the brief/ })).toBeDefined();
    await ui.press({ key: "view:tracks" });
    expect(await ui.find({ key: "row:t1" })).toBeDefined();
    expect(await ui.find({ key: "row:t3" })).toBeUndefined();
    await ui.press({ key: "next" });
    expect(await ui.find({ key: "row:t3" })).toBeDefined();
    await ui.press({ key: "view:owed" });
    expect((await ui.find({ key: "row:OW-1" }))?.text).toContain("drop the shim");
    await ui.press({ key: "view:machine" });
    expect((await ui.find({ key: "row:h-1" }))?.text).toContain("vm");
    await ui.press({ key: "view:inbox" });
    await ui.unmount();
  }
});

test("the detail follows the ring: a track's brief, directives and handoffs; an owed item's state", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  await ui.press({ key: "view:tracks" });
  await $.ui.focus({ component: "Pane", requestId: "vybelog", element: "row:t1", origin: { kind: "person" } } as never);
  for (const text of [/## order/, /pause and re-read the brief/, /handoffs \(1\)/, /views done; next the explorer/]) {
    expect(await ui.find({ type: "Text", text })).toBeDefined();
  }
  await ui.press({ key: "view:owed" });
  await $.ui.focus({ component: "Pane", requestId: "vybelog", element: "row:OW-1", origin: { kind: "person" } } as never);
  expect(await ui.find({ type: "Text", text: /open since today/ })).toBeDefined();
  expect(await ui.find({ type: "Text", text: /areas: api/ })).toBeDefined();
  await ui.unmount();
});

test("the explorer: Focus with its sides by the lens, a neighbour followed, back, and Lineage", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  for (const surface of SURFACES) {
    const ran = await $.command.run({ command: "vybelog", args: FOCUS } as never);
    expect(JSON.stringify(ran)).toContain(`vybelog opened at ${FOCUS}`);
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    expect(await ui.find({ type: "Text", text: `Claim ${FOCUS} · finding, active; n=3` })).toBeDefined();
    expect(await ui.find({ type: "Text", text: "out → (20)" })).toBeDefined();
    // The coordinator's lens folds `supports`: its heading, and none of its rows.
    expect(await ui.find({ type: "Text", text: "▸ supports (1)" })).toBeDefined();
    expect(await ui.find({ type: "Text", text: DEC })).toBeUndefined();
    expect(await ui.find({ type: "Text", text: "  +3 not shown" })).toBeDefined();
    await ui.press({ key: "nb:out:0" });
    expect(await ui.find({ type: "Text", text: `Claim ${OLD(0)}` })).toBeDefined();
    await ui.press({ key: "back" });
    expect(await ui.find({ type: "Text", text: `Claim ${FOCUS} · finding, active; n=3` })).toBeDefined();
    await ui.press({ key: "lineage" });
    expect(await ui.find({ type: "Button", text: new RegExp(`◉ ${FOCUS}`) })).toBeDefined();
    expect(await ui.find({ type: "Text", text: /│ supersedes: moved again/ })).toBeDefined();
    expect(await ui.find({ type: "Text", text: /voided: asserted by mistake/ })).toBeDefined();
    await ui.press({ key: "lineage" });
    await ui.unmount();
  }
});

test("the finder: words find nodes, and a hit opens the explorer", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  for (const surface of SURFACES) {
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    await ui.press({ key: "find" });
    await ui.input({ key: "query", text: "stub", kind: "change" } as never);
    expect((await ui.find({ key: `hit:${FOCUS}` }))?.text).toContain("the stub listens on 9200");
    await ui.press({ key: `hit:${FOCUS}` });
    expect(await ui.find({ type: "Text", text: `Claim ${FOCUS} · finding, active; n=3` })).toBeDefined();
    await ui.unmount();
  }
});

test("settings: drawn from the schema; a switch, a choice, a set and a number staged and written", async ($, on) => {
  const written: string[] = [];
  host(on, { api, written });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "desktop" });
  await ui.press({ key: "settings" });
  for (const title of ["Connection", "Scope", "Identity", "Agents", "Notifications"]) {
    expect(await ui.find({ type: "Text", text: title })).toBeDefined();
  }
  await ui.press({ key: "set:scope.all_projects" });
  expect((await ui.find({ key: "set:scope.all_projects" }))?.text).toContain("All projects: on *");
  await ui.press({ key: "set:agent.wake_on_answer" });
  await ui.press({ key: "set:notify.events:question" });
  await ui.input({ key: "in:interface.rows", text: "40" } as never);
  await ui.press({ key: "write" });
  expect(written.length).toBe(1);
  expect(written[0]).toContain("all_projects = true");
  expect(written[0]).toContain('wake_on_answer = "off"');
  expect(written[0]).toContain("rows = 40");
  expect(written[0]).not.toContain('"question"');
  // Written, the screen reads the file again: no change is pending.
  expect((await ui.find({ key: "set:scope.all_projects" }))?.text).toContain("All projects: on");
  expect((await ui.find({ key: "set:scope.all_projects" }))?.text).not.toContain("*");
  await ui.unmount();
});

test("settings: a number out of range is refused; compute resources are shown, read-only", async ($, on) => {
  const written: string[] = [];
  const toasts: string[] = [];
  host(on, { api, written, toasts });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  await ui.press({ key: "settings" });
  await ui.input({ key: "in:interface.rows", text: "9999" } as never);
  expect(toasts.join(" ")).toContain("a whole number from");
  await ui.press({ key: "write" });
  expect(written.length).toBe(0);
  await ui.press({ key: "resources" });
  expect(await ui.find({ type: "Text", text: "Compute resources" })).toBeDefined();
  for (const text of [/^memory\s+26 of 48 GB/, /^vm\s+3 of 2 guest/, /cpu pool 2-13 \(8\) · reserved 0-9 \(4\)/, /heat gate: no new grant at 85 °C/]) {
    expect(await ui.find({ type: "Text", text })).toBeDefined();
  }
  await ui.unmount();
});

test("the Inbox's first block is this session: its agent and track, the track's next step, what it wrote", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  expect(await ui.find({ type: "Text", text: "This session: main@sess0001 · track t1 (bound by resume)" })).toBeDefined();
  expect((await ui.find({ key: "row:me:next" }))?.text).toContain("next");
  expect((await ui.find({ key: "row:me:clm-0000000000e5" }))?.text).toContain("the views draw");
  await ui.press({ key: "row:me:clm-0000000000e5" });
  expect(await ui.find({ type: "Text", text: /^Claim clm-0000000000e5/ })).toBeDefined();
  await ui.unmount();
});

test("with ambient.sidebar off, the Inbox has no session block", async ($, on) => {
  host(on, { api, settings: "[ambient]\nsidebar = false\n" });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: "" } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "desktop" });
  expect(await ui.find({ type: "Text", text: /^This session:/ })).toBeUndefined();
  expect(await ui.find({ type: "Button", text: /which port should the stub use\?/ })).toBeDefined();
  await ui.unmount();
});
