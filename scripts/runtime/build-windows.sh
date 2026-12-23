#!/usr/bin/env bash
# Builds the LGPL libmpv + FFmpeg runtime for Windows x64 (docs/runtime-builds.md).
#
#   scripts/runtime/build-windows.sh <sources-dir> <out-dir>
#
# Cross-compiles on Linux (CI: ubuntu-24.04) with llvm-mingw, a MinGW-w64 toolchain on Clang that
# targets the Universal C Runtime, the same C runtime MSVC-built ghost-tv.exe uses. The C++ runtime
# is linked statically, so the package needs no DLL beyond its own and Windows' (`manifest.json`,
# needs_from_system). <sources-dir> comes from `fetch-sources.sh windows` (which also verifies the
# toolchain); <out-dir> gets the package (see package.sh). Needs nasm, pkg-config, python3 (with
# venv), a native C compiler (FriBidi generates tables), make, patch, zip and, optionally, ccache (CCACHE_DIR reuses compiles between runs).
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SRC=$(cd "${1:?usage: build-windows.sh <sources-dir> <out-dir>}" && pwd)
OUT=${2:?usage: build-windows.sh <sources-dir> <out-dir>}
mkdir -p "$OUT" && OUT=$(cd "$OUT" && pwd)
WORK=${WORK:-$PWD/.runtime-work/windows}
DEPS=$WORK/deps
PREFIX=$WORK/prefix
JOBS=$(nproc)
TARGET=x86_64-w64-mingw32
# libc++ and libunwind linked in statically: no libc++.dll to ship.
CXX_RUNTIME="-l:libc++.a -l:libunwind.a"
# shellcheck source=scripts/runtime/lib.sh
. "$here/lib.sh"
mkdir -p "$WORK" "$DEPS/lib/pkgconfig" "$DEPS/include"

group "Toolchain"
toolchain=$WORK/toolchain
if [[ ! -x $toolchain/bin/$TARGET-clang ]]; then
  rm -rf "$toolchain" && mkdir -p "$toolchain"
  tar -xf "$(src_tarball llvm-mingw)" -C "$toolchain" --strip-components=1
fi
python3 -m venv "$WORK/venv"
"$WORK/venv/bin/pip" install -q --disable-pip-version-check --require-hashes --only-binary :all: -r "$here/build-tools.txt"
export PATH=$WORK/venv/bin:$toolchain/bin:$PATH
ccache=$(command -v ccache || true)
cc="${ccache:+$ccache }$TARGET-clang"
cxx="${ccache:+$ccache }$TARGET-clang++"
"$TARGET-clang" --version | head -1
# Only what this build installs: nothing from the build machine's own pkg-config files.
export PKG_CONFIG_LIBDIR=$DEPS/lib/pkgconfig:$PREFIX/lib/pkgconfig
export PKG_CONFIG_PATH=
export CC=$cc CXX=$cxx
quote() { printf "'%s'" "$1"; }
cat >"$WORK/cross.ini" <<EOF
[binaries]
c = [${ccache:+$(quote "$ccache"), }'$TARGET-clang']
cpp = [${ccache:+$(quote "$ccache"), }'$TARGET-clang++']
ar = '$TARGET-ar'
nm = '$TARGET-nm'
strip = '$TARGET-strip'
windres = '$TARGET-windres'
dlltool = '$TARGET-dlltool'
pkg-config = 'pkg-config'
nasm = 'nasm'

[host_machine]
system = 'windows'
cpu_family = 'x86_64'
cpu = 'x86_64'
endian = 'little'
EOF
MESON_CROSS=(--cross-file "$WORK/cross.ini")
endgroup

group "zlib $(src_field zlib 2)"
zsrc=$(unpack zlib)
record_flags zlib "-f win32/Makefile.gcc libz.a"
make -C "$zsrc" -f win32/Makefile.gcc PREFIX="$TARGET-" CC="$cc" libz.a >/dev/null
cp "$zsrc/zlib.h" "$zsrc/zconf.h" "$DEPS/include/" && cp "$zsrc/libz.a" "$DEPS/lib/"
cat >"$DEPS/lib/pkgconfig/zlib.pc" <<EOF
prefix=$DEPS
Name: zlib
Description: zlib compression library
Version: $(src_field zlib 2)
Libs: -L\${prefix}/lib -lz
Cflags: -I\${prefix}/include
EOF
endgroup

nv_codec_headers
dav1d
font_stack
static_dep libass -Ddirectwrite=enabled -Dfontconfig=disabled -Dasm=enabled -Dtest=disabled \
  -Dcompare=disabled -Dprofile=disabled -Dfuzz=disabled -Dcheckasm=disabled -Dlibunibreak=disabled
libplacebo

# D3D11VA, DXVA2 and D3D12VA decoding; Schannel (Windows' own TLS) for https streams. libavfilter
# has C++ in it: its runtime is linked statically, as libmpv's is.
ffmpeg --target-os=mingw32 --arch=x86_64 --enable-cross-compile --cross-prefix="$TARGET-" \
  --cc="$cc" --cxx="$cxx" --pkg-config=pkg-config --enable-w32threads --enable-d3d11va \
  --enable-dxva2 --enable-d3d12va --enable-schannel --extra-ldflags="-static-libstdc++ -static-libgcc"

# libmpv's OpenGL render API on WGL, with DXVA2 → GL zero-copy (WGL_NV_DX_interop,
# hwdec=dxva2) and D3D11VA/DXVA2/NVDEC copy-back (hwdec=*-copy). No D3D11 video output: it needs
# shaderc and SPIRV-Cross, and ghost-tv renders through GL (see patches/mpv). No ANGLE.
mpv -Dgl-win32=enabled -Dgl-dxinterop=enabled -Dd3d-hwaccel=enabled -Dd3d9-hwaccel=enabled \
  -Dgl-dxinterop-d3d9=enabled -Dwasapi=enabled -Dwin32-threads=enabled -Diconv=disabled \
  -Dd3d11=disabled -Degl-angle=disabled

group "Package"
# MSVC import libraries, from what each DLL actually exports: mpv.lib for ghost-tv's
# #[link(name = "mpv")] (Rust's MSVC target looks for mpv.lib), and avcodec.lib and the rest.
for dll in "$PREFIX"/bin/*.dll; do
  name=${dll##*/}; base=${name%.dll}; base=${base%-*}; base=${base#lib}
  {
    echo "LIBRARY $name"
    echo "EXPORTS"
    llvm-readobj --coff-exports "$dll" | sed -n 's/^ *Name: \(.*\)/    \1/p'
  } >"$PREFIX/lib/$base.def"
  "$TARGET-dlltool" -m i386:x86-64 -d "$PREFIX/lib/$base.def" -l "$PREFIX/lib/$base.lib" -D "$name"
done
rm -f "$PREFIX"/lib/*-[0-9]*.def  # FFmpeg's own, superseded by the ones above
[[ -n $ccache ]] && ccache -s || true
"$here/package.sh" windows "$PREFIX" "$WORK" "$SRC" "$OUT"
endgroup

group "Smoke test program (not part of the package)"
mkdir -p "$OUT/test"
# shellcheck disable=SC2046 # pkg-config's flags are meant to split
"$TARGET-clang" -std=c11 -Wall -Werror -O1 "$here/smoke/smoke.c" -o "$OUT/test/smoke.exe" \
  $(pkg-config --cflags --libs mpv libavcodec libavformat libavfilter libavutil libswscale libswresample)
endgroup
