# vybelog in opencode: the harness integration and an interface

The design of vybelog in opencode. It makes vybelog native to opencode v2.5.1, as one opencode plugin with two
parts:

- a **server part**, which runs in opencode's background server. It is the harness integration: what the Claude Code
  hooks do today, plus waking an agent when its question is answered.
- a **TUI part** (OpenTUI and Solid), which is the interface: status that is always visible, a graph explorer, views
  for each angle of the work, and a settings screen that includes compute resource management.

Operating it (install, rollback, settings, troubleshooting) is docs/03 §3.19.

vybelog itself gains:
- a JSON API and an event stream beside `/mcp`;
- graph traversals;
- a lock directory that survives reboots;
- waiting requests that follow edits to the lock table;
- reads, checks and recorded writes of the compute resources table.

**Where the figures come from.** Figures below were measured unless they say *estimate*: with
`opencode --standalone` in private XDG directories, a scripted OpenAI-compatible mock model, and a logging proxy in
front of a private `vybelog-mcp`, over a copy of a working graph of 20,242 nodes and 29,045 graph edges.

---

## 1. Where each thing lives

The test is docs/06 §1's, unchanged: *if the machine reboots and the supervisor is lost, have you lost knowledge?*
Yes means the graph. A lock, a process or a setting is not knowledge. Pushed, alive, free memory and the
resource table in force are truth, read where they live.

| Requirement | Lives in | Stored | Derived at read time from |
|---|---|---|---|
| A1 JSON API | `vybelog-mcp`, beside `/mcp` | nothing | the same reads the tools make |
| A2 event stream | `vybelog-mcp` | nothing | the watch cursor (a Dolt commit), and tier-0 polled |
| A3 writes from the interface | graph, through the tools' code paths | the nodes and edges a tool would write | — |
| A4 identity of opencode callers | the plugin fills arguments; the server falls back to `_meta` | nothing new | the session id and the subagent's description |
| A5 release at session end | tier-0, through `vybelog hook subagent-stop` | nothing new | the owner files naming `<role>@<session>` |
| A6 traversals | `vybelog-graph` reads | nothing | edges, in one recursive query each |
| A8 compute resources | tier-0 file, history in the graph | `resources.toml`; one decision per edit | the kernel, `/proc`, the owner files |
| B harness integration | the plugin's server part | nothing of its own | the CLI, the API and the event stream |
| C interface | the plugin's TUI part | interface-only state in opencode's storage | the API |
| Settings | `~/.config/vybelog/harness.toml` | the file | — |

**No new node type, no new edge type, no new column.** Everything the interface writes is a write a tool could
already make. An edit to the resource table is recorded as an ordinary decision (§5.3).

---

## 3. The harness integration: the plugin's server part

It follows the four rules of `hooks/`:
- it never blocks: every call to vybelog has a timeout, and a failure is silence;
- it is fast;
- it is small;
- it decides nothing.

When vybelog is down, sessions start and run as if the plugin were absent. It keeps its state per project location
(`ctx.location.project.id`), because a location unloads after 60 idle minutes, and it rebuilds that state when the
location loads again.

**Validated before it is set.** Because a transform that fails validation disables the whole plugin, every
value the plugin hands opencode is built from constants and checked against `@opencode/plugin`'s schema in its tests.

### 3.1 MCP registration

`ctx.mcp.transform` sets `vybelog` to `{ type: "remote", url: "<server>/mcp/<project>", oauth: false, codemode: false,
timeout: { execution: <ms> } }`.
- **The project** is derived from the location's directory as `vybelog project-name` derives it. With none, the plugin
  registers the unscoped `/mcp` and the status item says so, as Claude Code's session would see.
- **Code Mode** is off.
- **The timeout** is `agent.mcp_timeout_s`, 120 s by default, above the 50 s of one `await_answer`.

### 3.2 Identity

This mirrors `vybelog hook identity`. In `ctx.tool.hook("execute.before")`, for vybelog's tools only:

| Tool | Argument set when the model left it out |
|---|---|
| `vybelog_remember`, `vybelog_hold` | `agent` |
| `vybelog_link` | `agent`, only when it voids |
| `vybelog_recall` | `caller`, only in a child session; a main session's reads stay anonymous, as in Claude Code |

**The name is `<role>@<session id>`:**
- a main session's role is `main`;
- a child session's role is its description, the subagent tool's `description`, which is the child's title, written
  as every role is written, its slug (`hook::slug`: `e2e audit the lock table` is `e2e-audit-the-lock-table`). A
  brief's `spawn:` then binds the subagent to its track by docs/06 §2.3 rule 4, with no prompt text. The whole
  description is kept for what matches by description: the step's outcome and the subagent text.

The plugin learns a child's description from the `subagent` tool's `execute.before` and `execute.after`, and
otherwise from `session.get`.

**The server's fallback.** For a call with no `agent`, the caller resolution reads `_meta["ai.opencode/sessionID"]`
(rmcp's request context carries `meta`) and names the writer `opencode@<session id>` instead of the server's
`--agent-name`. An opencode agent's write is then never attributed to the server itself, even where the plugin did
not see the call. This adds one rule to docs/06 §2.3, after "what the request declares".

### 3.3 Briefing and subagent text

**When.** The briefing is written from the `prompt` hook, on the first prompt the plugin sees for each session, as the
instructions block `vybelog`. It is not written from `session.created`, which a root session does not deliver (§2,
2c). The block survives compaction, and a change reaches the agent at its next step without a message.

**What.**
- **Main session:** what `vybelog context --max-tokens <n> --project-dir <dir>` prints, which is the SessionStart
  briefing. Size from settings, default 400 tokens. Empty when there is nothing unresolved.
- **Child session:** the subagent text, from `vybelog hook subagent-context --harness opencode`. This is a new flag:
  today's text names Claude Code's tool names (`mcp__vybelog__recall`, ToolSearch). When the child's role is an open
  track's spawn, the text adds one line naming the track and saying `recall(query="resume")` is its first call.

**Waiting.** The first write is awaited, with a 5 s timeout, so the block is there before the first model request.
Later refreshes are not awaited (§3.6).

### 3.4 Session end: release and outcome

**A child session ends** on its `session.execution.succeeded`, `.failed` or `.interrupted`, and on `session.deleted`.
The plugin then calls `vybelog hook subagent-stop` with JSON `{"agent_id": "<session id>", "harness": "opencode",
"cwd", "description", "model", "steps", "context_tokens", "wall_min"}`.
- **Release** is today's (`hold::release` with `agent_matches_id`). It ends every hold recorded as
  `<role>@<session id>`, marks the session's recorded processes, and needs neither Dolt nor the server.
- **The outcome:** when there is no `transcript_path` but measures are given, the outcome is written from them. Today
  it is read only from a Claude Code transcript. The plugin takes the measures from opencode's session API: the model,
  the steps, the context usage, and the time from the first prompt to idle.

**A main session's holds** end only at its `session.deleted`, or when opencode's background server exits. The
second is today's `pidfd` binding: the harness process at the other end of the MCP connection is that server. An idle
main session keeps its holds, since nothing revokes a holder.

This is an addendum to docs/06 §5.3.

### 3.5 Commits

On the shell tool's `execute.after` with status `completed`, exit 0, and a command containing `git commit`, the plugin
calls `vybelog hook post-commit` with `{command, cwd, project_dir}`, and waits for it (at most 20 s), as Claude Code
waits for its `PostToolUse` hook: one commit seeds in well under a second, and a seeding left running died with a
short-lived `opencode run` before it landed.
- **A new subcommand.** It is the logic of `hooks/vybelog-post-commit.sh` moved into Rust, which both harnesses call:
  find the repository whose HEAD moved in the last two minutes, among cwd, the project directory and the repositories
  directly inside it, then `seed` strict.
- **The script** becomes a thin wrapper for Claude Code.

### 3.6 Live directives and waking agents

**Directives.** The plugin follows the event stream (§4.6), and the `vybelog watch` CLI until the stream exists. When a
directive lands for a session's track, the plugin refreshes that session's block, so the agent sees it at its next
step.

**Waking (only when idle).** When an answer lands for a question that a session's agent asked, and that session
is idle, the plugin sends `ctx.session.synthetic({sessionID, text: "<qst-id> was answered by <id>: <first 300
characters>", resume: true})`.
- The asker is known from the question's `produced-by` run; idle is known from `experimental.idle`.
- A busy session is never interrupted. It sees the answer in its block at its next step.
- A setting turns waking off.

### 3.7 Shell identity

`ctx.shell.hook("create.before")` carries no session id. So the shell tool's `execute.before` records
`command → session` for a few seconds. `create.before` then looks the command up and sets `VYBELOG_AGENT_NAME`
(which `vybelog lock run` reads), `VYBELOG_AGENT` (which `vybelog running` reads) and `VYBELOG_SESSION`. With no
match it sets nothing, and the CLI's defaults apply as today. It sets no `VYBELOG_TRACK`: the plugin does not know
a session's track, which the server resolves per call, and a lock's track is reporting only.

### 3.8 Skill and commands

**The skill.** `ctx.skill.transform` adds a `vybelog` skill with the protocols the rules files carry for agy (docs/03
§3.17): resume first, the handoff, the question protocol, owed work, locks. It is loaded when needed instead of being
paid for in every prompt.

**Commands.** `ctx.command.transform` adds commands for the agent, prefixed so that none can shadow an opencode
command of the same name:

| Command | What it does |
|---|---|
| `/vybelog-resume <track>` | Puts the track's resume in the session's block. The agent's first `resume` call then binds it, by today's rule 3. |
| `/vybelog-handoff` | Asks the agent, by a synthetic message, to write its handoff now. |
| `/vybelog-owed <text>` | Records an owed item, as the session's writer, and says its id. |
| `/vybelog-ask <question>` | Asks the agent, by a synthetic message, to record the question and carry on. |

### 3.9 What it does not do

- **Gate a permission:** it decides nothing.
- **Take over compaction:** the block survives it.
- **Spawn an agent.**
- **Route a model:** `experimental.model.resolve` could apply `route`. It is left out.

---

## 4. The JSON API and the event stream

### 4.1 Placement and protection

The API is served by `vybelog-mcp` on its existing address, under `/api/v1`, from the same `GraphStore`. Its reads and
writes call the code the tools call, so scoping, refusals and attribution are the same. Read `SECURITY.md`: the server
is loopback-only and has no authentication.

A web page in the person's browser can still send requests to `127.0.0.1`. So:

1. **Bind.** The API binds where `/mcp` binds, and a non-loopback bind is refused as today.
2. **Host.** A request whose `Host` is not `127.0.0.1:<port>`, `localhost:<port>` or `[::1]:<port>` is refused. This
   stops DNS rebinding.
3. **Origin.** A request carrying an `Origin` that is not a loopback `http://` origin is refused.
4. **Writes** need `Content-Type: application/json` and an `X-Vybelog-Client` header. Both force a CORS preflight, and
   the server answers no preflight and sends no `Access-Control-*` header, so a page cannot write even without
   rebinding.
5. **`/mcp` too.** Rules 2 and 3 apply to `/mcp` as well, which has the same exposure.

### 4.2 Reads

**Rows, not prose.** Every read returns the rows the tool reads already build (`ClaimRow`, `Belief`, `NodeBrief`,
`NeighbourRow`, `HistoryStep` and so on, which already derive `Serialize`). Tracks, resume, pushes, owed items, hold
rows and running entries gain `Serialize` where they lack it. Nothing is cut to a character budget.

| Endpoint | Read behind it | Bound |
|---|---|---|
| `GET /api/v1/status?project&agent` | counts: open questions, unresolved contradictions, directives in force for the agent's track, open owed items, the agent's holds; health | fixed size |
| `GET /api/v1/search?project&q&all_projects` | `believe` on the words, plus an id or id prefix, plus an `OW-<n>` | 50 rows a page |
| `GET /api/v1/nodes/{id}` | `node_brief` plus the neighbourhood, grouped by edge type and direction, with an exact count per group | 20 rows per group |
| `GET /api/v1/nodes/{id}/history` | `history_of` | 16 deep, 200 rows (as today) |
| `GET /api/v1/nodes/{id}/evidence` | `evidence_for` | 100 rows |
| `GET /api/v1/inbox?project&track` | open questions, unresolved contradictions, directives in force, ready pushes | 50 of each, paged |
| `GET /api/v1/claims?filter=weak\|divergence\|config:<id>\|agent:<a>` | `weak`, `divergence`, `under_config`, `by_agent` | 100 a page |
| `GET /api/v1/tracks`, `/tracks/{name}`, `/tracks/{name}/resume`, `/tracks/{name}/route` | `tracks`, `resume`, `route` | as the tool reads, in rows |
| `GET /api/v1/pushes` | `pushes` | as the tool read |
| `GET /api/v1/owed?state&track&area&q`, `/owed/{OW-n}` | the owed reads | 100 a page |
| `GET /api/v1/branches` | the branch list | all |
| `GET /api/v1/machine` | `hold(action="list")`'s rows, the CPU summary, `vybelog running`'s entries | 200 rows |
| `GET /api/v1/resources` | §5.3 | fixed size |
| `GET /api/v1/traverse`, `/path`, `/impact` | §4.4 | depth and node caps |

**Paging** is by key, not offset:
- each list returns `{items, next, more_available}`;
- `next` is an opaque cursor over the read's own order (for example `(run.started DESC, id)`);
- a list never reports a total it did not count, as `Bounded` never does.

### 4.3 Writes

Each write runs the code path of the tool that would make it, with the same refusals, and is attributed to the
person's name from settings.

| Endpoint | The tool write it makes |
|---|---|
| `POST /api/v1/answers` | `remember(kind="decision" or "claim", links: answers)` |
| `POST /api/v1/directives` | `remember(kind="directive")` |
| `POST /api/v1/owed/{id}/take\|discharge\|close` | the owed register's writes (docs/07) |
| `POST /api/v1/links` | `link`, including `void` with a reason |
| `POST /api/v1/nodes` | `remember` with a `supersedes` or `retracts` link and its reason |
| `POST /api/v1/locks/release`, `/locks/break` | `vybelog lock release`, and `break --force` with the same identity checks |
| `POST /api/v1/branches/{name}/merge` | the `branch` tool's merge |
| `POST /api/v1/resources/check`, `PUT /api/v1/resources` | §5.3 |

### 4.4 Traversals (A6)

Each traversal is one recursive query:
- the edge types are named in an `IN` list, so Dolt uses the `(etype, src_id)` index;
- voided edges are excluded;
- bookkeeping edges (`produced-by`, `ran-as`) are never walked, and neither is `under-config`: it joins every claim
  of a configuration, so walking it would make each configuration a hub that reaches everything measured under it.

| Traversal | Bounds |
|---|---|
| Several hops out | depth at most 3; edge types and direction chosen |
| Shortest path | max depth 6, by simple-path enumeration with a cycle check |
| Impact | `supports` and `answers` forward, `derived-from` backward; depth at most 4 |

**Bounds and guards.**
- The node cap (200) is applied outside the recursion, and each answer says what it left out.
- A query that runs past 2 s is cut by a timeout in the server and answers "cut".
- **Dolt's own limit cannot replace it.** Dolt accepts `max_execution_time` and does not honour it: a query
  ran 16.7 s under a 300 ms limit, with the optimizer hint too. Dolt does cap recursion, at 1,000 iterations.
- **The estimate** was under 20 ms for each bare query. Through the API, with labels and the edges among what was
  reached, the measured times are 26–125 ms on a copy of a working graph.

### 4.5 Generated types

The rows' JSON Schemas are generated with `schemars`, already a dependency, into
`harnesses/shared/src/api.schema.json`, and `bun run gen:api` writes `api.ts` from it. A test fails when a Rust row
changes and the TypeScript types were not regenerated.

### 4.6 The event stream

**The endpoint.** `GET /api/v1/events?project&track` is a stream of server-sent events.
- Each graph event's `id:` is the watch cursor, a Dolt commit or a pinned window, docs/03 §3.10. A client that
  reconnects with `Last-Event-ID` loses nothing and receives nothing twice.
- **One poller per project.** The server polls `watch` once per project for all subscribers (`vybelog watch`'s 5 s
  default), so ten open TUIs cost one diff, not ten.

**The events:**

| Event | Carries |
|---|---|
| `node` | kind, id, the first 200 characters, agent, track, and the node's lifecycle edges: `answers`, `supersedes`, `retracts`, `contradicts` |
| `directive` | track, id, text |
| `answer` | question id, answering node id |
| `lock` | name, holder, state; from tier-0, the hold rows diffed every 2 s |

The plugin's server part uses it for live directives and waking (§3.6); the TUI uses it for the feed, the counts and
notifications.

---

## 5. Locks and compute resources

### 5.1 The lock directory

- **The default:** `$XDG_STATE_HOME/vybelog/locks`, else `~/.local/state/vybelog/locks`, created `0700`, owned by the
  user and checked to be. `VYBELOG_LOCK_DIR` overrides it, and the tests use that.
- **Why there:** `resources.toml` lives there, so an edited table survives a reboot.
- **The running directory** (`/tmp/vybelog-running-<uid>`) stays in `/tmp`: its entries mean nothing after a reboot.

**After a reboot**, owner records stay on disk. Their holders are gone, so they read `DEAD` (another boot id) and the
next request sweeps them, as a holder killed with SIGKILL is swept today.

**Sandboxes.** A Claude Code Bash sandbox may see a home path read-only, where it saw its own `/tmp`, so agents run
lock commands unsandboxed (docs/03 §3.13).

### 5.2 Waiting requests follow edits to the table

1. **A waiting holder rereads the table** before each retry when the file's mtime or inode changed. A request the new
   table can never grant (a weight above its capacity) fails at once, naming the change. A raise then reaches requests
   already queued.
2. **Summaries show the raw held figure.** After a cut they mark the overrun, for example
   `memory: 44 of 40 GB held (4 over, after the capacity was cut)`, where today's `held.min(capacity)` hides it. This
   applies to `lock list`, `hold(action="list")` and the API.


### 5.3 Reading, checking and writing the table (A8)

**`GET /api/v1/resources`** reads tier-0 directly, so it works with Dolt down. It returns:
- where the table comes from: the file's path and its content hash, or the built-in table;
- each resource's kind, capacity, unit, and what is held (raw), free and queued;
- for `cpu`:
  - the pool and the reserve, by core (from the topology);
  - claims against the CPUs measured busy;
  - the heat gate against the package temperature;
- the lock and running directories.

**`POST /api/v1/resources/check`** takes a proposed TOML text. It parses it with `Resources::parse`, the lock crate's
own parser, and returns:
- the resolved table, or the parser's message;
- the effect on current holders and the queue: what is now over capacity, which queued requests could now be
  granted, and which can never be.

**`PUT /api/v1/resources`** carries the text, the content hash it was read from (`If-Match`), and a reason.
1. **It refuses** when the file changed after it was read, and when the check fails.
2. **It records the edit first.** Each edit is a decision in the graph, with the old and new tables, the
   reason and the effect at that moment. The write is refused, not half-done, when the graph is down.
3. **It writes** the whole file to a temporary file in the lock directory and renames it into place. A reader never
   sees half a file, which would fail every request.

A hand edit or `vybelog lock check` still works with the graph down: only the interface's editor needs it.

**`vybelog lock check [FILE]`** is a new subcommand. It prints the resolved table, with the pool and reserve by core,
and exits non-zero on an error.

---

## 6. The plugin

### 6.1 Layout

```
harnesses/                    a Bun workspace: what every harness shares, and one package per harness
  package.json                `bun run test`, `check`, `e2e` and `gen:api` across the packages
  shared/                     @vybelog/harness: no Bun or Node but settings-file.ts, so any harness can load it
    src/                      api.schema.json and api.ts (generated), api-client.ts, settings.ts (the schema),
                              settings-file.ts (the file, on Bun), names.ts, model/ (explorer, finder, settings, text)
    scripts/gen-api.ts        writes src/api.ts from the schema
    test/                     bun test
  opencode/                   vybelog-opencode, the plugin
    package.json              exports "." → src/server/index.ts, "./tui" → src/tui/index.tsx
    src/cli.ts                runs the vybelog CLI
    src/server/               mcp.ts, identity.ts, brief.ts, session-end.ts, sessions.ts, shell.ts, live.ts, skill.ts, commands.ts
    src/tui/                  index.tsx, status.tsx, sidebar.tsx, explorer/, finder/, settings/, keys.tsx, live.tsx
    test/                     bun test: units against a fake ctx, components with OpenTUI's testRender, and the e2e harness
```

A Claude Code mod, and any later harness, is a sibling package that depends on `@vybelog/harness`. The installs are
Bun's isolated ones: a package sees only what it declares.

**Dependencies.**
- `@opencode/plugin` is pinned to the installed opencode (2.5.1 now).
- `@opentui/core`, `@opentui/solid` and `solid-js` are peers, pinned to what opencode bundles: 0.9.13, 0.9.13 and
  1.9.17 for opencode 2.5.1, as `@opencode/plugin` 2.5.1's own development dependencies name them.
- **Every module that imports them at run time is a `.tsx` file.** opencode maps those imports to its own copies
  only in the files it compiles as JSX; a `.ts` file gets the plugin's own copies, and a second Solid draws nothing.
  A test holds this.
- The plugin uses no host renderables: of opencode's packages it imports only types. A test holds this too.

**Installation is global.** `scripts/install.sh --opencode` links `harnesses/opencode/` into
`~/.config/opencode/plugins/vybelog`, where opencode finds it in every project with no entry in its configuration.
Each project location still registers its own `/mcp/<project>` (§3.1). `--remove-opencode` takes the link out.
docs/03 §3.19 has the procedure.

### 6.2 Settings

One file, `~/.config/vybelog/harness.toml`, beside the `route/` tables, read by every harness. A key only one
harness reads goes in a section named for that harness (`[opencode]`).
- **Readers and writers.** The settings screen writes it, and both parts read it.
  - **The server part** reads it when a project location loads: when opencode's background server starts, or loads
    the location again after 60 idle minutes.
  - **The TUI part** reads it at start, and again after the settings screen saves.
- **Interface-only state** (the last view, the panel width, the explorer's back stack) goes in
  `context.storage.store`.
- **One schema** in `harnesses/shared/src/settings.ts` drives the screen, the validation and the defaults. A file
  that fails validation is reported at the top of the settings screen, and the defaults apply for what it got wrong.

```toml
[connection]
server = "http://127.0.0.1:8377"

[scope]
project = ""              # empty: from the directory, as `vybelog project-name` derives it
track = ""
branch = "main"
all_projects = false

[identity]
name = "ada"              # who the interface's writes are attributed to; default $USER
confirm_writes = true

[agent]
briefing = true
briefing_tokens = 400
subagent_text = true
live_directives = true
wake_on_answer = "idle"   # "off" | "idle"
commit_seeding = true
shell_identity = true
mcp_timeout_s = 120

[notify]
events = ["question", "directive", "contradiction", "my-answer", "hold-overdue", "hold-idle", "queue-wait", "heat-gate", "orphaned"]
queue_wait_min = 10
desktop_when_unfocused = true

[interface]
default_view = "inbox"
views = ["inbox", "tracks", "owed", "machine"]
density = "comfortable"
rows = 100
lens = "coordinator"
explorer_depth = 2

[ambient]
status_items = ["health", "questions", "directives", "contradictions", "owed", "holds"]
sidebar = true

[advanced]
voided_edges = false
raw_configs = false
branch_merge = false
lock_break = false
```

**Keys** are not in this file. They are opencode's key layers, configured where opencode configures keys (§7.4).

---

## 7. The interface

### 7.1 Always visible

- **The status item**, in `prompt.footer.status` and `home.footer.status`: `● ?2 ⚑1 ✕1 OW14 heavy`. It shows health,
  open questions, directives in force, contradictions, open owed items, and `heavy` or a `cpu` grant held by this
  session. Selecting it opens the Inbox.
- **The sidebar**, in `sidebar.content`:
  - this session's agent name and track, with how the track was decided;
  - the track's next step and the age of its last handoff;
  - the nodes this session has written (`by_agent` on `<role>@<session id>`), as they land.
- **Notifications:** a toast, plus `context.attention.notify` when the terminal is not focused, for the events chosen
  in settings.

### 7.2 The graph explorer

The explorer is the route `vybelog.explore` with `data: {focus}`, and also a `session.panel`. Every id in every view,
the status item, and a `vybelog:<id>` in chat open it.

**Modes:**

| Mode | What it shows |
|---|---|
| **Focus** | Three columns: edges in, the node, edges out. Edges are grouped by type, with the exact count of each group and "+N not shown" past 20. ←/→ follow; ↑/↓ select; Back and Forward; a breadcrumb of the path. |
| **Lineage** | `history_of` drawn like `git log --graph`, each step with its reason, voided steps marked. |
| **Map** (opt-in) | The neighbourhood two hops out, laid out in layers with time left to right. At most 25 nodes, drawn into an OpenTUI buffer, and it says when it cut. Never the whole graph. |

**Tools:**
- **The node finder,** in the palette: by id or prefix, by `OW-` number, by text. All projects behind a toggle.
- **The edge inspector:** the reason, who asserted it, the voidings.
- **Lenses** choose which edge groups show, and which are folded:
  - Coordinator: `takes`, `waits-on`, `answers`, directives;
  - Researcher: `measured-by`, `under-config`, evidence;
  - bookkeeping folded, as `NeighbourRow::rank` already orders it.
- **Path:** mark a node with `m`, then `p` on another, for "how are these connected?".
- **Impact:** what rests on a node, offered before a supersede or retract.
- **Track story:** a track's brief, decisions, claims and handoffs in order, stepped through with `n` and `p`.

**Styling.** Colour by kind, from the theme's semantic tokens. Superseded nodes are dimmed, retracted ones struck
through, voided edges dashed, and contradictions marked in the theme's error colour.

### 7.3 Views

Each view is a list and a detail pane; the detail moves below the list, or into a dialog, on a narrow terminal. Rows
are one line: kind, id, age, author, and the text cut to fit. Actions are palette commands; the footer shows only the
three or four keys that apply to the selected row.

| View | Question | Lists |
|---|---|---|
| Inbox (default) | What needs a person? | Open questions (answered in place), unresolved contradictions, directives in force, ready pushes, and the live feed beneath |
| Tracks | Where is each line of work? | Open tracks, with the age of the last handoff, open questions and holds. Detail: the brief's marked sections, the handoff timeline, directives, `route` and its outcomes |
| Owed | What was left behind? | Owed items by derived state, area and track. Detail: origin, trigger, waits-on, history |
| Machine | What is holding the machine? | Locks, `cpu` grants with their CPUs, the queue, recorded processes; OVERDUE, IDLE, DEAD and ORPHANED marked. Stop commands are shown and never run |

**Scope** (project, track, branch, all projects) is set once in the header and applies to every view. **Search** is the
node finder, with the filters for weak claims, divergence, a config and an agent.

### 7.4 Keys

**Commands outside the interface.** Palette and slash commands are always available, with no default key bindings, so
nothing of opencode's is shadowed.

| Command | Opens |
|---|---|
| `/vybelog` | the default view |
| `/vybelog <id>` | the explorer at that id |
| `/vybelog-find` | the node finder |
| `/vybelog-settings` | settings |

**Keys inside the interface.** They live in a key layer active only while a `vybelog.*` route or the panel is current:

| Keys | Action |
|---|---|
| `1`–`4` | switch views |
| `,` | settings |
| `/` | find |
| `esc`, `backspace` | back |
| `←↑↓→`, `hjkl` | move |
| `enter` | open |
| `e` | the edge inspector |
| `i` | impact |
| `m`, `p` | mark, then path |
| `t` | track story |
| `L` | cycle the lens |
| `M` | Map |
| `y` | copy the node's `vybelog:<id>` |
| `a` | the selected row's main action: answer, directive, take, release |
| `x` | every action of the selected row, or of the node the explorer shows, in a menu |
| `tab` | the explorer: Focus and Lineage; the views: the next view |
| `]` | forward, in the explorer |
| `space`, `s` | settings: change a key; save |
| `e` | the compute resources section: edit the lock table, where `ctrl+s` checks the edit |

`ctrl+n` and `ctrl+p` stay free for dialogs. Every key can be rebound through opencode's keybind configuration by its
command id. A key means one thing on each screen: `e` is the edge inspector in the explorer, and editing the table in
settings.

### 7.5 Chat and graph

- **Chat to graph.** `context.markdown.registerCodeBlockRenderer("vybelog", …)` renders a fenced `vybelog` block
  holding an id as a live node card, with its kind, state and first line. The renderer returns an OpenTUI
  renderable, built at once.
- **Graph to chat.** There is no API that writes into the prompt box. Instead, `y` copies `vybelog:<id>`, and
  the server part's `prompt` hook expands each `vybelog:<id>` in a sent prompt into a short context part. At most five
  ids, 600 characters each.

### 7.6 Settings screen

The settings screen is generated from the schema (§6.2). The compute resources section shows §5.3's read live, and
edits through check, then diff and effect, then confirm with a reason, then write. It refuses a stale file, and it says
when the graph is down that saving needs it.
- **Reference only:** the exclusive naming convention (`live-suite:<repo>`, `merge:<repo>`, `sim`, `gpu0`,
  `device:<x>`, `build`).
- **Not offered:** pausing or revoking a holder; the 45 s wait of one call; the six-hour pruning.

### 7.7 Bounds of the interface's reads

| Read | Bound |
|---|---|
| A list view's page | 100 rows, then `next` |
| The explorer, a group | 20 rows, with the exact count |
| The explorer, depth | 2 by default, at most 3 |
| Lineage | 16 deep |
| A path | max depth 6 |
| Impact | depth 4 |
| Map | 25 nodes |
| The live feed | the last 200 events held in memory |
| The status item | one `status` read per event burst, and at least every 30 s |

---

## 8. `tools/list`

**Before and after:** 16,954 bytes, against a ceiling of 17,040 (`tests/tool_budget.rs`: 11,800 plus each part's
share).
- This work adds no tool, no tool parameter and no tool description: everything new is the JSON API, the session
  metadata the server reads, and the CLI.
- `--harness opencode` on `vybelog hook subagent-context` changes hook text, not the manifest.
- The budget test holds it.

---

## 9. Tests

- **Rust, in the style of the existing tests** (docs/05), against the tests' own Dolt:
  - every API read against its tool read;
  - paging that loses no row and repeats none;
  - the Host and Origin refusals;
  - the event stream's resume from `Last-Event-ID`;
  - `_meta` fallback attribution;
  - the post-commit subcommand against the script's cases;
  - `subagent-stop` with the opencode JSON;
  - the lock directory's default;
  - a waiting request rereading an edited table, and a summary showing an overrun;
  - `resources` check, write and refusal;
  - the traversals' bounds.
- **The plugin, with `bun test`:**
  - the server part's handlers against a fake `ctx`, plus a test that every transform value validates against
    `@opencode/plugin`'s schema;
  - components with OpenTUI's `testRender`.
- **End to end, with no paid model:**
  - `opencode --standalone` with private XDG directories and the scripted mock model, against a private Dolt and
    vybelog-mcp;
  - sessions that call vybelog, spawn a subagent, commit through the shell, and are woken by an answer;
  - one TUI smoke run in a private tmux, which opens the explorer, the panel and settings.

---

## 10. The design commitments, kept and bent

| Commitment | Kept? | How |
|---|---|---|
| Append-only | kept | The interface's writes are tool writes. A resource edit is a new decision; the file is tier-0 configuration, not graph state. |
| Status derived, not stored | kept | Counts, states, "answered", "in force", overrun: all read at the time. |
| Content-hash ids | kept | No new row shape. |
| Rows carry no timestamp or author | kept | The person's writes are attributed through `Run`, as an agent's are. |
| Every read bounded | kept, by rows | The API is bounded by rows, depth and node caps, not by characters, because its reader is a screen, not a model's context. Each answer says what it left out. |
| Graph owns history, not truth | kept | The table in force is the file; who changed it, when and why is in the graph. Held, free and alive come from the kernel and `/proc`. |
| Tier-0 works with the graph down | kept | Locks, release and the resources read work without Dolt. Only the interface's editor needs the graph, to record the edit. |
| The tool budget as the brake | kept | 0 bytes (§8). |
| "Never pushes, never stops a process" | **bent** | See below. |
| Localhost only, no authentication | kept, tightened | Host and Origin checks; writes need a header a page cannot send (§4.1). |

**The bend, and its least-breaking form.** Waking an idle agent when its question is answered (§3.6) is a push into a
harness. The least-breaking form is the one chosen:
- **Where it lives.** vybelog's server still pushes nothing: the opencode plugin, on the harness's side, reacts to an
  answer it read.
- **Narrow.** It wakes only the session whose agent asked, only when that session is idle, and only while the setting
  allows.
- **Nothing to consume or acknowledge.** The message names the answer node, so there is nothing to acknowledge and
  nothing queued in vybelog: a missed wake costs nothing, since the answer is in the agent's block at its next step.

Directives in the instructions block are not a bend: they are docs/06 §9's "shown where
it applies", in a new place.

---

## 12. Risks, and what is still unverified

- **Experimental opencode APIs.** The instructions block (`experimental.session.instructions`) and
  `experimental.idle` are marked experimental. Their uses sit behind two small modules, so a change touches one file
  each. The plugin pins `@opencode/plugin` and is rerun under the e2e harness after each `opencode upgrade`.
- **A transform failure disables the whole plugin.** This is guarded by validating every value in tests (§3).
- **What depends on opencode's internals**, each checked against opencode 2.5.1: the bundled OpenTUI and Solid
  versions (§6.1); the code-block renderer's signature; the `prompt` hook rewriting a prompt for `vybelog:<id>`,
  whose rewritten text the model reads; and a directory in `~/.config/opencode/plugins` loading with no entry in
  the configuration. Another opencode version may change any of them; the e2e tests say.
- **The prompt hook's latency.** The first briefing is awaited, up to 5 s, which is the hook's own bound. On a copy
  of a working graph `context` took 0.8 s.
- **Remote opencode TUIs** (`opencode pair`, `opencode machine`) cannot reach a loopback vybelog. The plugin's `rpc`
  part could relay; that is not built.

---
