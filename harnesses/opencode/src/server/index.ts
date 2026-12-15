// vybelog's opencode plugin, server part (docs/08 §3): the harness integration.
//
// It follows the hooks' rules: it never blocks (every call to vybelog has a
// timeout), it is fast and small, and it decides nothing. With vybelog down,
// sessions start and run as if it were absent. It keeps its state per project
// location, as opencode keeps one plugin instance per location.

import type { Plugin } from "@opencode/plugin";

import type { NodeView } from "@vybelog/harness/api";
import { Api, follow } from "@vybelog/harness/api-client";
import { referenceBlock } from "@vybelog/harness/model/refs";
import { cli, projectName } from "../cli";
import { modelName } from "@vybelog/harness/names";
import { loadSettings } from "@vybelog/harness/settings-file";
import { BLOCK, blockFor } from "./brief";
import { argsOf, COMMANDS, type CommandEnv } from "./commands";
import { fillIdentity, SERVER } from "./identity";
import { Live, questionWritten } from "./live";
import { mcpServer } from "./mcp";
import { contextTokens, endInput, endsStep } from "./session-end";
import { type SessionInfo, Sessions } from "./sessions";
import { madeCommit, ShellCalls, shellEnv } from "./shell";
import { loadSkill } from "./skill";

type Context = Plugin.Context;

const plugin: Plugin.Plugin = {
  id: "vybelog",
  async setup(ctx: Context) {
    const { settings } = loadSettings();
    const run = cli(settings.connection.vybelog_bin);
    const dir = ctx.location.directory;
    const project = settings.scope.project || (await projectName(run, dir));
    const where = { dir, project };
    const sessions = new Sessions({
      get: async (sessionID) => (await ctx.session.get({ sessionID } as never)) as never,
    });
    const shell = new ShellCalls();
    const api = new Api(settings.connection.server);
    const tell = async (sessionID: string, text: string, resume: boolean) => {
      await ctx.session.synthetic({ sessionID, text, resume } as never);
    };
    // §3.3 and §3.6: each session's block is its base, its track's directives
    // and the answers to its questions, kept by `live`.
    const live = new Live(settings, {
      putBlock: async (sessionID, text) => {
        if (text) await ctx.session.instructions.entry.put({ sessionID, key: BLOCK, value: text } as never);
        else await ctx.session.instructions.entry.remove({ sessionID, key: BLOCK } as never).catch(() => {});
      },
      tell,
      trackOf: (agent) => api.trackOf(agent, project),
    });

    // §3.1: vybelog for this location's project, Code Mode off.
    ctx.mcp.transform((editor) => editor.set(SERVER, mcpServer(settings, project) as never));

    // §3.2 and §3.7: the writer of each vybelog call; whose each shell command is.
    ctx.tool.hook("execute.before", async (e) => {
      try {
        const s = await sessions.info(e.sessionID);
        s.toolCalls += 1;
        const filled = fillIdentity(e.tool, e.input, { agent: s.agent, child: !!s.parentID });
        if (filled) e.input = filled;
        const command = (e.input as { command?: unknown } | undefined)?.command;
        if (e.tool === "shell" && typeof command === "string") shell.called(command, e.sessionID);
      } catch {
        // A hook that fails leaves the call as the model wrote it.
      }
    });

    // §3.5, and the child's description from the subagent tool's result.
    ctx.tool.hook("execute.after", async (e) => {
      try {
        const result = (e as { result?: unknown }).result as { output?: { sessionID?: string } } | undefined;
        if (e.tool === "subagent" && e.status === "completed" && result?.output?.sessionID) {
          sessions.noteSpawn(result.output.sessionID, (e.input as { description?: string } | undefined)?.description);
        }
        if (e.status === "completed") {
          const question = questionWritten(e.tool, e.input, result?.output ?? result);
          if (question) live.asked(question, e.sessionID);
        }
        const command = settings.agent.commit_seeding ? madeCommit(e.tool, e.status, e.input, result) : undefined;
        if (command) {
          // Awaited, as Claude Code's PostToolUse hook is: one commit seeds in well
          // under a second, and a seeding left running dies with a short-lived
          // opencode (`opencode run`) before it lands.
          const stdin = JSON.stringify({ command, cwd: shell.ranIn(command) ?? dir, project_dir: dir });
          await run(["hook", "post-commit"], { stdin, timeoutMs: 20_000 });
        }
      } catch {
        // Silence: a commit not folded in is found by the next one.
      }
    });

    ctx.shell.hook("create.before", async (e) => {
      try {
        const sessionID = shell.created(e.command, e.cwd);
        if (!sessionID || !settings.agent.shell_identity) return;
        const s = await sessions.info(sessionID);
        Object.assign(e.env, shellEnv(s.agent, sessionID));
      } catch {
        // The command runs with the CLI's own defaults.
      }
    });

    // §3.3: the instructions block, on the first prompt seen for each session.
    ctx.session.hook("prompt", async (e) => {
      // §7.5: each `vybelog:<id>` the prompt holds is told after it, briefly,
      // so the model reads the node the person meant.
      try {
        const block = await referenceBlock(e.prompt.text, (ref) =>
          api.get<NodeView>(`/nodes/${encodeURIComponent(ref)}`, { project }),
        );
        if (block) e.prompt.text += block;
      } catch {
        // Not told: the prompt goes as it was written.
      }
      try {
        const s = await sessions.info(e.sessionID);
        live.known(e.sessionID, s.agent);
        if (s.briefed) return;
        s.briefed = true;
        const text = await blockFor(s, settings, run, where);
        if (text) await live.setBase(e.sessionID, text);
      } catch {
        // No block: the session runs as Claude Code's does with the graph down.
      }
    });

    ctx.session.hook("context", (e) => {
      const s = sessions.peek(e.sessionID);
      const model = modelName(e.model);
      if (s && model) s.model = model;
      // It reads its block on this request.
      live.step(e.sessionID);
    });

    // §3.6: an answer that landed while the session worked, and that it did not
    // read before going idle, wakes it now.
    ctx.session.hook("experimental.idle", async (e) => {
      try {
        await live.idle(e.sessionID);
      } catch {
        // Not woken: it reads the answer in its block at its next prompt.
      }
    });

    // §3.8.
    const skill = loadSkill();
    if (skill) ctx.skill.transform((editor) => editor.add(skill as never));
    const env: CommandEnv = {
      run,
      project,
      agentOf: async (sessionID) => (await sessions.info(sessionID)).agent,
      putBlock: async (sessionID, text) => {
        live.known(sessionID, (await sessions.info(sessionID)).agent);
        await live.setBase(sessionID, text);
      },
      setTrack: (sessionID, track) => live.setTrack(sessionID, track),
      tell,
    };
    ctx.command.transform((editor) => {
      for (const c of COMMANDS) {
        editor.add({
          name: c.name,
          description: c.description,
          execute: async (input) => {
            try {
              await c.run(input.sessionID, argsOf(c.name, input.prompt?.text ?? ""), env);
            } catch {
              // A command that fails says nothing.
            }
          },
        });
      }
    });

    // §3.6: vybelog's own events, from now on.
    const stop = new AbortController();
    if (settings.agent.live_directives || settings.agent.wake_on_answer !== "off") {
      void follow(api, { project }, (ev) => live.onEvent(ev), stop.signal);
    }

    // §3.4: a session's step ends; release and record.
    void followOpencode(ctx, stop.signal, async (type, data) => {
      const sessionID = data.sessionID as string | undefined;
      if (!sessionID) return;
      if (type === "session.execution.started") live.busy(sessionID);
      if (type === "session.deleted") live.forget(sessionID);
      if (type === "session.step.ended") {
        const s = sessions.peek(sessionID);
        const tokens = contextTokens(data.tokens);
        if (s && tokens !== undefined) s.contextTokens = tokens;
        return;
      }
      const s = sessions.peek(sessionID);
      if (!endsStep(type, s)) return;
      const info: SessionInfo = s ?? { id: sessionID, role: "main", agent: `main@${sessionID}`, startedAt: Date.now(), toolCalls: 0, briefed: true };
      await run(["hook", "subagent-stop"], { stdin: endInput(info, where, Date.now()), timeoutMs: 5000 });
      if (type === "session.deleted") sessions.forget(sessionID);
      else {
        // A child may be given more work: its next step is measured afresh.
        info.toolCalls = 0;
        info.startedAt = Date.now();
      }
    });

    return () => stop.abort();
  },
};

export default plugin;

/** Follow opencode's events, handing each session event to `on`, until `signal`. */
async function followOpencode(
  ctx: Context,
  signal: AbortSignal,
  on: (type: string, data: Record<string, unknown>) => Promise<void>,
) {
  try {
    for await (const ev of ctx.event.subscribe({ signal } as never)) {
      const type = (ev as { type: string }).type;
      if (!type.startsWith("session.")) continue;
      try {
        await on(type, ((ev as { data?: Record<string, unknown> }).data ?? {}) as Record<string, unknown>);
      } catch {
        // One event that fails does not stop the others.
      }
    }
  } catch {
    // Ended with the plugin, or opencode's stream closed: nothing to undo.
  }
}
