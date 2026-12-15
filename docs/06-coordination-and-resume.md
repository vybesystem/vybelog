# Coordination and resume: a design for many short-context agents

The design of vybelog's coordination: tracks and handoffs, `resume`, locks over MCP, what agents left running,
ready-to-push entries, routing each step, and identity and directives for harnesses without hooks. It builds on the
question channel (`watch`, `await_answer`, `vybelog watch`) and on projects.

The way of working it serves: every agent does one step, writes a handoff and ends, and a fresh agent continues
from the brief and the handoff. Three things have to be cheap for that to work: **starting** (one bounded read
instead of a long brief and a search for the newest note), **sharing the machine** (locks and a record of what
runs, instead of prose about who is using what), and **handing back** (a handoff and a push entry the coordinator
reads in one call, instead of a message per merge).

Section 1 settles where each thing lives. Section 2 is the shared foundation the rest stands on. Sections 3 to 9
take each part in turn: where it lives and why, its schema and tool surface, its output bounds, its tests and its
migration. Section 10 states which design commitments bend, and section 13 gathers migration and install.

---

## 1. Where each thing lives

The test is unchanged: *if the machine reboots and the supervisor is lost, have you lost knowledge?* Yes
means the graph. A lock or a process does not survive a reboot and is not knowledge, so it is tier-0. A brief, a
handoff, a decision addressed to a track and the fact that a commit passed its checks are what the next agent
needs and could not cheaply rederive, so they are the graph. Whether a commit is pushed, whether a process is
alive and how much memory is free are **truth**, owned by git, `/proc` and the kernel, and are read at the moment
they are asked about, never stored.

| Item | Lives in | Stored | Derived at read time from |
|---|---|---|---|
| 2 tracks, briefs, handoffs | graph | existing nodes and edges; two columns on `Run` | edges (current brief and handoff, open or closed) |
| 1 `resume` | a read assembling all three | nothing | graph + tier-0 + git |
| 3 locks | tier-0 (`vybelog-lock`) | the kernel's `flock`s, owner files | `/proc` (holder alive), `/proc/meminfo` |
| 4 what is running | tier-0 (new crate `vybelog-running`) | one small JSON file per entry | `/proc` (alive), owner ended, the track's state |
| 5 ready to push | graph (a claim per entry) | the claim, its checks, its order | git (is the commit on its upstream?) |
| 8 routing | rule table in files; profiles, outcomes and routing claims in the graph | Experiments, Measurements, Claims | the rule table + recorded outcomes |
| 9 identity without hooks | request metadata, then the `Run` as now | nothing new | the URL or headers of the request |
| 9 directed instructions | graph (a decision addressed to a track) | the decision | edges and the track's next handoff |

**No new node type and no new edge type.** The model stays at nine nodes and thirteen edges. Everything the graph
gains is two nullable columns on `Run`, the row that already carries *when* (`started`) and *where* (`project`):
`Run.track`, the track a write belongs to, and `Run.mark`, the part the write plays in it (a brief, a handoff, a
closing, a directive, a push entry, an outcome). A Run is written once per write and never updated, so both are
provenance, fixed at write time, like `project`. What a node *is* in a track is then derived from its provenance,
and its status from edges, as every status already is.

**What the graph still cannot hold.** `01-schema-and-tools.md` §6 says the graph "cannot hold a task, a board, or a
message". This design keeps the substance and makes the wording exact (§10 records it as a commitment that bends):
the graph holds no assignment, no priority, no dependency between work items, no
"todo / in progress / done" other than a track's derived open or closed, no inbox, no read receipt and no queue
that anything consumes. A track is a named thread of decisions and claims, not a task; a directive is a decision,
shown where it applies, not a message waiting in a mailbox.

---

## 2. The shared foundation

What every later section stands on: two columns on `Run`, track names and how a role matches a track, who is
calling, marked sections, and the tool surface.

### 2.1 `Run` gains `track` and `mark`

```sql
-- in `tables()`, and as two additive upgrades for an existing graph (schema.rs `upgrades()`)
ALTER TABLE `run` ADD COLUMN track VARCHAR(96) NULL, ADD KEY ix_run_track (track);
ALTER TABLE `run` ADD COLUMN mark  VARCHAR(12) NULL,
  ADD CONSTRAINT ck_run_mark CHECK (mark IS NULL OR mark IN
      ('brief', 'handoff', 'close', 'directive', 'push', 'outcome'));

CREATE OR REPLACE VIEW `node_track` AS
  SELECT pb.src_id AS id, r.track, r.mark, r.project, r.started AS written
    FROM `edge` pb JOIN `run` r ON r.id = pb.dst_id
   WHERE pb.etype = 'produced-by' AND r.track IS NOT NULL;
```

`ck_run_mark` is generated from a `RunMark` enum in `vybelog-core`, as every other `CHECK` is generated from the
vocabulary, and all six values are declared at once, so that no later part has to replace the constraint. The
Run's content hash includes `track` and `mark` only when they are set, so every existing Run keeps its id.
Nothing else in the schema changes; all state is computed by queries in the lane-owned modules, not by new views,
so that `schema.rs` has one author.

### 2.2 Track names, and matching a role to a track

A track name is lowercase letters, digits and `-`, in segments separated by `/`, at most 96 characters, and not
`main`. A segment before a `/` names the parent: `schema/sc5c1` is a step of `schema`.

Matching must not depend on the exact free-text description an agent was spawned with (item 2's second
failure). Both sides are folded to a **compact key**, lowercase letters and digits only, and a role matches a
track when the track's key is a prefix of the role's key **that ends on a word boundary of the role**:

| track | role (from the spawn description) | matches |
|---|---|---|
| `schema-sc5c-1` | `schema-sc5c1-export-keys` | yes: `schemasc5c1` ends where the role's word `sc5c1` ends |
| `schema-sc5c1` | `schema-sc5c1b-remove` | no: the prefix ends inside `sc5c1b` |
| `schema` and `schema-sc5c1`, both open | `schema-sc5c1-export-keys` | `schema-sc5c1`: the longest match wins |
| `w6-3` | `w6-3a-run` | no |

`by_agent` uses the same normaliser (it now finds `schema-sc5c1-export-keys` when asked for `schema-sc5c-1`).
These are pure functions with no database, tested in full, because tracks, pushes and directives all use them.

### 2.3 Who is calling

Every tool call resolves one `Caller`. The agent name keeps today's order: an explicit `agent` argument (which
the identity hook fills for a Claude Code subagent, and the opencode plugin for every opencode session), then what
the request declares (§9.1), then the opencode session the request's `_meta` names (`ai.opencode/sessionID`, as
`opencode@<session id>`; docs/08 §3.2), then the server's `--agent-name`. The `_meta` rule is a fallback for a call
the plugin did not see: an opencode agent's write is never attributed to the server's own name. The track is
resolved in this order, and the result line of every write says which one decided:

1. an explicit `track` argument;
2. a track the request declares (URL or header, §9.1);
3. a track the caller bound itself to by calling `resume` (§4.2);
4. the open track of the caller's project whose brief names the caller's role as its spawn (`spawn:` in the
   `## profile`, docs/03 §3.12), or whose name the role is, exactly;
5. none.

Rule 4 is an exact match, not a prefix match: with a prefix, a short generic track name (`review`, `docs`) would
take in the writes of every unrelated subagent described that way, so a role binds only to the one spawn a brief names or to the track's own name. A spawn that two open tracks name
belongs to neither, and a subagent no brief names binds itself with `resume` (rule 3). The caller is resolved once
per request, and a role's answer ("none" included) is kept for five seconds and dropped when a track is opened,
rebriefed, handed off or closed through the server. §2.2's key matching remains what `by_agent` uses.

The role lookup reads the open tracks only: their names (closed tracks are left out in SQL), then the standing
briefs and handoffs of those, so what it reads grows with the number of open tracks and not with the history of
the project. It reads at most 1,000 open tracks, and at most 1,000 of their briefs and 1,000 of their handoffs. If
any of those bounds is hit the lookup is **cut**: it chooses nothing from a partial list. The role lookup then
binds no track (and keeps no answer), and the `SubagentStop` hook records nothing.

Known limits, stated so they are not found by surprise:

- Only track writes made *through the server* clear the role cache and the bindings. A Dolt branch merge that
  changes a track's notes, or a `link(void)` of a close edge, reaches the graph without passing the server, so the
  role cache can be up to five seconds stale, and a binding made by `resume` to a track closed that way survives
  and is renewed by every use (it ends only after six hours idle, or when the track is closed through the
  server).
- When the harness is unknown, a binding lookup cannot match on the harness process and falls back to the most
  recently used binding of that name.

`Caller` also carries the caller's **harness process** where it can be found: the process at the other end of
the loopback TCP connection, found from `/proc/net/tcp` and the socket inodes in `/proc/<pid>/fd`, as a
`(pid, start_time, boot_id)` identity. For a Claude Code subagent that is its session's `claude` process; for agy
it is the `agy` process. A lock is tied to the agent through it (§5.3).

### 2.4 Marked sections

A brief or a handoff may mark sections with a line `## <name>` at the start of a line; a section runs to the
next such line. Names are matched case-insensitively with spaces folded (`## Not yours` is `not-yours`). A text
with no marks is one unnamed section. Nothing is required: marks only let a read quote part of a long text and
say what it left out.

| On | Section | Read by |
|---|---|---|
| brief | `constraints`, `order`, `not-yours`, `scope`, `exit` | `resume`, in that order |
| brief | `profile` | `route` (§8) |
| handoff | `next`, `running`, `commits`, `done` | `resume`, in that order when the whole does not fit |
| handoff | `next` | the interfaces' next step for the track (the shared `nextStep()`: its first line) |

### 2.5 The tool surface

Every name and description below ships in `tools/list`, which every agent that loads the graph's schemas pays
for. They are measured, and a description (never a behaviour) is shortened where a part's share is exceeded.

**A fifth tool, `hold`.** It is machine state, not memory, so it is not a mode of `remember` or `recall`; the
reason `branch` became a tool rather than a mode of `link` applies here too (§4.1 of the schema doc: one schema
should not describe two unrelated verbs).

| Part | Addition | Wire text (the description that ships) |
|---|---|---|
| D | `remember` kind `brief` | "Opens `track`, or rebriefs it (its previous brief is superseded for you). A decision: needs `rationale`. Mark sections `## constraints`, `## order`, `## not yours`." |
| D | `remember` kind `handoff` | "The state of `track` for the next agent: done, commits, the very next action, what still runs. Supersedes its previous handoff for you. Needs a configuration." |
| D | `remember` kind `close` | "Closes `track`. Needs `rationale`." |
| D | `remember.track` | "The track this belongs to. Inferred when your role is an open track's spawn or name." |
| D | `recall` query `resume` | "Start here on a track: its brief's marked sections, latest handoff, open questions and answers, locks and processes held. Default: your track." |
| D | `recall` query `tracks` | "Open tracks; with `track`, its briefs, handoffs and directives in order." |
| D | `recall.track` | "Track, for `resume`, `tracks`, `route`; narrows `watch` and `believe`." |
| C | tool `hold` | "Machine state beside the graph: locks on shared resources, and the processes agents left running. A lock is released when its holder ends." |
| C | `hold.action` `acquire` | "Take lock `name`; `weight` units of a counted one (`memory` in GB)." |
| C | `hold.action` `release` | "Give back lock `name`." |
| C | `hold.action` `list` | "Locks and recorded processes, dead and orphaned ones marked; `name` or `track` narrows." |
| C | `hold.name` | "`vm`, `android-emulator`, `memory`, `live-suite:<repo>`, `merge:<repo>`, ..." |
| C | `hold.weight` | "Default 1." |
| C | `hold.wait_s` | "Seconds to wait, at most 45; 0 (default) refuses at once. Call again to keep your place." |
| C | `hold.purpose`, `hold.track`, `hold.agent` | "Shown to whoever finds it held." / "Default yours." / "Filled in for you." |
| E | `remember` kind `push` | "Ready to push: `config_values` repo (path), branch, commit, optional `after` (repos to push first); `method`: what ran and passed." |
| E | `recall` query `pushes` | "Ready-to-push entries not yet on their upstream, in a safe order, with their checks." |
| F | `remember` kind `outcome` | "How a finished step of `track` went: `config_values` harness, model, effort; `measures` its numbers." |
| F | `remember.measures` | "`outcome` only: metric to number (steps, context_tokens, wall_min, exit_failures, review_rounds, defects)." |
| F | `recall` query `route` | "Model, effort and harness for `track`'s next step, with the rule and past outcomes behind it." |
| G | `remember` kind `directive` | "An instruction to `track`'s agents (pause, re-read the brief), shown on their calls until their next handoff. Needs `rationale`." |

The `recall` description's "one of eleven reads" becomes "fifteen". Nothing is added for identity without hooks:
it travels in the URL or a header (§9.1).

**The budget.** Before this design, `tools/list` was 11,650 bytes against an 11,800-byte ceiling. Each part's
share was estimated from what earlier additions measured (a variant costs about 50 bytes plus its description, a
field about 70 to 100 plus its description, a tool's envelope about 250 plus its description). The letters name the
parts in `tool_budget.rs`:

| Part | Share, in bytes | |
|---|---|---|
| D tracks and resume | 1,150 | three kinds, two queries, `track` on two tools |
| C `hold` and locks | 1,550 | the fifth tool |
| E pushes | 350 | one kind, one query; processes are listed through `hold` and recorded by CLI |
| F routing | 550 | one kind, one field, one query |
| G directives | 200 | one kind |
| **new ceiling** | **15,600** | 11,800 + 3,800; about 950 tokens more per agent that loads the schemas |

`tool_budget.rs` asserts five tools by name and the ceiling as the sum of these lines, so a later change is a
deliberate edit to one named line. The price is paid per agent that loads the tools, and it buys back what a fresh
agent spent rebuilding its state: reading a brief of 4,000 to 7,000 characters and two or three 1,500-token
`believe` searches for its newest state note, about 4,000 to 6,000 tokens per agent, every agent.

The server's `instructions` (sent to main sessions, not counted in `tools/list`) gain about 450 characters:

> Work comes in tracks. An agent given a track calls recall(query="resume", track=...) first, and ends its step
> with remember(kind="handoff", track=...): what is done, the commits, the very next action, and what it leaves
> running; each handoff replaces the last. Take a shared machine resource with hold(action="acquire"), or
> `vybelog lock run -- <command>` for one command; a lock is released when you end. Cite a node id only after
> the write that returned it.

---

## 3. Tracks and handoffs

### 3.1 Where, and why

The graph. A brief, a handoff and a closing are exactly the knowledge whose loss stops the next agent. Agents
already wrote them as nodes, by convention, and the failures came from finding them by **text**
(`believe("STATE, TRACK X")` returned another track's note) and by **spelling** (`by_agent` missed a role spelt
slightly differently). Both failures go once a node's track is part of its provenance rather than of its prose.

The conventions are absorbed, not replaced:

| Written by convention | Becomes |
|---|---|
| "BRIEF, SCHEMA TRACK, SC-5c-1: ..." (a decision) | `remember(kind="brief", track="schema/sc5c1", ...)`: the same decision, with its prose as written |
| "amendment dec-..." to a brief | a rebrief (it supersedes the previous brief for you), or a directive (§9.2) |
| PLAN, PROGRESS, STATE claims | `kind="handoff"`, all three: the newest is the track's current state, and the word stays in the text |
| HOLD claims (164 name a worktree, 93 a port, 2 a pid) | `hold` and the process registry (§5, §6); a handoff's `## running` refers to them |
| FINDING claims | ordinary claims, attributed to the track by the writer's role |
| "ANSWER TO qst-..." | unchanged: a decision or claim with an `answers` edge |
| the agent named in the brief ("schema-sc5c1-export-keys") | the spawn description, matched to the track by §2.2 |

A step of the work (one fresh agent per part) is a child track (`schema/sc5c1`), and the
long-running stream is its parent (`schema`). `resume` on a child quotes the parent's marked constraints as well.

### 3.2 Schema

Nothing beyond §2.1. A track exists when it has a brief. Within a track:

- **The current brief** is the newest standing decision marked `brief`. A new brief is written with a server-made
  `supersedes` edge to the current one, reason `rebriefed: track <name>`.
- **The current handoff** is the newest standing claim marked `handoff`. A new handoff supersedes every standing
  handoff of the track, reason `next handoff: track <name>`. Two handoffs written at the same moment both stand,
  and the reads say so; nothing is lost.
- **Open or closed:** closed when the newest standing node marked `brief` or `close` is a `close`. A new brief
  reopens it. A mistaken closing is retracted, and a mistaken automatic `supersedes` is voided with
  `link(void=true)`, both as today.
- A handoff to a closed track is refused, naming the closing decision and saying that a brief reopens it.
- A `brief` may name a new track; a `handoff` or a `directive` must name an open one. An `outcome` may name a
  closed track, since it is often recorded after the step ended.

The owner role is the spawn the brief names (§2.3 rule 4): the coordinator puts `spawn: <description>` in the
`## profile` and spawns the agent with that description, or gives it the track's own name as its role. An agent
whose role does not match binds itself by calling `resume` (§4.2). A directive to a closed track is refused, naming
the closing, as a handoff is.

### 3.3 Tool surface and bounds

The writes are `remember` kinds `brief`, `handoff` and `close`, and `track` on `remember` (§2.5). A write that
attaches to a track says so in one line of its result, with what decided it (`track schema/sc5c1, from your
role`) and what it superseded. The reads:

| Read | Returns | Bound |
|---|---|---|
| `recall(query="tracks")` | each open track of the project: name, brief id, current handoff id and its first 100 characters, open questions, locks and processes held, time of its last write | default 1,500 tokens; withheld tracks by name |
| `recall(query="tracks", track=X)` | X's history: briefs, handoffs, directives, closings and questions, one line each, oldest first | default 1,500 tokens; when cut, the newest are kept and the older withheld by id |
| `resume` | §4 | 4,000 tokens |
| `believe`, `watch` with `track` | narrowed to the track's nodes | as now |
| `vybelog tracks [--track X]` | the same, for humans and hooks | as above |

### 3.4 Tests

- **Wrong track's STATE note.** Tracks `schema/sc5c4` and `schema/sc5c5`; `sc5c5`'s newest handoff mentions
  "SC-5c-4". `believe(subject="STATE SC-5c-4")` returns `sc5c5`'s note first (the old failure, asserted as such);
  `resume(track="schema/sc5c4")` and `tracks(track=...)` return only `sc5c4`'s.
- **Role name did not match.** Track `schema-sc5c-1`; an agent `schema-sc5c1-export-keys@a96` writes a handoff
  with no `track`. It is attached; `tracks(track="schema-sc5c-1")` lists it; `by_agent(agent="schema-sc5c-1")`
  finds it, where before the change it returned nothing.
- The second handoff supersedes the first with the stated reason; `believe` shows only the newest; voiding that
  edge makes both stand, and the reads say two handoffs stand.
- Rebrief, close, reopen, and a handoff refused on a closed track.
- Longest match: with `schema` and `schema/sc5c1` open, a write by `schema-sc5c1-x` goes to the child.
- A main session (`main@...`) is never matched to a track by its role.

### 3.5 Migration

The two columns of §2.1, nothing else. Existing briefs and state notes are not tagged: a track starts
with its next brief, and a brief may cite the old one by id.

---

## 4. `resume(track)`

### 4.1 Where, and why

A read assembling the graph (brief, handoff, questions, directives, pushes), tier-0 (locks, processes) and, through
item 5, git. It stores nothing, so it adds no state that could go stale; everything it shows is either a node
that can be cited or a fact read off the machine that moment.

### 4.2 Behaviour

`recall(query="resume", track=X)`, or with no `track` the caller's track (§2.3). With no track at all it lists the
open tracks, as `tracks` does, so an agent that was told nothing can see what it could resume.

**Binding.** The first `resume` by a caller that is not a main session binds that caller (its whole name,
`role@id`, or its declared identity, together with the harness process it calls from where one is found) to the
track; its later writes without `track` attach there, and each says so. A caller that passes another `track`
explicitly rebinds. The binding ends when the track is closed through the server and after six hours without
a call that used it. It is a cache of what the agent said, held in the server's memory, and losing it on a restart
falls back to role matching (§2.3 rule 4). This is what makes "you are track X" enough, whatever the agent was named.

### 4.3 Output and its bounds

At most 4,000 tokens by default (`max_tokens` clamps it to 1,000..8,000). Each part has its own share, so that a
long brief cannot crowd out the handoff; a part that needs less gives its share to the next. Everything left out
is named, with the ids to read it by.

| Part | Share (tokens) | What, in order of priority |
|---|---|---|
| Header | 80 | track, project, open or closed, brief id (and how often rebriefed), parent; the next step's route (§8) |
| Brief | 1,500 | the marked `constraints`, `order`, `not-yours`, `scope`, `exit`; without marks, the first 1,100 tokens |
| Parent's brief | 300 | its `constraints` only |
| Directives | 150 | each standing directive: id and first 200 characters (§9.2) |
| Current handoff | 900 | whole when it fits; else `next`, `running`, `commits`, `done`; plus up to five earlier handoffs by id |
| Questions | 600 | open questions of the track with their answers (and answered ones since the last handoff), up to eight |
| On the machine | 300 | the track's locks and recorded processes, one line each, dead and orphaned marked (§5, §6) |
| Pushes | 150 | the track's pending push entries (§7) |
| Withheld | reserved by `Budget::note_reserve` | sections, handoffs and questions left out, by id |

A sample, shortened:

```
track schema/sc5c1 (storefront) open · brief dec-3f2a9b1c4d5e (rebriefed once) · parent schema
next step: claude-code / opus / high: project pin
BRIEF dec-3f2a9b1c4d5e, sections constraints, not-yours, exit (3,912 of 5,449 chars):
## constraints
...
DIRECTIVE dec-... standing until your next handoff: pause before merging into platform main
HANDOFF clm-... by schema-sc5c1-export-keys@a96, 2026-10-29T14:40 (current; earlier clm-..., clm-...)
## next
...
QUESTIONS: qst-... open: reuse the 5c stack or rebuild? · qst-... answered by dec-... (main@bf6c): rebuild
ON THE MACHINE: lock merge:crate-b, schema-sc5c1-export-keys@a96, 12 min, live
  process prc-... objstore server, pid 4121, live, the track's (its next agent stops it): kill 4121; 3900, /tmp/g
PUSHES: clm-... crate-b main 1a2b3c4, checks cargo test (412 ok), after models (pending)
withheld: brief sections background, plan (1,537 chars) in dec-3f2a9b1c4d5e; questions qst-..., qst-...
```

### 4.4 The hook

`SubagentStart` does not carry the spawn's description or prompt: a capturing hook found only the session id, the
agent's id and type, and the transcript path, and the file holding the description appears only by the first tool
call (operations §4). So the hook cannot know the track at the moment it fires. The design, in order:

1. **Always:** the existing subagent text gains one sentence (about 110 characters): "If your task names a
   track, make recall(query="resume", track=...) your first call." Its size test moves from 800 to 900 bytes.
2. **Inject only where a capture proves it reliable.** If the `SubagentStart` input carries the prompt or
   description, or the subagent's own transcript already holds its prompt when the hook fires, the hook looks for a
   `track: <name>` line in it; when that names an open track it runs `vybelog resume --track <name> --max-tokens
   2500` (one bounded database read, under a 2 s timeout) and injects the text. A subagent that names no track costs a file
   read and no database access.
3. **Never** guess from the parent's transcript which of several concurrent spawns this is: parallel spawns are
   the normal case, and injecting the wrong track's state is the failure tracks exist to remove.

An agent of another harness has no hook; `resume` is its first call by its rules file (§9.3).

### 4.5 Tests

- **A large track:** a brief of 20,000 characters with five marked sections and two
  unmarked ones, 30 handoffs, 25 questions of which 10 are answered, a parent with its own brief, two directives,
  five locks, three processes and three push entries. `resume` is at most 4,000 tokens, quotes the marked
  sections and the current handoff whole, lists the open questions with answers, and names every withheld part
  with its id.
- "You are track X", for an agent whose role matches no track: after `resume(track=X)` its handoff attaches to X.
- With no track, `resume` lists the open tracks.
- The hook: fixtures for each captured input shape; a subagent naming no track gets only the pointer; a name that
  is not an open track injects nothing; the hook exits 0 and prints nothing when the graph is down.

### 4.6 Migration

None.

---

## 5. Locks over MCP, counted and weighted

### 5.1 Where, and why

Tier-0, in `vybelog-lock`, as now: kernel-backed, its own small store (the lock directory), stale holders
detected by `(pid, start_time, boot_id)`, working when the graph and the MCP server are both down. The MCP tool
and the CLI are two ways in; neither holds anything itself.

### 5.2 Counted and weighted locks

A resource may declare a capacity in `resources.toml` in the lock directory; an undeclared name is exclusive, as
every lock is today.

```toml
[memory]
capacity = 48          # GB of the machine's 62, leaving 14 for the desktop, Dolt and the agents
unit = "GB"
check_available = true # also require MemAvailable >= weight + reserve when granting
reserve = 4

[vm]
capacity = 8           # guests
unit = "guest"

[android-emulator]
capacity = 1
```

A counted lock of capacity N is **N slot files**, `memory.slot.0` to `memory.slot.47`, each taken with `flock`.
Taking weight W means taking W free slots while holding the resource's **gate** (`memory.gate`, an ordinary
exclusive flock held only for the moment of the grab): either W slots are taken and kept, or every slot taken is
released and the caller waits and tries again. Because every slot is a kernel lock on an open file description,
**a holder that dies releases its whole share**, exactly as an exclusive lock does today; no ledger has to be
cleaned. One owner file per holding (`memory.owner.<holder>`) records the holder, the weight and the slots, for
reporting only. A weight above the capacity is refused at once, saying so.

`check_available` reads `/proc/meminfo` at the moment of the grant. Declared weights cannot see a Gradle daemon
started without a lock, and `/tmp` here is RAM; the kernel's own count can.

Conventions, documented in operations §3.13: `vm` (counted, guests), `android-emulator` (1), `memory` (weighted,
GB), `live-suite:<repo>` (1), `merge:<repo>` (1), and the existing `sim`, `gpu0`, `device:<x>`, `build`. A heavy
run takes `vm` or `android-emulator` and then `memory`, in that order; two VM runs of 26 GB and an emulator of 7
then cannot all start under a 48 GB capacity, and the second VM run waits.

### 5.3 Tying a lock to the agent, not the server

The MCP server is one long-lived process, so a lock it took on its own account would outlive the agent that
asked, and die with the server instead. Three ways were weighed:

- **A lease the agent renews.** Rejected as the default. An agent in a 40-minute VM run is blocked in one Bash
  call and cannot renew; its lease would lapse mid-run and the next agent would start a second 26 GB run beside it.
  That is the 2026-10-15 OOM, reproduced by the mechanism meant to prevent it.
- **The server holds the descriptor in memory.** Rejected: release then depends on the server noticing the agent
  end, and on the server being up.
- **A holder process bound to the agent. Chosen.** `hold(action="acquire")` makes the server start a small holder
  (`vybelog-mcp` re-executing itself with a hidden subcommand, so no other binary is needed) that takes the
  lock(s), writes the owner file with its own pid and the caller's name and track, and then waits until one of
  three things happens:
  1. the caller's **harness process** exits (§2.3, watched with a `pidfd`, so a recycled pid cannot fool it): a
     session that ends or crashes releases everything its agents held;
  2. a **`SubagentStop` hook** (`hooks/vybelog-subagent-stop.sh`, new) signals the holders whose owner file names
     that agent's id: a subagent that finishes releases what it held, though its session lives on;
  3. **`hold(action="release")`**, or `vybelog lock release` from a shell.

  The holder is an ordinary process, so the kernel releases the lock if it is killed, and the hook signals it
  directly: release works when the MCP server is down, as tier-0 must. Where the harness process cannot be found,
  the acquire still succeeds, bound to the hook alone, and its result says so. A holder that fails to start in
  time is ended with its whole process group, since it leads its own.

  Every identity carries the pid namespace it was taken in (`/proc/self/ns/pid`). A reader in another namespace
  answers "unknown" for it, never "dead", and nothing destructive acts on "unknown".

**Release by session, in opencode (docs/08 §3.4).** opencode has no `SubagentStop` hook, and its sessions run in one
background server, so its plugin releases by session:
- **A child session** (a subagent) ends at its `session.execution.succeeded`, `.failed` or `.interrupted`, or at
  `session.deleted`. The plugin then runs `vybelog hook subagent-stop` with `{"agent_id": "<session id>", "harness":
  "opencode", ...}`, and the holders whose owner file names `<role>@<session id>` are signalled, as rule 2 above
  signals a Claude Code subagent's. It needs neither Dolt nor the server; the e2e test releases with Dolt down.
- **A main session's holds** end at its `session.deleted`, the same way, or when opencode's background server exits,
  by rule 1: that server is the harness process at the other end of the MCP connection. An idle main session keeps
  its holds, since nothing revokes a holder.
- **The step's outcome** is written from the measures the plugin passes (model, steps, context tokens, minutes),
  since an opencode session has no transcript to read them from.

**Waiting under the client's minute.** One call waits at most 45 seconds (Claude Code abandons an MCP call at 60).
A holder that has not got the lock by then keeps waiting in the background, and the call returns `waiting` with
what is held, by whom and for how long. Calling `acquire` again for the same name returns the same pending holder,
so the agent **keeps its place** across calls instead of re-entering behind newcomers. A pending holder that is
not asked about again within 120 seconds gives up, since its agent has stopped wanting it.

**For one command, the CLI is tighter.** `vybelog lock run --lock vm --lock memory=26 --wait 600 --purpose
"W6 VM exit" -- ./run-exit.sh` takes the locks in a fixed order, runs the command, passes its exit code through,
and releases when it ends, because it is the holder. When it holds `memory`, it runs the command under
`systemd-run --user --scope -p MemoryMax=<weight>G -p MemorySwapMax=0` where that is available, so a process that
outgrows its declaration (the 54 GB test binary of 2026-10-23) is stopped alone instead of the kernel choosing a
victim; `--no-cap` opts out.

### 5.4 Tool surface and bounds

`hold` (§2.5): `acquire`, `release`, `list`. `list` with `name` is the probe.

| Call | Output | Bound |
|---|---|---|
| `acquire` granted | `held memory 26 of 48 GB, released when you end (holder pid 5512)` | 200 tokens |
| `acquire` waiting or refused | the holders: name, weight, agent, track, purpose, how long, live or stale; and `call again to keep your place` | 400 tokens |
| `release` | what was released: only the caller's own holds (another's is `vybelog lock break`) | 100 tokens |
| `list` | every lock held or waited for, and every recorded process (§6), one line each, attention first | 1,500 tokens |

CLI: `vybelog lock run|list|release|break`. `break` is for a person: it signals a live holder only with
`--force`, and says whom it is about to cut off. It signals only a process whose live identity matches what the
holder recorded, and leaves a holder of another pid namespace alone (`list` shows it `UNKNOWN`). `list` past its
24 lines names up to ten of the withheld ids and says how many more there are.

### 5.5 Tests

- **Serialised:** capacity 48; A acquires `memory` 26; B asks for 26 with `wait_s` 5 and waits; A releases; B is
  granted.
- **A killed holder frees its share:** A's holder is SIGKILLed; B, waiting, is granted within a second.
- A fake harness process (a child `sleep`) ends: the holds bound to it are released within two seconds.
- A `SubagentStop` payload releases that agent's holds and no one else's.
- A pending waiter keeps its place across two calls; one not asked about again is dropped (with a short timer).
- `check_available` refuses against a fake `/proc/meminfo`; a weight above capacity is refused at once.
- Every `acquire` returns within 50 seconds whatever `wait_s` says.
- `vybelog lock run`: sorted acquisition, exit code passed through, released on exit and on SIGKILL; the memory cap
  test is skipped where `systemd-run --user` is absent.
- The existing exclusive-lock tests pass unchanged.

### 5.6 Migration

None in the graph. `install.sh` writes `resources.toml` only where none exists, adds the identity hook's matcher
for `mcp__vybelog__hold` (so a hold names its agent) and registers the `SubagentStop` hook. The systemd unit gains
`KillMode=process`, so that restarting the server does not release holds that belong to running agents.

---

## 6. What agents left running

### 6.1 Where, and why

Beside the graph, with the locks. A running process is live machine state with a liveness that only `/proc` knows,
and after a reboot there is nothing to know. The store is a directory of small JSON files, one per entry, written
by rename, readable with `cat` and `jq` like the lock's owner files, in a new crate `vybelog-running` that depends
on `vybelog-lock` for `proc_stat` and on nothing above it.

### 6.2 An entry

```json
{ "v": 1, "id": "prc-3f2a9b1c4d5e",
  "pid": 4121, "start_time": 893412, "boot_id": "…", "pidns": 4026531836, "cmdline": "objstore server -c /tmp/g/objstore.toml",
  "purpose": "object-store node for the S3 tests", "stop": "kill 4121", "holds": ["3900", "/tmp/g"],
  "owner": { "agent": "schema-sc5c1-export-keys@a96", "track": "schema/sc5c1" },
  "harness": { "pid": 2210, "start_time": 11834, "boot_id": "…" } }
```

An entry may have no pid: a worktree or a scratch directory held for the next agent, which is most of what HOLD
claims recorded.

**Who stops it** follows from the owner. An entry owned by an agent belongs to that agent: when the agent ends
(its `SubagentStop`, or its harness process exiting) and the process still runs, it is **orphaned**, and the
coordinator stops it. An entry owned by a track belongs to the track: it passes to the track's next agent, and is
orphaned only once the track is closed. The tier-0 crate reports the facts (alive, owner ended, owning track); the
read that has the graph to hand (MCP, `vybelog running`) decides "orphaned" from the track's state.

vybelog never runs a stop command. It shows it, with who should run it.

### 6.3 Recording

From a shell, because that is where processes are started, in every harness:

- `vybelog running start --purpose P --stop CMD [--holds 3900,/tmp/g] [--track T] -- <command>` records itself
  and then `exec`s the command, so the recorded pid is exactly the process's.
- `vybelog running add --pid N --purpose P --stop CMD ...` records a process started otherwise, as a daemonising
  launcher (`qemu -daemonize`, an emulator script) requires; the pid is checked against `/proc` and its command
  line echoed, so the agent sees what it recorded.
- `vybelog running forget <id>` once it is stopped. Dead entries are kept for six hours, shown as dead, then pruned.

Both need the host's view of pids and a writable registry, so long-lived processes are started outside the Bash
sandbox, which is already how VMs and emulators are run. Over MCP, `hold(action="register")` confirms a process on the host by a port it listens on, or a pid with a
command-line match, and then requires it to be the caller's: it descends from the caller's harness process, or,
with no harness known, it or a parent runs in the caller's project directory. The entry stores that harness, so a
main session's leftover is shown orphaned.

### 6.4 Reads and bounds

Recorded processes appear in `hold(action="list")`, in `resume` (the track's), and in `vybelog running [--track
T] [--all]`. One line each, at most 200 characters: purpose, pid, state (`live`, `orphaned`, `dead`, `unknown`),
who stops it, the stop command, what it holds. `unknown` is an entry recorded in another pid namespace, or whose file
cannot be read (a torn write): it is never stamped dead or pruned, and an unreadable one names `forget`.
Writers of one entry each use a temporary file of their own before the rename. `list` puts orphaned and dead first and is capped at 1,500 tokens with the
rest withheld by id.

A handoff lists what still runs under `## running`, citing entry ids; `resume` shows the registry's own view
beside it, which is the truth when the two disagree.

### 6.5 Tests

- **Orphaned with its stop command:** an entry owned by agent X, bound to a fake harness;
  the harness ends; the process is still alive; `list` shows it `orphaned`, `stop: kill <pid>`, for the coordinator.
- The same entry owned by an open track is `live`, the next agent's; once the track is closed it is `orphaned`.
- A dead process is shown dead, then pruned; a reused pid (same pid, other start time) is dead, not live.
- `running start` records the exact pid across `exec`; `running add` refuses a pid that does not exist.

### 6.6 Migration

None. The registry directory is created on first use (`VYBELOG_RUNNING_DIR`, default `/tmp/vybelog-running-<uid>`
beside the lock directory, with the same ownership and mode checks).

---

## 7. Ready to push

### 7.1 Where, and why

**The graph, with its status read from git.** "Commit 1a2b3c4 of crate-b passed these checks when it was merged,
and must follow models" is a finding about a commit, with a writer and a time: knowledge, and exactly what a
reviewer later wants. Whether it has been pushed is **truth, owned by git**: the commit is or is not reachable
from its upstream. Storing "pushed" would be a status that goes stale the first time someone pushes from a
terminal without telling the graph, so it is not stored.

So a push is observed, not marked. A coordinator that decides not to push something retracts the entry with a reason, as any claim is
retracted. Nothing in vybelog pushes.

### 7.2 Schema and the write

A push entry is a claim marked `push`, under a configuration that names what it is about:

```
remember(kind="push", track="schema/sc5c4",
         text="READY TO PUSH crate-b main at 1a2b3c4: the Rust half of the change",
         config_values={repo: "/home/user/src/crate-b", branch: "main",
                        commit: "1a2b3c4", after: "models, platform"},
         method="cargo test --workspace (412 ok), clippy -D warnings, fmt --check")
```

`repo`, `branch` and `commit` are required and checked at write time (a git repository; the branch exists; the
commit resolves; a warning if it is not the branch's tip). `after` names the repositories (or entry ids) whose
pending entries go first; it sits in the configuration because it is a condition the readiness holds under. No
new schema.

### 7.3 The read

`recall(query="pushes")`, scoped to the project; `track` narrows. For each standing push entry, at most 20, it asks
git (`merge-base --is-ancestor <commit> <branch>@{upstream}`, two seconds each, five in all): pushed entries are
counted and left out; pending ones are listed in a safe order, topologically by `after` and then oldest first, one
line each: id, repo, branch, short commit, writer and track, the checks, the `after` constraint and its state, and
whether the branch has moved past the entry. A cycle in `after` is reported, not resolved. An entry whose repo
cannot be read is shown as `unknown`, with why. The reply says that remote-tracking refs are as fresh as the last
fetch or push from this machine.

Bound: 1,500 tokens (about 20 entries), the rest withheld by id. `vybelog pushes` prints the same.

### 7.4 Tests

All against temporary repositories with bare "remotes":

- **One bounded read:** entries for models, platform and crate-b (after both) come back in
  that order with their checks; pushing models removes it from the list; crate-b still waits on platform.
- A cycle is reported; an unreadable repo is `unknown`; 25 entries are capped with the rest withheld by id.
- A retracted entry is not listed; a moved branch is flagged.

### 7.5 Migration

None beyond the `push` mark.

---

## 8. Routing each step, and measuring it

### 8.1 Where, and why

- **The rule table is configuration, in files.** The shipped defaults are compiled in and versioned; a project's
  own table is `~/.config/vybelog/route/<project>.toml` and names the decision that set it. What rule applies now
  is configuration (truth, L0); why it was chosen and how it has done are knowledge (the graph).
- **A step's profile** is the `## profile` section of the track's newest handoff that has one, else of its brief
  (the order `route` reads it in, and the order the hook finds a `spawn:` in): `kind`, `risk`, `novelty`, `unknowns`, `size`.
- **A step's outcome** fits the original schema exactly, with no new type: a step as executed is an
  `Experiment` (a procedure, planned or executed) **under the configuration** `{harness, model, effort}`, which
  **yields** `Measurement`s (steps, final context, wall time, exit failures, review rounds, defects found later),
  and which **tests** the routing claim of the rule that chose it. That is what `Experiment`, `under-config`,
  `yields` and `tests` were for.
- **Routing claims** are claims, one per rule and project ("rule build-settled (build, settled, to sonnet): passed
  first review in 7 of 9 steps"), `measured-by` the steps' measurements, with `n` the steps measured. The server
  writes a new one, superseding the last, when an outcome lands, so `recall(weak)` lists the rules that rest on
  fewer than five runs without any new read.

### 8.2 The rule table

```toml
version = 1

[[rule]]
id = "design"
when = { kind = ["survey", "design"] }
route = { harness = "claude-code", model = "opus", effort = "high" }

[[rule]]
id = "risky-review"
when = { kind = ["verify"], risk = ["security", "money", "privacy"] }
route = { harness = "claude-code", model = "opus", effort = "high" }

[[rule]]
id = "open"
when = { novelty = "open" }
route = { harness = "claude-code", model = "opus", effort = "high" }

[[rule]]
id = "build-settled"
when = { kind = ["build", "verify", "docs"], novelty = "settled" }
route = { harness = "claude-code", model = "sonnet", effort = "high" }
review = { when_risk = ["security", "money", "privacy"], model = "opus" }

[[rule]]
id = "cheap"
when = { kind = ["search", "mechanical"] }
route = { harness = "claude-code", model = "haiku" }

[[rule]]
id = "fallback"
route = { harness = "claude-code", model = "sonnet" }

# A project file may pin, and still record outcomes. For example a project that chooses Opus for every step:
#   [pin]
#   model = "opus"
#   harness = "claude-code"
#   except = ["search", "mechanical"]
#   because = "dec-..."
# A route may name another harness, with its flags:
#   route = { harness = "agy", model = "gemini-4-argon", flags = "-p --model gemini-4-argon --effort high" }
```

The first matching rule wins; a pin overrides the model of every rule except those listed.

#### Defaults v1, and why

The table is `crates/vybelog-graph/src/routing/defaults.toml`, with each rule's reason in the
file and how a route is made in its header. Where it differs from the sketch above, the file governs: every `when`
value is a list; `novelty` gains `new-pattern`; the review of a cheaper step is one table-wide `[review]`, not a key
per rule; `[profile]` (the vocabulary and its aliases), `[tiers]`, `[gate]` and `[escalate]` are new; a pin's
`except` names step kinds; a project's own rules are tried first and never pinned.

| Rule | When | Route |
|---|---|---|
| `search` | kind search | Haiku |
| `design` | kind survey or design | Opus, high |
| `open` | novelty open | Opus, high |
| `verify-risky` | kind verify, risk security, money, privacy, production or irreversible | Opus, high |
| `mechanical-large` | kind mechanical, size large | Sonnet, high |
| `mechanical` | kind mechanical | Haiku |
| `build-settled` | kind build, verify or docs, novelty settled or new-pattern | Sonnet, high |
| `fallback` | anything else | Sonnet, high |

Below the top tier, a step on a risky path or a new pattern ends in an Opus `[review]`. Every committing step, on
any model, passes the coordinator's `[gate]` before its merge.

### 8.3 `route`, and escalation

`recall(query="route", track=X)` returns the harness, model, effort and flags for X's next step, whether it ends
in a review step and on what, the rule that fired, and the routing claim behind it with its `n`; at most 600
tokens. `resume` puts the one-line version in its header.

**Escalation** is derived from what the graph and git already hold, so it needs no state and its reason can be
cited. The next step goes up a tier (haiku, sonnet, opus) when the track's last step, on a cheaper model:

- recorded `exit_failures` of 2 or more;
- opened a question in the track;
- or committed files outside the brief's `## scope` (its handoff's `## commits`, read with `git diff-tree
  --name-only`, at most ten commits).

The reasons name the measurement, the question or the commit and file. A pinned project is already at the top
tier, so escalation changes nothing there; outcomes are recorded all the same.

### 8.4 Recording outcomes

- **Claude Code subagents, automatically.** The `SubagentStop` hook reads the subagent's transcript (bounded, and
  given up after two seconds): model, steps (tool calls), final context (the last turn's input and cache tokens),
  wall time. It writes the step's Experiment and its Measurements directly, as `vybelog context` reads directly.
- **Everything else, by the coordinator or reviewer:** `remember(kind="outcome", track=X, text=<one-line verdict>,
  config_values={harness, model, effort}, measures={exit_failures: 1, review_rounds: 2, defects: 0})`. An outcome
  for a step already recorded adds to it (the same Experiment, by content hash).
- **A review step** for a cheap-model step whose risk is security, money or privacy: a short Opus read of the diff
  against the brief, recorded as a claim on the step's Experiment. It never pushes.
- **Which spawn is recorded:** the hook records only the spawn that the track's newest handoff, where
  that has a `## profile`, or else its brief names in a `spawn:` line (as `route` reads a profile: a newest handoff
  whose profile has no `spawn:` line names no spawn), matched against the subagent's whole description as written
  in `subagents/agent-<id>.meta.json` (trimmed, whitespace runs as one space, case ignored, no length cut, no
  punctuation folded), so a `spawn:` should be distinctive: a generic `spawn: review` takes any subagent
  described exactly "review"; a helper or a track with no `spawn:` line records nothing, and the coordinator records it as above. The project is
  the registered directory at or above the hook's `cwd`, or a worktree's main checkout, and nothing is read or
  written without one. The write is one transaction, and a claim is `measured-by` its own step's Measurements only;
  the `supersedes` chain carries the earlier ones. Two outcomes for one rule take turns on a lock of the Dolt
  server (and a claim also supersedes any other active claim of its rule), so a rule keeps one active claim.
  What happens when the lock is not got depends on the caller. The MCP tool and the CLI wait up to 5 seconds and
  then write without the lock; the next outcome of the rule supersedes every active claim it finds, which mends
  the pair. The hook waits only for what is left of its own two seconds: when the lock is still held then it
  writes nothing and exits (the outcome is lost, as for any hook that fails; the coordinator records it with
  `remember(kind="outcome")`). A write cut off or panicking while it holds the lock closes its connection rather
  than return it to the pool holding the lock. An outcome's `rule`, when given, must be one of the defaults' or
  the project's table (or `pin`). The hook gives up at once on a refused connection, reads the open tracks only
  (§2.3: with the lookup cut, it records nothing), and reads no escalation facts, so it runs no `git`.

### 8.5 Tests

- `route` returns a model and its reasons for every step kind in a sample brief, and the pin for a pinned project.
- Escalation fires on a scripted second exit failure, on a question opened, and on a commit outside scope.
- Outcomes recorded for a few steps show up as Measurements with their `n`.
- `recall(weak)` lists the routing claims that rest on fewer than five runs.
- The hook reads a captured subagent transcript fixture into the right numbers, and does nothing within its
  timeout on a malformed one.

### 8.6 Migration

None in the schema. A project's pin file is written at install, when its owner asks for one.

---

## 9. Identity, directives, agy

### 9.1 Identity without hooks

A non-Claude client declares itself **in its endpoint URL**, or in headers where its client sends them:

```
http://127.0.0.1:8377/mcp/storefront?agent=reindex-agy&track=search/reindex
X-Vybelog-Agent: b2-argon        X-Vybelog-Track: build/b2
```

The server reads both from the request it already parses for the project, so they cost no schema. Precedence is
§2.3's: an explicit argument wins, then a header, then the URL, then the server's default. The declared name is
folded like a hook-given role, so `by_agent(agent="b2-argon")` finds the agent's nodes as it finds a Claude Code
subagent's, and the declared track attaches its writes and lets `resume` with no arguments be its first call.

Why the URL first: every MCP client configuration takes one, and a workspace file per worktree (agy's
`.agents/mcp_config.json`) then gives each run its identity without the model having to remember anything, which
is what the hooks do for Claude Code. Initialize's client info was weighed and left as a last resort: it names
the client program ("agy"), not a role, and a client that keeps no session does not send it with every request.

### 9.2 Directed instructions: decisions addressed to a track

"Pause", "re-read your brief" and the like are recorded as **decisions addressed to a track**, not put in a
tier-0 mailbox.

- **Why not a mailbox.** A mailbox with reads and acknowledgements is a message bus, which vybelog leaves to the
  harness, and it would lose the one thing worth keeping: the durable record of what each agent was told, which
  messages between sessions do not keep. "The coordinator told track X to pause, because Y" is history.
- **The write:** `remember(kind="directive", track=X, text, rationale)`, marked `directive`.
- **Delivery without polling:** while a directive stands and the track has written no handoff since it, every
  tool result the server returns to a caller in that track starts with one line naming it (id and first 200
  characters, at most two lines, then one line naming up to three more ids and counting the rest). `await_answer` returns early when one lands for the caller's track; `watch`
  shows it to coordinators. Superseding or retracting it lifts it.
- For Claude Code subagents `SendMessage` stays the way to reach them now; the directive is the record, and the
  route to agents that have no `SendMessage`.

### 9.3 Setting up agy

Operations §3.17 documents:

- the workspace `.agents/mcp_config.json`, written by the coordinator into each agy run's worktree, naming the
  project endpoint with that run's `agent` and `track`;
- `GEMINI.md` and `AGENTS.md` (agy reads no `CLAUDE.md`), carrying what the hooks would have said: the graph is
  there; the first call is `resume`; write a question, carry on, and `await_answer` (50 s a call, call again)
  before relying on your own recommendation; end with a handoff; no clock times in node text; cite only ids a
  write returned;
- what a brief for a non-Claude agent must carry: its track and brief id, the endpoint, that nothing will inject
  context, the handoff it must end with, and what to do at its quota (write a handoff first).

### 9.4 Guessed ids

The coordinator twice cited a node id before writing the node. `recall(query="node")` on an id that does not
exist now says it may not be written yet, and that an id is known only from the write that returned it;
`remember` warns, as it does for a clock time, when its text cites an id that does not resolve; and the
instructions say to cite an id only after the write that returned it (§2.5).

### 9.5 Tests

- **The scripted client** (no Claude Code hooks) on `/mcp/<p>?agent=b2-argon&track=b2`: its first call is
  `resume` with no arguments and returns the track; it writes a question; `vybelog watch --track b2` prints it
  within one interval; the coordinator's decision reaches its `await_answer` before the timeout;
  `by_agent(agent="b2-argon")` finds its nodes.
- Precedence: argument over header over URL over default, for the agent and for the track.
- A directive appears on the client's next call, ends its `await_answer` early, and stops appearing after its
  next handoff.
- `remember` warns about a cited id that does not exist; `node` explains a missing one.

### 9.6 Migration

None.

---

## 10. The design commitments, kept and bent

| Commitment | Kept? | How |
|---|---|---|
| Append-only | kept | Every new write is a new row. Auto-supersession is a server-written edge, voidable as any. Nothing is backfilled by `UPDATE`. |
| Status derived, not stored | kept | Open or closed, current brief and handoff, pending push, orphaned, escalation: all derived. Routing claims are claims, superseded per outcome. |
| Content-hash ids | kept | Run hashes include `track` and `mark` only when set. |
| Rows carry no timestamp or author | kept | The new columns are on `Run`, which is where *when* and *who* already live. |
| Every read bounded | kept | §3.3, §4.3, §5.4, §6.4, §7.3, §8.3. |
| Graph owns history, not truth | kept | Pushed comes from git, alive from `/proc`, free memory from the kernel, the rule in force from a file. |
| "Cannot hold a task, a board, or a message" | **bent** | See below. |
| The tool budget as the brake | **bent** | A fifth tool and +3,800 bytes (§2.5). |

**The bend, and its least-breaking form.** Tracks, handoffs, push entries and directives are coordination, and
they now have structure in the graph. The least-breaking form is the one chosen: no new node or edge type; no
assignee, priority, dependency or workflow state; a track's only status (open or closed) derived; a directive
shown where it applies and gone at the next handoff, with nothing to acknowledge; and no queue that vybelog
consumes, since it never pushes and never stops a process. The graph already carried coordination as prose; this
makes the prose findable by structure instead of by text search. `01-schema-and-tools.md` §6 says what still cannot
be held: an assignment, a priority, a dependency between work items, an inbox, a read receipt, a queue that
something consumes.

---

## 13. Migration and install, in one place

- **Graph:** two nullable columns and a `CHECK` on `run`, one view; additive upgrades with catalogue checks,
  applied by `--migrate` as before. No row is changed or removed, and no Run's id changes.
- **Tier-0:** two directories created on first use; `resources.toml` written only where absent.
- **Harness:** the `hold` matcher for the identity hook and the new `SubagentStop` hook in `settings.json`, backed up
  first by `install.sh`; the subagent-start text gains one sentence.
- **Service:** `KillMode=process` in the `vybelog-mcp` unit.
- **Rolling back:** reinstall the previous binaries. The old build runs on the upgraded schema (it ignores the two
  columns), and the hooks it does not know about exit silently without their binary's subcommands.
- All of it at a moment no agent is running, by the procedure in operations §3.11.

---
