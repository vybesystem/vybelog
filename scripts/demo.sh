#!/usr/bin/env bash
# Narrated end-to-end proof of the graph, using the incident that motivated it.
#
# Brings up Dolt if it is not already running, then replays the incident into a
# throwaway database and shows each of the seven read queries answering it,
# plus the writes the schema refuses.
#
# Safe to re-run: identifiers are content hashes, so it converges rather than
# duplicating. Your real graph (`vybelog`) is untouched; this uses
# `vybelog_demo`.
set -euo pipefail
REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO"
"$REPO/scripts/dolt-bootstrap.sh" start
exec cargo run -q -p vybelog-graph --features cli --example demo "$@"
