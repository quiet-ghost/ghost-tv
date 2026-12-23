#!/usr/bin/env bash
# Builds the LGPL libmpv + FFmpeg runtime for Linux x64 (docs/runtime-builds.md).
#
#   scripts/runtime/build-linux.sh <sources-dir> <out-dir>
#
# Runs as root inside quay.io/pypa/manylinux_2_28_x86_64 (AlmaLinux 8, glibc 2.28), so the
# libraries load on any distribution from 2018 on. <sources-dir> comes from
# `fetch-sources.sh linux`; <out-dir> gets the package (see package.sh). Set CCACHE_DIR to reuse
# compiles between runs.
set -euo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
SRC=$(cd "${1:?usage: build-linux.sh <sources-dir> <out-dir>}" && pwd)
OUT=${2:?usage: build-linux.sh <sources-dir> <out-dir>}
mkdir -p "$OUT" && OUT=$(cd "$OUT" && pwd)
WORK=${WORK:-/tmp/runtime-work}
DEPS=/opt/runtime-deps
PREFIX=/opt/ghost-tv-runtime
JOBS=$(nproc)
MESON_CROSS=()
# The system libstdc++.so.6 (GCC 8); gcc-toolset links what newer code needs from it statically.
CXX_RUNTIME=-lstdc++
# shellcheck source=scripts/runtime/lib.sh
. "$here/lib.sh"

group "Build tools and system headers"
# Headers and link stubs of what the host provides at run time (EGL, GBM, DRM, VA-API, PulseAudio,
# ALSA, fontconfig, GnuTLS, zlib); none of these libraries is shipped.
dnf -y -q install nasm ccache patch hwdata libdrm-devel libva-devel mesa-libEGL-devel mesa-libgbm-devel \
  libglvnd-devel libxkbcommon-devel fontconfig-devel pulseaudio-libs-devel alsa-lib-devel \
  gnutls-devel zlib-devel libffi-devel expat-devel
/opt/python/cp312-cp312/bin/python -m venv /opt/venv
/opt/venv/bin/pip install -q --disable-pip-version-check --require-hashes --only-binary :all: -r "$here/build-tools.txt"
# $DEPS/bin first: our wayland-scanner, not AlmaLinux's older one.
export PATH=$DEPS/bin:/opt/venv/bin:$PATH
export PKG_CONFIG_PATH=$DEPS/lib/pkgconfig:$DEPS/share/pkgconfig:$PREFIX/lib/pkgconfig
export CC="ccache gcc" CXX="ccache g++"
export CFLAGS="-O2 -pipe" CXXFLAGS="-O2 -pipe"
ccache -z >/dev/null || true
endgroup

# Linked against, never shipped: the host's libwayland-client.so.0 and libpipewire-0.3.so.0 are
# used at run time. AlmaLinux 8's are older than mpv 0.42 requires.
meson_build wayland "$DEPS" -Ddocumentation=false -Dtests=false -Ddtd_validation=false
meson_build wayland-protocols "$DEPS" -Dtests=false
# PipeWire's modules need its audioconvert and support plugins even to configure.
meson_build pipewire "$DEPS" -Dauto_features=disabled -Dexamples=disabled -Dtests=disabled \
  -Dsession-managers=[] -Dspa-plugins=enabled -Daudioconvert=enabled -Dsupport=enabled \
  -Dpipewire-jack=disabled -Dpipewire-v4l2=disabled -Dsystemd-user-service=disabled -Ddbus=disabled \
  -Dflatpak=disabled -Daudiomixer=disabled -Dcontrol=disabled -Daudiotestsrc=disabled \
  -Dvideoconvert=disabled -Dvideotestsrc=disabled -Dbluez5-backend-hsp-native=disabled \
  -Dbluez5-backend-hfp-native=disabled -Dbluez5-backend-ofono=disabled \
  -Dbluez5-backend-hsphfpd=disabled -Dlegacy-rtkit=false -Drlimits-install=false

nv_codec_headers
dav1d
font_stack
static_dep libass -Dfontconfig=enabled -Dasm=enabled -Dtest=disabled -Dcompare=disabled \
  -Dprofile=disabled -Dfuzz=disabled -Dcheckasm=disabled -Dlibunibreak=disabled
static_dep libdisplay-info
libplacebo

# VA-API (Intel/AMD) and DRM frames for mpv's zero-copy EGL interop; TLS for https streams through
# the host's GnuTLS (LGPL; libgnutls.so.30 is everywhere).
ffmpeg --enable-pthreads --enable-vaapi --enable-libdrm --enable-gnutls --enable-iconv \
  --extra-ldflags="-Wl,--exclude-libs,ALL"

# EGL (surfaceless, for libmpv's OpenGL render API in mpv-surface), Wayland and DRM, VA-API (DRM
# and Wayland displays) and NVDEC through CUDA/GL interop; PipeWire, PulseAudio and ALSA output.
# No X11 (GPL-only parts), no vo_vaapi or vdpau. Link flags: keep the static libraries' symbols
# out of libmpv's exports (they'd shadow the host's FreeType for fontconfig), and fail on any
# symbol left undefined instead of at run time.
mpv "-Dc_link_args=['-Wl,--exclude-libs,ALL','-Wl,-z,defs']" \
  -Degl=enabled -Dwayland=enabled -Degl-wayland=enabled -Ddrm=enabled -Dgbm=enabled -Degl-drm=enabled \
  -Dvaapi=enabled -Dvaapi-drm=enabled -Dvaapi-wayland=enabled -Dx11=disabled \
  -Dpipewire=enabled -Dpulse=enabled -Dalsa=enabled -Diconv=enabled

group "Package"
# Everything ships beside libmpv: point each library (and the programs) at its own directory.
for f in "$PREFIX"/lib/lib*.so.*; do
  [[ -L $f ]] || patchelf --set-rpath '$ORIGIN' "$f"
done
for f in "$PREFIX"/bin/*; do patchelf --set-rpath '$ORIGIN/../lib' "$f"; done
ccache -s || true
"$here/package.sh" linux "$PREFIX" "$WORK" "$SRC" "$OUT"
endgroup
