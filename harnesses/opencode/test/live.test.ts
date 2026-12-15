import { describe, expect, test } from "bun:test";

import type { EventDto } from "@vybelog/harness/api";
import { defaults } from "@vybelog/harness/settings";
import { Live, type LiveEffects, questionWritten, wakeText } from "../src/server/live";

const ev = (over: Partial<EventDto>): EventDto => ({
  id: "dec-000000000001",
  kind: "decision",
  writer: "coordinator",
  project: "p",
  written: "2026-12-12T00:00:00Z",
  text: "a text",
  track: null,
  mark: null,
  edges: [],
  ...over,
});

function fixture(tracks: Record<string, string> = {}) {
  const blocks = new Map<string, string>();
  const told: { sid: string; text: string; resume: boolean }[] = [];
  const effects: LiveEffects = {
    putBlock: async (sid, text) => {
      blocks.set(sid, text);
    },
    tell: async (sid, text, resume) => {
      told.push({ sid, text, resume });
    },
    trackOf: async (agent) => tracks[agent],
  };
  const live = new Live(defaults("/home/u"), effects);
  return { live, blocks, told };
}

describe("live directives (docs/08 §3.6)", () => {
  test("a directive for a session's track joins its block, and its track's handoff drops it", async () => {
    const { live, blocks } = fixture({ "audit@ses_c": "t-audit" });
    live.known("ses_c", "audit@ses_c");
    live.known("ses_m", "main@ses_m");
    await live.setBase("ses_c", "the subagent text");
    await live.onEvent(ev({ id: "dec-d1", mark: "directive", track: "t-audit", text: "pause and re-read" }));
    expect(blocks.get("ses_c")).toBe("the subagent text\n\nDIRECTIVE dec-d1 for track t-audit, until your next handoff: pause and re-read");
    expect(blocks.has("ses_m")).toBe(false);
    await live.onEvent(ev({ id: "clm-h1", kind: "claim", mark: "handoff", track: "t-audit" }));
    expect(blocks.get("ses_c")).toBe("the subagent text");
  });

  test("a main session's track is the one /vybelog-resume set", async () => {
    const { live, blocks } = fixture();
    live.known("ses_m", "main@ses_m");
    live.setTrack("ses_m", "t-x");
    await live.onEvent(ev({ mark: "directive", track: "t-x", text: "stop" }));
    expect(blocks.get("ses_m")).toContain("DIRECTIVE");
  });

  test("directives can be switched off", async () => {
    const settings = defaults("/home/u");
    settings.agent.live_directives = false;
    const blocks = new Map<string, string>();
    const live = new Live(settings, { putBlock: async (s, t) => void blocks.set(s, t), tell: async () => {}, trackOf: async () => "t" });
    live.known("ses_c", "x@ses_c");
    await live.onEvent(ev({ mark: "directive", track: "t" }));
    expect(blocks.size).toBe(0);
  });
});

describe("answers (docs/08 §3.6)", () => {
  const answer = ev({ id: "dec-a1", text: "use 9200", edges: [{ etype: "answers", to: "qst-q1" }] });

  test("an idle asker is woken with a message naming the answer", async () => {
    const { live, blocks, told } = fixture();
    live.known("ses_m", "main@ses_m");
    live.asked("qst-q1", "ses_m");
    await live.idle("ses_m");
    await live.onEvent(answer);
    expect(blocks.get("ses_m")).toBe("ANSWERED qst-q1 by dec-a1: use 9200");
    expect(told).toEqual([{ sid: "ses_m", text: wakeText({ question: "qst-q1", by: "dec-a1", text: "use 9200" }), resume: true }]);
  });

  test("a busy asker is never interrupted, and reads it at its next step", async () => {
    const { live, blocks, told } = fixture();
    live.known("ses_m", "main@ses_m");
    live.asked("qst-q1", "ses_m");
    live.busy("ses_m");
    await live.onEvent(answer);
    expect(told).toEqual([]);
    expect(blocks.get("ses_m")).toContain("ANSWERED qst-q1");
    live.step("ses_m");
    await live.idle("ses_m");
    expect(told).toEqual([]);
  });

  test("a busy asker that goes idle without a step is woken then", async () => {
    const { live, told } = fixture();
    live.known("ses_m", "main@ses_m");
    live.asked("qst-q1", "ses_m");
    live.busy("ses_m");
    await live.onEvent(answer);
    await live.idle("ses_m");
    expect(told.length).toBe(1);
  });

  test("waking can be switched off, and a question nobody here asked wakes nobody", async () => {
    const settings = defaults("/home/u");
    settings.agent.wake_on_answer = "off";
    const told: string[] = [];
    const live = new Live(settings, { putBlock: async () => {}, tell: async (s) => void told.push(s), trackOf: async () => undefined });
    live.known("ses_m", "main@ses_m");
    live.asked("qst-q1", "ses_m");
    await live.idle("ses_m");
    await live.onEvent(answer);
    await live.onEvent(ev({ edges: [{ etype: "answers", to: "qst-other" }] }));
    expect(told).toEqual([]);
  });

  test("a question is recognised from remember's result", () => {
    expect(questionWritten("vybelog_remember", { kind: "question" }, "qst-0123456789ab  question written\n  produced-by run-x")).toBe("qst-0123456789ab");
    expect(questionWritten("vybelog_remember", { kind: "claim" }, "clm-0123456789ab  claim written")).toBeUndefined();
    expect(questionWritten("shell", { kind: "question" }, "qst-0123456789ab  question written")).toBeUndefined();
  });
});
