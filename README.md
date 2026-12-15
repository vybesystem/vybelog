# vybelog

Graph-backed shared memory for multiple coding agents working one project.

Agents forget. Worse, they **disagree, revise, and retract** — and a flat document
cannot say *"this belief replaced that one, for this reason, on this evidence,
under that configuration."* This is a store that can.

## What it is, and what it is not

vybelog is a **memory**, not an orchestrator and not a message bus. It records what agents decided, found and
left open, and what replaced what. It runs on your machine, in a [Dolt](https://github.com/dolthub/dolt) SQL
server, and is served to agents over MCP (streamable HTTP, five tools: `recall`, `remember`, `link`, `branch`,
`hold`). It comes with hooks for Claude Code and a Claude Code mod that gives the graph an interface there, a
plugin for opencode that does the same in opencode's terminal, and setup notes for agy (a command-line coding agent
that has no hooks).
A *harness* below means the program that runs an agent, such as Claude Code or agy.

It does **not** schedule agents, start them, route messages between them or enforce permissions. Where a
harness already does something well (peer messaging, worktrees, supervision), vybelog uses it rather than
rebuilding it. [docs/10](docs/10-compared.md) compares it with other tools.

**Status.** A preview, used daily on one machine with several agents at a time. It is **localhost-only by
design**: the server binds to loopback and has no authentication (see
[SECURITY.md](SECURITY.md)). Each release is a version tag with a [changelog](CHANGELOG.md) entry and a tarball for
Linux; it is not tested beyond Linux.

**Requirements.** A Rust toolchain (the channel in [`rust-toolchain.toml`](rust-toolchain.toml); `rustup` installs
it), [Dolt](https://docs.dolthub.com/introduction/installation) 2.x on `PATH` (the optional autostart unit runs
it from `~/.local/bin/dolt`), `git`, `python3` (the installer merges the hooks into Claude Code's settings with
it), the `claude` CLI to register the server, and Linux (`/proc`, `flock`, and systemd user units for the optional
autostart). The opencode plugin also needs opencode 2.5.1, and [Bun](https://bun.sh) to install it. The Claude
Code mod needs Claude Code 2.1.311, whose mod API is early access, and `curl`. Installed from a release, it needs
neither the Rust toolchain nor Bun.

## What it does

| Part | What it gives you |
|---|---|
| Graph memory | Claims, decisions and questions, with supersession, confidence and configuration scoping, and the database enforcing what each edge may connect ([docs/01](docs/01-schema-and-tools.md)) |
| Named resource locks (`sim`, `gpu0`, `device:px4`) | A physical device or a shared build tree, held by one agent at a time |
| Counted and weighted locks (`memory`, `vm`, and `cpu`, whose grants are particular CPUs), and a record of what agents left running | Beside the graph: kernel locks and `/proc`, tied to the agent that took them and working with the graph down ([design](docs/06-coordination-and-resume.md) §5, §6; CPUs in [docs/03](docs/03-operations.md) §3.13) |
| Tracks, handoffs, `resume`, directives, push entries, routing by step | Coordination with structure in the graph, so a fresh agent starts from one bounded read ([design](docs/06-coordination-and-resume.md)) |
| The owed register: owed work with `OW-<n>` ids, derived states, import of a Markdown register, export | Work no running step will do, found and discharged by structure rather than by editing a file ([design](docs/07-owed-register.md)) |
| opencode: a plugin that does in each session what the hooks do for Claude Code, and an interface to the graph in opencode's terminal (views, a graph explorer, settings with the compute resources table) | opencode has no hooks, so a plugin is its way in. The interface reads a JSON API beside `/mcp`, and its writes are the tools' own ([design](docs/08-opencode.md); [operations](docs/03-operations.md) §3.19) |
| A Claude Code mod: the same interface in Claude Code (a band, a pane, cards in replies), directives pushed into running sessions, waking on answers, and `vybelog:<id>` references | The hooks keep the session integration; the mod adds what a hook cannot do, on the same JSON API and settings ([design](docs/09-claude-code-mod.md); [operations](docs/03-operations.md) §3.20) |

What it leaves to your harness: messaging between agents, supervision, worktrees, and starting and scheduling
agents. Containers and fleets of agents are out of its scope.

## The model

Nine node types, fifteen edges, and two constraints that do the real work.

```
Claim --supersedes--> Claim          (carries WHY; Dolt carries WHEN)
Claim --measured-by--> Measurement   (n, sigma, units)
Claim --under-config--> Config       (MANDATORY — enforced, not advised)
Claim --produced-by--> Run --ran-as--> Agent
Claim|Decision --answers--> Question  (an answer that stands closes it)
Decision --takes--> Claim             (a track's brief takes an owed item)
Claim --waits-on--> Claim|Question    (an owed item waits on it)
```

An edge asserted by mistake is never deleted: a voiding names it, with the
reason and the run that voided it, and derived status then ignores it while
history keeps both ([schema §1.6](docs/01-schema-and-tools.md)).

**Endpoint constraints are enforced by the database, not by convention.** A
`Measurement` cannot supersede an `Agent`; the DDL rejects it. And an edge cannot
lie about what it points at, because every edge holds a composite foreign key
`(id, type)` into a typed spine table.

**`under-config` is mandatory and unforgeable.** A `Claim` is stored with a
`NOT NULL` foreign key to a `Config`. There is no default and no "general"
escape hatch, because one experiment can give opposite answers under two
configurations — a claim without its configuration is not incomplete, it is
misleading.

Both constraints are generated from one table in Rust
([`vybelog_core::RULES`](crates/vybelog-core/src/edge.rs)), so the SQL and the
application cannot drift. The generated DDL is checked in at
[`docs/generated/schema.sql`](docs/generated/schema.sql), beside the reference the documentation site is drawn
from: the node types and edge rules (`rules.json`), the tools and the instructions agents receive (`tools.json`),
and every command's help (`cli.json`).

## Layout

```
crates/
  vybelog-core     vocabulary: 9 node types, 15 edges, endpoint rules, content-addressed ids,
                and the owed register's OW-<n> ids
  vybelog-graph    Dolt-backed store: generated DDL, validated writes, the 7 read queries,
                watch and await-answer reads, the git commit-message parser, and the `vybelog` CLI
  vybelog-lock     named machine-wide locks (flock) with stale-holder detection, and counted,
                weighted holds whose holder process is bound to the agent's harness
  vybelog-running  the record of processes agents left running, judged against /proc
  vybelog-mcp      streamable-HTTP MCP server: the graph and the locks as five tools, and a JSON
                API and event stream for interfaces
harnesses/
  shared           @vybelog/harness: what any harness shares (the API's types, settings, the
                interface's model)
  opencode         the opencode plugin: the session integration and the interface
  claude-code      the Claude Code mod: the interface, and what the hooks cannot do
docs/           the schema and tools (01), operations (03), the testing guide (05), the designs
                of coordination (06), the owed register (07), opencode (08) and the Claude
                Code mod (09), a comparison with other tools (10), and the generated DDL and
                reference
hooks/          SessionStart briefing, post-commit ingestion, writer identity, subagent
                context, and subagent stop (releases what it held, records its step)
scripts/        Dolt bootstrap, installer, optional systemd user units
```

## Testing it

See **[docs/05-testing.md](docs/05-testing.md)** for the full guide and
[CONTRIBUTING.md](CONTRIBUTING.md). The short version:

```sh
# The tests drop and recreate databases, so they need a Dolt of their own:
# they refuse to run without VYBELOG_TEST_MYSQL_URL, and never use 3399.
VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500 \
  ./scripts/dolt-bootstrap.sh start
export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500
# Tests that touch lock, running and route state use directories of their own too:
for v in RUNNING LOCK ROUTE; do export VYBELOG_${v}_DIR=$HOME/.local/share/vybelog-test/$v; done
cargo test --workspace --features vybelog-graph/cli
./scripts/demo.sh                   # a narrated demonstration: one experiment, two configurations
```

## Quick start

**From a release.** Download a release's tarball and its `.sha256`, check it, and unpack it where it will stay: the
Claude Code mod and the opencode plugin are read from that directory, as from a checkout. Its installer takes the
binaries the tarball carries with `--no-build`, and the units run Dolt and the server; then do step 3 below.

```sh
sha256sum -c vybelog-<version>-linux-x86_64.tar.gz.sha256
mkdir -p ~/.local/opt && tar -xzf vybelog-<version>-linux-x86_64.tar.gz -C ~/.local/opt
~/.local/opt/vybelog-<version>-linux-x86_64/scripts/install.sh --no-build --autostart   # add --claude-mod, --opencode
```

To upgrade, unpack the next release beside it and run its installer with the same flags. Details:
[docs/03](docs/03-operations.md) §2, "From a release".

**From source**, in a checkout:

```sh
# 1. Dolt is a real dependency. This installs nothing globally; it starts a
#    loopback server (127.0.0.1:3399) and initialises the graph repository.
#    (With --autostart in step 2, skip this and step 4's `vybelog-mcp`: the
#    units run both.)
./scripts/dolt-bootstrap.sh start

# 2. Build, and install the binaries into ~/.local/bin (put it on your PATH) and
#    the Claude Code hooks (additive; it backs up ~/.claude/settings.json first).
#    It also registers the MCP server with Claude Code for every project
#    (`claude mcp add --scope user --transport http vybelog
#    http://127.0.0.1:8377/mcp`; run that yourself if the claude CLI was not
#    found). Add --autostart for systemd user units.
./scripts/install.sh

# 3. Create the schema in the graph (mysql://root@127.0.0.1:3399/vybelog, the
#    default --dolt-url) and read what a project's commit messages already say.
vybelog seed --repo /path/to/project --project-dir /path/to/project --migrate

# 4. Start the MCP server and check that it is ready ("ready":true):
vybelog-mcp --migrate &
curl -s http://127.0.0.1:8377/health
./scripts/register-project.sh /path/to/project    # optional: a per-project endpoint

# 5. Optional: the opencode plugin, for every project (it needs Bun). Add
#    --no-hooks --no-mcp for opencode alone.
./scripts/install.sh --opencode && opencode service restart

# 6. Optional: the Claude Code mod, beside the hooks: a band and a pane on the
#    graph (/vybelog), cards in replies, directives and answers pushed into
#    running sessions.
./scripts/install.sh --claude-mod
```

Restart any Claude Code session that was open, so it loads the server and the hooks.

What the hooks do, in Claude Code: a **SessionStart** hook prints what is unresolved in the project; a **post-commit** hook reads the commit trailers and records them in the graph; an
**identity** hook names the writer on every `remember`, `link` and `hold`; **SubagentStart** tells a subagent the
graph exists and **SubagentStop** releases what it held. All of them fail open: if the graph is down they say
nothing and never block a turn. Details: [docs/03](docs/03-operations.md) §4.

**opencode.** The plugin registers each project's endpoint itself, from the directory opencode runs in, and does
what the hooks do. `/vybelog` opens the interface: the Inbox, Tracks, Owed and Machine views, a graph explorer,
and settings, which hold the compute resources table. Install, rollback, settings and troubleshooting:
[docs/03](docs/03-operations.md) §3.19.

**The Claude Code mod.** Beside the hooks, it gives Claude Code what opencode's plugin gives opencode:
- `/vybelog` opens the views, the graph explorer and settings;
- a band above the prompt shows what needs a person;
- a fenced `vybelog` block in a reply is drawn as a card;
- directives and answers reach running sessions.

Install, rollback and troubleshooting: [docs/03](docs/03-operations.md) §3.20.

**agy.** Register vybelog for agy only per run, in the workspace's `.agents/mcp_config.json`, under its own name
(for example `vybelog-run`), with the agent and track in `headers`; keep no user-level `vybelog` entry for agy.
Precedence, headers and the rules file: [docs/03](docs/03-operations.md) §3.17.

To see what a repository's commit messages already assert without writing anything:

```sh
cargo run -p vybelog-graph --features cli --bin vybelog -- \
    seed --repo /path/to/repo --dry-run --infer
```

**Sharing the machine.** Agents that build and test on one machine ask for what a step uses, and run beside each
other within it:

```sh
vybelog lock run --lock cpu=2..8 --lock memory=10 -- cargo test    # a build or a suite
vybelog lock run --lock cpu=1 -- ./lint.sh                         # a single-threaded job claims one CPU
vybelog lock run --lock heavy -- ./bench.sh                        # a timed run: the machine to itself
```

`cpu` is the machine's logical CPUs less 4 kept back as whole cores; a grant is particular CPUs, whole cores first,
as many as are free up to the most asked for, and the command runs confined to them (`AllowedCPUs=`), at nice 19,
with `CARGO_BUILD_JOBS`, `RAYON_NUM_THREADS` and `GOMAXPROCS` set to match. Claim what the job uses: the claims fill
the pool. Admission also counts CPUs measured busy by work outside the locks, serves waiters first come first
served, and makes no new grant while the CPU package is at 100 C or more. `heavy` is for runs whose wall time is a
measurement: it waits for the running cpu grants to end, and none is made while it waits or runs. Both are held
for one step and released when it ends (`lock run` does that by itself, which is why it is the default for a step
that is one command); a hold past its expected length (`--expect`, `expect_min`), or whose processes sit idle while
others wait, is flagged in `lock list`, and an agent holding one through the tool is reminded on every call. From an
agent, `hold(action="acquire", name="cpu", weight=4)` answers with the CPUs to run on. Details, and what was borrowed from
the CPU lock of another project on the author's machine (and what was not: pausing running jobs), are in
[docs/03](docs/03-operations.md) §3.13.

Autostart (systemd user units, no root, no container): see [`scripts/systemd/`](scripts/systemd/README.md).
Upgrading an existing install: [docs/03](docs/03-operations.md) §3.11.

## Documentation

| | |
|---|---|
| [`docs/01-schema-and-tools.md`](docs/01-schema-and-tools.md) | The schema, the node and edge types, the tools |
| [`docs/03-operations.md`](docs/03-operations.md) | Install, bring-up, upgrade, hooks, locks, routing, other harnesses, opencode, the Claude Code mod, backup, troubleshooting |
| [`docs/05-testing.md`](docs/05-testing.md) | The testing guide |
| [`docs/06-coordination-and-resume.md`](docs/06-coordination-and-resume.md) | The design of tracks, locks, running processes, pushes and routing |
| [`docs/07-owed-register.md`](docs/07-owed-register.md) | The design of the owed register |
| [`docs/08-opencode.md`](docs/08-opencode.md) | The design of the opencode plugin, the JSON API and the interface |
| [`docs/09-claude-code-mod.md`](docs/09-claude-code-mod.md) | The design of the Claude Code mod |
| [`docs/10-compared.md`](docs/10-compared.md) | How vybelog compares with Claude Code's own memory and with other memory and coordination tools |
| [CHANGELOG.md](CHANGELOG.md) | What each release changed |

## Design commitments

These are load-bearing; changing one changes what the store is for.

- **Append-only.** Nothing is deleted. A belief is displaced by an edge, never by
  an `UPDATE`. The one permitted mutation is closing a `Run`.
- **Status is derived, not stored.** A claim's lifecycle status is computed from
  its edges by a view. Storing it would guarantee it goes stale, which is exactly
  the defect that sinks document-centric memories.
- **Identifiers are content hashes.** Two agents who independently reach the same
  finding write a byte-identical row, so their branches merge without conflict
  and both `produced-by` edges survive — the rediscovery becomes visible instead
  of producing two rival nodes.
- **Rows carry no timestamp or author.** Edges carry *why*; Dolt's history
  carries *when*; `produced-by` carries *who*.
- **Every read is bounded.** An LLM cannot read and discard, so a read that would
  blow the context returns a summary plus ids to drill into, and says so.
- **The graph owns history, not truth.** Git, the filesystem and the device own
  truth. If the graph is ever load-bearing for truth, the property that makes the
  whole arrangement recoverable is gone.

## Licence

Copyright (C) 2026 Nigel.

vybelog is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General Public
License, version 3 only ([LICENSE](LICENSE)). It is distributed in the hope that it will be useful, but WITHOUT ANY
WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.

Running vybelog unmodified, on your machine or your team's, asks nothing of you. If you modify it and let others use
it over a network, the licence requires you to offer them the source of your version. A release's tarball also
carries THIRD-PARTY-LICENSES, the licences of the crates built into its binaries.

The Claude Code mod, in `harnesses/claude-code/plugin/`, carries an additional permission under section 7 of the
licence, so that it may be combined with Claude Code, which is not free software:
[LICENSE-EXCEPTION](harnesses/claude-code/plugin/LICENSE-EXCEPTION).
