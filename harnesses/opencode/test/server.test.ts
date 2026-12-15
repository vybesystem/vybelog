import { describe, expect, test } from "bun:test";
import { Mcp, Skill } from "@opencode/plugin";
import { Schema } from "effect";

import { argsOf, COMMANDS, type CommandEnv } from "../src/server/commands";
import { blockFor } from "../src/server/brief";
import { fillIdentity } from "../src/server/identity";
import { mcpServer } from "../src/server/mcp";
import { contextTokens, endInput, endsStep } from "../src/server/session-end";
import { type SessionInfo, Sessions } from "../src/server/sessions";
import { madeCommit, ShellCalls, shellEnv } from "../src/server/shell";
import { loadSkill, skillInfo } from "../src/server/skill";
import type { Cli } from "../src/cli";
import { agentName, descriptionOf, modelName, slug } from "@vybelog/harness/names";
import { defaults } from "@vybelog/harness/settings";

const main = { agent: "main@ses_main1", child: false };
const child = { agent: "review the parser@ses_child1", child: true };

describe("identity (docs/08 §3.2)", () => {
  test("remember and hold get the writer when they name none", () => {
    expect(fillIdentity("vybelog_remember", { kind: "question", text: "q" }, main)).toEqual({
      kind: "question",
      text: "q",
      agent: "main@ses_main1",
    });
    expect(fillIdentity("vybelog_hold", { action: "acquire", name: "cpu" }, child)?.agent).toBe(child.agent);
  });

  test("a writer the model named is left alone", () => {
    expect(fillIdentity("vybelog_remember", { text: "q", agent: "someone" }, main)).toBeUndefined();
  });

  test("a link names its writer only when it voids", () => {
    expect(fillIdentity("vybelog_link", { from: "a", to: "b", edge: "supports" }, main)).toBeUndefined();
    expect(fillIdentity("vybelog_link", { from: "a", to: "b", edge: "supports", void: true }, main)?.agent).toBe(main.agent);
  });

  test("a read names its asker only in a child session", () => {
    expect(fillIdentity("vybelog_recall", { query: "resume" }, main)).toBeUndefined();
    expect(fillIdentity("vybelog_recall", { query: "resume" }, child)?.caller).toBe(child.agent);
  });

  test("other tools are not touched", () => {
    expect(fillIdentity("shell", { command: "ls" }, main)).toBeUndefined();
    expect(fillIdentity("vybelog_branch", { action: "list" }, main)).toBeUndefined();
  });
});

describe("names", () => {
  test("a role is written as vybelog-graph's hook::slug writes it", () => {
    // The cases of hook.rs's own tests: one spelling, whatever the punctuation.
    expect(slug("Verify dispatch")).toBe("verify-dispatch");
    expect(slug("verify:dispatch")).toBe("verify-dispatch");
    expect(slug("  review  the\tparser ")).toBe("review-the-parser");
    expect(slug("mail a@b")).toBe("mail-a-b");
    expect(slug("Ünïcode café")).toBe("n-code-caf");
    expect(slug("   ")).toBe("");
    const long = slug("word ".repeat(30));
    expect(long.length).toBeLessThanOrEqual(60);
    expect(long.endsWith("-")).toBe(false);
    expect(agentName("main", "ses_1")).toBe("main@ses_1");
  });

  test("a description keeps its words, with whitespace folded", () => {
    expect(descriptionOf("  review  the\tparser ")).toBe("review the parser");
    expect(descriptionOf("   ")).toBeUndefined();
  });

  test("a model reference reads as provider/model", () => {
    expect(modelName({ providerID: "anthropic", modelID: "claude-sonnet-5-5" })).toBe("anthropic/claude-sonnet-5-5");
    expect(modelName({ providerID: "mock", id: "check" })).toBe("mock/check");
    expect(modelName("anthropic/claude-haiku-5-5")).toBe("anthropic/claude-haiku-5-5");
    expect(modelName(undefined)).toBeUndefined();
  });
});

describe("sessions", () => {
  test("a child is named by its description, a main session by `main`", async () => {
    const s = new Sessions({
      get: async (id) =>
        id === "ses_c" ? { parentID: "ses_m", title: "audit the lock table" } : { parentID: null, title: "chat" },
    });
    expect((await s.info("ses_m")).agent).toBe("main@ses_m");
    const c = await s.info("ses_c");
    expect(c.agent).toBe("audit-the-lock-table@ses_c");
    expect(c.description).toBe("audit the lock table");
    expect(c.parentID).toBe("ses_m");
  });

  test("a description the subagent tool named wins over the title", async () => {
    const s = new Sessions({ get: async () => ({ parentID: "ses_m", title: "a title" }) });
    s.noteSpawn("ses_c", "the spawn's description");
    const c = await s.info("ses_c");
    expect(c.role).toBe("the-spawn-s-description");
    expect(c.description).toBe("the spawn's description");
  });

  test("a failed lookup makes a main session, and nothing throws", async () => {
    const s = new Sessions({ get: async () => Promise.reject(new Error("down")) });
    expect((await s.info("ses_x")).agent).toBe("main@ses_x");
  });
});

describe("shell (docs/08 §3.5, §3.7)", () => {
  test("a command is matched to its session for a few seconds", () => {
    let now = 1000;
    const calls = new ShellCalls(() => now);
    calls.called("cargo test", "ses_1");
    expect(calls.created("cargo test", "/repo")).toBe("ses_1");
    expect(calls.ranIn("cargo test")).toBe("/repo");
    calls.called("make", "ses_2");
    now += 60_000;
    expect(calls.created("make", "/repo")).toBeUndefined();
  });

  test("the environment names the owner as lock run and running read it", () => {
    expect(shellEnv("main@ses_1", "ses_1")).toEqual({
      VYBELOG_AGENT_NAME: "main@ses_1",
      VYBELOG_AGENT: "main@ses_1",
      VYBELOG_SESSION: "ses_1",
    });
  });

  test("a finished commit is found, a failed one or another command is not", () => {
    const ok = { output: { exitCode: 0 } };
    expect(madeCommit("shell", "completed", { command: "git commit -m x" }, ok)).toBe("git commit -m x");
    expect(madeCommit("shell", "completed", { command: "git commit -m x" }, { output: { exitCode: 1 } })).toBeUndefined();
    expect(madeCommit("shell", "error", { command: "git commit -m x" }, undefined)).toBeUndefined();
    expect(madeCommit("shell", "completed", { command: "git log" }, ok)).toBeUndefined();
    expect(madeCommit("read", "completed", { command: "git commit" }, ok)).toBeUndefined();
  });
});

const info = (over: Partial<SessionInfo> = {}): SessionInfo => ({
  id: "ses_c",
  role: "review the parser",
  agent: "review the parser@ses_c",
  startedAt: 0,
  toolCalls: 0,
  briefed: false,
  ...over,
});

describe("session end (docs/08 §3.4)", () => {
  test("a child's end carries its step's summary", () => {
    const input = JSON.parse(
      endInput(
        info({ parentID: "ses_m", description: "review the parser", model: "mock/check", toolCalls: 4, contextTokens: 900 }),
        { dir: "/p", project: "proj" },
        90_000,
      ),
    );
    expect(input).toEqual({
      agent_id: "ses_c",
      harness: "opencode",
      cwd: "/p",
      project: "proj",
      description: "review the parser",
      summary: { model: "mock/check", steps: 4, context_tokens: 900, wall_min: 1.5 },
    });
  });

  test("a main session's end releases only", () => {
    const input = JSON.parse(endInput(info({ id: "ses_m", role: "main", agent: "main@ses_m" }), { dir: "/p" }, 1));
    expect(input).toEqual({ agent_id: "ses_m", harness: "opencode", cwd: "/p" });
  });

  test("a child's idle ends its step; a main session's idle does not, its deletion does", () => {
    expect(endsStep("session.execution.succeeded", info({ parentID: "ses_m" }))).toBe(true);
    expect(endsStep("session.execution.interrupted", info({ parentID: "ses_m" }))).toBe(true);
    expect(endsStep("session.execution.succeeded", info())).toBe(false);
    expect(endsStep("session.deleted", info())).toBe(true);
    expect(endsStep("session.execution.started", info({ parentID: "ses_m" }))).toBe(false);
  });

  test("a step's context is its input and cache tokens", () => {
    expect(contextTokens({ input: 4, output: 9, reasoning: 0, cache: { read: 100, write: 20 } })).toBe(124);
    expect(contextTokens(undefined)).toBeUndefined();
  });
});

describe("MCP registration (docs/08 §3.1)", () => {
  test("the value validates against opencode's schema, for a project and for none", () => {
    const s = defaults("/home/u");
    for (const project of ["codingagent", undefined]) {
      const value = mcpServer(s, project);
      expect(() => Schema.decodeUnknownSync(Mcp.RemoteConfig)(value)).not.toThrow();
    }
    expect(mcpServer(s, "codingagent").url).toBe("http://127.0.0.1:8377/mcp/codingagent");
    expect(mcpServer(s, undefined).url).toBe("http://127.0.0.1:8377/mcp");
    expect(mcpServer(s, "x").codemode).toBe(false);
  });
});

function fakeCli(answers: Record<string, string>, calls: string[][] = []): Cli {
  return async (args) => {
    calls.push(args);
    const key = Object.keys(answers).find((k) => args.join(" ").startsWith(k));
    return key ? { ok: true, stdout: answers[key] } : { ok: false, stdout: "" };
  };
}

describe("the instructions block (docs/08 §3.3)", () => {
  const s = defaults("/home/u");

  test("a main session gets the briefing, and nothing when nothing is unresolved", async () => {
    const calls: string[][] = [];
    const run = fakeCli({ context: "OPEN QUESTIONS\n- qst-1 which port?" }, calls);
    expect(await blockFor(info({ id: "ses_m", role: "main" }), s, run, { dir: "/p", project: "proj" })).toContain("qst-1");
    expect(calls[0]).toEqual(["context", "--max-tokens", "400", "--project", "proj"]);
    const quiet = fakeCli({ context: "vybelog: nothing unresolved" });
    expect(await blockFor(info({ id: "ses_m", role: "main" }), s, quiet, { dir: "/p" })).toBeUndefined();
  });

  test("a child gets the subagent text, asked with its role and project", async () => {
    const calls: string[][] = [];
    const run = fakeCli({ "hook subagent-context": "vybelog is ... track oc-t" }, calls);
    const text = await blockFor(info({ parentID: "ses_m", description: "review the parser" }), s, run, { dir: "/p", project: "proj" });
    expect(text).toContain("track oc-t");
    expect(calls[0]).toEqual(["hook", "subagent-context", "--harness", "opencode", "--role", "review the parser", "--project", "proj"]);
  });

  test("the graph down is silence", async () => {
    expect(await blockFor(info({ id: "ses_m", role: "main" }), s, fakeCli({}), { dir: "/p" })).toBeUndefined();
  });
});

describe("the skill (docs/08 §3.8)", () => {
  test("the shipped skill validates against opencode's schema", () => {
    const skill = loadSkill();
    expect(skill).toBeDefined();
    expect(skill!.content).toContain("vybelog_recall");
    expect(skill!.content).not.toContain("mcp__vybelog__");
    expect(() => Schema.decodeUnknownSync(Skill.Info)(skill)).not.toThrow();
  });

  test("a file without frontmatter gives no skill", () => {
    expect(skillInfo("/x/SKILL.md", "# no frontmatter")).toBeUndefined();
  });
});

describe("commands (docs/08 §3.8)", () => {
  test("arguments are the prompt without the command", () => {
    expect(argsOf("vybelog-owed", "/vybelog-owed drop the shim")).toBe("drop the shim");
    expect(argsOf("vybelog-owed", "drop the shim")).toBe("drop the shim");
  });

  test("/vybelog-owed records the item as the session's writer and says its id", async () => {
    const calls: string[][] = [];
    const told: string[] = [];
    const env: CommandEnv = {
      run: fakeCli({ "owed add": "OW-12  clm-x  recorded in project proj" }, calls),
      project: "proj",
      agentOf: async () => "main@ses_m",
      putBlock: async () => {},
      setTrack: () => {},
      tell: async (_s, text) => {
        told.push(text);
      },
    };
    await COMMANDS.find((c) => c.name === "vybelog-owed")!.run("ses_m", "drop the shim", env);
    expect(calls[0]).toEqual(["owed", "add", "--project", "proj", "--agent", "main@ses_m", "drop the shim"]);
    expect(told[0]).toContain("OW-12");
  });

  test("every command name is prefixed", () => {
    for (const c of COMMANDS) expect(c.name.startsWith("vybelog-")).toBe(true);
  });
});
