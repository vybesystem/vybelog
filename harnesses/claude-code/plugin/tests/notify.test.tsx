// Notifications (docs/09 §6): the events the settings choose and no others,
// each told once, from the stream's frames through the curl child, as a toast and a
// notice by the person's own channel; machine conditions from reading the machine.

import { expect, test, type TestBody } from "claude-code/testing";

import { graph } from "./fixtures";
import { host, settle, START, STATUS } from "./host";

const api = (path: string, url: string) => (path === "/status" ? { status: 200, body: STATUS } : graph(path, url));

let n = 0;
const frame = (event: string, data: Record<string, unknown>) =>
  `event: ${event}\nid: c${++n}\ndata: ${JSON.stringify({ edges: [], project: "proj", written: "2026-12-13T00:00:00Z", track: null, mark: null, ...data })}\n\n`;

function record(on: Parameters<TestBody>[1]) {
  const toasts: string[] = [];
  const notices: string[] = [];
  on("ui.notify", (_$, e) => {
    notices.push(`${e.title}: ${e.text}`);
    return { value: { isSent: true, channel: "terminal_bell" } };
  });
  return { toasts, notices };
}

test("graph events from the stream: told once each, by toast and by the person's channel", async ($, on) => {
  const { toasts, notices } = record(on);
  const q = frame("node", { id: "qst-00000000a001", kind: "question", text: "which host?", writer: "other" });
  host(on, {
    api,
    toasts,
    stream: [
      q,
      // The same question again, as a reconnection may bring it: told once.
      q,
      frame("node", { id: "dec-00000000a002", kind: "decision", mark: "directive", track: "t1", text: "pause", writer: "lead" }),
      frame("node", { id: "clm-00000000a003", kind: "claim", text: "9100 after all", writer: "w", edges: [{ etype: "contradicts", to: "clm-x" }] }),
    ],
  });
  await $.session.start(START);
  await settle(() => toasts.length >= 3 && notices.length >= 3);
  expect(toasts).toEqual([
    "vybelog: Open question: which host? (qst-00000000a001)",
    "vybelog: Directive to t1: pause (dec-00000000a002)",
    "vybelog: Contradiction: 9100 after all (clm-00000000a003)",
  ]);
  expect(notices[0]).toBe("vybelog: Open question: which host?");
  expect(notices.length).toBe(3);
});

test("only the chosen events; an answer to the person's own question is told as theirs", async ($, on) => {
  const { toasts, notices } = record(on);
  host(on, {
    api,
    toasts,
    settings: '[notify]\nevents = ["my-answer"]\ndesktop_when_unfocused = false\n',
    stream: [
      frame("node", { id: "qst-00000000b001", kind: "question", text: "mine?", writer: "p" }),
      frame("node", { id: "qst-00000000b002", kind: "question", text: "theirs?", writer: "other" }),
      frame("node", { id: "dec-00000000b003", kind: "decision", text: "yes, yours", writer: "lead", edges: [{ etype: "answers", to: "qst-00000000b001" }] }),
    ],
  });
  await $.session.start(START);
  await settle(() => toasts.length >= 1);
  // A little longer, so a notice that should not come has had its chance.
  await settle(() => false);
  expect(toasts).toEqual(["vybelog: Your question was answered: yes, yours (dec-00000000b003)"]);
  expect(notices).toEqual([]);
});

test("machine conditions: a lock event reads the machine, and an overdue hold is told", async ($, on) => {
  const { toasts } = record(on);
  host(on, { api, toasts, stream: [`event: lock\ndata: {"kind":"held","name":"vm"}\n\n`] });
  await $.session.start(START);
  await settle(() => toasts.length >= 1);
  expect(toasts).toEqual(["vybelog: Hold overdue: vm by a@1: suite. OVERDUE (held 2h, expected 30m)"]);
});
