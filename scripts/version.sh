#!/usr/bin/env bash
# The release version, in every place that carries it.
#
#   scripts/version.sh          print the version; fail, naming them, if the places disagree
#   scripts/version.sh 0.2.0    set it everywhere
#
# The places: the Cargo workspace and the crates' entries in Cargo.lock; the three
# harness packages and their entries in harnesses/bun.lock; and the Claude Code
# mod's manifest. Both lockfiles are edited here rather than regenerated, so that
# `cargo build --locked` and `bun install --frozen-lockfile` pass without a network.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO"

PACKAGES=(harnesses/shared/package.json harnesses/opencode/package.json harnesses/claude-code/package.json
          harnesses/claude-code/plugin/.claude-plugin/plugin.json)
CRATES="vybelog-core|vybelog-graph|vybelog-lock|vybelog-mcp|vybelog-running"
WORKSPACES="@vybelog/harness|vybelog-opencode|vybelog-claude-code"

# Each place, and the version it holds, one per line. A workspace's name holds a `/`, so its
# address is delimited by `%`.
found() {
  printf 'Cargo.toml %s\n' "$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)"
  sed -n -E "/^name = \"($CRATES)\"\$/{s/^name = \"(.*)\"/\1/;h;n;s/^version = \"([^\"]*)\"/\1/;H;x;s/\n/ /;s/^/Cargo.lock:/;p}" Cargo.lock
  for f in "${PACKAGES[@]}"; do
    printf '%s %s\n' "$f" "$(sed -n 's/^  "version": "\([^"]*\)",*$/\1/p' "$f" | head -n 1)"
  done
  sed -n -E "\\%\"name\": \"($WORKSPACES)\",\$%{s/.*\"name\": \"(.*)\",/\1/;h;n;s/.*\"version\": \"([^\"]*)\",*/\1/;H;x;s/\n/ /;s/^/harnesses\/bun.lock:/;p}" harnesses/bun.lock
}

if [ $# -eq 0 ]; then
  version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml)"
  off="$(found | awk -v v="$version" '$2 != v')"
  if [ -n "$off" ]; then
    echo "Cargo.toml says $version; these say otherwise:" >&2
    printf '  %s\n' "$off" >&2
    echo "set one version everywhere with: scripts/version.sh $version" >&2
    exit 1
  fi
  # Five crates, four manifests and three workspaces: a count that falls short means a place was not found.
  if [ "$(found | wc -l)" -ne 13 ]; then
    echo "found $(found | wc -l) of the 13 places that carry the version:" >&2
    found >&2
    exit 1
  fi
  echo "$version"
  exit 0
fi

new="$1"
[[ "$new" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "not a version: $new (want X.Y.Z)" >&2; exit 2; }

sed -i "s/^version = \"[^\"]*\"/version = \"$new\"/" Cargo.toml
sed -i -E "/^name = \"($CRATES)\"\$/{n;s/^version = \"[^\"]*\"/version = \"$new\"/}" Cargo.lock
for f in "${PACKAGES[@]}"; do
  sed -i "0,/^  \"version\": \"[^\"]*\"/s//  \"version\": \"$new\"/" "$f"
done
sed -i -E "\\%\"name\": \"($WORKSPACES)\",\$%{n;s/\"version\": \"[^\"]*\"/\"version\": \"$new\"/}" harnesses/bun.lock

"$0" >/dev/null
echo "$new, in the Cargo workspace, Cargo.lock, the harness packages, bun.lock and the mod's manifest"
grep -q "^## $new\$" CHANGELOG.md || echo "now add a '## $new' section to CHANGELOG.md"
