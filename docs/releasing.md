# Releasing ghost-tv

How a release is made, end to end, what it publishes so installed copies update themselves, and
what the owner sets up once. Stable releases, for Linux and Windows (x64); the builds made from every
merge are in [dev-channel.md](dev-channel.md).
The pieces: release-please (versions and the changelog), `scripts/appimage/` (the AppImage),
`scripts/windows/` and `apps/setup` (the Windows setup), `.github/workflows/release.yml` (the
release) and `build.yml` (the builds and their tests, shared with the dev channel), and the updater,
`crates/ghost-update`, shown in the app by `apps/desktop/src/shell/update.rs`.

```
pull requests (conventional titles) ─▶ master ─▶ release PR "chore(master): release X.Y.Z"
   ─▶ merge ─▶ draft release + tag vX.Y.Z ─▶ Release workflow ─▶ published release, feed, site
```

- [The steps](#the-steps)
- [The release workflow](#the-release-workflow)
- [The Linux AppImage](#the-linux-appimage)
- [How updates work](#how-updates-work)
- [The feed](#the-feed)
- [The site's downloads](#the-sites-downloads)
- [The tools list](#the-tools-list)
- [Sentry](#sentry)
- [Update signing keys](#update-signing-keys)
- [Release mode](#release-mode)
- [What the owner sets up](#what-the-owner-sets-up)
- [Windows](#windows)
- [Checking the updater by hand](#checking-the-updater-by-hand)
- [Checking the Windows updater](#checking-the-windows-updater)
- [CI cost](#ci-cost)

## The steps

1. **Merge pull requests with conventional titles**: `feat: …`, `fix(youtube): …`, `ci: …`. The
   `PR title` check enforces it (`.github/workflows/pr-title.yml`). Squash merging makes the
   title the commit on master, and the commits are what the version and the changelog come from.
   `feat` bumps the minor version, `fix` and `perf` the patch; before 1.0 a breaking change (`!`)
   bumps the minor too.
2. **release-please keeps a release pull request open** (`.github/workflows/release-please.yml`,
   on every push to master): "chore(master): release X.Y.Z". It bumps the one version everything shares
   (`Cargo.toml`'s `[workspace.package] version`, which every crate inherits, plus `Cargo.lock`,
   `sidecars/youtube-worker/package.json` and `package-lock.json`) and adds the release's entries
   to `CHANGELOG.md`. Configuration: `release-please-config.json`; the last released version:
   `.release-please-manifest.json`.
3. **Merge the release pull request** when you want to release. release-please then creates a
   **draft** GitHub Release with its notes and the tag `vX.Y.Z`, and starts the release workflow on
   the tag (a tag made with the workflow's own token can't start it by itself).
4. **The release workflow** (`.github/workflows/release.yml`, "Release") builds the AppImage and
   the Windows setup, tests them on clean Ubuntu 22.04 and 24.04 and Windows, writes and signs the
   update feed, attaches every file to the draft and publishes it. Then it uploads the app's debug info and the worker's source maps
   to Sentry and puts the new downloads on the site.
5. **Check the release**: the release page, <https://ghost-tv.quietghost.dev>, and an installed
   copy updating to it (DEV-827's smoke test).

A tag pushed by hand (`git tag v0.1.1 && git push origin v0.1.1`) also runs the workflow; it
creates the draft itself, with the notes from `CHANGELOG.md`. The tag must be on master and equal
`Cargo.toml`'s version, or the run stops before building.

### The first release: v0.1.0

The manifest starts at `0.0.1` (the app's version until now), and with `feat` commits since,
release-please proposes **0.1.0**. Its notes start with `.github/release-notes/v0.1.0.md`, the
"viewer preview" introduction: a file `.github/release-notes/vX.Y.Z.md` goes at the top of that
version's notes, for any release. If release-please ever proposes another version than the one
you want, merge a commit whose body has a `Release-As: X.Y.Z` line.

### The streamer tools stay out of the notes

Streamer-tools work lands on master during 0.1.x as `feat(stream): …` and `fix(stream): …`, but
the viewer build doesn't have it. release-please can't filter by scope (its changelog sections go
by type), so `scripts/release/notes.ts hide-stream` takes those entries out of the release pull
request's `CHANGELOG.md` and description after each release-please run, and the release workflow
does the same to the release's notes. Remove both steps when the streamer tools ship (0.2.0,
DEV-849). Types that aren't user-facing (`docs`, `ci`, `chore`, `refactor`, `test`, `build`,
`style`) never appear in the notes.

## The release workflow

The jobs from the Linux AppImage to the Windows setup's tests are in `.github/workflows/build.yml`,
which `release.yml` calls (they show as "Build / …") and the dev channel's workflow calls too.

| Job | What it does |
| --- | --- |
| Plan | Decides the kind of run (below) and the version, and checks the settings built into both builds: a release stops here if `GHOST_TV_SENTRY_DSN_APP`, `GHOST_TV_SENTRY_DSN_WORKER`, `GHOST_TV_UPDATE_PUBKEY`, `GHOST_TV_UPDATE_PUBKEY_SPARE`, `GHOST_TV_TOOLS_PUBKEY` or `GHOST_TV_TOOLS_PUBKEY_SPARE` is missing; another run warns, and without the update keys builds with a channel. |
| Linux AppImage (build) | Restores runtime.yml's LGPL libmpv/FFmpeg package from its cache (or builds it the same way; a release always builds it, see [What a release trusts](#what-a-release-trusts)), builds the app in the manylinux_2_28 container and the AppImage (`scripts/appimage/build.sh`), generates `THIRD_PARTY_NOTICES.md`. |
| AppImage on ubuntu-22.04 / 24.04 | `scripts/appimage/smoke.sh` on each runner, and again in a clean `ubuntu` container with only the libraries a desktop has (no libva, so the bundled fallback is used); `scripts/appimage/release-mode.sh` on each runner ([Release mode](#release-mode)). |
| Windows runtime | Restores runtime.yml's LGPL libmpv/FFmpeg package for Windows from its cache (or cross-builds it the same way, on Linux; a release always builds it). |
| Windows setup (build) | On `windows-latest`: `scripts/windows/build.ts` builds the viewer, the setup, the compiled worker and the install folder, and from it the update zip and the setup ([Windows](#windows)); then `scripts/windows/update-builds.ts` builds the app twice more for the update check (A and B, [Checking the Windows updater](#checking-the-windows-updater)), into the `windows-ci` artifact only. |
| Windows setup on windows-latest | `scripts/windows/smoke.ts`: installs, checks, upgrades and uninstalls the setup on a clean runner, and runs `scripts/windows/release-mode.ts` on the installed app; then `scripts/windows/update-smoke.ts` updates a setup install from A to B and through its failure cases. Both run with a standard user's rights. A release waits for this job. |
| Feed, checksums, GitHub Release | `stable.json` and its minisign signature, `SHA256SUMS`, the notes; uploads everything to the draft and publishes it. |
| Sentry | Checks the debug files, then (release runs only) creates the Sentry release `ghost-tv@X.Y.Z` and uploads the app's debug info and sources and the worker's source maps ([Sentry](#sentry)). |
| Site downloads (deploy) | Checks the published release as the site will use it, then starts the Site workflow on master, which deploys the site with the new downloads, and waits for that run; nothing is committed ([The site's downloads](#the-sites-downloads)). |

`release.yml` calls `build.yml` with its defaults, so a release runs every job as above. The dev
channel's calls differ: they pass in the runtime, so the Windows runtime job is skipped and the
Linux and Windows player checks are jobs beside the AppImage's and the setup's builds. They also open
the AppImage's window on a headless desktop, and leave out the update tests and their test builds when
nothing that can affect updating changed; when those run, the Windows test builds (without LTO) and
the Windows update test are jobs of their own
([dev-channel.md](dev-channel.md#how-a-build-is-made)). None of that applies to a stable, test or dry
run, which builds, checks and tests as described here.

**Kinds of run:**

- **release**: a tag `vX.Y.Z`. Everything above. Only this kind uses the `release` environment.
- **test**: a tag `v0.0.0-test.N`. Builds, signs the feed with a throwaway key and fills a draft
  release that stays a draft. Sentry checks the files but uploads nothing; no site. Delete the draft and the tag afterwards
  (`gh release delete v0.0.0-test.N --cleanup-tag`).
- **dry run**: a pull request that changes `scripts/appimage/`, `scripts/windows/`,
  `scripts/release/`, `apps/setup/`, what the in-app update depends on (`crates/ghost-update/`,
  `crates/ghost-sys/src/windows.rs`, `apps/desktop/src/shell/update.rs`, `apps/desktop/src/main.rs`)
  or the workflow, or Actions › Release › Run workflow on a branch. Builds and tests the AppImage
  and the Windows setup, writes and signs the feed with a throwaway key, checks the Sentry files,
  and keeps it all as the run's artifacts (`appimage`, `debug-linux`, `windows`, `debug-windows`,
  `windows-ci`, `release-files`). Nothing is published or uploaded. `windows-ci` holds
  `ghost-tv-pack.exe` and the update check's two test builds (`ghost-tv-test-a.exe`,
  `ghost-tv-test-b.exe`) with `update-test-key.json`: a throwaway minisign key, its secret
  included, made per run, which only those two test builds trust; nothing shipped does.

**What a release has attached:** `ghost-tv-X.Y.Z-x86_64.AppImage`,
`ghost-tv-X.Y.Z-windows-x86_64-setup.exe` (what people download on Windows),
`ghost-tv-X.Y.Z-windows-x86_64.zip` (what the updater downloads), `stable.json` and
`stable.json.minisig`, `SHA256SUMS`, `THIRD_PARTY_NOTICES.md`, the LGPL source offers
`libmpv-<mpv>-ffmpeg-<ffmpeg>-lgpl-linux-x64-sources.tar` and `…-windows-x64-sources.tar` (the
exact sources and build scripts), and yt-dlp's source `yt-dlp-<version>.tar.gz`.

### What a release trusts

Whatever can write this repository's Actions cache (a workflow run on `master`, for one) can put
any files under a cache key, including a checksum file that agrees with them. So a release (kind
`release`, a `vX.Y.Z` tag) and every build the dev channel publishes restore no cache whose
contents could reach what they sign, or what decides whether they're published, unchecked. The Plan job's `trust-cache` output is `true` only for
the kinds `dry-run` and `test`; for `release`, for any kind added later and for an empty value it
isn't, and every job reads anything but `true` as "build from source, download afresh". Skipping
a restore also skips the save, so a release writes none of those entries for later runs.

**A runtime from an earlier run.** A stable release builds libmpv and FFmpeg from source and restores
nothing. A published dev build reuses a runtime only with a verified attestation of which `master`
build made it, and otherwise builds it from source
([dev-channel.md, "The reused runtime"](dev-channel.md#the-reused-runtime)).

| Cache | A release | Why |
| --- | --- | --- |
| `runtime-linux-*`, `runtime-windows-*` (the finished libmpv/FFmpeg packages) | Not used: built from source | Checked only against the `SHA256SUMS` in the same entry. The build isn't reproducible ([runtime-builds.md](runtime-builds.md#ci-cost-and-caching)), so no digest in git could check it instead. |
| `runtime-sources-windows-*` (the runtime's source tarballs and llvm-mingw) | Not used: downloaded | `fetch-sources.sh` checks every kept file against `sources.txt` and clones `git` entries again, so a cached copy would be safe; the release downloads them anyway, so its source offer comes straight from upstream. The Linux build never restored this cache. |
| `runtime-ccache-*` | Not used | Only runtime.yml restores it. A poisoned ccache would change compiled code unchecked, so the release builds keep it out. |
| Bun (`oven-sh/setup-bun`), in both build jobs and the Windows smoke test | Not used: downloaded | The action checks a cached Bun only by the version it reports. Each job also checks the Bun against `bun-runtime-pins.txt` before running it (below). |
| npm (`actions/setup-node`, `cache: npm`), in both build jobs, the Windows smoke test and the site job | Used | `npm ci` checks every package against its `integrity` in `package-lock.json`, cached or not. |
| Rust (`target`, `~/.cargo`) | None restored | The release workflow has no Rust cache: each build compiles everything. Cargo checks every crates.io crate against its checksum in `Cargo.lock`; the `rune` crates are git dependencies, which `Cargo.lock` pins by commit. A `target` cache could change the binary unchecked, so don't add one to the release jobs. |
| Pinned downloads (`scripts/appimage/pins.txt`, `scripts/windows/pins.txt`, `bun-runtime-pins.txt`) | No Actions cache | Downloaded in the run; `fetch.sh`, `pins.ts` and `bun-runtime.ts` check each file's SHA-256 before use, including a file already on disk. |

The AppImage smoke jobs, `publish` and `sentry` restore no cache: `publish` runs `setup-node`
without `cache`, and `sentry`'s sentry-cli comes from `pins.txt` through `fetch.sh`.

**Downloaded on every run, and how each is pinned.** These reach the shipped files or the jobs
that gate them without an Actions cache, so a release trusts them as they are:

- **The runtime's sources and llvm-mingw**: SHA-256 (a commit for `git` entries) in
  `scripts/runtime/sources.txt`.
- **meson and ninja** for both runtime builds: wheels pinned by SHA-256 in
  `scripts/runtime/build-tools.txt`, installed with `pip --require-hashes --only-binary :all:`.
- **Bun**: `setup-bun` downloads the release zip from GitHub and checks nothing. Before Bun first
  runs, `sidecars/youtube-worker/check-bun.ts` (Linux: in `build.sh`; Windows smoke test: its own
  step) and `build-exe.ts` (Windows build) check its SHA-256 against the `host` lines in
  `bun-runtime-pins.txt`.
- **The manylinux_2_28 image**: pinned by digest in runtime.yml.
- **dnf packages in that container** (`build-linux.sh`: nasm, ccache, patch, the `-devel` headers
  and link stubs): not pinned. Whatever AlmaLinux 8's mirrors serve that day, checked by dnf
  against AlmaLinux's package signatures. nasm assembles code that ships.
- **apt packages on the runners** (the Windows runtime build: nasm, ccache, zip; the validators and
  Mesa for the checks): not pinned; Ubuntu's mirrors, checked by apt against the archive
  signatures.
- **Toolchains and actions**: rustup's toolchain (the channel `rust-toolchain.toml` pins, checked
  against rustup's manifest), Node from `setup-node`, `cargo-about` from `taiki-e/install-action`,
  the actions themselves (by tag) and the runner images.

**A release needs the network.** A cache hit used to hide an upstream outage; a release now
downloads every source mirror in `sources.txt` (and clones libplacebo's tag from GitHub or
VideoLAN), PyPI, AlmaLinux's and Ubuntu's package mirrors, and Bun's GitHub release. When one is
down, the build job fails at that step (`fetch-sources: no mirror of … gave the pinned file`, a
failed clone, or pip, dnf or apt's own error) and `publish` never starts, so nothing is drafted,
signed or published. Once the mirror is back, rerun the release workflow on the tag (Re-run all
jobs).

## The Linux AppImage

`scripts/appimage/build.sh` builds it from a clean checkout, locally or in CI (usage at its top):

```sh
gh run download <runtime.yml run id> -n runtime-linux-x64 -D .runtime/artifact   # or build it: docs/runtime-builds.md
GHOST_TV_CHANNEL=dev scripts/appimage/build.sh --runtime .runtime/artifact/libmpv-*-linux-x64.tar.xz   # no update keys here
scripts/appimage/smoke.sh target/appimage/dist/ghost-tv-*-x86_64.AppImage
```

It needs Docker, Node and npm, Bun, cargo-about 0.9.3, curl, unzip and xz. A release build needs
the update keys (`GHOST_TV_UPDATE_PUBKEY`, `GHOST_TV_UPDATE_PUBKEY_SPARE`); without them, set
`GHOST_TV_CHANNEL=dev`, which also keeps that build's updater off. The app is built in the
same `manylinux_2_28` container as the runtime (`scripts/appimage/build-app.sh`), so the AppImage
needs glibc 2.28 or newer (any distribution since 2018), like the runtime, Node and Streamlink.

| In the AppImage | From |
| --- | --- |
| `usr/bin/ghost-tv` | the viewer build (`--no-default-features`), stripped; RUNPATH `$ORIGIN/../lib`; its debug info goes to Sentry, not into the AppImage |
| `usr/lib/libmpv.so.2`, `libav*`, `libsw*` | runtime.yml's LGPL package (`lib/*.so.*`) |
| `usr/lib/fallback/va/` | libva 2.13 from the build container, used only where the system has no libva (`AppRun`) |
| `usr/lib/ghost-tv/youtube-worker/` | the worker bundle (`dist/`, with Sentry debug IDs and source maps without sources) and the packages `@sentry/node` needs, without `sentry` and `@sentry/bundler-plugins` (`scripts/appimage/worker-files.ts`, DEV-843) |
| `usr/lib/ghost-tv/node/bin/node` | Node.js, which runs the worker until it's a compiled Bun sidecar (P8, DEV-699) |
| `usr/lib/ghost-tv/tools/yt-dlp/` | yt-dlp's onedir build (`yt-dlp_linux.zip`) |
| `usr/lib/ghost-tv/tools/streamlink/` | Streamlink's official AppImage, extracted (no nested FUSE) |
| `usr/lib/ghost-tv/tools/qjs` | QuickJS-NG, where the app's resolver looks for it (DEV-842) |
| `usr/lib/ghost-tv/tools/versions.txt` | the shipped tools' versions from `pins.txt` (`<tool> <version>`), which updated ones must be newer than ([The tools list](#the-tools-list)) |
| `ghost-tv.desktop`, icons, `dev.quietghost.ghost_tv.metainfo.xml` | `scripts/appimage/`, `assets/icons/hicolor` |
| `usr/share/licenses/ghost-tv/` | `LICENSE`, `THIRD_PARTY_NOTICES.md` (`scripts/notices`; Settings › About reads it here), the runtime's licences and manifest, Node's and QuickJS-NG's licences |

`AppRun` (`scripts/appimage/AppRun`) points the app at the bundled worker, Node, yt-dlp and
Streamlink through `GHOST_TV_WORKER`, `PATH`, `GHOST_TV_YTDLP` and `GHOST_TV_STREAMLINK`; a value
already set wins, except one the previous AppImage set before an update's Restart (it points into
that image's mount). `GHOST_TV_LIBMPV_DIR` puts your own libmpv and FFmpeg first (the LGPL
replacement path; `--appimage-extract` works too). There's no update information (zsync): the
app's updater replaces the whole AppImage from the signed feed. `ghost-tv --version` prints the
version and channel without opening a window.

The AppStream id is `dev.quietghost.ghost_tv` (reverse-DNS, as AppStream asks), while the desktop
entry stays `ghost-tv.desktop`, matching the window's app id so desktops show the right icon.

**Pinned downloads:** Node, yt-dlp (and its source), Streamlink, QuickJS-NG, appimagetool, the
AppImage runtime and sentry-cli (a build tool, never shipped) are pinned with their SHA-256 in `scripts/appimage/pins.txt`; how to update one is
at its top. Between releases the signed tools list keeps yt-dlp and Streamlink current
([The tools list](#the-tools-list)); the pins are the versions every install starts from.

### What the AppImage needs from the system

Following the AppImage excludelist and DEV-840's notes (`smoke.sh` checks this list):

- **Always from the system** (the excludelist): glibc, `libstdc++`, `libgcc_s`, `libz`, `libEGL`,
  `libgbm`, `libdrm`, `libasound`, `libwayland-client`/`-cursor`/`-egl`, `libfontconfig`.
- **Also from the system** (not on the excludelist, but every desktop has them and bundling would
  break them): `libxkbcommon` (every Wayland or X desktop), `libpulse` (also on PipeWire systems,
  through pipewire-pulse), `libpipewire-0.3` (it loads the system's plugins and must match its
  daemon), `libgnutls` (FFmpeg's `https`; a bundled one would read the wrong system paths).
- **The system's if it has one, else bundled:** `libva`, `libva-drm`, `libva-wayland`. The system's
  matches its VA-API drivers; a bundled libva older than the drivers can't load them. Without a
  system libva there are no drivers anyway, and the bundled 2.13 (what FFmpeg and libmpv were
  built against) only lets libmpv load; decoding is in software then.
- Never bundled: VA-API drivers, `libcuda`/NVDEC (FFmpeg loads them from the system at run time).

A system without `libpipewire-0.3` (some older or minimal installs) can't start the AppImage; the
fix is installing PipeWire's client library (`libpipewire-0.3-0` on Debian and Ubuntu).

**Size (a 0.0.1 build, 2026-12-01):** 159 MB (squashfs, zstd level 19), 466 MB unpacked:
Streamlink 122 MB, Node 122 MB, yt-dlp 95 MB, the app 47 MB, the worker 42 MB, libmpv and FFmpeg
37 MB, QuickJS-NG 2.5 MB. Node and the worker become one Bun binary with P8.

## How updates work

A shipped build (a release build without `GHOST_TV_CHANNEL`) checks 10 seconds after it starts
and then every 6 hours, while Settings › General › "Check for updates" is on (the default). It
reads

```text
https://github.com/quiet-ghost/ghost-tv/releases/latest/download/stable.json
https://github.com/quiet-ghost/ghost-tv/releases/latest/download/stable.json.minisig
```

`releases/latest` is the newest release that isn't a prerelease. The owner and the repository's
name are built into the app, so re-creating the repository public (DEV-819) under the same
`quiet-ghost/ghost-tv` keeps every installed copy working.

The app refuses the feed unless its minisign signature verifies against one of the two public
keys built into it, and refuses a download unless its size and SHA-256 match the signed feed.
Versions only go forward. Then:

- **"Update ghost-tv automatically" off** (the default): the app says the update is available.
  Its Update button downloads, checks and replaces the app in place, then offers Restart.
- **On**: it downloads, checks and replaces the app in the background; the new version runs from
  the next start, or at once with Restart.
  A download that fails changes nothing and is tried again at the next check, then after twice as
  long each time, at most a day; Check now and a newer version fetch at once.
- **Linux**: the downloaded AppImage must first answer `--version` with its version. One that can't
  start on this system is refused like one that was rolled back, and nothing changes; one that gives
  no answer within 60 seconds is tried once more before that. Then the AppImage at `$APPIMAGE` is replaced by one `rename(2)`; the old file
  stays as `<name>.previous` until the new version has been up for 10 seconds. If the new version's first
  start never gets that far, the next launch puts the old file back and starts it.
- **Windows**: the new install folder is unpacked beside the install (`%LOCALAPPDATA%\Programs\ghost-tv`,
  or the folder chosen at setup), and the folders swap once the app has exited, in one NTFS
  transaction; the old folder is kept until the new version has been up for 10 seconds, with the
  same roll-back ([How a Windows update is applied](#how-a-windows-update-is-applied)).
- A cargo build, Flatpak, Snap, a folder the app can't write, a Windows copy the setup didn't
  install (no `.ghost-tv-install`) and an install folder holding files ghost-tv didn't put there
  only show "available" with the release page, and Settings › General › Updates says why.

Debug builds, headless runs, smoke runs and tests never check, unless a debug build is given a test
feed (`GHOST_TV_UPDATE_FEED`, below).

A build's version decides its channel. One versioned `0.0.0-dev-N` follows the dev channel instead:
another address, its own keys, checks every 30 minutes, and downloads by itself unless told not to
([dev-channel.md](dev-channel.md)). A stable install refuses a feed that names the dev channel or a
dev version, even one signed with the stable key.

## The feed

Each release attaches `stable.json` (schema 1) and its signature `stable.json.minisig`:

```json
{
  "schema": 1,
  "app": "ghost-tv",
  "channel": "stable",
  "version": "0.1.1",
  "notes_url": "https://github.com/quiet-ghost/ghost-tv/releases/tag/v0.1.1",
  "targets": {
    "linux-x86_64": {
      "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/v0.1.1/ghost-tv-0.1.1-x86_64.AppImage",
      "size": 104857600,
      "sha256": "<64 hex digits>",
      "rollout_percent": 100,
      "required": false
    },
    "windows-x86_64": {
      "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/v0.1.1/ghost-tv-0.1.1-windows-x86_64.zip",
      "size": 73400320,
      "sha256": "<64 hex digits>",
      "rollout_percent": 100,
      "download": {
        "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/v0.1.1/ghost-tv-0.1.1-windows-x86_64-setup.exe",
        "size": 73450000,
        "sha256": "<64 hex digits>"
      }
    }
  }
}
```

- `channel` must be the install's own: `stable` here, `dev` in the dev channel's `dev.json`.
- `version` is semver, with or without a `v`. An install updates only to a newer one.
- A target's name is `<os>-<arch>` as Rust names them (`linux-x86_64`, `linux-aarch64`,
  `windows-x86_64`). Every URL must be `https://`.
- `size` (1 byte to 2 GiB) and `sha256` (lowercase or uppercase hex) are the file's exact length
  and hash.
- `rollout_percent` (0–100) offers the release to that share of installs. Each install picks a
  bucket 0–99 once, so raising the share only adds installs.
- `required: true` offers it to every install whatever the rollout. Use it, with a newer
  version, to pull everyone off a bad release; there are no downgrades.
- Unknown fields are ignored, so later releases can add some. Changing what a field means needs
  `schema: 2`, which older installs refuse (they keep running and stop updating).
- The **Linux** target is the AppImage itself.
- `download` (optional; the updater ignores it) is what people download for that platform from
  the site when it isn't the updater's file: the Windows setup. It's in the feed so the site's
  Windows download is signed like the rest. The release workflow writes it for Windows, always.
- The **Windows** target is a zip of the install folder's contents, `ghost-tv.exe` at the
  zip's top (not inside a folder). Entries may not leave the folder (`..`, absolute paths) or be
  links. It's unpacked whole and replaces the whole folder, so it must hold everything the app
  needs (libmpv, the worker, the tools that ship in it).

The release workflow writes it (`scripts/release/feed.ts`), one target per platform the release
ships, every one at `rollout_percent: 100`, and signs the file exactly as uploaded:

```sh
minisign -S -s ghost-tv-update.key -m stable.json -t "ghost-tv 0.1.1 stable"
```

minisign's default (prehashed) signatures, as the app refuses legacy ones (`-l`). Before
publishing, the workflow checks the signature, prehashed only (`minisign -V -H`), against `GHOST_TV_UPDATE_PUBKEY`, the key built
into the app: a signing key that doesn't match stops the release. The site's `release.json` is
made from the same feed ([The site's downloads](#the-sites-downloads)), so the download page and the
updater offer the same files and checksums.

**A release build sets no `GHOST_TV_CHANNEL`**: the updater runs only in a build without one. A
test or dry run without the update keys sets the channel to its kind, which lets it build without
them and keeps its updater off. It isn't how a dev channel build is made: that one sets none
either, and its version says what it is.

## The site's downloads

The download table on <https://ghost-tv.quietghost.dev> reads `/release.json`. It isn't committed
for a release (master takes changes only through pull requests): the Site workflow
(`.github/workflows/site.yml`) makes it on every deploy, from the latest published release, with
`scripts/release/site.ts`:

1. GitHub's latest release (`releases/latest`: published, not a prerelease, so never a tools list).
2. Its `stable.json` and `stable.json.minisig`, the signature verified with
   `GHOST_TV_UPDATE_PUBKEY` or `GHOST_TV_UPDATE_PUBKEY_SPARE`, the keys the app trusts, and only a
   prehashed one (`minisign -V -H`; a legacy `-l` signature is refused, as the app refuses it).
3. The feed must name the release's own version (its tag is `v` and the version) and, when the
   release workflow started the deploy, the version it published. GitHub can take a moment to
   report a new release as latest, so with that version given it tries again for about a minute
   while the latest release is an older one, or while GitHub reports no latest release yet but
   lists one as published (right after the first release); no other failure is retried. If a
   newer release is already the latest (a rerun of an old release's job), it doesn't wait: the
   site builds from the newer one, so there is nothing to deploy, and it exits 3 having written
   nothing.
4. Each download from the signed feed: the AppImage from the Linux target, the Windows setup from the
   Windows target's `download` (never the update zip). Each must be a file of that release, at the
   size, and with the SHA-256 GitHub reports for it, that the feed says.
5. `release.json`: the version, the release notes link, and per platform the file, URL, SHA-256
   and size. Then wrangler deploys.

**Where the Windows setup's size and hash come from:** the signed feed. The publish job writes them
from the setup it has checked against the build job's digests, signs the feed, and the site job
checks the published setup against those digests again before it starts the deploy. So the site's
setup hash is as trustworthy as the AppImage's. `SHA256SUMS` isn't used: it isn't signed.

**Before the first release** (no published release, or only tools prereleases), `release.json`
is the placeholder committed in `apps/site/public/release.json`, `{"version": null, …}`, and the
page shows "Coming soon"; no key is needed. That committed file is only ever this placeholder
(for `wrangler dev`, and the tests check the two are the same); the deploy writes over it.

**When the Site workflow fails** (GitHub can't be reached, the feed doesn't verify or names
another version, a file is missing or isn't the one the feed names, a key variable is missing),
`site.ts` writes nothing, the run fails with the reason, and that run deploys nothing: the live
site keeps the downloads it shows. Fix the cause and run Actions › Site › Run workflow on master.
A pull request that changes the site or these scripts runs the same steps without deploying.

**When the release's `site` job fails**, the release is already published (and latest, unless
GitHub hadn't caught up yet). Its checks (the feed against `GHOST_TV_UPDATE_PUBKEY`, the published
setup and the feed's entry for it against the build) stop *this* run from deploying, and its error
says so; they don't stop a later deploy. Whenever the release is the latest, any Site run (a push
to master that changes the site, or one by hand) builds from it, trusting its signed feed, which
the publish job checked against the build before signing. So if a check found the published files
really are wrong, delete or fix the release before then: installed apps update from the same feed.

**How the job waits for the deploy:** it starts master's Site workflow on master through the
dispatch API, which answers with the new run's id; if GitHub answers without one, it takes the
newest manual run of `site.yml` on master created since two minutes before (for clock skew), and
fails if none appears within 2 minutes. It then watches that run, for at most 20 minutes in all. A
watch that stops before the run finishes (a network error) is watched once more; a run that
failed isn't waited for again. A run the Site workflow's queue cancelled (a newer run replaced it)
passes once the live site's `release.json` names the version. A dispatch GitHub refuses, a run
that fails, or one still unfinished at the end fails the job with the run's address and what to do:
fix what it reports, then run Actions › Site › Run workflow on master with `expect` set to the
version. So a release run is green only when the site offers the release, or when a newer release
is already the latest (its summary says so; nothing is deployed).

**After rotating the update keys** to new ones, the latest release's feed (signed with a key the
variables no longer name) stops verifying, and site deploys fail until the next release.

## The tools list

yt-dlp and Streamlink break more often than ghost-tv releases, so between releases the app keeps
them current from `tools.json`, a list of tested versions signed with **its own key pair**, not
the update feed's ([Tools list keys](#tools-list-keys)). The AppImage (and the Windows install)
still ship pinned versions; the list only ever moves forward from those, unless it says
`rollback`. QuickJS-NG and libmpv are not in it: they change only with app releases.

**Where it is.** Every published list gets a release of its own, which nothing changes once it
is published (so the repository can turn on GitHub's immutable releases), and one small file
names the current one:

```text
https://raw.githubusercontent.com/quiet-ghost/ghost-tv/tools-list/latest              the pointer
https://github.com/quiet-ghost/ghost-tv/releases/download/tools-<sequence>/tools.json
https://github.com/quiet-ghost/ghost-tv/releases/download/tools-<sequence>/tools.json.minisig
https://github.com/quiet-ghost/ghost-tv/releases/download/tools-<sequence>/streamlink-….zip
```

- **`tools-<sequence>`** (the list's `sequence`, in decimal) is a **prerelease**, never
  "latest", so `releases/latest`, the app feed's address, never points at one. It holds the list,
  its signature, and the Streamlink repacks this list was the first to name; a later list whose
  repack is the same file (same SHA-256) points at the earlier release instead of uploading it
  again. yt-dlp's archives stay on yt-dlp's own releases.
- **The pointer** is the only thing that changes: the file `latest` on the branch `tools-list`,
  holding the current sequence in decimal and a newline. It isn't signed and doesn't need to be:
  it can only name a sequence, and the app only ever uses the signed list it then fetches.

**How the app reads it** (`crates/ghost-update/src/tools/mod.rs`, `check`):

1. GET the pointer, reading at most 32 bytes, and parse it strictly (`pointer.rs`): ASCII digits
   and at most one final `\n`, no leading zero, 1 to 100,000,000,000. Anything else (a sign,
   spaces, CR, a byte-order mark, a second line, a larger body) is an error.
2. **Equal to the last sequence this install took, or below it** (a stale cache, or the branch
   moved back): nothing new is fetched and nothing is wrong; the list this run already verified
   is applied again (so a download that failed for a passing reason is retried), and only the
   first check after a start fetches it, when the pointer names it. A lower pointer is logged,
   not shown, and doesn't count as a failed check.
3. Higher: GET `tools-<sequence>/tools.json` and its `.minisig`, verify the signature over those
   exact bytes with the tools list keys **before** reading them, and require the list's own
   `sequence` to equal the pointer's (a mismatch is an error, never a fallback). The rest is
   below.

GitHub serves `raw.githubusercontent.com` from a cache that can lag a few minutes, so the pointer
may name a release not yet served, or be missing. A **404 for the pointer, the list or its
signature** is "not yet": checked again in 15 minutes (then with the usual backoff), and the first
one in a row isn't shown as an error (a check asked for says it will try again).

**What someone who can write the pointer but has no key gets:** point it at an older sequence
(nothing new: ignored), at one that doesn't exist (an error, retried with backoff), at a release
whose list carries another sequence (refused), or leave it where it is (the install keeps the
versions it has). Never below what an install accepted, and never anything unsigned. The tests:
`the_pointer_is_read_strictly`, `a_pointer_below_the_taken_sequence_is_nothing_new`,
`an_older_list_is_refused_after_a_newer_one`, `a_pointer_ahead_of_its_release_is_not_yet_an_error`,
`the_same_pointer_fetches_nothing_new` in `crates/ghost-update/tests/tools.rs`.

```json
{
  "schema": 1,
  "app": "ghost-tv",
  "kind": "tools",
  "sequence": 1796472000,
  "published": "2026-12-05T12:00:00Z",
  "tools": {
    "yt-dlp": {
      "version": "2026.11.23",
      "rollback": false,
      "targets": {
        "linux-x86_64": {
          "url": "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp_linux.zip",
          "size": 41243981,
          "sha256": "cc4a3aa98fb438a1dac04a6fb006fe57acbeed00fc12db9ec84e3036dbbe6ccb",
          "exe": "yt-dlp_linux"
        },
        "windows-x86_64": { "url": "…/yt-dlp_win.zip", "size": 23918721, "sha256": "…", "exe": "yt-dlp.exe" }
      }
    },
    "streamlink": {
      "version": "8.6.3-1",
      "targets": {
        "linux-x86_64": { "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/tools-1796450400/streamlink-8.6.3-1-linux-x86_64-0a23f2d238da.zip", "size": …, "sha256": "…", "exe": "AppRun" },
        "windows-x86_64": { "url": "https://github.com/quiet-ghost/ghost-tv/releases/download/tools-1796450400/streamlink-8.6.3-1-windows-x86_64-705dd53a978c.zip", "size": …, "sha256": "…", "exe": "bin/streamlink.exe" }
      }
    }
  }
}
```

- `kind: "tools"` and no `channel`: a signed `stable.json` can't pass for a tools list, nor the
  other way round; and each is verified only with its own keys.
- `sequence` only goes up (the workflow uses the publishing time in **seconds**, and at least the
  last published one plus 1), and may be at most 100,000,000,000: a list signed with milliseconds
  by mistake is refused. Each install remembers the highest it took (`tools/.sequence-1`, the `1`
  being `SEQUENCE_EPOCH` in `crates/ghost-update/src/tools/list.rs`) and **refuses an older list**,
  so an old signed list can't be played back to move it to an old version. If a list ever carried
  a sequence far too high, an app release that raises the epoch starts counting anew. There is no
  expiry, as there is none on the feed: someone who can block the list can keep an install on the
  versions it has (never older ones).
- **Whoever can write the `tools-list` branch** can also point installs at any list still
  published that is newer than what they took, including one a later list superseded (for
  example the list from before a rollback), and hold them there by not moving the pointer on.
  They can't move an install below the sequence it accepted, or make it use anything unsigned.
  Retention limits how many old lists exist to choose from: only the current and previous lists'
  releases (and those they point into) are kept. Protect the branch with a ruleset (Settings ›
  Rules › New branch ruleset, target `tools-list`): **Restrict deletions** and **Block force
  pushes**, nothing that would stop the Tools workflow's own fast-forward push.
- `version`: the upstream's own (`2026.11.23`, `8.6.3-1`), compared number by number.
- Each `url` must be a file directly under its tool's fixed prefix, checked when the list is read:
  yt-dlp's under `https://github.com/yt-dlp/yt-dlp/releases/download/<tag>/`, Streamlink's under
  `https://github.com/quiet-ghost/ghost-tv/releases/download/tools-<sequence>/` (both its builds
  are our repacks), where the tag is exactly `tools-` and 1 to 12 digits, no leading zero, at most
  100,000,000,000 and at most this list's own sequence (this list's release or an earlier one).
  All three addresses come from one constant, `REPOSITORY` in `crates/ghost-update/src/tools/mod.rs`.
  Plain path segments only (no `..`, `%`, query or fragment). GitHub's redirect to
  its asset storage is followed over HTTPS only. `size` is at most 512 MiB and checked while
  downloading; `sha256` is checked before anything is unpacked. `exe` is the program inside the
  zip (relative, no `..`; `.exe` on Windows).
- Each artifact is a **zip**: yt-dlp's own onedir zips; for Streamlink our repack of its official
  builds (CI verifies them first): the Linux AppImage's contents (so the app never runs or mounts
  an AppImage; its `AppRun` is run directly, as the bundled copy is) and the Windows portable
  build without `ffmpeg\`, which ghost-tv doesn't use.
- Unknown fields and tools are ignored; another `schema` is refused.

**What the app does with it** (`crates/ghost-update/src/tools/`):

- Shipped builds with the tools list keys built in only (the same rule as the feed: never in
  debug, headless, smoke or channel builds), while Settings › General › "Update yt-dlp and
  Streamlink automatically" is on (the default): 20 s after start-up, off the UI thread, then once
  a day; after failures again in 15 minutes, doubling with each failure in a row up to once a day.
  An archive that failed in a run isn't downloaded again until the list changes (its sequence),
  and a failed update is a toast the first time, then only in the settings row. Plain GETs with
  `User-Agent: ghost-tv/<version>`, nothing else: the pointer each check, the list and its
  signature only when the pointer moves (or once after a start).
- A version is taken only if it is newer than both the one in use and the shipped one: the
  version in `versions.txt` beside the shipped tools (`usr/lib/ghost-tv/tools/versions.txt` in the
  AppImage, written by `scripts/appimage/build.sh`; `tools\versions.txt` in the Windows install),
  `<tool> <version>` per line. An AppImage without the file falls back to the `pins.txt` the app
  was built with; no shipped copy found, or a Windows install without the file, means no shipped
  version, so any listed version counts as newer.
- It goes to `tools/<tool>/<version>_<id>/` under the data folder (`<id>`: the first 12 hex digits
  of the archive's SHA-256, so an archive re-published for the same version goes in beside a copy a
  running ghost-tv holds, and the pointer, `current <version> <id>`, switches to it): downloaded to `tools/.tmp/`, unpacked
  there defensively (no paths out of the folder, no absolute paths, drive letters or backslashes,
  no device files, no names the app keeps there (`.ghost-tv-tool`, `.lock`), for Windows no
  reserved device names or names ending in a dot or space, links only on Linux and only
  descending from their own folder, at most 20,000 files and 1 GiB, owner-only permissions,
  executable only where the zip says or for the program), given its lock and marker files (never
  over existing ones), checked with `<exe> --version` (tried twice before it counts as failed),
  then renamed into place whole; then the tool's `current` pointer is switched by an atomic
  rename. A crash at any point leaves the previous version in use; the next run clears `.tmp/`.
- One ghost-tv updates at a time (a lock file); another (a development build beside the
  installed app) skips that round. Every ghost-tv holds a shared lock on each version it may run
  (taken before its start-up check), so the cleanup (everything but the current and previous
  versions) never removes one in use.
- **Lookup** (`ghost_sys::tools`): the tool's variable (`GHOST_TV_YTDLP`, `GHOST_TV_STREAMLINK`;
  a value inside the AppImage, which `AppRun` sets, counts as the shipped copy), then the managed
  version the pointer names, then the previous one, then the shipped copy, then `PATH`. yt-dlp and
  Streamlink are looked up when each video or stream starts, so a play never switches mid-way and
  the next one uses a new version. A managed version is used only with its marker and when its
  folder isn't writable by other users; a folder put there by hand is ignored. That guards
  against accidents and other users, not against a program running as you, which could change
  what you run anyway.
- **Start-up checks never run on the UI thread or for a play.** Lookups for a play (yt-dlp per
  video, Streamlink per stream) use only checks already done in this run: the app checks the managed versions on a thread at start-up, and the
  updater checks a new one before putting it in place. Until a version's check has passed, a play
  uses the version before it, or the shipped copy. A version whose check fails (a non-zero exit tried twice; a timeout once) is recorded
  with its archive's SHA-256 and skipped for **a week** (a record dated more than a day ahead, from
  a wrong clock, is ignored), then tried again; it is reported once, and not shown as in use. A rollback to a version that failed here goes to the shipped copy.
- **What retrying costs:** a version that keeps failing its start-up check is tried again once a
  week; a download that keeps failing its size or hash check is tried again at most about once a
  day (once per list, with the backoff after failures reaching daily). A check is tried twice only
  after a non-zero exit, never after a timeout.
- Turning the setting off stops updating; versions already downloaded stay in use (they were
  verified and are newer than the shipped ones). An app update that ships a newer version than
  the managed one makes the shipped one win.

**Rollback:** an entry with `"rollback": true` moves that tool to exactly its version, even an
older one (the shipped version when they match, which then runs the shipped copy), and pins it
there: the fallback is then the shipped copy, not the version rolled back from. Since a rollback
is a newer list, the bad list can't be replayed over it. The next ordinary list moves the tool on
again, so CI holds the rollback in each list until it is lifted ([The Tools workflow](#the-tools-workflow)).

### Tools list keys

Two minisign key pairs of their own, current and spare, made and kept exactly like the
[update signing keys](#update-signing-keys) but never the same ones:

```sh
minisign -G -p ghost-tv-tools.pub -s ghost-tv-tools.key              # the current key
minisign -G -p ghost-tv-tools-spare.pub -s ghost-tv-tools-spare.key  # the spare, kept offline
```

With minisign 2.0 or later add **`-E`** to each `-G` (and to the update keys' too): 2.0 makes
post-quantum keys (`U0…`, `.minisig2`) by default, which the app can't read; it needs Ed25519 keys
(`RW…`). The workflows sign with Ubuntu's minisign 0.11, which reads only Ed25519 keys too.

The build reads the public keys at compile time from **`GHOST_TV_TOOLS_PUBKEY`** and
**`GHOST_TV_TOOLS_PUBKEY_SPARE`** (repository variables of those names; the release workflow and
`scripts/appimage/build.sh` pass them in). A build without them carries placeholder keys whose
secret keys never existed and doesn't update tools; it never falls back to the update keys. The
trusted keys are compile-time constants: no file, setting, environment variable or list adds or
replaces one in a release build. Only a debug build testing a list takes a key at run time
(`GHOST_TV_TOOLS_TEST_PUBKEY`, below).

**Testing it by hand:** a debug build checks test lists when `GHOST_TV_TOOLS_LIST` names the
folder they are served from (loopback `http://` allowed only there), laid out as published:
`<folder>/latest` and `<folder>/tools-<sequence>/tools.json` with its `.minisig`. It verifies them
with `GHOST_TV_TOOLS_TEST_PUBKEY` if set, else the tools keys it was built with. Its tools go to
`tools-test/` beside `tools/` in the data folder, which release builds never read, so nothing a
test key signed reaches the installed app; release builds ignore both variables:

```sh
minisign -G -E -W -p /tmp/t.pub -s /tmp/t.key   # -E: Ed25519, with minisign 2.0 or later
mkdir -p /tmp/tl/tools-2
# /tmp/tl/tools-2/tools.json: sequence 2, a yt-dlp newer than pins.txt's, url http://127.0.0.1:8000/y.zip
minisign -S -s /tmp/t.key -m /tmp/tl/tools-2/tools.json && echo 2 > /tmp/tl/latest
(cd /tmp/tl && python3 -m http.server 8000)
GHOST_TV_TOOLS_LIST=http://127.0.0.1:8000 \
  GHOST_TV_TOOLS_TEST_PUBKEY="$(tail -1 /tmp/t.pub)" cargo run -p ghost-tv
```
`cargo test -p ghost-update --test tools` covers the same path end to end on loopback: signed
lists behind a pointer, stub tools in zips, a pointer moved back or ahead of its release, a
mismatched list, a rollback, hostile zips, two ghost-tvs at once.

### The Tools workflow

`.github/workflows/tools.yml` ("Tools") produces the list, every 6 hours and by hand (Actions ›
Tools › Run workflow), in four jobs:

1. **verify** runs nothing it downloads:
   - **The published list** (`scripts/tools/previous.sh`): the pointer (read through the API,
     not the raw host's cache) and, from the release it names, `tools.json` and its signature,
     verified with `GHOST_TV_TOOLS_PUBKEY` (or the spare), and required to carry the pointer's
     sequence. No pointer (GitHub's 404): no list yet. Any other fetch failure stops the run. A
     pointer that isn't a sequence, a missing release or list, a list that doesn't verify or
     carries another sequence stops a publishing run; a dry run warns and goes on as if there
     were none (as it does without the public key). A list without a signature stops any run.
     The verified list only gives the lowest `sequence`, the version to keep when a release is
     too new (below), the smoke test's baseline, and the releases to keep; nothing else in it is
     reused.
   - **The tools releases** (`scripts/tools/releases.sh`): every `tools-*` tag there is (a new
     sequence goes past all of them), and which of the previous list's repacks GitHub reports in
     a published release with their SHA-256, fully uploaded: a new list points at those instead
     of uploading the same 45 MB again.
   - **Fetch and verify** (`scripts/tools/upstream.ts`): the newest stable release of yt-dlp
     (`yt-dlp/yt-dlp`) and of Streamlink's builds (`streamlink/streamlink-appimage`,
     `streamlink/windows-builds`, which must be at the same version), or the tags `hold` names in
     `scripts/tools/tools.config.json`. Each release must be published, not a prerelease, and
     immutable, and exactly one asset must have each expected name. yt-dlp: `SHA2-256SUMS` must
     carry a good signature (`SHA2-256SUMS.sig`) from the key kept in
     `scripts/tools/yt-dlp-signing-key.asc` (upstream's `public.key`, fingerprint
     `AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581`, pinned in the config) and no bad one,
     and `yt-dlp_linux.zip` and `yt-dlp_win.zip` must match it and GitHub's asset digests.
     Streamlink: the x86_64 AppImage without FFmpeg and the portable zip must match GitHub's asset
     digests. Every file must also pass `gh release verify-asset`: GitHub's signed attestation of
     what an immutable release holds. (Streamlink's build repositories publish no
     build-provenance attestations for these files, so `gh attestation verify` has nothing to
     check.)
   - **Minimum age** (owner-tunable, `min_age_hours` in `tools.config.json`): a release younger
     than this isn't listed yet, and the version the published list names (else the pinned one)
     is listed again; the next run looks again. Defaults: **yt-dlp 0** (its checksums carry an
     independent GPG signature, and a quick fix is the point of this feature) and **Streamlink
     72** (nothing independent signs its builds; three days for a bad or hijacked release to be
     noticed upstream is its main defence). A run by hand may waive it once (`waive_min_age`).
   - **Repack Streamlink** (`scripts/tools/repack.sh`): the AppImage's squashfs read with
     `unsquashfs` from where its ELF runtime ends (a header that isn't a little-endian ELF64
     executable stops the run), which gives the same files as `--appimage-extract` (checked: the
     repacks of 8.6.3-1 are byte-identical either way); the portable build without its top folder
     and `ffmpeg\`. Deterministic zips; links that leave their folder, any link in the Windows
     build, and special files stop the run.
   - **Write the list** (`scripts/tools/list.ts`): every target's URL, size and SHA-256 from what
     this run verified, each repack named with the start of its hash
     (`streamlink-<version>-<target>-<sha256[:12]>.zip`) so no published file is ever replaced,
     and the app's own checks (URL prefixes, sizes, archive file counts and unpacked size,
     `.exe` names, versions, the sequence bound) or the run stops. A list that offers nothing new
     isn't published. The job's outputs carry the SHA-256 of `tools.json` and of every file it
     names, the list's `sequence` and `tag`, the releases to `keep` and `delete`, and how long
     the newest unlisted release has been out; the
     list is also signed with a throwaway key, and kept as the run's `tools` artifact. The
     scripts' own tests run here first (they need minisign, gpg and squashfs-tools).
2. **smoke** is the only job that runs the downloaded programs, and it runs them only inside a
   container (`scripts/tools/contained.sh`), the new builds and the baseline alike:
   `node:24-bookworm-slim`, pinned by digest (the workflows' Node, which the smoke script needs;
   Debian's glibc and bash for yt-dlp's onedir build and Streamlink's tree, which brings its own
   Python), run as `nobody` with no capabilities and `no-new-privileges`, a read-only root and a
   private `/tmp`, its own process namespace (the runner's processes, and so its runtime token,
   aren't visible), no Docker socket, and none of the runner's variables, with an init process
   (`--init`) and a name unique to the run. The inputs and the scripts are mounted read-only; the
   only thing that leaves it is `results.json` in a folder of its own (whose parent it can't
   write), which the runner opens without following links or blocking, reads only if it is a
   regular file of at most 1 MiB, and parses as untrusted data (`scripts/tools/smoke-result.ts`:
   anything else is broken, said in fixed words, with nothing of the file quoted). Everything a
   container prints goes to the log between `::stop-commands::` markers whose token only the
   runner knows, so none of it is taken as a workflow command, and table cells lose every control
   character. The network stays on, as a bridge network of its own
   (`scripts/tools/smoke-network.sh`): `iptables` rules drop its traffic to the cloud's metadata
   address (169.254.169.254), to the Azure host address (168.63.129.16, except DNS) and to the
   runner itself. Before the run, `scripts/tools/isolation-probe.sh` asserts all this from inside
   the container (the exact set of mounts, only `/out` and the private `/tmp` writable, those
   addresses unreachable, the internet reachable) and prints it in the summary. A run that
   outlasts 35 minutes is stopped (`timeout -k`), a later step kills the containers whatever
   happened, and the result step still reads what was written. Each tool is killed outright
   (SIGKILL) at its own timeout. The job itself has no token (`permissions: {}`), no stored
   credentials and no dependency cache.

   The checks (`scripts/tools/smoke.ts`), on the Linux builds: `yt-dlp -J` on each video in the
   config through the fast `visionos` client and through the default clients with the pinned
   QuickJS-NG, as the app resolves, and `streamlink --json` on each channel, at most 60 s each.
   The same checks run on a **baseline**, the builds the published list names (else the pinned
   ones). Each check is **pass**; **inconclusive** (YouTube's "Sign in to confirm you're not a
   bot", "Video unavailable", "This video is unavailable" or "This content isn't available";
   Twitch's "No playable streams found", an offline channel; or a failure the baseline shares,
   which is the runner's network); or **broken** (anything else: extraction, signature or
   challenge errors, crashes, timeouts; and a check the new build fails twice while the baseline
   passes it, a regression). The result is **pass** with at least one pass per yt-dlp client and
   for Streamlink and nothing broken, **broken** if anything is (the job fails), else
   **inconclusive**: nothing is published and the run doesn't fail; the next run tries again.
   Results are written after each check, so a run cut short still shows what it found. **When
   it stalls:** an inconclusive publishing run that had a new list to publish fails with an error
   once a release not yet listed has been listable (past its `min_age_hours`; a held tool never
   counts) for longer than `stall_hours` (48 by default, in `tools.config.json`), so the owner
   hears that updates have stopped; a dry run only warns.

   **The smoke test checks that a build works; it is not a security control.** A malicious build
   could fake a pass. The security controls are the upstream signature and digest checks, the
   minimum age, the tools list's own key, and keeping the smoke job's programs contained.

   **YouTube blocks GitHub's runners by IP:** in the runs made while setting this up, one heavily
   watched video (`dQw4w9WgXcQ`) resolved through both clients every time and every other video
   met the bot check or "unavailable", so a run passes on that one video; on 2026-12-06 even that
   one failed for both builds ("Requested format is not available"), an inconclusive run, since
   the baseline failed the same way. The channels are 24/7
   ones, an organisation's first (RiffTrax), tried in order. A run by hand with **smoke: skip**
   publishes without the smoke test, for when the services refuse the runners for days; never
   when a tool is broken.
3. **artifact** checks the `tools` artifact against verify's outputs on every run
   (`scripts/tools/check-artifact.sh`; job outputs can't be changed by a later job, an artifact
   could): the list's SHA-256 and sequence, every repack's SHA-256, that the list names exactly
   the files verify checked, that its repacks in the new release are exactly the artifact's and
   any other is in a release it keeps, and that the artifact holds nothing else.
4. **publish**, only on master with `GHOST_TV_TOOLS_PUBLISH` set to `true` and the smoke test
   passed (or skipped by hand), checks out only `scripts/tools` and runs the same check on the
   artifact. Then it signs with the tools list key from the `tools` environment (only on
   `refs/heads/master`), checks the signature against `GHOST_TV_TOOLS_PUBKEY`, and, in this order:
   1. **The release** (`scripts/tools/publish.sh`): creates `tools-<sequence>` as a **draft**
      (prerelease, "latest" off, tag on the run's commit), or reuses the draft a failed attempt
      left; uploads the repacks it introduces, `tools.json.minisig` and `tools.json` (an asset of
      the same name is kept only if GitHub reports its SHA-256 and a finished upload, others are
      deleted and uploaded again, assets of no file here are deleted); reads every digest back;
      only then **publishes** it. It then checks it is published, a prerelease, every digest,
      and that the latest release isn't a tools one, and logs whether it is immutable (the
      repository setting itself needs admin access, so with the workflow's token it reads the
      release's own `immutable` flag; where the setting is readable and on, a mutable release
      fails the run). A release already published by an earlier attempt of the same run is only
      checked, never changed.
   2. **The pointer** (`scripts/tools/pointer.sh`): one commit setting `latest` on the
      `tools-list` branch to the sequence, pushed without force to `refs/heads/tools-list` only
      (the branch is created, with no history, the first time). A pointer already at or past it
      is left alone; a refused push fails the run with what to do.
   3. **Old releases** (`scripts/tools/prune.sh`), only with a verified previous list: the
      published `tools-*` releases verify listed to delete, with their tags, and drafts of
      `tools-*` releases not kept. Kept: the new list's release, the previous list's, and every
      release either list points into.

Pull requests that change `scripts/tools/` or the workflow run it as a dry run.

**The releases and the pointer.** Each published list is a release `tools-<sequence>`: a
prerelease, never latest, holding `tools.json`, its signature and the repacks it introduced, and
nothing changes it once published, so the repository can turn on immutable releases. The only
thing that moves is the pointer, `latest` on the `tools-list` branch, whose history is one commit
per published list. The Releases page shows **one prerelease per changed list** (a new yt-dlp or
Streamlink version, or a rollback; four runs a day publish only when something changed), and at
most a few at a time: everything but the current and previous lists' releases and the ones they
point into is deleted after each publish. A deleted release's tag can't be used again once
immutable releases are on; sequences never repeat, so that's fine.

**Other workflows ignore them:** `release.yml` runs only on tags `v*.*.*`; release-please parses
only tags with a `x.y.z` version (`tools-1796472000` doesn't parse, and is skipped) and its
release search stays within depth because old tools releases are deleted; `site.yml` and the
site's `release.json` come from the app release's own `stable.json`; the app feed reads
`releases/latest`, which a prerelease never is (publish checks it); no workflow runs on release
events or on pushes to `tools-list`.

**When a run fails**, nothing an install reads changes until the pointer moves, and that is last:

| Where it stopped | What is left | What the next run does |
| --- | --- | --- |
| verify, smoke, artifact, or signing | nothing | publishes normally |
| creating the draft or uploading | a draft `tools-N` | Re-run failed jobs: reuses the draft and fixes its files. A new run (a new sequence): publishes `tools-M`; the draft is deleted with old releases |
| a digest didn't read back | the draft, never published | the same |
| after publishing, before the pointer | `tools-N` published, nothing points at it | Re-run failed jobs: checks the release is exactly its files, then moves the pointer. A new run doesn't adopt it: it publishes `tools-M` past it, and deletes `tools-N` with old releases (it's neither list's) |
| the pointer push (refused, or the branch moved) | `tools-N` published | the same; fix the cause the error names (a ruleset on `tools-list`, the token's permissions) |
| deleting old releases | everything published; a few old releases | the next publish deletes them |

**What an install sees meanwhile:** the pointer at the old sequence (it keeps its versions), or,
for a few minutes after a publish, a pointer ahead of what GitHub serves (the app retries in 15
minutes without showing an error the first time).

**Rolling back a tool** is a new list with a higher sequence, never moving the pointer back
(installs ignore a pointer below the list they took): set `hold` (below) and let the next run publish, or run the
workflow by hand.

**Protecting `tools-list`:** the repository's ruleset covers only the default branch, so it doesn't
apply to `tools-list` and doesn't block the workflow. A ruleset on `tools-list` with **Restrict
deletions** and **Block force pushes** is safe to add: the workflow only fast-forwards. Don't use
**Restrict updates** or **Require a pull request**: they block the workflow's own push. The
pointer needs no more than that: it isn't trusted. Someone who can push to it, without the tools
key, can point it at an older sequence (ignored by installs that took a newer one), at one that
doesn't exist (an error, retried with backoff) or leave it where it is (installs keep their
versions); never to anything unsigned, and never below the list an install accepted. An install
that never took the current list (a fresh one, or one that was offline) can be pointed at the
previous one, which is signed and still kept, and may carry a `"rollback": true` entry; only
the two kept lists are there to choose from.

**Turning it on** (nothing is published until then), in this order:

1. Make the [tools list keys](#tools-list-keys) and set the repository **variables**
   `GHOST_TV_TOOLS_PUBKEY` and `GHOST_TV_TOOLS_PUBKEY_SPARE` (the `RW…` lines). Releases build
   them into the app; installs from a release built without them never update tools. Ship a
   release with them before publishing a list.
2. Settings › Environments › New environment **`tools`**: deployment branches "Selected branches
   and tags" with `master` only; environment secrets **`TOOLS_MINISIGN_SECRET_KEY`** (the whole
   `ghost-tv-tools.key` file) and **`TOOLS_MINISIGN_PASSWORD`** (its passphrase). Put them **only**
   in this environment, never as repository secrets: a repository secret of the same name can be
   read by a workflow on any branch. Never the release key: the release environment keeps its own.
3. Protect `master` (Settings › Rules: require pull requests, no force-pushes): anyone who can
   push there can change this workflow and so use the tools key.
4. Turn on **immutable releases**: Settings › General › Releases › "Enable release immutability".
   It applies to releases published from then on (app and tools alike); both workflows publish a
   complete draft. One consequence for the app's release workflow: its `publish` job can't be
   re-run once the release is published (it uploads with `--clobber`, which an immutable release
   refuses); `site` and `sentry` can be re-run on their own.
5. Repository variable **`GHOST_TV_TOOLS_PUBLISH`** = `true` (anything else, or unset, keeps
   every run a dry run).
6. Run Actions › Tools › Run workflow on master once. Check the run's summary (the release
   `tools-<sequence>` published, immutable, the pointer moved), the Releases page (a prerelease,
   not latest), and `https://raw.githubusercontent.com/quiet-ghost/ghost-tv/tools-list/latest`.
   **The first run may need `smoke: skip`:** when YouTube blocks the runner, every smoke run is
   inconclusive and nothing is ever published. Skipping it once is acceptable after checking the
   run's verify job: the builds are verified against their projects' signatures and digests
   either way (the smoke test isn't a security control), the minimum age still applies, and the
   next scheduled runs smoke-test what follows.
7. Optionally, a ruleset for `tools-list` (Settings › Rules › New branch ruleset, target
   `tools-list`): Restrict deletions, Block force pushes; nothing else (above).

**What a leaked key allows:** the tools key signs only the tools list, and the app takes from a
list only yt-dlp from `github.com/yt-dlp/yt-dlp`'s releases and Streamlink from this repository's
`tools-<sequence>` releases. A leaked tools key lets someone move installs to any yt-dlp release that exists
(an old, vulnerable one), and, with write access to this repository's releases as well, to a
Streamlink build of their own. It can't update the app (the feed has its own keys), and installs
always start from the versions they ship. A leaked update key can't sign a tools list.

**Rotating to the spare** (the current tools key leaked, or was lost): make a new pair to become
the next spare; put the spare's secret key and passphrase in the `tools` environment as
`TOOLS_MINISIGN_SECRET_KEY` and `TOOLS_MINISIGN_PASSWORD`, and set `GHOST_TV_TOOLS_PUBKEY` to the
spare's public key and `GHOST_TV_TOOLS_PUBKEY_SPARE` to the new pair's. Installs already trust the
spare, so lists signed with it work at once; the next release builds in the new pair, and lists
signed with the old key are refused from then on.

**A bad upstream release:** set `hold` in `scripts/tools/tools.config.json` to the last good tag
(`"hold": { "yt-dlp": "2026.11.23" }`) and merge it: the next run lists that version with
`"rollback": true`, which moves every install back (the shipped copy if it's the same version).
Remove the hold once upstream has a fixed release; the next list moves installs on.
## Sentry

Release builds ship without their debug info, and the worker as a bundle, so a crash report from
a release names addresses and `main.js` positions. Each release uploads what turns them back into
functions and source lines, as the Sentry release `ghost-tv@X.Y.Z`, the name the app and the
worker report (`release()` in `apps/desktop/src/telemetry/mod.rs`, which passes it to the worker):

| What | Made by | Goes to |
| --- | --- | --- |
| `ghost-tv.debug`, the app's DWARF line tables and symbols | `build-app.sh` (`objcopy --only-keep-debug`); the shipped binary keeps a build ID, which is the debug ID Sentry matches | `SENTRY_PROJECT_APP` |
| `ghost-tv.src.zip`, the Rust sources that debug info names (ghost-tv's and the crates'; not std's) | `build-app.sh` (`sentry-cli debug-files bundle-sources`, where the sources are) | `SENTRY_PROJECT_APP`, as the same debug ID's sources |
| `worker-sourcemaps/`, the worker's `dist/*.js` and their maps with the sources inlined | `build.sh` (`sentry-cli sourcemaps inject` gives each file and its map a debug ID before the worker is copied into the AppImage), then `scripts/release/sourcemaps.ts` | `SENTRY_PROJECT_WORKER`, with the release |
| `ghost_tv.pdb`, the Windows app's line tables and symbols | `build.ts` (Cargo's PDB, `debug = "line-tables-only"`); the shipped `ghost-tv.exe` names only `ghost_tv.pdb` and its GUID and age, the debug ID Sentry matches (`/PDBALTPATH:%_PDB%`) | `SENTRY_PROJECT_APP` |
| `ghost-tv.exe`, the very exe in the published zip (and the setup) | taken out of the zip by the `sentry` job; it carries the unwind tables Sentry uses to walk a native stack (x64 PE files do, PDBs don't), and its code ID lets Sentry find the PDB | `SENTRY_PROJECT_APP` |
| `ghost_tv.src.zip`, the sources that PDB names (ghost-tv's and the crates'; not std's) | `build.ts` (`sentry-cli debug-files bundle-sources`, on the Windows runner where the sources are) | `SENTRY_PROJECT_APP`, as the same debug ID's sources |

The worker's files are matched by debug ID, not by path, so it doesn't matter where the AppImage
is mounted (`/tmp/.mount_…`). That's why a release build runs the worker without
`--enable-source-maps`: Node's mapping would hide the debug IDs from Sentry. The shipped maps
leave the sources out (the worker needs only positions); the uploaded ones have them, so Sentry
shows the code around each frame. Our sources are public anyway, and the packages' are on npm.

Sentry can only match a native frame to these files through the event's list of loaded images
(`debug_meta.images`: a binary's name, load address, code ID and debug ID); without one no
uploaded file would ever be used, on Linux or Windows. The app lists exactly one image, its own,
named by file name alone (`ghost-tv.exe`, `ghost-tv`, and `ghost_tv.pdb` as its debug file), so
a report names neither the folder it runs from nor other software loaded into it
(`apps/desktop/src/telemetry/images.rs`). Frames in system and other libraries stay addresses.
It doesn't use the SDK's `debug-images` integration, which reads every loaded module at each
start: the app reads the list (`sentry-debug-images`) once reports are on, on a thread of its
own under `catch_unwind`, picks the entry whose path is the running program's
(`std::env::current_exe()`; in an AppImage that's the mounted `usr/bin/ghost-tv`, which `AppRun`
starts), and adds it to events in `before_send`. A report sent before that, or if the reading
fails, goes without it. Frames carry no module paths of their own: the backtrace integration's
`package` is the crate's name, and a release binary has no debug info to give frames a source
path on the user's PC.

Only `ghost-tv.exe` reports among the Windows programs. The setup and `ghost-tv-uninstall.exe`
(`apps/setup`) have no Sentry client; `ghost-tv-pack.exe` never ships; yt-dlp, Streamlink and
QuickJS-NG are other projects' builds; the libmpv and FFmpeg DLLs report nothing themselves, and a
frame inside them stays an address (their debug info isn't uploaded). The worker reports, as
below.

The Windows worker is compiled (`npm run build:exe`) and none of this applies to it: Bun maps its
stack traces itself, from the source map built into the executable, so its reports already name
`src/*.ts` and the packages' dist files, with lines and columns, and need no upload. They have no
code around the frames: the executable carries no sources, and it runs in its own folder so
Sentry's context lines never read a file of the same relative name elsewhere.

The `sentry` job does it after the release is published: `releases new` (both projects),
`releases set-commits --auto` (needs the repository in Sentry's GitHub integration; without it,
a warning and no commits), `debug-files upload` (Linux's files, then Windows', with `--require-all`
on the Windows debug ID), `sourcemaps upload`, `releases finalize`. It needs the `release`
environment's `SENTRY_AUTH_TOKEN` and the variables `SENTRY_ORG`,
`SENTRY_PROJECT_APP` and `SENTRY_PROJECT_WORKER` ([What the owner sets up](#what-the-owner-sets-up));
without any of them it warns and skips, and the release stays published. Rerun the job once
they're set. Every run checks the files before anything could be uploaded, and test and dry runs
upload nothing ("nothing uploaded for a dry-run run" in the job summary):

- Linux: a usable debug file, its sources' debug ID, matching debug IDs in each worker file and its
  map; `smoke.sh` checks the shipped worker's debug IDs too.
- Windows: the `windows` and `debug-windows` artifacts are what the build made (their digests,
  through the job outputs as every artifact); the setup carries the published zip byte for byte
  (`scripts/windows/payload.ts`); neither, nor the release's Windows files, holds a `.pdb` or a
  source bundle; `ghost_tv.pdb`, the `ghost-tv.exe` taken from the zip and `ghost_tv.src.zip`
  are usable (`debug`, `unwind`, `sources`) and share one debug ID; and that ID is the one the
  shipped app reported for itself in `smoke-windows`.

`smoke-windows` gets that ID from a real report: `scripts/windows/report-check.ts` unpacks the
zip into an empty profile, turns reports on in its `settings.json`, points `SENTRY_DSN_APP` at a
loopback stand-in and starts `ghost-tv.exe` with a stand-in worker that ends at once, which the app
reports. Its `settings.json` also turns off update checks and tool updates, so the check never
reaches the network, even in a release run (a dry run's build has both off anyway). The event must
list exactly one image, named `ghost-tv.exe`, with the exe's own debug ID, code ID and PDB name
(`ghost_tv.pdb`, no build path), a non-zero load address, and the exe's `SizeOfImage` as its size:
the range Sentry places a frame's address in. (The SDK on its own sends the module's base with a
size counted from the first code section, which leaves the code's last 4 KB outside; the app sends
`SizeOfImage`, the tail of the code ID, instead.) Nothing the app sent, in any envelope item, may
name the temporary profile, the runner's user, a drive-letter or network-share path, a `file:`
URL or a URL-encoded drive path. Nothing goes to Sentry. That a real frame's address falls inside
that range and symbolicates is shown only by the check after the first release (below, step 4):
the event caught here has no stack.

`sentry-cli` runs on the build machines beside what ships, and every run is guarded: `build.ts`
and `build-app.sh` take the digests of the files already built before `bundle-sources` and stop
if it changed any; `build.sh` does the same around `sourcemaps inject` for the app, its
libraries, the AppDir so far, the runtime, the downloads and every tracked file. What stays
unguarded is the one thing that call must change: the worker's `dist/*.js` and their maps, which
it rewrites to add the debug IDs and which then ship in the AppImage. Only the pin stands between a
bad `sentry-cli` and those files. (The Windows worker is compiled by Bun, and `sentry-cli` never
touches it.)

The pins, in `scripts/windows/pins.txt` and `scripts/appimage/pins.txt`, were checked against two
sources: the GitHub release's asset digests and the same version's npm packages
(`@sentry/cli-win32-x64`, `@sentry/cli-linux-x64`). To move them to another version:

1. Change the version and URL of `sentry-cli` in both files (the same version: the build and the
   upload must agree), and set their digests to `-`.
2. Print the new digests (`node scripts/windows/pins.ts --print-sha <dir> sentry-cli`,
   `scripts/appimage/fetch.sh --print-sha <dir> sentry-cli`) and compare each with the GitHub
   release's asset digest.
3. Compare the new binaries with the npm packages': download `@sentry/cli-win32-x64` and
   `@sentry/cli-linux-x64` of that version (`npm pack`), check each tarball against npm's
   `integrity` hash (`npm view <package>@<version> dist.integrity`), and check that
   `package/bin/sentry-cli.exe` and `package/bin/sentry-cli` have the digests from step 2.
4. Paste the digests only when all three agree, then run a dry run of the Release workflow.

`build.ts` refuses a source bundle holding a file from anywhere but this repository (and its
`target` folder), Cargo's registry and git checkouts, the Rust toolchain's debugger visualizers, and
the Visual C++ and Windows SDK headers. The Linux bundle has the same kinds of files (the
container's `/w`, its Cargo home, GCC's and glibc's headers). The paths in both name only CI
machines: `/w` in the Linux container, `D:\a\ghost-tv\ghost-tv` and the runner's own account
(`C:\Users\runneradmin\.cargo`, `.rustup`) on Windows, plus paths that some crates' prebuilt
objects carry from their maintainers' machines (`ring`'s); none from a person's PC, as only CI's
builds are uploaded.

**Checking a release's reports are readable** (after the first release with the token, as part of
the first release's smoke test on real machines):

1. In Sentry, *Releases › ghost-tv@X.Y.Z* lists both projects, and *Project settings › Debug
   Files* of `ghost-tv-app` shows `ghost-tv.debug` and its sources with the debug ID the run's
   Sentry job summary names. *Source Maps › Artifact Bundles* of `ghost-tv-worker` shows
   one bundle for the release.
2. In the AppImage, turn on Settings › General › "Send crash and error reports". Make a worker
   report: a YouTube request with the network off makes one (or any worker error that reaches
   Sentry). Its frames should name `src/*.ts` files with lines and the code around them. "Missing
   source map" or `main.js:<line>` positions mean the debug IDs didn't match: compare the event's
   *debug_meta* (Event JSON) with the artifact bundle's.
3. An app report (the first error event from the release, such as a stream that fails to play):
   frames should name `ghost_tv::…` functions with `.rs` files, lines and the code around them.
   Addresses only, with "missing debug file", mean the uploaded debug ID isn't the binary's:
   `readelf -n` on the AppImage's `usr/bin/ghost-tv` (`--appimage-extract`) shows its build ID.
4. On Windows: *Debug Files* of `ghost-tv-app` also lists `ghost_tv.pdb` (`debug`),
   `ghost-tv.exe` (`unwind`) and its sources under the Windows debug ID the job summary names.
   Turn on reports in the installed app and make an app report (a stream that fails to play). Its
   Event JSON's *debug_meta* lists one image, `ghost-tv.exe`, with that debug ID (an event sent in
   the first moments after reports are turned on may have none); a crash's frames name `ghost_tv::…` functions, `.rs` files and lines, with the code
   around them. A message-only error (most app reports) has no frames to show. "Missing debug
   file" for `ghost_tv.pdb` means the IDs differ: `sentry-cli debug-files check` on the installed
   `ghost-tv.exe` prints the debug ID it carries.

## Update signing keys

Two minisign key pairs: the **current** key signs every release, and the **spare** waits offline.
Both public keys are built into every release, so if the current secret key leaks, a release signed
with the spare can carry a new pair of keys to every install.

### Making them (once, on a trusted machine)

```sh
minisign -G -p ghost-tv-update.pub -s ghost-tv-update.key              # the current key
minisign -G -p ghost-tv-update-spare.pub -s ghost-tv-update-spare.key  # the spare
```

With minisign 2.0 or later add `-E` to each `-G`: the app reads only Ed25519 keys (`RW…`), not
2.0's default post-quantum ones.

Each asks for a passphrase that encrypts its secret key. Use a long, different one for each.

### Where they go

| What | Where |
| --- | --- |
| Current secret key (the whole `ghost-tv-update.key` file) | GitHub Actions secret `MINISIGN_SECRET_KEY` in the repository's `release` environment, which only runs for tags on `master` |
| Its passphrase | Secret `MINISIGN_PASSWORD` in the same environment |
| Spare secret key and its passphrase | **Offline only**: the owner's password manager, plus a paper copy. Never in GitHub, never on a build machine |
| Current public key (the `RW…` line of `ghost-tv-update.pub`) | GitHub Actions variable `GHOST_TV_UPDATE_PUBKEY` |
| Spare public key (the `RW…` line of `ghost-tv-update-spare.pub`) | GitHub Actions variable `GHOST_TV_UPDATE_PUBKEY_SPARE` |

Public keys aren't secret, so they're variables, not secrets. Keep a copy of both `.pub` files and
of the current secret key in the password manager as well, then delete the key files from the
machine they were made on.

The build reads the public keys at compile time from the environment variables of the same names
(the bare `RW…` line, or the whole `.pub` file). **A release build without them fails to compile**
(`apps/desktop/src/shell/update.rs`), unless `GHOST_TV_CHANNEL` is set, which marks a local
build that never updates (`scripts/dev --release` sets `GHOST_TV_CHANNEL=dev`). A build without
them carries placeholder keys whose secret keys never existed, so it can never install an update.

### If the current key leaks

1. Make a new pair (`minisign -G`) to become the next current key, and a new spare.
2. Sign the next release's `stable.json` with the **spare** secret key (offline), with the
   build carrying the new current and new spare public keys.
3. After that release, put the new current secret key in the `release` environment and the new
   public keys in the variables. Installs that took the rotation release trust only the new keys.

## Release mode

A shipped build is the viewer (`--no-default-features`) built in release mode without
`GHOST_TV_CHANNEL`, stable or dev channel alike. What it does differently from a development build,
and what keeps it so:

| What | In a shipped build | Kept so by |
| --- | --- | --- |
| Corner badge, Settings › About | the version (`v0.1.0`, `Version 0.1.0`), never a plain `dev` tag; a dev channel build shows `dev-34`, `Version 0.0.0-dev-34` and what changed | `channel_for`, `corner` and `version_label` tests |
| `--version` | `ghost-tv 0.1.0`, answered before anything else starts | `release-mode.sh` |
| Crash reports | off until Settings › General turns them on; nothing reaches Sentry before | `consent` test; `release-mode.sh` (a loopback DSN receives nothing) |
| Updater | checks the signed feed; off in debug, headless, smoke and channel builds; `GHOST_TV_UPDATE_FEED` ignored | at compile time: the override is read only under `cfg!(debug_assertions)` (`decide` and its test). `release-mode.ts` also starts a Windows build with only `GHOST_TV_UPDATE_FEED` set and expects it still running after 20 seconds with nothing at the loopback feed, which proves something only for a shipped build: a build with a channel has its updater off anyway, and the other release-mode starts set `GHOST_TV_SMOKE*`, which turns it off too |
| Tools updater | checks the signed tools list under the same rules, with its own built-in keys; `GHOST_TV_TOOLS_LIST` and `GHOST_TV_TOOLS_TEST_PUBKEY` ignored | `decide` and `tests_never_update_tools` tests |
| Scenes (`--scene`, `--list-scenes`), `GHOST_TV_SCENE_IMAGES`, `GHOST_TV_SCENE_DEMO` | none: no scenes, and no headless tooling (Rune's `tooling` feature is off) | `scenes_in` test; `release-mode.sh` |
| `GHOST_TV_SMOKE*` | ignored | `allowed` test (`smoke.rs`); `release-mode.sh` |
| `GHOST_TV_KEYRING=memory`, `GHOST_TV_THEME`, `GHOST_TV_APPEARANCE`, `GHOST_TV_ACCENT` | ignored: the OS keyring and the saved theme | `in_memory` test (ghost-kernel) |
| Twitch client id | the built-in one; `TWITCH_CLIENT_ID` still overrides it | `client_id_from` test (twitch-core) |
| Streamer tools | not compiled in: no Stream mode, tray, Settings row or service; `settings.json` keeps `streamer_tools` | `a_viewer_build_has_no_streamer_tools` (CI's viewer job); `release-mode.sh` (no `stream-legacy` in the binary) |
| YouTube worker | `GHOST_TV_WORKER` (`AppRun` sets it), else on Windows `ghost-tv-youtube-worker.exe` beside `ghost-tv.exe`, else `usr/lib/ghost-tv/youtube-worker/`; never the source tree | `installed` tests (`worker.rs`); `release-mode.sh` |
| Files | `ghost-tv/` under `$XDG_CONFIG_HOME`, `$XDG_STATE_HOME` and `$XDG_CACHE_HOME`, owner-only temporary files in `$XDG_RUNTIME_DIR`, an update's `<AppImage>.previous` | `release-mode.sh` (a start in an empty home) |
| Logs | errors and warnings only; `GHOST_TV_MPV_LOG` and `GHOST_TV_STREAMLINK_LOG` add the tools' logs when set | review |

`scripts/appimage/release-mode.sh <AppImage or binary> [version] [channel]` runs the checks that
work without a display: every run has an empty home and XDG folders, the debug-only variables set,
and a loopback server as the update feed and the Sentry DSNs. The release workflow runs it on the
AppImage; a dry run's build has a channel until the update keys are repository variables. Locally,
a shipped build with the placeholder keys:

```sh
GHOST_TV_UPDATE_PUBKEY=RWTwIshkJQ0TQTFHoJEi4rZgV+OLPWj632jgYecawfTZ3SXgvoS1/BOw \
GHOST_TV_UPDATE_PUBKEY_SPARE=RWR644rk/BhYCC6xe3k2aReXEsdPhjGcgXQIih+JI7ttxOJFBTZHtUp4 \
  cargo build --release --locked -p ghost-tv --no-default-features
scripts/appimage/release-mode.sh target/release/ghost-tv 0.1.0
```

## What the owner sets up

Once, in the repository's settings on GitHub:

1. **Settings › General › Pull Requests:** allow **squash merging** and turn off merge commits, so
   each pull request's title is its one commit on master.
2. **Settings › Actions › General › Workflow permissions:** turn on **"Allow GitHub Actions to
   create and approve pull requests"**, or release-please can't open its pull request.
3. **Settings › Environments › New environment `release`:**
   - *Deployment branches and tags:* "Selected branches and tags", with the tag rule `v*`, so only
     tag runs can use its secrets. (Add yourself as a required reviewer if each release should
     wait for your approval before it signs and publishes.)
   - *Environment secrets:*

     | Secret | What |
     | --- | --- |
     | `MINISIGN_SECRET_KEY` | the whole current secret key file (`ghost-tv-update.key`, both lines) |
     | `MINISIGN_PASSWORD` | its passphrase |
     | `SENTRY_AUTH_TOKEN` | a Sentry organization auth token (Settings › Auth Tokens; its `org:ci` scope covers releases and debug files) |

4. **Settings › Secrets and variables › Actions › Variables** (repository variables, so dry runs
   build the same app):

   | Variable | What |
   | --- | --- |
   | `GHOST_TV_UPDATE_PUBKEY` | the current public key, the `RW…` line of `ghost-tv-update.pub`; the Site workflow also checks the release's feed with it |
   | `GHOST_TV_UPDATE_PUBKEY_SPARE` | the spare's public key, the `RW…` line of `ghost-tv-update-spare.pub`; the Site workflow accepts a feed signed with it too, as the app does |
   | `GHOST_TV_TOOLS_PUBKEY` | the tools list's current public key, the `RW…` line of `ghost-tv-tools.pub` ([Tools list keys](#tools-list-keys)); a release run stops without it (as without the update keys), since a release built without it would never update yt-dlp and Streamlink |
   | `GHOST_TV_TOOLS_PUBKEY_SPARE` | the tools list's spare public key, from `ghost-tv-tools-spare.pub`; a release run stops without it too |
   | `GHOST_TV_SENTRY_DSN_APP` | the DSN of the Sentry project `ghost-tv-app` (DEV-854) |
   | `GHOST_TV_SENTRY_DSN_WORKER` | the DSN of `ghost-tv-worker` |
   | `SENTRY_ORG` | the Sentry organization's slug |
   | `SENTRY_PROJECT_APP` | `ghost-tv-app` (where the Rust debug info goes) |
   | `SENTRY_PROJECT_WORKER` | `ghost-tv-worker` (where the worker's source maps go) |

   A release run stops in Plan, before either build starts, if a `GHOST_TV_*` variable above is
   missing (a release build can't compile without the update keys, DEV-824); without `SENTRY_AUTH_TOKEN` or the `SENTRY_*`
   variables it publishes and warns that nothing went to Sentry.

The release needs no way past master's ruleset: nothing in it pushes to master (the site's
downloads are made when it deploys).

The keys themselves: [Update signing keys](#update-signing-keys). The tools list's own switch
(the `tools` environment and `GHOST_TV_TOOLS_PUBLISH`): [The Tools workflow](#the-tools-workflow).

## Windows

A per-user install, with no administrator and no UAC prompt, in `%LOCALAPPDATA%\Programs\ghost-tv`:
the folder the updater swaps (`crates/ghost-update/src/folder/`). Unsigned for 0.1.0, so
SmartScreen warns on first run; the download page says so (DEV-835/DEV-850 decide signing).

**The setup** is `ghost-tv-X.Y.Z-windows-x86_64-setup.exe`: `apps/setup`'s `ghost-tv-setup` with the
update zip appended and its SHA-256 in a trailer (`apps/setup/src/payload.rs`). It checks that
digest before it writes anything. The digest catches a damaged download, not tampering: it sits in
the same unsigned file. A setup whose payload is missing, cut short, added to or changed refuses to
run (exit 4) and never falls back to uninstalling: only `ghost-tv-uninstall.exe`, by its name, or
`--uninstall` uninstalls (`apps/setup/src/cli.rs`).

It installs only into a folder that doesn't exist yet, an empty folder, or a ghost-tv install,
which it recognises by its marker file `.ghost-tv-install` (the update zip carries it): its first
line is `dev.quietghost.ghost_tv`, then the folder's top-level entries as packed (`ghost-tv-pack
mark`). Any other folder, a drive or share root, a link, and any folder that is or holds the
profile, an app-data root, Desktop, Documents, Downloads, Pictures, Music, Videos, OneDrive, Public,
ProgramData, the temp folder, Windows, Program Files or the app's data folders (Windows' known
folders, resolved: `..`, short names and links can't hide one; `apps/setup/src/paths.rs`) is
refused with nothing changed.

**The install folder belongs to ghost-tv**: an upgrade, an update and an uninstall replace or remove
it whole. Before an upgrade or an uninstall, the setup and the uninstaller look for top-level
entries the marker doesn't list (for a marker without a listing, from builds before it: entries
not in the current layout). The app adds none at the top while it runs; Streamlink's
`__pycache__` is under `tools\`. With such entries a silent run changes nothing and exits 8; an
interactive one names them (the first five, then how many more) and asks whether to remove
everything in the folder, defaulting to No (exit 5). An in-app update doesn't ask and doesn't swap:
it says the folder holds files ghost-tv didn't install, names them, and points to the setup
(below). It unpacks beside the install (`.ghost-tv.setup-<pid>-0`) and swaps
the folder in with the updater's own code, so an upgrade never leaves a half-written install;
staging folders a crashed setup left are removed by the next one. Then it writes the Start menu
shortcut and the uninstall entry. Its message boxes ask to install, say when ghost-tv is running
(Retry), and offer to open it. No desktop shortcut.

| Written | Where |
| --- | --- |
| The app | `%LOCALAPPDATA%\Programs\ghost-tv\` (below) |
| Start menu | `ghost-tv.lnk` in the user's Start menu Programs folder, starting `ghost-tv.exe` in the profile folder (so nothing holds the install open against an update), with `ghost-tv.ico`. No AppUserModelID: the app sets none, so Windows groups its window by the exe's path, which the shortcut starts |
| Apps & features | `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\dev.quietghost.ghost_tv`: name, version, publisher (`quietghost`), icon, install location, install date, `UninstallString` and `QuietUninstallString` (`ghost-tv-uninstall.exe --uninstall [--silent]`), estimated size, `NoModify`, `NoRepair` |

The setup and the uninstaller write nothing outside the profile and nothing under `HKLM`; the
smoke test runs them with a standard user's rights, so a write outside would fail it. The app's own
data is elsewhere (`%APPDATA%\ghost-tv`, `%LOCALAPPDATA%\ghost-tv`, its three Credential Manager
entries), and the uninstaller removes it only when asked.

Both programs carry the app icon and a manifest (`crates/win-res`, written at build time without
`rc.exe`): `asInvoker` (no elevation prompt, and no installer guessing for a program named
"setup"), the Windows versions they support (7 to 11), per-monitor DPI awareness (`PerMonitorV2`)
and long paths; the setup's adds Common Controls 6 for its message boxes. A release `ghost-tv.exe`
is a Windows-subsystem program (no console window). For `--version` only it attaches to the
terminal it was started from, prints and detaches (`ghost_sys::print_to_terminal`), so the version
shows in `cmd` or PowerShell. A normal start never attaches: a process attached to a console gets
its Ctrl+C and close events, which would end the app without its shutdown when the terminal closes.
Its other messages don't reach a terminal.

**The install folder** (`apps/setup/src/layout.rs` is the list; `ghost-tv-pack check` checks it):

| File | From |
| --- | --- |
| `.ghost-tv-install` | the marker that makes the folder a ghost-tv install (`ghost-tv-pack mark`) |
| `ghost-tv.exe` | the viewer (`--no-default-features`), release, with the same `GHOST_TV_*` settings as the AppImage; its icon and manifest built in; its PDB (line tables) and the sources it names go to the `debug-windows` artifact and from there to Sentry ([Sentry](#sentry)), never into the install |
| `ghost-tv-uninstall.exe` | `ghost-tv-setup` without a payload: the uninstaller |
| `ghost-tv-youtube-worker.exe` | the compiled worker (`npm ci && npm run build:exe`, its Bun checked against pins as below, then `exe-smoke.ts`) |
| `libmpv-2.dll`, `av*.dll`, `sw*.dll` | runtime.yml's `runtime-windows-x64` package (`bin/`), LGPL, beside the exe under their own names so they can be replaced |
| `vcruntime140.dll` | the Visual C++ runtime the exe imports (Rust's MSVC build; mpv-surface needs the shared C runtime), from Visual Studio's redistributable folder, 14.40 or newer; its version is in the job summary and the install's notices. Release mode checks that the running app loads this copy, not System32's |
| `ghost-tv.ico` | `assets/ghost-tv.ico`, for the shortcut and Apps & features |
| `LICENSE`, `THIRD_PARTY_NOTICES.md` | Settings › About reads the notices beside the exe |
| `bun\LICENSE.md` | Bun's licence at the pinned version, for the runtime in the worker |
| `licenses\runtime\`, `licenses\quickjs-ng\LICENSE` | the runtime's licences and `manifest.json`; QuickJS-NG's |
| `tools\yt-dlp\` | yt-dlp's onedir build (`yt-dlp_win.zip`: `yt-dlp.exe`, `_internal\`) |
| `tools\streamlink\` | Streamlink's portable zip (`bin\streamlink.exe`, `Python\`, `pkgs\`) without its `ffmpeg\` |
| `tools\qjs.exe` | QuickJS-NG |
| `tools\versions.txt` | `<tool> <version>` per shipped tool (`yt-dlp`, `streamlink`, `qjs`), LF, written by `build.ts` from `scripts/windows/pins.txt`: what a tool update is compared against |

`build.ts` reads the imports of every `.exe`, `.dll` and `.pyd` in the folder
(`scripts/windows/dll-scan.ts`, tested): each must be beside it; or beside a binary loaded together
with it in the same tool (Windows loads a DLL once per process, so Streamlink's `libcrypto-3.dll`,
which `_ssl.pyd` loads after `python315.dll`, gets the `vcruntime140.dll` Streamlink ships beside
`python315.dll`, and a `.pyd` Python loads by name, such as pycryptodome's, counts as loaded with
the tool's `python3xx.dll`); an API set (`api-ms-win-*`, `ext-ms-*`); or in the list of DLLs every Windows 10
edition has (`scripts/windows/system-dlls.ts`; Media Foundation, `evr` and `dxcore` are left out,
since N editions or older builds lack them). Anything else fails the build. The app's own
`vcruntime140.dll` is added beside `ghost-tv.exe`; the tools bring theirs (yt-dlp's and
Streamlink's Python). An import scan can't see DLLs loaded by name at run time (`LoadLibrary`,
Python's extension modules as they're imported, GPU drivers), only what each shipped one imports;
the smoke test loads Streamlink's `ssl` and release mode starts the app to cover the main ones.

The tools are where `ghost_sys::tools` looks: `tools\` beside the executable. Each download is
pinned with its SHA-256 in `scripts/windows/pins.txt` (how to update one is at its top), as is
Mesa, for the build's player check; yt-dlp stays at the AppImage's version, whose source the
release attaches.

**The update zip** `ghost-tv-X.Y.Z-windows-x86_64.zip` is that folder's contents, `ghost-tv.exe` at
its top, entries `a/b` with no links, in a fixed order with fixed timestamps
(`apps/setup/src/archive.rs`). The setup carries the same bytes. The install may gain files the
zip doesn't have: Streamlink's Python writes `__pycache__\` under `tools\streamlink\pkgs\` the first
time it runs (the folder is the user's); an update replaces the folder whole, so they go with it.
A test unpacks it with the updater's `Folder::stage`/`apply` (`archive.rs`), and the smoke test does
the same against the real install (`ghost-tv-pack stage`). The unpacker refuses more than 100,000
entries or 4 GiB unpacked, absolute names, `.` and `..` parts, links, names Windows can't hold
(device names, a trailing dot or space, `:` for a drive or a stream), and two entries that differ
only in case.

**Command line** (exit codes: 0 done, 1 failed with the install as it was, 2 bad arguments,
3 ghost-tv is running, 4 the setup file is damaged, 5 cancelled, 6 uninstalled with files left,
7 failed with the install possibly incomplete: run the setup again, 8 the install folder holds files
that aren't ghost-tv's and a silent run changed nothing):

```text
ghost-tv-X.Y.Z-windows-x86_64-setup.exe [--silent | /S] [--launch] [--dir <folder>] [--log <file>]
ghost-tv-uninstall.exe [--silent | /S] [--remove-data] [--dir <folder>] [--log <file>]
ghost-tv-X.Y.Z-windows-x86_64-setup.exe --uninstall [...]     the default install, or --dir
```

`--dir` must be a plain full path below a drive or share (`C:\…` or `\\server\share\…`), with no
`.` or `..` part, no part ending in a dot or a space, and no device name (`NUL`, `COM1`, `CONIN$`…)
as a part; anything else is refused before it's used. `--test-dialogs <seconds>` is for CI only and
stays out of the usage text: each message box waits that long and takes the answer Enter gives
(`apps/setup/src/question.rs`: install; keep the data; No to removing files that aren't ghost-tv's;
open the app; Cancel while ghost-tv runs), so the interactive path runs unattended. The two questions
that delete what can't be had back (the data and sign-ins, files that aren't ghost-tv's) show a
warning and answer No to Enter.

A running ghost-tv (any program running from the install folder: the app, its worker, a tool) stops
both with exit 3 and nothing changed; the window asks to close it and Retry. `--remove-data` (or
Yes to the uninstaller's question) also deletes `%APPDATA%\ghost-tv`, `%LOCALAPPDATA%\ghost-tv` and
the Credential Manager entries `ghost-tv.youtube-session`, `ghost-tv.twitch-session`,
`ghost-tv.twitch-web-session` and their `.part-*` entries, and nothing else. The uninstaller
removes only a folder with the marker, and its confirmation says the folder and everything in it
go. Beside the folder it removes only the working entries the setup and the updater make there
(`.<folder>.staged`, `.updates`, `.update.json`, `.update-note.json`, their `.tmp` copies, `.old-<pid>`,
`.failed-<pid>`, `.probe-<pid>`, `.setup-<pid>-<n>`, `.setup-old-<pid>-<n>`, `.uninstall-<pid>-<n>`,
`.uninstaller-<pid>-<n>.exe`; `place::working`), never another file whose name starts the same. It
moves itself beside the folder before deleting it (Windows can rename a running program, not delete
it); after its last message box it starts a hidden `cmd` (System32's) that deletes that copy within
about 30 seconds of its exit, and the next setup removes any copy that stayed. Antivirus software
may flag that hidden `cmd` deleting an `.exe` that just ran; that's all it does, and a copy left in
`Programs` (`.ghost-tv.uninstaller-<pid>-<n>.exe`) is harmless and removed by the next install. Relaunching a copy from the temp folder was the alternative;
it was left out because the silent uninstall then ends before the work does, so its exit code (CI,
Apps & features' quiet uninstall, the updater's fallback) would say nothing.

### How a Windows update is applied

Windows won't replace a running program's files, so the install folder is swapped whole after
the app exits (`crates/ghost-update/src/folder/`). With the install at `<parent>\<folder>`:

1. **Which copies update themselves.** One the setup made (its folder holds the marker, with
   nothing at its top the marker doesn't list), inside this user's own profile folder, which this
   user can write. "Inside the profile" is decided by the file system: the profile is Windows'
   `FOLDERID_Profile` known folder (never `%USERPROFILE%`), both it and the install are resolved
   (links, junctions and short names followed), the install must be strictly inside, and no folder
   from the profile down to the install may be a link or a junction, as named or as resolved. The
   default `%LOCALAPPDATA%\Programs\ghost-tv` qualifies, as does a `--dir` folder inside the profile.
   Outside it, other users may be able to create folders beside the install (in a folder like
   `D:\Shared`), and the update works in folders beside it, so such a copy doesn't update itself.
   The setup still installs anywhere. Any other copy shows "available" with the release page, and
   Settings › General › Updates (and a line at start) says why: the setup didn't install it (no
   `.ghost-tv-install`: an unzipped copy, a build); it's installed outside your user folder; a
   folder on the way to it is a link; its folder holds files ghost-tv didn't install (the first
   five named); or its folder can't be written.
2. **Download and check**, with the Linux code: the signed feed, then the zip's size and SHA-256
   while it streams into `.<folder>.updates\`. The zip is then opened once, with no one else
   allowed to write, rename or delete it while it's open, checked again (size and SHA-256) through
   that handle, and unpacked from the same handle, so what's unpacked is what was checked. Free
   space is checked first (the zip and the install's size, with 256 MB to spare) and again before
   unpacking (the zip's unpacked size); short of it, the notice says how much is needed and free.
   A zip that fails a check is deleted before anything in it is unpacked or run.
3. **Stage.** It unpacks into `.<folder>.staged` beside the install: the same volume, so the swap is
   a rename, and in the user's own folder, not the shared temp folder. The unpacker's rules are the
   setup's (above). The staged folder must hold `ghost-tv.exe` and exactly the top-level entries its
   marker lists. `.<folder>.updates\staged.json` then records the install's path, both versions,
   the zip's SHA-256 and a random token. The notice says the update is ready.
4. **Hand-off as the app quits** (Restart, or closing it with an update ready): the new
   `ghost-tv.exe` and the Visual C++ runtime beside it are copied to a new
   `.<folder>.updates\helper-<pid>\` and started as `ghost-tv.exe --apply-update update --from A --to B
   --token T --wait <pid>` (with `--relaunch` for Restart). From that copy it holds no file in either
   folder it renames, and it starts on a PC without the Visual C++ runtime. `.updates` and the
   helper folder are created as new folders; if one exists as a link or a junction, the update
   stops and says so, and nothing is written through it (likewise for `.staged` and the previous
   version's folder).
5. **Apply.** The applier takes the install from where its copy sits (`…\.<folder>.updates\helper-<pid>\`
   serves `…\<folder>`; there is no path argument) and acts only when the install is marked and
   inside the profile, the record names that install and this token, and the staged version is the
   applier's own. It waits up to a minute for the app to exit, judges again that the install is
   inside the profile and looks again for files that aren't ghost-tv's, writes the trial marker
   `.<folder>.update.json` (flushed to the disk before it's renamed into place), and swaps `<folder>`
   → `.<folder>.old-<pid>` and `.<folder>.staged` → `<folder>` in one Kernel Transaction Manager
   transaction (NTFS): a crash or a power loss leaves the old folder or the new one, whole.
   - Before every try it checks the staged folder is still there, not a link, and a whole marked
     version; if not, the swap ends with the install untouched.
   - A file in use or access refused (sharing violation, access denied, a transactional conflict)
     is retried for about 30 seconds, then the update gives up with nothing changed; nothing is
     ever killed. A name taken (already exists: the aside folder came back) is cleared once more,
     under the usual rules, and tried once more. A folder not found (file or path not found) ends
     it at once.
   - Any other failure of the transaction (FAT, exFAT, ReFS including a Dev Drive, a network share)
     falls back to two renames, and `apply.log` names the error. Only a busy or name-taken result
     of those renames is tried again. For a moment the install folder is absent, and a power loss
     then leaves both versions beside it and none in place, which running the setup again repairs.
   - The applier doesn't take the app's single-instance name: rune starts a launch that reaches a
     process holding it, when that process isn't running the app, again as that process's own exe,
     which would be the applier's copy. A ghost-tv started while an applier works (a second launch)
     runs whatever version is in place, and leaves the trial marker and the working folders alone
     (it sees the applier's copy running: that exe can't be opened for writing); if the swap is
     still to come, its open files make the swap retry and give up, and the update is offered again.

   Then it runs the new `<folder>\ghost-tv.exe --version` with no window and waits for it:
   - **It answered** with its version: go on.
   - **It couldn't start, exited with an error, or named another version** (an exe that can't load,
     a damaged DLL): the previous version goes back at once, and that release is refused (offered,
     never fetched by itself; an Install still fetches it).
   - **It didn't answer within 60 seconds:** the previous version goes back all the same, but this
     is recorded as slow, not broken: the next check fetches it by itself once more, and only a
     second time-out refuses it. `--version` answers in well under a second; what can hold it is a
     virus scan of the brand-new exe (Defender, SmartScreen), which can take tens of seconds on a
     slow disk. The app has quit, so nobody waits on it unless they asked to Restart.

   Then it sets the uninstall entry's `DisplayVersion` (only if that entry's `InstallLocation` is
   this folder) and, for Restart, starts the new version and watches it for 8 seconds: one that
   can't be started or exits with an error before confirming is put back too.
6. **The trial.** The trial marker goes `applied` (swapped) → `started` (the new version's first
   start reached its updater) → `shown` (its first frame was drawn: encoded and handed to the GPU,
   not merely a window created); a panic on the UI thread during the trial makes it `crashed`.
   The trial is open from its start until it's confirmed; a panic or a frame after that writes
   nothing, and nothing can bring a removed trial marker back. How each ending is told:

   | Ending | How it's told on Windows | Result |
   | --- | --- | --- |
   | The person quits (before or after the first frame) | rune's `App::on_quit` | confirmed |
   | Logoff or shutdown | rune answers `WM_QUERYENDSESSION`/`WM_ENDSESSION` by running `App::on_quit` first | confirmed |
   | 10 seconds up (drawn or not: a minimised start, a slow GPU) | the updater's timer | confirmed |
   | A panic on the UI thread (rune doesn't catch those, so it ends the app) | the trial's panic hook writes `crashed` | the next start takes it back |
   | A panic on another thread | ignored: it may be survived, and says nothing about the version | |
   | Ended before its first frame, with no quit (a crash in native code during start-up or the first frame, a GPU driver or libmpv fault, a kill) | the next start finds `started` | taken back |
   | Ended after its first frame, with no quit and no panic (killed, a crash outside Rust, a shutdown that outran the quit) | the next start finds `shown`; these look the same afterwards | kept, as confirmed |
   | Didn't answer `--version` in time | the applier's probe | taken back, offered again (once by itself) |
   | Couldn't answer `--version` | the applier's probe | taken back, refused |
   | Exited with an error within 8 seconds of a Restart, before confirming | the applier's watch | taken back, refused |

   Confirming closes the trial, then removes the trial marker, so nothing can take that version
   back afterwards; then `.old-<pid>` and `.updates` go as far as they can (a file an indexer or an
   Explorer window holds may keep part of the old folder; a later start removes it). A roll-back
   is handed to the previous version's exe (`--apply-update roll-back --bad B`), which swaps back
   exactly the `.old-<pid>` folder the trial marker names (marked, not a link), restores
   `DisplayVersion` and starts it; that says the update didn't start. **A refused release** is still
   offered on every check, and the Update button (a manual Install) always fetches it, which also
   clears the refusal; only automatic updates skip it, until a later version comes.
7. **Clean-up.** A start with no update in flight, and no applier running for this install, removes
   what earlier runs left beside the install: a staged update or download never applied, `.old-`
   and `.failed-` folders whose process has ended, applier folders (the exe first: while an applier
   still runs, Windows won't delete its exe, so its folder stays), and a trial marker or note an
   ended process left mid-write (`.<folder>.update.json.<pid>.tmp`, `.update-note.json.<pid>.tmp`: each
   process writes its own). A folder is deleted with its marker last, and only after everything
   else in it went, so a delete that stops partway leaves it still ghost-tv's to finish later.
   Never a link, never a folder without ghost-tv's marker in it, never anything else
   (`place::working` names the entries), and never anything under `%LOCALAPPDATA%\ghost-tv` or
   `%APPDATA%\ghost-tv`. `.updates\apply.log` says what each applier did; it stays until an update
   succeeds.

The Start menu shortcut and a taskbar pin name `<folder>\ghost-tv.exe`, the same path after the
swap. Files a person puts *inside* ghost-tv's own subfolders (`tools\`, `licenses\`, …) aren't
detected: they're replaced with the old version's folder and go when it's removed. Only the
install's top level is checked. Every failure leaves the installed version in place, and the next
start says what failed and that it still works:

| What happened | What the user sees |
| --- | --- |
| Not the setup's install, outside the user's profile folder, a link on the way to it, files ghost-tv didn't install at its top, a read-only folder | "available" with the release page; Settings says which, and names the files |
| A link or junction where `.updates`, `.staged` or a helper folder goes | "Couldn't update": which one, and to remove it |
| Not enough free space | "Couldn't update": how much is needed and free |
| The download fails its size or SHA-256 check (while downloading, or again before unpacking) | "Couldn't update": it was discarded; the next check tries again |
| The app is still running a minute after it quit, or the install isn't in the profile any more | "Couldn't put B in place", and why; the next check offers it again |
| Files appear at the install's top after staging | the same, naming them; they're never moved or deleted |
| A file stays in use through the retries (another ghost-tv started meanwhile, another program, a scan), or the staged folder went missing | the same: which folder, and why |
| The new version didn't answer `--version` in time | the previous version comes back and says B didn't start in time; the next check offers it again |
| The new version can't answer `--version`, can't start, ends before its first frame, or panics on its UI thread during its trial | the previous version comes back and says B didn't start properly; offered, never fetched by itself |
| The two-rename swap fails halfway and can't be undone (no transaction) | `apply.log` says where both versions are; run the setup again |

**What `--apply-update` can't be made to do.** It takes no path: the install is the folder its copy
sits beside, which must carry ghost-tv's marker and lie inside this user's profile folder. It swaps
in only the staged folder beside that install, only when the record the verified download wrote
names that install, those versions and the token it was given, and only when the staged version is
its own; a roll-back swaps back only the exact `.old-<pid>` folder the trial marker names, and only
by that previous version's exe. It deletes only ghost-tv's working entries and writes only `HKCU`.
What this holds against, and what it doesn't:

- **Another user on the same PC:** can't take part. The update runs only inside this user's profile,
  where no one else can create the folders it works in, and it never writes through a link or
  junction it finds there. An install outside the profile (where another user might plant
  `.ghost-tv.updates`, `.staged`, a helper folder or an `.old-<pid>`) isn't updated in place at all.
- **This user's own programs:** anything running as this user can already replace `ghost-tv.exe`,
  its records or its folders, so the applier gives them nothing they don't have.
- **Elevation:** none. It runs as this user, with this user's rights, needs no administrator, and
  touches nothing machine-wide.
- **Not covered:** a profile whose access list was loosened by hand (other users allowed to create
  folders in it). The updater doesn't read access lists.

**Building it by hand**, on Windows with the pinned Rust toolchain, Visual Studio's C++ tools,
Node 24, Bun 1.4.5 and cargo-about 0.9.3:

```sh
gh run download <runtime.yml run id> -n runtime-windows-x64 -D .runtime/windows   # or a release run's artifact
GHOST_TV_CHANNEL=dev node scripts/windows/build.ts --runtime .runtime/windows/libmpv-*-windows-x64.zip
# target/windows/dist: the setup, the zip, THIRD_PARTY_NOTICES-windows.md, debug/ghost_tv.pdb, ci/ghost-tv-pack.exe
```

`scripts/windows/smoke.ts` and `release-mode.ts` change the account they run in (its install, Start
menu, registry, Credential Manager, a running ghost-tv), so they run only in CI (`CI=true`) or with
`--on-a-throwaway-machine`, and the smoke test refuses to start where ghost-tv, its data or any
`ghost-tv.*` credential already is.

In CI the smoke test runs with a standard user's rights (`scripts/windows/as-standard-user.ts`,
`runas /trustlevel:0x20000`, "Basic User"). What that gives: the Administrators group is deny-only,
but the integrity level stays High, and the job logs both (`whoami /groups`) with the privileges
left (`whoami /priv`). What it proves: writes to places only an administrator may write, such as
`HKLM\Software` and `Program Files`, are refused for the whole process tree (the smoke test, the
setup and the uninstaller it runs); the smoke test first checks both are refused. What it doesn't:
places a standard user may write too, such as `ProgramData`, `C:\Users\Public` and new folders at a
drive's root, would still be written unseen; the smoke test compares Program Files and ProgramData
before and after instead. It isn't a separate standard account either.

**In the release workflow**, every build job publishes the SHA-256 of the files it uploads as job
outputs (`scripts/release/sums.sh`, tested): `runtime-windows` for the runtime zip, its
`SHA256SUMS` and the source tar, checked by `windows` before `build.ts` uses the zip; the smoke
jobs check their artifacts against them before they run anything; `publish` checks every
artifact, and the feed's hashes against them, before it signs or uploads; and `sentry` checks the
`windows` and `debug-windows` artifacts before it checks or uploads the debug files. A check passes only when
the folder holds exactly the listed files, at any depth, hidden or not. The publish job also
checks the feed's Windows `download` (the setup) against the build's digests before signing. The
site job takes `stable.json` and its signature from the published release, verifies them with
`GHOST_TV_UPDATE_PUBKEY`, checks the published setup and the feed's entry for it against the build's
digests, and only then starts the site's deploy and waits for it ([The site's downloads](#the-sites-downloads)). The release attaches the Linux build's `THIRD_PARTY_NOTICES.md` and the Windows
install's own as `THIRD_PARTY_NOTICES-windows.md` (it adds the Visual C++ runtime's version).

**On a real Windows PC** (what CI can't show): download the `windows` artifact of a Release run
(a pull request's dry run or Actions › Release › Run workflow), then:

1. Run the setup from Downloads. SmartScreen's "Windows protected your PC" names an unknown
   publisher (unsigned): More info › Run anyway. No UAC (administrator) prompt should follow.
2. The setup asks to install, then offers to open ghost-tv: the window opens, with no console
   window beside it, and its taskbar button has the ghost-tv icon. Explorer shows the icon on
   `ghost-tv.exe` and on the setup.
3. Start menu: "ghost-tv" with its icon; pinned to the taskbar, a pin and the open window share one
   button. Settings › Apps › Installed apps lists ghost-tv, its version, publisher quietghost, a
   size and the install date.
4. Play a YouTube video and a Twitch stream; Settings › About opens the notices.
5. Run the setup again with ghost-tv open: it says ghost-tv is running; close it, Retry: it
   replaces the install, and settings and sign-ins are still there.
6. Uninstall from Installed apps: it asks whether to remove settings and sign-ins too. Answer No:
   `%LOCALAPPDATA%\Programs\ghost-tv`, the Start menu entry and the Installed apps entry go, and a
   minute later nothing named ghost-tv is left in `%LOCALAPPDATA%\Programs`; `%APPDATA%\ghost-tv`
   stays. Reinstall, uninstall with Yes: those go too, and Credential Manager has no `ghost-tv.*`
   entries.
7. In `cmd`, `"%LOCALAPPDATA%\Programs\ghost-tv\ghost-tv.exe" --version` prints the version. Start
   it from `cmd` without arguments, then close the `cmd` window: ghost-tv stays open.
8. A custom folder: `setup.exe --dir C:\Apps\ghost-tv` with `C:\Apps\ghost-tv` empty installs
   there; with a folder holding other files it refuses and they're untouched.
9. A file of your own in the install folder (`Photos\x.jpg`): running the setup again names it and
   asks whether to remove everything; No changes nothing.
10. A cut-short download, made in PowerShell with
    `$b = [IO.File]::ReadAllBytes("$PWD\setup.exe"); [IO.File]::WriteAllBytes("$PWD\short.exe", $b[0..($b.Length - 5000)])`:
    `short.exe` says the setup file is damaged; nothing changed.
11. Windows Sandbox (it has no Visual C++ Redistributable): install, open ghost-tv, play a video.
    That proves the app-local runtime is enough on a clean PC.
12. Sign in to YouTube and Twitch, restart Windows, open ghost-tv: still signed in.
For steps 13 to 20, "A real release pair" and "test builds" are the two kinds of build in
[Checking the Windows updater](#checking-the-windows-updater), which also has the commands for
the test builds' packages, their feed and a version that fails its first start.

13. (A real release pair; test builds for everything but the shipped program.) Update from one
    version to the next in the default folder (CI uses `--dir`): Settings › General › Updates says
    N+1 is available; Update, then Restart: N+1 opens within a few seconds, with settings and
    sign-ins kept. Settings › Apps › Installed apps shows N+1. The Start menu entry starts N+1.
    `.ghost-tv.old-<pid>` beside the install is gone 10 seconds later, and so is everything named
    `.ghost-tv.*` there.
14. (Either.) The same with the app pinned to the taskbar: after the update the pin still starts it,
    and the running N+1 shares the pin's button (no second button, no blank icon). Test builds
    show a console window beside theirs; look only at the app's button.
15. (Either.) A custom folder inside your user folder (`setup.exe --dir %USERPROFILE%\Apps\TV`):
    the update lands there, beside which `.TV.staged` appears and goes, and Installed apps shows
    N+1. A custom folder outside it (`setup.exe --dir D:\Apps\TV`): Settings › General › Updates
    says it's installed outside your user folder and links the release page; nothing is
    downloaded.
16. (Either.) A file of your own in the install folder (`Photos\x.jpg`), then an update: Settings ›
    General › Updates says the folder holds files ghost-tv didn't install, naming `Photos`, and
    links the release page; nothing is downloaded and the file stays.
17. (A real release pair: test builds can't sign in.) Update while a video plays (yt-dlp or
    Streamlink and the worker running from the install), then Restart: the window closes, the
    helpers end with it, N+1 opens and plays again; nothing is left in Task Manager from the old
    folder.
18. (Either.) Update with Restart, then shut Windows down within a few seconds of N+1's window
    appearing (before its 10 seconds): after the next sign-in N+1 is still installed and starts (a
    shutdown counts as a quit, or, if it outran the quit, a version that drew its first frame is
    kept).
19. (Either.) Update with Restart, and keep an Explorer window open on `.ghost-tv.old-<pid>` (and
    one with a file selected in it) while N+1 confirms: N+1 stays; the old folder may stay until a
    later start, then goes.
20. (Test builds.) The B that fails its first start: A comes back at once and says the update
    didn't start properly; Update still fetches it.

**Known gaps, for later issues:** signing the setup and the programs; a progress window (the setup
shows nothing for the few seconds it unpacks); symbols for the libmpv and FFmpeg DLLs (frames
inside them stay addresses in Sentry); a Windows report symbolicated in Sentry, which no CI run
can show (CI checks the files and the report's debug ID, not Sentry's processing); and files that
aren't ghost-tv's inside ghost-tv's own subfolders (the rule looks only at the install's top level).

### The Bun in the worker and the Bun that builds it

The compiled worker carries the runtime of the Bun `sidecars/package.json` pins (`packageManager`),
from the npm package `@oven/bun-<target>` at that version. `build-exe.ts` checks two Bun
executables against `sidecars/youtube-worker/bun-runtime-pins.txt`, and nothing is built (and nothing
is left at the output path) unless both match:

- **The runtime built in.** It downloads the tarball itself, checks it and hands the executable in it
  to Bun (docs/windows-port.md, "The compiled YouTube worker"). A `runtime` line is
  `runtime <target> <version> <integrity> <exe-sha256>`: npm's `dist.integrity` of the tarball, and
  the SHA-256 of `package/bin/bun.exe` (`bun` on Linux) in it.
- **The Bun that runs the build.** It bundles the worker's code into the executable, so it must be an
  official build of that version. build-exe.ts finds the `bun` on `PATH`, follows symlinks to the
  file (a version manager's shim, like mise's, is asked where Bun is), hashes it, and runs that same
  file for the build. A `host` line is `host <zip> <version> <exe-sha256>`: the SHA-256 of the
  `bun` (`bun.exe`) in that zip of Bun's GitHub release. Pinned: `bun-linux-x64`,
  `bun-linux-x64-baseline`, `bun-linux-aarch64`, `bun-windows-x64`, `bun-windows-x64-baseline`;
  a platform without one (macOS) is refused. The build prints the path and hash of the Bun it used.

The build refuses a Bun version the pins don't name, so they change in the same pull request.

To bump Bun to `X.Y.Z`: for each `runtime` target (`bun-windows-x64-baseline`,
`bun-linux-x64-baseline`), in an empty folder:

```sh
v=X.Y.Z t=bun-windows-x64-baseline exe=bun.exe   # exe=bun for a Linux target
npm view "@oven/$t@$v" dist.integrity                       # the integrity npm records
curl -fsSLO "https://registry.npmjs.org/@oven/$t/-/$t-$v.tgz"
echo "sha512-$(openssl dgst -sha512 -binary "$t-$v.tgz" | base64 -w0)"   # must equal it
mkdir npm && tar -xzf "$t-$v.tgz" -C npm && sha256sum "npm/package/bin/$exe"
# The same runtime from Bun's GitHub release, published apart from npm:
curl -fsSLO "https://github.com/oven-sh/bun/releases/download/bun-v$v/$t.zip"
curl -fsSLO "https://github.com/oven-sh/bun/releases/download/bun-v$v/SHASUMS256.txt"
grep " $t.zip\$" SHASUMS256.txt | sha256sum -c -
unzip -q "$t.zip" && sha256sum "$t/$exe"                    # must equal the npm one
```

and for each `host` zip, in another empty folder:

```sh
v=X.Y.Z
curl -fsSLO "https://github.com/oven-sh/bun/releases/download/bun-v$v/SHASUMS256.txt"
for z in bun-linux-x64 bun-linux-x64-baseline bun-linux-aarch64 bun-windows-x64 bun-windows-x64-baseline; do
  curl -fsSLO "https://github.com/oven-sh/bun/releases/download/bun-v$v/$z.zip"
  grep " $z.zip\$" SHASUMS256.txt | sha256sum -c - && unzip -q "$z.zip" && sha256sum "$z"/bun*
done
```

Also compare each zip's digest with the one the release page shows for that asset. Only when npm's
integrity, the tarball, `SHASUMS256.txt` and the executables all agree, write the lines, change
`packageManager`, `setup-bun`'s `bun-version` in the workflows and the Bun you build with, and run
`npm run build:exe` and `node sidecars/youtube-worker/exe-smoke.ts` on its output. Bun signs
`SHASUMS256.txt` (`SHASUMS256.txt.asc`, key `F3DCC08A8572C0749B3E18888EAB4D40A7B22B59` for 1.4.5),
but that key isn't on keys.openpgp.org or keyserver.ubuntu.com, so the signature isn't checked:
with the key from a source you trust, `gpg --verify SHASUMS256.txt.asc` too.

**What isn't checked.** `oven-sh/setup-bun@v2` (by tag, like every action here) downloads Bun's
GitHub release zip, or on a run other than a release restores it from an Actions cache, and checks
nothing itself; build-exe.ts's host check is what catches a different Bun, and check-bun.ts makes
the same check where Bun runs without build-exe.ts (the AppImage build, the Windows smoke test).
Before that check, nothing of Bun's runs unless `bun` on
`PATH` is a shim, which is then run once to ask where Bun is (the file it names is what's hashed
and run). Node, npm and the npm packages bundled into the worker are trusted as `package-lock.json`
pins them, as for the Linux build.

## Checking the updater by hand

A debug build checks a local feed when `GHOST_TV_UPDATE_FEED` names one (loopback `http://` is
allowed only there):

```sh
# A throwaway key pair, with no passphrase (-W): never a release key.
minisign -G -W -p /tmp/t.pub -s /tmp/t.key
# Build with it, and pretend to be an AppImage in a scratch folder.
cp target/debug/ghost-tv /tmp/upd/ghost-tv.AppImage
GHOST_TV_UPDATE_PUBKEY="$(tail -1 /tmp/t.pub)" GHOST_TV_UPDATE_PUBKEY_SPARE="$(tail -1 /tmp/t.pub)" cargo build -p ghost-tv
# Serve /tmp/feed/stable.json (version above the app's, a linux-x86_64 target pointing at
# http://127.0.0.1:8000/new.AppImage with its size and sha256) and its signature:
minisign -S -s /tmp/t.key -m /tmp/feed/stable.json && (cd /tmp/feed && python3 -m http.server 8000)
APPIMAGE=/tmp/upd/ghost-tv.AppImage GHOST_TV_UPDATE_FEED=http://127.0.0.1:8000/stable.json target/debug/ghost-tv
```

The notice appears about 10 seconds after the window. `cargo test -p ghost-update` covers the same
path end to end against a loopback server (`crates/ghost-update/tests/loopback.rs`).

## Checking the Windows updater

**In CI.** The plan, the pairing and every failure point are unit-tested on any system
(`crates/ghost-update/src/folder/`; symbolic links stand in for junctions on Linux); the transacted
swap, including one stopped before its commit and one blocked by a file held open, and the profile
folder lookup are tested on `windows-latest` (`ghost-sys`, in ci.yml's Windows tests job). The release
workflow's `smoke-windows` job then runs `scripts/windows/update-smoke.ts` with a standard user's
rights (it checks that writing `HKLM\Software` and `Program Files` is refused). The `windows` job
builds the app twice more (`scripts/windows/update-builds.ts`), at this version (A) and the next
patch (B), with a throwaway minisign key and debug assertions on in the app's crate, which is what
lets a build read `GHOST_TV_UPDATE_FEED` (a shipped build has them off, so the override isn't even
read). The script swaps them into the release's zip, makes a setup for each with `ghost-tv-pack`,
and a third package: B with one of the DLLs it imports (one outside Windows' KnownDLLs) damaged
beside it, so B's exe fails to load from the install while its applier, a copy beside the Visual
C++ runtime only, runs. It installs A with the real setup (`--silent --dir`) into a temporary
profile's `Local\Programs` (inside the runner account's profile), serves a signed feed and the zips
on loopback, and checks:

- A finds, downloads, verifies and stages B; closing A hands over; the swap is one transaction and
  B answers `--version`; `--version`, the marker, the uninstall entry's `DisplayVersion` and the
  Start menu shortcut's target say B; 5 seconds into B's first start the old folder is still there,
  after its confirmation it's gone, nothing is left beside the install, and nothing was written
  outside it, `%LOCALAPPDATA%\ghost-tv` and `%APPDATA%\ghost-tv`;
- a zip whose SHA-256 doesn't match: discarded, nothing staged;
- a feed signed with another key: refused, nothing downloaded;
- a file that isn't ghost-tv's at the install's top: A says why at start and downloads nothing;
  added after staging: no swap; the file untouched either way;
- a file held open in the install: the applier retries for at least 25 seconds after A closed, gives
  up, A is intact (its marker lists the folder) and runs;
- a junction planted at `.ghost-tv.updates`: refused, nothing written through it;
- the B that can't start: the applier's `--version` check fails and A is back, with
  `DisplayVersion` and its marker, and A won't fetch that B by itself again;
- B panicking on its UI thread after its first frame: the trial records it, and the next start puts
  A back;
- B ended before its first frame was drawn: its next start hands over to A's applier, which puts A
  back (and `DisplayVersion`) and starts it;
- B ended after its first frame was drawn: its next start keeps it and removes the old folder;
- an install outside the user's profile (in `ProgramData`, where a standard user may create
  folders, as other users can): A says it won't update itself and downloads nothing.

The runner has no GPU and no one at the desktop: the app runs as in release mode, and is closed as
its close button would (`taskkill` without `/F`). The panic case uses
`GHOST_TV_UPDATE_TEST_PANIC`, which only a build with debug assertions reads (the code isn't
compiled into a release build). What CI can't show:

- **The shipped program's own update step can't be tested before the first real release.** Only
  test builds read a test feed, and they're console-subsystem programs (debug assertions also
  switch `windows_subsystem = "windows"` off). A shipped `ghost-tv.exe` is a GUI-subsystem program
  and accepts only updates signed with the release key, from the real release location. So the
  first run of the shipped applier, its `--version` probe without a console and its relaunch is
  the update from the first release to the second. Before the first release, run the automated
  update check on a real PC or in Windows Sandbox (below); after the first release, install it and
  take the first update on your own PC before announcing the app. If an update ever fails, the
  setup download always works: it installs over whatever is there.
- A real desktop and taskbar, a logoff or shutdown during a trial, antivirus software holding
  files, an Explorer window or the indexer holding the old folder, a real signed release from
  GitHub, SmartScreen on the applier's copy, a volume without transactions (the two-rename path is
  tested only on Linux), and a real power loss mid-swap.

**The automated update check on a real PC or in Windows Sandbox.** It installs and uninstalls
ghost-tv for the account it runs in, so use Windows Sandbox (Windows 10/11 Pro: Turn Windows
features on or off › Windows Sandbox) or a PC you can throw away, with no ghost-tv installed.

1. On any machine with `gh` and `git`, into one folder (here `C:\ghost-tv-check`):
   ```sh
   gh run download <Release run id> -R quiet-ghost/ghost-tv -n windows -n windows-ci -D C:\ghost-tv-check\artifacts
   git clone https://github.com/quiet-ghost/ghost-tv C:\ghost-tv-check\src
   cd C:\ghost-tv-check\src && git checkout <that run's commit> && npm ci
   ```
   The run id is in the Actions URL of a Release run (a pull request's dry run, or Actions ›
   Release › Run workflow on a branch); it needs both artifacts, so a run whose Windows build
   passed.
2. In the Sandbox (or the PC): install Node 24 from nodejs.org, copy `C:\ghost-tv-check` in (or map
   it), open `cmd` (not as administrator) and run:
   ```bat
   cd C:\ghost-tv-check\src
   node scripts\windows\as-standard-user.ts --minutes 45 -- "C:\Program Files\nodejs\node.exe" scripts\windows\update-smoke.ts ^
     --zip ..\artifacts\windows\ghost-tv-<version>-windows-x86_64.zip --pack ..\artifacts\windows-ci\ghost-tv-pack.exe ^
     --builds ..\artifacts\windows-ci --on-a-throwaway-machine
   ```
3. **Passed** looks like the CI log: each case's `== …` heading with its lines, the last line
   `update: all checks passed`, and the command exits 0. Any `::error::` line names the failed
   check. Sandbox has no Visual C++ Redistributable, so it also shows that the applier's copy
   starts with only the runtime beside it.

**By hand.** Two kinds of build can be updated by hand:

- **A real release pair** (version N installed with its setup, N+1 published as the latest release):
  the shipped program, the real feed and the release key. Possible only once there are two
  releases.
- **The CI test builds**, from a Release run's `windows` and `windows-ci` artifacts (step 1 above):
  A (`ghost-tv-test-a.exe`, the run's version) and B (`ghost-tv-test-b.exe`, the next patch), which
  read a test feed. Make the packages in `cmd`, in a folder holding the two artifacts
  (`windows\`, `windows-ci\`):
  ```bat
  mkdir A B
  tar -xf windows\ghost-tv-<version>-windows-x86_64.zip -C A
  tar -xf windows\ghost-tv-<version>-windows-x86_64.zip -C B
  copy /y windows-ci\ghost-tv-test-a.exe A\ghost-tv.exe
  copy /y windows-ci\ghost-tv-test-b.exe B\ghost-tv.exe
  windows-ci\ghost-tv-pack.exe zip A a.zip
  windows-ci\ghost-tv-pack.exe zip B b.zip
  windows-ci\ghost-tv-pack.exe setup A\ghost-tv-uninstall.exe a.zip a-setup.exe
  ```
  Install A with `a-setup.exe`, serve B from a checkout of the same commit (`npm ci` first) with
  `node scripts\windows\test-feed.ts --builds <windows-ci folder> --zip b.zip --version <B's version>`,
  and start A from a console where `set GHOST_TV_UPDATE_FEED=http://127.0.0.1:8000/stable.json` was
  run (the command prints it). A test build has a console window of its own; that's expected.
  **A version that fails its first start**: before `zip B b.zip`, write a few bytes as
  `B\ktmw32.dll` (`echo x> B\ktmw32.dll`; the transaction manager's DLL, which `ghost-tv.exe`
  imports and Windows doesn't load before the exe's own imports) and run
  `windows-ci\ghost-tv-pack.exe mark B`; B's exe then can't load from the install, while its
  applier, which runs from a copy without that DLL, can.

On a Windows 10 and a Windows 11 machine:

1. (Either kind.) Install N (or A). Off (default): the notice says N+1 is available. Update:
   progress, then "ready". In Explorer, `.ghost-tv.staged` sits beside the install folder; the
   install is untouched.
2. (Either.) Restart: the window closes and N+1 opens within a few seconds.
   `.ghost-tv.updates\apply.log` says "is in place (one transaction)" and "answers --version".
   `.ghost-tv.old-<pid>` exists until N+1 has been up 10 seconds, then it and `.ghost-tv.updates` are
   gone.
3. (Either.) Quit instead of Restart (with the update ready): the next start is N+1.
4. (A real release pair.) Turn on "Update ghost-tv automatically", wait for N+2: it downloads
   without asking and shows Restart.
5. (Either.) Hold a file open in the install folder (`notepad` on a `.txt` in it) and Restart: the
   log shows the applier giving up after about 30 seconds with N unchanged; N starts and says why.
   Close Notepad: the next check offers the update again.
6. (Test builds.) Update to the B that fails its first start (above): the applier puts A back at
   once, and A says the update didn't start properly. Update: it's fetched all the same.
7. (Either.) A copy the setup didn't install (an unzipped folder), and one installed outside your
   user folder (`setup.exe --dir D:\Apps\ghost-tv`), only link the release page, and Settings says
   why.
8. (A real release pair.) SmartScreen or Defender prompts on the applier
   (`.ghost-tv.updates\helper-<pid>\ghost-tv.exe`, a copy of the new `ghost-tv.exe`): note them for
   the signing decision, and whether its `--version` check took long (`apply.log`).

## CI cost

The repository is public, so GitHub-hosted runners cost no Actions minutes. The times below are
what each run takes on them, for planning and for the repository's 10 GB cache, not a bill.

- **Release PR** and **PR title**: under a minute each per run.
- **Dev build**: one per merge; its times are in [dev-channel.md](dev-channel.md#how-a-build-is-made).
  What shortens it (a reused runtime, skipped update tests, the player checks beside the builds)
  doesn't apply to the times below: a release does all of its builds, checks and tests.
- **Release**, Linux part: about 27 runner minutes a run (measured 2026-12-02 on a dry run and a
  test tag): the build job takes 21–23 minutes, 15 of them the app's release build in the
  container (no Rust cache, to keep the repository's 10 GB cache for CI); the two smoke jobs about a
  minute each; the feed and release under a minute. A dry run takes the runtime from runtime.yml's
  cache. A release (or a dry run that misses the cache) builds it in the job, which adds its
  sources (19–27 seconds) and its build in the container (7.5–9 minutes, no ccache) to the job:
  about 8–9 minutes more (measured 2026-12-08).
- **Release**, Windows part: the setup's build on `windows-latest` (the app's release build without a
  Rust cache, the setup, the worker, the notices: 9 to 15 minutes; then the update check's two
  test builds, which compile only the app's crate (at `opt-level=1`) and the updater again: 5 to
  8 minutes, against 10 at the release's own level) and the smoke test (about 3 minutes), then the
  update check (about 7 minutes: each case starts the app, which checks 10 seconds after it
  starts). Measured on dry runs on 2026-12-08. The Windows runtime comes from runtime.yml's cache
  like the Linux one; a release cross-builds it on Linux first (sources
  14–17 seconds, build 5.8–6.2 minutes), so the setup's build starts about 6 minutes later.
- On a release both chains grow at once, so the run's critical path grows by the longer of the
  two, the Linux one's 8–9 minutes. Whole-run times vary more than that with runner queues (cached
  dry runs on the same branch took 24 and 29 minutes).
- A pull request that changes `scripts/appimage/`, `scripts/windows/`, `scripts/release/`,
  `apps/setup/`, what the in-app update depends on (`crates/ghost-update/`,
  `crates/ghost-sys/src/windows.rs`, `apps/desktop/src/shell/update.rs`, `apps/desktop/src/main.rs`)
  or `release.yml` runs the same dry run, again per push. The Sentry job adds about
  a minute to each run.
- **Tools**: a few minutes a run, in four jobs (about 300 MB of downloads, two repacks, the
  smoke test twice: new builds and baseline), four runs a day; a pull request that changes `scripts/tools/` or `tools.yml` runs it once per push.
