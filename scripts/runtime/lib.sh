# shellcheck shell=bash
# Helpers shared by build-linux.sh and build-windows.sh (docs/runtime-builds.md). Sourced.
#
# The caller sets:
#   SRC     verified source tarballs (fetch-sources.sh)
#   WORK    scratch space: unpacked sources, build trees, recorded flags
#   DEPS    prefix for what is only linked against or linked in statically; never shipped
#   PREFIX  prefix for what ships: FFmpeg's and mpv's shared libraries, headers, ffmpeg/ffprobe
#   MESON_CROSS  extra `meson setup` arguments (the cross file on Windows), may be empty
#   CXX_RUNTIME  linker flags for the C++ runtime that the static C++ libraries need inside libmpv

runtime_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

# One field of <name>'s line in sources.txt: 2 version, 3 kind, 6 URL list.
src_field() { awk -v n="$1" -v f="$2" '$1 == n { print $f; exit }' "$runtime_dir/sources.txt"; }

# <name>'s tarball in $SRC, as fetch-sources.sh names it.
src_tarball() {
  local name=$1 version kind url
  version=$(src_field "$name" 2); kind=$(src_field "$name" 3); url=$(src_field "$name" 6)
  if [[ -z $version ]]; then echo "lib.sh: $name is not in sources.txt" >&2; return 1; fi
  if [[ $kind == git ]]; then echo "$SRC/$name-$version.tar.gz"; else url=${url%%|*}; echo "$SRC/${url##*/}"; fi
}

# Unpacks <name> into $WORK/src/<name> (fresh), applies patches/<name>/*.patch in order (each
# explains itself; they are part of the source offer) and prints the directory.
unpack() {
  local name=$1 dir=$WORK/src/$1 tarball patch
  tarball=$(src_tarball "$name")
  rm -rf "$dir" && mkdir -p "$dir"
  tar -xf "$tarball" -C "$dir" --strip-components=1
  for patch in "$runtime_dir/patches/$name"/*.patch; do
    [[ -f $patch ]] || continue
    patch -d "$dir" -p1 --forward --quiet <"$patch" >&2
  done
  echo "$dir"
}

group() { echo "::group::$*"; }
endgroup() { echo "::endgroup::"; }

# Keeps the flags <name> was configured with, one per line, for the manifest.
record_flags() {
  local name=$1; shift
  mkdir -p "$WORK/flags"
  printf '%s\n' "$@" >"$WORK/flags/$name.txt"
}

# meson_build <name> <prefix> [meson options...]: configure, build and install one meson project.
meson_build() {
  local name=$1 prefix=$2 src; shift 2
  group "$name $(src_field "$name" 2)"
  src=$(unpack "$name")
  record_flags "$name" "$@"
  rm -rf "$WORK/build/$name"
  meson setup "$WORK/build/$name" "$src" --prefix="$prefix" --libdir=lib --buildtype=release \
    --wrap-mode=nodownload "${MESON_CROSS[@]}" "$@"
  meson compile -C "$WORK/build/$name"
  meson install -C "$WORK/build/$name" --quiet
  endgroup
}

# A static library linked into libmpv or libavcodec (position-independent, so it can go into a
# shared library). Its pkg-config files are flattened, so a plain `pkg-config --libs` gives what a
# static link needs; `--static` can't be used instead, as it would also ask for the private
# dependencies of the system's shared libraries (GnuTLS's, for one), which aren't installed.
static_dep() {
  local name=$1; shift
  touch "$WORK/.before-$name"
  meson_build "$name" "$DEPS" -Ddefault_library=static -Db_staticpic=true "$@"
  local pc
  while IFS= read -r -d '' pc; do flatten_pc "$pc"; done \
    < <(find "$DEPS" -name '*.pc' -newer "$WORK/.before-$name" -print0)
}

# Folds a pkg-config file's Requires.private and Libs.private into Requires and Libs.
flatten_pc() {
  awk '
    /^Requires\.private:/ { rp = rp " " substr($0, index($0, ":") + 1); next }
    /^Libs\.private:/ { lp = lp " " substr($0, index($0, ":") + 1); next }
    { line[++n] = $0 }
    END {
      for (i = 1; i <= n; i++) {
        l = line[i]
        if (l ~ /^Requires:/) { l = l rp; rp = "" }
        if (l ~ /^Libs:/) { l = l lp; lp = "" }
        print l
      }
      if (rp != "") print "Requires:" rp
      if (lp != "") print "Libs:" lp
    }' "$1" >"$1.flat" && mv "$1.flat" "$1"
}

nv_codec_headers() {
  group "nv-codec-headers $(src_field nv-codec-headers 2)"
  local src; src=$(unpack nv-codec-headers)
  make -C "$src" PREFIX="$DEPS" install >/dev/null
  endgroup
}

dav1d() {
  static_dep dav1d -Denable_tools=false -Denable_tests=false -Denable_examples=false -Denable_docs=false
}

# libass's font stack. FreeType without its optional codecs (bitmap fonts in PNG, bzip2 or Brotli
# compressed fonts); HarfBuzz without GLib, ICU or Cairo; FriBidi without its tool.
font_stack() {
  static_dep freetype -Dbrotli=disabled -Dbzip2=disabled -Dharfbuzz=disabled -Dpng=disabled \
    -Dzlib=disabled -Dtests=disabled
  static_dep fribidi -Ddocs=false -Dbin=false -Dtests=false
  static_dep harfbuzz -Dfreetype=enabled -Dglib=disabled -Dgobject=disabled -Dcairo=disabled \
    -Dchafa=disabled -Dicu=disabled -Dpng=disabled -Dzlib=disabled -Dtests=disabled -Ddocs=disabled \
    -Dutilities=disabled -Dintrospection=disabled -Dsubset=disabled -Draster=disabled \
    -Dvector=disabled -Dgpu=disabled -Dgpu_demo=disabled
}

# libplacebo for OpenGL only: ghost-tv renders through libmpv's render API (OpenGL, and on Windows
# also mpv's own Direct3D 11 renderer), which needs none of libplacebo's other GPU backends.
# Its pkg-config file gets the C++ runtime, which a static link from C (libmpv) doesn't add itself.
libplacebo() {
  static_dep libplacebo -Dvulkan=disabled -Dopengl=enabled -Dd3d11=disabled -Dglslang=disabled \
    -Dshaderc=disabled -Dlcms=disabled -Dlibdovi=disabled -Dunwind=disabled -Dxxhash=disabled \
    -Ddemos=false -Dtests=false
  sed -i "s|^Libs:.*|& $CXX_RUNTIME|" "$DEPS/lib/pkgconfig/libplacebo.pc"
}

# ffmpeg <platform-specific configure flags...>: FFmpeg's shared libraries into $PREFIX. Never
# --enable-gpl, --enable-nonfree or --enable-version3, so the libraries stay LGPL-2.1-or-later;
# `check_lgpl_ffmpeg` fails the build if that ever changes. Autodetection is off, so only what is
# listed here gets in, whatever the build machine has installed.
ffmpeg() {
  group "ffmpeg $(src_field ffmpeg 2)"
  local src; src=$(unpack ffmpeg)
  local flags=(
    --prefix="$PREFIX" --enable-shared --disable-static
    --disable-autodetect --disable-doc --disable-debug --disable-avdevice
    # Decoders that need a library: dav1d (AV1). Everything else used is FFmpeg's own.
    --enable-libdav1d --enable-zlib
    # NVIDIA decoding through the MIT nv-codec-headers (loads the driver's libcuda/nvcuvid at run
    # time; nothing of CUDA is linked or shipped).
    --enable-ffnvcodec --enable-cuda --enable-cuvid --enable-nvdec
    "$@"
  )
  record_flags ffmpeg "${flags[@]}"
  rm -rf "$WORK/build/ffmpeg" && mkdir -p "$WORK/build/ffmpeg"
  (cd "$WORK/build/ffmpeg" && "$src/configure" "${flags[@]}" >"$WORK/ffmpeg-configure.log") || {
    tail -40 "$WORK/build/ffmpeg/ffbuild/config.log" >&2; return 1; }
  grep -E '^(License|External libraries|Enabled hwaccels)' -A3 "$WORK/ffmpeg-configure.log" || true
  check_lgpl_ffmpeg "$WORK/build/ffmpeg"
  # FFmpeg's compiler warnings would bury the rest of the log: keep them in a file, show the end
  # of it on failure.
  make -C "$WORK/build/ffmpeg" -j"$JOBS" >"$WORK/ffmpeg-make.log" 2>&1 || {
    grep -E 'error|Error' "$WORK/ffmpeg-make.log" | tail -30 >&2; return 1; }
  make -C "$WORK/build/ffmpeg" install >/dev/null
  endgroup
}

# Fails unless FFmpeg's configure settled on an LGPL licence with no GPL or non-free parts.
check_lgpl_ffmpeg() {
  local build=$1 licence
  licence=$(sed -n 's/^#define FFMPEG_LICENSE "\(.*\)"/\1/p' "$build/config.h")
  if [[ $licence != "LGPL version 2.1 or later" ]] || grep -Eq -- '--enable-(gpl|nonfree|version3)' "$build/config.h"; then
    echo "FFmpeg would be '${licence:-unknown}', not LGPL 2.1 or later: check its configure flags." >&2
    return 1
  fi
  echo "FFmpeg licence: $licence"
}

# mpv <platform-specific meson options...>: libmpv into $PREFIX, LGPL (-Dgpl=false), no player,
# Lua or JavaScript. Every feature not listed stays off (auto_features=disabled), so a missing
# dependency fails the build instead of silently dropping a feature.
mpv() {
  local common=(
    -Dlibmpv=true -Dcplayer=false -Dgpl=false -Dbuild-date=false -Dtests=false
    -Dauto_features=disabled -Dlua=disabled -Djavascript=disabled -Dmanpage-build=disabled
    -Dgl=enabled -Dplain-gl=enabled -Dcuda-hwaccel=enabled -Dcuda-interop=enabled
    -Dzlib=enabled -Dvector=enabled
  )
  meson_build mpv "$PREFIX" "${common[@]}" "$@"
  echo "mpv features: $(sed -n 's/^#define HAVE_\(.*\) 1$/\1/p' "$WORK/build/mpv/config.h" | tr 'A-Z_\n' 'a-z- ')"
  local options
  options=$(meson introspect --buildoptions "$WORK/build/mpv" | python3 -c \
    'import json,sys; print(next(o["value"] for o in json.load(sys.stdin) if o["name"]=="gpl"))')
  if [[ $options != False && $options != false ]]; then
    echo "mpv was configured with gpl=$options, expected false." >&2
    return 1
  fi
  echo "mpv gpl: false"
}

# Licence texts of everything in the shipped libraries, into <dir>.
copy_licences() {
  local dir=$1 name src file
  mkdir -p "$dir"
  for name in ffmpeg mpv libplacebo libass freetype harfbuzz fribidi dav1d nv-codec-headers \
              wayland-protocols libdisplay-info zlib shaderc glslang spirv-tools spirv-headers \
              spirv-cross; do
    src=$WORK/src/$name
    [[ -d $src ]] || continue
    mkdir -p "$dir/$name"
    for file in COPYING COPYING.LGPLv2.1 LICENSE LICENSE.LGPL Copyright LICENSE.md LICENSE.TXT LICENSE.txt \
                docs/FTL.TXT docs/LICENSE.TXT 3rdparty/fast_float/LICENSE-MIT; do
      if [[ -f $src/$file ]]; then cp "$src/$file" "$dir/$name/"; fi
    done
    if [[ $name == nv-codec-headers ]]; then
      sed -n '1,/\*\//p' "$src/include/ffnvcodec/dynlink_loader.h" >"$dir/$name/LICENSE"
    fi
    # Its MIT text names no holder; the sources do.
    if [[ $name == spirv-cross ]]; then
      cp -R "$src/LICENSES" "$dir/$name/"
      grep -h 'Copyright [0-9]' "$src"/spirv*.cpp "$src"/spirv*.hpp "$src"/spirv*.h "$src/GLSL.std.450.h" \
        | sed 's/^[ *]*//' | sort -u >"$dir/$name/COPYRIGHT"
    fi
    # With shaderc inside, libmpv is under LGPL 3, which is written as additions to GPL 3.
    if [[ $name == mpv && -d $WORK/src/shaderc ]]; then
      cp "$WORK/src/ffmpeg/COPYING.LGPLv3" "$WORK/src/ffmpeg/COPYING.GPLv3" "$dir/$name/"
    fi
  done
}
