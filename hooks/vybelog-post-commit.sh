#!/usr/bin/env bash
# PostToolUse(Bash) hook — fold a new git commit into the graph.
#
# Commit messages seed Claim, Decision and Artifact nodes: the commit parser
# captures most of the value at near-zero extra discipline, because the commit
# message is already the agents' working channel, so the graph fills itself.
#
# Strict mode only. The seeder's --infer flag would treat every subject line as
# a claim; that is a deliberate choice a human makes, not something a hook does
# behind their back. Only explicit `Claim:` / `Supersedes:` trailers are read.
#
# The work is `vybelog hook post-commit` (docs/08 §3.5), which the opencode
# plugin calls too: which repository the commit was made in is found from the
# evidence, a HEAD that moved in the last two minutes, among where the command
# ran, the project directory and the repositories directly inside it, and each
# is seeded with `--limit 1`. This script keeps the cheap filters, so that no
# process starts for a command that made no commit or with the graph down.
set -uo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
VYBELOG_DOLT_URL="${VYBELOG_DOLT_URL:-mysql://root@127.0.0.1:3399/vybelog}"

[ -x "$VYBELOG_BIN" ] || exit 0

# The hook receives the tool call as JSON on stdin.
payload="$(timeout 2 cat 2>/dev/null)" || exit 0
case "$payload" in
  *'"tool_name"'*'"Bash"'*) ;;
  *) exit 0 ;;
esac
# Only react to an actual commit. `git commit` appears in plenty of commands
# that do not create one (`git commit --dry-run`, `git log`), so this is a
# cheap filter and the seeder is idempotent if it fires spuriously.
case "$payload" in
  *'git commit'*) ;;
  *) exit 0 ;;
esac

timeout 1 bash -c "</dev/tcp/127.0.0.1/${VYBELOG_DOLT_PORT:-3399}" 2>/dev/null || exit 0

# The project directory is Claude Code's, from the environment, as before.
export CLAUDE_PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"
printf '%s' "$payload" \
  | timeout 40 "$VYBELOG_BIN" --dolt-url "$VYBELOG_DOLT_URL" hook post-commit >/dev/null 2>&1

exit 0
