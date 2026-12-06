# Releasing ghost-tv

How a release is made, end to end, what it publishes so installed copies update themselves, and
what the owner sets up once. Stable channel only, for Linux and Windows (x64).
The pieces: release-please (versions and the changelog), `scripts/appimage/` (the AppImage),
`scripts/windows/` and `apps/setup` (the Windows setup), `.github/workflows/release.yml` (the
release), and the updater, `crates/ghost-update`, shown in the app by
`apps/desktop/src/shell/update.rs`.

```
pull requests (conventional titles) ─▶ master ─▶ release PR "chore(master): release X.Y.Z"
   ─▶ merge ─▶ draft release + tag vX.Y.Z ─▶ Release workflow ─▶ published release, feed, site
```

- [The steps](#the-steps)
- [The release workflow](#the-release-workflow)
- [The Linux AppImage](#the-linux-appimage)
- [How updates work](#how-updates-work)
- [The feed](#the-feed)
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

| Job | What it does |
| --- | --- |
| Plan | Decides the kind of run (below) and the version. |
| Linux AppImage (build) | Restores runtime.yml's LGPL libmpv/FFmpeg package from its cache (or builds it the same way), builds the app in the manylinux_2_28 container and the AppImage (`scripts/appimage/build.sh`), generates `THIRD_PARTY_NOTICES.md`. |
| AppImage on ubuntu-22.04 / 24.04 | `scripts/appimage/smoke.sh` on each runner, and again in a clean `ubuntu` container with only the libraries a desktop has (no libva, so the bundled fallback is used); `scripts/appimage/release-mode.sh` on each runner ([Release mode](#release-mode)). |
| Windows runtime | Restores runtime.yml's LGPL libmpv/FFmpeg package for Windows from its cache (or cross-builds it the same way, on Linux). |
| Windows setup (build) | On `windows-latest`: `scripts/windows/build.ts` builds the viewer, the setup, the compiled worker and the install folder, and from it the update zip and the setup ([Windows](#windows)). |
| Windows setup on windows-latest | `scripts/windows/smoke.ts`: installs, checks, upgrades and uninstalls the setup on a clean runner, and runs `scripts/windows/release-mode.ts` on the installed app. |
| Feed, checksums, GitHub Release | `stable.json` and its minisign signature, `SHA256SUMS`, the notes; uploads everything to the draft and publishes it. |
| Sentry | Checks the debug files, then (release runs only) creates the Sentry release `ghost-tv@X.Y.Z` and uploads the app's debug info and sources and the worker's source maps ([Sentry](#sentry)). |
| Site downloads | Writes `apps/site/public/release.json` from the feed, commits it to master as `chore(site): downloads for vX.Y.Z`, and runs the Site workflow. |

**Kinds of run:**

- **release**: a tag `vX.Y.Z`. Everything above. Only this kind uses the `release` environment.
- **test**: a tag `v0.0.0-test.N`. Builds, signs the feed with a throwaway key and fills a draft
  release that stays a draft. Sentry checks the files but uploads nothing; no site. Delete the draft and the tag afterwards
  (`gh release delete v0.0.0-test.N --cleanup-tag`).
- **dry run**: a pull request that changes `scripts/appimage/`, `scripts/windows/`,
  `scripts/release/`, `apps/setup/` or the workflow, or Actions › Release › Run workflow on a
  branch. Builds and tests the AppImage and the Windows setup, writes and signs the feed with a
  throwaway key, checks the Sentry files, and keeps it all as the run's artifacts (`appimage`,
  `debug-linux`, `windows`, `debug-windows`, `windows-ci`, `release-files`). Nothing is
  published or uploaded.

**What a release has attached:** `ghost-tv-X.Y.Z-x86_64.AppImage`,
`ghost-tv-X.Y.Z-windows-x86_64-setup.exe` (what people download on Windows),
`ghost-tv-X.Y.Z-windows-x86_64.zip` (what the updater downloads), `stable.json` and
`stable.json.minisig`, `SHA256SUMS`, `THIRD_PARTY_NOTICES.md`, the LGPL source offers
`libmpv-<mpv>-ffmpeg-<ffmpeg>-lgpl-linux-x64-sources.tar` and `…-windows-x64-sources.tar` (the
exact sources and build scripts), and yt-dlp's source `yt-dlp-<version>.tar.gz`.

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
at its top. Until the signed tools list (DEV-841) updates yt-dlp and Streamlink between releases,
a yt-dlp fix reaches users only with a new release.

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
- **Linux**: the AppImage at `$APPIMAGE` is replaced by one `rename(2)`; the old file stays as
  `<name>.previous` until the new version has been up for 10 seconds. If the new version's first
  start never gets that far, the next launch puts the old file back and starts it.
- **Windows**: the new install folder is unpacked beside `%LOCALAPPDATA%\Programs\ghost-tv`, and
  the folders swap once the app has exited; the old folder is kept until the new version has been
  up for 10 seconds, with the same roll-back.
- A cargo build, Flatpak, Snap or a folder the app can't write only shows "available" with the
  release page.

Debug builds, headless runs, smoke runs and tests never check, unless a debug build is given a test
feed (`GHOST_TV_UPDATE_FEED`, below).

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
      "rollout_percent": 100
    }
  }
}
```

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
publishing, the workflow checks the signature against `GHOST_TV_UPDATE_PUBKEY`, the key built
into the app: a signing key that doesn't match stops the release. The site's `release.json` is
written from the same feed (`scripts/release/site.ts`), so the download page and the updater offer
the same files and checksums.

**A release build sets no `GHOST_TV_CHANNEL`**: the updater runs only in a build without one. A
test or dry run without the update keys sets the channel to its kind, which lets it build without
them and keeps its updater off.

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

The worker's files are matched by debug ID, not by path, so it doesn't matter where the AppImage
is mounted (`/tmp/.mount_…`). That's why a release build runs the worker without
`--enable-source-maps`: Node's mapping would hide the debug IDs from Sentry. The shipped maps
leave the sources out (the worker needs only positions); the uploaded ones have them, so Sentry
shows the code around each frame. Our sources are public anyway, and the packages' are on npm.

The Windows worker is compiled (`npm run build:exe`) and none of this applies to it: Bun maps its
stack traces itself, from the source map built into the executable, so its reports already name
`src/*.ts` and the packages' dist files, with lines and columns, and need no upload. They have no
code around the frames: the executable carries no sources, and it runs in its own folder so
Sentry's context lines never read a file of the same relative name elsewhere.

The `sentry` job does it after the release is published: `releases new` (both projects),
`releases set-commits --auto` (needs the repository in Sentry's GitHub integration; without it,
a warning and no commits), `debug-files upload`, `sourcemaps upload`, `releases finalize`. It needs
the `release` environment's `SENTRY_AUTH_TOKEN` and the variables `SENTRY_ORG`,
`SENTRY_PROJECT_APP` and `SENTRY_PROJECT_WORKER` ([What the owner sets up](#what-the-owner-sets-up));
without any of them it warns and skips, and the release stays published. Rerun the job once
they're set. Test and dry runs only check the files (a usable debug file, its sources' debug ID,
matching debug IDs in each worker file and its map) and upload nothing; `smoke.sh` checks the
shipped worker's debug IDs too.

**Checking a release's reports are readable** (after the first release with the token, as part of
DEV-827's smoke test):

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

## Update signing keys

Two minisign key pairs: the **current** key signs every release, and the **spare** waits offline.
Both public keys are built into every release, so if the current secret key leaks, a release signed
with the spare can carry a new pair of keys to every install.

### Making them (once, on a trusted machine)

```sh
minisign -G -p ghost-tv-update.pub -s ghost-tv-update.key              # the current key
minisign -G -p ghost-tv-update-spare.pub -s ghost-tv-update-spare.key  # the spare
```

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
`GHOST_TV_CHANNEL`. What it does differently from a development build, and what keeps it so:

| What | In a shipped build | Kept so by |
| --- | --- | --- |
| Corner badge, Settings › About | the version (`v0.1.0`, `Version 0.1.0`), never a `dev` tag | `channel_for`, `corner` and `version_label` tests |
| `--version` | `ghost-tv 0.1.0`, answered before anything else starts | `release-mode.sh` |
| Crash reports | off until Settings › General turns them on; nothing reaches Sentry before | `consent` test; `release-mode.sh` (a loopback DSN receives nothing) |
| Updater | checks the signed feed; off in debug, headless, smoke and channel builds; `GHOST_TV_UPDATE_FEED` ignored | `decide` test; `release-mode.sh` |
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
   | `GHOST_TV_UPDATE_PUBKEY` | the current public key, the `RW…` line of `ghost-tv-update.pub` |
   | `GHOST_TV_UPDATE_PUBKEY_SPARE` | the spare's public key, the `RW…` line of `ghost-tv-update-spare.pub` |
   | `GHOST_TV_SENTRY_DSN_APP` | the DSN of the Sentry project `ghost-tv-app` (DEV-854) |
   | `GHOST_TV_SENTRY_DSN_WORKER` | the DSN of `ghost-tv-worker` |
   | `SENTRY_ORG` | the Sentry organization's slug |
   | `SENTRY_PROJECT_APP` | `ghost-tv-app` (where the Rust debug info goes) |
   | `SENTRY_PROJECT_WORKER` | `ghost-tv-worker` (where the worker's source maps go) |

   A release run stops before building if a `GHOST_TV_*` variable is missing (a release build
   can't compile without the update keys, DEV-824); without `SENTRY_AUTH_TOKEN` or the `SENTRY_*`
   variables it publishes and warns that nothing went to Sentry.

The keys themselves: [Update signing keys](#update-signing-keys).

## Windows

A per-user install, with no administrator and no UAC prompt, in `%LOCALAPPDATA%\Programs\ghost-tv`:
the folder the updater swaps (`crates/ghost-update/src/folder.rs`). Unsigned for 0.1.0, so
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
everything in the folder, defaulting to No (exit 5). An in-app update doesn't ask: anything added to
the install folder is removed by the next update. It unpacks beside the install (`.ghost-tv.setup-<pid>-0`) and swaps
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
| `ghost-tv.exe` | the viewer (`--no-default-features`), release, with the same `GHOST_TV_*` settings as the AppImage; its icon and manifest built in; its PDB (line tables) goes to the `debug-windows` artifact, kept for Sentry (DEV-838 uploads it), never into the install |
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
entries, names Windows can't hold (device names, a trailing dot or space, `:`), and two entries that
differ only in case.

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
(`.<folder>.staged`, `.updates`, `.update.json`, `.update-note.json`, `.old-<pid>`,
`.failed-<pid>`, `.probe-<pid>`, `.setup-<pid>-<n>`, `.setup-old-<pid>-<n>`, `.uninstall-<pid>-<n>`,
`.uninstaller-<pid>-<n>.exe`; `place::working`), never another file whose name starts the same. It
moves itself beside the folder before deleting it (Windows can rename a running program, not delete
it); after its last message box it starts a hidden `cmd` (System32's) that deletes that copy within
about 30 seconds of its exit, and the next setup removes any copy that stayed. Antivirus software
may flag that hidden `cmd` deleting an `.exe` that just ran; that's all it does, and a copy left in
`Programs` (`.ghost-tv.uninstaller-<pid>-<n>.exe`) is harmless and removed by the next install. Relaunching a copy from the temp folder was the alternative;
it was left out because the silent uninstall then ends before the work does, so its exit code (CI,
Apps & features' quiet uninstall, the updater's fallback) would say nothing.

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
jobs check their artifacts against them before they run anything; and `publish` checks every
artifact, and the feed's hashes against them, before it signs or uploads. A check passes only when
the folder holds exactly the listed files, at any depth, hidden or not. The site job takes
`stable.json` and its signature from the published release and verifies them with
`GHOST_TV_UPDATE_PUBKEY` before it writes `release.json`. The release attaches the Linux build's `THIRD_PARTY_NOTICES.md` and the Windows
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

**Known gaps, for later issues:** signing (DEV-850); uploading the PDB to Sentry (DEV-838); a
progress window (the setup shows nothing for the few seconds it unpacks). And the uninstall entry's
version after an in-app update: the updater swaps the folder but doesn't touch the registry, so
Installed apps shows the setup's version until the next setup runs; the updater's Windows work
(DEV-837) should write it.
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
GitHub release zip, or restores it from an Actions cache, and checks nothing itself; build-exe.ts's
host check is what catches a different Bun. Before that check, nothing of Bun's runs unless `bun` on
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

The folder swap is unit-tested on Linux and compiled and tested on Windows CI, but only a real
Windows machine shows how the exiting app and virus scanners hold files. With the setup
([Windows](#windows)), on a Windows 10 and a Windows 11 machine:

1. Install version N per-user (`%LOCALAPPDATA%\Programs\ghost-tv`). Publish N+1 to a test feed
   (or a draft release with a debug build and `GHOST_TV_UPDATE_FEED`).
2. Off (default): the notice says N+1 is available. Update: progress, then "ready". In Explorer,
   `.ghost-tv.staged` sits beside the install folder; the install is untouched.
3. Restart: the window closes and N+1 opens within a few seconds. `.ghost-tv.updates\apply.log`
   says "is in place". `.ghost-tv.old-<pid>` exists until N+1 has been up 10 seconds, then is gone.
4. Quit instead of Restart (with the update ready): the next start is N+1.
5. Turn on "Update ghost-tv automatically", publish N+2: it downloads without asking and shows
   Restart.
6. Hold a file open in the install folder (`notepad` on a `.txt` in it) and Restart: the log shows
   the swap retrying; close Notepad within two minutes and it completes. Hold it past two minutes:
   the log says the install is unchanged, N+1 still starts as before, and the next start says why.
7. Roll-back: publish a build that exits before its window shows (a test-only build), update to
   it, launch twice: the second launch puts N back, starts it, and N says the update didn't start.
8. A copy outside `%LOCALAPPDATA%` (an unzipped folder elsewhere) only links the release page.
9. SmartScreen or Defender prompts on the helper (`ghost-tv-update-<pid>.exe`, a copy of the new
   `ghost-tv.exe`): note them for DEV-835's signing decision.

## CI cost

The repository is private, so Actions minutes count (Linux 1×, Windows 2×).

- **Release PR** and **PR title**: about a minute each per run (GitHub rounds each job up to a
  minute).
- **Release**, Linux part: about 27 billed minutes a run (measured 2026-12-02 on a dry run and a
  test tag): the build job takes 21–23 minutes, 15 of them the app's release build in the
  container (no Rust cache, to keep the repository's 10 GB cache for CI); the two smoke jobs about a
  minute each; the feed and release under a minute. The runtime comes from runtime.yml's cache; a
  cache miss adds its build (about 25 minutes).
- **Release**, Windows part: the setup's build on `windows-latest` (the app's release build without a
  Rust cache, the setup, the worker, the notices) and the smoke test, billed at 2×; the Windows
  runtime comes from runtime.yml's cache like the Linux one.
- A pull request that changes `scripts/appimage/`, `scripts/windows/`, `scripts/release/`,
  `apps/setup/` or `release.yml` runs the same dry run, again per push. The Sentry job adds about
  a minute to each run.
