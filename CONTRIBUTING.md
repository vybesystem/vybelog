# Contributing

Merge requests, and pull requests on the GitHub mirror, are not accepted at this time. Issue reports are welcome, on
the [GitLab project](https://gitlab.com/vybesystem/vybelog/-/issues): what happened, how to reproduce it and what
you expected, or where the documentation falls short. Report a vulnerability as [SECURITY.md](SECURITY.md) says,
never in a public issue.

The rest of this guide is how vybelog is tested and released, for reading the code and running its tests yourself.

The design commitments in [README.md](README.md) are load-bearing: **the graph is append-only and the design
commitments come first.** A change that needs an `UPDATE`, a stored status, a timestamp on a row or an unbounded
read is a change to what the store is for, so argue it in an issue.

## Run the tests against a private Dolt

The tests drop and recreate databases. They refuse to run without `VYBELOG_TEST_MYSQL_URL`, and they must never
point at the default port (3399), which is where a real graph lives.

```sh
VYBELOG_DOLT_DIR=$HOME/.local/share/vybelog-test/dolt VYBELOG_DOLT_PORT=3500 \
  ./scripts/dolt-bootstrap.sh start
export VYBELOG_TEST_MYSQL_URL=mysql://root@127.0.0.1:3500
for v in RUNNING LOCK ROUTE; do export VYBELOG_${v}_DIR=$HOME/.local/share/vybelog-test/$v; done
cargo test --workspace --features vybelog-graph/cli
```

The three `VYBELOG_*_DIR` variables (`RUNNING`, `LOCK`, `ROUTE`) keep the tests' machine state out of your
real one. [docs/05-testing.md](docs/05-testing.md) has the full guide.

## Lint and format

Both must be clean before a change is merged:

```sh
cargo clippy --workspace --all-targets --features vybelog-graph/cli -- -D warnings
cargo fmt --all --check
```

## The tool budget

`crates/vybelog-mcp/tests/tool_budget.rs` asserts the size of the `tools/list` reply. Every tool's name,
description and schema sit in every agent's context on every request, so the surface is a standing cost paid by
every session, and a small surface is one of vybelog's commitments ([docs/01](docs/01-schema-and-tools.md) §4.1).
The test fails when the surface grows. Growing it is a deliberate
edit to the named share in that file, with a reason, not a side effect.

## Style

Comments say why, not what. Write no clock times into node text or fixtures. Commit messages say what changed and
why, in the imperative.

## Releasing

A release is a tag `vX.Y.Z` on `main`. In order:

1. `./scripts/version.sh X.Y.Z` sets the version in every place that carries it: the Cargo workspace and
   `Cargo.lock`, the harness packages and `harnesses/bun.lock`, and the mod's manifest. With no argument it prints
   the version, and fails, naming them, if the places disagree.
2. Add a `## X.Y.Z` section at the top of [CHANGELOG.md](CHANGELOG.md): what changed for someone using vybelog, and
   what an upgrade needs, such as a schema migration or a new Claude Code or opencode version the harnesses are
   built against.
3. Run the tests, lint and format checks above, and both harnesses' end-to-end suites
   ([docs/05](docs/05-testing.md) §2.1, §2.2), which CI cannot run: they drive real Claude Code and opencode
   sessions.
4. Commit, then tag and push both: `git tag -a vX.Y.Z -m "vybelog X.Y.Z"`, and push `main` and the tag.

On the tag, CI checks it against `scripts/version.sh`, builds the tarball with `scripts/package.sh`, and publishes a
release with the tarball, its SHA-256, and the changelog's section as its notes. `scripts/package.sh` builds the same
tarball into `dist/` on a workstation, from a clean working tree.

## Licensing

vybelog is licensed under the GNU Affero General Public License, version 3 only ([LICENSE](LICENSE)). The Claude
Code mod carries an additional permission to be combined with Claude Code
([LICENSE-EXCEPTION](harnesses/claude-code/plugin/LICENSE-EXCEPTION)).
