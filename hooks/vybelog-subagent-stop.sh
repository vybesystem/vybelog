#!/usr/bin/env bash
# SubagentStop hook — let go of what the subagent held or left running.
#
# A lock is tied to the agent that took it (docs/06 §5.3): when its harness
# process exits the holder lets go by itself, but a subagent that finishes
# leaves its session alive, so this signals the holders whose owner file names
# that agent. It also marks the processes the agent recorded as its own to
# report, and, when the subagent is the spawn an open track's brief names, reads
# its transcript and records the step's outcome in the graph (docs/06 §8). The
# work is done by `vybelog hook subagent-stop`, which reads this hook's JSON on
# stdin; this script only makes sure it can neither block nor fail the session.
#
# Rules, because this runs for EVERY subagent on the machine:
#   1. It must never block. Any failure exits 0 with no output.
#   2. It must be fast. Hard timeout (3 s; the outcome write gives up after 2 s).
#   3. Releasing needs no server and no database: it works when vybelog-mcp and
#      Dolt are down, as tier-0 must. Only the outcome write connects to the
#      graph, at VYBELOG_DOLT_URL, and it is skipped silently where that fails.
set -uo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
[ -x "$VYBELOG_BIN" ] || exit 0

# The outcome write reads this from the environment; the other hooks name the
# same default, so a graph on another port is reached by setting it once.
VYBELOG_DOLT_URL="${VYBELOG_DOLT_URL:-mysql://root@127.0.0.1:3399/vybelog}"
export VYBELOG_DOLT_URL

timeout 3 "$VYBELOG_BIN" hook subagent-stop 2>/dev/null
exit 0
