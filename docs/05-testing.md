# How to test the system

Five ways in, cheapest first. Each answers a different question.

| # | What you run | What it proves |
|---|---|---|
| 1 | `curl .../health` | it is alive |
| 2 | `cargo test --workspace --features vybelog-graph/cli`; for opencode and the Claude Code mod, `bun run test` and `bun run e2e` in `harnesses/` | the automated tests, including every constraint |
| 3 | `./scripts/demo.sh` | the design does the thing it exists for, narrated |
| 4 | a real Claude Code session | the MCP tools work from a model |
| 5 | two terminals | the lock actually excludes |

---

## 0. Bring it up

Everything except the unit tests needs the Dolt server.

```sh
./scripts/dolt-bootstrap.sh start        # graph database on 127.0.0.1:3399
vybelog migrate                             # create the schema (idempotent)
vybelog-mcp --agent-name "$(whoami)-main" & # MCP server on 127.0.0.1:8377
```

Or, so it survives logout and starts on boot:

```sh
cp scripts/systemd/vybelog-*.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now vybelog-dolt vybelog-mcp
loginctl enable-linger "$USER"           # keep running when logged out
```

---

## 1. Is it alive? (2 seconds)

```sh
./scripts/dolt-bootstrap.sh status
curl -s http://127.0.0.1:8377/health
claude mcp list | grep vybelog
```

Expect:

```
listening on 127.0.0.1:3399
{"dolt":"connected","live":true,"ready":true,"schema":"present"}
vybelog: http://127.0.0.1:8377/mcp (HTTP) - ✔ Connected
```

`"ready":false,"schema":"missing"` means the server is up but `vybelog migrate`
has not been run. The distinction is deliberate — §3.1's readiness-versus-liveness
point: an agent that is *busy* and an agent that is *wedged* look identical from
outside unless you separate the two probes.

---

## 2. The automated suite (about 30 seconds)

**The tests never default to the live graph.** They drop and recreate databases, and `127.0.0.1:3399` is the live
graph on this machine, so a test run with no `VYBELOG_TEST_MYSQL_URL` fails at once and says so, in both crates'
`tests/common`. Give them a Dolt of their own on another port:

```sh
export VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500
./scripts/dolt-bootstrap.sh start
export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500
cargo test --workspace --features vybelog-graph/cli   # the feature adds the CLI-driven watch test
./scripts/dolt-bootstrap.sh stop                      # with the same two variables
```

Commands that touch a Dolt on loopback run outside the Bash sandbox, which blocks it.

```sh
# with the private Dolt and VYBELOG_TEST_MYSQL_URL above
cargo test --workspace --features vybelog-graph/cli
```

Expect every test to pass (several hundred; two are ignored by default, a 45-second wait and a measurement run by
hand). Without the feature the tests that run the `vybelog` binary are skipped. They create and drop their own
`vybelog_test_*` databases and never touch your real graph.

What is worth knowing about these tests: the constraint tests deliberately
**bypass the Rust validator and issue raw SQL**. The rules are enforced in
the database, not by convention, so a test that only exercised the
Rust checks would prove nothing about the property actually claimed.

Run one group at a time:

```sh
cargo test -p vybelog-core                          # 13 — vocabulary, connectivity invariant, voidable edges
cargo test -p vybelog-graph --test constraints      # 17 — what the database refuses
cargo test -p vybelog-graph --test acceptance       # 13 — the seven read queries
cargo test -p vybelog-graph --test versioning       # 3  — two agents, two branches, clean merge
cargo test -p vybelog-graph --test voids            # 4  — a decision answers; a mistaken edge is voided
cargo test -p vybelog-graph --test watch            # 1  — what was written since a cursor, and answers
cargo test -p vybelog-graph --features cli --test watch_cli  # 1 — the binary, through an outage
cargo test -p vybelog-lock                          # 100 — locking, fd inheritance, staleness, CPUs
cargo test -p vybelog-mcp                           # 25 — the tool budget, and the server over HTTP
cargo test -p vybelog-mcp --test channel            # 1  — a hookless agent asks; the coordinator answers
cargo test -p vybelog-graph --test owed              # 13 — the owed register: ids under a forced race, states, roles
cargo test -p vybelog-graph --test owed_reads        # 3  — bounded lists, counts, resume's owed part
cargo test -p vybelog-graph --test owed_import       # 4  — a synthetic register: every shape, ids kept, twice writes nothing
cargo test -p vybelog-graph --features cli --test owed_cli   # 2 — vybelog owed, writes and reads, import and export
cargo test -p vybelog-graph --features cli --test owed_hook  # 1 — Owed-Done and Owed through the post-commit hook
cargo test -p vybelog-mcp --test owed                # 5  — remember(kind="owed"), OW ids in links and reads, believe
```

The single most important one, because a configuration missing from a claim is
how one experiment's two answers get mistaken for a contradiction:

```sh
cargo test -p vybelog-lock --test fd_inheritance -- --nocapture
```

It has a **control experiment** — it opens the same lock file *without*
`O_CLOEXEC` and proves the lock then *does* leak to a child. Without that
control, the headline test could pass for the wrong reason.

### 2.1 The opencode plugin's tests

The plugin (`harnesses/`, `08-opencode.md` §9) has unit tests and end-to-end tests, run with Bun from `harnesses/`:

```sh
cd harnesses
bun install --frozen-lockfile
bun run check    # tsc, over both packages
bun run test     # unit tests: the shared model, and the plugin's parts and components (OpenTUI's testRender)
# End to end: real `opencode --standalone`, a scripted mock model (no paid model), this checkout's
# target/debug binaries, and the tests' Dolt from above.
cargo build --workspace --features vybelog-graph/cli
VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500 bun run e2e
```

- **Isolation.** Each end-to-end file runs on its own ports (8431–8444) and database. It uses private XDG, lock
  and running directories, under `$VYBELOG_E2E_DIR` when that is set.
- **The install test** (`install.e2e.test.ts`) runs `scripts/install.sh --opencode` into a home of its own, never
  yours. It builds the release binaries, so its first run takes minutes.
- **The TUI tests** drive opencode's TUI in a private tmux, and are skipped without tmux.
- **Another opencode.** `OPENCODE_BIN` names one (default `~/.opencode/bin/opencode`). After `opencode upgrade`,
  this is how to check the plugin against the new version.

### 2.2 The Claude Code mod's tests

The mod (`harnesses/claude-code`, `09-claude-code-mod.md` §7) has three kinds:

```sh
cd harnesses/claude-code
bun run sync     # the plugin's copy of harnesses/shared and its skill, after a change there
bun run check    # tsc over the plugin and the bun code, and claude plugin validate
bun run test     # the copy checks, then claude plugin test: the mod's hooks against the engine, on two surfaces
VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500 bun run e2e
```

- **The type check** needs the engine's declarations in `plugin/.claude-plugin/types/`. Claude Code lays them there
  whenever it loads the plugin from a folder it watches, as the end-to-end tests do.
- **End to end:**
  - **The setup:** real `claude` sessions, `-p` and the TUI in a private tmux, with the mod by `--plugin-dir`.
  - **No paid model:** a scripted model that speaks Anthropic's Messages API (`test/e2e/messages-mock.ts`), through
    `ANTHROPIC_BASE_URL` and a dummy key.
  - **Isolation:** a private `CLAUDE_CONFIG_DIR`, never `~/.claude`, and each file on its own ports (8451–8464).
  - **The install test** runs `scripts/install.sh --claude-mod` into a home and a configuration of its own. It builds
    the release binaries, so its first run takes minutes.
- **After a Claude Code update,** these tests are how to check the mod against the new version: its plugin API is
  early access.

---

## 3. The narrated demo — start here if you want to see the point

```sh
./scripts/demo.sh
```

Replays an incident into a throwaway `vybelog_demo` database: two
agents measure the same thing under two estimator configurations and reach
opposite conclusions. It then shows all seven read queries answering, and the
writes the schema refuses.

The four refusals are the part to read:

```
REFUSED  a supersession with no reason
         `supersedes` requires a non-empty reason: the why is the half Dolt's
         history cannot recover
REFUSED  a Measurement superseding an Agent
         `supersedes` rejects Measurement as its source; legal source types are
         Claim|Decision
REFUSED  under-config written as an edge
         set `config_id` on the Claim or Experiment itself, which is what makes
         it impossible to omit
REFUSED  a Claim citing a Config that does not exist
         Foreign key violation on fk: `fk_claim_config`
```

And the payoff, Q2:

```
displaced: carry-forward seeding converges 13% faster
because:   the 13% result was measured under a configuration with a wandering
           magnetometer declination
```

Safe to re-run — identifiers are content hashes, so it converges instead of
duplicating. Your real `vybelog` graph is untouched.

---

## 4. Live, from a Claude Code session

Start a **new** session (tools and hooks are read at startup), then:

```
/mcp          # vybelog should list: remember, recall, link
```

Ask the model to use them in plain language:

> Remember that the ICP degeneracy metric is 7.4x faster when parallelised,
> n=2, under a config called `icp-parallel`.

> What do we currently believe about ICP?

> That earlier claim was measured before the scorer fix. Supersede it and say why.

> Show me everything touching clm-3f2a9b1c4d5e.

That last one is `recall(query="node")` — the drill-down. Any read that hits its
budget reports the ids it withheld, and this is what resolves them:

```
[clm-3f2a9b1c4d5e] Claim — carry-forward seeding converges 166% slower
  -> supersedes    [clm-0123456789ab] carry-forward seeding converges 13% faster
     because: the 13% result was measured under a configuration with a
              wandering magnetometer declination
  -> under-config  [cfg-a13e27f91efb] ekf2-declination-pinned
```

Then check it landed, from a shell:

```sh
vybelog context                  # the briefing a cold session gets
```

Three things to watch for:

- **The configuration is mandatory.** Ask it to remember something *without* a
  configuration and it is refused, with an explanation rather than a code.
- **Provenance is automatic.** Every claim gets `produced-by → Run → ran-as →
  Agent` without the model doing anything. `vybelog context` and
  `recall(query="by_agent")` depend on it.
- **Superseding needs a reason.** A reasonless supersession is rejected by the
  database.

### The hooks

`SessionStart` briefs a cold session on what is unresolved. Test it directly:

```sh
bash ~/.claude/hooks/vybelog-session-start.sh
```

Silence is correct when the graph is empty or the server is down — the hook is
built to fail open and never block a turn. Seed something and it speaks:

```sh
vybelog seed --repo ~/src/some-repo --limit 5 --infer --config probe
bash ~/.claude/hooks/vybelog-session-start.sh
```

`PostToolUse` folds a new commit into the graph, in **strict mode** — only
explicit trailers, never inferred subject lines. Test the trailer vocabulary
without writing anything:

```sh
vybelog seed --repo . --limit 1 --dry-run
```

A commit that records a supersession properly:

```
Re-gate the ICP result against the scorer fix

Claim: parallel ICP is 7.4x faster with identical drift
Claim-n: 2
Claim-metric: speedup
Claim-value: 7.4
Config: icp-parallel
Supersedes: clm-0123456789ab
Supersedes-reason: the earlier figure predates the scorer fix
```

A blank line after the subject is conventional but not required — `vybelog` reads
the raw message and splits the subject itself, precisely so a forgotten blank
line does not silently discard every trailer.

---

## 5. The lock, in two terminals

This is tier 0 and has nothing to do with the graph.

```sh
# terminal 1 — hold the simulator
cargo run -p vybelog-lock --example hold -- sim 60
```

```sh
# terminal 2 — the refuser fails fast and names the holder
cargo run -p vybelog-lock --example hold -- sim 0
# ...and a different resource is not blocked at all
cargo run -p vybelog-lock --example hold -- gpu0 5
```

The properties to check: the same name blocks, a *different* name does not, the
refusal tells you the holder's pid, and killing terminal 1 frees the lock
immediately rather than leaving it wedged.

---

## 6. Tearing down

```sh
systemctl --user disable --now vybelog-dolt vybelog-mcp   # if you used systemd
./scripts/dolt-bootstrap.sh stop
```

Dropping the demo data, leaving your real graph alone:

```sh
dolt --data-dir ~/.local/share/vybelog/dolt sql -q "DROP DATABASE vybelog_demo;"
```

Removing the install entirely:

```sh
rm ~/.local/bin/vybelog ~/.local/bin/vybelog-mcp ~/.claude/hooks/vybelog-*.sh
claude mcp remove vybelog --scope user
# restore the settings backup the installer made:
ls ~/.claude/settings.json.vybelog-backup.*
```

---

## What is NOT tested, and why

Stated plainly rather than left to be discovered:

- **Running agents in containers** is not part of vybelog, so nothing tests it.
- **Messages between agents** (ordering, replay, routing) are the harness's, not
  vybelog's, so vybelog has no tests of its own for them.
- **`recall(query="evidence")` over MCP** returns results only for claims whose
  evidence arrived via `vybelog seed` or the library — `remember` does not write
  `Measurement`/`Artifact` nodes. The library path is covered by the acceptance
  tests; see `docs/01-schema-and-tools.md` §4.1.
