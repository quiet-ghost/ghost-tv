#!/usr/bin/env bash
# Packages a finished runtime build (called by build-linux.sh and build-windows.sh).
#
#   scripts/runtime/package.sh <linux|windows> <prefix> <work> <sources-dir> <out-dir>
#
# Writes to <out-dir>, with <name> = libmpv-<mpv>-ffmpeg-<ffmpeg>-lgpl-<platform>-x64:
#   <name>.tar.xz (Linux) or <name>.zip (Windows)  the libraries, headers, pkg-config files,
#       ffmpeg/ffprobe, licences, the build scripts and manifest.json
#   <name>.manifest.json                          the same manifest, to read without unpacking
#   <name>-sources.tar                            the LGPL source offer: the exact source tarballs
#                                                 built from and the build scripts
#   SHA256SUMS
set -euo pipefail
platform=$1 PREFIX=$2 WORK=$3 SRC=$4 OUT=$5
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
repo=$(cd "$here/../.." && pwd)
# shellcheck source=scripts/runtime/lib.sh
. "$here/lib.sh"

name=libmpv-$(src_field mpv 2)-ffmpeg-$(src_field ffmpeg 2)-lgpl-$platform-x64
stage=$WORK/stage/$name
rm -rf "$stage" && mkdir -p "$stage"/{lib,bin,include}

# Reproducible archives: sorted, fixed owner, mtime from the commit being built.
epoch=${SOURCE_DATE_EPOCH:-$(git -C "$repo" log -1 --format=%ct 2>/dev/null || echo 0)}
det_tar() { tar --sort=name --mtime="@$epoch" --owner=0 --group=0 --numeric-owner --format=gnu "$@"; }

cp -a "$PREFIX/include/." "$stage/include/"
if [[ $platform == linux ]]; then
  cp -a "$PREFIX"/lib/lib*.so* "$stage/lib/"
  cp -a "$PREFIX"/bin/ffmpeg "$PREFIX"/bin/ffprobe "$stage/bin/"
  strip=strip
  find "$stage/lib" -type f -name '*.so*' -exec "$strip" --strip-unneeded {} +
  "$strip" "$stage"/bin/*
else
  cp -a "$PREFIX"/bin/*.dll "$PREFIX"/bin/ffmpeg.exe "$PREFIX"/bin/ffprobe.exe "$stage/bin/"
  cp -a "$PREFIX"/lib/*.dll.a "$PREFIX"/lib/*.lib "$PREFIX"/lib/*.def "$stage/lib/"
  strip=llvm-strip
  "$strip" --strip-unneeded "$stage"/bin/*.dll "$stage"/bin/*.exe
fi
mkdir -p "$stage/lib/pkgconfig"
for pc in "$PREFIX"/lib/pkgconfig/{mpv,libav*,libsw*}.pc; do
  [[ -f $pc ]] || continue
  # Relocatable (resolved from wherever the package is unpacked), and for shared linking only:
  # the private dependencies are inside the libraries or come from the system.
  sed -e 's|^prefix=.*|prefix=${pcfiledir}/../..|' -e '/^Requires\.private:/d' -e '/^Libs\.private:/d' \
    "$pc" >"$stage/lib/pkgconfig/${pc##*/}"
done

copy_licences "$stage/licenses"
cp "$here/SOURCE-OFFER.md" "$stage/licenses/"

# The build scripts, as they were for this build (also part of the source offer).
mkdir -p "$stage/build"
det_tar -C "$repo" -czf "$stage/build/build-scripts.tar.gz" scripts/runtime .github/workflows/runtime.yml docs/runtime-builds.md

# What each shipped binary needs from the system, for the manifest.
deps=$WORK/deps.txt
: >"$deps"
if [[ $platform == linux ]]; then
  for f in "$stage"/lib/*.so.* "$stage"/bin/*; do
    [[ -L $f ]] && continue
    readelf -d "$f" | sed -n "s|.*(NEEDED).*\[\(.*\)\]|${f#"$stage"/}: \1|p" >>"$deps"
  done
else
  for f in "$stage"/bin/*.dll "$stage"/bin/*.exe; do
    llvm-objdump -p "$f" | sed -n "s|^ *DLL Name: \(.*\)|${f#"$stage"/}: \1|p" >>"$deps"
  done
  # Windows' own DLLs don't start with "lib"; MinGW's runtimes (libc++, libunwind, libwinpthread,
  # libgcc) do. Any such import that the package doesn't carry would fail to load on users' PCs.
  missing=$(awk 'tolower($2) ~ /^lib/ { print $2 }' "$deps" | sort -u | while read -r dll; do
    [[ -e $stage/bin/$dll ]] || echo "$dll"; done)
  if [[ -n $missing ]]; then
    echo "package.sh: the DLLs import runtime libraries the package doesn't ship:" $missing >&2
    grep -i -E "$(echo $missing | tr ' ' '|')" "$deps" >&2
    exit 1
  fi
fi

python3 -I "$here/manifest.py" --platform "$platform" --name "$name" --stage "$stage" \
  --work "$WORK" --sources "$SRC" --sources-txt "$here/sources.txt" --deps "$deps" \
  >"$stage/manifest.json"

mkdir -p "$OUT"
cp "$stage/manifest.json" "$OUT/$name.manifest.json"
if [[ $platform == linux ]]; then
  det_tar -C "$WORK/stage" -cf - "$name" | xz -T0 -9 >"$OUT/$name.tar.xz"
else
  (cd "$WORK/stage" && find "$name" -exec touch -h -d "@$epoch" {} + && rm -f "$OUT/$name.zip" \
    && find "$name" -type f | LC_ALL=C sort | zip -q -X -9 "$OUT/$name.zip" -@)
fi

# The source offer: every source tarball this platform's build used (not the tools), plus scripts.
offer=$WORK/offer/$name-sources
rm -rf "$offer" && mkdir -p "$offer"
while read -r sname _ kind platforms _ _; do
  [[ -z $sname || $sname == \#* || $kind == tool ]] && continue
  [[ ,$platforms, == *",$platform,"* ]] || continue
  cp "$(src_tarball "$sname")" "$offer/"
done <"$here/sources.txt"
cp "$stage/build/build-scripts.tar.gz" "$here/SOURCE-OFFER.md" "$offer/"
det_tar -C "$WORK/offer" -cf "$OUT/$name-sources.tar" "$name-sources"

(cd "$OUT" && sha256sum "$name".* "$name-sources.tar" >SHA256SUMS && cat SHA256SUMS && ls -l)
