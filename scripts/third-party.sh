#!/usr/bin/env bash
# The licences of the third-party crates built into vybelog's binaries.
#
#   scripts/third-party.sh > THIRD-PARTY-LICENSES
#
# vybelog and vybelog-mcp carry code from every crate they depend on, and most of
# those crates' licences ask that their text, and any notice, travel with each
# copy of the binaries. scripts/package.sh puts this file in the release tarball.
#
# The crates are the ones `cargo tree` resolves for the two binaries on this host,
# proc macros included. Each one's licence and notice files are read from Cargo's
# registry, so the crates must already be fetched, as a build leaves them. A text
# shared word for word by several crates is written once, under all their names.
set -euo pipefail
shopt -s nullglob

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
REGISTRY="${CARGO_HOME:-$HOME/.cargo}/registry/src"
cd "$REPO"

HOST="$(rustc -vV | sed -n 's/^host: //p')"
# name version|licence, one line per crate; vybelog's own crates are path dependencies, shown with their path.
CRATES="$(cargo tree --locked -e normal --target "$HOST" --prefix none \
  -p vybelog-graph -p vybelog-mcp --features vybelog-graph/cli -f '{p}|{l}' \
  | sed -e 's/ (\*)$//' -e 's/ (proc-macro)//' | grep -v -e ' (/' -e '^$' | sort -u)"

declare -A users=() first=()
order=()
listing=""
bare=""
while IFS='|' read -r spec licence; do
  name="${spec% v*}"
  version="${spec##* v}"
  dirs=("$REGISTRY"/*/"$name-$version")
  [ "${#dirs[@]}" -gt 0 ] \
    || { echo "$name $version is not in $REGISTRY; build first, so Cargo fetches it" >&2; exit 1; }
  dir="${dirs[0]}"
  listing+="$(printf '  %-36s %s' "$name $version" "${licence:-no licence declared}")"$'\n'
  files="$(find "$dir" -maxdepth 1 -type f \( -iname 'licen[cs]e*' -o -iname 'copying*' \
    -o -iname 'unlicense*' -o -iname 'notice*' \) | sort)"
  [ -d "$dir/LICENSES" ] && files+=$'\n'"$(find "$dir/LICENSES" -maxdepth 1 -type f | sort)"
  files="$(printf '%s\n' "$files" | sed '/^$/d')"
  if [ -z "$files" ]; then
    bare+="  $name $version, under $licence"$'\n'
    continue
  fi
  while IFS= read -r file; do
    sum="$(sha256sum "$file" | cut -d' ' -f1)"
    if [ -z "${first[$sum]:-}" ]; then
      first[$sum]="$file"
      order+=("$sum")
    fi
    users[$sum]+="${users[$sum]:+, }$name $version"
  done <<< "$files"
done <<< "$CRATES"

rule="$(printf '=%.0s' {1..80})"
cat <<EOF
Third-party licences in vybelog's binaries

target/release/vybelog and target/release/vybelog-mcp are built from vybelog's
own crates, licensed under the GNU Affero General Public License, version 3
only (LICENSE), and from the crates below. Their licence and notice texts follow
the list, each text once, under the crates that carry it.

Crates
$listing
EOF
if [ -n "$bare" ]; then
  printf '%s\n%s\n%s\n' 'These carry no licence file in their package; each is used under the licence' \
    'it names, whose text appears below under the crates that carry it:' "$bare"
  printf 'crates with no licence file in their package:\n%s' "$bare" >&2
fi
for sum in "${order[@]}"; do
  file="${first[$sum]}"
  printf '%s\n%s\n(%s)\n%s\n\n' "$rule" "${users[$sum]}" "${file#"$REGISTRY"/*/}" "$rule"
  cat "$file"
  printf '\n'
done
