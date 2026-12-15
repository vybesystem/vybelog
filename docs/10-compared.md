# How vybelog compares

vybelog is a memory for the coding agents working one project on one machine: findings and decisions that revise
each other with a reason and the configuration they hold under, tracks and handoffs for agents that work in short
steps, and locks on the machine they share. It is served over MCP to the agents a harness already runs.

Other tools cover some of this ground, and several of them sit well beside vybelog. What each one does is taken from
its own documentation and repository, listed at the end.

## What Claude Code already gives you

**Instruction files.** Claude Code loads `CLAUDE.md` and `CLAUDE.local.md` from the working directory and the
directories above it, and reads `AGENTS.md` natively (from v2.1.277) when a project has no `CLAUDE.md`. They hold
instructions that people write and edit by hand.

**Auto memory.** Notes Claude writes itself, from your corrections and preferences: plain Markdown in
`~/.claude/projects/<project>/memory/`, a `MEMORY.md` index and one file per topic. It is per repository, shared by
its worktrees, on by default, and machine-local: the files are not shared across machines. A write records when it
was made, in a `modified` field; earlier versions, and why a note changed, are not kept.

**Agent teams.** An experimental feature, turned on with `CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS=1`: a lead session
and teammates, each in its own context, coordinating through a shared task list and direct messages. The task list
is kept under `~/.claude/tasks/` after the session ends.

**Beside vybelog.** These stay where they are. Instructions belong in `CLAUDE.md` or `AGENTS.md`, and vybelog
uses Claude Code's own messages between sessions rather than adding its own. What vybelog adds is a record shared by
every session and harness on the machine, Claude Code, opencode and agy alike: which finding replaced which, why,
under which configuration and on how many samples; tracks that a fresh agent resumes from one bounded read; and
locks on machine resources.

## Memory servers for coding agents

**The reference knowledge-graph memory server** keeps entities, relations and observations in a JSONL file. Its
tools create and read them, and delete entities, relations and observations; a deletion leaves no record. Several
MCP clients share it through one file, serialised by a lock file, or through one HTTP service.

**Basic Memory** keeps knowledge as Markdown files, each an entity with observations and wiki-link relations,
indexed in a local SQLite database, so people read and edit the same notes in an editor such as Obsidian. Its tools
write, edit, move and delete notes. Snapshots and point-in-time history are part of its hosted Cloud, which also
offers shared team workspaces. It is licensed AGPL-3.0.

**claude-mem** records what a session does: hooks hand each tool call to a local worker, a second agent turns the
activity into short observations and a summary at the session's end, and a new session is given a compact index of
the observations that matter for the project, fetching details when it needs them. Memory is kept in SQLite on the
machine, with optional cloud sync and a shared team workspace.

**Cognee** turns documents, code and conversations into a knowledge graph with vector search, extracting with an LLM
or a local model, and distils lessons from sessions. Its MCP server offers `remember`, `recall` and `forget`; by
default each MCP client gets a dataset of its own, and they can be set to share one.

**How vybelog differs.** These keep knowledge as notes, observations or extracted facts that are edited or deleted
as they change. vybelog keeps beliefs that an agent asserts, and never deletes or edits one: a change of mind is a
new claim with an edge to the old one and a reason, which the database requires. Every claim names the
configuration it holds under, the database checks what each edge may connect, and every read is bounded. Nothing in
vybelog calls a model: what is recorded is what the agents wrote.

## Zep and Graphiti

Graphiti builds temporal context graphs for agents. Each fact has a validity window, and when information changes the
old fact is invalidated, not deleted, so a query can ask what is true now or what was true at a point in time.
Everything traces back to the episodes it was built from. Graphiti needs a graph database and an LLM that supports
structured output, and has a reference MCP server. Zep is the managed service built on it.

This is the closest idea to vybelog's: both keep a superseded fact rather than overwriting it. The difference is who
decides. Graphiti builds and invalidates facts from the episodes it is given, with an LLM. In vybelog an agent
asserts the replacement itself, with a reason, the configuration and the sample size, and the database refuses a
replacement without a reason or a claim without a configuration.

## Mem0 and Letta

**Mem0** is a memory layer for AI assistants and agents, aimed at personalisation: it remembers users' preferences
and adapts to them. An LLM extracts facts from conversations; its current extraction only adds, so memories
accumulate and none is overwritten, and a memory can carry an expiry date. It runs as a library, a self-hosted server
or a hosted platform, with an MCP server.

**Letta**, formerly MemGPT, builds stateful agents with memory that learn over time. Agents run in its App Server,
locally or in Letta Cloud, and `letta-code` is its agent harness, with a terminal interface.

**How vybelog differs.** Both are memory for the agents and applications you build, or that run on their platform.
vybelog serves the coding agents your harness already runs, and what it records is the project's work: its findings,
decisions and open questions.

## MCP Agent Mail

MCP Agent Mail is a coordination layer for coding agents across Claude Code, Codex, Gemini CLI and others: agent
identities, inboxes and searchable message threads, and advisory file reservations, leases that signal an agent
means to edit a file or glob. It keeps messages in Git and indexes them in SQLite. Its Rust rewrite is the
maintained version.

**How vybelog differs.** vybelog sends no messages: those stay with the harness. What a track's agents are told is a
directive, recorded in the graph and shown on every reply to the track's agents until their next handoff, so it
remains part of the history. Its locks are not advisory: they are kernel locks on machine resources, CPUs, memory,
virtual machines and devices, held by a process bound to the agent and released when the agent ends.

## Choosing

| If what you need is | Use |
| --- | --- |
| Instructions every session follows | `CLAUDE.md` or `AGENTS.md` |
| Notes Claude keeps for you on one machine | Claude Code's auto memory |
| Messages and a task list between Claude Code sessions | Claude Code's agent teams |
| A Markdown knowledge base people and agents edit together | Basic Memory |
| A summarised record of what each session did | claude-mem |
| Knowledge extracted from documents, code and conversations | Cognee, or Graphiti |
| Memory for the users of an application you build | Mem0, or Letta |
| Messages and file reservations between agents of several harnesses | MCP Agent Mail |
| Findings and decisions that revise each other with reasons and configurations, tracks and handoffs, and locks on a shared machine | vybelog |

Several of these work together: vybelog beside `CLAUDE.md`, auto memory and a knowledge base is the usual case.

| | Licence | Runs |
| --- | --- | --- |
| The reference memory server | MIT, moving to Apache-2.0 | locally |
| Basic Memory | AGPL-3.0 | locally, or hosted |
| claude-mem | Apache-2.0 | locally, with optional cloud sync |
| Cognee | Apache-2.0 | self-hosted, or hosted |
| Graphiti | Apache-2.0 | self-hosted; Zep is hosted |
| Mem0 | Apache-2.0 | library, self-hosted, or hosted |
| Letta | Apache-2.0 | self-hosted, or hosted |
| MCP Agent Mail | MIT with a rider | locally |
| vybelog | AGPL-3.0 | locally, loopback only |

## Sources

- Claude Code: <https://code.claude.com/docs/en/memory> and <https://code.claude.com/docs/en/agent-teams>
- The reference memory server: <https://github.com/modelcontextprotocol/servers/tree/main/src/memory>
- Basic Memory: <https://github.com/basicmachines-co/basic-memory>
- claude-mem: <https://github.com/thedotmack/claude-mem>
- Cognee: <https://github.com/topoteretes/cognee>
- Graphiti and Zep: <https://github.com/getzep/graphiti>
- Mem0: <https://github.com/mem0ai/mem0> and <https://docs.mem0.ai/core-concepts/memory-operations/add>
- Letta: <https://github.com/letta-ai/letta>
- MCP Agent Mail: <https://github.com/Dicklesworthstone/mcp_agent_mail_rust>
