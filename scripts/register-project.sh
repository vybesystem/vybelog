#!/usr/bin/env bash
# Give a project its own vybelog endpoint.
#
# One graph serves every project on the machine. A project that registers
# `/mcp/<project>` has its writes tagged with that project and its reads
# limited to it; a project that does not keeps using the machine-wide `/mcp`
# endpoint, where writes are untagged and reads see everything.
#
# What this changes, exactly: one `local`-scope MCP entry for the project, in
# ~/.claude.json, which overrides the machine-wide `user`-scope entry of the
# same name while Claude Code runs in that directory. Nothing is written to the
# project. Undo with:  cd <project> && claude mcp remove vybelog --scope local
#
# The name comes from `vybelog project-name`, which is also what the session and
# post-commit hooks call, so the endpoint and the briefing agree without the
# name being typed anywhere.
set -euo pipefail

VYBELOG_BIN="${VYBELOG_BIN:-$HOME/.local/bin/vybelog}"
MCP_BIND="${MCP_BIND:-127.0.0.1:8377}"
DIR="${1:-$PWD}"

[ -x "$VYBELOG_BIN" ] || { echo "vybelog is not installed at $VYBELOG_BIN; run scripts/install.sh first" >&2; exit 1; }
command -v claude >/dev/null 2>&1 || { echo "claude CLI not found" >&2; exit 1; }

NAME="$("$VYBELOG_BIN" project-name "$DIR")"
URL="http://${MCP_BIND}/mcp/${NAME}"

cd "$DIR"
claude mcp remove vybelog --scope local >/dev/null 2>&1 || true
claude mcp add --scope local --transport http vybelog "$URL"
echo "[vybelog] $DIR is project '$NAME' at $URL"
echo "[vybelog] restart Claude Code sessions in this project to pick it up"
