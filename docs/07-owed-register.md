# The owed register: owed work kept in the graph

*Owed work* is what a step leaves behind that no running step will do: a gap it found, a stopgap it accepted to
save cost, a follow-up it could not reach. Kept in a hand-edited Markdown register, it fails in known ways: the
file grows too big to read, so agents grep it; an item's status is prose at the end of a cell; ids are numbered by
hand, and get duplicated and guessed; every change is a worktree, a commit and a merge; an item taken by a step
that ends without doing it is lost; stopgaps' triggers are prose nothing acts on; and the file's sections are
really states.

This document puts the register in the graph in the least-breaking form that still gives the two coordination
relations it needs a structure of their own: one table, no new node type, two new edge types (`takes` and
`waits-on`), one widened endpoint rule, every state derived, and git read for whether a discharge is pushed.
Section 1 says where each requirement lives. Sections 2 to 9 are the schema, the ids, the tool surface, the states
and their queries, the trailers, where items are shown, the importer and the exporter. Section 10 states which
design commitments bend.

Figures below were measured on a copy of a working graph unless they say *estimate*: 17,634 nodes, 18,214 edges,
4,484 claims, 2,183 decisions, 7,361 runs, 305 briefs and 166 tracks, served by a private Dolt.

---

## 1. Where each thing lives

The test is docs/06 §1's: *if the machine reboots and the supervisor is lost, have you lost knowledge?* An owed
item is knowledge: it outlives every process and the next agent cannot rederive it. Whether its discharge is
pushed is truth, owned by git. The register file is input once, and output after that.

| Requirement | Lives in | Stored | Derived at read time from |
|---|---|---|---|
| 1 an item: what, sources, areas, trigger | graph | a `Claim` (kind `finding`) under a configuration; `derived-from` edges to its sources | |
| 1 its id `OW-<n>` | graph, a table of its own (§2, §3) | `(project, prefix, n, node id)` | |
| 2 its state | nothing stored | | edges into and out of the item, the tracks' open or closed state, the questions it waits on, git |
| 2 *on a track*, *returned* | graph | a `takes` edge from a track's brief | whether that track is open, and whether the edge stands |
| 2 *waiting* | graph | `waits-on` edges from the item | whether each target is resolved |
| 2 *done*, pushed or not | graph; git | the discharging claim and its `supersedes` edge | git (`rev-list` of the upstream, as push entries) |
| 3 discharge, take, close | existing writes, with links | | |
| 3 the commit trailer | git, then the graph by the post-commit hook | the discharging claim | |
| 4 bounded reads | a `recall` query, the CLI | nothing | |
| 5 resume, briefings | reads | nothing | |
| 6 the CLI | `vybelog owed` | | |
| 7 import | the file, read once | items, discharges, ids, edges | |
| 8 export | a file, generated | nothing in the graph | |

**An owed item is a claim**, because it is a finding: *this gap exists, in these repositories, until this
condition*. That lets most states be read from edges that already mean the right thing: a claim that *supersedes*
the item records that it was done, a decision that *retracts* or *supersedes* it records that it was closed without
a build, and a later owed item that *supersedes* it replaced it. The configuration it holds under is its scope (its
areas and its trigger), as a push entry's configuration names its repository and commit (docs/06 §7.2).

**Two relations get edges of their own**, because no existing edge means them: a track *takes* an item, and an item
*waits on* a question or another item. These are the assignment and the dependency that docs/01 §6 says the graph
cannot hold; §10 states the bend, and why edges were chosen over text and configuration.
The model goes from thirteen edges to fifteen. No node type is added: tracks stay what docs/06 made them, the
`track` and `mark` columns of `Run`, and a taking starts at the track's brief.

---

## 2. Schema

One table, three regenerated constraints, generated from the vocabulary like every other rule.

### 2.1 `register_id`, an owed item's human id

A row says *in project P, OW-n is node X*. It has no timestamp and no author: the claim's `produced-by` edge says
who recorded it and when, as for every node. It is general over a prefix so that a second register needs a
value, not a table; `ck_register_id_prefix` is generated from a new `Register` enum in `vybelog-core`, as
`ck_run_mark` is from `RunMark`, and allows only `OW` on a `Claim`.

```sql
-- in `tables()`; new, so no entry in `upgrades()`
CREATE TABLE IF NOT EXISTS `register_id` (
  project VARCHAR(64) NOT NULL,
  prefix  VARCHAR(4)  NOT NULL,
  n       INT UNSIGNED NOT NULL,
  node_id VARCHAR(24) NOT NULL,
  ntype   VARCHAR(16) NOT NULL,
  PRIMARY KEY (project, prefix, n),
  -- One node has one id in a register of a project; recording it again returns that id.
  UNIQUE KEY uk_register_id_node (node_id, project, prefix),
  -- The node's declared type is truthful, as on every attribute table (docs/01 §1.1).
  CONSTRAINT fk_register_id_node FOREIGN KEY (node_id, ntype) REFERENCES `node` (id, ntype),
  CONSTRAINT ck_register_id_n CHECK (n > 0),
  -- Generated from `Register::ALL`: (prefix, the node type its items are).
  CONSTRAINT ck_register_id_prefix CHECK ((prefix = 'OW' AND ntype = 'Claim'))
) ENGINE=InnoDB;
```

The primary key is the id itself, so two writers that take the same number conflict on one row, which Dolt detects
(§3). `project` is not nullable: an owed write that names no project is refused (§3.4).

### 2.2 `RULES`: two edges added, one widened

```rust
EndpointRule { edge: Takes,   src: &[Decision], dst: &[Claim],           requires_reason: false, voidable: true, .. },
EndpointRule { edge: WaitsOn, src: &[Claim],    dst: &[Claim, Question], requires_reason: false, voidable: true, .. },
// derived-from: dst gains Claim, Decision and Question
EndpointRule { edge: DerivedFrom, src: &[Claim],
               dst: &[Artifact, Measurement, Claim, Decision, Question], .. },
```

`Takes` and `WaitsOn` go after `Tests` in `EdgeType` and `RULES` (whose order must agree), both stored as rows and
both voidable. The generated constraints on `edge` and `edge_void` change as follows, each accepting everything it
accepted before:

```sql
CONSTRAINT ck_edge_etype CHECK (etype IN ('supersedes', 'retracts', 'contradicts', 'caveated-by', 'measured-by',
  'derived-from', 'yields', 'answers', 'supports', 'tests', 'takes', 'waits-on', 'produced-by', 'ran-as')),
CONSTRAINT ck_edge_endpoints CHECK (
    ...
    OR (etype = 'derived-from' AND src_type IN ('Claim')
          AND dst_type IN ('Artifact', 'Measurement', 'Claim', 'Decision', 'Question') AND dst_claim_kind IS NULL)
    ...
    OR (etype = 'takes' AND src_type IN ('Decision') AND dst_type IN ('Claim') AND dst_claim_kind IS NULL)
    OR (etype = 'waits-on' AND src_type IN ('Claim') AND dst_type IN ('Claim', 'Question') AND dst_claim_kind IS NULL)
    ...
),
-- on edge_void:
CONSTRAINT ck_edge_void_etype CHECK (etype IN ('supersedes', 'retracts', 'contradicts', 'caveated-by',
  'measured-by', 'derived-from', 'yields', 'answers', 'supports', 'tests', 'takes', 'waits-on'))
```

**The upgrade.** `ck_edge_endpoints` is already replaced by the existing upgrade *edge's endpoint rules match RULES*,
which compares the constraint whole. `ck_edge_etype` and `ck_edge_void_etype` get two upgrades of the same shape
(*edge's types match EdgeType*, *edge_void's types match the voidable edges*), each one `ALTER TABLE ... DROP CHECK
..., ADD CONSTRAINT ...` statement with its own probe, so a crash between them is finished by the next start, as
`run.mark` was. A new database gets all three from `tables()`.

**What the database cannot check, and the server does.** The rules type endpoints, not roles: the database accepts a
`takes` from any decision to any claim, and a `waits-on` from any claim. The server refuses a `takes` whose source is
not a brief (its `Run.mark`) or whose destination is not an owed item (`register_id`), and a `waits-on` whose source
is not an owed item, each with a line saying why. These are the checks a push entry's write already makes in code.

Nothing else changes: no view, no column on any existing table. The state queries live in a module of their own
(`graph/owed.rs`), not in views, so that `schema.rs` gains only the table and the constraints. The generated DDL is checked in to
`docs/generated/schema.sql` through the snapshot test, as every schema change is.

---

## 3. Ids, and how they are allocated

### 3.1 The scheme

`OW-<n>`, `n` a positive integer: unique in the project, never reused, and the next free number when it is
written. It is an identifier, not a status, and it is **not** the node's id: the item is the claim `clm-...`
(a content hash, as always), and `OW-<n>` is the name the register gives it. Both resolve.

Its text does not contain its number. The content hash is computed before a number exists, and recording the same
finding again in the same project (same text, same scope) is the same claim, so it gets the id it already has,
which is how rediscovery converges everywhere else in the graph (docs/01 §3).

### 3.2 Allocation

In the write's own transaction, after the claim is written:

```sql
SELECT n FROM register_id WHERE project = ? AND prefix = 'OW' AND node_id = ?;   -- recorded before: that id
INSERT INTO register_id (project, prefix, n, node_id, ntype)
  SELECT ?, 'OW', COALESCE(MAX(n), 0) + 1, ?, 'Claim' FROM register_id WHERE project = ? AND prefix = 'OW';
```

Every write transaction is a Dolt commit (`@@dolt_transaction_commit`). Two writers that read the same maximum
insert two different rows with one primary key. **Measured** on a private Dolt with two clients, each holding its
transaction open for two seconds: the second `COMMIT` fails with error 1213 (SQLSTATE 40001, *serialization
failure: this transaction conflicts with a committed transaction from another client*), and the table holds the
first writer's row only. The store retries such a transaction up to five times, with a short random wait, and
the retry reads the new maximum: two writers get two consecutive ids. Two writers recording **the same** item at
once write identical rows, which Dolt merges without conflict: **measured**, one row, one id. A test runs both cases
through the store.

**Never reused.** No row of `register_id` is ever deleted or changed, so `MAX(n) + 1` never returns to a number
used before, and never fills a gap below the maximum (the imported file has 14 gaps, which stay gaps). An item
that is closed, replaced or recorded by mistake keeps its number.

### 3.3 Branches

**Measured:** two Dolt branches that each allocate the next number for different items merge into a conflict on
that row; `DOLT_MERGE` rolls back, and with it every other row the branch would have published. A sequence cannot
merge the way content hashes do. So an owed item is recorded on `main` only: `remember(kind="owed",
branch=...)` and an import on a branch are refused, saying why. Everything else about an item is an ordinary node
or edge and works on a branch: a round can take, discharge, close or make an item wait on its branch and publish it
with `branch(action="merge")`.

### 3.4 Projects, and resolving an id

Ids are per project, so recording an item needs one: a write through the bare `/mcp` endpoint, or a CLI call that
resolves no project, is refused with a line naming `/mcp/<project>` (docs/01 §4.1). Reads resolve `OW-<n>` in the
caller's project; with no project, in the one project that has it, or they list the candidates. The qualified
form `<project>:OW-<n>` resolves anywhere. Wherever a node id is accepted, `OW-<n>` is too: `recall(query="node")`,
`history`, `evidence`, `link`'s `from` and `to`, `remember`'s `links`, and the lifecycle trailers. Every read that
shows an item's claim shows its `OW-<n>` beside it.

---

## 4. The tool surface

### 4.1 MCP: one `remember` kind, one `recall` query, two edges

**Measured before:** `tools/list` is **16,200 bytes** against a ceiling of 16,290 (`tests/tool_budget.rs`: the
base 11,800 plus the five named shares), 90 bytes free. No new tool and no new parameter is added, and the ceiling is
raised for what follows.

| Addition | Wire text, as shipped |
|---|---|
| `remember` kind `owed` | "Owed work no running step will do: `config_values` areas (repos), optional trigger. Returns OW-<n>." |
| `recall` query `owed` | "Owed items by `subject` (words; open, waiting, done, closed, replaced, counts) and `track`; `node_id` OW-<n> in full." |
| edge `takes`, in `remember`'s and `link`'s edge lists | "Decision -> Claim. A brief takes owed work." |
| edge `waits-on`, likewise | "Claim -> Claim/Question. Owed work waits on it." |
| edge `derived-from`, wider | "Claim -> Artifact/Measurement/Claim/Decision/Question. Computed from it." |
| `recall`'s "fifteen reads" becomes "sixteen" | |

**Measured after: 16,954 bytes** (16,200 before), 17,034 on the wire. The estimate was about 16,905; the first
wording measured 17,057, and the descriptions were shortened to what each must say. `tests/tool_budget.rs` asserts
the register's line, `("O owed register", 750)`, measured at 741 by removing the additions (and restoring
`derived-from`'s old description), so the ceiling is 17,040. The server's `instructions`, which are not counted, gain about 450 characters:

> Owed work, a gap or stopgap that no running step will do, is recorded with remember(kind="owed"), which returns
> its id OW-<n>; an OW id works wherever a node id does. A claim that supersedes it records it done (name the
> commit in config_values repo and commit), a decision that retracts it closes it, and a new owed item that
> supersedes it replaces it. A track's brief takes an item with a `takes` link; an item waits on a question or
> another item with a `waits-on` link. Void a link to undo it.

**Every write is an existing call with a link.**

| What | Call |
|---|---|
| record | `remember(kind="owed", text, config_values={areas, trigger}, links=[{derived-from, to: source}, {waits-on, to: qst-... or OW-m}])`; returns `OW-<n>  clm-...` |
| take | `link(takes, from: the track's brief, to: "OW-12")`, or `remember(kind="brief", ..., links=[{takes, to: "OW-12"}])` at a brief or rebrief |
| wait | `link(waits-on, from: "OW-12", to: qst-... or "OW-11")`; waiting on the user is waiting on a question put to the user |
| done | `remember(kind="claim", text, config_values={repo, branch, commit}, links=[{supersedes, to: "OW-12", reason}])`, or `link(supersedes, from: an existing claim, to: "OW-12", reason)` |
| done, by a handoff | `remember(kind="handoff", ..., links=[{supersedes, to: "OW-12", reason}])` (§6.3) |
| closed without a build | `remember(kind="decision", text, rationale, links=[{retracts, to: "OW-12", reason}])`, or `link(retracts, from: dec-..., ...)` |
| replaced (merged or split) | `remember(kind="owed", ..., links=[{supersedes, to: "OW-12", reason}])`: one new item superseding several merges them, several superseding one split it |
| undo any of them | `link(..., void=true, reason)`, as any edge (docs/01 §1.6); untaking is voiding the `takes` |

`recall(query="owed")` reads (§5.4, §7): with no `subject`, the project's open items; `subject` words filter the
text, areas and trigger, and the state words `open`, `waiting`, `taken`, `returned`, `done`, `unpushed`,
`closed`, `replaced`, `all` and `counts` choose states; `track` gives the items that track takes, the ones it
recorded, and the open ones matching its areas; `node_id` (`OW-<n>`) gives one item in full, as
`recall(query="node")` does.

### 4.2 The CLI

For the coordinator and for people, and for agents whose sandbox reaches the database:

```
vybelog owed list    [--state S] [--track T] [--area A] [--text WORDS] [--max-tokens N]
vybelog owed show    OW-n                     the item, its state, its history, what cites it
vybelog owed counts                           one line per state
vybelog owed add     "text" --area A... [--trigger T] [--waits ID...] [--source ID...]
vybelog owed take    OW-n... --track T        `takes` edges from T's current brief
vybelog owed wait    OW-n --on qst-...|OW-m   a `waits-on` edge
vybelog owed wait    OW-n --ask "question for the user"    the question and the edge, in one transaction
vybelog owed done    OW-n [--repo PATH --commit SHA] [--claim clm-...] "note"
vybelog owed close   OW-n --reason "..."      a decision that retracts it
vybelog owed replace OW-n... --by OW-m... --reason "..."
vybelog owed undo    OW-n --edge takes|waits-on|discharge --reason "..."    voids that edge
vybelog owed import  FILE [--dry-run] [--project P] [--areas-from DIR] [--areas A,B] [--unclassified open]
vybelog owed export  [--markdown] [--state S] > FILE
```

`--project` defaults to the project the working directory maps to (`vybelog project-name`).

---

## 5. States: what derives each, and what it costs

### 5.1 The states

Nothing is stored. Each read derives every state from the rows below, in this order; the first that applies is the
item's state, and the others that also apply are shown beside it.

| State | Derived from |
|---|---|
| **replaced** | an unvoided `supersedes` edge into the item from another owed item. Names the items that replaced it and the reason. |
| **closed without a build** | an unvoided `retracts` or `supersedes` from a `Decision`, or a `retracts` from a claim. Names the decision and its reason. |
| **done** | an unvoided `supersedes` from a claim that is not an owed item. Names the claim, and the commit when its configuration has `repo` and `commit` (or it is `derived-from` a commit artifact); *pushed* or *not pushed* is read from git at read time (§5.2). |
| **waiting** | an unvoided `waits-on` edge from the item to a target not yet resolved: a question still open (no standing answer), or an owed item that is not done, closed or replaced. Names what it waits on. |
| **on a track** | an unvoided `takes` edge into the item from a brief of a track that is open. Names the track. |
| **returned** | a `takes` edge from a brief of a track that is now closed, or a `takes` that was voided: shown as **open**, naming the newest such track as the one that let it go. |
| **open** | none of the above. |

A `takes` from any brief of the track counts, the current one or one it superseded: a rebrief does not drop what the
track took, and a track lets an item go by voiding the edge or by closing. When several discharges stand (done
twice, or done and then closed), the newest decides and the reads say how many others stand. Voiding the edge that
discharged an item reopens it, and `show` and `history` keep the discharge with `VOIDED <when> by <who>: <why>`
under it, as for any edge. Nothing is written when a track closes: an item it held becomes *returned* because of
what the reads find.

Imported items carry what the file said in their configuration (§8.4). An item the file put on a track that is not a
track in the graph shows as returned, naming it; one the file says is taken shows as open, *taken in the register
by ...*, until a brief takes it.

### 5.2 The queries, and their cost at the live graph's size

Measured on a Dolt branch of the copy holding 1,228 synthetic items: 600 superseded by claims,
30 retracted by decisions, 20 superseded by other items. Figures are the best of three, through the `dolt` client,
whose own start costs 24 ms of each; each read is one round trip.

| Read | Query | Time | Less the client |
|---|---|---|---|
| displacements of every item of a project | `register_id` ⋈ `claim` ⟕ (unvoided `supersedes`/`retracts` edges, ⟕ `edge_void`, ⟕ `register_id` for an owed source) | 37 ms for 1,228 rows | 13 ms |
| counts by state | the same, grouped | 34 ms | 10 ms |
| open items whose text matches | the same, `LIKE`, first 21 | 35 ms | 11 ms |
| one item by id | `register_id` ⋈ `claim` on the primary key | 23 ms | under 1 ms |
| the next id | `MAX(n)` on the primary key | 20 ms | under 1 ms |
| items citing an id in their text | `LIKE '%OW-64 %'` over the items | 26 ms | 2 ms |

The `takes` and `waits-on` edges of a project's items are read like the displacements, from `edge` by its index,
joined to the brief's run for its track and to the open-track list `resume` already reads, and to
`question_effective` for the questions waited on. **Measured** with a real register of 1,228 items imported: a whole
`recall(query="owed")` over MCP takes 0.16 s, counts 0.16 s, one item 0.08 s, a track's list 0.51 s.

**Git.** Whether a done item's commit is on its upstream is read as push entries read it (docs/06 §7.3), but once
per repository: one `git rev-list <branch>@{upstream}` builds the set of pushed commits, and each done item's
commit is looked up in it. **Measured** on a working repository, read only: `rev-list` of 1,710
commits in 3 ms; one `merge-base --is-ancestor` in 1.5 ms. Bound: two seconds per repository, five in all; an item
whose repository cannot be read is *pushed: unknown*, with why; the reply says remote-tracking refs are as fresh as
the last fetch or push from this machine. Only reads that ask (`done`, `unpushed`, `show`, export) run git; lists
of open items and counts never do.

### 5.3 Taking an item

A brief takes an item with a `takes` link, written with the brief (`remember(kind="brief", links=...)`) or later
(`link`, `vybelog owed take`). The server checks each: a source that is not a brief or a destination that is not
an owed item is refused; an item already done, closed, replaced or on another open track is accepted with a line
saying so. The CLI's `take` links from the track's current brief, so taking an item does not rewrite the brief.

### 5.4 Bounded reads

Every list is one line per item, at most 160 characters: `OW-12 [open, returned by t] the item's first words...
(areas a, b; trigger ...)`, newest first within a state. `Bounded::fit` caps it at the budget (default 1,500
tokens, about 40 lines), and the reply ends with the count withheld and the ids to read them by. `counts` is one
line per state. `show` (and `recall(query="node", node_id="OW-12")`) gives the item in full: its text, scope and
sources; its state and every edge that bears on it, voided ones marked; the tracks that took it; what it waits on
and what waits on it; and what cites it, which is the edges into it plus, bounded at ten, the briefs, handoffs and
other items whose text names `OW-<n>`, with how many more. A read cut by its budget says so and names the ids
withheld, as every read does.

---

## 6. Trailers, and what the hook does with each

### 6.1 The keys

Added to the vocabulary of `03-operations.md` §5, read by the same parser in strict mode (only explicit trailers,
never the subject line):

| Trailer | Value | Effect |
|---|---|---|
| `Owed-Done:` | one or more `OW-<n>`, separated by commas or spaces | Each item is discharged by this commit (§6.2). Repeatable. |
| `Owed:` | text | Records a new item from this commit. Every following `Owed-*` applies to it until the next `Owed:`. |
| `Owed-area:` | a name | An area of the open `Owed:` item. Repeatable. |
| `Owed-trigger:` | text | Its trigger or condition ("with the next generator change"). |
| `Owed-waits:` | ids | `waits-on` edges from it, to questions or owed items. |

The second group is how a stopgap accepted in a commit is recorded at the moment it is accepted, with its trigger,
so that a stopgap is never accepted without saying when it must be dealt with.

### 6.2 What the hook does

The post-commit hook is unchanged: it runs `vybelog seed --limit 1 --project-dir ...`, without `--infer`, and fails
open, as every hook does. `seed` does the rest:

- **`Owed-Done: OW-12`.** The id resolves in the commit's project. Seed writes, in one transaction: the commit's
  `Artifact` (it already does for claims); a claim *"OW-12 done in <repo> <short sha>: <subject>"* under the
  configuration `{repo: <absolute path>, branch: <branch at HEAD>, commit: <sha>}`, `derived-from` the artifact;
  and a `supersedes` edge from that claim to the item, reason *"Owed-Done trailer of commit <sha>"*. Re-seeding
  the same commit writes the same rows, which is nothing.
- **An unknown id** (no such item in the project, a malformed id, or no project) is **reported, not recorded**: it
  is listed under `assertions skipped` with why, as a lifecycle trailer naming a missing node is now, and seed
  writes nothing for it.
- **An item already done, closed or replaced** is discharged again, and the read shows the newest discharge and
  counts the others; seed's output says it was already discharged.
- **`Owed:`** records the item, allocates its id (§3.2) and prints it in seed's output; the commit cannot carry an
  id that did not exist when it was made. A `waits-on` target that does not exist is reported and not linked. A
  commit on any git branch records it: §3.3's restriction is on Dolt branches of the graph, not git branches.

### 6.3 Discharge by a handoff

A handoff discharges items with `supersedes` links, each with its reason, written with the handoff:
`remember(kind="handoff", ..., links=[{edge: "supersedes", to: "OW-12", reason: "done in this step: ..."}])`. Its
configuration names the repository and commit when it has them, and the done state then reads git for them. The next
handoff superseding this one does not reopen the items: an item is displaced by an unvoided edge, whatever later
displaced the node the edge comes from, exactly as the status views treat any supersession. The result line of the
handoff lists the items it discharged, so a mistaken one is seen at once and voided.

---

## 7. Where items are shown, and the bounds

**The line format, everywhere outside the owed reads themselves:** the id, the state, and the call that
reads it, with no shortened text:

```
[OW-12 open] recall(query="node", node_id="OW-12")
[OW-40 taken by this track] recall(query="node", node_id="OW-40")
[OW-41 waiting on OW-11, area crate-b] recall(query="node", node_id="OW-41")
```

About 50 to 75 characters a line, against about 600 for an imported item in full (71 of the file's rows exceed
1,500 characters, and its longest status cell alone is 6,375).

**`believe`** includes the owed items that match its subject, in that format, after the beliefs. They use at most a
third of the reply's budget, about 30 lines of 1,500 tokens; any more are counted on one line, *"and 42 more owed
items match: recall(query="owed", subject=...)"*. The beliefs keep the other two thirds. Owed items are searched
like claims (every word of the subject in the text), and only open, waiting, taken and returned ones are listed:
done, closed and replaced items are superseded claims, which `believe` never lists. The register's own discharges
(claims under the configuration `owed done`, written by the importer, `vybelog owed done` and the `Owed-Done`
trailer) are bookkeeping and are left out of `believe`'s rows too, as owed items and discharges are left out of
`weak`, which they would otherwise head for having no sample size.

**`resume(track)`** gains a part, *owed*, after the questions, in the same format: first every item the track takes
(the track's work), then the open items whose areas match the track's, newest first, then a count of the rest. Its
share is 200 tokens of the 4,000, about 13 lines, taken from the handoff (900 to 800) and the questions (600 to
500); a part that needs less hands the rest on, and items that do not fit are counted with the `recall` to list
them, as every part does.

**Matching a track's areas.** An item's areas are its `areas`, plus any known area name its trigger mentions. A
track's areas are a line `areas: a, b` in its brief's `## scope` section when there is one; otherwise every known
area name its brief mentions as a whole word. The known area names are the project's items' areas, read with the
items. So a brief that names repository X is shown the open items that touch X, and not those that touch only Y,
as a test checks. Each line names the area that matched.

**The subagent briefing** (`SubagentStart`) is static text: when a subagent starts, its description is not yet on
disk, so the hook cannot know its track (`hook.rs`). It gains one clause, about ten tokens:
*"resume lists the owed items for your track"*. The items reach a subagent through `resume`, which the briefing
already tells it to call first.

**The session-start briefing** (`vybelog context`) gains one line of counts and never runs git: *"owed: 591 open
(73 returned), 28 waiting, 6 taken in the register, 513 done, 10 closed: recall(query="owed")"*. It is left out
when the project has no items.

---

## 8. Importing a register file

### 8.1 What the importer knows

The file's format, and nothing of any project. It takes the file's path as an argument. The format it reads:

- A section is a line `## <n>. <title>`; its rows are a table whose header row starts `| Id |` and names its
  columns, or a list whose items start `- OW-<n>,`.
- A row is a table line whose first cell is `OW-<n>`. Cells split on `|` **outside** backtick code spans (one row of
  the file has pipes inside a code span; split naively it has eight cells under a four-column header).
- Columns are read by their header's name: `Id`, `What` (the item's text), `Source` (where it came from), `Track`
  (where it was put and what became of it), `Repos` (its areas, then status prose after the first `;`), `Needs`
  (ids it waits on), `Unblocks` (what it unblocks, kept in the text). An unknown column is kept in the text.

### 8.2 The rules

**A section's heading sets the default**, read from its words:

| Heading says | Default |
|---|---|
| "closed" | closed without a build; the reason is the list item's text |
| "waiting on" | waiting on the user: a question to the user, and a `waits-on` edge to it (§8.4) |
| "unverified" or "live answer" | waiting: `waits-on` edges to the ids in `Needs` |
| "in production at", naming an id | waiting: a `waits-on` edge to that id |
| "build work" | returned, naming the run in the heading |
| "track" | from the status prose |

**The status prose then decides**, where there is any: the `Track` cell, a `Repos` cell after its first `;`, and,
in the waiting sections, the whole row. The **last** status phrase in it wins, because the file appends:

| Last phrase | State |
|---|---|
| bold **Done**, **done**, **Done:**, **Done at ...**; `Done in`, `Done at`, `Done on`, `Done by`, `Done with` starting a clause; `the rest done in`, `both halves done in`; bold **met** | done |
| bold **stays open**, **stay open**, **open**, **Still owed under this row**, **NARROWED**, **trigger now**, **its trigger fired**; `Not scheduled` | open |
| bold **taken**, `Taken by` | open, taken in the register (§5.1) |
| bold **Dropped**, **dropped**, **Kept**, **closed**, **Closed as moot**, **Set aside as met** | closed without a build |
| bold **Done for ...**; `Half done in`, `half done in`, `parts done in` | **unclassified**: partly done |
| bold **built** | **unclassified**: built on a branch, done only at a push the row may not name |

**No phrase at all:** if the cell begins with a track or lane name (a word with a hyphen and a digit, or `track X`,
`lane X`), the item is *returned*, naming it; otherwise it is *open*, and the cell is its trigger.

### 8.4 What the import writes, and twice

Per row: the item (a claim: text = the `What` cell, then *"As the register had it:"* and the status cell, so that
`show` reproduces the row), under the configuration `owed` with `areas`, `trigger`, `register` (the file's name),
`register-state` (the state the rules found) and `register-track` (a track the file named); its `register_id` row
with the file's own number; its `derived-from` edges to its sources; its `waits-on` edges; and, for a terminal
state, its discharge: a claim *"OW-n done, as the register had it: <the last status clause>"* that supersedes it,
or a decision with the closing text as its rationale that retracts it. Imported done items name no commit, so their
pushed state is not read. All of it is written by runs of agent `vybelog-import` in the project.

**Waiting on the user.** Each row of a waiting-on-the-user section becomes a question to the user
(*"OW-10, waiting on the user: <the What cell>"*, with the `Unblocks` cell) and a `waits-on` edge to it. Answering
the question (a claim or decision with an `answers` edge) lifts the wait. These questions join the project's open
questions, which the session-start briefing lists, as they should: they are what the project is waiting on the user
for. A wait on another item's ids (the live-answer and production sections) needs no question.

**Twice writes nothing.** Every row is content-addressed, and the `register_id` row of a re-imported item is
identical, so the second run changes nothing and Dolt makes no commit. A row whose text changed since the first run
hashes to a different claim, conflicts with its id's existing row, and is reported (*"OW-5 differs from the graph"*)
and not written.

**The dry run** writes nothing and prints: the count per state, every unclassified row by id with the phrase that
stopped it, the rows without ids, the sources found and missing, and the areas found. **The real run refuses** while
any row is unclassified, unless `--unclassified open` is given, which imports them as open with `register-state:
unclassified`, so that `vybelog owed list unclassified` finds them. Nothing is guessed silently.

---

## 9. Export

`vybelog owed export --markdown` writes the whole register, grouped by derived state (on a track, waiting, open,
returned, done, closed, replaced), one table per group: `Id | What | Areas | Trigger or wait | Source | State`, the
full text and no budget, since it is a file and not a read for a model. Done items show their commit and whether it
is pushed (git, bounded as in §5.2). Ids sort numerically. A project can keep the export as a generated
snapshot beside a pointer, or retire the file. A test exports an imported fixture and finds every item under its
derived state.

---

## 10. The design commitments, kept and bent

| Commitment | Kept? | How |
|---|---|---|
| Append-only | kept | An item, a discharge, a taking and a wait are each a new row. `register_id` rows are never changed or deleted. Undoing is voiding. |
| Status derived, not stored | kept | All seven states, pushed or not, on a track or returned: derived at read time (§5). No state column anywhere; the importer's `register-state` is what the file said, provenance, never read as the state. |
| Content-hash ids | kept for nodes; **bent** for names | Every node keeps its hash. `OW-<n>` is a sequence in a table of its own: it cannot merge across Dolt branches, so it is allocated on `main` only (§3.3). |
| Rows carry no timestamp or author | kept | `register_id` has neither; the item's `produced-by` carries who and when. |
| Every read bounded | kept | §5.4, §7. The export is a file, not a read. |
| Graph owns history, not truth | kept | Pushed comes from git. The register file stops being the truth and becomes a generated snapshot. |
| The model: nine nodes, thirteen edges | **bent** | Fifteen edges: `takes` and `waits-on` (§2.2); `derived-from` widened. |
| "Cannot hold an assignment ... or a dependency between work items" (docs/01 §6) | **bent** | See below. |
| The tool budget as the brake | **bent** | About +700 bytes: one kind, one query, two edges (§4.1). |

**The bend, and what it still does not do.** An item taken by a track is an assignment, and *waits on OW-11* is a
dependency between work items, both of which docs/01 §6 says the graph cannot hold. They now have edges, chosen
over a brief's text section and the item's configuration: an edge can be asserted with `link`,
voided with a reason, and read by index, where text has to be parsed and a configuration cannot change. What
keeps it a record of coordination rather than a scheduler:

- **No new node type.** A taking starts at the track's brief, the decision that already says what a track is for;
  tracks stay columns of `Run`.
- **Nothing is assigned to a person, ordered or prioritised.** There is no assignee, no priority and no "ready"
  queue; `waits-on` blocks nothing, it is read to say *waiting*.
- **Nothing consumes anything.** No read acknowledges an item, no track is made to take one, closing a track writes
  nothing, and vybelog never acts on a trigger: it shows the item where the trigger's area applies (§7).
- **What still cannot be held**, as docs/01 §6 says it: a priority, an assignee, a queue that
  something consumes, an inbox and a read receipt; and any assignment or dependency other than a brief's `takes` and
  an owed item's `waits-on`.

---
