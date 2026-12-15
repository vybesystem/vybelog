#!/usr/bin/env bash
# SessionStart hook — brief a cold session on what is unresolved.
#
# This is the "50 First Dates" fix: a new session has no idea that two earlier
# agents reached opposite conclusions, or that a question it is about to answer
# by guessing is already waiting on the user. In the motivating session that
# gap cost hours.
#
# Three rules, because this runs on EVERY session start:
#   1. It must never block. Any failure exits 0 silently.
#   2. It must be fast. Hard timeout; the graph is a nicety, not a gate.
#   3. It must be small. A verbose briefing taxes every session forever, which
#      is the same standing-cost argument that keeps the tool schemas small.
#
# The briefing is for THIS project. One graph serves every project on the
# machine, and unscoped it briefed each of them on whichever project had
# written most.
set -uo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
VYBELOG_DOLT_URL="${VYBELOG_DOLT_URL:-mysql://root@127.0.0.1:3399/vybelog}"
VYBELOG_CONTEXT_TOKENS="${VYBELOG_CONTEXT_TOKENS:-400}"
PROJECT_DIR="${CLAUDE_PROJECT_DIR:-$PWD}"

# Nothing installed: say nothing at all. A hook that complains on every
# session start is worse than a hook that does nothing.
[ -x "$VYBELOG_BIN" ] || exit 0

# What is unresolved in the graph. Empty when the server is down, when there is
# nothing to say, or when the only thing to say is "nothing unresolved".
out=""
if timeout 1 bash -c "</dev/tcp/127.0.0.1/${VYBELOG_DOLT_PORT:-3399}" 2>/dev/null; then
  out="$(timeout 5 "$VYBELOG_BIN" --dolt-url "$VYBELOG_DOLT_URL" \
          context --max-tokens "$VYBELOG_CONTEXT_TOKENS" --project-dir "$PROJECT_DIR" 2>/dev/null)" || out=""
  case "$out" in *"nothing unresolved"*) out="" ;; esac
fi

# Whether the identity hook has stopped finding subagents' roles. It reads them
# from a file Claude Code does not promise to keep writing, and when that file
# moves nothing fails: writes are quietly named by agent type instead. This is
# the one place that says so. Silent while roles are being found.
warn="$(timeout 2 "$VYBELOG_BIN" hook status 2>/dev/null)" || warn=""

[ -n "$out" ] || [ -n "$warn" ] || exit 0
[ -z "$out" ] || printf 'Shared graph memory (vybelog) — unresolved in this project:\n\n%s\n' "$out"
[ -z "$warn" ] || printf '%s\n' "$warn"
exit 0
