#!/usr/bin/env bash
# The baseline the smoke test compares the new builds with: the Linux yt-dlp and Streamlink the
# verified published list names (checked against its SHA-256s), else the versions pinned in
# scripts/appimage/pins.txt (checked against theirs, Streamlink repacked without running it).
# Writes <out>/yt-dlp.zip, <out>/streamlink.zip and <out>/what.txt.
#
# Usage: GH_REPO=<owner/name> scripts/tools/baseline.sh <previous dir> <out>
# Needs curl, jq, sha256sum, gh (GH_TOKEN set), and what repack.sh needs.
set -euo pipefail

previous=${1:?usage: baseline.sh <previous dir> <out>}
out=${2:?usage: baseline.sh <previous dir> <out>}
here=$(dirname "${BASH_SOURCE[0]}")
mkdir -p "$out"
fail() { echo "baseline: $*" >&2; exit 1; }
check() { [ "$(sha256sum "$1" | cut -d' ' -f1)" = "$2" ] || fail "$1 doesn't match the SHA-256 $2"; }

if [ "$(cat "$previous/state" 2>/dev/null)" = verified ]; then
  list=$previous/tools.json
  target() { jq -r --arg t "$1" ".tools[\"$2\"].targets[\$t].$3" "$list"; }
  curl -sSfL --retry 3 -o "$out/yt-dlp.zip" "$(target linux-x86_64 yt-dlp url)"
  check "$out/yt-dlp.zip" "$(target linux-x86_64 yt-dlp sha256)"
  name=$(basename "$(target linux-x86_64 streamlink url)")
  gh release download tools --repo "$GH_REPO" --dir "$out" --pattern "$name"
  mv "$out/$name" "$out/streamlink.zip"
  check "$out/streamlink.zip" "$(target linux-x86_64 streamlink sha256)"
  echo "the published list's: yt-dlp $(jq -r '.tools["yt-dlp"].version' "$list"), Streamlink $(jq -r .tools.streamlink.version "$list")" > "$out/what.txt"
else
  "$here/../appimage/fetch.sh" "$out/pins" yt-dlp streamlink
  cp "$out"/pins/yt-dlp-*.yt-dlp_linux.zip "$out/yt-dlp.zip"
  "$here/repack.sh" linux "$(ls "$out"/pins/streamlink-*.AppImage)" "$out/streamlink.zip"
  rm -rf "$out/pins"
  pinned() { awk -v n="$1" '$1 == n { print $2 }' "$here/../appimage/pins.txt"; }
  echo "the pinned ones: yt-dlp $(pinned yt-dlp), Streamlink $(pinned streamlink)" > "$out/what.txt"
fi