# Operations

How to install vybelog on a machine, bring it up, verify it, use it daily, and take it down again.

Written for someone who has never seen this repository.

---

## What you are actually operating

| Component | What it is | Where it lives |
|---|---|---|
| `dolt sql-server` | The graph's database (L1). MySQL wire protocol, loopback only. | `127.0.0.1:3399`, data in `~/.local/share/vybelog/dolt` |
| `vybelog` | The CLI: `seed`, `context`, `project-name`, `branch`, `tag-project`, `migrate`, `schema`. | `~/.local/bin/vybelog` |
| `vybelog-session-start.sh` | `SessionStart` hook. Briefs a cold session on what is unresolved in its project. | `~/.claude/hooks/` |
| `vybelog-post-commit.sh` | `PostToolUse(Bash)` hook. Folds a new commit into the graph. | `~/.claude/hooks/` |
| `vybelog-identity.sh` | `PreToolUse(mcp__vybelog__remember)` hook. Fills in who is writing. | `~/.claude/hooks/` |
| `vybelog-subagent-start.sh` | `SubagentStart` hook. Tells a subagent the graph exists. | `~/.claude/hooks/` |
| `vybelog-subagent-stop.sh` | `SubagentStop` hook. Releases the locks and recorded processes of a subagent that ended (§3.11). | `~/.claude/hooks/` |
| `vybelog-mcp` | MCP server: the graph as five tools over streamable HTTP, plus `GET /health`, and the JSON API and event stream under `/api/v1` that the opencode plugin reads. | `127.0.0.1:8377` |
| opencode plugin | `harnesses/opencode`, optional. In each opencode session it does what the hooks do for Claude Code, and it adds an interface to the graph (§3.19). | `~/.config/opencode/plugins/vybelog`, a link to the checkout |
| Claude Code mod | `harnesses/claude-code/plugin`, optional. Beside the hooks, it gives Claude Code the interface, and what the hooks cannot do (§3.20). | installed from the checkout as `vybelog@vybelog-local` |

**Two long-lived processes, at most.** `dolt sql-server` is required. `vybelog-mcp` is optional — a graph-only
install driven by the CLI and the hooks is a valid configuration, and `install.sh` says so when the MCP binary
is absent. The CLI runs, does one thing and exits; the hooks do the same. If the database is down, everything
above it degrades to silence rather than to failure.

By default neither process is supervised: nothing restarts them on boot. If you want that, use the pair of systemd user units of systemd user units in `scripts/systemd/`, which `scripts/install.sh --autostart` installs and
enables; they are deliberately not installed unless you ask.

---

## 1. Prerequisites

Developed and verified on a Linux workstation with Dolt 2.x, a current stable Rust toolchain (the minimum is
in `rust-toolchain.toml` and the workspace `rust-version`) and Claude Code.

**Dolt.** A real dependency to install, run and operate, and a cost of choosing it. The one-liner `scripts/dolt-bootstrap.sh` prints when it cannot find the binary:

```sh
curl -L https://github.com/dolthub/dolt/releases/latest/download/dolt-linux-amd64.tar.gz \
  | tar xz -C /tmp && install /tmp/dolt-linux-amd64/bin/dolt ~/.local/bin/dolt
```

Also required: `git`, `python3` (the installer uses it to merge `settings.json`), and the `claude` CLI if you
want the MCP registration step to run. The opencode plugin needs opencode 2.5.1, and Bun to install it (§3.19). The Claude Code mod needs Claude Code
2.1.311 or a version its tests pass on, and `curl` (§3.20).

**Environment variables.** Everything has a default; nothing needs setting for a standard install.

| Variable | Default | Read by |
|---|---|---|
| `VYBELOG_DOLT_URL` | `mysql://root@127.0.0.1:3399/vybelog` | `vybelog --dolt-url`, both hooks, `install.sh` |
| `VYBELOG_DOLT_PORT` | `3399` | `dolt-bootstrap.sh`, both hooks (liveness probe) |
| `VYBELOG_DOLT_DIR` | `~/.local/share/vybelog/dolt` | `dolt-bootstrap.sh` |
| `DOLT_BIN` | `$(command -v dolt)`, else `~/.local/bin/dolt` | `dolt-bootstrap.sh` |
| `VYBELOG_BIN` | `~/.local/bin/vybelog` | both hooks |
| `VYBELOG_CONTEXT_TOKENS` | `400` | `vybelog-session-start.sh` |
| `BIN_DIR` | `~/.local/bin` | `install.sh` |
| `CLAUDE_DIR` | `~/.claude` | `install.sh` |
| `MCP_BIND` | `127.0.0.1:8377` | `install.sh` |
| `OPENCODE_BIN` | `$(command -v opencode)`, else `~/.opencode/bin/opencode` | `install.sh --opencode`, for its version check |
| `XDG_CONFIG_HOME` | `~/.config` | `install.sh --opencode`, the opencode plugin and opencode: where the plugin's link and `vybelog/harness.toml` are |
| `VYBELOG_TEST_MYSQL_URL` | none: the tests refuse to run without it, and it must not name 3399 | the integration tests |

---

## 2. Install — what `scripts/install.sh` changes on the machine

```sh
./scripts/install.sh                 # everything
./scripts/install.sh --no-mcp        # graph CLI and hooks only; no MCP binary, no registration
./scripts/install.sh --no-hooks      # binaries only, no Claude Code integration
./scripts/install.sh --no-build      # install what is already in target/release
./scripts/install.sh --opencode      # also the opencode plugin (§3.19)
./scripts/install.sh --remove-opencode   # take the opencode plugin out, and nothing else
./scripts/install.sh --claude-mod    # also the Claude Code mod (§3.20)
./scripts/install.sh --remove-claude-mod   # take the mod out, and nothing else
```

Exactly these things change, and nothing else:

| # | Change | Detail |
|---|---|---|
| 1 | `~/.local/bin/vybelog` | Built by `cargo build --release -p vybelog-graph --features cli`, installed mode 0755. |
| 2 | `~/.local/bin/vybelog-mcp` | Only if `cargo build --release -p vybelog-mcp` succeeds. A graph-only install is a valid configuration and the script says so. |
| 3 | `~/.claude/hooks/vybelog-session-start.sh` | Copy of `hooks/`, mode 0755. |
| 4 | `~/.claude/hooks/vybelog-post-commit.sh` | Copy of `hooks/`, mode 0755. |
| 5 | `~/.claude/hooks/vybelog-identity.sh`, `vybelog-subagent-start.sh`, `vybelog-subagent-stop.sh` | Copies of `hooks/`, mode 0755. |
| 6 | `~/.claude/settings.json` | Eight entries added under `"hooks"`: `SessionStart`, `SubagentStart` and `SubagentStop` with no matcher, `PostToolUse` with matcher `"Bash"`, and `PreToolUse` with the matchers `"mcp__vybelog__remember"`, `"mcp__vybelog__link"`, `"mcp__vybelog__hold"` and `"mcp__vybelog__recall"` (all four run the identity hook). An entry already present is left alone. |
| 7 | MCP registration | `claude mcp remove vybelog --scope user`, then `claude mcp add --scope user --transport http vybelog http://127.0.0.1:8377/mcp`. |
| 8 | `~/.config/opencode/plugins/vybelog` | With `--opencode` only: a link to `harnesses/opencode`, after `bun install --frozen-lockfile` in `harnesses/`. Anything already there that is not a link stops the installer. |
| 9 | `~/.config/vybelog/harness.toml` | With `--opencode` or `--claude-mod`, where there is none, and only when `MCP_BIND` or `BIN_DIR` is not the default: it names that server and CLI. |
| 10 | The Claude Code mod | With `--claude-mod` only: `claude plugin marketplace add harnesses/claude-code` and `claude plugin install vybelog@vybelog-local --scope user`, which write `settings.json` (`extraKnownMarketplaces`, `enabledPlugins`) and the files under `plugins/`. |

**`settings.json` is backed up first.** Before touching it the script copies it to
`~/.claude/settings.json.vybelog-backup.<YYYYmmddHHMMSS>`. It then *merges* with `python3` rather than
overwriting: it walks the existing hook entries, and if one already carries the same command path it changes
nothing. Re-running the installer does not stack duplicate hooks.

**Idempotent.** Every step is: re-running replaces the binaries, replaces the hook scripts, leaves
`settings.json` with the same eight entries, and re-registers the same MCP endpoint under the same name.

**What it does *not* do.** It does not edit your `PATH` (it prints a note if `~/.local/bin` is not on it). It
installs no systemd unit unless you pass `--autostart` (see `scripts/systemd/README.md`). It does not start the Dolt server. It does not create the database. It never
writes to the repository you point it at. It never edits opencode's configuration file or restarts opencode's
background server.

**Undo.** The installer is purely additive, so undoing it is four commands, and one more for each harness's
additions:

```sh
rm -f ~/.local/bin/vybelog ~/.local/bin/vybelog-mcp
rm -f ~/.claude/hooks/vybelog-*.sh
cp ~/.claude/settings.json.vybelog-backup.<stamp> ~/.claude/settings.json
claude mcp remove vybelog --scope user
./scripts/install.sh --remove-opencode && opencode service restart   # if installed with --opencode
./scripts/install.sh --remove-claude-mod                             # if installed with --claude-mod
```

The graph itself survives all of that. To destroy it as well, `rm -rf ~/.local/share/vybelog/dolt` — see
§8 before you do.

### From a release

A release's tarball is laid out as a checkout, with the binaries built and the harnesses' packages installed
(`scripts/package.sh` makes it; [CHANGELOG.md](../CHANGELOG.md) says what each release changed). Unpack it where
it will stay, since the mod and the plugin are read from it, and install with `--no-build`, which takes the
binaries it carries:

```sh
sha256sum -c vybelog-<version>-linux-x86_64.tar.gz.sha256
mkdir -p ~/.local/opt && tar -xzf vybelog-<version>-linux-x86_64.tar.gz -C ~/.local/opt
~/.local/opt/vybelog-<version>-linux-x86_64/scripts/install.sh --no-build --autostart   # add --claude-mod, --opencode
```

It needs Dolt, `python3` and the `claude` CLI as in §1, and no Rust toolchain or Bun. The table above holds as
for a build, except that nothing is built or installed by `bun`: the binaries and packages come from the tarball.
To upgrade, unpack the next release beside the last and run its installer with the
same flags: the binaries are replaced, the mod's marketplace and the plugin's link move to the new directory, and
the old one can then be removed. §3.11 applies as to any upgrade. `scripts/demo.sh` builds its example with cargo,
so it still needs the toolchain.

---

## 3. Bringing it up

### 3.1 The database

```sh
./scripts/dolt-bootstrap.sh start     # init the repo if needed, then start the server
./scripts/dolt-bootstrap.sh status    # exits non-zero if nothing is listening
./scripts/dolt-bootstrap.sh stop
```

`start` is safe to repeat. It creates `~/.local/share/vybelog/dolt`, runs `dolt init -b main` if there is no
`.dolt` directory, and skips straight out if the port is already answering. The server is started with
`--host 127.0.0.1 --port 3399` and nothing else; logs go to `$VYBELOG_DOLT_DIR/sql-server.log`. It polls the
port for up to ten seconds before declaring failure.

Loopback only, no authentication beyond that, deliberately: see SECURITY.md.

### 3.2 Schema and first seed

A fresh Dolt repository serves no databases, so the first run has to create one. `--migrate` does that
(`GraphStore::connect_creating`) and then applies the DDL:

```sh
vybelog --dolt-url mysql://root@127.0.0.1:3399/vybelog \
     seed --repo /path/to/repo --migrate
```

`--migrate` is safe to repeat: every statement in the generated DDL is `CREATE TABLE IF NOT EXISTS` or
`CREATE OR REPLACE VIEW`.

### 3.3 Seeding, in full

```
vybelog seed --repo <path>      repository to read. Read-only; nothing is written to it. Default "."
          --limit <n>        how many commits, newest first. Default 200
          --rev <rev>        only commits reachable from this revision. Default HEAD
          --config <name>    configuration for claims whose commit does not name one
          --infer            also treat each subject line as a claim, lifting an `n=` prefix
          --dry-run          parse and print, write nothing
          --migrate          create the database and apply the schema first
```

Read a repository's history without touching anything, which is the right first move on an unfamiliar repo:

```sh
vybelog seed --repo /path/to/repo --dry-run --infer
```

That prints, per commit, the claims, decisions, questions and lifecycle edges the message asserts. It is the
cheapest way to see whether a team's commit discipline is already carrying findings.

**Claims with no configuration are skipped, not defaulted.** There is no "general" escape hatch. If a
commit asserts `Claim:` without a `Config:` trailer and you did not pass `--config`, the claim is reported in
the `assertions skipped` list and not written. That is the constraint working, not a bug. Either add the
trailer to the commit or name a configuration on the command line.

### 3.4 Verifying it came up

```sh
vybelog schema | head -20                                   # prints the generated DDL; no database needed
./scripts/dolt-bootstrap.sh status                       # port check
vybelog context --max-tokens 400                            # the briefing the SessionStart hook prints
curl -s http://127.0.0.1:8377/health                     # only if vybelog-mcp is running
```

On an empty graph `vybelog context` prints `graph: nothing unresolved, no open questions, no thin measurements`.
The words `nothing unresolved` are the hook's cue to stay silent, so seeing them means the whole read path
works end to end.

### 3.5 Reading it

```
vybelog context --max-tokens <n>     total token budget for the briefing. Default 400
             --weak-below <n>     treat measurements with fewer than this many samples as thin. Default 5
             --project <name>     brief on this project only
             --project-dir <dir>  the same, deriving the name from a directory (what the hook passes)
```

The budget is split three ways so one section cannot crowd out the others. Order is deliberate and comes from
the motivating session: unresolved contradictions first, then open questions, then measurements resting on a
small sample. Each row is cut to a few hundred characters and opens with its node id; the row is a pointer,
and `recall(query="node")` returns the rest.

The third section is deliberately narrow. It used to list every active claim with `n` below five, and on a
graph of findings established by reading code that was most of the graph, in the same order every session.
`n` is a sample size only where something was measured, so the section now lists only claims that state a
metric and a value. `recall(query="weak")` still answers the wider question.

### 3.6 The MCP server (optional)

```
vybelog-mcp --bind 127.0.0.1:8377                    address to listen on. Default as shown
         --dolt-url <url>                         env VYBELOG_DOLT_URL, same default as the CLI
         --migrate                                apply the schema before serving. Safe to repeat
         --allow-remote                           permit a non-loopback bind. Read the refusal first
         --registry <path>                        env VYBELOG_REGISTRY: where registered projects are
                                                  read from (default ~/.claude.json; read only)
         --refuse-unscoped-writes                 env VYBELOG_REFUSE_UNSCOPED_WRITES: refuse a write
                                                  that would land in no project, instead of warning
```

Run it in the foreground, or under whatever supervises your user services:

```sh
vybelog-mcp --dolt-url mysql://root@127.0.0.1:3399/vybelog
```

Four tools — `remember`, `recall`, `link`, `branch` — served over streamable HTTP at `/mcp`, which is the
endpoint `install.sh` registers with `claude mcp add`. Streamable HTTP rather than stdio is architectural (§1):
a stdio server is spawned per client, so it could not be the one shared long-lived process two agents both
talk to.

`--agent-name` is only the name a write is attributed to when its caller gives none. A shared server cannot
know who is calling, so a writer says so with `remember`'s `agent` argument.

**Time is the server's.** Every write's `Run` records when it started, and every read shows it (`recall` prints
`written <time> by <agent>`). Agents are told, in the server's instructions and in `remember`'s description, not
to write clock times into node text: a model has no clock, and the times agents wrote ("window until 01:45",
"05:49 UTC") were several times hours out. When `remember`'s text, rationale or method still holds something
that reads as a time of day (`01:45`, `05:49 UTC`, `at 3 pm`), the result carries one more line quoting it and
giving the server's time. It is a note, not a refusal: a time quoted from a log line is evidence. Dates, versions
and durations (`2026-10-18`, `v0.169.0`, `15 min`) are not noted. Nor is a run timed in minutes and seconds
(`2:47 wall`, `in 1:35`, `76 passed (1:48)`): an unpadded one-digit hour counts as a time of day only when marked
as one (`at 9:30`, `until ~7:10`, `9:30 UTC`, `6:45 CET`, `3:40 pm`), while `09:30` always does.

### 3.7 Projects

One graph serves every project on the machine. Without anything further, every project writes untagged nodes
through `/mcp` and reads the whole graph, and each session is briefed on whichever project has written most.
To give a project its own view:

```sh
./scripts/register-project.sh /path/to/project     # default: the current directory
```

That registers `http://127.0.0.1:8377/mcp/<project>` for the project at Claude Code's `local` scope, which
overrides the machine-wide registration while a session runs there. Nothing is written to the project. From
then on its writes are tagged with the project and its listing reads return only nodes its own runs produced;
`recall(..., all_projects=true)` looks across, and a node id resolves from anywhere regardless.

The name is the directory's last component, lowercased, with other characters folded to `-`
(`vybelog project-name <dir>` prints it). The hooks derive it the same way from `$CLAUDE_PROJECT_DIR`, so the
endpoint, the briefing and seeded commits agree without the name being typed anywhere.

A project that never registers is unaffected, except that its session briefing is now scoped to its own name
and is therefore silent until it does.

**A write through `/mcp` is placed, or told it was not.** The bare endpoint names no project. When a write
arrives on it:

1. If the client offers MCP roots, the server asks for them (allowing two seconds) and takes the project
   registered for the longest directory that holds one of them. The registry is `~/.claude.json` (or
   `--registry`): exactly the `local`-scope entries `register-project.sh` made, read as
   `projects.<dir>.mcpServers.vybelog.url` = `.../mcp/<project>`. A root in `.../Storefront/platform` therefore
   writes into `storefront`, the project registered for `.../Storefront`, not `platform`, which is what
   `vybelog project-name` would make of that directory by its name alone. The result says which project and
   which root decided it.
2. Otherwise the write still succeeds, untagged, and **the first line of its result** says so:
   `NOT IN ANY PROJECT: this endpoint (/mcp) names no project ...`, naming `/mcp/<project>` as the endpoint to
   use and `vybelog tag-project` as the remedy.
3. With `--refuse-unscoped-writes`, the case in 2 is refused instead and nothing is written; so is a
   `link(void=true)` that could not be placed, since a voiding records a run too. It is off by
   default, because several Claude Code sessions use `/mcp` deliberately, for work that belongs to no project.

The registry is consulted only for a write that arrived with no project, and read afresh each time, so a
project registered a minute ago counts. MCP roots are deprecated by SEP-2577; while clients still offer them they
are used, and a client that offers none gets the warning.

**The remedy for writes already in no project is `vybelog tag-project`.** Find their ids (the `NOT IN ANY
PROJECT` result named each one, and `recall(query="by_agent", agent=..., all_projects=true)` lists an agent's claims), put
them one per line in a file, and:

```sh
vybelog tag-project --project storefront --ids-file /tmp/stray.ids --dry-run   # what it would change
vybelog tag-project --project storefront --ids-file /tmp/stray.ids
```

It sets `project` on the runs behind those nodes, only where unset, in one Dolt commit
(`write by vybelog tag-project`), which is what to revert if the list was wrong. See §3.9.

### 3.8 Branches

A round of work can keep its findings out of `main` until they are checked:

```
remember(..., branch="round-br10")        writes land on the branch, made from main on first use
recall(..., branch="round-br10")          main as of the branch point, plus the branch
branch(action="merge", name="round-br10") publishes them; the branch is kept as the record
branch(action="list")                     every branch, merged or not
```

The same two operations exist as `vybelog branch list` and `vybelog branch merge <name>` for a person at a
terminal. Names are lowercase letters, digits, `-` and `_`.

Rows are content-addressed and carry no author or timestamp, so the same finding reached on two branches is
one row and merges without conflict. A merge that does conflict is rolled back by Dolt and reported; `main`
is unchanged. A reader on a branch does not see what `main` gained after the branch was made.

### 3.9 Upgrading an existing graph

`vybelog migrate`, or starting `vybelog-mcp --migrate`, upgrades a database made by an earlier build in place:
`claim.method` and `artifact.path_or_sha` become unbounded text, `run` gains `project`, `edge` gains a unique
key on `(id, etype)`, and the edge table's endpoint `CHECK` is replaced when it no longer matches `RULES` (so a
Decision may answer a Question). The `CHECK`s naming the edge types and the voidable ones are kept whole the same
way (so `takes` and `waits-on`, docs/07, are accepted). Then any table the database lacks is created, `edge_void`
and `register_id` among them, and the views are replaced. Every step is additive: it widens, adds or replaces with something that accepts all the old
one did. Each checks the catalogue first and does nothing when already applied, so a migrate on an up-to-date
graph is a handful of catalogue reads and no Dolt commit.

The upgrades run before the tables are created, not after: `edge_void`'s foreign key refers to the key the
upgrade adds to `edge`. An upgrade whose table does not exist yet is skipped, because the table will be created
as it is now.

Nodes written before projects existed were produced by runs with no project, so a scoped read cannot see
them. Claude Code keeps every session's transcript, which records where the session ran and the id each
`remember` returned, so they can be placed:

```sh
./scripts/backfill-projects.py /tmp/vybelog-backfill           # reads transcripts, writes <project>.ids; touches nothing
vybelog tag-project --project atlas --ids-file /tmp/vybelog-backfill/atlas.ids --dry-run
vybelog tag-project --project atlas --ids-file /tmp/vybelog-backfill/atlas.ids
```

`tag-project` sets `project` on the runs behind the listed nodes, only where it is unset, in one transaction
and therefore one Dolt commit (`write by vybelog tag-project` in `dolt_log`), which is what to revert if a list
turns out wrong. Back the graph up first (§8).

**It refuses a non-loopback bind.** There is no authentication of any kind, so the bind address is the whole
access-control story; anything that can reach the port can read and rewrite every belief in the graph. The
refusal message says so. `--allow-remote` exists for the case where you have put your own authenticating proxy
in front of it, and it also disables `rmcp`'s DNS-rebinding host allowlist, which would otherwise reject every
request once the listener is off loopback.

**`GET /health` is an HTTP route, not a tool.** Another tool would cost its name, description and schema in
every session's context on every request, forever; a health check is read by scripts, not by models. It always
returns `200`, and separates the two questions §3.1 warns about collapsing:

| Field | Meaning |
|---|---|
| `live` | The process is scheduled, the listener is accepting, the runtime is not deadlocked. |
| `ready` | Dolt answers *and* the schema is installed. |
| `dolt` | `connected` or `unreachable`. |
| `schema` | `present` or `missing`. When missing, `missing` lists every absent view and `detail` tells you to restart with `--migrate`. |

`live: true, ready: false` is the "busy for twelve hours" case: up, answering, and useless. A probe that read
only the status code would call that healthy.

### 3.10 A question and its answer, across harnesses

Claude Code's `SendMessage` reaches only Claude Code sessions. An agent of another harness (agy running another
vendor's model, say) can write to the graph but cannot be messaged, and its coordinator could learn of its notes
only by polling Dolt's tables. Two reads close that, without storing a message anywhere: a question and its
answer are knowledge and are written as nodes, and both reads are reads of the append-only graph.

**The agent** writes its question as a node and **carries on** with its own recommendation. Before it relies on
that recommendation, it waits for an answer:

```
remember(kind="question", text="rebuild the VM image, or reuse track C's?")      -> qst-...
... carries on ...
recall(query="await_answer", node_id="qst-...")              # waits up to 50 s; call again to wait longer
```

`await_answer` returns as soon as a claim or decision `answers` the question and still stands (nothing has
superseded or retracted it, and the edge was not voided), with the answer's id, writer, time and text. At the
timeout it returns `no answer yet` and the question's state, and the agent goes on with its own recommendation.
One call waits at most 50 s (the default) and polls once a second with one short read, holding no
transaction; a client that cancels the call ends it. The cap sits under the 60 s after which Claude Code's HTTP
client abandons an MCP call: with a cap of 600, every wait past a minute came back as "The operation timed out"
instead of `no answer yet`. A `timeout_s` above 50 is cut to 50, and its `no answer yet` says to call again. At most the newest 20 answers are returned. Its brief should say so, since no hook will (see §4).

**The coordinator** follows what is written, under a Claude Code Monitor, and answers:

```sh
vybelog watch --project storefront --kind question --interval 5
# qst-3f2a9b1c4d5e question by retry-policy@a3e3b5ac8f5a (storefront) 2026-10-18T05:49:12: ship behind a flag?
```

then `remember(kind="decision", text=..., rationale=..., links=[{edge: "answers", to: "qst-..."}])`, which the
agent's `await_answer` returns within a second.

`vybelog watch` prints one line per node on stdout — id, kind, writer, project, time, and the first 200
characters of its text on one line — and flushes each, so a Monitor turns each into a notification. Filters:
`--project P` (or `--project-dir`), `--agent A` (matched as `by_agent` matches), `--kind
claim|caveat|decision|question|artifact`, `--track T` (only notes written under that track, as `recall(query="watch",
track=T)` narrows). Everything else goes to stderr: `watch: from cursor <c>` at the start,
`watch: cursor <c>` after each batch, and the graph going away and coming back. It waits out an unreachable graph
(reporting it once, within a few seconds) and loses nothing written meanwhile. To resume after a restart, pass the
last cursor: `vybelog watch --since <cursor>`; `--since 2026-10-18T05:00:00Z` starts from a time, and `--once`
prints what is there and exits.

The same read over MCP, for a coordinator that is not at a terminal: `recall(query="watch")` returns a cursor
(from now); `recall(query="watch", since=<cursor>)` returns what was written since, oldest first, and the next
cursor, first, where the budget cannot cut it. It is scoped to the endpoint's project unless `all_projects` is
set, and `agent` filters by writer. `since` also takes an RFC 3339 time, to catch up, but an agent's time is a
guess: one passed a time sixteen minutes ahead, was told "nothing written", and missed seven nodes. A time more
than a minute ahead of the server's clock now gets a note after the cursor line saying so, giving the server's
time; the cursor a watch returned is the reliable way on.

**The cursor is a Dolt commit.** Every write is its own Dolt commit and a node is written once its `produced-by`
edge is, so "written since C" is the `produced-by` rows Dolt reports added between commit C and the head. That
is exact: a write in flight when one look runs is in the next, which a cursor on start times could not promise.
When one reply cannot carry a whole window, the cursor pins it (`<from>..<to>+<n>`) and the next call continues
it; pass such a cursor back with the same filters.

### 3.11 Upgrading an existing install

This is the procedure for putting a newer build of vybelog over a graph that is already in use. Run it **with no agent running** on any project: `vybelog-mcp` serves all of them and the restart drops every
call in flight. Check that no Claude Code session, agy run or `vybelog watch` is using it, then work from the
checkout you want to install:

```sh
cd <your checkout> && git checkout main

# 1. Stop the server AND Dolt, then back everything up while nothing can change it (section 8).
#    A copy of a running Dolt directory can be torn; stop it first, as section 8 says.
systemctl --user stop vybelog-mcp vybelog-dolt       # without the units: pkill -x vybelog-mcp; ./scripts/dolt-bootstrap.sh stop
stamp=$(date +%Y%m%d%H%M%S)
cp -a ~/.local/share/vybelog/dolt ~/.local/share/vybelog/dolt.bak-$stamp
cp -a ~/.claude/settings.json ~/.claude/settings.json.pre-upgrade-$stamp
cp -a ~/.local/bin/vybelog ~/.local/bin/vybelog.prev
cp -a ~/.local/bin/vybelog-mcp ~/.local/bin/vybelog-mcp.prev
cp -a ~/.config/systemd/user/vybelog-mcp.service ~/.config/systemd/user/vybelog-mcp.service.prev   # only if the unit is installed

# 2. Build and install the binaries and hooks (settings.json is also backed up by the script itself).
./scripts/install.sh

# 3. The unit. install.sh installs units only with --autostart, so copy the one that changed.
install -m 0644 scripts/systemd/vybelog-mcp.service ~/.config/systemd/user/
systemctl --user daemon-reload

# 4. Start Dolt, then the server. The unit runs `vybelog-mcp --migrate`, which upgrades the schema in place.
systemctl --user start vybelog-dolt vybelog-mcp
journalctl --user -u vybelog-mcp -n 20 --no-pager    # expect "schema applied", then "listening"
```

**Without the systemd units** (an install made without `--autostart`), steps 1, 3 and 4 become:

```sh
# 1. Stop the server (its holder processes keep running, and keep the locks) and Dolt.
pkill -x vybelog-mcp; ./scripts/dolt-bootstrap.sh stop
# 3. Nothing to install.
# 4. Start Dolt, then the server by hand; --migrate upgrades the schema in place.
./scripts/dolt-bootstrap.sh start
nohup ~/.local/bin/vybelog-mcp --bind 127.0.0.1:8377 --migrate >~/.local/share/vybelog/mcp.log 2>&1 &
```

Leave out the `systemd` copy and the `KillMode` check below; a server you start from a shell is not supervised, so
start it from a session that outlives your work (`nohup`, `tmux`).

**Adding a harness while upgrading.**
- **To add opencode,** step 2 is `./scripts/install.sh --opencode`, and `opencode service restart` follows step 4
  (§3.19).
- **To add the Claude Code mod,** step 2 is `./scripts/install.sh --claude-mod`. Sessions started after step 4 load
  it (§3.20).

Adjust the paths if you set `VYBELOG_DOLT_DIR`, `BIN_DIR` or `CLAUDE_DIR` when you installed. Section 2
and §3.9 say what the installer and the migration change; the notes below say what to expect from a build that adds
the coordination tools.

**What `install.sh` changes in `settings.json`.** It adds only what is missing, and says "updated" or "already had
every hook". That is: a `PreToolUse` entry with matcher `mcp__vybelog__hold` running the
identity hook, so a lock is tied to the role that took it; a `PreToolUse` entry with matcher `mcp__vybelog__recall`
running the same hook, which fills `caller` (never `agent`) with the subagent's name, so a subagent's `resume` finds
the track it is bound to and its reads show the directives to its track; and a `SubagentStop`
entry, with no matcher, running `vybelog-subagent-stop.sh`. Nothing else in the file is touched. It also copies
`vybelog-subagent-stop.sh` (and refreshes the other hook scripts) into the hook directory, and re-registers the same
MCP endpoint. The unit has `KillMode=process`, so stopping or restarting the server kills the server only and not the
holder processes that keep agents' locks (docs/06 §5.3).

**The `recall` hook.** `recall` is the most frequent call of every project, and the identity hook runs before each
one. A subagent's call takes about 5 ms for `recall` and about 5 ms for `remember` through the hook (mean of 200 runs
each); on a malformed payload, an empty stdin, a missing binary or a payload that is not JSON it prints nothing and
exits 0. The argument it adds, `caller`, is read only by the new build; an older server ignores it, so a hook that
fills `caller` ahead of the new server breaks nothing. If a session started before the install, with the old
`tools/list`, is refused an argument its list does not offer, restart that session. `caller` names who is asking and
grants nothing: the server trusts a name given in `caller` exactly as it trusts `agent` on a write (attribution on a
loopback server, not authentication).

**What `SubagentStop` does.** On every subagent's end, within 3 seconds and never blocking: it releases the locks
whose owner file names that agent and marks the processes the agent recorded as its own to report (needs no
server and no database); then, when the subagent is the **spawn a track's brief names** (a `spawn:` line in its
`## profile`, §3.12), it reads the subagent's own transcript (at most 2 seconds) and writes one outcome to the graph
at `VYBELOG_DOLT_URL` (the script sets the default address when the variable is not set): an Experiment for the
track's step with `steps`, `context_tokens` (the last turn's) and `wall_min` as Measurements, the harness
`claude-code`, the model's tier, no effort, linked to the claim of the rule that routed it (§3.16). The write is
one database transaction, made after every read it needs, so a hook that is cut off leaves nothing. It writes
nothing for a subagent no brief names (a helper of the step, a track whose brief has no `spawn:` line: the
coordinator records that one with `remember(kind="outcome")`), for a spawn that two open tracks name, for a
directory that belongs to no registered project, and nothing if Dolt is down. With Dolt down it gives up at once
(a refused connection is not waited out, and an address that answers nothing is given up after 300 ms), so the
lock release is not held up; the outcome write itself is cut at 2 seconds. It reads no escalation facts, so it
never runs `git`.

The project is the one `~/.claude.json` registers for the directory the subagent ran in (the longest registered
directory at or above it, as the server decides a session's project), or, for a git worktree, for its main
checkout, read from the worktree's `.git` file. A directory neither of those holds has no project, and nothing is
read or written for it: the project is never guessed from the directory's name.

**5. Checks.**

```sh
curl -s http://127.0.0.1:8377/health                 # "ready": true
vybelog migrate                                      # a second pass: nothing to upgrade
vybelog context --project <project>                  # reads as before; a few seconds at most
systemctl --user show vybelog-mcp -p KillMode        # KillMode=process (units only)
```

The `tools/list` check (five tools: `branch`, `hold`, `link`, `recall`, `remember`) from a shell:

```sh
U=http://127.0.0.1:8377/mcp; H='Content-Type: application/json'; A='Accept: application/json, text/event-stream'
S=$(curl -si -X POST $U -H "$H" -H "$A" -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"check","version":"0"}}}' | tr -d '\r' | sed -n 's/^[Mm]cp-[Ss]ession-[Ii]d: //p')
curl -s -X POST $U -H "$H" -H "$A" -H "Mcp-Session-Id: $S" -d '{"jsonrpc":"2.0","method":"notifications/initialized"}' >/dev/null
curl -s -X POST $U -H "$H" -H "$A" -H "Mcp-Session-Id: $S" -d '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' | wc -c   # about 16,300: the tool JSON, in the event stream's framing
```

**6. `resources.toml` (optional).** Without it the built-in table applies (`memory` 48 GB with `check_available` and a
4 GB reserve, `vm` 8, `android-emulator` 1, `cpu` the machine's CPUs less 4 kept back as whole cores, with a 100 C
heat gate; §3.13). Write one only to change a capacity, into the lock directory and only where none exists (`/tmp`
is cleared at reboot, so a file kept there must be written again after one), and one with `cpu` in it only after
the build that knows `cpu` is installed. The file replaces the built-in table rather than adding to it (§3.13), so
it declares all four: a resource it leaves out becomes exclusive. Set each `capacity` to what your machine has:

```sh
d=${VYBELOG_LOCK_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/vybelog/locks}; mkdir -p -m 700 "$d"; [ -e "$d/resources.toml" ] || cat > "$d/resources.toml" <<'EOF'
[memory]
capacity = 48
unit = "GB"
check_available = true
reserve = 4

[vm]
capacity = 8
unit = "guest"

[android-emulator]
capacity = 1

[cpu]
capacity = "auto"
reserve = 4
max_temp_c = 100
EOF
```

**7. A pin file for a project (optional).** `route` reads `~/.config/vybelog/route/<project>.toml` (`$VYBELOG_ROUTE_DIR`
moves the directory). A project that wants one model for every step, with cheaper models only for searches and
mechanical edits, writes a pin. For example `~/.config/vybelog/route/<project>.toml`:

```toml
version = 1
because = "this project runs Opus for every step, cheaper models only for searches and mechanical edits"

[pin]
harness = "claude-code"
model = "opus"
effort = "high"
except = ["search", "mechanical"]
because = "the project's choice; put the id of the decision that records it here if the graph has one"
```

Then `vybelog route check --project <project>` must print the defaults' eight rules and `project table version 1: 0
rule(s), pinned to claude-code / opus except search, mechanical`; a malformed file names itself and the reason. A
track of that project then routes to rule `pin` (`vybelog route --track T --project <project>`). A pin still records
outcomes.

**8. Seed the rules' first claims**, so each rule is weak (n 0) from the start. Run it once with no project for the
defaults, then once per project that has a table or tracks:

```sh
vybelog route seed --all-projects      # the defaults' claims; "has a claim already" on a second run
vybelog route seed --project <project> # also writes the pin's claim, where there is a pin
```

**Rolling back.** Stop the server; put the `.prev` binaries back (`mv ~/.local/bin/vybelog.prev ~/.local/bin/vybelog`,
the same for `vybelog-mcp`); restore `~/.claude/settings.json` from `settings.json.pre-upgrade-<stamp>` and the
unit from `vybelog-mcp.service.prev`, `systemctl --user daemon-reload`; remove `~/.claude/hooks/vybelog-subagent-stop.sh`
(the other hook scripts are overwritten copies the old build reads as before; the `recall` entry in `settings.json` goes
with the restored file, and left in place it only adds an argument the old build ignores); start the server. The old build runs on
the upgraded schema: it ignores the two `run` columns, and its migrate puts its own views back (slow ones, but the
same answers). Notes written under tracks since the upgrade stay in the graph and read as plain notes. To undo the
schema as well, stop both units and restore the `dolt.bak-<stamp>` copy; anything written since is lost with it.

### 3.12 Tracks and resume

A **track** is a named thread of work (`schema`, or `schema/sc5c1` for a step of it). It is not a node: it is the
`track` column of the Runs that wrote its notes, and what a note is to the track is the Run's `mark`
(`06-coordination-and-resume.md` §2.1, §3). `resume` (below) starts a fresh agent on one.

**Writing.** Through `remember`, with `track` (lowercase letters, digits and `-`, `/` for a step; at most 96
characters; not `main`):

| Kind | Needs | Effect |
|---|---|---|
| `brief` | `rationale` | Opens the track, or rebriefs it: the previous brief is superseded by an edge the server writes (reason `rebriefed: track X`). A brief to a closed track reopens it. |
| `handoff` | an open track, a configuration (`config_id`, or `config_name` + `config_values`) | The state of the track for the next agent. Supersedes every standing handoff of the track (reason `next handoff: track X`). Refused on a track never briefed, and on a closed one, naming the closing. |
| `close` | `rationale`, an open track | Closes the track; a later brief reopens it. |

With no `track`, a write is attached to the open track of its project that the writer's role belongs to: the role
(the spawn description, folded as everywhere else) must equal the one spawn the track's brief names (the `spawn:`
line below), or the track's own name, exactly. So with `spawn: schema sc5c1 export keys` in the brief of
`schema/sc5c1`, the subagent spawned with that description writes there and `schema-sc5c1b-remove` does not; a spawn
that two open tracks name belongs to neither. A role that merely starts with a track's name is no longer taken in:
a short generic track (`review`, `docs`) captured every unrelated subagent whose description began that way. A
subagent a brief does not name binds itself by calling `resume` (or is given `track`). A main session (`main@...`)
matches nothing. The line `track X (matched to your role)` in a write's result says which rule decided. A brief
must name its track. The server remembers a role's answer, "none" included, for a few seconds, and forgets it at
once when a track is opened, rebriefed, handed off or closed through it; a binding made by `resume` belongs to the
caller's name and its harness process, lasts while it is used (it ends after six hours idle), and ends when its
track is closed through the server. Known limits: a Dolt branch merge or a `link(void)` of a close does not pass
the server, so the role answer can be up to five seconds stale and a binding to a track closed that way survives,
renewed by use; and where the caller's harness is unknown, a binding lookup falls back to the most recently used
binding of that name. When the lookup of open tracks is cut (more than 1,000 open tracks), a role binds nothing.

**What a cut says.** Every read here that withholds something says what, and lists at most a line of ids, then
`(+N more)`: the tracks overview (`-- withheld ids:`), `pushes`, `resume`'s `withheld:` note (which also says when
a track has more than 40 open or 100 answered questions than it read), and `by_agent` (when more than 100 writer names
match the role). When the listing read as many briefs, handoffs or closings as one read examines (1,000), it says
`-- incomplete:`, since a track last written before them may be missing.

**Marked sections.** In a brief or handoff a line `## constraints`, `## order`, `## not yours` (names are
case-insensitive, spaces folded) starts a section that runs to the next such line, so a read can quote part of a
long text. `recall(query="tracks", track=X)` lists the section names of the brief. Nothing is required.

**The spawn line.** The `## profile` section (§3.16) may carry one line that names the subagent whose stop records
the step's outcome:

```
## profile
kind: build
novelty: settled
spawn: schema step 3: add the export keys
```

The value is the exact description the coordinator will spawn that subagent with (the Agent tool's `description`),
between backticks or not. The `SubagentStop` hook records an outcome only for a subagent whose description is that
text, whole: both trimmed, runs of whitespace as one space, case ignored, and nothing else folded or cut (the hook
reads the description as written, from `subagents/agent-<id>.meta.json`; `spawn: build: step 3` and a subagent
described "build step 3" are two descriptions). It is looked for on an open track of the subagent's project.
Make it distinctive: a generic `spawn: review` takes any subagent described exactly "review". It is read from the newest handoff that has a `## profile`,
else from the brief, the order `route` reads the profile in. A track with no `spawn:` line gets no automatic
outcome. Name one spawn per track; if two open tracks of a project name the same description the hook records
neither.

**Reading.**

```sh
vybelog tracks                       # open tracks of this directory's project: brief, handoff, questions, last write
vybelog tracks --track schema/sc5c1  # its briefs, handoffs, directives and closings, oldest first
vybelog tracks --all-projects        # or --project NAME, --max-tokens N
```

`recall(query="tracks")` and `recall(query="tracks", track=X)` give the same text over MCP (default 1,500 tokens;
withheld tracks are named, and a cut history keeps the newest). `recall(query="believe"|"watch", track=X)` is
narrowed to the notes written under X, so a search for "STATE SC-5c-4" can no longer return the track whose note
merely quotes it. `recall(query="by_agent", agent=...)` also matches a role by the same compact key.

**Mistakes.** Nothing is deleted. A mistaken automatic `supersedes` is voided with `link(void=true)`; the track
then has two standing handoffs, and both reads say so ("2 handoffs stand"). A mistaken closing is retracted.
Notes written before tracks existed are not tagged: a track starts with its next brief, and a brief may cite an
old one by id.

**Resume.** One bounded read that starts a fresh agent on a track, so it does not rebuild its state from a long
brief and two or three searches:

```sh
vybelog resume --track schema/sc5c1     # or recall(query="resume", track=...) over MCP
vybelog resume                          # no track: the open tracks of this directory's project
```

At most 4,000 tokens (`--max-tokens` / `max_tokens`, clamped to 1,000..8,000), in this order: the header (track,
project, open or closed, brief id and how often it was rebriefed, parent, and the next step's route when a router
gives one); the brief's marked sections `constraints`, `order`, `not-yours`, `scope`, `exit` (a brief with none is
quoted from its start); the parent track's `constraints`; standing directives; the current handoff, whole when it
fits, else its `next`, `running`, `commits`, `done`; open questions, and the ones answered since that handoff, at
most eight; the locks and recorded processes of the track, those needing attention first. A part that needs less
than its share gives the rest to the next. The last line, `withheld:`, names everything left out with the id to
read it by (`recall(query="node", node_id=...)`); it is the part to check before trusting the read as whole. The
locks and processes are read from the machine at that moment.

**Binding.** A caller whose name is `role@id` (a subagent) that resumes a track is bound to it for as long as the
server runs: its writes without `track` attach there, and each says `(bound by resume)`. This is what makes "you
are track X" enough when the agent's description matches no track. A track nobody briefed is refused, naming the
open ones, and binds nothing (a typo should not silently capture the agent's writes). A restart forgets the
bindings, and role matching applies again. A main session is not bound: every main session shares one name.

**The hook.** `SubagentStart` tells every subagent, in one sentence, that if its task names a track its first call
is `recall(query="resume", track=...)`. It does not inject the resume text: the input the hook receives holds the
session id, the agent's id and type and the transcript path, and neither the prompt nor the description (the
description file appears only by the first tool call; see the identity hook above). Injecting would mean guessing which of several
concurrent spawns this is. If a later Claude Code version adds the prompt to the input, capture it first, then
let the hook look for a `track: <name>` line and run `vybelog resume --track <name> --max-tokens 2500` under a
2-second timeout. An agent of another harness has no hook; `resume` is the first call its rules file names.

### 3.13 Locks

Locks keep two agents from running two 26 GB VM suites, or two emulators, or two merges into one repository,
at once, and give builds and test suites the CPUs they ask for without sharing one. They sit beside the graph: the kernel's
`flock`, a directory of small files, and nothing else. They work with the graph and the MCP server both down. The
design is `06-coordination-and-resume.md` §5; CPUs are below.

**Resource names.** One convention, used by every agent and script:

| Name | Kind | Meaning |
|---|---|---|
| `vm` | counted, capacity 8 | one per running guest |
| `android-emulator` | counted, capacity 1 | the emulator |
| `memory` | weighted, GB, capacity 48 | declared RAM of a heavy run; the machine has some headroom left over for the desktop, Dolt and the agents |
| `cpu` | counted by CPU, capacity the machine's logical CPUs less 4 kept back (16 less 4 is 12 on a 16-thread laptop) | the CPUs a build or a test suite runs on: each grant is particular CPUs, never two holders on one |
| `heavy` | exclusive; `cpu`'s turnstile | a timed run that needs a quiet machine: a load or latency measurement, a guest run; nothing else |
| `live-suite:<repo>` | exclusive | one live test suite per repository |
| `merge:<repo>` | exclusive | one merge into a repository at a time |
| `sim`, `gpu0`, `device:<x>`, `build` | exclusive | as before |

A run takes `vm` or `android-emulator` first, then `cpu` or `heavy`, and `memory` last; `vybelog lock run` takes
them in that order whatever order they are named in, which is the order an agent should take them in, so that two
waiters cannot each hold what the other wants. `cpu` and `heavy` share one place in the order because they exclude
each other (below): a holder of either waits only for `memory`, and a holder of `memory` waits for nothing. A name
not declared in `resources.toml` is exclusive.

**Builds and suites ask for CPUs and memory; timed runs ask for `heavy`.** A build or a test suite takes `cpu` for
the threads it runs and `memory` for the RAM it peaks at: `vybelog lock run --lock cpu=2..8 --lock memory=10 --
cargo test`. Claim what the job uses: the claims fill the pool, not the measured load, so a single-threaded job is
`cpu=1`, and a job that idles most of its CPUs holds them from others (`lock list` warns when the claims exceed the
use). `heavy` is for a run whose wall time is a measurement and needs the machine quiet; it waits for every cpu
grant to end and no cpu grant is made while it waits or holds, so it is not the lock for an ordinary build.

**`heavy` and `cpu` are released between steps.** Each is held for ONE CPU-heavy step (a cargo or Flutter build, a
whole suite, an e2e pass, a measured run) and released the moment that step ends; the next step queues again. A
stack, a private cluster or guests kept up between steps need neither: leave them running, record them with
`hold(action="register")`, and release the lock. Only a timed run that must see a quiet machine holds `heavy` across
its whole stretch. A step that is one command takes its locks with `vybelog lock run`, the default, since the hold
ends with the command; `hold(action="acquire")` is for a step that is not one command. Nothing revokes or pauses a
holder (its processes would run on unlocked, or suites and clusters would fail on their timeouts); what the locks do
is make an overrun visible:

- *An expected length.* `hold(action="acquire", ..., expect_min=20)` and `vybelog lock run --expect 20` record how
  many minutes the step should take. Past them `lock list` and `hold(action="list")` flag the hold
  `OVERDUE (held 34m, expected 20m)` and mark it `!`.
- *An idle holder.* Every holder measures its processes' CPU time (`utime + stime + cutime + cstime` over the tree,
  from `/proc`) every 30 seconds: a `lock run` its own process and the command under it, a tool holder the agent's
  harness process and everything under it. A hold whose tree has used less than a quarter of a CPU in every sample
  for 5 minutes, while someone waits for it (for `heavy` that includes a cpu request, which it holds back), is
  flagged `IDLE (its processes used little CPU for 7m while 2 wait)` and marked `!`. A subagent's harness is its
  whole session's, so the work of other agents in that session can hide an idle tool hold; a `lock run` is
  measured exactly. The measurement is kept in the holder's live file, so it reads the same from any namespace.
- *The reminder.* While an agent holds `heavy` or a `cpu` grant through the tool, every vybelog call it makes (and
  its `resume`) starts with `HOLDING heavy 12m for "...": release it with hold(action="release", name="heavy") when
  this step ends.`; `OVERDUE HOLD: ...` once it is past its expected length; and `IDLE HOLD: ...` once it is idle
  while others wait, saying that a stack or cluster stays up without the lock and that a timed quiet run may hold
  on. `vybelog lock break --force` stays the coordinator's tool for a holder that does not answer.

**`resources.toml`** lives in the lock directory (`$VYBELOG_LOCK_DIR`, by default `$XDG_STATE_HOME/vybelog/locks`,
else `~/.local/state/vybelog/locks`, so that it survives a reboot). Where there is no file, the table below applies;
where there is one, it is the whole truth. A request already waiting reads a table changed under it, and one the new
table can never grant ends at once; a summary shows what is held even above a capacity cut below it, and marks the
overrun.

```toml
[memory]
capacity = 48          # GB
unit = "GB"
check_available = true # also require MemAvailable >= weight + reserve when granting
reserve = 4

[vm]
capacity = 8
unit = "guest"

[android-emulator]
capacity = 1

[cpu]
capacity = "auto"      # the machine's logical CPUs less the reserve; or a number, at most that
reserve = 4            # CPUs kept back: whole cores, the lowest-numbered first
# reserved = "0-3"     # or name the CPUs kept back (a kernel CPU list), instead of `reserve`
max_temp_c = 100       # no new cpu grant while the CPU package reads this or more; 0 is no gate
```

Only `cpu` takes `capacity = "auto"`, `reserved` and `max_temp_c`; `memory` stays a number, because its `reserve`
is the MemAvailable margin, and MemTotal less 4 would grant 58 GB of this machine's 62 where 48 was chosen to leave
the desktop, Dolt and the agents 14. A file that leaves `cpu` out has no `cpu` resource: `cpu=N` is then refused as
exclusive and `heavy` is an ordinary exclusive lock again. **Write a file with `cpu` in it only once a build that
knows `cpu` is installed**: an older build cannot read `capacity = "auto"` and refuses every hold while the file
stands.

**CPUs.** A `cpu` grant is particular CPUs from the pool, each a kernel lock of its own (`cpu.slot.<CPU>`), so two
holders never share one and a holder that dies frees its CPUs, as every counted lock does.

- *The reserve* is whole physical cores, lowest-numbered first, read from
  `/sys/devices/system/cpu/cpu*/topology/thread_siblings_list`. On a laptop whose siblings are `n` and `n + 8`, a
  reserve of 4 is cores 0 and 1 (CPUs 0, 8, 1 and 9), and the pool is 2-7,10-15. Kept back as CPUs 0 to 3, their
  siblings 8 to 11 would be granted, and a job there would share its cores with everything the reserve is for.
  `reserved = "0-3"` names another set where that is wanted.
- *A grant takes whole cores first*: both siblings of a free core, then CPUs of cores already partly taken or
  reserved, and only then a whole core split, leaving its sibling for the next grant.
- *Ranges.* `cpu=2..8` is granted as many CPUs as are free, at most 8, once at least 2 are; `cpu=4` is exactly 4. A
  most above the capacity is cut to it; a least above it is refused at once.
- *Admission counts the load outside the locks.* Free is the smaller of the pool's unclaimed CPUs and the CPUs
  measured idle over a second (`/proc/stat`) less the reserve, so another project's own CPU budget on the same
  machine, or the user's work, is respected the way `memory` respects MemAvailable.
- *First come, first served.* Only the oldest waiter is considered, so a stream of small requests cannot starve a
  large one that came first. Keep the least of a range to what the job cannot run without: a large least holds the
  queue behind it until that many CPUs are free.
- *The heat gate.* No new grant while the CPU package (coretemp's `temp1`) reads `max_temp_c` or more (100 by
  default); running grants go on. A sensor that cannot be read holds nothing.
- *`heavy` is the turnstile.* A waiting `heavy` stops new cpu grants at once and waits for the running ones to end;
  while `heavy` is held no cpu grant is made, so the timed run has the box. A `heavy` holder takes no `cpu` beside
  it: it has the whole machine, unpinned, as timed runs were measured before, and asking for both would wait on
  itself, so `lock run` refuses the pair and the tool refuses one to a caller that holds or waits for the other.
- *Not done:* running jobs are never paused. Some CPU locks pause their runs (SIGSTOP) on heat or power loss; a
  stopped suite, cluster or guest fails on its own timeouts, so these locks never do. Another lock on the same
  machine can keep its own budget beside this one (measured admission respects its load) or move onto this one, so
  that the machine has one CPU budget; nothing here forces either.

**From an agent.** `hold(action="acquire", name="memory", weight=26, wait_s=40, purpose="W6 VM exit")`. It grants
at once, or waits up to `wait_s` (at most 45; 0 refuses at once) and answers `waiting` with who holds what and for
how long. Call again with the same arguments to keep your place: the request stays queued as long as you ask
about it at least every 120 seconds, and requests are served in the order they were first made. The lock is held
by a small process that ends when the agent's harness process ends (found from the loopback connection: the socket
whose local address is the client's and whose other end is one the server holds, so the server's own connection to
Dolt on the same port is not taken for it; the lookup runs off the async executor, is remembered by socket inode,
and a miss is not retried for five seconds), when the
subagent that took it finishes (the `SubagentStop` hook), or on `hold(action="release")`. If the harness process
could not be found, the result says the hold is bound to the hook alone. A `memory` weight above 48 is refused
at once, and so is one the machine cannot give: `check_available` waits while MemAvailable is below
`weight + reserve`, naming the figure. `hold(action="list")` shows every hold and every recorded process,
dead and orphaned ones first, marked `!`, each cpu holding with its CPUs; with `name` it is the probe. Where
`cpu` or `heavy` is held or waited for, and always with `name="cpu"`, it starts with four lines on the CPUs (a
second's measurement): held and free with the pool and the reserve; the claims against the CPUs measured busy, with a
warning where the claims exceed the use; the queue, oldest first, and a `heavy` in the way; the package's
temperature against the heat gate. `vybelog lock list` prints the same. Past 24 lines it counts what it leaves out
and names up to ten of them by id (a lock's name, a process's `prc-` id), and how many more there are. The
`track` argument is parsed as a track name (surrounding spaces dropped, a name that is not one refused) and the
parsed name is what a hold is recorded under.

`hold(action="acquire", name="cpu", weight=4)` asks for exactly 4 CPUs (a range is the CLI's) and answers with them:
`held cpu 4 of 12 CPU: CPUs 2,10,3,11, released when you end (holder pid 5512). Run on them: ...`. A grant held
through the tool confines nothing by itself: run the command on those CPUs and sized to them, `systemd-run --user
--scope -p AllowedCPUs=2-3,10-11 -- nice -n 19 CMD` (or `taskset -c 2-3,10-11 nice -n 19 CMD`) with
`CARGO_BUILD_JOBS`, `RAYON_NUM_THREADS` and `GOMAXPROCS` set to 4, which is what `vybelog lock run` does by itself.

**From a shell.**

```
vybelog lock run --lock vm --lock memory=26 --wait 600 --purpose "W6 VM exit" -- ./run-exit.sh
vybelog lock list [NAME]
vybelog lock release [NAME] [--agent A | --holder H | --pid N]
vybelog lock break NAME [--force]
```

`run` takes the locks in the fixed order, runs the command, passes its exit code through (128 plus the signal if
it was killed), and releases when it ends, because it is the holder. It exits 8 without running the command if the
locks were not free within `--wait`, saying what it last waited on. When it holds `memory` it runs the command under
`systemd-run --user --scope -p MemoryMax=<weight>G -p MemorySwapMax=0`, so a process that outgrows its declaration
is stopped alone instead of the kernel choosing a victim. When it holds `cpu` (`--lock cpu=2..8`, or `cpu=4`) it says
on stderr which CPUs it was granted, adds `-p AllowedCPUs=<the CPUs>` to the same scope, so that `nproc`, cargo,
Go, Flutter and the JVM see only those, runs the command at nice 19 (`--nice N` for another level), and sets
`VYBELOG_CPUS`, `CARGO_BUILD_JOBS`, `RAYON_NUM_THREADS` and `GOMAXPROCS` to the number granted and `VYBELOG_CPU_LIST`
to the list. Where a user cgroup with the controller is not available (not under a systemd user manager, or
`memory` or `cpuset` not in the manager's `cgroup.controllers`) it says so on stderr: the memory then runs uncapped,
and the CPUs are pinned by affinity only (`taskset`), which the command could undo. `--no-cap` opts out of both, and
silences both; the command is still told how many CPUs it has. Killing `run` with SIGKILL frees its locks (the kernel closes them) but leaves the command running;
SIGTERM, SIGINT and SIGHUP are passed to the command and it is waited for. `break` is for a person: it removes the
record of a dead holder, and signals a live one (and its process group, as `release` does) only with `--force`, after saying whom it is cutting off. It signals
only a process whose live identity is the one the holder recorded (pid, start time, boot and pid namespace): where
the number now belongs to some other process, or the owner file was written in another pid namespace, it says
`not signalling` and does nothing to it.

**Pid namespaces.** A pid and its start time mean something only inside the pid namespace they were taken in
(`/proc/self/ns/pid`, recorded as `pidns` with every identity: owner files, hold records, harnesses, running
entries). A reader in another namespace (a sandbox with its own `/proc`) cannot tell a live holder from a gone one
by its pid. So every holder also keeps a **live lock**, `<name>.live.<holder>`, locked for as long as it lives,
waiting or holding, and its record says so (`live_lock`): whether the holder is alive is read from that lock, which
reads the same from every namespace. A holder of another namespace is
then shown held or waiting, `pid N of another pid namespace (UNKNOWN here; alive by its lock)`, keeps its place in a
queue, and stops new cpu grants when it is a waiting `heavy`; once its lock is gone it is `DEAD` and the next request
sweeps it. Its pid is still never signalled from here: `break` leaves a live one alone even with `--force` and says
to run it from the holder's own namespace. A record with no live lock (written by an earlier build) is judged by its
pid as before: from another namespace it is `UNKNOWN`, and nothing is cleared, signalled, stamped dead or pruned on
that word.

**What is on disk.** For `memory`: `memory.gate`, `memory.slot.0` to `memory.slot.47` (kernel locks, never
deleted), one `memory.owner.<holder>` JSON file per hold or queued request, which is reporting only, and its
`memory.live.<holder>`, locked by the holder while it lives. For `cpu` the slots are named by CPU number
(`cpu.slot.2`, ...), and `cpu.gate` is also taken by `heavy` for the moment it checks that no CPU is held. A holder
killed with SIGKILL leaves its record behind; `list` marks it `DEAD`, its share is already free, and the next
request for that name sweeps it. A new holder has 5 seconds to write its first record (a loaded machine can be
slower); past that the request fails with "the holder process did not start; nothing was taken", and the holder's whole
process group is killed (the holder leads its own, so a wrapper executable named by `VYBELOG_HOLDER_EXE` cannot
survive it), the holder is reaped and its record removed first, so that error is never followed by a lock held for
nobody.

**Install (docs/06 §5.6; §3.11 is the procedure).** Optionally write `resources.toml` into the lock directory, only
where none exists (`install.sh` does not write it; the built-in table applies without one); register `hooks/vybelog-subagent-stop.sh` as the `SubagentStop` hook;
add `mcp__vybelog__hold` and `mcp__vybelog__recall` to the identity hook's matchers so a hold names its agent and a read its asker; give the systemd unit
`KillMode=process`, so that restarting the server does not end holders that belong to running agents.
The server re-executes its own binary (`vybelog-mcp __hold <json>`) to make a holder; no other binary is needed.

**Stopping the server.** `systemctl stop` (SIGTERM) and Ctrl-C (SIGINT) stop it the same way: it stops accepting,
gives calls in flight five seconds to finish (a wait for an answer does not end by itself, so it is cut then), logs
`exiting` if any were cut, and exits with success, well inside the unit's `TimeoutStopSec=10`. A `hold` still
waiting for a lock is given one more second and then left: its caller gets no answer, and the holder it started
keeps its place. It signals no holder process: with `KillMode=process` they keep running, and keep their locks.

### 3.14 What is running

Processes an agent starts and leaves running (an object-store node, an emulator, a dev server) are recorded in a
directory of small JSON files, one per process: `VYBELOG_RUNNING_DIR`, default `/tmp/vybelog-running-<uid>`
(created `0700`, and refused if it belongs to another user). Read them with `cat` and `jq`, or:

```sh
vybelog running                       # live and orphaned entries, orphaned first
vybelog running --track T --all       # one track's, and the dead ones too
```

Each line is at most 200 characters: id, state, pid, purpose, who stops it and the stop command, what it holds.
A state is `live`; `ORPHANED` (running, but its owner agent has ended or its owner track is closed: the
coordinator stops it); `dead` (gone, or its pid now belongs to another process); or `unknown` (the entry was
recorded in another pid namespace than the reader's, or its file could not be read). Dead entries are kept for six
hours and then pruned by the next read; an `unknown` one is never stamped dead or pruned, and an unreadable file
(a torn write) is listed with its id and the `forget` command instead of being skipped. vybelog never runs a stop
command: it shows it, with who should.

**Recording.** From an unsandboxed shell, because that is where long-lived processes are started and where the
host's pids are visible:

```sh
vybelog running start --purpose "object-store node" --holds 3900,/tmp/g -- objstore server -c g.toml
vybelog running add --pid 4121 --purpose "emulator" --stop "adb emu kill"     # a daemonising launcher
vybelog running forget prc-3f2a9b1c4d5e                                        # once it is stopped
```

`start` records itself and then `exec`s the command, so the recorded pid is exactly the process's. `add` checks
the pid against `/proc` and echoes the command line it found. Without `--stop` the stop command is `kill <pid>`.
`--track`, `--agent` (or `VYBELOG_AGENT`) say who owns it; the owner's harness (`claude` or `agy`) is found among
the process's ancestors, or given with `--harness-pid`.

**From inside the Bash sandbox**, an agent calls `hold(action="register", port=3900, purpose=...)`. The sandbox
has its own pid numbers, so the server confirms the process on the host: a **port** the process listens on
(found through `/proc/net/tcp` and the socket inodes, the oldest holder if workers share it), or a **pid** whose
host command line contains the `command` given (four characters or more) and that runs as the server's user. The
process must also be the caller's: it descends from the caller's harness process (the parents are walked in
`/proc/<pid>/stat`), or, where no harness is known for the caller, any ancestor of it runs inside the caller's
project directory (as registered for the project). On the port path only listeners that satisfy that are considered, so
another project's dev server on the same machine is not taken for the caller's. Anything else is refused with a
line that names `vybelog running add`; a process started detached (its parent gone) is refused the same way and
is recorded from a shell. The recorded stop command is `kill <host pid>`, and the entry keeps the harness, so it
is shown `ORPHANED` when the harness ends.

**What `register` refuses, and what to do instead.** Because a registered process must descend from the caller's
harness process, `register` refuses: `nohup cmd &` from a Bash call that has already returned (the shell is gone
and the process has been reparented); `setsid` and daemonising launchers; and every registration from a client that
reaches the server through a proxy (the server cannot tell whose harness the caller has). Start a long-running
process with the harness's own background run (for Claude Code, the Bash tool's `run_in_background`), which keeps it
a descendant of the harness, and then register it. A process that cannot be started that way is recorded from a
shell with `vybelog running add --pid <pid> --harness-pid <harness pid> --purpose ...` (above).

**Who stops it.** A process owned by an agent is orphaned when that agent ends: the `SubagentStop` hook marks
the agent's entries, and an entry whose recorded harness process has exited is orphaned on its own. A process
owned only by a track belongs to the track's next agent and is orphaned once the track is closed. When the graph
cannot be reached, or does not know a track, `vybelog running` treats the track as open and says so.

Entries do not survive a reboot in any useful sense (the boot id differs, so they read `dead` and are pruned).
Nothing here changes the graph, the server or an installed hook; the design is `06-coordination-and-resume.md` §6.

### 3.15 Ready to push

A commit that passed its checks and waits for someone to push it is a finding about a commit, so it goes in the
graph; whether it has been pushed is git's to say, so it is never stored. **Nothing in vybelog pushes, fetches or
writes to a repository.**

```
remember(kind="push", track="schema/sc5c4",
         text="READY TO PUSH service main at 1a2b3c4: the server half of the new endpoint",
         config_values={repo: "/home/me/service", branch: "main", commit: "1a2b3c4",
                        after: "models, platform"},
         method="cargo test --workspace (412 ok), clippy -D warnings, fmt --check")
```

`repo` (an absolute path), `branch` and `commit` (hex, short is fine; stored in full) are checked before anything
is written: a git repository, an existing local branch, a commit that resolves. A commit that is not the branch's
tip is written with a warning. `after` lists repositories (path or directory name) or entry ids to push first.

```sh
vybelog pushes                       # or recall(query="pushes"); --track T, --project P, --max-tokens N
```

The read asks git, for each standing entry (at most 200 looked at, 20 listed), whether the commit is an ancestor
of `<branch>@{upstream}` (`rev-parse`, `merge-base --is-ancestor`, `rev-list --count`: read-only; two seconds per
entry, five per read). Pushed entries are counted and left out. The rest are listed in a safe order (`after`
first, then oldest first), one line each: id, repo, branch, short commit, writer and track, the checks, each
`after` with `(pending)` or `(clear)`, and a flag: `MOVED` (the branch is `N` commits past the entry), `UNKNOWN`
with why (repository unreadable, branch or commit gone, no upstream), or `CYCLE` (reported, never resolved).
Entries past the budget are named by id. Remote-tracking refs are as fresh as the last fetch or push from this
machine, so a push made from another clone shows as pending until this one fetches. To drop an entry that will not
be pushed, retract it with `link` (`retracts`, with a reason).

### 3.16 Routing

Which model, effort and harness a step goes to, and how the choice has done (`06-coordination-and-resume.md` §8).

**The table** is configuration. The defaults are compiled in from `crates/vybelog-graph/src/routing/defaults.toml`
(`vybelog route check` lists them). A project may have its own file, `~/.config/vybelog/route/<project>.toml`
(`$VYBELOG_ROUTE_DIR` moves the directory): `version`, `because`, an optional `[pin]` and `[[rule]]`s tried before
the defaults'. `[profile]`, `[tiers]`, `[review]`, `[gate]` and `[escalate]` are refused in it, and so is a rule
with the id of a default rule. A malformed file makes `route` fail with the file's name and the reason, and so
`resume` on an open track of that project (errors propagate); `vybelog route check` finds it first.

**A step's profile** is a `## profile` section in the brief or the newest handoff (the handoff's wins):

```
## profile
kind: build
risk: security, money
novelty: settled
size: medium
unknowns: none
spawn: schema step 3: add the export keys
```

`spawn` names the one subagent whose stop records the step (§3.12); it is not part of the route. Words are lowercased and folded, then read through the aliases (`review` is `verify`, `authorization` is
`security`). A word outside the vocabulary is left out and named in the route's reasons. The `## scope` of the
brief (paths, one or more to a line) and the `## commits` of the handoff (a commit per line, and an absolute
repository path on a line sets the repository for it and the lines after) are what escalation reads for files
outside scope.

**Reading a route**: `recall(query="route", track=T)` or `vybelog route --track T`. It gives harness / model /
effort, flags, the review the step ends in, the coordinator's gate, one reason per line (the profile, the rule and
the first sentence of its `because`, a pin, an escalation with the measurement, question or commit behind it) and
the outcomes behind the rule (`n of m steps passed first time`, and "weak" under five). `resume` prints the first
line of it, `next step: <harness> / <model> / <effort>: <rule>`, on an open track; `vybelog resume` prints it too
(the commits escalation reads are looked up in the directory the command is run for, or `--project-dir`).

**A pinned project** routes every step of a default rule to its pin, except the kinds in `pin.except`; the route's
rule is then `pin`. A project's own rules are never pinned. Outcomes are recorded for pinned projects too.

**Escalation** moves the next step one tier up when the track's last recorded step ran below the top tier and
either its `exit_failures` reached the threshold (2), it opened a question in the track that is still unanswered,
or a commit of the handoff touches a file outside the brief's `## scope`. It is derived on every read, so it needs
no state and ends by itself: the step after is routed by the table again. A commit that cannot be read (no
repository known, git failed) is not counted, and the reasons do not say so; give the repository path in
`## commits`. Its `git diff-tree` runs in the environment every read of a repository here uses (no lock, no
prompt, no index rewrite, no lazy fetch of a missing object from a partial clone's remote).

**Recording outcomes**, for any step, by whoever knows how it went:

```
remember(kind="outcome", track=T, text="<one-line verdict>",
         config_values={harness, model, effort?, rule?},
         measures={steps, context_tokens, wall_min, exit_failures, review_rounds, defects})
vybelog route outcome --track T --model sonnet --verdict "..." --measure exit_failures=1
```

A step is the track's Experiment after its newest handoff (else its brief), under the configuration
`{harness, model, effort}`; recording again for the same step and configuration adds measurements to it (leave
`effort` out to add to a step the hook recorded). Each measure is a `Measurement` with `n` 1, linked `yields` from
the step, which `tests` the claim of the rule that routed it (`rule` in `config_values` names it where the track's
current route is not the one the step had; it must be a rule of the defaults or the project's table, or `pin`
where the project has one: any other is refused, naming the known rules, and nothing is written). That claim reads "rule <id>: <reason>. Recorded: p of n steps passed
first time (models)", where passing means no exit failure, at most one review round and no defect found later; each
outcome writes a new one that supersedes the last, `measured-by` the measurements of the step just recorded (the
`supersedes` chain carries the earlier steps', so the edges an outcome adds do not grow with the steps before it),
`n` the steps. An outcome is written in one transaction, after all its reads, and while it holds a lock of the
Dolt server on its rule and project: two outcomes recorded at once for one rule take turns, so the second
supersedes the first's claim and the rule keeps one active claim. A writer on the MCP tool or the CLI that cannot
get the lock within five seconds writes without it, and the next outcome of the rule supersedes every active claim
it finds. The hook waits for the lock only for what is left of its two seconds, and if it is still held then
writes nothing. Recording an
outcome reads no escalation facts (escalation changes the model of a route, never its rule). So `recall(query="weak")` lists the rules resting on fewer than five runs, `recall(query="evidence",
node_id=<claim>)` the measurements of the step that claim recorded (`recall(query="history", node_id=<claim>)` lists
the claims it superseded, each measured by its own step's). `vybelog route seed [--project P]` writes the first claim of every rule that
has none, with `n` 0, so a project's rules are weak from the start.

**The hook.** `SubagentStop` reads the subagent's own transcript (at most two seconds) and, when its role is
the spawn an open track's brief names (§3.12) in the project its directory belongs to (§3.11), records the model,
tool calls, final context and wall time as above, with no effort. It needs the graph (`VYBELOG_DOLT_URL`, which `hooks/vybelog-subagent-stop.sh` sets to the live address
when unset); releasing locks and processes still needs no database, and the script's 3-second timeout bounds
the whole hook. A subagent no brief names (by its whole description, §3.12), or whose transcript
cannot be read, records nothing. The track is found among the project's open tracks only (closed tracks' notes are
not read): their names, then their briefs and handoffs. Beyond 1,000 open tracks (or 1,000 of their briefs or
handoffs) the lookup is cut, and a cut lookup chooses nothing: the hook records nothing.

**Not built**: the review step itself (the route says which review the step ends in; the reviewer records its
verdict as a claim on the step's Experiment with `remember` and `link`), and `finish` routes (shown by `route`,
not run).

### 3.17 Other harnesses: identity, directives, agy

Claude Code gets its identity, its track and its first read from hooks (§4). A harness without those hooks (agy
is the one here) gets the same three things from its configuration and its rules files. Design:
`06-coordination-and-resume.md` §9.

**Identity.** An agent declares itself in its endpoint URL, which every MCP client configuration takes:

```
http://127.0.0.1:8377/mcp/demo?agent=b2-argon&track=build/b2
```

and, for a client that sends headers, in `X-Vybelog-Agent` and `X-Vybelog-Track`. Percent-escapes work
(`track=build%2Fb2`); a blank value, or one over 191 characters, declares nothing. The agent is resolved as:
an explicit `agent` argument, then the header, then the URL, then the server's `--agent-name`. The track:
an explicit `track` argument, then the header, then the URL, then the track the agent bound itself to by calling
`resume`, then the open track whose brief names its role as the spawn (or whose name it is, exactly), then none; a
role that only starts with a track's name no longer matches (§3.12). Every write says which rule decided
the track on its result line (`track build/b2 (declared by the request)`). The declared name is the writer's
name, so `recall(query="by_agent", agent="b2-argon")` finds the agent's nodes as it does a Claude Code
subagent's. `resume` binds any caller that is not the server's own default name, so an agent that declared
`agent=b2-argon` and no track can call `recall(query="resume", track="build/b2")` first and its later
writes attach there.

**agy's configuration.** agy reads MCP servers from `mcp_config.json`: user level (`~/.gemini/config/mcp_config.json`)
and the workspace's `.agents/mcp_config.json`. An HTTP server's URL is the `serverUrl` key, and headers go in a
`headers` object beside it. This was checked against agy 1.4.7 in a scratch workspace:

- **Precedence.** A workspace entry with the **same name** as a user-level entry is ignored; the user-level one
  wins. A workspace entry under its **own name** is read, but alongside the user-level one, so the agent then has
  two vybelog servers.
- **Recommendation.** Register vybelog for agy only per run, in the workspace file, under its own name (for example
  `vybelog-run`), and keep no user-level `vybelog` entry for agy. The coordinator writes the file per agy run, into
  that run's worktree, so the identity is fixed before the model has said a word.
- **Where the workspace file is read.** In a git work tree, a workspace entry under its own name was read. Whether a
  plain directory is read at all was not tested, so run agy from a git work tree, which a coordinator's worktree
  always is.
- **Headers.** `agy mcp add --header "K: V"` writes them as a `headers` object beside `serverUrl`, and agy sends
  them on every request, so `X-Vybelog-Agent` and `X-Vybelog-Track` work from the workspace file as well as the
  URL's query.
- **What agy sends first.** Its first request is an MCP `server/discover` call (header
  `Mcp-Method: server/discover`); on a 404 it probes `/.well-known/oauth-protected-resource`.

```json
{
  "mcpServers": {
    "vybelog-run": {
      "disabled": false,
      "serverUrl": "http://127.0.0.1:8377/mcp/demo",
      "headers": {
        "X-Vybelog-Agent": "b2-argon",
        "X-Vybelog-Track": "build/b2"
      }
    }
  }
}
```

The identity can equally be in the URL (`.../mcp/demo?agent=b2-argon&track=build/b2`) instead of the headers. Do not
put the file in the repository: it names a run, not the project. Add `.agents/` to the worktree's local exclude.

**Rules files.** agy loads `GEMINI.md` and `AGENTS.md` and no `CLAUDE.md`. What the hooks would have said goes
in one of them, in the project root, kept short:

```markdown
# Shared graph memory (vybelog)
- A graph of decisions, findings and open questions is available as the `vybelog` MCP tools
  (`recall`, `remember`, `link`, `branch`, `hold`). Nothing will be injected into your context.
- Your first call is `recall(query="resume")`: it returns your track's brief, the last handoff, open
  questions with their answers, and what is held or running for you.
- Cite a node id only from the write that returned it. Never write clock times in node text.
- When you need a decision, write it as `remember(kind="question", ...)` and carry on with your own
  recommendation. Before you rely on it, call `recall(query="await_answer", node_id=...)`. One call waits
  50 s; call again to wait longer.
- A line starting `DIRECTIVE` at the top of a result is an instruction addressed to your track. Follow it.
- Take shared machine resources with `hold`; record anything you leave running with `hold(action="register")`.
- End your step with `remember(kind="handoff", ...)`: what is done, the commits, the very next action under a
  `## next` line, what you leave running. Write it before you stop for any reason, including your quota.
```

**What a brief for a non-Claude agent must carry,** because no hook will say it: its track and the id of its
brief; the project endpoint (and that the configuration already names its agent and track); that nothing will
be injected, so `resume` is its first call; the handoff it must end with; the question protocol above; and what
to do near its quota, which is to write the handoff first. The coordinator follows the run with
`vybelog watch --track build/b2` (§3.10) and speaks to it with `remember(kind="directive",
track="build/b2", text=..., rationale=...)`.

**Directives.** A directive is a decision addressed to a track, not a message: it is recorded, so the history
shows what the track was told and why. `remember(kind="directive", track=X, text, rationale)` needs the track
named in the call and refuses a track nobody briefed, and a closed one (naming the close; a new brief reopens it).
While it stands, every tool result an agent of that track
receives starts with `DIRECTIVE <id> for track X, until your next handoff: <first 200 characters>` (at most two
such lines, then one line `and also <up to three ids> (+N more)`); `resume` shows them in their own place; and an `await_answer` that is
already waiting returns early when one lands. It stands until that track writes a handoff, or until the
directive is superseded or retracted (`link`, with a reason). Claude Code subagents are still reached with
`SendMessage`; the directive is the record, and the route to agents that have none.

**Guessed ids.** `remember` flags a cited id that no node has (`dec-... cited here, but no node has that id`), and
`recall(query="node")` on a missing id says it may not be written yet. The text is written either way: a
warning, not a refusal, because the node may be written next.

### 3.18 The owed register

Owed work is what a step leaves that no running step will do: a gap, a stopgap accepted to save cost, a follow-up.
Each item is a claim with an `OW-<n>` id, numbered per project, never reused; every state is derived when it is read
(docs/07). The design is in `07-owed-register.md`.

**Recording and discharging, over MCP.** Every write is an existing call:

```
remember(kind="owed", text="drop the shim once the generator emits the field",
         config_values={areas: "crate-a, crate-b", trigger: "with the next generator change"},
         links=[{edge: "derived-from", to: "dec-3f2a9b1c4d5e"}, {edge: "waits-on", to: "OW-11"}])
    -> OW-1243  clm-...  owed item recorded in project <p>
link(edge="takes", from="<the track's brief>", to="OW-1243")               # a track takes it
remember(kind="claim", text="...", config_values={repo, branch, commit},
         links=[{edge: "supersedes", to: "OW-1243", reason: "done in 4f2a9c1"}])  # done; pushed read from git
remember(kind="decision", text="...", rationale="...",
         links=[{edge: "retracts", to: "OW-1243", reason: "kept as built"}])     # closed without a build
remember(kind="owed", ..., links=[{edge: "supersedes", to: "OW-1243", reason}])    # replaced by a new item
link(..., void=true, reason="...")                                         # undo any of them
```

An owed item needs a project (`/mcp/<project>`) and is recorded on `main` only: a number taken on a Dolt branch
would conflict with `main`'s at the merge. `OW-<n>` works wherever a node id does, in the caller's project;
`<project>:OW-<n>` from anywhere. `takes` is refused from anything but a track's brief, and `takes` and `waits-on`
from or to anything but an owed item where the design says so. A handoff discharges items with `supersedes` links
written with it.

**Reading.** `recall(query="owed")`: the items still owed, newest first, within the budget, the rest counted and named;
`subject` words filter the text, areas and trigger, and the words `open`, `waiting`, `taken`, `returned`, `done`,
`unpushed`, `closed`, `replaced`, `unclassified` (imported open, unsettled), `all` and `counts` choose states; `track` gives what a track takes, left, or could
reach by its areas; `node_id` gives one item in full. `recall(query="node", node_id="OW-12")` starts with the item's
id and state. `resume` lists, one line each, the items the track takes and the open items in its areas: the
`areas:` line of the brief's `## scope` section if it has one, otherwise every known area its brief names, which on
a brief that names many repositories is many items (431 for one track in a real register; write the `areas:` line).
`believe` names matching items as `[OW-12 open] recall(query="node", node_id="OW-12")` lines in at most a third of
its budget. The session briefing gives the counts.

**The CLI**, for the coordinator and for people (`--project`, default the working directory's):

```sh
vybelog owed list [WORDS...] [--track T] [--area A] [--max-tokens N]   # state words as in the recall query
vybelog owed show OW-12
vybelog owed counts
vybelog owed add "text" --area crate-a --trigger "..." [--waits OW-11] [--source dec-...] [--track T]
vybelog owed take OW-12 OW-13 --track T      # takes edges from T's current brief
vybelog owed wait OW-12 --on qst-... | --ask "question for the user"
vybelog owed done OW-12 [--repo PATH --commit SHA [--branch B] | --claim clm-...] "what was done"
vybelog owed close OW-12 --reason "..."
vybelog owed replace OW-12 OW-13 --by OW-20 --reason "..."
vybelog owed undo OW-12 --edge takes|waits-on|discharge --reason "..."
vybelog owed import FILE [--dry-run] [--areas-from DIR] [--areas a,b] [--unclassified open]
vybelog owed export --markdown [--no-git] > register.md
```

**Commit trailers.** `Owed-Done: OW-12` discharges an item with the commit as its evidence, and `Owed:` records one
at the commit that accepts a stopgap (§5). The post-commit hook needs no change.

#### Moving a register file into the graph

For the coordinator of a project that keeps its owed work in a Markdown register: sections `## <n>. <title>`, rows
in tables whose first column is `Id` and whose ids are `OW-<n>`, or list items `- OW-<n>, ...` (docs/07 §8). Do it
once, after the upgrade, at a moment no agent edits the file or records owed work in the project.

1. **Dry run.** `vybelog owed import <file> --project <p> --areas-from <the project directory> --dry-run`. It
   writes nothing and prints the rows per state, every row it cannot classify with the phrase that stopped it, the
   list items with no id, the cited node ids found in the graph and not, and how many rows name an area.
2. **Settle what it could not classify.** Either edit those rows in the file so a status phrase says what they are,
   and run the dry run again, or import them as open with `--unclassified open` and settle them in the graph
   afterwards: `vybelog owed list unclassified` lists them, and each is closed, discharged or left open as its
   row says. A list item with no id is not imported; give it an id in the file or record it with `owed add`.
3. **Import.** The same command without `--dry-run` (and with `--unclassified open` if chosen). The ids are the
   file's, the gaps stay gaps, and the next item recorded takes the highest id plus one. Importing again writes
   nothing, so a run interrupted half way is finished by running it again.
4. **Check the counts against the file.** `vybelog owed counts` against the dry run's per-state counts: open plus
   unclassified plus returned plus taken is the open count (returned and taken show as *returned*, naming the track
   or run the file named); waiting, done and closed match their own lines, except that an item waiting on an item
   already done shows as open. `vybelog owed export --markdown` lists every item under its state, for a person to
   read against the file.
5. **Take what the file says is taken.** Rows the file says a track has taken import as returned, naming what the
   file said. For each one still running, link `takes` from that track's brief (`vybelog owed take OW-n --track T`).
6. **From now on, only through the tool.** New items with `remember(kind="owed")`, `vybelog owed add` or an `Owed:`
   trailer; discharges as above. Nobody edits the file.
7. **Replace the file.** Either with a generated snapshot (`vybelog owed export --markdown > <file>`, regenerated
   when wanted, with a first line saying it is generated and from where), or with a pointer: a short file naming
   the project, `recall(query="owed")` and `vybelog owed list`.
8. **The agents' instructions.** Replace whatever told agents to append rows to the file with lines like these:

   ```
   Owed work (a gap, a stopgap accepted to save cost, a follow-up no running step will do) is recorded with
   remember(kind="owed", text, config_values={areas, trigger}), which returns its OW-<n>; never by editing a file.
   recall(query="owed") lists what is owed; recall(query="resume") shows what your track takes and what is open in
   its areas. Discharge an item with a claim that supersedes it (name the commit in config_values repo, branch,
   commit) or an `Owed-Done: OW-<n>` trailer; close one with a decision that retracts it, with the reason.
   A brief takes items with `takes` links, or `vybelog owed take OW-n --track T`.
   ```

### 3.19 opencode

opencode gets what Claude Code gets from the hooks (§4) from one plugin, `harnesses/opencode`, which works in every
project on the machine. It has two parts in one package:
- **the server part** runs in opencode's server and does for each session what the hooks do;
- **the TUI part** is an interface to the graph inside opencode's terminal interface.

The design is in `08-opencode.md`. The plugin is built against opencode
2.5.1.

**Before installing.**
- **The server and CLI of this build.** The plugin needs this build of `vybelog-mcp` running, since it reads the JSON
  API and event stream under `/api/v1`. It also needs this build's CLI.
- **The lock directory moves** in this build (§3.13). Put it in as §3.11 says, at a moment when no lock is held.

**Install.**

```sh
./scripts/install.sh --opencode                       # Claude Code's parts as before, and the plugin
./scripts/install.sh --opencode --no-hooks --no-mcp   # the binaries and the plugin only
opencode service restart                              # opencode's background server loads plugins as it starts
```

The install needs Bun on `PATH` (<https://bun.sh>) for the plugin's packages; opencode then runs the plugin on its
own Bun. Besides the binaries, `--opencode`:
1. **Packages.** It runs `bun install --frozen-lockfile` in `harnesses/`. With `--no-build` it skips this and needs a
   `node_modules` already there.
2. **The version.** It compares `opencode --version` with the version the plugin pins (`@opencode/plugin` in
   `harnesses/opencode/package.json`), and prints a NOTE when they differ.
3. **The link.** It links `~/.config/opencode/plugins/vybelog` to `harnesses/opencode`.
   - opencode loads every plugin in that directory, in every project, and `opencode plugin list` shows it.
   - Anything already there that is not a link is left alone, and the installer stops.
4. **The settings file.** It writes `~/.config/vybelog/harness.toml` only where there is none, and only when
   `MCP_BIND` or `BIN_DIR` is not the default, to name that server and CLI.

**What it leaves alone.**
- It honours `$XDG_CONFIG_HOME` for both paths.
- It never edits opencode's configuration file and registers no MCP server there. The plugin registers `vybelog`
  itself, as `<server>/mcp/<project>`, for each directory opencode opens. The project is derived as `vybelog
  project-name` derives it (§3.7).

**The checkout is the plugin.**
- Keep the checkout where it is.
- After a `git pull` there, restart opencode's background server and the TUI to load the new code.
- A branch checked out there is what opencode runs at its next start, so install from a checkout kept for the
  purpose.

**Rollback.**

```sh
./scripts/install.sh --remove-opencode   # removes the link and nothing else
opencode service restart
```

- **The settings file stays:** it holds what was chosen, and other harnesses read it. Delete it by hand if you want
  it gone.
- **The graph is untouched.** What opencode sessions wrote stays in it, attributed to them.
- **The binaries** roll back as §3.11 says.

**Settings.** One file, `~/.config/vybelog/harness.toml`, read by both parts. `08-opencode.md` §6.2 shows the whole
file with its defaults.
- **No file is fine:** every key has a default.
- **The settings screen** (`/vybelog-settings`) is drawn from the same schema. It writes the file whole, in one
  rename, and keeps keys it does not know.
- **A bad file:** a file that does not parse, or a key with a wrong value, is listed at the top of the settings
  screen, and the default stands for what was wrong.

| Section | What it sets |
|---|---|
| `connection` | `server`, vybelog-mcp's address for MCP and the API (default `http://127.0.0.1:8377`); `vybelog_bin`, the CLI (default `~/.local/bin/vybelog`; `$VYBELOG_BIN` wins) |
| `scope` | the project (empty: from the directory), track and branch the interface reads, or `all_projects` |
| `identity` | who the interface's own writes are attributed to (default `$USER`), and whether each write is confirmed first |
| `agent` | what sessions get: the briefing and its size, subagent text, live directives, `wake_on_answer` (`idle` or `off`), commit seeding, shell identity, and `mcp_timeout_s` (default 120, above one 50 s `await_answer`) |
| `notify` | the events that raise a toast (and a desktop notice when the terminal is not focused), and how many minutes a lock wait lasts before it does |
| `interface` | the first view, the views shown, rows per page, the explorer's first lens and depth |
| `ambient` | what the status item shows, and the sidebar |
| `advanced` | voided edges and raw configurations shown; the branch merge and the forced lock break offered (both off) |

**When a change takes effect.**
- **The server part** reads the file when opencode's background server loads a project, and unloads a project after
  60 idle minutes. A change to `connection`, `scope` or `agent` reaches sessions after `opencode service restart`.
- **The TUI part** reads it when the TUI starts. What the settings screen saves applies at once to notifications,
  the sidebar, identity and the advanced options; the rest applies at the TUI's next start.

**What the plugin does in each session.**
- **The MCP server.** It registers `vybelog` for the directory's project, with Code Mode off.
  - The tools are `vybelog_recall`, `vybelog_remember`, `vybelog_link`, `vybelog_branch` and `vybelog_hold`.
  - vybelog's instructions reach the system prompt.
  - A call is cut after `agent.mcp_timeout_s`.
- **Who is writing.** It fills `agent` on `remember`, `hold`, and a `link` that voids.
  - A main session is `main@<session id>`.
  - A subagent is `<description>@<session id>`: the subagent tool's description, written as a slug. A brief's
    `spawn:` therefore binds the subagent to its track.
  - A subagent's `recall` carries `caller`.
  - A call the plugin did not see is named `opencode@<session id>` by the server (docs/06 §2.3).
- **The briefing.** On a session's first prompt, its instructions block `vybelog` gets what is unresolved in the
  project, within `agent.briefing_tokens`.
  - A subagent gets its track and step, as `vybelog-subagent-start.sh` gives a Claude Code subagent.
  - The block survives compaction.
- **Directives and answers.**
  - A directive to the session's track refreshes the block, so the agent sees it at its next step.
  - An answer to a question the session asked wakes the session if it is idle (`agent.wake_on_answer`). A busy
    session sees the answer in its block.
- **Commits.** A `git commit` through the shell tool that exits 0 is folded into the graph by `vybelog hook
  post-commit`, as §4's post-commit hook does.
- **Shell identity.** Shell commands the agent runs get `VYBELOG_AGENT_NAME`, `VYBELOG_AGENT` and
  `VYBELOG_SESSION`, so `vybelog lock run` and `vybelog running add` name it.
- **Session end.** A subagent's session that ends, and any session that is deleted, releases its locks and
  recorded processes, and the step's outcome is written (docs/06 §5.3).
- **References.** A `vybelog:<id>` or `vybelog:OW-<n>` in a prompt gets a short account of that node added for the
  model: at most five, 600 characters each.
- **Skill and commands.**
  - A `vybelog` skill holds the protocols, loaded only when needed: resume first, the handoff, the question
    protocol, owed work, locks.
  - The commands are `/vybelog-resume <track>`, `/vybelog-handoff`, `/vybelog-owed <text>` and
    `/vybelog-ask <question>`.

With vybelog down, each of these is silent, and the session runs as if the plugin were absent. Nothing waits more
than 5 s, the bound on the first briefing.

**The interface.**
- **The status item**, on the home screen and under the prompt, reads `vybelog ● ?2 ⚑1 ✕1 OW14 heavy`: health, open
  questions, directives in force, contradictions, owed items, and what this session holds. Its health mark:
  - `●` means up;
  - `◔ slow` means the server is there but did not answer the status read within its bound;
  - `● graph down` means the server is up and Dolt is not;
  - `○ down` means there is no server at `connection.server`.
- **The sidebar** shows the session's agent name and track, the track's next step, and the nodes the session wrote.
- **Notifications** are the toasts `notify` chooses.

| Command | Opens |
|---|---|
| `/vybelog` | the views: Inbox, Tracks, Owed, Machine |
| `/vybelog <id>` | the graph explorer at that node |
| `/vybelog-panel [<id>]` | the explorer beside the chat |
| `/vybelog-find` | the node finder |
| `/vybelog-settings` | settings, with compute resources |
| `vybelog: merge a branch into main` (palette) | a branch merge, with `advanced.branch_merge` on |

**Keys.** Inside the interface, the footer shows the keys that apply; `08-opencode.md` §7.4 lists them all.
- `esc` goes back.
- `x` lists every action of the selected row.
- In the explorer, `tab` switches Focus and Lineage, `M` draws the Map, `i` shows impact, `m` then `p` draws a
  path, `t` shows the track's story, `L` changes the lens, and `y` copies `vybelog:<id>`.
- Every key can be rebound in opencode's keybind configuration, by its command id.

**Compute resources.** The settings screen's compute resources section shows the lock table in force on this
machine, read live. It is the table `vybelog lock check` prints (§3.13): `resources.toml` in the lock directory,
or the built-in table where there is no file.
- **What it shows:** each resource's capacity, what is held and what is queued, the CPU pool and reserve by core,
  and the heat gate.
- **Editing (`e`).** It opens the file's text, or the built-in table's for a first file.
  1. **Check:** `ctrl+s` checks it with the lock crate's parser.
  2. **Review:** the diff, and what the new table would do to what is held and queued now.
  3. **Write:** Enter asks for a reason, writes the whole file by rename, and records the edit in the graph as a
     decision.
- **Refusals.**
  - A file changed since it was read is refused: reopen it and edit again.
  - With the graph down the editor refuses, since saving records a decision. A hand edit and `vybelog lock check`
    still work then.
- **What a change does.** A raise reaches requests already waiting. A cut ends at once a request the new table can
  never grant (§3.13).
- **The Machine view** (`4` in the views) lists locks, `cpu` grants with their CPUs, the queue and recorded
  processes.
  - It releases a lock.
  - It breaks one by force only with `advanced.lock_break`: a dry run first, naming whom the break cuts off.
  - It shows a process's stop command and never runs it.

**Troubleshooting.**
- **Nothing of vybelog shows: no status item, no `vybelog_*` tools.** In order:
  1. `opencode plugin list` lists `.../opencode/plugins/vybelog`. If not, run the install again.
  2. `ls -L ~/.config/opencode/plugins/vybelog/package.json` succeeds. A link left dangling by a moved checkout
     loads nothing.
  3. The background server loads plugins when it starts: `opencode service restart`.
  4. A plugin that fails to load is logged. Run `opencode --standalone --print-logs --log-level debug` in the
     project and read what it says about `vybelog`. A single value that opencode rejects disables the whole plugin
     (`08-opencode.md` §2, check 2a). The tests check every value against the pinned opencode, which is why another
     version wants its tests run first.
- **`○ down`.** No vybelog-mcp answers at `connection.server`: check `curl -s http://127.0.0.1:8377/health`.
  - Sessions run as if the plugin were absent until it is back.
  - The status item recovers by itself, since it reads at least every 30 s.
- **`● graph down`.** The server is up and Dolt is not: check `./scripts/dolt-bootstrap.sh status`. Release at
  session end still works, since it needs neither.
- **A setting seems ignored.**
  - Open `/vybelog-settings`: a key the file got wrong is listed at the top, with the default in force.
  - `connection`, `scope` and `agent` need the background server restarted.
- **A write named `opencode@<session>`** instead of `main@...` or the subagent's name. The plugin did not see the
  call, and the server's fallback named it (docs/06 §2.3). It is still that session's write.
- **A hold outlives its session.** A main session's holds end only when the session is deleted or opencode's
  background server exits (docs/06 §5.3).
  - `vybelog lock list` names the holder `main@<session>`.
  - Release it with `vybelog lock release <name>` from a shell, or delete the session.
- **After `opencode upgrade`,** the installer prints its NOTE, or something behaves differently.
  - Run the plugin's tests against the new version (`05-testing.md` §2.1).
  - If they fail, go back with `opencode upgrade 2.5.1`.
- **A long `await_answer` is cut short.** `agent.mcp_timeout_s` bounds every vybelog call; keep it above 50 s.

### 3.20 Claude Code: the mod

Claude Code gets vybelog's interface, and what its hooks cannot do, from a mod: a plugin of function hooks,
`harnesses/claude-code/plugin`, that works in every project.
- **The hooks stay** (§4): identity, the briefing, subagent text, release at `SubagentStop` and commit seeding. They
  work under `claude -p`, the SDK, and with mods off.
- **The mod adds:**
  - the band above the prompt, and one pane with the views, the graph explorer and settings;
  - nodes drawn as cards in replies;
  - directives pushed into running sessions and subagents;
  - an idle session woken when its question is answered;
  - `vybelog:<id>` references expanded in a prompt, and put into the prompt box from the explorer.

The design is in `09-claude-code-mod.md`. The mod is built against Claude
Code 2.1.311, whose mod API is early access.

**Before installing.**
- **The server and CLI of this build.** The mod reads the JSON API and event stream of this build's `vybelog-mcp`
  (`/api/v1`), and runs its CLI.
- **The lock directory moves** in this build (§3.13), so put it in as §3.11 says.
- **`curl`** on `PATH` keeps the mod current from the event stream. Without it, the mod reads the status every 5 s.
- **Organization policy** can refuse plugins of function hooks. The hooks keep working either way.

**Install.**

```sh
./scripts/install.sh --claude-mod                       # the hooks and MCP as before, and the mod
./scripts/install.sh --claude-mod --no-hooks --no-mcp   # the binaries and the mod only
```

`--claude-mod` runs `claude plugin marketplace add harnesses/claude-code`, then `claude plugin install
vybelog@vybelog-local --scope user`.
- **Read from the checkout itself.** `claude plugin list` shows `Read from: .../harnesses/claude-code/plugin`.
- **Nothing to build:** the shared code the mod carries is committed.
- **Claude Code writes** `settings.json` (`extraKnownMarketplaces` and `enabledPlugins`),
  `plugins/known_marketplaces.json`, `plugins/installed_plugins.json` and a cache.
- **The installer writes** `~/.config/vybelog/harness.toml` as `--opencode` does: only where there is none, and only
  to name a server or CLI other than the defaults.
- **The version.** A NOTE says when `claude --version` is not the version the mod was built against.
- **Loading it.** Sessions started from now on load the mod. In a running session, `/reload-plugins` loads it.

**The checkout is the plugin.** After a `git pull` there, `/reload-plugins` (or a new session) loads the new code. A
branch checked out there is what runs, so install from a checkout kept for the purpose.

**Rollback.**

```sh
./scripts/install.sh --remove-claude-mod   # uninstalls the mod and removes the marketplace; nothing else
```

- **The settings file stays.** The hooks and the graph are untouched.
- **Running sessions** keep the mod until they end or `/reload-plugins`.

**Settings.** The same file as opencode's (§3.19), read when a session starts. What the pane's settings screen
saves applies at once to notifications, identity and the advanced options; the rest applies at the next session.
- **Used as in opencode:** `connection`, `scope`, `identity`, `notify`, `interface` and `advanced`.
- **`ambient.status_items`** chooses what the band shows, and an empty list hides the band.
- **`ambient.sidebar`** shows this session's block at the top of the Inbox.
- **From `agent`, the mod reads** `live_directives` and `wake_on_answer`. The hooks do what the rest of `agent` sets
  in opencode: the briefing, subagent text, commit seeding. The MCP timeout is Claude Code's own (`MCP_TIMEOUT`).

**What the mod does in each session.**
- **Directives.** A directive for the track an agent writes on is appended to that agent's conversation, the main
  loop's or a running subagent's, once. It reads it at its next step.
- **Answers.** An answer to a question an agent asked reaches it the same way. An idle main session is woken with
  it instead, unless `agent.wake_on_answer` is off. A busy session is never interrupted.
- **References.** A `vybelog:<id>` or `vybelog:OW-<n>` in a prompt gets a short account of the node added: at most
  five, 600 characters each, the reads bounded to 2 s.
- **The commands:**

| Command | What it does |
|---|---|
| `/vybelog [<id>]` | opens the pane: the views, or the explorer at a node |
| `/vybelog-resume <track>` | answers with the track's resume and the first call to make |
| `/vybelog-handoff` | asks the agent to write its handoff now |
| `/vybelog-owed <text>` | records an owed item as the session's writer, and says its id |
| `/vybelog-ask <question>` | asks the agent to record the question and carry on |
| `/vybelog-merge` | merges a graph branch into main, with `advanced.branch_merge` |
| `/vybelog:guide` | the skill: the protocols the rules files carry, loaded when needed |

**The interface.**
- **The band**, above the prompt, reads `vybelog ● ?2 ⚑1 ✕1 OW14 heavy · track x`.
  - **Health:** `●`, `● graph down` or `○ down`.
  - **Problems:** `settings ✕n` when the file has problems.
  - **`o: open`** opens the pane. The band holds the keys after ctrl+x tab.
- **The pane** docks beside the transcript in a wide terminal, and opens full width above the prompt in a narrow
  one.
  - **Keys:** its hotkeys work while it holds the keys, Esc hands them back to the prompt, and `q` closes it.
  - **The focus ring:** Tab and the arrows walk it, and Enter opens the focused row.
  - **The key table** is `09-claude-code-mod.md` §6:
    - `1`–`4` for the views, `f` to find, `s` for settings;
    - `a` and `x` for a row's actions;
    - in the explorer, `l`, `g`, `i`, `k`, `p`, `t`, `n`, `e`, `y` and `r`.
- **Cards.** A fenced `vybelog` block in a reply is drawn as a card for each node it names, and kept current.
- **Notifications** are toasts at the top right, and by the person's own notification channel while
  `notify.desktop_when_unfocused` is on.

**Compute resources.** In the pane: `s`, then `r`. It shows what §3.19 describes.
- **Editing (`e`):** the table's text, or the built-in table's for a first file.
  1. **Check:** `w` checks it.
  2. **Review:** the diff and the effect on what is held and queued.
  3. **Write:** a reason, then `w` writes it against the hash it was read at, and records the edit as a decision.
- **Refusals:** a stale table, or the graph down.

**Troubleshooting.**
- **Nothing of vybelog shows: no band, no `/vybelog`.**
  1. `claude plugin list` lists `vybelog@vybelog-local`, enabled, read from the checkout.
  2. `/reload-plugins` in the session, or start a new one.
  3. Run `claude --debug`. A hook the engine skipped is logged as `vybelog: <event> hook skipped: <why>`, and a
     module that did not load says why.
  4. `claude plugin validate harnesses/claude-code/plugin` reads the mod as the engine will.
- **`○ down`.** No `vybelog-mcp` answers at `connection.server`: check `curl -s http://127.0.0.1:8377/health`.
  Sessions run as if the mod were absent, and the band recovers by itself.
- **No toasts under tmux.** Claude Code's notice about tmux focus events can hold the toast bar. Set `set -g
  focus-events on` in `~/.tmux.conf`, and attach again.
- **A directive does not reach a session.** The agent must write on the directive's track. That means a brief's
  `spawn:` names its description, or it bound itself with `resume` (§3.12). `/vybelog` shows the session's track at
  the top of the Inbox. Its next vybelog call also carries the server's `DIRECTIVE` line.
- **After a Claude Code update,** the installer prints its NOTE, or something behaves differently. Run the mod's tests
  against the new version (`05-testing.md` §2.2).

### 3.21 Writing for the reader

People triage and find their way in the graph by a node's first line. List rows, cards, notices, and `resume`'s
one-line lists all cut a node to one row, about 12 to 16 words.

**The rule.**
- **Every session is told,** in vybelog-mcp's instructions: open each node with its point, in one sentence of at most
  25 words, a question with its ask. An owed item's text opens with what to do, in at most 20 words.
- **A handoff's next step goes under a `## next` line** (docs/06 §2.4). `resume` quotes that section first when the
  whole handoff does not fit, and the interfaces show its first line as the track's next step (the shared
  `nextStep()`, which falls back to a labelled line such as "Next:").
- **The skill says the same,** with examples (`/vybelog:guide`, and opencode's `vybelog` skill).
- **The limits** are ASD-STE100's: 25 words for a descriptive sentence, 20 for one that says what to do.
- **The cost:** 212 bytes of instructions, about 53 tokens a session.

**Nothing checks it.** A node cannot be edited, so a refused write would cost the agent a retry, or lose the
write. A fix after the write would cost a second node that supersedes the first. The guidance asks, and the
measurement shows whether agents do it.

**The measurement.** `scripts/measure-writing.py` reads the graph and changes nothing. It measures:
- questions' and nodes' first sentences;
- owed items;
- handoffs' next steps, and whether they sit under `## next`.

`--since N` takes N days (0 for all time), and `--without-imports` leaves out what `vybelog owed import` brought in.
`--examples N` names node ids, and `--json` keeps the numbers.

The baseline, all time, imports counted, taken before the rule (2026-12-13):

| Text | Measure | Baseline |
|---|---|---|
| Questions (632) | first sentence over 25 words | 38% |
| Owed items (1,231) | first sentence over 20 words | 70% (median 27) |
| Handoffs (733) | a next step the interfaces find; under `## next`; that line over 20 words | 72%; 3%; 68% |
| Claims, decisions and questions (9,129) | first sentence over 25 words | 41% (median 22) |

**Comparing.** Once the build with the rule has been in use for two weeks, compare
`scripts/measure-writing.py --since 14 --without-imports` against these figures.

---

## 4. The hooks

Five hooks, installed into `~/.claude/hooks/` and referenced from `~/.claude/settings.json`. Two keep the
graph and the session in step (a briefing in, commits out). Two exist so that nobody has to explain the graph
to a session: one says who is writing, one tells a subagent the graph is there. The fifth cleans up after a
subagent that ends.

| Hook | Event | Fires | Does |
|---|---|---|---|
| `vybelog-session-start.sh` | `SessionStart` | Once per session | Runs `vybelog context --max-tokens $VYBELOG_CONTEXT_TOKENS --project-dir $CLAUDE_PROJECT_DIR` and prints the project's unresolved contradictions, open questions and thin measurements; and `vybelog hook status`, which adds a line only when subagents' roles have stopped being found. |
| `vybelog-post-commit.sh` | `PostToolUse`, matcher `Bash` | After every Bash tool call | If the payload looks like a `git commit`, runs `vybelog seed --limit 1` on each repository whose `HEAD` just moved. |
| `vybelog-identity.sh` | `PreToolUse`, matchers `mcp__vybelog__remember`, `mcp__vybelog__link`, `mcp__vybelog__hold` and `mcp__vybelog__recall` | Before every call of those four tools | Fills in the `agent` argument when the caller left it out (on `recall`, a subagent's `caller` instead; on `link`, only when it voids an edge). |
| `vybelog-subagent-start.sh` | `SubagentStart` | When a subagent starts | Adds a few lines of context: the tools exist, what to do with a node id, and the name its writes carry. |
| `vybelog-subagent-stop.sh` | `SubagentStop` | When a subagent ends | Releases the locks the subagent held, marks the processes it recorded, and writes its outcome when a track's brief names its spawn (§3.11). |

### The three rules they obey

1. **Never block.** Both use `set -uo pipefail` — deliberately not `-e` — and every failure path is `exit 0`.
   A missing binary, a closed port, a failed command or empty output all exit silently. The graph is a nicety,
   not a gate.
2. **Hard timeout on everything.** `timeout 1` on the TCP liveness probe, `timeout 5` on `vybelog context`,
   `timeout 2` on reading the hook payload from stdin, `timeout 15` on the seed. Nothing can hang a session.
3. **Stay quiet when the server is down.** The two that read or write the graph probe
   `</dev/tcp/127.0.0.1/$VYBELOG_DOLT_PORT` first and do nothing with it if it does not answer. The session-start
   hook also stays quiet when there is nothing to say: empty output, or output containing `nothing
   unresolved`, produces no text at all. A hook that complains on every session start is worse than a hook
   that does nothing.

### The two hooks that replace telling

**Identity.** `vybelog-identity.sh` passes the hook's JSON to `vybelog hook identity`, which prints a reply setting
`agent` to `<role>@<id>` (on a subagent's `recall`, where `agent` names whose notes to read, it sets `caller` instead
and never touches `agent`; a main session's `recall` is left as it was, so a main session is never bound to a track
it resumes to read), or prints nothing. A caller that named itself is left alone. The reply changes that
one argument and carries no permission decision, so whether the call may run is settled exactly as it was
before. It reads no database and makes no network call.

```
verify-probe-round@a3e3b5ac8f5a2bc1d  a subagent spawned with the description "Verify probe round"
verify-dispatch@a1127250bb9592162     a workflow agent labelled "verify:dispatch"
explore@a2b9bf56791a90b57             a subagent whose description could not be found: its type stands in
main@11111111                         a main session: `main@` and the start of its session id
verify-payments                       a name an orchestrator passed as `agent`; never rewritten
```

`recall(query="by_agent", agent=...)` accepts any of what an asker would have, folded the same way the name
was: the description (`Verify probe round`), its leading words (`verify` finds both agents above, and not an
agent called `verifier`), the id the spawn returned, or the whole name.

*Where the role comes from, and what is assumed.* The harness gives a hook the agent's id and type, not its
description. Claude Code records the description in a small JSON file beside the session transcript:

```
<session>/subagents/agent-<id>.meta.json                     spawned with the Agent tool
<session>/subagents/workflows/<run>/agent-<id>.meta.json     a workflow's agent
```

That file is not a documented interface, so the hook leans on it as lightly as it can:

- It needs one thing from it, a `description` string. A file that is missing, unreadable, oversized, not JSON
  or without one yields no role, and the name falls back to the agent's type. A fallback name is less useful
  and never wrong.
- It is there in time. A capturing hook on Claude Code 2.1.291 found the file absent when `SubagentStart`
  fires and present by the subagent's first tool call, for an Agent-tool subagent and for a workflow agent;
  across the first project's transcripts, all 125 workflow agents' files were created before their first tool
  call. This is also why the subagent context does not quote a name: at that moment the only one available
  would be the fallback.
- Its loss is noticed. Every subagent write notes, in `~/.local/state/vybelog/identity.json`, whether a role
  was found. While the latest lookup was a miss, the `SessionStart` hook adds one line to the next session
  saying that writes are being named by type and where the file was looked for. One late file is forgotten
  as soon as another is found, and a miss older than two weeks is not reported.
- What was relied on is pinned. `hook.rs` has the two files above as test fixtures, copied key for key from
  a live session.

If the line appears: `vybelog hook status` prints it again; compare the path it names with where the current
Claude Code writes subagent files (`ls <session>/subagents`), and adjust `role_files` in
`crates/vybelog-graph/src/hook.rs`. Nothing else depends on the layout.

**Subagent context.** `vybelog-subagent-start.sh` adds about a hundred words to each subagent's context. Every
subagent on the machine pays for it, including those that never touch the graph, which is why it says only
what a parent would otherwise have to paste. It stays silent when nothing is listening on the MCP port
(`VYBELOG_MCP_PORT`, default 8377): telling a subagent about tools that will not answer is worse than not
telling it.

A main session needs neither hook to learn the practice: the server's `instructions` carry it, and every
session that has the server receives them.

Both were checked against Claude Code 2.1.291 with a capturing hook before being written, and then end to
end: a headless session told only to have one subagent (described as "Verify probe round") and one workflow
agent (labelled `verify:dispatch`) each record a finding produced `verify-probe-round@<id>` and
`verify-dispatch@<id>`, with no mention of the graph's tools or of names in any prompt. If a later Claude Code
changes the hook input itself, both hooks print nothing and writes fall back to the server's `--agent-name`;
`vybelog hook identity < payload.json` shows what a given payload produces.

### The post-commit hook runs in STRICT mode

It calls `vybelog seed` **without `--infer`**. Only explicit `Claim:` / `Decision:` / `Question:` /
`Supersedes:` / `Retracts:` / `Contradicts:` trailers are read. Subject lines are never treated as claims.

`--infer` is a deliberate human choice, made at a command line, never something a hook does behind your back.
The reason is in `commits.rs`: a graph whose job is to record what was believed must not manufacture beliefs
nobody asserted, and a false claim with real provenance is worse than a missing one. Use `--infer` when you
are deliberately mining an existing repository's history, and look at the `--dry-run` output before you write.

### Two details worth knowing

- The hook filters on the substring `git commit` in the tool payload, so `git commit --dry-run` and a
  `git log` that happens to quote the phrase will also trigger it. This is harmless: `--limit 1` reads only
  `HEAD`, and identifiers are content hashes, so re-seeding the same commit is a no-op rather than a
  duplicate.
- It does not assume the project directory is the repository. A workspace can be a plain folder holding a
  repository per component, with commits made from any of them by `cd`, `git -C` or a script. So it looks at
  where the command ran, the project directory, and the repositories directly inside it, and seeds each one
  whose `HEAD` reflog moved in the last two minutes. The first project to use the graph was laid out exactly
  this way, and for it the hook as first written could never have seeded anything.
- Seeded nodes are tagged with the project (`--project-dir $CLAUDE_PROJECT_DIR`) and given a `Run` of their
  own (`vybelog seed`, as agent `vybelog-seed`), so they are dated and scoped like anything written over MCP.

---

## 5. The commit trailer vocabulary

This is the part you use daily. Agents already put their reasoning, measurements and retractions in commit
messages, which are often their actual working channel. The parser turns that discipline into graph rows at
near-zero extra effort.

Trailers are read from **every line after the first**; the subject line itself is never scanned for them.
Keys are case-insensitive.

A blank line between subject and body is conventional but **not required here**. `vybelog` reads the raw message
(`git log --format=%B`) and splits the subject off itself, rather than asking git for `%s` and `%b`. Git only
treats text as a body when a blank line separates it from the subject — without one it folds the entire
message into `%s` and returns an empty `%b`, which would drop every trailer with no error at all. That failure
was observed during this build and is covered by a regression test
(`trailers_survive_a_missing_blank_line`).

| Trailer | Value | Effect |
|---|---|---|
| `Claim:` | text | Opens a new `Claim`. Every following `Claim-*` applies to it until the next `Claim:`. |
| `Claim-kind:` | `finding` \| `caveat` | Claim kind. Default `finding`; an unrecognised value silently falls back to `finding`. |
| `Claim-n:` | integer | Sample size. |
| `Claim-metric:` | text | What was measured. |
| `Claim-value:` | float | The number. |
| `Claim-sigma:` | float | Its spread. |
| `Claim-method:` | text | How it was obtained. |
| `Decision:` | text | Opens a `Decision`. |
| `Decision-rationale:` | text | Closes the open `Decision` with this rationale. |
| `Question:` | text | One `Question` per trailer. |
| `Config:` | name | The `Config` every claim in this commit holds under. |
| `Config-value:` | `k=v` | A key/value on that `Config`. Repeatable. Ignored if it contains no `=`. |
| `Supersedes:` | node id | `supersedes` edge to an existing node. |
| `Supersedes-reason:` | text | Why. Attaches to the lifecycle trailer immediately above it. |
| `Retracts:` | node id | `retracts` edge. |
| `Retracts-reason:` | text | Why. |
| `Contradicts:` | node id | `contradicts` edge. |
| `Contradicts-reason:` | text | Why. |
| `Owed-Done:` | `OW-<n>`, several separated by commas or spaces | Each owed item is discharged by this commit: a claim under its repository, branch and hash (so pushed is read from git), derived from the commit, superseding the item. An id that names no item of the project is listed under `assertions skipped`, and nothing is written for it. Repeatable. |
| `Owed:` | text | Records an owed item from this commit, numbered in the project (`--project-dir`); seed prints its id. Every following `Owed-*` applies to it until the next `Owed:`. |
| `Owed-area:` | names | Areas of the open `Owed:` item; repeatable, or separated by commas. |
| `Owed-trigger:` | text | Its trigger or condition ("with the next generator change"). |
| `Owed-waits:` | ids | `waits-on` links from it, to questions or `OW-<n>` items. |

### The rules the parser applies

- **A trailer key is a single token.** Leading ASCII letter, then letters, digits and dashes only, at most 32
  characters. **Prose containing a colon is not a trailer.** `Logged verbatim: Could not set SCHED_FIFO:
  Permission denied.` parses as nothing, because the key would contain spaces. This is deliberate and tested:
  a loose parser turns half a paragraph into claims.
- **Empty values are ignored.** `Claim:` with nothing after it does not open a claim.
- **Unparseable numbers are dropped silently**, and the claim is still written without that field. A
  `Claim-n: about five` yields a claim with no `n`.
- **A `Decision:` with no `Decision-rationale:`** is still recorded; the whole commit body becomes the
  rationale, which is what a human would have read anyway.
- **A reason is mandatory in SQL.** The generated DDL carries
  `CHECK (etype NOT IN ('supersedes','retracts','contradicts') OR (reason IS NOT NULL AND TRIM(reason) <> ''))`.
  A `Supersedes:` with no `Supersedes-reason:` is rejected by the database, not merely frowned upon:
  Dolt's history answers *when* a row changed; only the edge answers *why*, and the why is the valuable half.
- **Lifecycle edges hang off the first claim the commit asserts.** A commit carrying `Supersedes:` but no
  `Claim:` has nothing to attach the edge to; it is listed under `assertions skipped` rather than silently
  dropped.
- **Every claim also gets a `derived-from` edge to an `Artifact` for the commit itself**, so the evidence
  chain runs back to something `git show` can display.
- Node ids are `<3-letter prefix>-<12 hex>`: `clm-` claim, `dec-` decision, `qst-` question, `exp-`
  experiment, `msr-` measurement, `art-` artifact, `agt-` agent, `run-` run, `cfg-` config. A malformed
  target in a lifecycle trailer is reported as skipped.

### A worked example

A supersession with its reason and its confidence — the exact shape a flat document cannot express:

```
Pin the declination before re-running the seeding comparison

The earlier carry-forward result was taken while the magnetometer declination
wandered: not an error, a configuration difference. With declination pinned the
effect reverses sign.

Claim: carry-forward seeding converges 166% slower than cold start
Claim-kind: finding
Claim-n: 5
Claim-metric: time_to_converge_s
Claim-value: 166.0
Claim-sigma: 0.42
Claim-method: Welch t=3.95, complete separation
Config: ekf2-decl-pinned
Config-value: declination_source=pinned
Config-value: estimator=ekf2
Supersedes: clm-3f2a9b1c4d5e
Supersedes-reason: the 13% result was measured under a wandering magnetometer declination
```

That one commit writes: an `Artifact` for the commit sha; a `Config` named `ekf2-decl-pinned` with two
key/values; one `Claim` with `n=5`, `value=166.0`, `sigma=0.42` and a `NOT NULL` `config_id` pointing at that
config; a `derived-from` edge from the claim to the artifact; and a `supersedes` edge from the new claim to
`clm-3f2a9b1c4d5e` carrying the reason.

Note the second paragraph. It contains a colon and is **not** parsed — the key would be a whole sentence.
Write prose freely; only single-token keys are read.

---

## 6. Running the tests

```sh
# A Dolt of the tests' own, never the graph on 3399: the tests drop and recreate databases.
VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500 ./scripts/dolt-bootstrap.sh start
export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500
for v in RUNNING LOCK ROUTE; do export VYBELOG_${v}_DIR=$HOME/.local/share/vybelog-test/$v; done
cargo test --workspace --features vybelog-graph/cli   # the whole workspace
cargo test -p vybelog-core               # no database needed
cargo test -p vybelog-graph --test schema_snapshot   # regenerates docs/generated/schema.sql
cargo test -p vybelog-core --test rules_snapshot     # regenerates docs/generated/rules.json
cargo test -p vybelog-mcp --test tools_snapshot      # regenerates docs/generated/tools.json
cargo test -p vybelog-graph --features cli --test cli_snapshot   # regenerates docs/generated/cli.json
```

The first suites, when this section was written (the workspace has grown to several hundred tests since):

| Suite | Tests | Needs Dolt |
|---|---|---|
| `vybelog-core` unit | 9, including the connectivity invariant and the documented connectivity table asserted entry by entry | no |
| `vybelog-graph` unit | 6 commit-parser tests | no |
| `vybelog-graph` integration: `constraints` | 15 | yes |
| `vybelog-graph` integration: `acceptance` | 8 — the seven questions of docs/01 §5, plus derived question status | yes |
| `vybelog-graph` integration: `versioning` | 3 | yes |
| `vybelog-graph` integration: `schema_snapshot` | 1 | no |
| `vybelog-graph` integration: `usage` | 11 — behaviour a month of real use showed was missing | yes |
| `vybelog-graph` integration: `branches` | 3 — a round's branch through the pooled write path | yes |
| `vybelog-graph` integration: `upgrade` | 1 — an older database is upgraded in place | yes |

**The graph tests create and drop their own databases**, named `vybelog_test_*` — one per test binary, plus
one per versioning test. They `DROP DATABASE IF EXISTS` on entry, because content-addressed ids are stable
across runs and a shared database would let one run's nodes decide whether the next one passes. If you see
stray `vybelog_test_*` databases on the server, they are debris and are safe to drop.

**The tests need `VYBELOG_TEST_MYSQL_URL` (no database component; the harness appends one) and refuse to run
without it.** They used to fall back to `127.0.0.1:3399`, which on this machine is the live graph, and they
`DROP DATABASE` on entry. Start a private Dolt on another port and name it (`05-testing.md` §2). If the server is
not reachable the failure message tells you what to start.

**`docs/generated/schema.sql` is a generated file.** It is emitted by
`cargo test -p vybelog-graph --test schema_snapshot` from `crates/vybelog-graph/src/schema.rs`, which derives the
endpoint constraints from `vybelog_core::RULES`. Never hand-edit it. If it looks wrong, the Rust is wrong.

**The reference beside it is generated too**, for the documentation site, which reads these files rather than copying
the code by hand. None needs a database:
- `rules.json`: the node types and edge rules, from `NodeType`, `EdgeType` and `RULES`, with each one's doc comment
  as its description (`cargo test -p vybelog-core --test rules_snapshot`);
- `tools.json`: the tool list and the server's instructions, exactly as `tools/list` and `initialize` send them
  (`cargo test -p vybelog-mcp --test tools_snapshot`);
- `cli.json`: the help of every `vybelog` command and subcommand, taken by running the binary with an empty
  environment (`cargo test -p vybelog-graph --features cli --test cli_snapshot`).

A change to a tool's text, a doc comment on a node or edge type, or a command's flags shows up in these files at
the next test run, and is committed with the change.

---

## 7. Dolt 2.x gotchas

All of these were hit first-hand during this build. They cost real time and none of them are obvious from the
documentation.

**`dolt sql-client` was removed in Dolt 2.x.** There is no bundled MySQL client any more. To poke at the
database by hand you need a driver, or a separately installed `mysql` / `mariadb` client. This project talks
to it through `sqlx` over the MySQL wire protocol, which is why it does not care.

**`dolt sql-server` no longer accepts `--user` / `--password`.** Passing them is an error, not a warning. The
initial superuser is `root` with no password on loopback; further users are created with `CREATE USER` and
`GRANT` once the server is up. This is why `scripts/dolt-bootstrap.sh` starts the server with only
`--host` and `--port`.

**`SIGNAL SQLSTATE` is not supported inside Dolt triggers.** A trigger cannot raise an error. Every
constraint in this schema is therefore declarative — `CHECK`, composite `FOREIGN KEY`, `NOT NULL` — rather
than trigger-based. That turned out to be an improvement rather than a workaround: a declarative constraint is
visible in the DDL, enforced uniformly, and cannot be bypassed by a write path that forgot to call something.

**What Dolt does support**, all used here:

- `CHECK` constraints, including the endpoint-typing check and the mandatory-reason check.
- Composite foreign keys — `FOREIGN KEY (id, ntype) REFERENCES node (id, ntype)` — which is what makes it
  structurally impossible for an edge row to misrepresent an endpoint's node type.
- Views (`claim_effective`, `decision_effective`, `question_effective`, `open_contradiction`, `graph_edge`,
  `node_label`)
  and recursive CTEs.
- Triggers, as long as they do not need to raise.
- Branch, commit and merge from SQL: `CALL DOLT_CHECKOUT('-b', 'name')`, `CALL DOLT_COMMIT('-Am', 'msg')`,
  `CALL DOLT_MERGE('branch')`.
- The `dolt_history_<table>` and `dolt_log` system tables.

**Dolt branch operations are SESSION state.** A connection pool with more than one connection will not hold a
branch checkout reliably: the next statement can land on a different connection, still on `main`. Use a
single-connection pool whenever you are working on a branch. This is exactly why the versioning tests build
their pool with `max_connections(1)`, and why `GraphStore::from_pool` exists at all — the default
`GraphStore::connect` uses eight connections, which is right for ordinary reads and wrong for branching.

**A SQL `COMMIT` is not a Dolt commit.** With `@@dolt_transaction_commit` off, which is the default, every
write lands in the working set and stays there. It survives a restart, so nothing looks wrong, but
`dolt_history_<table>` and `AS OF` cannot see it, `dolt backup sync` and `dolt push` do not carry it, and
`dolt reset --hard` erases it. The live graph ran like this until 2026-09-27, when it got its first commit:
everything written earlier is dated to that baseline commit, and its real write time survives only as the
`started` time of the Run it was `produced-by`. `GraphStore::connect` now turns the variable on for every
connection, so each write transaction is its own Dolt commit, authored as the writer (`vybelog-mcp/<agent>`,
`vybelog seed`, `vybelog migrate`), and `dolt_log` reads as a record of who wrote what. A write that changes nothing
makes no commit. `GraphStore::from_pool` leaves the pool as given: a caller managing branches commits for
itself.

**A fresh Dolt repository serves no databases.** `dolt init` gives you a repository, not a database, so the
first connection to `mysql://root@127.0.0.1:3399/vybelog` fails with a bare "database not found" that tells
an operator nothing. `vybelog seed --migrate` handles this via `GraphStore::connect_creating`, which connects to
the server without a database, issues `CREATE DATABASE IF NOT EXISTS`, and reconnects.

---

## 8. Backup and recovery

The graph is a Dolt repository on disk at `~/.local/share/vybelog/dolt`. Every ordinary option works:

```sh
# 1. Filesystem copy. Stop the server first, or accept a copy of whatever was committed.
#    Options 2 and 3 carry Dolt commits only; see "A SQL COMMIT is not a Dolt commit" in section 7.
./scripts/dolt-bootstrap.sh stop
cp -a ~/.local/share/vybelog/dolt /backup/vybelog-dolt

# 2. Dolt's own backup, from inside the data directory.
dolt backup add local file:///backup/vybelog-dolt
dolt backup sync local

# 3. Push to a remote, if you have one.
dolt push origin main
```

Restoring is the reverse: put the directory back and run `./scripts/dolt-bootstrap.sh start`.

**Decide how much you care using §3.1's ruling: L0 owns truth, L1 owns history.** Losing the graph loses
provenance — which belief replaced which, for what reason, under which configuration — not code. Git, the
filesystem and the device still hold the truth, exactly as they did through every crash and stale container in
the motivating session.

That is also the recovery path. Because the primary write path derives from commit messages, a destroyed graph
is substantially rebuildable:

```sh
./scripts/dolt-bootstrap.sh start
vybelog seed --repo /path/to/repo --migrate --limit 5000
```

What that cannot recover is anything written by hand rather than by commit, and any lifecycle edge whose
target id no longer resolves. If a rebuild from git cannot reconstruct the useful part of the graph, the graph
has been allowed to become primary and the design has failed: that is the test to apply.

---

## 9. Troubleshooting

**`database not found` on first run.**
A fresh Dolt repository serves no databases. Run the seed with `--migrate` once:
`vybelog seed --repo . --migrate`. Confirm afterwards with `vybelog context`.

**Nothing is listening on 3399.**
`./scripts/dolt-bootstrap.sh status` exits non-zero. Check `~/.local/share/vybelog/dolt/sql-server.log` —
the bootstrap script redirects both streams there. The usual causes are another process on the port, a data
directory that is not a Dolt repository, or passing `--user`/`--password` to `dolt sql-server` in a
hand-rolled start command, which Dolt 2.x rejects outright.

**A hook appears to do nothing.**
By design it is silent on every failure path, so work through it in order:
1. `test -x ~/.local/bin/vybelog` — if it is missing, both hooks exit immediately.
2. `./scripts/dolt-bootstrap.sh status` — if the port is closed, both hooks exit immediately.
3. `grep -c vybelog ~/.claude/settings.json` — the installer may have been run with `--no-hooks`.
4. Run the underlying command by hand: `vybelog context --max-tokens 400`, or
   `vybelog seed --repo . --limit 1`. The hooks throw away output; the command does not.
5. For the session-start hook specifically: output containing `nothing unresolved` is suppressed on purpose.
   An empty graph is indistinguishable from a broken hook from the outside. Seed something first.
6. For the post-commit hook: it only fires on a `PostToolUse` Bash payload containing `git commit`. A commit
   made in a terminal outside the session will not trigger it. Seed by hand afterwards.
7. For the identity hook: `recall(query="node")` on something just written shows `written ... by <name>`. If
   the name is the server's (`vybelog-mcp`), the hook did not run or printed nothing. Hooks are read when a
   session starts, so a session older than the install does not have it. If the name is a type
   (`workflow-subagent@...`, `general-purpose@...`) where a role was expected, the subagent's description was
   not found: `vybelog hook status` says where it was looked for.

**A commit's trailers were ignored.**
Check, in this order: the trailer is on a line **after the first** (the subject itself is never scanned, but a
missing blank line is fine); the key is a single token of letters, digits and dashes; the value is non-empty;
and the commit asserted a `Claim:` if it also carries a `Supersedes:`.
`vybelog seed --repo . --limit 1 --dry-run` prints exactly what the parser saw.

**A claim was skipped for want of a configuration.**
Working as designed. Add a `Config:` trailer to the commit, or pass `--config <name>` to `vybelog seed`.
There is no default and no "general" escape hatch.

**A branch checkout does not stick.**
`CALL DOLT_CHECKOUT('-b','x')` then a write that lands on `main`. Dolt branch state is per-session, and a
pooled connection gives you a different session per statement. Build a `max_connections(1)` pool and wrap it
with `GraphStore::from_pool`. `GraphStore::connect` uses eight connections and must not be used for branch
work.

**`vybelog-mcp` refuses to start: "refusing to bind ...".**
The bind address is not loopback. That is the entire access control for a server with no authentication. Bind
`127.0.0.1`, or pass `--allow-remote` having first put an authenticating proxy in front of it.

**`/health` returns `ready: false`.**
Read the body. `schema: missing` means Dolt is reachable but the DDL has never been applied — restart with
`--migrate`, or run `vybelog seed --migrate` once. `dolt: unreachable` means the database is down; see the port
entry above. The status code is `200` in both cases, on purpose.

**A read comes back empty in a project that has written plenty.**
The endpoint is scoped and the nodes are not tagged for it. Either they predate projects (§3.9), or the
project was registered under a different name than its directory now derives (`vybelog project-name .`). Check
with `recall(..., all_projects=true)`: if that finds them, it is tagging, not content.

**`recall(..., branch=...)` says there is no such branch.**
A branch is made by the first write that names it; a read never makes one. `branch(action="list")` shows what
exists.

**Stray `vybelog_test_*` databases.**
Test debris. The suites drop and recreate them on entry, so they are safe to `DROP DATABASE`.

**`docs/generated/schema.sql` disagrees with the code.**
Regenerate rather than edit: `cargo test -p vybelog-graph --test schema_snapshot`. The file is emitted from
`crates/vybelog-graph/src/schema.rs`, which derives its constraints from `vybelog_core::RULES`.
