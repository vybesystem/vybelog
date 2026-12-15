# Schema and tool surface

The graph's schema and the tool surface agents use. The DDL is *generated from
code*, so this document describes what is generated — see
[`docs/generated/schema.sql`](generated/schema.sql), which is emitted by
`cargo test -p vybelog-graph --test schema_snapshot` and is never hand-edited.

---

## 1. Where the constraints live

Endpoint constraints are enforced at write time, in the database, not by
convention. Dolt 2.3.3 does not support `SIGNAL SQLSTATE`
inside triggers, so a trigger cannot reject a write. Every constraint here is
therefore **declarative**, which turned out to be better than the trigger design
it replaced: declarative constraints are visible in `SHOW CREATE TABLE`, survive
a restore, and cannot be disabled by a session variable.

Four mechanisms do all the work.

### 1.1 A typed spine makes endpoint types unforgeable

```sql
CREATE TABLE node (
  id    VARCHAR(24) NOT NULL PRIMARY KEY,
  ntype VARCHAR(16) NOT NULL,
  UNIQUE KEY uk_node_id_type (id, ntype),
  CONSTRAINT ck_node_ntype CHECK (ntype IN ('Decision', 'Claim', ...))
);
```

Every edge stores its endpoints' *types* beside their ids and holds a composite
foreign key into that unique key:

```sql
CONSTRAINT fk_edge_src FOREIGN KEY (src_id, src_type) REFERENCES node (id, ntype),
CONSTRAINT fk_edge_dst FOREIGN KEY (dst_id, dst_type) REFERENCES node (id, ntype),
```

An edge cannot claim an `Agent` is a `Claim`: the row `(agt-…, 'Claim')` does not
exist in `node`, so the foreign key rejects it. This is what makes the next
mechanism trustworthy — without it, a row could satisfy a type-triple `CHECK`
simply by lying about its endpoints.

Each attribute table is tied to the spine the same way, via a column pinned to a
literal:

```sql
ntype VARCHAR(16) NOT NULL DEFAULT 'Claim',
CONSTRAINT ck_claim_ntype CHECK (ntype = 'Claim'),
CONSTRAINT fk_claim_node FOREIGN KEY (id, ntype) REFERENCES node (id, ntype)
```

### 1.2 One generated `CHECK` enforces every row-stored edge

With truthful types guaranteed, a row-local `CHECK` over
`(etype, src_type, dst_type)` is sufficient. It is generated from
[`vybelog_core::RULES`](../crates/vybelog-core/src/edge.rs), so the SQL and the Rust
validator cannot drift:

```sql
CONSTRAINT ck_edge_endpoints CHECK (
    (etype = 'supersedes' AND src_type IN ('Claim','Decision') AND dst_type IN ('Claim','Decision') AND dst_claim_kind IS NULL)
    OR (etype = 'contradicts' AND src_type IN ('Claim') AND dst_type IN ('Claim') AND dst_claim_kind IS NULL)
    OR (etype = 'caveated-by' AND src_type IN ('Claim') AND dst_type IN ('Claim') AND dst_claim_kind = 'caveat')
    OR ...
)
```

A `Measurement` superseding an `Agent` matches no branch and is rejected.

### 1.3 `under-config` is a column, not an edge — which is why it is mandatory

A `Claim` or `Experiment` written without its configuration is rejected at the
schema level: no exceptions, no default configuration, no "general" escape
hatch.

A separate edge row cannot deliver that. Rows are inserted one at a time, so
there is always a window where the claim exists without its configuration, and
nothing short of a deferred constraint closes it. A `NOT NULL` foreign key closes
it by construction:

```sql
config_id VARCHAR(24) NOT NULL,
CONSTRAINT fk_claim_config FOREIGN KEY (config_id) REFERENCES config (id)
```

The `graph_edge` view unions it back in, so traversal still sees every
edge types and the model stays honest:

```sql
CREATE VIEW graph_edge AS
  SELECT id, etype, src_id, src_type, dst_id, dst_type, reason FROM edge
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Claim', config_id, 'Config', NULL FROM claim
  UNION ALL
  SELECT CONCAT('uc-', id), 'under-config', id, 'Experiment', config_id, 'Config', NULL FROM experiment;
```

`under-config` is deliberately absent from `ck_edge_etype`, so it cannot also be
written as a row — one mandatory constraint, one source of truth.

### 1.4 `caveated-by` demands a caveat, via a nullable composite foreign key

This edge's destination is `Claim(kind=caveat)` — a constraint on a
*column of the destination row*, not on its type. `claim` carries
`UNIQUE KEY (id, kind)`, and the edge holds a nullable foreign key to it:

```sql
dst_claim_kind VARCHAR(8) NULL,
CONSTRAINT fk_edge_dst_kind FOREIGN KEY (dst_id, dst_claim_kind) REFERENCES claim (id, kind),
```

NULL columns skip foreign-key checks (MATCH SIMPLE), so the column is NULL for
every other edge and `'caveat'` for this one. Verified against Dolt 2.3.3.

### 1.5 Lifecycle edges must carry a reason

```sql
CONSTRAINT ck_edge_reason CHECK (
  etype NOT IN ('supersedes','retracts','contradicts')
  OR (reason IS NOT NULL AND TRIM(reason) <> '')
)
```

The why is the valuable half: the history already records when. Whitespace does not count.

### 1.6 A mistaken edge is voided, not deleted

An edge asserted by mistake used to be permanent. The first project hit this
several times: a `supersedes` aimed at the wrong node hid a live brief, every
read believed the brief gone, and restoring it took two more nodes restating
what had been hidden — while the wrong edge kept saying it was superseded.

The way out keeps history append-only. A **voiding** is a row in its own table
naming one edge, why it was wrong, and the run that voided it:

```sql
CREATE TABLE edge_void (
  id      VARCHAR(24) NOT NULL PRIMARY KEY,   -- vod-<hash(edge, reason, run)>
  edge_id VARCHAR(24) NOT NULL,
  etype   VARCHAR(16) NOT NULL,               -- the voided edge's type
  reason  TEXT NOT NULL,
  run_id  VARCHAR(24) NOT NULL,               -- who and when
  CONSTRAINT fk_edge_void_edge FOREIGN KEY (edge_id, etype) REFERENCES edge (id, etype),
  CONSTRAINT fk_edge_void_run  FOREIGN KEY (run_id) REFERENCES run (id),
  CONSTRAINT ck_edge_void_etype CHECK (etype IN ('supersedes', 'retracts', ...)),
  CONSTRAINT ck_edge_void_reason CHECK (TRIM(reason) <> '')
);
```

Every view that derives a status — `claim_effective`, `decision_effective`,
`question_effective`, `open_contradiction` — and the evidence read skip an edge
that has a voiding. Nothing else changes: the edge row stays, `recall(history)`
shows the step with `VOIDED <when> by <who>: <why>` under it, and
`recall(node)` lists the edge marked the same way. Over MCP it is
`link(edge, from, to, reason, void=true)`: every edge of that type between the
two is voided, whatever reason each was asserted with, because "this does not
supersede that" is a statement about the pair.

Why this shape, against the alternatives:

- **Not a delete, and not an `UPDATE` of the edge.** Either would make the
  graph forget that the mistake was made, and that is history; the next reader
  of the brief deserves to know it was once read as gone.
- **Not a fourteenth edge type.** Edges join nodes, and a voiding names an
  edge, which no foreign key into `node` can point at. Making edges into nodes
  to allow it would change what every edge is.
- **Not a tenth node type.** A `Void` node would get its writer from
  `produced-by` for free, but it would put a bookkeeping record among the
  beliefs every listing read searches, and it would be voidable and
  supersedable in principle, which is exactly the regress to avoid.
- **A table of its own** is what is left, and it is enough. It is generated
  from `RULES` like everything else: `EndpointRule::voidable` says which edges
  may be voided, and `ck_edge_void_etype` is generated from it. The voiding
  copies the edge's type so the check has something to read, and the composite
  foreign key `(edge_id, etype) → edge (id, etype)` makes the copy truthful,
  as the spine does for nodes (§1.1).

**Voiding a voiding is refused** by construction: a voiding is not an edge, so
`fk_edge_void_edge` has nothing to match it against. The way back from a
mistaken voiding is to assert the edge again with a reason that says so; the
same edge with the *same* reason hashes to the same, still voided, row, and
`link` says so rather than reporting success.

**The provenance edges cannot be voided** (`produced-by`, `ran-as`; and
`under-config` is a column). They are written by the server, never asserted by
a caller, and they are what says who voided anything.

**A voiding carries its writer, unlike an edge.** An edge says nothing of who
asserted it. A voiding is a correction of the record, and an anonymous
correction of history is what append-only exists to prevent, so its provenance
is mandatory — and mandatory is a `NOT NULL` column here, as `under-config` is
on a claim (§1.3). The run is part of the voiding's content hash, so two agents
voiding one edge write two rows, and two branches never conflict over one.

A decision now **answers** a question too (`Decision --answers--> Question`).
A question put to a person is often answered by a decision; while only a
`Claim` could answer, every such question stayed open, and on every session's
briefing, for good. "Answered" still means by an answer that stands: superseding
the deciding decision reopens the question.

---

## 2. Where the implementation differs from the obvious design

Five, each with its reason.

| The obvious design | What is implemented | Why |
|---|---|---|
| `Claim`/`Question` have a `status` field | The column exists and is frozen at write time; **effective** status is computed from edges by `claim_effective` / `question_effective` | The store is append-only, so a stored status can never be corrected. A claim written `active` would still read `active` after something superseded it — exactly the defect of document-centric stores, where nothing enforces that a superseded claim is marked as such. Every read of status uses the derived view, so it cannot go stale. The column survives because what the author believed at the time is itself evidence. |
| `under-config` is an edge | A `NOT NULL` column, surfaced as an edge through `graph_edge` | An edge can be forgotten; a `NOT NULL` foreign key cannot. See §1.3. |
| (unstated) | Rows carry **no** `created_at` and **no** `created_by` | Those roles are carried elsewhere: edges carry why, Dolt carries when, and `produced-by` carries who. Adding columns for them would duplicate that and, worse, make every row author-specific — two agents reaching the same finding would produce conflicting rows instead of merging. See §3. |
| (new) A mistaken edge can be undone | An `edge_void` row voids it, and carries the `run_id` that wrote it | The one row that names its writer. A voiding corrects the record, and must say who did; see §1.6. The run is hashed into its id, so it never creates the merge conflict that per-row authorship would. |
| A `Run` is "one container/session instance" | Over MCP a `Run` is **one write call**, and carries a `project` | The MCP transport dropped sessions (SEP-2567), and the server keyed a Run on one regardless: after a month the live graph held 927 runs for 925 nodes, every one attributed to the server's own name. A write call is the unit that exists, so it carries what the session would have: who (`ran-as`, from the caller's `agent`), when (`started`), and for which project. `started` is also the clock reads sort by (the `node_written` view), because `dolt_history_*` is too slow to order a read with. |

---

## 3. Identifiers

`<3-letter type prefix>-<12 hex chars of BLAKE3>`, e.g. `clm-3f2a9b1c4d5e`.

Content-addressed over the node's semantic fields, length-prefixed so
`("ab","c")` cannot collide with `("a","bc")`. Twelve hex characters is 48 bits;
four-character ids would collide at a few hundred nodes.

Three consequences worth stating plainly:

- **Writes are idempotent.** Re-asserting a claim is a no-op.
- **Independent rediscovery converges.** When two agents reach the same finding
  on their own, as happens, both write the same row, and the two `produced-by` edges record that it was found twice. Proved by
  `independent_rediscovery_merges_without_conflict`.
- **A claim's configuration is part of its identity.** The same sentence under two
  configurations is two claims, which is the mandatory `under-config` rule doing
  its job at the identifier level too.

Two exceptions: `Agent` ids hash the name only, so an agent that gains a
capability is still the same agent; `Run` ids exclude `ended`, so a run's identity
does not change when it finishes and `produced-by` edges written mid-run do not
dangle. A `Run`'s `project` is hashed only when present, so runs written before
projects existed keep their ids.

---

## 4. Tool surface

The graph is reached three ways, and the split is deliberate.

### 4.1 MCP — five tools, over streamable HTTP on loopback

The cost is plain: every tool's name, description and JSON schema sits in the
context of every session that loads it, on every request, and 75 tools come to
10–20k tokens of permanent overhead per agent. The graph spends five.

| tool | purpose |
|---|---|
| `remember` | write a `Claim` (or `Decision`/`Question`) with its mandatory configuration, confidence and links |
| `recall` | read — the queries of §5 and the coordination reads, selected by a `query` enum parameter |
| `link` | assert an edge between two existing nodes, with a reason |
| `branch` | merge a round's branch into `main`, or list branches |
| `hold` | machine state beside the graph: locks on shared resources, and the processes agents left running (docs/06) |

`hold` is the fifth, added with the coordination work of `06-coordination-and-resume.md` §2.5. It is machine state,
not memory, so it is not a mode of `remember` or `recall`; the reason `branch` became a tool applies. The same
design adds, to the existing tools, `remember` kinds `brief`, `handoff`, `close`, `push`, `outcome`, `directive`
and the fields `track` and `measures`; `recall` queries `resume`, `tracks`, `pushes`, `route` and the field `track`;
and `hold` actions `acquire`, `release`, `list` and `register`.

**What the surface costs (`tools/list`, bytes; `tests/tool_budget.rs` asserts every figure).**

| | Bytes | Share |
|---|---|---|
| The four tools before the coordination parts | 11,650 | ceiling 11,800 |
| D tracks and resume (three kinds, two queries, `track` on two tools) | 1,104 | 1,150 |
| C `hold`, with `register` (the fifth tool) | 1,923 | 1,950 |
| E pushes (one kind, one query) | 303 | 350 |
| F routing (one kind, one field, one query) | 508 | 550 |
| G directives (one kind) | 170 | 200 |
| `recall`'s `caller`, the asker apart from the subject, filled by the identity hook. Counted in D's line, whose share is 1,240, with E's 315, F's 510 and G's 185 | 95 | in D |
| C's line, raised to 2,240 for the `heavy` and `cpu` rule in `hold`'s text | 2,236 | 2,240 |
| O the owed register: `remember` kind `owed`, `recall` query `owed`, edges `takes` and `waits-on`, `derived-from`'s wider description (docs/07 §4.1) | 741 | 750 |
| **Now** | **16,954** | **ceiling 17,040** |

The ceiling is the sum of the named shares. A part over its share fails its own line of the test, so the part that
overspent is named; the remedy is a shorter description, never a missing behaviour. The 53 bytes not in any part's
line are the rest of the wire (the `recall` description's "fifteen" and enum names).

**The chain is automatic; the name on it is the caller's.** Every `remember`
writes a `Run` that `ran-as` an `Agent`, and gives the new node a `produced-by`
edge to it. The chain `Claim --produced-by--> Run --ran-as--> Agent` therefore
closes without the model having to build it — a chain that depends on
remembering is missing exactly when it matters, which is what leaves "what did
the other agent conclude while I was busy?" unanswerable.

Who the `Agent` is cannot come from the server. One server is shared by every
agent on the host, most callers are subagents of a session that never opened a
connection of their own, and the transport no longer has sessions to hang an
identity on. This was first built as "costs nothing in the JSON schema"; a month
of use showed what that bought, which was one agent name on every node in the
graph and `recall(query="by_agent")` returning nothing for every name a model
tried.

So `remember` takes an optional `agent` — and the model is not the one who fills
it in. The harness knows who is calling and tells a hook: a `PreToolUse` hook on
`remember` (`hooks/vybelog-identity.sh`) sets `agent` to `<role>@<id>` whenever the
caller left it out. Inside a subagent the id is the one its parent was handed
back at spawn, and the role is what its parent called it: the Agent tool's
`description`, or the label a workflow gave it, folded to one spelling
(`Verify dispatch` and `verify:dispatch` are both `verify-dispatch`). In a main
session the name is `main@` and the start of the session id. A caller that names
itself is left alone, and a write that arrives with no name at all, because the
hook is not installed, falls back to the server's `--agent-name`.

The role is the description rather than the agent's type because the type is
not a role where it matters most. Of the first project's 220 subagents, 131 were
workflow agents, and every workflow agent's type is `workflow-subagent`; all 220
had a description, and they read as roles — `verify dispatch`,
`research:commerce`. So the orchestrator already says
what each agent is for, in a field it fills in anyway, and nothing has to be
added to a prompt to get a role. The type is the fallback.

`recall(query="by_agent")` matches the whole name, the id, the role, or the
role's leading words, each folded the same way, because those are what an asker
has: a parent holds the id of the subagent it spawned and the words it spawned
it with, and "what did the verifiers conclude" is every role that starts
`verify-`.

One dependency here is not a documented interface, and is treated accordingly.
The hook input carries the agent's id and type but not its description; that is
read from the file Claude Code keeps beside the session transcript
(`subagents/agent-<id>.meta.json`, one directory deeper for a workflow agent).
`03-operations.md` §4 says what was verified about it, what happens when it
moves, and how that is noticed.

**Nobody is told how to use it.** The practice — when to read, what to write, how
to hand work over — is in the server's `instructions`, which every main session
receives, and a `SubagentStart` hook (`hooks/vybelog-subagent-start.sh`) gives each
subagent the few lines it needs, since `SessionStart` does not fire for one. In
the first project 122 of the 168 subagents that used the graph had been told how
by their parent, by hand, in the prompt. What remains in a prompt is the one
thing that belongs there: the id being handed over.

**The project is in the URL, not the schema.** One graph serves every project on
the machine. A project registers `/mcp/<project>`
(`scripts/register-project.sh`), and the server reads the project back out of
each request's path: its writes are tagged (`Run.project`) and its listing reads
are limited to nodes its own runs produced. `recall` takes `all_projects` to look
across. The bare `/mcp` endpoint names no project: untagged writes, unscoped
reads. Reads that are handed an id (`node`, `history`, `evidence`,
`under_config`) are never scoped — an id is a handle that gets cited in code and
commit messages, and it has to resolve from wherever it is read.

A write through the bare `/mcp` is not left in no project silently. An agent of
another harness, configured with the machine-wide endpoint, once wrote its notes
where no project-scoped read could find them. Now a client that offers MCP roots
is placed in the project registered for the longest directory holding one of
them; any other client's write succeeds untagged, and the first line of its
result says so, naming `/mcp/<project>` and `vybelog tag-project`.
`--refuse-unscoped-writes` refuses such writes instead. Operations §3.7 has the
details.

**Time is the server's.** The server records when each node was written and
shows it on every read, so the instructions and `remember`'s description tell
agents to keep clock times out of node text; when `remember` sees one anyway,
its result quotes it and gives the server's time. A `watch` from a time ahead of
the server's clock is told so too.

**A round can keep its findings to itself.** `remember`, `link` and `recall` take
an optional `branch`. A write that names one lands on that Dolt branch, made from
`main` on first use; readers of `main` do not see it; `branch(action="merge")`
publishes it. This makes branching, diffing and merging the memory as a database
reachable from where the writes happen. Before it, the only branch
operations were in a test, and the live graph reached four thousand commits on
one branch.

**The graph is also the channel between a coordinator and an agent of another
harness.** `SendMessage` reaches only Claude Code sessions. A question and its
answer are knowledge, so they are written as nodes as before; what was missing
was delivery, and two reads supply it without storing a message, a task or a
queue: `recall(query="watch", since=<cursor>)` lists what was written since a
cursor (a Dolt commit), and `recall(query="await_answer", node_id, timeout_s)`
waits, bounded, for a question's answer. Operations §3.10 has the practice.

`recall` takes a `query` enum rather than being sixteen tools: the discipline
that keeps a handful of tools from becoming seventy-five.

Transport is streamable HTTP, never stdio, and that is architectural: a stdio
server is spawned per client and so cannot be the one shared long-lived
process. `/health` is a plain HTTP endpoint rather than a tool, because a tool
would cost context and readiness is not something a model needs to ask about.

Every response is bounded by a token budget and, when truncated, says so and
returns ids to drill into, because a model cannot read a reply and discard it.

**What `remember` writes, and what it does not.** `Claim`, `Caveat`, `Decision`,
`Question` and `Artifact`. Not `Measurement`, `Experiment` or `Run` — `Run` is
created automatically, and the other two were measured and declined.

The measurement, because the budget is the constraint and a number nobody
checks drifts. `tools/list` was 8,709 bytes at three tools:

| option | size | delta | verdict |
|---|---|---|---|
| baseline | 8,709 B | — | |
| `+ artifact` | 8,977 B | **+268 B (+3.1%), ~67 tokens** | **paid** |
| `+ artifact + measurement` | 9,210 B | +501 B (+5.8%), ~125 tokens | declined |
| `+ agent`, `branch`, `all_projects` arguments | 9,800 B | **+823 B (+9.2%), ~205 tokens** | **paid** |
| `+ branch` tool | 10,664 B | **+864 B (+8.8%), ~215 tokens** | **paid** |
| `+ void`, `agent` on `link`, one sentence on undoing | 11,064 B | **+400 B (+3.8%), ~100 tokens** | **paid** |
| `+` "the write time is recorded for you" on `remember` | 11,139 B | **+75 B (+0.7%), ~19 tokens** | **paid** |
| `+ watch`, `await_answer` reads, `timeout_s` | 11,607 B | **+468 B (+4.2%), ~117 tokens** | **paid** |

The last three rows are what real use cost, and each bought back a defect
rather than a feature: every write attributed to one name, every read crossing
projects, Dolt's branches unreachable, and an edge asserted by mistake
permanent (§1.6).

`branch` is the fourth tool, and an added tool has to be justified in these
terms. The merge could have been a CLI command only (`vybelog branch merge`
exists). It is a tool because the orchestrator that should run it works in a
sandboxed shell that cannot reach the database on loopback, so a CLI-only merge
would not be run, and findings stranded on an unmerged branch are worse than no
branches. Folding it into `link` as a mode was rejected: it would have kept the
count at three by making one schema describe two unrelated verbs.

One premise has also moved. Claude Code now loads MCP tool
schemas on demand rather than holding them in every session's context: in the
first project's transcripts every one of the 184 agents that used the graph
fetched the schemas first. The cost is therefore paid per agent that uses the
tools, not per session — still worth keeping small, and still asserted in
`tests/tool_budget.rs`, but no longer a standing tax.

`artifact` is worth 67 tokens because it closes a hole rather than adding a
feature. `derived-from` is one of the edges, and before this its only
legal destinations — `Artifact` and `Measurement` — were both unwritable over
MCP, so `link` could never assert it against anything a model had created.
`recall(query="evidence")`, one of the seven questions of §5, returned
nothing for any MCP-written claim. It also fits the existing shape exactly:
`text` is the path or SHA, and one optional `artifact_kind` covers the
`commit`/`trace`/`log`/`fixture` set. A model can now cite the commit its
finding came from: commit messages, which were the agents' actual working
channel, become reachable.

`measurement` was declined on the surface it produced, not only the 233 extra
bytes. `text` is required on `remember`, and a measurement has no text — writing
one meant supplying a dummy string. Making `text` optional to fix that changes
the schema for *every* kind and invites a model to omit it on a claim, where it
is the entire content. Meanwhile the strength question is already answerable:
`Claim` carries `n`, `metric`, `value`, `sigma` and `method` inline, which is
which is exactly why they are there. Separate `Measurement` nodes matter when several
claims share one reading or an `Experiment` yields it — both of which arrive
through `vybelog seed` or the library, where no schema is paid per request.

`Experiment` is unwritable over MCP for the same reason and is reachable through
the library, which the acceptance tests exercise.

### 4.2 CLI — `vybelog`

For humans and hooks, where MCP would be absurd.

```
vybelog seed          derive Claims/Decisions/Artifacts from git commit messages
vybelog context       a bounded briefing of what is unresolved (this is what the hook calls)
vybelog project-name  the project a directory maps to, so hooks and endpoints agree
vybelog branch        list branches, or merge one into main
vybelog tag-project   place nodes written before projects existed, or in no project
vybelog watch         print each node as it is written, one line each, for a Monitor
vybelog migrate       create the database and apply the schema, upgrading an older one
vybelog schema        print the generated DDL
vybelog owed          the owed register: list, show, counts, add, take, wait, done, close,
                      replace, undo, import a Markdown register, export one (docs/07)
```

### 4.3 Library

`vybelog-graph` is an ordinary Rust crate. `GraphStore` exposes the typed writers
and the seven queries; `vybelog-core` exposes the vocabulary and the endpoint rules.

---

## 5. The seven questions

The questions a memory for agents has to answer. All are implemented in
[`queries.rs`](../crates/vybelog-graph/src/queries.rs) and asserted in
[`tests/acceptance.rs`](../crates/vybelog-graph/tests/acceptance.rs) against a
reconstruction of the incident the demo replays (docs/05 §3).

| question | method | notes |
|---|---|---|
| What do we currently believe about X? | `believe_about` | active claims **and decisions, and open questions**, containing every word of the subject, newest first; reads the `*_effective` views, so superseded beliefs cannot leak in |
| What did we believe before, and why did it change? | `history_of` | recursive CTE over `supersedes`/`retracts` **in both directions** from the node, returning the reason; works for decisions as well as claims |
| What evidence supports this, and how strong? | `evidence_for` | `measured-by` + `derived-from`; strength is columns on the claim |
| What is contradicted but unresolved? | `open_contradictions` | one hop over the `open_contradiction` view |
| Every active claim with n < 5 | `weak_claims` | claims with no `n` are included — unquantified is weaker, not stronger; newest first among equals |
| What holds under config C / what does not carry across? | `holds_under`, `config_divergence` | divergence flags contradictions whose sides sit under different configs |
| What did the other agent conclude while I was busy? | `concluded_by` | walks `Claim → Run → Agent`; `since` filters on the Run's own `started`. Reachable from MCP because provenance is written automatically (§4.1) |

Plus one that is not among the seven but that the others depend on:

| read | method | notes |
|---|---|---|
| Show me node X and everything touching it | `neighbourhood` / `recall(query="node")` | the drill-down. Every capped read reports the ids it withheld; without a query that accepts one, those ids would name things the reader is told about and cannot look at, making the cap a dead end rather than a tier. Reads `graph_edge`, so `under-config` appears too. The node comes first with its facts — lifecycle status, a decision's rationale, a claim's confidence, who last wrote it — and the edge that retired it is listed before any other, so a reader following a citation learns the node is superseded even on a tight budget. |
| What is still an open question? | `open_questions` | newest first; used by the session briefing |
| What was written since I last looked? | `watch` / `recall(query="watch")`, `vybelog watch` | the `produced-by` edges added between a cursor commit and the head, oldest first, one bounded line each, and the next cursor; scoped by the writing run's project. Operations §3.10 |
| Has my question been answered yet? | `answers_to`, polled by `recall(query="await_answer")` | standing answers (claims or decisions, edge not voided), newest first; the MCP read waits up to `timeout_s` (≤ 50, under the 60 s a Claude Code client allows a call; longer is another call) and holds no transaction while it does |
| Which measurements rest on a small sample? | `thin_measurements` | `weak_claims` narrowed to claims that state a metric and a value; used by the session briefing. `n` is a sample size only where something was measured |

Four of these changed after a month of use, each against an observation:
`believe` searched claim text only, so decisions — the unit the first project
actually handed work around with — were reachable by id alone; it ordered by `n`,
which surfaced the same rows for good; `history` walked only backwards, so it
answered "nothing has displaced that node" for a node that had been displaced;
and every reply's size was estimated without `method`, so one capped read in nine
overran its cap and lost the note naming what it had withheld. Row sizes are now
measured from the rendering, and the note is laid out before the rows.

---

## 6. What the schema deliberately cannot do

- It cannot delete anything. There is no delete path, and the only `UPDATE` a
  write path makes is closing a `Run`. A mistaken edge is voided (§1.6): a
  further row, never a removal. (`vybelog tag-project` also sets
  `Run.project`, once, on runs written before projects existed; it is a
  migration a person runs, not something a tool can reach.)
- It cannot express "is currently connected to". Access control (*may talk to*),
  observation (*did talk to*) and desired state (*should be talking to*) are kept apart;
  only the middle one is durable, and the other two belong to the supervisor —
  which ships with Claude Code and is not built here.
- It cannot hold a priority, an assignee, an inbox, a read receipt, or a queue
  that something consumes. Those are non-goals; a message is
  coordination, not knowledge. What it does hold is the *record* of
  coordination, found by structure rather than by text search
  (`06-coordination-and-resume.md` §3): a **track** is the `track` column of the
  Runs that wrote its notes (and `mark` says the part a note plays: `brief`,
  `handoff`, `close`, ...), with no new node or edge type. A track's only status,
  open or closed, is derived: closed when the newest standing `brief` or `close`
  is a `close`. The current brief and handoff are the newest standing ones, kept
  single by `supersedes` edges the server writes. Nothing is assigned, ordered or
  acknowledged by it.
- It holds one assignment and one dependency, and no others: a track's brief
  **takes** an owed item, and an owed item **waits on** a question or another
  item (`07-owed-register.md` §10). Both are edges,
  asserted and voided like any; neither is ever set by the store. Taken,
  returned and waiting are derived when an item is read, and nothing acts on
  them: no track is made to take an item, closing a track writes nothing, and a
  wait blocks nothing. An owed item's `OW-<n>` is a name in a table of its own
  (`register_id`), not its identity, and is given on `main` only.

---

## 7. The tests, and where each one lives

Where each guarantee is tested.

| Guarantee | Where | Status |
|---|---|---|
| Concurrent writers | `vybelog-graph/tests/constraints.rs::concurrent_writers_all_land`, `::concurrent_rediscovery_is_not_an_error` | passing |
| Crash-restart losing nothing | `constraints.rs::a_restart_loses_nothing` | passing |
| Graph connectivity invariant | `vybelog-core/src/lib.rs::every_node_type_is_reachable`, `::connectivity_matches_the_documented_table` | passing |
| `under-config` rejection | `constraints.rs::under_config_is_mandatory`, `::under_config_is_mandatory_for_experiments`, `::under_config_cannot_be_written_as_an_edge` | passing |
| Named-lock contention | `vybelog-lock/tests/named_contention.rs` | passing |
| Blocking-wait timeout | `vybelog-lock/tests/policy_wait.rs` | passing |
| Stale-holder detection via pid + start time | `vybelog-lock/tests/stale_holder.rs`, `tests/proc_stat_parsing.rs` | passing |
| Two agents not corrupting each other | `vybelog-graph/tests/versioning.rs::two_agents_on_two_branches_both_survive_the_merge`, and through the pooled write path in `tests/branches.rs` | passing — see note |

**Note on "two agents in two worktrees".** §3.5's worktree isolation ships with
Claude Code (`EnterWorktree`, automatic `git worktree lock`, stale-lock sweeping),
so testing it here would be testing git and the harness rather than this code.
The equivalent property *for the memory* is tested instead: two agents on two Dolt
branches write without seeing each other, and both findings survive the merge.
That is the same guarantee one layer up, and it is the layer this project owns.

`tests/usage.rs`, `tests/branches.rs` and `tests/upgrade.rs` were added after
the first project had used the graph for a month. Each test there names the
observation it guards against: search across node kinds, word matching,
newest-first order, project scoping, two-way history, a node stating its own
status, thin evidence limited to measurements, open questions, an unbounded
`method`, a round's branch staying private until merged, and an older database
being upgraded in place.

Beyond the required list, the suite also covers: endpoint constraints rejected by
the database via raw SQL, endpoint types being unforgeable, `caveated-by` requiring
a caveat destination, lifecycle edges requiring a reason, self-loop rejection,
`Run` immutability once ended, content-address convergence, configuration-scoped
identity, bounded reads reporting what they withheld, `LIKE` wildcard escaping,
schema-generation completeness, and the commit parser refusing to mistake prose
for trailers.

Run it all with a live Dolt server:

```sh
./scripts/dolt-bootstrap.sh start
cargo test --all-features
```
