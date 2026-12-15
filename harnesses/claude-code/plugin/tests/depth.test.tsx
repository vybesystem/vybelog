// The explorer's depth, the card and references (docs/09 §6): lenses, the
// Map, Impact, a path from the mark, a track's story, the edge inspector, copy and
// add to prompt; a fenced vybelog block in a reply drawn as cards; and vybelog:<id>
// in a prompt expanded for the model.

import { expect, test } from "claude-code/testing";

import { ASK, DEC, FOCUS, graph, OLD } from "./fixtures";
import { host, PANE_SITE, settle, START, STATUS } from "./host";

const SURFACES = ["terminal", "desktop"] as const;
const api = (path: string, url: string) => (path === "/status" ? { status: 200, body: STATUS } : graph(path, url));
const focus = (element: string) => ({ component: "Pane", requestId: "vybelog", element, origin: { kind: "person" } }) as never;

test("lenses: n cycles them, and the open groups follow", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: FOCUS } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  expect((await ui.find({ key: "lens" }))?.text).toContain("lens coordinator");
  expect(await ui.find({ type: "Text", text: DEC })).toBeUndefined();
  await ui.press({ key: "lens" });
  expect((await ui.find({ key: "lens" }))?.text).toContain("lens researcher");
  // The researcher's lens opens `supports`, and folds `supersedes`.
  expect(await ui.find({ type: "Text", text: DEC })).toBeDefined();
  expect(await ui.find({ type: "Text", text: "▸ supersedes (23)" })).toBeDefined();
  await ui.press({ key: "lens" });
  expect((await ui.find({ key: "lens" }))?.text).toContain("lens everything");
  await ui.unmount();
});

test("the Map, Impact, a path from the mark, and a track's story, on both surfaces", async ($, on) => {
  host(on, { api });
  await $.session.start(START);
  for (const surface of SURFACES) {
    await $.command.run({ command: "vybelog", args: FOCUS } as never);
    const ui = await $.ui.mount({ ...PANE_SITE, surface });
    await ui.press({ key: "map" });
    expect(await ui.find({ type: "Text", text: /^4 of 4 nodes, 2 hops out · older ← → newer/ })).toBeDefined();
    expect(await ui.findAll({ type: "Text", text: /D dec00000/ })).not.toEqual([]);
    expect(await ui.find({ key: `map:${ASK}` })).toBeDefined();
    // The map's key again: Focus.
    await ui.press({ key: "map" });
    expect(await ui.find({ type: "Text", text: "out → (20)" })).toBeDefined();

    await ui.press({ key: "impact" });
    expect(await ui.find({ type: "Text", text: "1 node rests on it, within 4." })).toBeDefined();
    expect((await ui.find({ key: `imp:${DEC}` }))?.text).toContain("use 9200");
    await ui.press({ key: "back" });

    await ui.press({ key: "mark" });
    await ui.press({ key: "lens" }); // researcher: `supports` opens, so DEC is a neighbour to follow
    await ui.press({ key: "nb:out:0" });
    expect(await ui.find({ type: "Text", text: `Decision ${DEC}` })).toBeDefined();
    await ui.press({ key: "path" });
    expect(await ui.find({ type: "Text", text: `From ◆ ${FOCUS}` })).toBeDefined();
    expect(await ui.find({ type: "Text", text: "│ supports →" })).toBeDefined();
    // Drawn as Lineage is, from its start: the marked node is the one ringed.
    expect((await ui.find({ key: `path:0:${FOCUS}` }))?.text).toContain(`◉ ${FOCUS}`);
    expect((await ui.find({ key: `path:2:${DEC}` }))?.text).toContain(`● ${DEC}`);
    await ui.press({ key: "back" });
    await ui.press({ key: "back" });
    // Back to the coordinator's lens.
    await ui.press({ key: "lens" });
    await ui.press({ key: "lens" });

    await ui.press({ key: "story" });
    expect(await ui.find({ type: "Text", text: "Story of t1: 2 steps, oldest first" })).toBeDefined();
    expect((await ui.find({ key: "story:dec-0000000000e1" }))?.text).toContain("build the interface");
    // One track: `t` again is Focus.
    await ui.press({ key: "story" });
    expect(await ui.find({ type: "Text", text: "out → (20)" })).toBeDefined();
    await ui.unmount();
  }
});

test("a path with no mark is refused, saying how to mark", async ($, on) => {
  const toasts: string[] = [];
  host(on, { api, toasts });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: FOCUS } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "terminal" });
  await ui.press({ key: "path" });
  expect(toasts.at(-1)).toBe("vybelog: mark a node first, with k");
  await ui.unmount();
});

test("the edge inspector, copy, and add to prompt", async ($, on) => {
  host(on, { api });
  const copied: unknown[] = [];
  const filled: unknown[] = [];
  on("ui.copy", (_$, e) => {
    copied.push(e);
    return { value: { isCopied: true } };
  });
  on("prompt.fill", (_$, e) => {
    filled.push(e);
    return { isFilled: true, text: "", cursor: 0 } as never;
  });
  await $.session.start(START);
  await $.command.run({ command: "vybelog", args: FOCUS } as never);
  const ui = await $.ui.mount({ ...PANE_SITE, surface: "desktop" });
  await $.ui.focus(focus("nb:out:0"));
  await ui.press({ key: "edge" });
  expect(await ui.find({ type: "Text", text: `The edge ${FOCUS} supersedes ${OLD(0)}` })).toBeDefined();
  expect(await ui.find({ type: "Text", text: "reason: the port moved" })).toBeDefined();
  expect(await ui.find({ type: "Text", text: /voided 2026-12-12T10:00:00Z by ada: asserted by mistake/ })).toBeDefined();
  expect(await ui.find({ key: "write" })).toBeUndefined();
  await ui.press({ key: "cancel" });
  await ui.press({ key: "copy" });
  expect(copied).toEqual([{ text: `vybelog:${FOCUS}`, surface: "desktop" }]);
  await ui.press({ key: "prompt" });
  expect(filled).toMatchObject([{ text: `vybelog:${FOCUS} `, mode: "insert" }]);
  await ui.unmount();
});

const REPLY = {
  plugin: "vybelog",
  component: "AssistantMessage",
  requestId: "msg-1",
  props: { text: `The node you mean:\n\n\`\`\`vybelog\n${FOCUS}\nOW-1\n\`\`\`\n\nThat is all.`, isFirstOfReply: true },
} as const;

test("a fenced vybelog block in a reply is drawn as a card for each node, on both surfaces", async ($, on) => {
  const clock = host(on, { api });
  await $.session.start(START);
  for (const surface of SURFACES) {
    const ui = await $.ui.mount({ ...REPLY, surface });
    // Read once, a node is drawn at once after.
    if (surface === "terminal") expect(await ui.find({ type: "Text", text: `reading vybelog:${FOCUS}…` })).toBeDefined();
    // The read starts on a timer the render hook set, which the test's clock holds until it moves.
    await clock.advance(1);
    await settle(() => false);
    await ui.redraw();
    expect(await ui.find({ type: "Text", text: `Claim ${FOCUS} · finding, active; n=3` })).toBeDefined();
    expect(await ui.find({ type: "Text", text: "the stub listens on 9200" })).toBeDefined();
    expect(await ui.find({ type: "Text", text: "Claim clm-0000000000d1 · owed, open" })).toBeDefined();
    expect(await ui.find({ type: "Text", text: "drop the shim" })).toBeDefined();
    await ui.unmount();
  }
});

test("an open fence, and a reply with none, are left to the engine", async ($, on) => {
  host(on, { api });
  on("ui.render", ($, e) => {
    const { Text } = $.ui.resolve(e);
    return <Text>engine</Text>;
  });
  await $.session.start(START);
  for (const text of [`Streaming:\n\n\`\`\`vybelog\n${FOCUS}`, "No block here."]) {
    const ui = await $.ui.mount({ ...REPLY, props: { text, isFirstOfReply: true }, surface: "terminal" });
    expect((await ui.find({ type: "Text" }))?.text).toBe("engine");
    await ui.unmount();
  }
});

test("vybelog:<id> in a prompt reaches the model with an account of the node; a command does not", async ($, on) => {
  host(on, { api });
  const reached: string[] = [];
  on("prompt.submit", (_$, e) => {
    reached.push(e.text);
    return { text: e.text } as never;
  });
  await $.session.start(START);
  await $.prompt.submit({ text: `look at vybelog:${FOCUS} and vybelog:clm-ffffffffffff` } as never);
  expect(reached.at(-1)).toBe(
    `look at vybelog:${FOCUS} and vybelog:clm-ffffffffffff\n\n<vybelog-references>\nvybelog:${FOCUS} is a Claim (finding, active; n=3): the stub listens on 9200. On track t1.\nvybelog:clm-ffffffffffff is a Claim: node clm-ffffffffffff.\n</vybelog-references>`,
  );
  await $.prompt.submit({ text: "no reference" } as never);
  expect(reached.at(-1)).toBe("no reference");
});
