#!/usr/bin/env bash
# SubagentStart hook — tell a subagent the graph exists.
#
# A main session learns about the graph from the server's own instructions and
# from the SessionStart briefing. A subagent gets neither: SessionStart does
# not fire for it, and in the first project to use the graph 122 of the 168
# subagents that touched it had been told how by their parent, by hand, in the
# prompt. This says it once, for every subagent, so no prompt has to.
#
# Three rules, because this runs for EVERY subagent on the machine:
#   1. It must never block. Any failure exits 0 with no output.
#   2. It must be fast. Hard timeout; one loopback probe, no database.
#   3. It must be small. Every subagent pays for the text, including the many
#      that never touch the graph, so it is a few lines and stays that way.
set -uo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
[ -x "$VYBELOG_BIN" ] || exit 0

# Graph server down: say nothing. Telling a subagent about tools that will not
# answer is worse than not telling it.
timeout 1 bash -c "</dev/tcp/127.0.0.1/${VYBELOG_MCP_PORT:-8377}" 2>/dev/null || exit 0

timeout 2 "$VYBELOG_BIN" hook subagent-context 2>/dev/null
exit 0
