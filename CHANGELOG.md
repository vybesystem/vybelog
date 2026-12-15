# Changelog

What each release of vybelog changed, newest first. A release is a tag `v<version>` on `main`, with a tarball for
Linux laid out as a checkout: `./scripts/install.sh --no-build` installs from it (docs/03 §2, "From a release").
Upgrading over a graph in use: docs/03 §3.11.

## 0.1.0

The first public release.

### What it is

- **The graph memory**, served over MCP as five tools (`recall`, `remember`, `link`, `branch`, `hold`): claims,
  caveats, decisions and questions, each claim under a configuration the database requires. A belief changes by
  `supersedes`, `retracts` or `contradicts`, each with a reason; a mistaken edge is voided, never deleted. Ids are
  content hashes, and every read is bounded.
- **Locks on machine resources**: named, counted and weighted (`cpu` grants of particular CPUs, `memory`, `vm`,
  `heavy`, devices), working with the graph down, and a record of the processes agents left running.
- **Coordination**: tracks, briefs, handoffs, directives and `resume`; push entries; routing by step.
- **The owed register**: owed work with `OW-<n>` ids, states derived from edges, and import from and export to
  Markdown.
- **Claude Code**: five hooks, and an optional mod with a band, a pane (views, a graph explorer, settings with the
  compute resources table), cards in replies, and directives and answers pushed into running sessions.
- **opencode**: a plugin that does what the hooks do, with the same interface in opencode's terminal.
- **agy and other MCP clients**: an agent's identity and track declared in the endpoint URL or in headers.

### Requirements

- Linux. The release tarball is built for x86_64.
- Dolt 2.x; the autostart units run it from `~/.local/bin/dolt`.
- `python3`, with which the installer merges the hooks into Claude Code's settings, and the `claude` CLI to register
  the server.
- The Claude Code mod is built against Claude Code 2.1.311, whose mod API is early access; the opencode plugin
  against opencode 2.5.1. The installer says when the installed version differs.
- From source: a stable Rust toolchain (the workspace's `rust-version`, 1.88, at least), `git`, and Bun for the
  opencode plugin.

### Known limits

- The server binds to loopback and has no authentication. Bind it elsewhere only behind an authenticating proxy.
- It is tested only on Linux.
- `scripts/demo.sh` builds its example with cargo, so it needs the Rust toolchain, even installed from a release.
