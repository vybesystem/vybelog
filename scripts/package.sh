#!/usr/bin/env bash
# Build a release tarball into dist/.
#
#   scripts/package.sh              build the release binaries, then package
#   scripts/package.sh --no-build   package the binaries already in target/release
#
# The tarball is laid out as a checkout, so `./scripts/install.sh --no-build`
# installs from it with no Rust toolchain and no Bun, and the Claude Code mod and
# the opencode plugin are read from it as from a checkout. It holds:
#   - the committed tree at HEAD, never docs/private (git archive, so nothing
#     untracked or ignored rides along);
#   - target/release/vybelog and vybelog-mcp, built from that tree;
#   - THIRD-PARTY-LICENSES, the licences of the crates built into them
#     (scripts/third-party.sh);
#   - the harnesses' packages, installed with --production --omit=peer: at run time
#     the plugin needs only its workspace link, and opencode maps Solid and OpenTUI,
#     its peers, to its own copies (docs/08 §6.1), so neither the development tools
#     nor the peers ride along. No third-party package does.
#
# Dolt is not in it: it is installed on its own (docs/03 §1). The tarball is
# reproducible from the commit: entries are sorted, owned by root, and dated with
# the commit's time.
set -euo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$REPO/target}"
DO_BUILD=1
for arg in "$@"; do
  case "$arg" in
    --no-build) DO_BUILD=0 ;;
    -h|--help) sed -n '2,5p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done
cd "$REPO"

VERSION="$(scripts/version.sh)"
awk -v v="$VERSION" '$1 == "##" && $2 == v { found = 1 } END { exit !found }' CHANGELOG.md \
  || { echo "CHANGELOG.md has no '## $VERSION' section" >&2; exit 1; }
# The binaries are built from the working tree and the rest is taken from HEAD: the two must be the same.
git diff --quiet HEAD -- \
  || { echo "the working tree has uncommitted changes; commit them, so the tarball is HEAD" >&2; exit 1; }
command -v bun >/dev/null 2>&1 \
  || { echo "packaging needs Bun on PATH, to install the harnesses' packages" >&2; exit 1; }

if [ "$DO_BUILD" = 1 ]; then
  cargo build --release --locked -p vybelog-graph --features cli
  cargo build --release --locked -p vybelog-mcp
fi
for bin in vybelog vybelog-mcp; do
  have="$("$TARGET/release/$bin" --version 2>/dev/null || true)"
  [ "$have" = "$bin $VERSION" ] \
    || { echo "$TARGET/release/$bin is '${have:-missing}', not $bin $VERSION; build it" >&2; exit 1; }
done

NAME="vybelog-$VERSION-linux-$(uname -m)"
DIST="$REPO/dist"
STAGE="$DIST/$NAME"
rm -rf "$STAGE" "$DIST/$NAME.tar.gz" "$DIST/$NAME.tar.gz.sha256"
mkdir -p "$STAGE/target/release"

git archive --format=tar HEAD -- . ':(exclude)docs/private' | tar -x -C "$STAGE"
install -m 0755 "$TARGET/release/vybelog" "$TARGET/release/vybelog-mcp" "$STAGE/target/release/"
scripts/third-party.sh > "$STAGE/THIRD-PARTY-LICENSES"
( cd "$STAGE/harnesses" && bun install --production --omit=peer --frozen-lockfile >/dev/null )
# The workspace links are not followed, so any package.json found is a third-party package, shipped unlisted.
extra="$(find "$STAGE/harnesses" -path '*/node_modules/*' -name package.json | head -5)"
[ -z "$extra" ] || { echo "the harnesses' install brought third-party packages:" >&2; echo "$extra" >&2; exit 1; }
# A link that leaves the tree would name this machine; the installs make none, and the tarball must not carry one.
outside="$(find "$STAGE" -type l -lname '/*')"
[ -z "$outside" ] || { echo "absolute links in the tree:" >&2; echo "$outside" >&2; exit 1; }

STAMP="$(git log -1 --format=%ct HEAD)"
tar -C "$DIST" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$STAMP" -cf - "$NAME" \
  | gzip -n -9 > "$DIST/$NAME.tar.gz"
( cd "$DIST" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256" )
rm -rf "$STAGE"

echo "$DIST/$NAME.tar.gz ($(du -h "$DIST/$NAME.tar.gz" | cut -f1))"
echo "$DIST/$NAME.tar.gz.sha256"
