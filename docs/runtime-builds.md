# Runtime builds: LGPL libmpv and FFmpeg

ghost-tv ships libmpv and FFmpeg next to the app (docs/research/bundled-runtime.md §1, the
"R1 runtime" row of docs/architecture-plan.md). Distribution builds can't be used: their FFmpeg is
GPL, and so are shinchiro's Windows `mpv-dev` builds. So CI builds both as **LGPL** for Linux x64
and Windows x64, which keeps the shipped app MIT with replaceable LGPL libraries beside it
(DEV-840).

- Workflow: `.github/workflows/runtime.yml` ("Runtime"), run by hand or when its files change.
- Scripts: `scripts/runtime/`. Pinned versions and SHA-256s: `scripts/runtime/sources.txt`.
- Consumers: the AppImage (DEV-714), the Windows installer (DEV-836), releases (DEV-821).

## What's built

| | Linux x64 | Windows x64 |
|---|---|---|
| Where | `manylinux_2_28` container (AlmaLinux 8, glibc 2.28, GCC 14) | Ubuntu 24.04, cross-compiled with llvm-mingw (Clang, UCRT) |
| libmpv | `libmpv.so.2` | `libmpv-2.dll`, `libmpv.dll.a` (MinGW) and `mpv.lib` (MSVC) import libraries |
| FFmpeg | `libavcodec`, `libavformat`, `libavfilter`, `libavutil`, `libswscale`, `libswresample` (`.so`) | the same as DLLs, with `.dll.a` and MSVC `.lib` import libraries |
| Linked into them | libplacebo, libass, FreeType, HarfBuzz, FriBidi, libdisplay-info (libmpv); dav1d (libavcodec) | libplacebo, libass, FreeType, HarfBuzz, FriBidi, shaderc (with glslang and SPIRV-Tools), SPIRV-Cross (libmpv); dav1d (libavcodec); zlib |
| Also | `ffmpeg`, `ffprobe` (for checks; not for shipping) | `ffmpeg.exe`, `ffprobe.exe` (the same) |

Versions (`sources.txt`): mpv 0.42.0, FFmpeg 9.0.3, libplacebo 7.387.0, libass 0.17.5,
FreeType 2.14.3, HarfBuzz 15.2.0, FriBidi 1.0.18, dav1d 1.5.5, nv-codec-headers 12.1.14.1.
Windows only: shaderc 2026.5 with the commits its `DEPS` names (glslang 16.7.0, SPIRV-Tools
`bae21b0`, SPIRV-Headers 1.4.370.0) and SPIRV-Cross 1.4.370.0.

Each run uploads, per platform:

| Artifact | Contents |
|---|---|
| `runtime-<platform>-x64` | `libmpv-<mpv>-ffmpeg-<ffmpeg>-lgpl-<platform>-x64.tar.xz` (Linux) or `.zip` (Windows), its `.manifest.json`, `SHA256SUMS` |
| `runtime-<platform>-x64-sources` | `…-sources.tar`: the exact source tarballs built from, plus `build-scripts.tar.gz` (the LGPL source offer) |

The package holds `lib/` (Linux: the `.so` files and their symlinks; Windows: import libraries),
`bin/` (Windows: the DLLs; both: `ffmpeg`/`ffprobe`), `include/` (`mpv/` and FFmpeg's headers),
`lib/pkgconfig/` (relocatable: `prefix=${pcfiledir}/../..`), `licenses/` (every licence text and
`SOURCE-OFFER.md`), `build/build-scripts.tar.gz` and `manifest.json`.

`manifest.json` records the versions, URLs and SHA-256 of every source, the configure flags of
every component, FFmpeg's licence and `configuration` string, mpv's build options and enabled
features, what each binary needs from the system, and the size and SHA-256 of every file.

## Flags

FFmpeg (`scripts/runtime/lib.sh`, `ffmpeg`), both platforms:

```
--enable-shared --disable-static --disable-autodetect --disable-doc --disable-debug --disable-avdevice
--enable-libdav1d --enable-zlib --enable-ffnvcodec --enable-cuda --enable-cuvid --enable-nvdec
```

- Linux adds `--enable-pthreads --enable-vaapi --enable-libdrm --enable-gnutls --enable-iconv`.
- Windows adds `--target-os=mingw32 --enable-w32threads --enable-d3d11va --enable-dxva2
  --enable-d3d12va --enable-schannel`.
- Never `--enable-gpl`, `--enable-nonfree` or `--enable-version3`. Autodetection is off, so the
  build machine's other libraries can't slip in.
- `https` streams use GnuTLS from the host on Linux (LGPL, `libgnutls.so.30`), and Windows'
  own Schannel.

mpv (`lib.sh`, `mpv`), both platforms:

```
-Dlibmpv=true -Dcplayer=false -Dgpl=false -Dbuild-date=false -Dauto_features=disabled
-Dlua=disabled -Djavascript=disabled -Dgl=enabled -Dplain-gl=enabled
-Dcuda-hwaccel=enabled -Dcuda-interop=enabled -Dzlib=enabled -Dvector=enabled
```

- `auto_features=disabled` with each wanted feature `enabled`: a missing dependency fails the
  build instead of quietly dropping a feature.
- Linux adds `-Degl -Dwayland -Degl-wayland -Ddrm -Dgbm -Degl-drm -Dvaapi -Dvaapi-drm
  -Dvaapi-wayland -Dpipewire -Dpulse -Dalsa -Diconv` (all `=enabled`) and `-Dx11=disabled`.
  It links with `-Wl,--exclude-libs,ALL` (libmpv exports only `mpv_*`) and `-Wl,-z,defs`.
  Native video uses the same render API and EGL, so `-Dx11=disabled` stays.
- Windows adds `-Dgl-win32 -Dgl-dxinterop -Dd3d-hwaccel -Dd3d9-hwaccel -Dgl-dxinterop-d3d9
  -Dwasapi -Dwin32-threads -Dd3d11 -Dshaderc -Dspirv-cross` (all `=enabled`) and
  `-Degl-angle=disabled -Diconv=disabled`.
- One patch (`scripts/runtime/patches/mpv/`, which explains itself):
  - `0002`: mpv's Wayland code drops the one libwayland 1.23 function it uses (it only names an
    event queue), so programs linking libmpv still link on Ubuntu 24.04 (wayland 1.22) and
    Debian 12.
- libplacebo is built for OpenGL only: mpv's own renderers draw, through libmpv's OpenGL render
  API (surfaceless EGL on Linux, `crates/mpv-surface`; WGL on Windows) and, on Windows, its
  Direct3D 11 one.

### Direct3D 11 on Windows

With its Direct3D 11 render API (`mpv/render_d3d11.h`), libmpv draws on a Direct3D device of
ghost-tv's into textures that can be presented straight to a DirectComposition layer, and D3D11VA
decodes into the same device without copies. OpenGL stays built in as it was: it's the default
and the fallback.

mpv writes its shaders in GLSL, so for Direct3D it needs shaderc (GLSL to SPIR-V) and SPIRV-Cross
(SPIR-V to HLSL). Windows' own `d3dcompiler_47.dll` compiles the HLSL and is loaded at run time.
Both libraries are built with CMake and linked statically into `libmpv-2.dll`, which therefore
needs no new DLL: shaderc without its HLSL front end, tests or programs, and SPIRV-Cross with
its C interface and its GLSL and HLSL writers. `mpv` asks pkg-config for `shaderc` and
`spirv-cross-c-shared`; `build-windows.sh` writes both files to name the static archives.

Size: `libmpv-2.dll` is 17.0 MB with them and was 6.7 MB without; the download grows by 3.5 MB.

**No Lua, so no OSC and no ytdl hook.** These are Lua scripts, and their options (`osc`,
`ytdl`) don't exist in this libmpv. Setting one of them to its off value (`osc=no`, `ytdl=no`;
`mpv_surface::LUA_OFF`) is skipped where mpv says it doesn't know the option; anything else that
fails, turning one on included, still stops the player. ghost-tv
doesn't need either: it draws its own controls and resolves streams itself
(`modules/youtube/src/resolve.rs`, Streamlink), loading direct or `edl://` URLs. A plain
YouTube watch URL passed to `Player::load` won't play with this build.

The exact flags of every component, including the static libraries, are in `manifest.json`
(`configure_flags`).

## Licences

| Component | Licence | In the package |
|---|---|---|
| mpv (`-Dgpl=false`) | LGPL-2.1-or-later (Windows' DLL as a whole: LGPL-3.0-or-later, below) | libmpv |
| FFmpeg | LGPL-2.1-or-later | libav*, libsw* |
| libplacebo, FriBidi | LGPL-2.1-or-later | inside libmpv |
| libass | ISC | inside libmpv |
| FreeType | FTL (chosen of FTL/GPL-2.0) | inside libmpv |
| HarfBuzz, libdisplay-info, wayland-protocols (generated code), nv-codec-headers | MIT | inside libmpv / libavcodec |
| dav1d | BSD-2-Clause | inside libavcodec |
| zlib (Windows) | Zlib | inside the FFmpeg DLLs and libmpv |
| shaderc, SPIRV-Tools (Windows) | Apache-2.0 | inside libmpv |
| glslang (Windows) | BSD-3-Clause, BSD-2-Clause, MIT (Khronos), Apache-2.0, NVIDIA's preprocessor licence; its generated parser GPL-3.0-or-later WITH Bison-exception-2.2 | inside libmpv |
| SPIRV-Headers (Windows) | MIT | headers, and tables generated from them inside libmpv |
| SPIRV-Cross (Windows) | MIT (chosen of Apache-2.0/MIT) | inside libmpv |

**The Windows `libmpv-2.dll` as a whole is offered under LGPL-3.0-or-later.** shaderc and
SPIRV-Tools are Apache-2.0, which combines with version 3 of the LGPL but not with 2.1; mpv,
libplacebo and FriBidi are "2.1 or any later version", so version 3 is allowed. The package
carries `licenses/mpv/COPYING.LGPLv3` and `COPYING.GPLv3` (LGPL 3 is written as additions to
GPL 3). FFmpeg's DLLs and the whole Linux package stay LGPL-2.1-or-later.

glslang's parser, `glslang_tab.cpp`, is generated by GNU Bison and is GPL-3.0-or-later WITH
Bison-exception-2.2. The exception allows a larger work that contains the Bison parser skeleton
to be distributed under terms of one's choice, as long as that work isn't itself a parser
generator using the skeleton. libmpv isn't one, so the GPL's terms don't apply to it; no GPL
part of mpv or FFmpeg is built. `licenses/glslang/LICENSE.txt` has the exact text.

mpv's LGPL mode leaves out its GPL-only parts: X11 output, `vo_vaapi`, VDPAU, DVD, CD and
others. None is used: ghost-tv renders through `vo=libmpv`.

**Checked in CI** (the build fails otherwise):

- FFmpeg's `configure` must report "LGPL version 2.1 or later", and `config.h` must have none
  of `--enable-gpl`, `--enable-nonfree`, `--enable-version3` (`check_lgpl_ffmpeg`).
- mpv's `gpl` build option must be `false`.
- The smoke test checks again at run time: each FFmpeg library's `*_license()` and
  `*_configuration()`, `ffmpeg -L` and `-buildconf`, and libmpv's `mpv-configuration`, which
  must contain `-Dgpl=false`.

**What LGPL asks of a release** (bundled-runtime.md, "What LGPL means in practice"):

- Link dynamically. ghost-tv does: `#[link(name = "mpv")]`.
- Ship the licence texts: the package's `licenses/`.
- Offer the source of these exact versions and the build scripts: `…-sources.tar`, attached to
  the release (DEV-821). The notice is in `licenses/notices.md` §3 and `SOURCE-OFFER.md`.
- Let users replace the libraries: the DLLs next to the exe, or `--appimage-extract` /
  `LD_LIBRARY_PATH` for the AppImage.

## Hardware decoding

| | Built in | Zero-copy into ghost-tv's GL render | Copy-back |
|---|---|---|---|
| Linux, Intel/AMD | VA-API (FFmpeg `vaapi`, `libdrm`; mpv `vaapi`, `vaapi-drm`, `vaapi-wayland`, `dmabuf-interop-gl`) | `hwdec=vaapi`: dmabuf into EGL; mpv opens the DRM render node itself, since mpv-surface gives it no display | `vaapi-copy` |
| Linux, NVIDIA | NVDEC (FFmpeg `nvdec`, `cuvid`, `cuda`; mpv `cuda-hwaccel`, `cuda-interop`) | `hwdec=nvdec`: CUDA–GL interop | `nvdec-copy` |
| Windows | D3D11VA, DXVA2, D3D12VA, NVDEC (FFmpeg); mpv `d3d-hwaccel`, `d3d9-hwaccel`, `gl-dxinterop-d3d9`, `cuda-interop` | OpenGL render: `hwdec=dxva2` (WGL_NV_DX_interop), `hwdec=nvdec`; Direct3D 11 render: `hwdec=d3d11va` | `d3d11va-copy`, `dxva2-copy`, `nvdec-copy` |

`hwdec=auto-safe` (mpv-surface's default) picks from these. D3D11VA zero-copy works only with
mpv's Direct3D 11 renderer; with OpenGL it's `d3d11va-copy` or `dxva2`. Nothing of CUDA,
the VA-API drivers or NVIDIA's driver is linked or shipped: FFmpeg loads `libcuda`/`nvcuvid`
at run time, and VA-API drivers come from the host.

## What the Linux libraries need from the system

Everything is linked against glibc 2.28 and loads on any distribution since 2018. The package's
own libraries find each other through `RUNPATH=$ORIGIN`. From the host, `manifest.json`
(`needs_from_system`) lists:

- On the AppImage excludelist, always from the host: `libEGL.so.1`, `libgbm.so.1`,
  `libdrm.so.2`, `libasound.so.2`, `libwayland-client.so.0`, `libwayland-cursor.so.0`,
  `libwayland-egl.so.1`, `libfontconfig.so.1`, `libz.so.1`, glibc and `libstdc++.so.6`.
- Not on the excludelist: `libva.so.2`, `libva-drm.so.2`, `libva-wayland.so.2`,
  `libxkbcommon.so.0`, `libpulse.so.0`, `libpipewire-0.3.so.0`, `libgnutls.so.30`. DEV-714
  decides which to bundle. libva can be bundled (it loads the host's drivers). Bundling
  libpipewire is risky (it loads the host's plugins and must match the daemon), so leave it to
  the host, which every PipeWire desktop has.
- Wayland and PipeWire are linked against wayland 1.23 and PipeWire 1.0 headers. libmpv only
  calls the newer functions on paths ghost-tv doesn't use (mpv's own Wayland window), and these
  libraries resolve functions lazily, so an older host still loads it.

## Smoke tests (in the workflow)

- **Linux**, on the bare runner rather than the build container:
  - `smoke/check-linux.sh`: every `NEEDED` library resolves; the package's own resolve
    inside it (`RUNPATH`); prints what comes from the system.
  - `ffmpeg -L`, `-buildconf`, `-hwaccels`.
  - `smoke/smoke.c`, built against the package: client API version, the versions and
    configuration of libmpv and FFmpeg (LGPL checks), the hardware device types (`vaapi`,
    `cuda`, `drm` required), the hwaccels per decoder, then it decodes a generated
    MPEG-4/AAC clip with `vo=null` (in software, and with `hwdec=auto-safe`).
  - **ghost-tv's own player:** `cargo run -p mpv-surface --example headless`, linked against
    the package, plays the clip through mpv-surface's real path (surfaceless EGL, libmpv's OpenGL
    render API, CPU readback) on Mesa's llvmpipe, and fails unless 30 frames reach the
    `NativeSurface`.
  - **The player as the app starts it:** `cargo run -p ghost-player --example headless_player`,
    the same clip with ghost-player's own mpv options (`ghost_player::mpv_options`), which the
    example above doesn't use: an option this libmpv lacks stops the player before its first
    frame. The release workflow runs it against the AppImage's own `usr/lib` too.
- **Windows**, on `windows-latest`: the same `smoke.c` (built with llvm-mingw; `d3d11va`,
  `dxva2`, `cuda` required), which there also plays the clip through libmpv's Direct3D 11 render
  API (on WARP, as the runner has no GPU), reads at least 10 pictures back and fails if they're
  black or never change; and `smoke/link_check.c` built with MSVC against `mpv.lib`, as Rust's
  `#[link(name = "mpv")]` links on the MSVC target.

The runners have no GPU, so CI proves the decoders are built in, not that hardware decoding runs.
Check that on a real machine with the headless example (or the spike, which opens a window):

```sh
RUSTFLAGS="-L native=$RUNTIME/lib -C link-arg=-Wl,-rpath,$RUNTIME/lib" \
  cargo run -p mpv-surface --example headless -- <file> --frames 60 --hwdec nvdec   # or vaapi
```

Checked on 2026-12-01 against the Linux package with an NVIDIA desktop GPU: H.264, HEVC and
AV1 at `hwdec=nvdec` (CUDA–GL interop) and `nvdec-copy`, `auto-safe` picking `nvdec`, and
AV1 in software (dav1d). VA-API (no Intel or AMD GPU at hand) and Windows hardware decoding are
still to check on real hardware (DEV-829 for Windows).

## Using the artifacts

Download a run's packages with `gh run download <run-id> -n runtime-linux-x64` (or
`-n runtime-windows-x64`), and check them with `sha256sum -c SHA256SUMS`.

**Building ghost-tv against the package** (Linux):

```sh
tar -xJf libmpv-*-linux-x64.tar.xz && RUNTIME=$PWD/libmpv-…-linux-x64
RUSTFLAGS="-L native=$RUNTIME/lib -C link-arg=-Wl,-rpath,\$ORIGIN/../lib" cargo build --release -p ghost-tv
```

A release build needs the update keys (`GHOST_TV_UPDATE_PUBKEY`, `GHOST_TV_UPDATE_PUBKEY_SPARE`;
docs/releasing.md) or, for a local build that never updates, `GHOST_TV_CHANNEL=dev`.

**DEV-714 (AppImage):**

- Copy `lib/*.so*` (with symlinks) into `AppDir/usr/lib/` and build `ghost-tv` with the
  `RUSTFLAGS` above, so it finds them through `$ORIGIN/../lib`.
- Leave out `bin/`, `include/` and `lib/pkgconfig/`. Run linuxdeploy with the excludelist,
  and bundle the non-excludelist libraries from the list above as decided.
- Ship `licenses/` under `usr/share/licenses/ghost-tv/runtime/`, and attach the
  `-sources.tar` to the release.

**DEV-836 (Windows installer):**

- Link with `-L native=<package>/lib` (Rust's MSVC target finds `mpv.lib` there).
- Install `bin/libmpv-2.dll`, `bin/av*.dll` and `bin/sw*.dll` next to `ghost-tv.exe`. No
  other DLL is needed: the C++ runtime is static and the C runtime is Windows' UCRT.
- Leave out `ffmpeg.exe`/`ffprobe.exe`, `include/` and `lib/`. Ship `licenses/`.

## Reproducing a build locally

Needs Docker. From the repository root:

```sh
scripts/runtime/fetch-sources.sh linux .runtime/sources
docker run --rm -v "$PWD:/w" -w /w quay.io/pypa/manylinux_2_28_x86_64:2026.11.27-1 \
  bash -c 'git config --global --add safe.directory /w && scripts/runtime/build-linux.sh .runtime/sources .runtime/out'

scripts/runtime/fetch-sources.sh windows .runtime/sources
docker run --rm -v "$PWD:/w" -w /w ubuntu:24.04 bash -c '
  apt-get update -q && apt-get install -y -q nasm pkg-config ccache python3-venv make gcc patch zip git &&
  git config --global --add safe.directory /w && scripts/runtime/build-windows.sh .runtime/sources .runtime/out'
```

Use the image digest from `runtime.yml` (`MANYLINUX_IMAGE`) for the same compilers CI used. Set
`CCACHE_DIR` (mounted) to keep compiles between runs. A build takes roughly 10 minutes on 16
cores. `.runtime/` is ignored by git.

## Updating a version

1. Change the version and URL in `sources.txt` and set its sha256 to `-`.
2. Run `scripts/runtime/fetch-sources.sh --print-sha <platform> <dir>` and paste the printed
   digest (for `git` entries, the commit). Check upstream's signature where there is one (mpv,
   FFmpeg, libass and zlib sign their releases).
3. meson, ninja and CMake are pinned by wheel SHA-256 in `build-tools.txt`
   (`pip --require-hashes`); bump them as its header says. Only the Linux x86_64 ninja and CMake
   wheels are pinned, so the builds run on Linux x86_64 hosts only.
4. shaderc, glslang, SPIRV-Tools and SPIRV-Headers move together: take the commits from the new
   shaderc's `DEPS`.
5. Run the workflow on the branch (`gh workflow run runtime.yml --ref <branch>`). A patch in
   `patches/<name>/` that no longer applies fails the build: drop it if upstream fixed the bug.

## CI cost and caching

- Both builds run on Linux runners (1×). Only the Windows smoke test uses a Windows runner (2×)
  for a few minutes.
- Cached, from cheapest: the verified sources (keyed on `sources.txt`), ccache, and the finished
  package (keyed on `scripts/runtime/**`, this file and the workflow). A run with no build change
  restores the package and only runs the smoke tests.
- A restored package is checked only against the `SHA256SUMS` stored beside it in the same cache
  entry, so it's only as trustworthy as whatever can write the repository's Actions cache. Test
  tags and dry runs of the release workflow use it; a release (a `vX.Y.Z` tag) never does: it
  builds both packages from the pinned sources, downloaded afresh (docs/releasing.md, "What a
  release trusts").
- Dev builds don't use the cache either. They reuse a package an earlier `master` build made, once its
  provenance attestation checks out, and otherwise build it from source
  ([dev-channel.md](dev-channel.md#the-reused-runtime)). This file is one of the runtime's inputs
  (it's packed into the source offer), so any change to it rebuilds the runtime.
- Every file `fetch-sources.sh` keeps from the source cache is checked against its pin again; a
  `git` entry is cloned again each time (about 10 seconds), since only its commit is pinned.
- The package isn't bit-for-bit reproducible: `manifest.json` records the build's date, commit and
  run, and the archives' timestamps come from the commit being built. A digest committed to git
  couldn't vouch for a cached package, so a release rebuilds instead.
