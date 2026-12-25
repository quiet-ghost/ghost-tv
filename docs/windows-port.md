# Windows port status

Where each part of the repo stands on Windows, from the `windows-latest` CI jobs (DEV-828; the
port itself is DEV-806). First recorded 2026-11-30 from the CI runs on PR #8. Each run's job
summary shows the current state; update this page when a port issue lands and its crate moves into
`PORTABLE` in `.github/workflows/ci.yml`.

In CI, **required** means the step fails the Windows job. **Expected to fail** steps run with
`continue-on-error`: they show the current state without failing the job. The Windows jobs are not
required checks in branch protection yet. They become required before the Windows installer.

## Rust crates

| Crate | Builds on Windows | Tests on Windows | Blocker | Issue |
| --- | --- | --- | --- | --- |
| ghost-kernel | yes (check, clippy) | 26 pass | — | — |
| ghost-ui | yes | 16 pass | — | — |
| ghost-images | yes | 2 pass | — | — |
| media-core | yes | 5 pass | — | — |
| media-ui | yes | 1 pass | — | — |
| stream-contract | yes | 13 pass | — | — |
| ghost-module-stream-legacy | yes | 352 pass, 1 ignored | — (its host service ships for Windows in 0.2.0) | DEV-845 |
| ghost-update | yes | unit and loopback tests (staging, the applier's pairing and every failure point, clean-up); the in-app update end to end in the release workflow (below) | — (real-machine checks in docs/releasing.md) | DEV-837 |
| ghost-sys | yes | pass (Job Objects, stopping a helper, folders, tool lookup, the updater's folder swap in a KTM transaction: whole, stopped before its commit, and blocked by a held file) | — (below) | DEV-832 |
| mpv-surface | yes | unit tests pass (with the pipe's C runtime descriptors); a test pattern and a piped clip play headless, and native video in a window (below) | OpenGL's GPU-only path and hardware decoding need a GPU | DEV-829 (libmpv DLL: DEV-840) |
| browser-signin | yes | unit tests, and a DPAPI round trip (`CryptProtectData`, then the import's `CryptUnprotectData`) | — (cookie import on Windows: below; not yet tried against a real browser profile). The sign-in profile is in the temp folder (`XDG_RUNTIME_DIR` on Linux) | DEV-830 |
| twitch-core | yes | unit tests | — | DEV-830 |
| ghost-player | yes | 6 pass | — (piped streams: below) | DEV-858 |
| ghost-module-youtube | yes | pass | — (the compiled worker: below) | DEV-834 |
| ghost-module-twitch | yes | pass | — | — |
| ghost-tv (apps/desktop) | yes | pass, with a Credential Manager round trip (below) | — | DEV-831 |
| ghost-tv-setup (apps/setup) | yes | pass; the release workflow installs, upgrades and uninstalls it on `windows-latest` (below) | — | DEV-836 |

Since 2026-12-03 the whole workspace builds and passes clippy for `x86_64-pc-windows-msvc`, and CI
requires it, with the viewer build (`--no-default-features`). The release workflow builds the
per-user setup and tests it on a runner (below). None of this has run on a real Windows desktop
yet: CI builds, lints, runs the unit tests and the installed tools' `--version`, and has no
browser, sign-in or playback of a real stream.

A release build of `ghost-tv.exe` uses the Windows subsystem, so starting it from the Start menu
opens no console window beside it; a debug build keeps its console for the logs. For `--version`
it attaches to the terminal it was started from, prints and detaches
(`ghost_sys::print_to_terminal`); redirected output goes where it was sent. A normal start never
attaches, so closing that terminal or pressing Ctrl+C in it doesn't end the app (release mode
closes the console window, or, where the runner gives it no window, sends it Ctrl+Break). It carries the
app icon and a manifest (`crates/win-res`: `asInvoker`, supported Windows versions, `PerMonitorV2`,
long paths).

## Processes, folders and the shell (DEV-832, DEV-833)

Everything that differs from Linux here is in `crates/ghost-sys`.

**Helpers.** yt-dlp, Streamlink and the YouTube worker start through `ghost_sys::spawn_helper`:
no console window (`CREATE_NO_WINDOW`), and each in a Job Object of its own made with
`KILL_ON_JOB_CLOSE`. Windows closes the job's handle when ghost-tv ends, a crash included, and
that ends the helper and everything it started. The child is put in its job right after it
starts, not before, so a helper that starts a process of its own in that instant could leave it
outside; none does.

**Stopping one.** Windows has no SIGTERM, and a helper has no window to ask. `ghost_sys::terminate`
ends the helper's job, so Streamlink and the headless browser it started stop together, at once
(the browser's temporary profile is not cleaned up as it is on Linux). A child that is not a
helper (the sign-in browser) is asked to close its windows with `WM_CLOSE`, as its close button
would, and killed only if it has none; the caller's deadline follows up as on Linux.

**Tools.** `ghost_sys::tools` looks for yt-dlp, Streamlink and QuickJS in this order: the tool's
variable (`GHOST_TV_YTDLP`, `GHOST_TV_STREAMLINK`, `GHOST_TV_QJS`), an updated yt-dlp or
Streamlink in the managed folder (`%LOCALAPPDATA%\ghost-tv\tools`), `tools\` next to the
executable, then `PATH`, with `.exe` names. The tools updater writes the managed folder
(`tools\<tool>\<version>_<id>\`, `<id>` the start of its archive's SHA-256, chosen by its `current` pointer and verified by a marker file; a
loose `yt-dlp.exe` dropped there is never used); it is skipped when its base isn't the user's own
(no `LOCALAPPDATA` or `USERPROFILE`, so it would be in the temp folder, or a relative path), and so
are relative `PATH` entries. An updated version is used only when it is newer than the one in
`tools\`, read from `tools\versions.txt` (`<tool> <version>` per line, for example
`yt-dlp 2026.11.23` and `streamlink 8.6.3-1`); an install without that file has no shipped version
to compare, so any updated one counts as newer. In `tools\` a tool is `<name>.exe` or
`<name>\<name>.exe`; Streamlink may also be `streamlink\bin\streamlink.exe` (its portable build).
Windows reserved names (`CON`, `NUL`, `COM1`…) and names ending in a dot or space are refused when
an update is unpacked.

**Folders.** `ghost_sys::dirs`:

| What | Windows | Linux |
| --- | --- | --- |
| Settings | `%APPDATA%\ghost-tv` | `$XDG_CONFIG_HOME/ghost-tv` |
| Queue, recent searches, recently opened | `%LOCALAPPDATA%\ghost-tv` | `$XDG_STATE_HOME/ghost-tv` |
| Managed tools | `%LOCALAPPDATA%\ghost-tv\tools` | `$XDG_DATA_HOME/ghost-tv/tools` |
| Thumbnails | `%LOCALAPPDATA%\ghost-tv\cache\thumbs` | `$XDG_CACHE_HOME/ghost-tv/thumbs` |
| Secrets handed to a helper | `%LOCALAPPDATA%\ghost-tv\run` | `$XDG_RUNTIME_DIR` |

Without those variables the folders are under `%USERPROFILE%\AppData`, then the temp folder. The
install is elsewhere (`%LOCALAPPDATA%\Programs\ghost-tv`), so an update's folder swap never
touches them. The app writes no log file of its own (crash reports go to Sentry); the updater keeps
`apply.log` in `.ghost-tv.updates\` beside the install until an update succeeds.

**Secret files.** The cookie file yt-dlp reads and Streamlink's run config are mode 0600 on Linux.
Windows has no modes, so they go in `%LOCALAPPDATA%\ghost-tv\run`: the profile's access list,
which new files inherit, admits only that user, SYSTEM and administrators. No explicit ACL is
set. They are deleted as on Linux (after the lookup; once Streamlink has read its config).
Unlike `$XDG_RUNTIME_DIR`, that folder isn't wiped at logout, so before its first cookie file or
Streamlink config each run deletes the ones (`ghost-tv-cookies-<pid>-<n>.txt`,
`ghost-tv-streamlink-<pid>-<n>.conf`) whose process no longer runs: what a crash left. Those of a
running ghost-tv (another channel's build) are kept. A file that can't be deleted is logged.

**Single instance.** `rune::single_instance`, Windows only: the first process holds a named pipe
for the user's session, a later launch hands itself over, the running window comes forward, and
the later process exits before it opens anything. A build with a channel (`dev`, `dry-run`) uses
its own name and runs beside the installed app. Headless runs (`--snap`) don't take part.

**Links** open with `ShellExecute` (`xdg-open` on Linux), and on both only `http`, `https` and
`mailto` ones.

**The viewer build has no tray**: closing the window quits, as on Linux.

**The worker** in a Windows release is the compiled one beside `ghost-tv.exe` (below). Run with
Node instead (a development build, or `GHOST_TV_WORKER` naming a file that isn't an `.exe`), it is started with
`node --import file:///C:/…/instrument.js`: Node reads a bare `C:\…` there as a URL with the
scheme `c:`.

**Streamlink's account header.** Streamlink loads its `--config` file, then the person's
`config.twitch`, then its command line, and for a repeated header the last one wins. So with
ghost-tv's own Twitch session, a person's own `Authorization` header in `config.twitch` would
replace ghost-tv's (the stream plays as another account, or fails on a stale token);
`--no-config` would drop ghost-tv's `--config` too. Linux keeps the header in the private config
and points Streamlink at an empty config folder, since a command line there is readable by anyone
(`/proc`). Windows passes it as an argument (`--twitch-api-header=Authorization=OAuth …`), read
last, so ghost-tv's wins, and writes no token file; a standard user can't read another user's
process arguments. Changing `APPDATA` instead would also hide a Python user install from
Streamlink. Streamlink's log lines are shown with the token masked.

## The compiled YouTube worker (DEV-834)

A Windows install needs neither Node nor Bun: `npm run build:exe` (`sidecars/youtube-worker/build-exe.ts`)
compiles the worker with `bun build --compile --target=bun-windows-x64-baseline` into
`sidecars/youtube-worker/build/ghost-tv-youtube-worker.exe`, about 117 MiB, nearly all of it Bun's
runtime. Baseline, because the default x64 build needs AVX2. It refuses a `bun` other than the
version `sidecars/package.json` pins (`packageManager`), the one source of that version. Bun
cross-compiles, so it builds on Linux too (`-- --target bun-linux-x64-baseline` makes a Linux one
to try; Linux still ships Node and `dist/`).

**The runtime built in.** Left to itself, `bun build --compile` for another platform fetches
`@oven/bun-<target>` from registry.npmjs.org and checks no checksum or npm integrity on it; it
reuses any file of that runtime's name (`bun-windows-x64-baseline-v1.4.5`) in the working folder
or its install cache, and downloads from `BUN_COMPILE_TARGET_TARBALL_URL` when that's set
(`download_to_path`, `target_executable` in Bun 1.4.5's `src/standalone_graph/StandaloneModuleGraph.rs`,
`to_npm_registry_url` and `exe_path` in `src/options_types/compile_target.rs`). So build-exe.ts
fetches that tarball itself into `build/bun-runtime/`, checks it against
`sidecars/youtube-worker/bun-runtime-pins.txt` (npm's `dist.integrity`, and the SHA-256 of the
runtime executable in it) on every build, the cached copy too, and passes the executable it took
out to `bun build --compile-executable-path`. Given that path, Bun takes the file as it is: no
download, cache or working-folder lookup (`target_executable`). The child's environment has no
`BUN_COMPILE_TARGET_TARBALL_URL`. Every target build-exe.ts builds is checked: the shipped
`bun-windows-x64-baseline` and `bun-linux-x64-baseline` (to try locally and for exe-smoke.ts's
crash fixture off Windows); any other target is refused until it has a pin. A mismatch or a failed
download stops the build with what was expected and found, nothing is built, and nothing is left at
the output path. A cached tarball that isn't the pinned package is discarded and downloaded again;
one that is, but whose executable doesn't match, means the pin is wrong: the build stops and the
cache stays. With the cached tarball, builds work offline. The Bun that runs the build is checked
too, against the `host` pins of the same file (docs/releasing.md, "Windows").
The output is byte for byte what Bun's own download made (same hash at the same `--outfile`;
a Linux build embeds its output path). Bumping Bun: docs/releasing.md, "Windows".

**Where the app looks.** A Windows release build runs `ghost-tv-youtube-worker.exe` from beside its
own executable, directly (no `node`), through `ghost_sys::spawn_helper`, in that folder. There is
no fallback: if it's missing, or the app can't tell where it is itself, the error says so and to
reinstall, and the rest of the app still works. `GHOST_TV_WORKER` overrides, made absolute
(empty is unset): an `.exe` runs as a compiled worker; anything else, an extensionless file too,
runs with Node, as every override did before. Development builds keep Node and `dist/main.js`.

**Proxies.** The compiled worker starts without `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY` and
`NO_PROXY` (either case): Bun's `fetch` follows them, Node's doesn't without `NODE_USE_ENV_PROXY`,
and the worker's requests carry the signed-in session. So both platforms go direct for now, a
deliberate choice; a setting could let a person choose a proxy later.

**Crash reports.** A compiled program has no `node --import`, so its entry (`src/standalone.ts`)
imports `instrument.ts`, the one Sentry setup, before the worker when the app passes
`GHOST_TV_SENTRY=on`, and doesn't load it otherwise (Bun's bundle evaluates it only then). The
app passes the same DSN, release and environment as to Node. Bun maps stack traces from the source
map built in, so reports and the failure diagnostics name `src/*.ts` (relative) and the packages'
dist files; see docs/releasing.md, "Sentry". Sentry takes a relative file for someone else's, so
`sentry-runtime.ts` marks `src/…` frames in-app (and `node_modules` ones not), and tags reports
`runtime: bun`, since Sentry's runtime context says Node under Bun too.

**What differs under Bun**, as found while porting:

- `fetch` errors carry their own `code` (`ECONNREFUSED`, `ECONNRESET`, `UnexpectedRedirect`) and
  their own text (`Unable to connect…`), where Node says `fetch failed` with the code on its
  cause, and Bun's stack has no frame of ours. The failure diagnostic reads the code from either,
  then the text, so both count as network failures. A failed DNS lookup under Bun is untested:
  here a `.invalid` name timed out instead of failing.
- Stack frames: `at f (src/youtube-fetch.ts:27:12)`, relative to the package, where Node names the
  bundle's file URL; the diagnostic's source allowlist reads both.
- Sentry's `NodeFetch` integration registers but records nothing: a loopback `fetch` gives an
  `http` breadcrumb and a span under Node, and neither under Bun, which has no undici diagnostics
  channels. So Windows reports have no HTTP breadcrumbs, and requests' traces no HTTP spans. A small
  way back without a dependency: have the worker's own `NetworkFetch` add the breadcrumb (method,
  host, status) through `Telemetry`; `@sentry/node` doesn't export the core's fetch hook. Not built.
- `node:sqlite` (`DatabaseSync`, BLOBs as `Uint8Array`), `node:module`'s `SourceMap`, `readline`
  on stdin, `child_process`, and stdout with a reply of several MiB to a slow reader all work as
  they are.

**Measured** on Linux x64 with the Linux build of the same exe (first reply to `{}`, median of 5):
Node 104 ms and 95 MiB, compiled 109 ms and 81 MiB; with reports on, Node 323 ms and 116 MiB,
compiled 120 ms and 86 MiB (one bundle, where Node loads `@sentry/node` file by file).

**CI** (`windows-scripts`) builds it and runs `sidecars/youtube-worker/exe-smoke.ts` on it, with no
network and only the system folder on `PATH`: `{}` is refused and the worker exits cleanly with
reports off (nothing posted) and on (its session reaches a stand-in Sentry on 127.0.0.1), and a
4 MiB browser import from a synthetic Firefox profile reaches a slow reader whole. A crash can't be
caused in the shipped worker, so a fixture built by build-exe.ts with the same Bun, target and flags
(another entry) is crashed: its report is tagged `runtime: bun`, its frame is in-app, and it
registers the same integrations as under Node (names only, as above). Not tried yet: a real
YouTube request through it, a Windows desktop, and how Sentry shows its frames.

## The setup (DEV-836)

`apps/setup` builds `ghost-tv-setup.exe`: a per-user setup, no administrator, that installs into
`%LOCALAPPDATA%\Programs\ghost-tv` with the updater's folder swap, adds the Start menu shortcut and
the uninstall entry under `HKCU`, and, as `ghost-tv-uninstall.exe` in the install folder,
uninstalls. What it writes, its switches and exit codes, and the checklist for a real PC are in
docs/releasing.md, "Windows". The registry, shortcut and process code is adapted from
opencode-rune's `crates/win-install` (MIT, `apps/setup/LICENSE.opencode-rune`).

The release workflow's `smoke-windows` job (`scripts/windows/smoke.ts`, with a standard user's rights:
Administrators deny-only, integrity still High; what that proves and doesn't is in
docs/releasing.md) installs it on `windows-latest` and checks: both programs' manifests (read as resources) and icons;
a damaged setup exits 4 without uninstalling; a folder of someone's files is refused untouched, an
empty one installs and uninstalls, and a user's `.Media.notes.txt` beside it stays; `ghost-tv.exe --version` in a console window; the folder is exactly
the update zip; the uninstall entry's values; the shortcut's target, icon and working folder;
`ghost-tv.exe --version`; `yt-dlp.exe` and `streamlink.exe --version` and `qjs.exe` from `tools\`;
`libmpv-2.dll` loading with its FFmpeg DLLs and initialising; the installed worker's
`exe-smoke.ts`; the updater staging the update zip beside the install; an upgrade in place
keeping the user's data, `ghost-tv.exe` written again; a file that isn't ghost-tv's in the install
folder makes the silent setup and uninstaller exit 8 and their questions default to No, with the
folder untouched; Streamlink's Python loading `ssl` with its own `vcruntime140.dll` and
`libcrypto-3.dll` from the install; exit 3 from the setup and the uninstaller
while `ghost-tv.exe` or a tool runs from the install; an uninstall through its dialogs (unattended,
`--test-dialogs`) that leaves nothing in `Programs` but a user's `.ghost-tv.mine.txt`, which stays; and a silent `--remove-data` uninstall that
removes the data folders and the three Credential Manager entries (with parts) and keeps an
unrelated one. The uninstall keys under `HKLM` and the `Program Files` and `ProgramData` folders
are compared before and after; with a standard user's rights, writing there would fail anyway.
`scripts/windows/release-mode.ts` then runs the installed exe with an empty profile: `--version`
first, no scenes or headless tooling, the debug-only variables ignored, and a 20-second start on the
runner's desktop that sends nothing to the loopback update feed and crash-report addresses, writes
only the app's folders, and loads `vcruntime140.dll` from the install (not System32) in every
process of the install; and a start from a console window that outlives the window being closed.

## Crash reports from the app

`ghost-tv.exe` is the one Windows program that reports to Sentry (the worker has its own Sentry,
above; the setup, the uninstaller and the tools have none). It ships without debug info: the
release build's PDB (`ghost_tv.pdb`, line tables) and a bundle of the sources it names
(`ghost_tv.src.zip`, made by `build.ts` on the runner) go to the `debug-windows` artifact, and
a release's `sentry` job uploads them with the `ghost-tv.exe` from the published zip. Each event,
once the app has read it, lists one loaded image: `ghost-tv.exe` by name and its debug ID
(`apps/desktop/src/telemetry/images.rs`), which is what lets Sentry pick the PDB for a frame. What each file is for, and how a run proves the PDB, the
shipped exe and the exe's own reports share one debug ID: docs/releasing.md, "Sentry".

In CI, `smoke-windows` catches a report from the shipped exe on a loopback stand-in
(`scripts/windows/report-check.ts`): it lists `ghost-tv.exe` alone, by that name, with the PDB's
debug ID and the PDB named without a build path, and no folder, user name or drive path anywhere. Not shown anywhere yet: a
Windows report symbolicated by Sentry itself (the first release uploads the files), and frames
inside the libmpv and FFmpeg DLLs, which stay addresses.

## The in-app update

An install the setup made inside the user's profile folder updates itself: the new version is staged beside the install folder,
and after the app exits a copy of the new `ghost-tv.exe` (`--apply-update`) swaps the folders in
one NTFS transaction, keeps the old one until the new version has been up 10 seconds, and rolls
back if it isn't. How it works, its failure cases and what `--apply-update` accepts are in
docs/releasing.md, "How a Windows update is applied".

What CI shows: the logic, unit-tested on Linux and Windows; the transacted swap on
`windows-latest`; and, in the release workflow's `smoke-windows` job, an update from A to B
installed by the real setup, served from a loopback feed signed with a throwaway key
(`scripts/windows/update-smoke.ts`, with test builds that read a test feed), with its failure
cases (a wrong hash or signature, files that aren't ghost-tv's, a file held open, a planted
junction, a new version that can't start, one ended before and one after its window was up, an
install outside the profile). What it doesn't: the test builds are console-subsystem (debug
assertions switch `windows_subsystem` off), so the GUI-subsystem applier is proven only on a real
PC; nor a real desktop and taskbar pin, a logoff or shutdown during a trial, antivirus software, a
real signed release, SmartScreen on the applier's copy, a power loss mid-swap, or a volume without
transactions (the two-rename fallback is tested on Linux only).

## Sessions in Credential Manager (DEV-831)

The viewer keeps three secrets, in `apps/desktop/src/shell/vault.rs` (the one place their names
are defined). On Linux each is one Secret Service item, under the same service names as before.
On Windows each is a generic credential (Rune's `credentials::Credentials::system`:
`CredWriteW`/`CredReadW`/`CredDeleteW`, `CRED_TYPE_GENERIC`, `CRED_PERSIST_LOCAL_MACHINE`: kept
for this user on this PC, never roamed), shown in Credential Manager › Windows Credentials ›
Generic Credentials:

| Secret | Target name | Size |
| --- | --- | --- |
| YouTube session (the youtube.com cookie header) | `ghost-tv.youtube-session` | usually 2–4 KB; the worker caps it at 64 KiB |
| Twitch tokens (JSON: access and refresh token) | `ghost-tv.twitch-session` | about 100 bytes |
| Twitch web session (JSON: token and login) | `ghost-tv.twitch-web-session` | about 100 bytes |

Debug and release builds, and every release channel, share these entries, as they do on Linux.

A generic credential holds at most 2,560 bytes (`CRED_MAX_CREDENTIAL_BLOB_SIZE`), so a larger
secret is split (`shell/vault/split.rs`): its parts are `<target>.part-a1` … `.part-aN` (or
`-b…`), and the target itself holds `ghost-tv-split v1 <a|b> <N> <bytes> <sha-256>`, with `N` at
most 32 and `bytes` at most `N` × 2,560 (anything else is a damaged head). A save writes the half
the target doesn't name, then the target, which Windows replaces whole; then it deletes the other
half's parts. A save that stops part-way leaves the old session readable. Parts that don't match
their digest (two ghost-tv processes saving at once) read as damaged: the person signs in again.
Sign-out deletes the target first, then both halves' parts. Up to 32 parts (80 KiB); a larger
session isn't saved.

Any entry starting `ghost-tv-split ` is a head, whatever its version, and no secret may start
that way. A head of a version this build doesn't know (saved by a newer ghost-tv, then
downgraded) reads as an error saying so: the person is signed out with that notice, and the
entry is left as it is (only a new sign-in replaces it).

A save or sign-out that fails reports to Sentry (never the secret), and the first failure of its
kind for each session in a run shows a toast; a later successful save of that session lets it
toast again, so a store that stays down doesn't toast on every renewed session. A failed save
names the session, says playback still works and the session lasts until ghost-tv closes, and
that sign-in is asked again next launch. A sign-out whose target couldn't be deleted says the
next launch signs in with it again, and which entry to delete; one that deleted the target but
not every part says the person is signed out, and names the `.part-*` entries left.

CI's Windows job runs an ignored test (`credential_manager_keeps_a_split_secret_and_deletes_every_part`,
with `--ignored`) that writes a split secret under a throwaway `ghost-tv.test-<pid>-<time>` target
in the runner's Credential Manager, reads it back, shrinks it, deletes it and checks no part is
left; a plain `cargo test` never touches Credential Manager. Not checked on a real desktop yet: a session saved and restored across launches, and how
the entries look in Credential Manager.

## The player on Windows (DEV-829)

mpv-surface renders with libmpv's OpenGL renderer on a hidden WGL context. Frames reach Rune by
one of two paths, and the player logs which on stderr (`mpv-surface: frames stay on the GPU …`
or `… copying frames through the CPU instead: <why>`):

- **GPU only:** GL renders into a D3D11 texture through `WGL_NV_DX_interop2`. D3D11 copies it into
  one of three textures shared by name, and Rune's D3D12 device copies that one
  (`NativeSurface::push_shared`, with a shared release fence). The D3D11 device is made on the
  adapter Rune draws with (`adapter_luid`). The path starts once Rune has drawn a window with
  D3D12.
- **Readback:** the same code as on Linux (`crates/mpv-surface/src/readback.rs`):
  `glReadPixels` copies the frame as BGRA into a pixel buffer, and the bytes are pushed once the
  GPU is done. If the WGL context lacks pixel buffers or fences (GL 3.2), or a copy fails,
  `glReadPixels` waits instead. Used when the extension is missing, when GL and Rune are on
  different GPUs, when any step of the GPU path fails, or when `MPV_SURFACE_READBACK` is set to
  anything but `0`. Frames read back are rendered at the video's size inside the player, never
  larger.

libmpv is `libmpv-2.dll`, loaded at run time from beside the executable, from
`MPV_SURFACE_LIBMPV`, or from the path an embedder passes to `load_libmpv`. `PATH` is never
searched. The app will bundle a libmpv built in our CI (DEV-840). For testing,
`node scripts/fetch-libmpv-windows.ts` fetches mpv's own LGPL build (v0.42.0, pinned by SHA-256)
into `target/libmpv-windows/`.

CI has no GPU. The Windows job plays a generated test pattern headless with that libmpv and Mesa's
software GL, so it covers loading the DLL, the WGL context, mpv's renderer and the readback path.
It does not cover OpenGL's GPU-only path, which needs a real GPU and a Rune window.

The job also runs `scripts/windows/native-video-check.ts`: `examples/native_check` opens a Rune
window on the runner's desktop, with Windows' software adapter (WARP) for Direct3D and llvmpipe for
OpenGL, and reads what's on the screen. It checks that the layer shows the picture while the window
draws nothing, through a resize, minimising, pausing and seeking, and, with each part forced to
fail, that playback goes on and the expected lines are logged. The clip carries its own time as a
bar, so every hand-over is also checked for a picture older than the player's clock or than one
already shown. It closes the window to the tray and reopens it, quits from there, starts another
video, and plays a file to its end after the device is lost. Its clip, logs and screenshots are the
`native-video` artifact. What it can't show, and how to run it on a PC, is in
[development.md](development.md#native-video-windows).

To check playback on a Windows machine:

```sh
node scripts/fetch-libmpv-windows.ts
cargo run -p mpv-surface --example zerocopy_probe          # GL, and whether WGL_NV_DX_interop2 works
cargo run -p mpv-surface --example play -- <file.mp4> --libmpv target/libmpv-windows --secs 20
```

`play` prints the frame path once a second: `gpu-only` or `readback`.

### Native video

Off by default. [Direct video in Settings](development.md#direct-video-and-its-switch) turns it on and
off while the app runs, and `GHOST_TV_VIDEO_BACKEND=native` turns it on for one run. Without it the
player is the one above and says nothing about native video. With it, libmpv's Direct3D 11 renderer draws on a device of
mpv-surface's, on the adapter Rune draws with, into a swapchain on a DirectComposition surface
handle. Rune shows that layer under its interface and punches the video's place out of its own
pixels, so playing redraws nothing for the video, and corners, menus and controls stay over it.
It's the machinery Rune has for its own clips, opened to apps by a patch in
[ghost-tv's Rune](rune-fork.md). D3D11VA decodes into the same device where the driver can
([runtime-builds.md](runtime-builds.md#direct3d-11-on-windows)), and mpv's compiled shaders are kept
in `shaders` in ghost-tv's cache folder.

**Drawn by the window.** The same renderer draws frames that Rune draws, from textures shared as
above:

- while the video's place moves (a resize, scrolling, an animation, a fade), and until it has held
  still;
- while it's fully transparent or inside an isolated layer, and while the window is covered or
  minimised;
- if the window can't show a layer, or with `RUNE_VIDEO_LAYER=0` (Rune's switch for its layers).

A software adapter or a Remote Desktop session keeps OpenGL, as Direct3D costs more there; the row in
Settings says so. Asking for native with the variable allows both.

**Turned on or off while playing.** The render thread (`native/turns.rs`) frees one renderer and starts
the other in the same player. mpv has no video track in between, so sound goes on and the window keeps
the last picture until the new renderer has a frame. The layer stays up until the window has that
picture. A renderer is replaced only once mpv has taken it up, so quick presses wait for each other. It logs `mpv-surface: native video turned on` or `off`.

**Fallbacks.** Each keeps playback going. `<why>` says what failed, and the offscreen line is logged
at most once:

| What fails | What draws from then on | Logged |
| --- | --- | --- |
| At the start: the device, mpv's Direct3D renderer (or a libmpv without one) | OpenGL, the two paths above | `mpv-surface: video backend in use: offscreen (native isn't available: <why>); playback is unchanged` |
| Direct3D doesn't answer within 8 s | OpenGL, from a second start (if that takes 8 s too, mpv's own window) | the same line |
| While playing: the layer can't be made, resized or presented, or Rune can't show it | Direct3D, drawn by the window | the same line |
| Sharing textures with Rune | Direct3D, read back for the window; the layer is still used | `mpv-surface: sharing frames with the window failed, copying them through the CPU from now on: <why>` |
| While playing: the device is lost (a driver reset, a GPU removed) or mpv can't draw | OpenGL, in the same player | the offscreen line unless already said, then `mpv-surface: mpv's Direct3D renderer stopped; OpenGL draws the video from now on and playback goes on` |

If Rune turns out to draw with another graphics adapter, or moves to one, Direct3D starts again on
that one, in the same player and without a word; the fourth time, OpenGL takes over as above. A file
that was loading while one renderer took over from another, and failed because it had none, is loaded
again (not a piped one, whose data is gone).

When the device goes, the window first gets the video's last picture (black if it can't be read back
any more), which stays until OpenGL has a new one. If OpenGL doesn't start either (it's tried five
times), the sound plays on and the player says to restart the app for the picture.

### Piped streams

Twitch plays through Streamlink, which writes the stream into a pipe that mpv reads
(`Player::load_pipe`). mpv opens a pipe as `fdclose://<n>`, where `<n>` is a C runtime file
descriptor it reads with `_read` and closes with `_close` (`stream/stream_file.c`). On Windows that
descriptor must come from the C runtime libmpv-2.dll uses, the Universal CRT (`ucrtbase.dll`, which
mpv's build imports as `api-ms-win-crt-*`). Rust links the same DLL by default, so mpv-surface
wraps the pipe's handle with `_open_osfhandle` (`win/crt.rs`) and the descriptor is valid in
libmpv's table. A static CRT (`+crt-static`) would keep a table of its own, so mpv-surface refuses
to build with one. No named pipe or loopback socket is involved: Streamlink writes into an
anonymous pipe as on Linux.

One difference: on Linux mpv waits on the pipe with `poll` and can cancel the wait, while on
Windows its `_read` blocks until data arrives or the writer closes. Stopping a piped stream
therefore finishes when the relay exits (dropping a `Relay` ends Streamlink), not before. The UI
doesn't wait on it: mpv's own thread does.

To check it on a Windows machine with any local file:

```sh
cargo run -p mpv-surface --example play -- <file> --pipe --libmpv target/libmpv-windows --secs 10
```

CI pipes a generated Y4M clip through it headless.

## Browser sign-in import on Windows (DEV-830)

"Import from <browser>" reads the same cookies as on Linux (youtube.com's session, twitch.tv's
`auth-token`) from a profile of the person's own, once, when they pick it.

- **Profiles:** Chromium-family browsers under `%LOCALAPPDATA%` (`Google/Chrome/User Data`,
  `Microsoft/Edge/User Data`, `BraveSoftware/Brave-Browser/User Data`, `Vivaldi/User Data`,
  `Chromium/User Data`, and the beta/dev channels the Linux side lists), Opera under
  `%APPDATA%/Opera Software`, Firefox and its forks under `%APPDATA%` (`Mozilla/Firefox/profiles.ini`,
  profiles in `Profiles/`). Helium's folder (`imput/Helium`) is assumed, not checked.
- **Chromium's key:** `Local State`'s `os_crypt.encrypted_key`, unwrapped by the app with DPAPI for
  the signed-in user (`browser_signin::CookieKeyLoad`, no UI, no elevation). It's read once per
  import or sign-in window, on a thread of its own, and kept with that sign-in; building a request
  reads nothing. The app sends the key to the worker in the request (`cookie_key`, private pipe
  only); the worker decrypts `v10` values with AES-256-GCM. On Linux there is no `cookie_key` and
  the keyring path is unchanged.
- **The key in memory:** the key itself is cleared when the sign-in that read it ends. Its hex is
  built once and moved into the request's JSON value, cleared there once written; the request
  line, written at its final size, is cleared once sent. Not cleared: the copies the OS pipe and
  the worker (a JavaScript string and `Buffer`) hold, and stack copies left by moves while the
  key is read. Requests have no `Debug`, and send errors name only the method.
- **App-bound encryption (`v20`, Chrome 127+):** never read. If any of the site's cookies is `v20`
  the import fails with "This browser protects its cookies from other apps (app-bound
  encryption), so ghost-tv can't read them and nothing was imported. Sign in in a new window
  instead." Edge, Brave and the others are read as long as they write `v10`.
- **Locked database:** Chromium on Windows holds its cookie database locked while it runs (the copy
  fails with `EBUSY`), so an import from an open browser fails with a message asking to close it
  first. The sign-in window is read again once it closes. Access errors (`EPERM`, `EACCES`) are
  reported as such, not as a running browser.
- **Wrong key:** a `v10` value that fails its GCM check fails the import ("couldn't be decrypted
  with this profile's key"), rather than reading as signed out. A key DPAPI won't unwrap (another
  account's profile) gets its own message.
- **Sign-in window:** the browser is found through `GHOST_TV_BROWSER`, the registry's App Paths and
  the usual install folders, preferring Helium, Chromium, Brave, Vivaldi and Edge over Chrome
  (Chrome's app-bound cookies can't be read). Its throwaway profile is
  `%LOCALAPPDATA%\ghost-tv\run\signin-<pid>-<nonce>` (`ghost_sys::dirs`), else
  `%TEMP%\ghost-tv\signin-<pid>-<nonce>`. That's ordinary disk, so the first sign-in of a run
  deletes, on a thread, the profiles whose ghost-tv no longer runs (a crash, a kill, or quitting
  with the window open); a running process's are kept. Because the running browser locks its
  cookies, the sign-in is read only once the person closes the window, so the guide, the Connect
  dialog and the timeout message (YouTube and Twitch) say to close it; on Linux the window still
  closes on its own. Its key is read again every half second until the browser has written
  `Local State`, and the window isn't asked about until then. Once it has closed, the last ask
  waits up to 1.5 s for a key still being read, then goes with what's known. Its own failures
  have their own messages: cookies that don't decrypt, a database it may not read, a key Windows
  won't unlock for this account (import instead, or set `GHOST_TV_BROWSER` to another browser),
  and a request without `cookie_key` (an app and worker that don't match).

Not yet tried on a real Windows profile: everything above is covered by unit tests on synthetic
databases and a DPAPI round trip in CI. To check on a Windows PC: import from Edge with Edge
closed (works), with Edge open (the "close the browser" message), from Chrome 127+ (the app-bound
message), from Firefox (works), and sign in with the window (Edge is picked when Chrome is also
installed; the guide says to close the window, and closing it after signing in finishes).

## Scripts and sidecars

| Part | On Windows | Blocker | Issue |
| --- | --- | --- | --- |
| YouTube worker: typecheck, lint, build | pass | — | — |
| YouTube worker tests | required (all files; the `secret-tool` stand-in is a Node script, and profile folders may be `C:\…` or UNC) | — | DEV-830 |
| Guardrails (`npm run guardrails`) | pass | — | — |
| Stream sidecars: lint, format, typecheck, contract | pass | — | — |
| Stream sidecars: `bun test` | 562 pass, 10 fail | Host service tests assume POSIX file modes (0600) and paths, and SQLite files are still locked (`EBUSY`) at cleanup | DEV-845 |
| Host service: compile, smoke test | compiles; the smoke test fails | Shutdown by SIGTERM: the service exits with 143 and leaves `service.json` behind | DEV-845 |

Fixed while setting up the job (portable code that should already have worked): `build.ts` and
`worker-bundle.test.ts` turned file URLs into paths with `URL.pathname` (`/D:/…` on Windows), and
the worker bundle test passed `--import` a bare `D:\…` path. stream-legacy's `paths.rs` tests used
drive-less paths, which are not absolute on Windows.
