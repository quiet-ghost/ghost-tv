# Bundled runtime: libmpv, yt-dlp, Streamlink

Research for R1 (DEV-823). The owner's requirement: ghost-tv ships or manages libmpv (+FFmpeg),
yt-dlp and Streamlink, and their runtimes, on Linux (AppImage) and Windows (installer). Users
should not have to install them. Researched 2026-11-30.

## Recommendation

**Hybrid (option c).** Each package contains a known-good set of tools. The app keeps yt-dlp and
Streamlink up to date in a writable tools folder, using a **tools manifest that ghost-tv's CI
signs**. libmpv is only ever bundled and is updated only by app releases.

| Component | Ships in package | Updated by | Source |
|---|---|---|---|
| libmpv + FFmpeg | yes, **LGPL builds** made in our CI | app releases only | mpv `-Dgpl=false -Dlibmpv=true`, FFmpeg LGPL (BtbN `lgpl-shared` or our own minimal build) |
| yt-dlp | yes (upstream PyInstaller build) | tools manager, **nightly** channel through our manifest | `yt-dlp_linux.zip` / `yt-dlp_win.zip` (onedir) |
| JS runtime for yt-dlp | QuickJS-NG (2.5 MB) | tools manager can add Deno later | quickjs-ng releases; a system `deno` still wins |
| Streamlink | yes (upstream builds) | tools manager | Linux: Streamlink AppImage, **extracted**; Windows: the portable zip **without `ffmpeg/`** |
| Chromium for Twitch integrity | no | none | Windows: Streamlink finds Edge; Linux: the sign-in browser we already find |

Why the hybrid:

- **YouTube breaks often.** yt-dlp shipped 13 stable releases in 2026 and nightlies almost every
  day. Its README says stable "is often stale and prone to external breakage" and recommends
  nightly for regular users. An app that can only update tools through its own releases would
  stay broken until we cut a release.
- **Offline first run and no wait before the first play**, which a download-on-first-use
  approach can't give.
- **One trust root.** The app trusts only our signing key, the same one as the app updater
  (DEV-824). CI checks upstream's own signals before promoting a version: yt-dlp's GPG-signed
  `SHA2-256SUMS`, and the immutable releases, asset digests and attestations on Streamlink's
  build repos. CI also runs a smoke test, so a bad upstream nightly never reaches users, and
  the bundled version is always there as a fallback.
- **AppImage is read-only**, so updated tools have to live in
  `$XDG_DATA_HOME/ghost-tv/tools/` (Windows: `%LOCALAPPDATA%\ghost-tv\tools\`). The app then
  uses the newest verified tool, and falls back to the bundled one if it's missing.

## Current state in the repo

- libmpv is **linked at build time**, not loaded at runtime: `#[link(name = "mpv")]` in
  `crates/mpv-surface/src/ffi.rs:103`. `ldd target/debug/ghost-tv` shows
  `libmpv.so.2 => /usr/lib/libmpv.so.2`. So without libmpv the app doesn't start at all.
  Arch's libmpv pulls in 203 shared libraries and is GPL: mpv is `GPL-2.0-or-later AND
  LGPL-2.1-or-later`, ffmpeg 9.0.2 is `GPL-3.0-only`. It can't be copied into an AppImage as it
  is.
- Players use `hwdec=auto-safe` (`crates/mpv-surface/src/lib.rs:150`).
- yt-dlp: `GHOST_TV_YTDLP`, then `PATH` (`modules/youtube/src/resolve.rs:245`). It passes
  `--js-runtimes deno:<path>` when `deno` is on `PATH` (`resolve.rs:236`).
  - **Finding:** the README and `resolve.rs:234` say "otherwise yt-dlp uses Node". That's wrong.
    yt-dlp enables **only deno by default**; Node has to be enabled with `--js-runtimes node`
    ([README `--js-runtimes`][ytdlp-readme]). ghost-tv also passes `--ignore-config`, so a user's
    yt-dlp config can't enable Node either. Without deno, the default-clients fallback has no
    JS runtime. *Fixed in DEV-844: `modules/youtube/src/js_runtime.rs` passes deno, else
    QuickJS-NG (`GHOST_TV_QJS`, bundled `tools/qjs`, `PATH`), and reports which.*
- Streamlink: `GHOST_TV_STREAMLINK`, then `PATH` (`modules/twitch/src/relay.rs:47`). It's run
  with `--webbrowser true --webbrowser-headless true`, plus `--webbrowser-executable` when the
  sign-in browser is known (`relay.rs:61`).

## 1. libmpv + FFmpeg

### Licence

- mpv is GPLv2+ by default, and becomes LGPLv2.1+ when built with `-Dgpl=false`. LGPL mode
  drops X11 output, vdpau, vo_vaapi, OSS, jack, DVD, CDDA, DVB and caca. mpv says "the intended
  use for LGPL mode is with libmpv" ([Copyright][mpv-copyright]). ghost-tv renders through
  `vo=libmpv` into surfaceless EGL, so it needs **none** of those parts. VAAPI decoding through
  the render API's EGL interop is unaffected (only `vo_vaapi.c` is GPL). NVDEC "usually works".
- FFmpeg has to be built without `--enable-gpl` and `--enable-nonfree`. NVDEC (through the MIT
  `nv-codec-headers`), VAAPI, D3D11VA and DXVA2 need neither flag. The GPL-only and nonfree parts
  are mostly encoders (x264/x265, fdk-aac) and CUDA filters, which a player doesn't need.
- **shinchiro's `mpv-dev` builds are GPLv3.** Their `packages/ffmpeg.cmake` sets `--enable-gpl
  --enable-version3 --enable-libx264 --enable-libx265`
  ([ffmpeg.cmake][swb-ffmpeg]). They're fine for GPL apps such as mpv.net, but not for an LGPL
  bundle without patching the recipe.
- **BtbN/FFmpeg-Builds** publishes `linux64-lgpl-shared` (48 MB `.tar.xz`, glibc ≥ 2.28) and
  `win64-lgpl-shared` (79 MB zip), for master and the n8.1 and n9.1 branches
  ([BtbN README][btbn]). "Latest" assets roll over, so CI should mirror the exact archive it
  used.
- **Fallback to know about:** Rune and ghost-tv are MIT, which is GPL-compatible, and the repo
  goes public. Shipping a **GPL** libmpv (for example shinchiro's prebuilt `libmpv-2.dll`,
  30 MB `.7z`) is legally possible. The distributed binary would then be governed by GPLv3, and
  each release would have to offer the complete corresponding source. It's the least work on
  Windows, but it gives up the clean "MIT app + LGPL libs" story the owner wants.

### What LGPL means in practice (LGPL-2.1 §6 / LGPL-3 §4)

1. Link dynamically. libmpv and libav* stay separate `.so`/`.dll` files that a user can
   replace. The current `#[link(name = "mpv")]` already does this.
2. Ship the licence texts and a notice saying which libraries are LGPL.
3. Provide the corresponding source of the exact libmpv and FFmpeg versions plus our build
   scripts. Simplest: attach the source tarballs to each GitHub Release, next to the binaries.
4. Let users swap the libraries:
   - Windows: the DLLs sit next to the `.exe`.
   - AppImage: `--appimage-extract`, or a `GHOST_TV_LIBMPV_DIR`/`LD_LIBRARY_PATH` override.
   - Our terms must not forbid modifying or reverse-engineering the app for that. MIT doesn't.
5. If FFmpeg is configured with `--enable-version3` (for example to use Apache-2.0 OpenSSL 3),
   it becomes LGPLv3. That adds "installation information" rules, which only bind locked-down
   consumer devices. They don't matter for a desktop app.

### Building

- **Linux:** build in a `manylinux_2_28`/AlmaLinux 8 container, the same base Streamlink's
  AppImage and BtbN use (glibc 2.28):
  1. FFmpeg LGPL shared libraries.
  2. libplacebo (LGPL-2.1+), libass (ISC), with freetype, harfbuzz and fribidi.
  3. mpv with `-Dlibmpv=true -Dcplayer=false -Dgpl=false -Dlua=disabled -Dx11=disabled`, keeping
     `egl`, `wayland`/`drm`, `vaapi`, `pipewire`/`pulse`/`alsa`.

  Then bundle with `linuxdeploy`. It sets rpath `$ORIGIN/../lib` and follows the AppImage
  [excludelist][excludelist], so `libEGL`, `libGL`, `libdrm`, `libgbm`, `libasound`,
  `libX11` and `libwayland-client` come from the host. The VAAPI drivers and `libcuda` must
  also come from the host.
- **Windows:** two options.
  - mpv-winbuild-cmake with `ffmpeg.cmake` patched to drop `--enable-gpl` and the GPL libraries,
    and mpv with `-Dgpl=false`.
  - MSYS2 clang64 building mpv against BtbN's `win64-lgpl-shared`.

  The Rust `#[link(name = "mpv")]` needs an import library (`mpv.lib` made from `mpv.def`, or
  `libmpv.dll.a`). Ship `libmpv-2.dll`, `av*.dll` and `sw*.dll` next to `ghost-tv.exe`.
- **Hardware decoding on Windows** depends on DEV-829's WGL path. Through the OpenGL render API,
  mpv can do DXVA2 to GL with `WGL_NV_DX_interop` (`hwdec=dxva2`), or the `*-copy` modes.
  D3D11VA zero-copy needs ANGLE or D3D11 rendering. The decoders are in the LGPL build either
  way.
- **Size (estimate):** a general-purpose LGPL FFmpeg plus libmpv, libplacebo, libass and fonts
  is about 60–80 MB unpacked and 25–35 MB compressed. An FFmpeg configured with only the
  decoders, demuxers and protocols we use (`--disable-everything` + an allowlist) is roughly a
  third of that. That's optional and can come later.

## 2. yt-dlp

- **Artifacts** ([README][ytdlp-readme], release 2026.11.23):

  | Build | Size | Notes |
  |---|---|---|
  | `yt-dlp_linux` | 39 MB | onefile PyInstaller |
  | `yt-dlp_linux.zip` | 39 MB zip, 95 MB unpacked | onedir, "no auto-update" |
  | `yt-dlp.exe` | 22 MB | onefile |
  | `yt-dlp_win.zip` | 22 MB | onedir |
  | `yt-dlp` | 2 MB | zipapp; needs a Python |

  The PyInstaller builds bundle `yt-dlp-ejs`, so nothing else is needed for the challenge
  scripts ([EJS wiki][ejs]).
- **Startup (measured locally):** `--version` takes 0.72–0.94 s with the onefile build and
  0.31–0.49 s with onedir. Onefile unpacks itself into a temp folder on every run. That costs
  about 0.4 s per resolve on Linux, and on Windows it also triggers an antivirus scan of the
  unpacked files each time. **Use the onedir zips.** ghost-tv manages updates itself, so losing
  `-U` doesn't matter.
- **Verification:** each release has `SHA2-256SUMS` and `SHA2-512SUMS`, GPG-signed
  (`*.sig`), with the [public key][ytdlp-key] in the repo. I checked that the downloaded
  `yt-dlp_linux` and `yt-dlp_linux.zip` match `SHA2-256SUMS`. The releases are also marked
  immutable on GitHub. Nightlies come from `yt-dlp/yt-dlp-nightly-builds`.
- **Updates:** don't use yt-dlp's own `-U`. It replaces files in place, it isn't available for
  onedir builds, and the AppImage is read-only. Apps that ship yt-dlp do keep it updated
  automatically. Open Video Downloader updates yt-dlp itself, and its Microsoft Store edition
  can't, which is why it recommends the GitHub download ([OVD README][ovd]).
- **Licence:** yt-dlp is Unlicense, but "the PyInstaller-bundled executables include GPLv3+
  licensed code, and as such the combined work is licensed under GPLv3+". The zipapp is
  Unlicense + MIT + ISC. ghost-tv runs yt-dlp as a separate program, which is aggregation and
  doesn't affect ghost-tv's MIT licence. If our package **contains** the PyInstaller build, our
  release must also offer its source: attach upstream's `yt-dlp.tar.gz` plus a link to the tag.
- **JS runtime (2026):** yt-dlp needs an external runtime for YouTube's challenges. It supports
  deno (recommended, the only one on by default, ≥ 2.3), node (≥ 22), quickjs, and bun.
  - **Bun is deprecated: "Versions after 1.3.14 are not supported."** The project's Bun is
    1.4.5, so our host-service Bun can't serve as the runtime ([EJS wiki][ejs]).
  - Measured locally (yt-dlp 2026.11.23):

    | Path | No runtime | Deno 2.9.8 | QuickJS-NG 0.18.0 |
    |---|---|---|---|
    | Fast path (`player_client=visionos`, `resolve.rs:252`) | works: 19 formats, about 1–2.6 s | about 1.7–2.3 s | about 1.7–2.3 s |
    | Fallback (default clients, challenges solved) | not tested | 1.9–3.5 s | 5.5–6.7 s |

    On the fast path the runtime isn't used at all. On the fallback, QuickJS-NG costs about
    3.5 s more than Deno, and yt-dlp's cache doesn't help because each video gets new
    challenges.
  - Sizes: Deno is 40 MB zipped and 96 MB unpacked (it must be `deno`, not `denort`). QuickJS-NG
    `qjs` is 2.5 MB on Linux and 1.8 MB on Windows. Both are MIT.
  - **Recommendation:** bundle `qjs` and pass `--js-runtimes quickjs:<path>`. Keep preferring a
    system `deno`, as now. The tools manager can fetch Deno in the background later if the
    fallback path turns out to be common (see Open questions).

## 3. Streamlink

- **Artifacts** ([windows-builds][sl-win], [streamlink-appimage][sl-ai], 8.6.3-1):
  - **Linux:** `streamlink-…-manylinux_2_28_x86_64.AppImage` is 37 MB, and a `streamlink+ffmpeg`
    variant is 88 MB. It's built on manylinux_2_28 with an embedded Python 3.15.
  - **Windows:** an installer (61 MB) and a portable zip (80 MB zip, 213 MB unpacked). Both
    include an embedded Python and FFmpeg. In the zip, `ffmpeg/ffmpeg.exe` alone is 138 MB
    unpacked; everything else is 65 MB.
  - We don't need FFmpeg. Twitch HLS is already muxed, and Streamlink pipes into libmpv.
    Streamlink only uses FFmpeg to mux separate audio and video streams.
- **Running it from our package:**
  - Extract the AppImage once (`--appimage-extract`) and run `squashfs-root/AppRun`. That avoids
    nesting a FUSE mount inside our AppImage and needs no FUSE. Measured: `--version` takes
    0.20 s extracted and 0.31 s as an AppImage. Extracted size: 122 MB.
  - On Windows, drop `ffmpeg/` from the portable zip and run `bin\streamlink.exe`. The portable
    build writes no config and byte-compiles its files on first run.
- **Verification:** the Streamlink build repos publish no checksum files. Their GitHub releases
  are **immutable**, each asset has an API `digest` (sha256), and windows-builds assets have
  GitHub **artifact attestations** (verifiable with `gh attestation verify`). The sdist is
  signed (`.tar.gz.asc`). CI checks these and copies the digests into our signed manifest.
- **Licence:** Streamlink is BSD-2-Clause. The builds add Python (PSF) and permissive or LGPL
  wheels. The FFmpeg we leave out would be the GPL part. Windows-builds notes that its embedded
  Python and FFmpeg are "unofficial and unsigned" and "certain antivirus programs might trigger
  false positive alerts".
- **Cadence:** 8.0.0 (2025-11) through 8.6.3 (2026-10) is about one release a month. Twitch
  fixes are rarer and less urgent than yt-dlp's. Ad filtering has been always-on since 7.5.0,
  as `relay.rs` notes.
- **Browser for client-integrity (`--webbrowser`):** Streamlink only gets a token **when the
  access-token request fails without one**, and caches it (`plugins/twitch.py`
  `_client_integrity_token` / `TwitchClientIntegrity.acquire`). On Windows it finds
  **Microsoft Edge** (`msedge.exe`, preinstalled) or Chrome by itself (`webbrowser/chromium.py`).
  On Linux we already pass the sign-in browser. With no Chromium-family browser, only channels
  that demand a token fail, and the error should say to install one.
  **Don't bundle a browser.** It adds 150 MB or more and its own update stream.
- **Rewriting it in Rust instead:** the work is the GQL `PlaybackAccessToken`, the usher
  playlist, HLS live polling, dropping stitched-ad segments (`EXT-X-DATERANGE` ad classes),
  prefetch and low-latency segments, retries, and the pipe to mpv. That's roughly 1–2k lines plus
  tests (M). The risk is high: we'd have to track Twitch's ad and integrity changes ourselves,
  where Streamlink ships fixes within days. Integrity tokens would still need a Chromium over
  CDP. **Not for R1.** Bundling Streamlink costs about 40 MB and no maintenance.

## 4. Approaches compared

| | (a) Bundle fixed versions | (b) Managed tools folder only | **(c) Hybrid** |
|---|---|---|---|
| YouTube/Twitch breakage | broken until our next release | fixed within hours (manifest) | fixed within hours |
| Offline or first run | works | needs a network first; first play waits for a 22–40 MB download | works |
| Package size | +about 100 MB | smallest | +about 100 MB (Linux), +about 60 MB (Windows) |
| Security | covered by our package signature | needs a verified download path | both, one trust root (our key) |
| Licence | we distribute GPL yt-dlp → offer its source | upstream distributes, so less for us | offer the source of what we bundle |
| Windows Defender/SmartScreen | covered by the installer | files our app downloads get no Mark-of-the-Web, so no SmartScreen prompt, but Defender scans them; PyInstaller and unsigned Python builds get false positives | same as (b) for updates |
| AppImage read-only | fine | tools live in `$XDG_DATA_HOME` | bundled ones in the image, updates in `$XDG_DATA_HOME` |

(c) costs little more than (b) and adds offline first run and a fallback. libmpv stays in (a)
form: its updates come with app releases, because its ABI and our render path are tied to the
app.

**Possible later optimisation (not R1):** ship one embedded CPython, used by both the yt-dlp
zipapp (2 MB updates, no GPL) and a pinned Streamlink wheel set:
- Windows: python.org's embeddable zip, whose binaries are PSF-signed, which helps with Defender.
- Linux: python-build-standalone.

It's smaller and gives cleaner licences, but we'd maintain the Python environment ourselves.

## 5. Implementation outline

| Step | Issue | Work | Effort |
|---|---|---|---|
| 1 | DEV-823 | Decide on (c). One `tools` module, a domain type with one value per tool (`Tool = YtDlp \| Streamlink \| Qjs`), resolving each tool in this order: env override → managed (`tools/<tool>/<version>/`, verified) → bundled (next to the exe, or `$APPDIR/usr/lib/ghost-tv/tools`) → `PATH`. `resolve.rs:245` and `relay.rs:47` call it. Errors name the tool and what to do. Also fix the "otherwise Node" text and pass `--js-runtimes quickjs:<bundled qjs>` when there's no deno. | S–M |
| 2 | DEV-823 | CI: LGPL libmpv build workflow for Linux (manylinux_2_28) and Windows (MSYS2 clang64 or patched mpv-winbuild-cmake). Cache the outputs as versioned artifacts, and attach the mpv/FFmpeg source tarballs and build scripts to releases. Check: `ldd` resolves nothing to the build host, FFmpeg's `configuration` has no `--enable-gpl`/`nonfree`, `hwdec` works on VAAPI, NVDEC and DXVA2. | **L** (riskiest) |
| 3 | DEV-714 | AppImage: linuxdeploy with libmpv libs in `usr/lib`; tools in `usr/lib/ghost-tv/tools/` (yt-dlp onedir, extracted Streamlink AppImage, `qjs`); `THIRD_PARTY_LICENSES`. | S–M |
| 4 | DEV-836 | Installer: `libmpv-2.dll` and FFmpeg DLLs next to the exe; `tools\` (yt-dlp onedir, Streamlink portable without `ffmpeg\`, `qjs.exe`); licences. Per-user install, so the tools folder can be written without admin rights. | S |
| 5 | DEV-824 | Tools manifest: a scheduled CI workflow (for example every 6 h) fetches the yt-dlp nightly and Streamlink releases and verifies them (GPG `SHA2-256SUMS` for yt-dlp; digest + attestation for Streamlink). It runs a smoke test (yt-dlp `-j` on two videos, both the fast and fallback clients; `streamlink --json` on a live channel), then publishes `tools.json` (version, URL, sha256 per platform) signed with the updater key. The app checks it at launch and once a day, downloads into a temp folder, checks the hash, unpacks, swaps a `current` pointer, and keeps the previous and the bundled versions. "Update tools" lives in settings. | M |
| 6 | DEV-837 | Same apply path on Windows, plus no file replaced while in use: versioned folders, switching only between plays. | S |
| 7 | DEV-832 | Windows discovery through the same `tools` module: `.exe` names and the app's own folder first; `CREATE_NO_WINDOW` for yt-dlp and Streamlink; Job Objects kill both with the app. | S (already scoped) |

**Size added to the packages (approximate):**
- Linux AppImage: +25–35 MB libmpv stack, +35 MB yt-dlp onedir (compressed), +35–40 MB
  Streamlink, +1 MB qjs, so about **+100 MB**.
- Windows installer: +25–35 MB libmpv, +22 MB yt-dlp, +about 25 MB Streamlink without FFmpeg
  (compressed), +1 MB qjs, so about **+75 MB**.

**Total effort: L**, most of it the LGPL libmpv CI builds (step 2) and the signed tools manifest
(step 5).

## Open questions

1. **LGPL vs GPL libmpv.** The owner leans LGPL. GPL (prebuilt shinchiro on Windows, distro
   recipes on Linux) is legal for this MIT, public app and saves most of step 2, but the shipped
   binaries become GPLv3-governed. Confirm LGPL is worth the CI work.
2. **yt-dlp channel.** Nightly (upstream's recommendation for users) gated by our smoke test, or
   stable? YouTube may block GitHub-runner IPs, which could make the smoke test flaky. A
   self-hosted runner or a manual override may be needed.
3. **Deno or QuickJS.** How often does the default-clients fallback run in real use (bot checks,
   age-gated videos, live)? If it's often, fetch Deno (96 MB) in the background, or bundle it.
4. **Code signing (DEV-835).** Should our installer Authenticode-sign only our own binaries? We
   can't sign upstream's yt-dlp and Python binaries. Expect occasional Defender false positives
   on yt-dlp and Streamlink's Python and say so in the docs.
5. **Tool update checks.** Should they follow the app's "check for updates" setting, or be on
   independently? Breakage fixes argue for on by default.
6. **aarch64 Linux / ARM64 Windows.** Out of scope for R1? Every upstream ships ARM builds except
   the Streamlink Windows build.

## Sources

- mpv licensing and LGPL mode: [mpv `Copyright`][mpv-copyright]
- shinchiro builds: [mpv-winbuild-cmake][swb], [`packages/ffmpeg.cmake`][swb-ffmpeg]
- [BtbN/FFmpeg-Builds README (variants, glibc 2.28)][btbn]
- [AppImage excludelist][excludelist]
- yt-dlp: [README (release files, signatures, licensing, channels, `--js-runtimes`)][ytdlp-readme], [EJS wiki (JS runtimes, Bun deprecation)][ejs], [public.key][ytdlp-key], [releases][ytdlp-rel]
- Streamlink: [windows-builds][sl-win], [streamlink-appimage][sl-ai], [`webbrowser/chromium.py`][sl-chromium], [`plugins/twitch.py`][sl-twitch], [CLI docs: `--webbrowser`][sl-cli]
- [Deno releases][deno-rel], [QuickJS-NG releases][qjs-rel]
- How others do it: [Open Video Downloader (auto-updates yt-dlp)][ovd]; [Streamlink Twitch GUI][sltg] (a GUI over the Streamlink CLI, which is installed separately)
- Local measurements: this machine, yt-dlp 2026.11.23, Deno 2.9.8, QuickJS-NG 0.18.0, Streamlink 8.6.3, 2026-11-30

[mpv-copyright]: https://github.com/mpv-player/mpv/blob/master/Copyright
[swb]: https://github.com/shinchiro/mpv-winbuild-cmake
[swb-ffmpeg]: https://github.com/shinchiro/mpv-winbuild-cmake/blob/master/packages/ffmpeg.cmake
[btbn]: https://github.com/BtbN/FFmpeg-Builds
[excludelist]: https://github.com/AppImageCommunity/pkg2appimage/blob/master/excludelist
[ytdlp-readme]: https://github.com/yt-dlp/yt-dlp/blob/master/README.md
[ejs]: https://github.com/yt-dlp/yt-dlp/wiki/EJS
[ytdlp-key]: https://github.com/yt-dlp/yt-dlp/blob/master/public.key
[ytdlp-rel]: https://github.com/yt-dlp/yt-dlp/releases
[sl-win]: https://github.com/streamlink/windows-builds
[sl-ai]: https://github.com/streamlink/streamlink-appimage
[sl-chromium]: https://github.com/streamlink/streamlink/blob/master/src/streamlink/webbrowser/chromium.py
[sl-twitch]: https://github.com/streamlink/streamlink/blob/master/src/streamlink/plugins/twitch.py
[sl-cli]: https://streamlink.github.io/cli.html#web-browser-options
[deno-rel]: https://github.com/denoland/deno/releases
[qjs-rel]: https://github.com/quickjs-ng/quickjs/releases
[ovd]: https://github.com/jely2002/youtube-dl-gui
[sltg]: https://github.com/streamlink/streamlink-twitch-gui
