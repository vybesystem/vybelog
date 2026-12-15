#!/usr/bin/env bash
# PreToolUse(mcp__vybelog__remember, mcp__vybelog__link, mcp__vybelog__hold,
# mcp__vybelog__recall) hook — say who is writing, who is taking a lock, or
# which subagent is asking. A `link` names its writer only when it voids an
# edge, so every other `link` passes through untouched. A `recall` gets
# `caller`, never `agent` (there `agent` names whose notes to read), and only
# inside a subagent: a main session's reads stay anonymous, so it is never
# bound to a track it resumes to read.
#
# One graph server is shared by every agent on the machine, and most of its
# callers are subagents on their parent's connection, so the server cannot tell
# them apart: for a month every node in the graph was attributed to the server
# itself. The harness does know who is calling and tells a hook, so this fills
# in the `agent` argument when the caller left it out. Nothing has to
# be said in any prompt.
#
# The name is `<role>@<id>`. The role is the description the parent gave the
# subagent when it spawned it (or a workflow's label for it), read from the
# small file Claude Code keeps beside the session transcript; when that cannot
# be found the agent's type stands in, and `vybelog hook status` will say so at
# the next session start.
#
# The same three rules as the other hooks, and one more because this one sits
# in front of every write:
#   1. It must never block. Any failure exits 0 with no output.
#   2. It must be fast. Hard timeout; no database, no network, two small files.
#   3. It must be small. It prints one JSON object or nothing.
#   4. It decides nothing. It changes one argument and leaves the question of
#      whether the call may run exactly where it was.
#
# No output means "send the call as the model wrote it", which is also what
# happens for a caller that named itself.
set -uo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
[ -x "$VYBELOG_BIN" ] || exit 0

# The hook's JSON arrives on stdin and is passed straight through.
timeout 2 "$VYBELOG_BIN" hook identity 2>/dev/null
exit 0
