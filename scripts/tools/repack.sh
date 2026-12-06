#!/usr/bin/env bash
# Repacks a verified Streamlink build as the zip the app unpacks: the Linux AppImage's contents
# (run through its AppRun, never mounted; as scripts/appimage/build.sh bundles it) or the Windows
# portable build without its top folder and ffmpeg\, which ghost-tv doesn't use. Refuses links
# that leave their folder and special files, as the app would. Deterministic: sorted entries,
# fixed times, no extra attributes, so the same build gives the same zip.
#
# Usage: scripts/tools/repack.sh linux <streamlink.AppImage | extracted folder> <out.zip>
#        scripts/tools/repack.sh windows <streamlink-…-x86_64.zip> <out.zip>
# Needs zip and unzip.
set -euo pipefail

kind=${1:?usage: repack.sh linux|windows <input> <out.zip>}
input=${2:?usage: repack.sh linux|windows <input> <out.zip>}
out=${3:?usage: repack.sh linux|windows <input> <out.zip>}
out=$(realpath -m "$out")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fail() { echo "repack: $*" >&2; exit 1; }

case "$kind" in
  linux)
    if [ -d "$input" ]; then
      cp -a "$input" "$work/root"
    else
      image=$(realpath "$input")
      chmod +x "$image"
      (cd "$work" && "$image" --appimage-extract >/dev/null)
      mv "$work/squashfs-root" "$work/root"
    fi
    [ -f "$work/root/AppRun" ] || fail "no AppRun at the top of $input"
    ;;
  windows)
    unzip -q "$input" -d "$work/unzipped"
    tops=("$work/unzipped"/*)
    [ "${#tops[@]}" -eq 1 ] && [ -d "${tops[0]}" ] || fail "$input should hold one folder"
    mv "${tops[0]}" "$work/root"
    rm -rf "$work/root/ffmpeg"
    [ -f "$work/root/bin/streamlink.exe" ] || fail "no bin/streamlink.exe in $input"
    ;;
  *) fail "unknown kind $kind (linux or windows)" ;;
esac

cd "$work/root"
special=$(find . ! -type f ! -type d ! -type l -print -quit)
[ -z "$special" ] || fail "$special is a device, pipe or socket"
while IFS= read -r -d '' link; do
  target=$(readlink "$link")
  case "/$target/" in
    //*|*/../*|*/./*|*//*) fail "$link links to $target, outside its folder" ;;
  esac
  case "$target" in *\\*|*:*) fail "$link links to $target" ;; esac
done < <(find . -type l -print0)
# Owner-writable only; the app sets its own permissions anyway.
chmod -R go-w .
find . -exec touch -h -d @315532800 {} +
rm -f "$out"
find . -mindepth 1 | LC_ALL=C sort | sed 's|^\./||' | TZ=UTC zip -X -y -q -@ "$out"
echo "repack: $out ($(stat -c %s "$out") bytes, $(find . -mindepth 1 | wc -l) entries)"