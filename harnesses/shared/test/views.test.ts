// The views' rows, the notification rules and the table diff (docs/08 §7.1,
// §7.3, §7.6), apart from drawing them.

import { describe, expect, test } from "bun:test";

import type { EventDto, HoldDto, InboxDto, MachineDto } from "../src/api";
import { changed, diffLines } from "../src/model/diff";
import { machineNotices, type Notice, nodeNotices, Notifier } from "../src/model/notify";
import { inboxRows, machineRows, owedRows, selectable, trackRows } from "../src/model/views";

const NOW = Date.parse("2026-12-12T12:00:00Z");
const page = <T>(items: T[], more = false) => ({ at: "c", items, more_available: more, next: null, withheld: [] });

const hold = (over: Partial<HoldDto>): HoldDto => ({
  agent: "a@1",
  holder: "h1",
  name: "vm",
  purpose: "tests",
  since: "2026-12-12T11:50:00Z",
  state: "held",
  status: "held",
  weight: 1,
  flags: [],
  ...over,
});

describe("the views' rows (docs/08 §7.3)", () => {
  test("the inbox lists what needs a person, in parts, each answerable or openable", () => {
    const inbox: InboxDto = {
      questions: page([{ id: "qst-000000000001", text: "which port?", written: "2026-12-12T11:00:00Z" }], true),
      contradictions: page([
        { claim_a: "clm-a", claim_b: "clm-b", config_a: "c1", config_b: "c1", cross_config: false, text_a: "9100", text_b: "9200" },
      ]),
      directives: [{ id: "dec-d", text: "pause", track: "t" }],
      pushes: [
        { id: "clm-p", after: [], branch: "main", checks: "tests pass", commit: "abcdef123", cycle: false, repo: "r", state: "ready", waits: [], writer: "w" },
        { id: "clm-q", after: [], branch: "main", checks: "", commit: "1234567", cycle: false, repo: "r", state: "waiting", waits: ["x"], writer: "w" },
      ],
    };
    const rows = inboxRows(inbox, NOW);
    expect(rows.map((r) => (r.heading ? `# ${r.text}` : `${r.kind}:${r.text}`))).toEqual([
      "# Open questions (1+)",
      "question:which port?",
      "# Contradictions (1)",
      "contradiction:9100 ✕ 9200",
      "# Directives in force (1)",
      "directive:pause",
      "# Ready to push (1)",
      "push:r main abcdef1",
    ]);
    expect(rows[1]).toMatchObject({ action: "answer", age: "1h", id: "qst-000000000001" });
    expect(rows[3]!.mark).toEqual({ text: "same config", tone: "error" });
    expect(selectable(rows)).toEqual([1, 3, 5, 7]);
  });

  test("tracks, owed items and the machine, each with its main action", () => {
    const tracks = trackRows(
      page([{ name: "vybelog/opencode", brief: "the interface", handoffs: 3, last_handoff_at: "2026-12-12T09:00:00Z", open_questions: 2 }]),
      NOW,
    );
    expect(tracks[0]).toMatchObject({ kind: "track", age: "3h", action: "directive", mark: { text: "?2" } });

    const owed = owedRows(
      page([
        { id: "clm-o1", ow: "OW-1", n: 1, areas: [], state: "open", state_detail: [], text: "drop the shim", tracks: [] },
        { id: "clm-o2", ow: "OW-2", n: 2, areas: [], state: "done", state_detail: [], text: "rename", tracks: [] },
      ]),
    );
    expect(owed.map((r) => [r.kind, r.action, r.mark?.text])).toEqual([
      ["OW-1", "take", "open"],
      ["OW-2", undefined, "done"],
    ]);

    const m: MachineDto = {
      holds: [
        hold({ flags: ["OVERDUE (held 2h, expected 30m)"] }),
        hold({ holder: "h2", state: "waiting", status: "waiting", agent: "b@2" }),
        hold({ holder: "h3", status: "dead" }),
      ],
      lines: [],
      running: ["prc-1 dolt sql-server, pid 9 (stop: kill 9)"],
      lock_dir: "/l",
      summaries: [],
    };
    const rows = machineRows(m, NOW);
    expect(rows.map((r) => (r.heading ? "#" : `${r.kind}|${r.mark?.text ?? ""}|${r.action ?? ""}`))).toEqual([
      "#",
      "held|OVERDUE|release",
      "waiting|waiting|release",
      "held|DEAD|",
      "#",
      "process||",
    ]);
    // A process left running shows its stop command, and has no action: nothing runs it.
    expect(rows.at(-1)!.text).toContain("stop: kill 9");
  });
});

const event = (over: Partial<EventDto>): EventDto => ({ id: "clm-e", kind: "claim", text: "t", edges: [], written: "now", ...over });

describe("notifications (docs/08 §7.1)", () => {
  test("graph events raise the notices they are, and the person's own question is remembered", () => {
    const me = { person: "ada", asked: new Set<string>() };
    expect(nodeNotices(event({ id: "qst-1", kind: "question", writer: "agent@x" }), me).map((n) => n.kind)).toEqual(["question"]);
    expect(nodeNotices(event({ id: "qst-2", kind: "question", writer: "ada" }), me)).toEqual([]);
    expect(me.asked.has("qst-2")).toBe(true);
    expect(nodeNotices(event({ id: "dec-a", kind: "decision", writer: "agent@x", edges: [{ etype: "answers", to: "qst-2" }] }), me).map((n) => n.kind)).toEqual([
      "my-answer",
    ]);
    expect(nodeNotices(event({ edges: [{ etype: "answers", to: "qst-1" }] }), me)).toEqual([]);
    expect(nodeNotices(event({ kind: "decision", mark: "directive", track: "t" }), me).map((n) => n.title)).toEqual(["Directive to t"]);
    expect(nodeNotices(event({ edges: [{ etype: "contradicts", to: "clm-x" }] }), me).map((n) => n.kind)).toEqual(["contradiction"]);
  });

  test("machine conditions: overdue, idle, orphaned, a long wait, the heat gate", () => {
    const m: MachineDto = {
      holds: [
        hold({ flags: ["OVERDUE (held 2h, expected 30m)", "IDLE (its processes used little CPU for 20m while 1 wait)"] }),
        hold({ holder: "h2", status: "orphaned" }),
        hold({ holder: "h3", state: "waiting", status: "waiting", since: "2026-12-12T11:45:00Z" }),
        hold({ holder: "h4", state: "waiting", status: "waiting", since: "2026-12-12T11:55:00Z" }),
      ],
      lines: [],
      running: [],
      lock_dir: "/l",
      summaries: [],
    };
    const cpu = { cores: [], pool: [], reserved: [], max_temp_c: 85, temp_c: 90 };
    const kinds = machineNotices(m, cpu, NOW, 10).map((n) => `${n.kind}:${n.key}`);
    expect(kinds).toEqual(["hold-overdue:overdue:h1", "hold-idle:idle:h1", "orphaned:orphaned:h2", "queue-wait:wait:h3", "heat-gate:heat"]);
    expect(machineNotices(m, { ...cpu, temp_c: 60 }, NOW, 10).some((n) => n.kind === "heat-gate")).toBe(false);
  });

  test("only the chosen kinds are told, each once; a machine condition again after it clears", () => {
    const told: Notice[] = [];
    let chosen = ["question", "heat-gate"];
    const n = new Notifier(() => chosen, (x) => told.push(x));
    const q: Notice = { kind: "question", key: "q:1", title: "", message: "" };
    const d: Notice = { kind: "directive", key: "d:1", title: "", message: "" };
    const heat: Notice = { kind: "heat-gate", key: "heat", title: "", message: "" };
    n.events([q, d, q]);
    expect(told.map((x) => x.key)).toEqual(["q:1"]);
    n.machine([heat]);
    n.machine([heat]);
    expect(told.map((x) => x.key)).toEqual(["q:1", "heat"]);
    n.machine([]);
    n.machine([heat]);
    expect(told.map((x) => x.key)).toEqual(["q:1", "heat", "heat"]);
    chosen = [];
    n.events([{ ...q, key: "q:2" }]);
    expect(told.length).toBe(3);
  });
});

describe("the table diff (docs/08 §7.6)", () => {
  test("lines kept, removed and added, in order", () => {
    const d = diffLines('[vm]\ncapacity = 8\nunit = "guest"\n', '[vm]\ncapacity = 4\nunit = "guest"\n[gpu0]\n');
    expect(d).toEqual([
      { kind: "same", text: "[vm]" },
      { kind: "del", text: "capacity = 8" },
      { kind: "add", text: "capacity = 4" },
      { kind: "same", text: 'unit = "guest"' },
      { kind: "add", text: "[gpu0]" },
    ]);
    expect(changed(d)).toBe(true);
    expect(changed(diffLines("a\n", "a\n"))).toBe(false);
    expect(diffLines("", "[vm]\n")).toEqual([{ kind: "add", text: "[vm]" }]);
  });
});
