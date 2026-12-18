// The band above the prompt (docs/09 §6): the status item from a status
// read, bad settings reported with the defaults standing, vybelog down said
// without waiting, vybelog slow said as slow, and nothing drawn when nothing
// is chosen.

import { expect, test } from "claude-code/testing";

import { BAND, host, START, STATUS } from "./host";

const SURFACES = ["terminal", "desktop"] as const;

test("the band shows health, questions, directives, contradictions, owed, holds and the track, on both surfaces", async ($, on) => {
  host(on);
  await $.session.start(START);
  for (const surface of SURFACES) {
    const ui = await $.ui.mount({ ...BAND, surface });
    for (const text of ["vybelog", "●", "?2", "⚑1", "✕1", "OW14", "heavy", "· track build/x"]) {
      expect((await ui.find({ type: "Text", text }))?.text).toBe(text);
    }
    expect(await ui.find({ key: "open" })).toBeDefined();
    await ui.unmount();
  }
});

test("a bad settings file is reported in the band, and the defaults stand", async ($, on) => {
  const fetched: string[] = [];
  host(on, { settings: '[connection]\nserver = 5\n[interface]\nrows = "many"\n', fetched });
  await $.session.start(START);
  const ui = await $.ui.mount({ ...BAND, surface: "desktop" });
  expect((await ui.find({ type: "Text", text: /settings/ }))?.text).toBe("settings ✕2");
  // The default server, since the file's was not a string.
  expect(fetched[0]).toStartWith("http://127.0.0.1:8377/api/v1/status?project=proj&agent=main%40sess0001");
  await ui.unmount();
});

test("a file that does not parse is reported too", async ($, on) => {
  host(on, { settings: "[connection\nserver = 1\n" });
  await $.session.start(START);
  const ui = await $.ui.mount({ ...BAND, surface: "terminal" });
  expect((await ui.find({ type: "Text", text: /settings/ }))?.text).toBe("settings ✕1");
  await ui.unmount();
});

test("with vybelog down the band says so, and the session starts at once", async ($, on) => {
  host(on, { api: () => "down" });
  const t0 = Date.now();
  await $.session.start(START);
  expect(Date.now() - t0).toBeLessThan(1000);
  const ui = await $.ui.mount({ ...BAND, surface: "terminal" });
  expect((await ui.find({ type: "Text", text: /down/ }))?.text).toBe("○ down");
  expect(await ui.find({ type: "Text", text: "?2" })).toBeUndefined();
  await ui.unmount();
});

test("a read that does not answer in time says slow, and the band it had stands", async ($, on) => {
  let late = false;
  const clock = host(on, {
    api: (path) => (path !== "/status" ? { status: 404, body: { error: "not found" } } : late ? "late" : { status: 200, body: STATUS }),
  });
  await $.session.start(START);
  const ui = await $.ui.mount({ ...BAND, surface: "terminal" });
  expect((await ui.find({ type: "Text", text: "?2" }))?.text).toBe("?2");
  late = true;
  // The reads that follow get no answer within their 2 s.
  await clock.advance(30_000);
  for (let i = 0; i < 100 && !(await ui.find({ type: "Text", text: /slow/ })); i++) {
    await new Promise((r) => setTimeout(r, 10));
  }
  expect((await ui.find({ type: "Text", text: /slow/ }))?.text).toBe("◔ slow");
  expect(await ui.find({ type: "Text", text: /down/ })).toBeUndefined();
  for (const text of ["?2", "⚑1", "OW14", "· track build/x"]) {
    expect((await ui.find({ type: "Text", text }))?.text).toBe(text);
  }
  await ui.unmount();
});

test("with no items chosen the band leaves the row to the engine", async ($, on) => {
  host(on, { settings: "[ambient]\nstatus_items = []\n" });
  on("ui.render", ($, e) => {
    const { Text } = $.ui.resolve(e);
    return <Text>engine</Text>;
  });
  await $.session.start(START);
  const ui = await $.ui.mount({ ...BAND, surface: "terminal" });
  expect((await ui.find({ type: "Text" }))?.text).toBe("engine");
  await ui.unmount();
});

test("the band's button and /vybelog open the pane with the keys", async ($, on) => {
  const opened: unknown[] = [];
  host(on, { opened });
  await $.session.start(START);
  const ui = await $.ui.mount({ ...BAND, surface: "terminal" });
  await ui.press({ key: "open" });
  await ui.unmount();
  const ran = await $.command.run({ command: "vybelog", args: "" } as never);
  expect(JSON.stringify(ran)).toContain("vybelog opened");
  expect(opened).toEqual([
    { id: "vybelog", title: "vybelog", focus: true },
    { id: "vybelog", title: "vybelog", focus: true },
  ]);
});
