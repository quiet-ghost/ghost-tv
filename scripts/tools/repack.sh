#!/usr/bin/env bash
# Repacks a verified Streamlink build as the zip the app unpacks: the Linux AppImage's contents
# (the app runs its AppRun, never mounts it) or the Windows portable build without its top folder
# and ffmpeg\, which ghost-tv doesn't use. Runs nothing it was given: the AppImage's squashfs is
# read with unsquashfs from where its ELF runtime ends, which gives the same files as
# --appimage-extract. Refuses links that leave their folder, any link in the Windows build (the
# app refuses links there), and special files, as the app would. Deterministic: sorted entries,
# fixed times, no extra attributes, so the same build gives the same zip.
#
# Usage: scripts/tools/repack.sh linux <streamlink.AppImage | extracted folder> <out.zip>
#        scripts/tools/repack.sh windows <streamlink-…-x86_64.zip> <out.zip>
# Needs zip, unzip, python3 and (for an AppImage) unsquashfs.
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
      # Where the squashfs starts: the end of the ELF runtime's section headers. Anything but a
      # little-endian ELF64 executable is refused.
      offset=$(python3 -I - "$input" <<'PY'
import struct, sys
head = open(sys.argv[1], "rb").read(64)
if len(head) < 64 or head[:4] != b"\x7fELF" or head[4] != 2 or head[5] != 1:
    sys.exit("not a little-endian 64-bit ELF file")
shoff, = struct.unpack_from("<Q", head, 0x28)
shentsize, shnum = struct.unpack_from("<HH", head, 0x3A)
if shentsize != 64 or shnum == 0:
    sys.exit("unexpected ELF section headers")
print(shoff + shentsize * shnum)
PY
) || fail "$input isn't an AppImage this script can read"
      [ "$(head -c "$((offset + 4))" "$input" | tail -c 4)" = hsqs ] || fail "no squashfs at offset $offset in $input"
      unsquashfs -q -no-xattrs -d "$work/root" -o "$offset" "$input" >/dev/null
    fi
    [ -f "$work/root/AppRun" ] || fail "no AppRun at the top of $input"
    ;;
  windows)
    unzip -q "$input" -d "$work/unzipped"
    tops=("$work/unzipped"/*)
    if [ "${#tops[@]}" -ne 1 ] || [ ! -d "${tops[0]}" ]; then fail "$input should hold one folder"; fi
    mv "${tops[0]}" "$work/root"
    rm -rf "$work/root/ffmpeg"
    [ -f "$work/root/bin/streamlink.exe" ] || fail "no bin/streamlink.exe in $input"
    windows_link=$(find "$work/root" -type l -print -quit)
    [ -z "$windows_link" ] || fail "${windows_link#"$work/root/"} is a link, and the app refuses links on Windows"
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