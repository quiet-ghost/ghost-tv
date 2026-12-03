#!/usr/bin/env bash
# Downloads the files in pins.txt into <dir> and checks their SHA-256, skipping ones already there.
#
# Usage: scripts/appimage/fetch.sh [--print-sha] <dir> [name...]
#   --print-sha  for a pin whose sha256 is `-`: print the digest to paste
#   name...      only these pins (default: all)
set -euo pipefail

print=0
if [ "${1:-}" = "--print-sha" ]; then print=1; shift; fi
dir=${1:?usage: fetch.sh [--print-sha] <dir> [name...]}
shift
only=" $* "
pins="$(dirname "${BASH_SOURCE[0]}")/pins.txt"
mkdir -p "$dir"

while read -r name version sha url; do
  case "$name" in ''|'#'*) continue ;; esac
  if [ "$only" != "  " ] && [[ "$only" != *" $name "* ]]; then continue; fi
  file="$dir/$name-$version.$(basename "$url")"
  if [ "$sha" != "-" ] && [ -f "$file" ] && echo "$sha  $file" | sha256sum -c --quiet - 2>/dev/null; then
    continue
  fi
  echo "fetch: $name $version"
  curl -sSfL --retry 3 --retry-all-errors -o "$file.part" "$url"
  actual=$(sha256sum "$file.part" | cut -d' ' -f1)
  if [ "$sha" = "-" ]; then
    if [ "$print" = 1 ]; then echo "$name $version $actual $url"; rm -f "$file.part"; continue; fi
    echo "fetch: $name has no sha256 in pins.txt; run with --print-sha and paste the digest." >&2
    exit 1
  fi
  if [ "$actual" != "$sha" ]; then
    echo "fetch: $name $version from $url has SHA-256 $actual, but pins.txt expects $sha. The download was deleted; nothing was built. Check the URL and upstream's checksums before changing the pin." >&2
    rm -f "$file.part"
    exit 1
  fi
  mv "$file.part" "$file"
done < "$pins"
