# vybelog in Claude Code: a mod for the interface, and what the hooks cannot do

The design of vybelog's Claude Code mod. It gives Claude Code what docs/08 gives opencode, as one Claude Code mod: a
plugin of function hooks, in TypeScript, against the `claude-code` module of Claude Code 2.1.311.

Operating it (install, rollback, settings, troubleshooting) is docs/03 §3.20.

- **The session integration stays in the shell hooks** (`hooks/`, docs/03 §4): identity, the briefing, subagent text,
  release at `SubagentStop`, commit seeding. They work under `claude -p`, the SDK, and with mods off.
- **The mod adds what a hook cannot do:**
  - a directive pushed into a running session or subagent;
  - an idle session woken when its question is answered;
  - `vybelog:<id>` references expanded in a prompt;
  - a reference put into the prompt box.
- **And the interface:** a band above the prompt with the status item, and one pane with the views, the graph
  explorer and settings, including compute resources. A fenced `vybelog` block in a reply is drawn as a card.

**Nothing new in vybelog itself.** The mod reads the JSON API and event stream of docs/08 §4, writes through the
API's writes, and reads and writes the settings file every harness shares (`~/.config/vybelog/harness.toml`). No
node type, edge type, column or tool changes.

**Where the figures come from.** Figures below were measured on Claude Code 2.1.311, in a private
`CLAUDE_CONFIG_DIR` against a scripted model.

---

## 1. Where each thing lives

| Thing | Lives in | Stored |
|---|---|---|
| Identity, briefing, subagent text, release, commit seeding | the shell hooks, unchanged | nothing new |
| Push, wake, references, add to prompt | the mod's hooks | nothing |
| The band, the pane, the card | the mod's `ui.render` hooks | what they draw from, in `$.state` for the session |
| The data they draw | the JSON API, read by the mod | nothing of the mod's |
| Settings | `~/.config/vybelog/harness.toml` (docs/08 §6.2) | the file |
| Interface-only state (the view, the explorer's back stack) | `$.state`, and `$.store` across sessions | — |

---

## 3. The session additions

**Directives.** When the stream brings a directive for a track:
- the mod finds which of this session's agents write on that track, by `GET /api/v1/agents/{name}/track` for the
  main session (`main@<session>`) and each running subagent (`<slug>@<agent id>`);
- it appends one user row to each, `$.session.append({ message, agentId? })`:
  `vybelog: directive <id> for track <t>: <first 300 characters>. It stands until your next handoff.`
- An agent sees it at its next step, as opencode's refreshed block did.
- The server's own `DIRECTIVE` lines on tool results go on as before, so an agent that makes no step meanwhile still
  sees it at its next vybelog call.

**Waking (only when idle).** When an answer lands for a question this session asked:
- **Who asked** is known from the question's `produced-by` run, named as above.
- **The wake** is `$.prompt.submit({ text: "<qst-id> was answered by <id>: <first 300 characters>" })`.
- **Never a busy session.** Claude Code queues the prompt until the session is idle and never folds it into a
  running turn.
- **A subagent's question** is told to it by an appended row instead, since a subagent cannot be woken by a prompt.
- **Turning it off:** `agent.wake_on_answer = "off"`.

**References.** A `prompt.submit` hook runs `shared/model/refs.ts`'s `referenceBlock` on the prompt's text and adds
what it returns.
- **Bounds:** at most five references, 600 characters each.
- **Time:** its reads race 2 s together. Past that the prompt goes on unchanged, and a `.catch` passes it on if the
  hook fails.

**Add to prompt.** `r` in the explorer runs `$.prompt.fill({ text: "vybelog:<id> ", mode: "insert" })`. opencode could
not do this.

**Agent commands.** `/vybelog-resume <track>`, `/vybelog-handoff`, `/vybelog-owed <text>` and `/vybelog-ask <question>`,
as in docs/08 §3.8:
- `/vybelog-resume <track>` and `/vybelog-owed <text>` answer with their result as the command's text, which the model
  reads;
- `/vybelog-handoff` and `/vybelog-ask` answer with text asking the agent to write the handoff, or record the question
  and carry on.

**The skill.** `skills/guide/SKILL.md` in the plugin: the opencode plugin's skill with Claude Code's names for the
tools, written by the sync and kept in step by a test. It is `/vybelog:guide`; a skill named after the plugin would
take `/vybelog` from the plugin's own command.

**Not done:** shell identity. No hook sets a Bash command's environment, and rewriting the command would change
what the person approves.

---

## 4. Reaching vybelog

**The client.** `Api` from the shared package, over an adapter of `$.http.fetch`:
- the adapter returns a `Response`-like value (`ok`, `status`, `statusText`, `json()`);
- it races the request against the `AbortSignal` the client passes, and against `$.clock.sleep` of the same length,
  so no read outlives its timeout;
- **the window:** the client is built for each hook's `$`, since a `$` is good for its own dispatch.

**The stream.** `session.start` starts a reader that runs for the session's life.
- **The child** is `curl -sN [-H "Last-Event-ID: <last>"] <server>/api/v1/events?project=<p>`, whose pieces are cut
  into frames by the shared `parseFrames`.
- **Reconnecting.** A child that ends is started again with the last id, after 1 s, doubling to 30 s.
- **No curl:** without `curl` on `PATH` the reader polls `/status` every 5 s instead.
- **Reloads:** a reload ends the child with the module, and `session.start` starts a new one.

**Down is silence.** Every read races its bound. A failure answers `undefined`, and the band says `○ down`. A
status read whose bound runs out says `◔ slow` instead, and the band keeps the items and track it last read: the
server is there, only late. In `claude -p` the mod makes no reads past the first while the server is down, so
nothing dangles at exit.

**Settings.** `$.fs.read` of `harness.toml`, parsed by a pure TOML reader added to the shared package for what the
settings writer emits, tested against `Bun.TOML`. The file is written back whole by `$.fs.write` from the shared
`withChanges`. The opencode plugin keeps `Bun.TOML`.

---

## 5. The mod

**Layout.**

```
harnesses/claude-code/
  package.json                 vybelog-claude-code: scripts sync, test, check, e2e
  .claude-plugin/marketplace.json   the folder marketplace: one plugin, source ./plugin
  scripts/sync-shared.ts       writes plugin/hooks/shared/ from ../shared/src
  plugin/                      the plugin folder: what Claude Code loads
    .claude-plugin/plugin.json      name vybelog; types ./types/index.d.ts
    hooks/hooks.json                { "modules": ["./register.tsx"] }
    hooks/register.tsx              wires every hook to the files below
    hooks/shared/                   the copy of harnesses/shared/src, committed
    hooks/*.tsx                     client, live, band, pane, views, explorer, settings, card, session
    types/index.d.ts                the $.state contract
    skills/guide/SKILL.md           the skill
    tests/*.test.tsx                claude plugin test
  test/                        bun tests: the sync check, the e2e harness and its tests
```

**Rules every file keeps.**
- **Render hooks only read.** A render hook never writes `$.state` (the engine skips it). Reads happen in
  handlers, timers and events, which write `$.state`, and the write redraws the readers.
- **Module variables are lost** on every reload, so nothing a drawing needs lives in them.
- **Every read races its bound** (§4).
- **The copy is never edited by hand.** `bun run sync` writes it, and a test fails when it differs from
  `harnesses/shared/src`.

**The state contract** (`types/index.d.ts`, plugin `vybelog`):
- `status`: the band's numbers, health and holds;
- `view` and `page`: the view shown and its rows;
- `explorer`: the focus, mode, lens, mark, back stack, and what each mode read;
- `selected`: the focused row;
- `form`: a write being made;
- `settings`: the loaded settings and their problems;
- `cards`: a family of node cards by id.

Each is `Shaped<...>` with a tag, so a reload of new code declines what old code stored.

---

## 6. The interface

**The band.** An `AbovePrompt` hook draws one row while `ambient` keeps it on:
- **the status item:** `vybelog ● ?2 ⚑1 ✕1 OW14 heavy · track x`, the same items `ambient.status_items` chooses for
  opencode (docs/08 §7.1);
- **a button `[open]`** (hotkey `o` while the band holds the keys, after ctrl+x tab), which opens the pane.
- **Health:** `●` up, `◔ slow`, `● graph down`, `○ down`.
- **Quiet:** it answers `next(e)` (draws nothing) while Claude Code shows a survey there (`e.props.hasSurvey`), or
  when `ambient.status_items` is empty.

**The pane.** One pane, `vybelog`:
- **Opening:** `/vybelog` and the band's button open it with `focus`, so its keys work at once; Esc hands them back to
  the prompt and leaves it open; `q` closes it.
- **Where:** it docks beside the transcript where the terminal is wide enough, and opens full width above the prompt
  when not.
- **What is on it:** the views Inbox, Tracks, Owed and Machine (docs/08 §7.3), the finder, the explorer (Focus,
  Lineage, Map, Path, Impact, Story; docs/08 §7.2), and settings with compute resources (docs/08 §7.6).
- **This session.** opencode's sidebar becomes the Inbox's first block: this session's agent name, its track and the
  nodes it wrote. It is shown while `ambient.sidebar` is on.

**Keys.** Hotkeys are one lowercase letter or digit per Button, and act while the pane holds the keyboard. Tab and the
arrows walk the focus ring, and Enter presses the focused Button. A list's rows are Buttons, so the focused row is the
selected one, and a `ui.focus` hook keeps the detail beside it.

| Key | Where | Action |
|---|---|---|
| `1`–`4` | everywhere | Inbox, Tracks, Owed, Machine |
| `f` | everywhere | find |
| `s` | everywhere | settings |
| `b` | everywhere | back |
| `q` | everywhere | close the pane |
| Enter | a row | open it (a node opens the explorer) |
| `x` | a row, the explorer | every action of the row or node, as a menu |
| `a` | a row | its main action: answer, directive, take, release |
| `l` | explorer | Lineage |
| `g` | explorer | Map (the graph drawn) |
| `i` | explorer | Impact |
| `k`, `p` | explorer | mark, then path from the mark |
| `t` | explorer | the track's story |
| `n` | explorer | the next lens |
| `e` | explorer; compute resources | the edge inspector; edit the lock table |
| `y` | explorer | copy `vybelog:<id>` |
| `r` | explorer | put `vybelog:<id>` into the prompt box |

A key means one thing on each screen. Every list is bounded as docs/08 §7.7 says.

**Writes.** A row action opens a form in the pane: an `Input` for the text, and the reason where one is needed.
Confirming is `[ write ]` (hotkey `w`) or `[ cancel ]` (hotkey `c`); confirming is asked only while
`identity.confirm_writes` is on. A form writes through the API's writes (docs/08 §4.3) as the person, and a toast says
what was written or the refusal, word for word.

**The lock table editor** (`e` in compute resources):
- **Edit:** an `Input` with `rows`, holding the file's text, or the built-in table's.
- **Check:** `w` checks it against the API, which uses the lock crate's parser.
- **Review:** the diff, drawn as `Code` with `format: "diff"`, and its effect on what is held and queued.
- **Write:** a reason, then the write against the hash the edit started from.
- **Refusals:** a stale file, or the graph down.

**The card.** An `AssistantMessage` hook draws a fenced `vybelog` block as one card per id or `OW-` number. It draws
the reply's text before and after as `Markdown`, and the bullet a reply begins with.
- **While the reply streams** and the fence is not closed, it leaves the reply to the engine.
- **The node** comes from `cards` in `$.state`. A missing one is read by a timer the hook starts, whose write redraws
  the card.
- **Live:** a node event for an id on a card reads it again.

**Notifications** are `$.ui.toast`, and `$.ui.notify` while `notify.desktop_when_unfocused` is on, for the events
`notify.events` chooses (docs/08 §7.1).

---

## 7. Tests

- **The shared package** keeps its tests. The new TOML reader is tested against `Bun.TOML` on everything the
  settings writer emits.
- **The mod's own tests** (`claude plugin test harnesses/claude-code/plugin`):
  - every pane, the band and the card are mounted on the `terminal` and `desktop` surfaces and acted on by key;
  - `$` is answered by the test's hooks;
  - the API's answers come from fixtures.
- **Bun tests** (`harnesses/claude-code/test`):
  - the copy matches `shared/src`;
  - the skill matches the opencode plugin's;
  - `claude plugin validate` passes on the plugin.
- **End to end**, under `bun run e2e` with `VYBELOG_E2E=1`:
  - **The setup:** `claude -p` and an interactive `claude` in a private tmux, with the scripted Messages-API mock, a
    private Dolt database and `vybelog-mcp`, a private `CLAUDE_CONFIG_DIR` and private lock and running directories,
    the mod loaded with `--plugin-dir`.
  - **Isolation:** each file runs on its own ports (8451–8460).
- **No paid model** is called.

---

## 8. Risks

- **The API is early access** and changes between releases. The mod is checked against 2.1.311. Its tests, and
  `claude plugin validate`, are rerun after each Claude Code update, and the declarations the engine lays beside the
  plugin are the reference.
- **Two copies of the shared code.** A test keeps them equal.
- **A reply drawn by the mod.** If a future release changes `AssistantMessage`'s props, the card hook fails alone. The
  engine then draws the reply itself, and the transcript says so.
- **Mods switched off.** Claude Code asks the person before it loads mods a session writes. An installed plugin loads
  without that question, but an organization's policy can still refuse it. The hooks keep working either way.

---
