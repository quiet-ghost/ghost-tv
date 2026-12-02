# Viewer-first release (v0.0.1) and the update method

Date: 2026-11-30. Status: **research for the owner**. No code was changed. Read with
`docs/architecture-plan.md` (§12 R1, §17, owner decisions) and Linear's "R1 First release (0.1.0)"
milestone. The bundled runtime (libmpv, yt-dlp, Streamlink) is researched separately in
`docs/research/bundled-runtime.md`.

## Answer first

**Ship a viewer-only release now. Don't wait for P7.**

- Excluding the streamer tools is small: one Cargo feature on `apps/desktop` and about a dozen
  `cfg` sites, all in the shell (§1). The YouTube and Twitch modules don't depend on
  `stream-legacy`.
- Waiting means waiting for all of P6 and P7: about 35 port issues in P6, nearly all in Backlog,
  then P7 (§5). R1's release machinery (packaging, CD, updater, Windows port) doesn't depend on
  any of that. Building it now against the viewer is the same work, done earlier and tested by
  real users.
- The streamer tools then arrive as an ordinary update: a later version built with the feature
  on, still behind Settings › Streamer tools (off by default). No plugin or add-on system is
  needed.
- **Update method:** our own updater, built from opencode-rune's `features/updater` patterns
  (MIT), reading a **signed feed on GitHub Releases** (ed25519/minisign signature over the feed,
  SHA-256 per artifact). It replaces the AppImage in place on Linux and swaps a per-user install
  folder on Windows (§3).
- **Version:** call it **0.1.0** if possible, with "viewer preview" in the notes; `0.0.1` works
  too, but costs nothing to avoid (§4).
- **Measured:** the viewer binary is 48.1 MB stripped against 61.3 MB with the streamer tools
  (−21%). Leaving out the 115 MB Bun host service saves about 42 MB more, compressed.

## 1. Building without the streamer tools

### What depends on them

Only `apps/desktop` and `modules/stream-legacy` reach `stream-legacy`. `stream-contract` is used by
`stream-legacy` alone. `modules/youtube`, `modules/twitch` and every crate are independent of
both (checked with grep and the manifests; arch-check rule 2 already enforces it).

The shell's touch points (`apps/desktop/src`, master `bbc62a1`):

| File | What it does with the streamer tools | With the feature off |
| --- | --- | --- |
| `Cargo.toml` | `ghost-module-stream-legacy` dependency | `optional = true`; `[features] default = ["streamer-tools"]`, `streamer-tools = ["dep:ghost-module-stream-legacy"]` |
| `modules.rs` | `mod stream;` and the `StreamLegacy` row in `MODULES` | both `#[cfg(feature = "streamer-tools")]` |
| `modules/stream.rs` | the `Window` table (enabled, chrome) | not compiled |
| `main.rs` | `DRAWN` counter in `on_frame_encoded`; `attach` in `on_ready`; `scenes()` chains the 107 `stream-*` scenes | the hook and the `attach` go; `scenes()` returns the app's scenes |
| `shell/mod.rs` | `on_focus` calls `stream_legacy::focused`; the registry test expects modes `youtube, twitch, stream` | `on_focus` does nothing; the test's expected list depends on the feature |
| `shell/host.rs` | `Navigation::mode`/`set_mode` know `stream_legacy::MODE` | the Stream branches go |
| `shell/tray.rs` + `shell/core.rs:49` | the tray (Open, Stop hosting, Quit) and its `shell.tray` system; `on_close` asks `tray::shown()` | tray not compiled or scheduled; `on_close` always quits (a viewer install has no tray by owner decision 5 anyway) |
| `shell/core.rs:150–162` | the Settings › General "Streamer tools" row | row not registered (a switch that does nothing would confuse) |
| `ui/settings.rs:540` | the row's switch control | not compiled |
| `ui/mod.rs:74,142` | the Stream mode's full-window branch and `stream_chrome` | branch and function go |
| `app/mode.rs:41–52` | `open_stream`, `toggle_streamer_tools` | not compiled |
| `app.rs:170` | `stream: bool` (Stream mode on screen) | may stay (always false) or go |
| `settings.rs:135` | `streamer_tools: bool` in `settings.json` | **keep it**: a viewer build must read and write the same settings file, so a later full build finds the user's choice |

Side effects worth knowing:
- `stream-legacy` turns on rune's `native-file-dialog` feature; the viewer build drops it (nothing
  else uses file dialogs).
- The `stream-*` scenes and the 350 legacy tests don't exist in the viewer build. Its scenes
  differ only where the settings page lists the Streamer tools row.
- Guardrails: arch-check rule 9 reads `modules.rs` as text, so a `cfg`'d row still counts.
- **Sidecars:** the release packages only `sidecars/youtube-worker`. `sidecars/host-service`,
  `sidecars/overlay` and `sidecars/packages` aren't built or shipped, so the release needs no Bun
  host binary (the supervisor looks for `ghost-stream-service` next to the executable only when
  the module runs).

### Keeping it from rotting

- CI: add `cargo clippy -p ghost-tv --no-default-features -- -D warnings` and
  `cargo test -p ghost-tv --no-default-features` to the Rust job (one extra compile of the app
  crate, not the workspace).
- The release workflow builds `--no-default-features` until the streamer tools ship; then it
  drops the flag. `scripts/dev` keeps the default (feature on).
- The feature is temporary. Delete it when the streamer tools ship in a release, so there is one
  build again. This is a build switch, not a product toggle: the runtime switch
  (Settings › Streamer tools) stays the product toggle.

### Effort

**S: about half a day**, including the CI job and running both variants' tests and scenes.

### Measured (prototype, scratch worktree of master `bbc62a1`, since deleted)

The gates above were applied as a throwaway patch: the feature, `modules.rs`, `main.rs`,
`shell/{mod,host,core}.rs`, `ui/mod.rs` and the tray behind the feature. Results:

- `cargo check -p ghost-tv --no-default-features` compiles. There are 3 dead-code warnings, each
  on the list above: `open_stream`, `stream_chrome`, and `handle` in `main.rs` once `on_ready`
  only did streamer work. These need their own `cfg` for clippy `-D warnings`. The settings row
  was left in for the measurement; gating it means splitting the `.setting(…)` chain in
  `shell/core.rs`.
- The default build (feature on) is unchanged: 0 warnings.

| `ghost-tv` release binary (x86_64, `lto = "thin"`) | With streamer tools | Viewer only | Difference |
| --- | --- | --- | --- |
| Unstripped | 78.9 MB | 60.6 MB | −18.3 MB |
| Stripped | 61.3 MB | 48.1 MB | **−13.2 MB (−21%)** |
| Stripped, zstd -19 (about what an AppImage's squashfs holds) | 19.1 MB | 15.8 MB | −3.3 MB |
| Release build time (warm dependencies) | 1 m 52 s | 1 m 08 s | |

The bigger saving is the sidecar that isn't shipped. The compiled Bun host service
(`sidecars/build/service/ghost-stream-service`) is **114.9 MB, or 41.9 MB with zstd -19**. A
viewer AppImage therefore carries about 45 MB less compressed payload, before libmpv and the
worker.

## 2. What a viewer release still needs from R1

R1 issues (Linear, milestone "R1 First release (0.1.0)"), sorted by whether a viewer release
needs them and whether dropping the streamer tools shrinks them.

| Issue | Needed for viewer? | Smaller without the streamer tools? |
| --- | --- | --- |
| DEV-822 Built-in Twitch client id | **Yes** | No. Small (S). |
| DEV-823 Runtime dependencies (libmpv, yt-dlp, Streamlink) | **Yes** | No: these are the viewer's own dependencies (`docs/research/bundled-runtime.md`). |
| DEV-699 P8 worker on Bun, compiled | **Yes** (self-contained worker) | Yes: only the worker is compiled. The host service's compile stays in CI's sidecars job, unshipped. |
| DEV-714 AppImage | **Yes** | Yes: no host-service binary, no overlay assets, no SQLite native module, no `ghost-stream` data folder to explain. |
| DEV-821 Release workflow (CD) | **Yes** | Slightly: one sidecar per platform. |
| DEV-820 Versioning, changelog, release PRs | **Yes** | No. |
| DEV-825 Release-mode behaviour check | **Yes**, minus the streamer parts | Yes: "no host, tray or tunnel" is true by construction. Its "after P7" note no longer applies. |
| DEV-824 Auto-updater (feed, AppImage apply) | **Yes**, see §3 | No. |
| DEV-715 Rust symbols to Sentry | **Yes** | No. |
| DEV-716 Worker source maps to Sentry | **Yes** | No. |
| DEV-717 Skip unused Sentry auto-instrumentation in the worker | Nice to have | No. |
| DEV-826 Download page | **Yes** | No. |
| DEV-827 Release smoke test | **Yes** | Yes: no tray or host checks. |
| DEV-817 Pre-public audit (secrets, personal data, full history) | **Yes** (repo goes public) | No: the audit covers the whole history, `sidecars/` and `docs/stream/` included, because they're in the repo either way. |
| DEV-818 Licence, LICENSE, third-party notices | **Yes** (there is no LICENSE file today; workspace says MIT) | Slightly: notices only for what ships (libmpv/FFmpeg, yt-dlp, Streamlink, YouTube.js, Rune, opencode-kernel). |
| DEV-819 Make the repo public | **Yes** | No. |
| DEV-806 Windows support (parent) | **Yes**, if Windows stays in the first release | Yes, see below. |
| DEV-828 Windows CI job | Yes | Slightly: `--no-default-features` builds less. |
| DEV-829 Player on Windows (WGL → D3D11) | Yes | No. The biggest Windows item. |
| DEV-830 Cookie import on Windows (DPAPI, app-bound) | Yes | No. |
| DEV-831 Keyring on Windows | Yes | Yes: only ghost-tv's vault, not the host's `Bun.secrets` key. |
| DEV-832 Process handling (Job Objects, discovery) | Yes | Yes: worker, Streamlink and yt-dlp only; no long-lived service outliving the window. |
| DEV-833 Shell: tray, keep running, APPDATA, single instance | Yes, **without the tray and keep-running** | Yes: only paths, single instance and `ShellExecute`. |
| DEV-834 Sidecars as .exe (worker and host service) | Yes, **worker only** | Yes: no host service `.exe`, so no SQLite or keychain native modules on Windows. |
| DEV-835 Decide installer format and signing | Yes | No. |
| DEV-836 Windows installer | Yes | Yes: fewer files. |
| DEV-837 Updater on Windows | Yes | No. |
| DEV-838 Sentry PDBs on Windows | Yes | No. |

Not needed for the viewer, and stays with the streamer-tools release: the host-service `.exe`,
tray and keep-running on Windows, the `ghost-stream` data folder and keyring names (§13), the
host-owned Twitch sign-in (DEV-703), and DEV-825's streamer checks.

**What the viewer release really costs:** everything in R1 except the streamer-only parts above.
The real work is the Windows port (DEV-829 above all), packaging, CD and the updater, and none of
it waits on P6 or P7.

**Windows in the first release.** Owner decision: Windows ships in the first release. A viewer
release keeps that. If the Windows player (DEV-829) turns out long, the fallback is a Linux-only
viewer `0.1.0` with Windows in `0.2.0`. Decide that when DEV-829 has a spike result, not now.

## 3. Update method

### Options

| | (a) AppImageUpdate / zsync | (b) Our own updater (signed feed) | (c1) Velopack | (c2) dist + axoupdater | (c3) `self_update` crate | (d) MSIX / winget |
| --- | --- | --- | --- | --- | --- | --- |
| Linux AppImage | Yes: delta via zsync; update info embedded with `appimagetool -u` | Yes: full download, verify, atomic rename over `$APPIMAGE` | Yes: produces the AppImage and replaces it | No AppImage; shell-installer binaries only | Archives only (`.tar.gz`/`.zip`), replaces the running exe | — |
| Windows | No | Yes: per-user folder swap (opencode-rune `windows.rs` + `win-install`) or re-run the installer | Yes: its Setup.exe, per-user, no UAC, ~2 s apply, deltas | PowerShell installer + updater exe; no GUI installer | Replaces the exe only; DLLs and sidecars are on you | MSIX auto-updates via App Installer; winget updates only when the user runs it |
| Authenticity | GPG signature embedded in the AppImage, checked by AppImageUpdate | **ed25519 over the feed + SHA-256 per file**; Authenticode on top when Windows is signed | HTTPS + hashes in `releases.<channel>.json`; relies on OS code signing (none on Linux) | HTTPS + GitHub; no artifact signatures by default | zipsign (ed25519) on archives | MSIX signature (cert required) |
| Channels | Per update-info string | Feed per channel | `releases.<channel>.json` | No | No | Separate packages |
| In-app UI | External tool or a C++ lib | Ours (Rune) | Rust SDK (`velopack` crate), our UI | CLI | Library, our UI | OS |
| Fit | Linux only; C++ tooling; the AppImage community tools are thinly maintained | Full control; matches the planned DEV-824; most code to write | Good fit technically; adds a .NET CLI (`vpk`) to CI and its own install layout (`Update.exe`), and no signature on Linux | Built for CLIs | Built for CLIs; no multi-file installs | Sandbox clashes with child processes (yt-dlp, Streamlink, the worker); needs a cert |

opencode-rune's `features/updater` (8.9k lines, MIT, read at the scratch clone):
- **Reusable as is, or nearly:** the feed protocol and decision rules (`protocol.rs`: schema 1,
  `targets.<os-arch>` with `url`, `size`, `sha256`, `rollout_percent`, `required`), the
  download-and-hash engine with ETag revalidation (`engine.rs`), the start policy (`policy.rs`:
  never in headless or scratch-root runs), the state machine (`machine.rs`) and the Windows
  per-user folder swap with a KTM transaction and a plain fallback (`windows.rs`,
  `windows/bundle.rs`, `apply.rs`, plus `crates/win-install` for the per-user install, receipt
  and uninstall entry).
- **Not reusable as is:**
  - It reads Anomaly's own release service (`anoma.ly/release`), not GitHub Releases.
  - Its **Linux path only opens the download link**. `linux.rs` never replaces the AppImage,
    although the crate's top doc says it does.
  - Trust is HTTPS plus the manifest's SHA-256, plus Authenticode on Windows (an
    `EXPECTED_PUBLISHER` certificate) and codesign on macOS. **There is no signature over the
    feed itself**, so an unsigned Windows build or a Linux build has nothing but HTTPS.
  - It depends on seven opencode crates (kernel, platform, storage, i18n, net-trust,
    browser-policy, harness-log) and draws through a Luau plugin. Copy the files and port them;
    don't depend on the crate.
- **Licence:** MIT. Copy with the notice, as `ghost-kernel` already does (`LICENSE.opencode-rune`).

### Recommendation: (b), our own updater on a signed GitHub Releases feed

**Feed**
- Each release attaches `latest.json` (one per channel: `stable.json`, `beta.json`) using
  opencode's schema 1, plus `latest.json.minisig`.
- The app fetches
  `https://github.com/<owner>/ghost-tv/releases/latest/download/stable.json`. That URL always
  resolves to the newest non-prerelease. Beta reads a fixed `beta.json` URL that the release
  workflow updates.
- The download page (DEV-826) reads the same file, so the page and the app agree.

**Verify**
1. Check the feed's **minisign (ed25519) signature** against the public key compiled into the
   app. The `minisign-verify` crate is tiny and has no dependencies. The `ed25519-dalek` crate
   works too.
2. Check the artifact's size and SHA-256 from the signed feed.
3. On Windows, once signed (DEV-835), also check Authenticode, as opencode does.

The signature means a compromised GitHub account or CDN can't push a build without the signing
key.

**Apply**
- **Linux:**
  - Download into a `0700` folder beside `$APPIMAGE`, so it's on the same filesystem.
  - `chmod +x`, then `rename(2)` over `$APPIMAGE`. The running process keeps its mounted image.
  - Offer Restart, which execs the new `$APPIMAGE`.
  - If `$APPIMAGE` isn't writable, or under Flatpak/Snap, or when it's a bare `cargo` binary:
    show "update available" with the download link (opencode's behaviour).
  - Skip zsync deltas for now. The AppImage is mostly libmpv and FFmpeg; revisit only if
    download size hurts.
- **Windows:** opencode's model.
  - The per-user install lives in `%LOCALAPPDATA%\Programs\ghost-tv`.
  - The update is a zip of the install folder. It's staged beside the folder, and the folders
    are swapped after the app exits, by the new exe started as `--apply-update`.
  - This avoids re-running an installer and UAC, and the swap restores the old folder on failure.
  - The first install is a small setup `.exe`: opencode has `apps/installer` and `win-install`.
    That answers DEV-835's format question with "our own per-user setup", or NSIS if that's
    simpler to start.

**Settings and behaviour**
- Check 10 s after launch, then every 6 hours, not opencode's 10 minutes.
- Settings › General › "Check for updates" (on) and "Update channel" (Stable/Beta).
- The shell shows an "Update ready" notice, and the palette gets "Check for updates".
- Never in debug builds, headless runs or smoke runs. A debug feed override for loopback testing
  (opencode's `*_UPDATE_FEED`).

**Rollback**
- **Linux:** keep the previous AppImage as `<name>.previous` until the new version has started
  once. The new version deletes it after a clean start, or the next launch of the old file can
  offer to restore it.
- **Windows:** the swap keeps `.old-<pid>` until the new folder is in place (opencode's `bundle.rs`).
- **A bad release:** publish a newer version that fixes it (versions only go forward). For an
  emergency, `required: true` with `rollout_percent` lets the feed pull everyone forward. Don't
  build downgrades.

**Keys**
- One minisign key pair for releases. The secret key is encrypted with a passphrase; both go in
  the GitHub Actions `release` environment, which only runs from tags on master. The public key
  is compiled into the app.
- Keep an offline backup of the secret key (a password manager plus a paper copy).
- Compile in **two** public keys from the start: the current one and a cold spare whose secret
  stays offline. Then a leaked key can be rotated by a release signed with the spare.
- The feed signature also covers the download page's checksums.

**How the streamer tools arrive "as an update"**
- A later release (say `0.2.0` or whenever P7 is done) is built with the `streamer-tools`
  feature, the host-service binary is packaged beside the worker, and the updater installs it like
  any other version.
- Users see nothing new until they turn on Settings › Streamer tools, which is still off by
  default (decision 5).
- The `settings.json` key already exists in the viewer build, so no migration is needed.
- No add-on download, no second artifact, no plugin system.

**Effort for DEV-824 + DEV-837 on this design:** M, about 4–6 days with tests:
- the feed, verify and engine port: about 1.5 days;
- the Linux apply and the UI: about 1 day;
- the Windows folder swap and setup from opencode: about 2–3 days, mostly testing on Windows.

## 4. Versioning

- The app is already `0.0.1` (`apps/desktop/Cargo.toml`, the badge shows `v0.0.1`). The crates
  mix `0.0.1` and `0.1.0`, and there are no tags.
- In semver, any `0.y.z` may break anything. Inside 0.x, by convention, `0.y` is the "minor that
  may break" and `z` is fixes. Neither `0.0.1` nor `0.1.0` promises stability.
- **Recommendation: tag the first public build `v0.1.0`** and call it a viewer preview in the
  notes. Reasons:
  - With `0.0.z`, every release is a patch bump under release-please's default pre-1.0 rules,
    and the "feature vs fix" signal is lost.
  - DEV-820 already says "start at 0.1.0".
  - `0.1.0` reads as "first usable release", not "a test build".
- If the owner prefers `v0.0.1`, it works. Next would be `0.0.2`…, and then `0.1.0` when the
  streamer tools ship. The cost is only that semantics.
- The streamer-tools release would be **`0.2.0`**, or `0.1.0` if the viewer starts at `0.0.1`.
  `1.0.0` is for when the owner wants to promise settings and data compatibility.

**Mechanics (DEV-820, unchanged by viewer-first)**
- Conventional PR titles are enforced by a CI check. Squash merges make the title the commit.
- release-please keeps a release PR open that bumps one version: the workspace
  `[workspace.package] version`, which the app and crates inherit, and the
  `sidecars/youtube-worker/package.json` (`extra-files`).
- It writes `CHANGELOG.md` from `feat:`/`fix:` commits. Merging the PR tags `vX.Y.Z`, and the
  tag runs the release workflow (DEV-821).
- `bump-minor-pre-major` keeps `feat:` as a minor bump in 0.x.
- **Beta:** tag `vX.Y.Z-beta.N` by hand (or on a release-please prerelease branch). The workflow
  marks it a GitHub prerelease and updates `beta.json` only.
- **Changelog scope:** streamer-tools commits land in master during 0.1.x. Give them a scope
  (`feat(stream): …`) and hide that section in the viewer changelog (release-please
  `changelog-sections`), so viewer notes don't advertise features that aren't in the build.

## 5. Wait for P7, or ship the viewer first?

### Where P6 and P7 stand (Linear, today)

- **P6.0 Shared crates:** DEV-816 Todo. It blocks every P6 module.
- **P6a, P6b, P6c:** about 35 issues. The decisions are closed; **every port is Backlog**
  (giveaways, widgets, hosting, rewards, whispers, moderation, Home, ledger, imports, reports, FX,
  picker, ante, calls, hunts, catalog, Bonus Hunt widget, and the whole chat module).
- **P7:** DEV-703, DEV-704, DEV-775, DEV-814, all Backlog. Its 43% progress is three closed
  decisions.
- **R1 today:** 1 of 28 done (the closed DEV-678).

The current plan therefore puts the first release behind every port in P6 and the P7 reconcile.
The plan sizes P6 at "L overall (~17 steps)" and P7 at "M–L", and the issue list has grown past
that. Most of R1 doesn't depend on any of it.

### Recommendation: viewer first

Proposed sequence (sizes are rough, for one agent-assisted developer):

| Step | Work | Size |
| --- | --- | --- |
| V0 | Owner decisions: version name (0.1.0 vs 0.0.1), licence (DEV-818), Windows installer and signing (DEV-835), yt-dlp/Streamlink approach (DEV-823, from the bundled-runtime research), whether Windows must be in the first release or may follow | — |
| V1 | `streamer-tools` Cargo feature + CI `--no-default-features` job (§1) | S, ½ day |
| V2 | In parallel: DEV-822 client id; DEV-820 release-please + PR-title check; DEV-699 P8 worker on Bun compiled; DEV-817 audit → DEV-818 licence + notices | S each, ~3–4 days total |
| V3 | DEV-714 AppImage (with bundled libmpv per the bundled-runtime research) + DEV-823; DEV-825 release-mode check (viewer parts only) | M, ~3–5 days |
| V4 | DEV-821 release workflow (Linux first) + DEV-715/716 Sentry uploads; DEV-824 updater (feed, signing, AppImage apply) | M, ~5–7 days |
| V5 | Windows: DEV-828 CI → DEV-832, DEV-831, DEV-833 (no tray), DEV-834 (worker only) → DEV-830 → **DEV-829 player** → DEV-836 installer, DEV-837 updater, DEV-838 PDBs | L, ~3–5 weeks; DEV-829 is the risk |
| V6 | DEV-826 download page, DEV-819 public repo, DEV-827 smoke test on clean Linux + Windows → **tag v0.1.0 (viewer)** | S–M |
| Then | P6 → P7 continue on master behind the feature; each viewer fix ships as 0.1.z. When P7 (and ideally P7.5) is done: drop `--no-default-features` from the release, package the host service (Linux; `.exe` on Windows), tray on Windows (DEV-833's remainder), DEV-825's streamer checks → **0.2.0 with streamer tools** | — |

The first release lands in about 5–8 weeks with Windows, or 2–3 weeks Linux-only, instead of after
all of P6 and P7.

### Risks, and what to do about them

- **P6/P7 churn on a released viewer.**
  - P6 moves stream-legacy code into new modules and crates. Most of that is outside the viewer
    build.
  - P7 is the real risk. It changes the shared shell (one sign-in through `TokenSource`, modes in
    the guide and rail, settings sections, one account menu, Rosé Pine as the default theme), so
    it touches what viewers see.
  - Mitigation: P7's PRs keep the viewer scenes (45 today) under the snapshot gate. The release
    branch is master; there is no long-lived release branch. A viewer regression is a normal
    `fix:` release. Run the viewer smoke test (DEV-827's checklist) before every tag.
- **Feature-flag drift.** The `cfg(not(feature = "streamer-tools"))` build can break silently.
  - Mitigation: the CI job in §1 (clippy and tests without the feature).
  - Keep the `cfg` sites few: new P6 modules are just more `MODULES` rows behind the same `cfg`,
    with no `cfg` inside the modules.
  - Delete the feature when the streamer tools ship.
- **Twitch identity migration later.** The viewer signs in to Twitch in-process (keyring). When
  the streamer tools ship, decision 4 makes the host own the identity once they're on.
  - The viewer's tokens must survive, or the user must be asked once to sign in again.
  - DEV-703's `TokenSource` must cover "a released install with Local tokens turns streamer tools
    on". Add that as an acceptance line on DEV-703.
- **Settings and data compatibility.** From the first public release on, `settings.json`, the
  keyring service names and the XDG folders are a contract.
  - The name is settled (`ghost-tv`, decision 1; DEV-713 canceled), so they're stable.
  - P7's theme default change (Rosé Pine) must not override a user's saved theme.
- **Public repo with unreleased streamer and gambling code.** Going public exposes `sidecars/`,
  `modules/stream-legacy` and `docs/stream/` before they ship. That is a choice, not a blocker:
  the audit (DEV-817) covers them either way.
  - If the owner wants the Rainbet code private until it ships, viewer-first makes that question
    come earlier. Open question 4.
- **Support load.** Real users report yt-dlp breakage quickly, so the updater must be in the
  first release, not a follow-up. It is in the sequence above.
- **Windows player (DEV-829)** is unproven. It decides the date whether or not the streamer tools
  are in. Spike it first in V5.

### Linear changes (proposed; not made)

- **Rename the milestone** "R1 First release (0.1.0)" → "R1 First release: viewer (0.1.0)". Its
  description becomes "after the streamer-tools build flag, not after P7".
- **Add a milestone** "R2 Streamer tools release (0.2.0)" after P7 (or P7.5), holding:
  - DEV-834's host-service half: split it into "worker .exe" (R1) and "host service .exe" (R2);
  - DEV-833's tray and keep-running half: split it the same way;
  - DEV-825's streamer checks: a new R2 issue "Release-mode check: streamer tools";
  - a new issue "Package the host service in the AppImage and the Windows installer";
  - a new issue "Drop the `streamer-tools` build feature".
- **New issue in R1:** "Viewer build: `streamer-tools` Cargo feature (default on), CI job without
  it". It blocks DEV-714, DEV-821 and DEV-836.
- **Edit:**
  - DEV-825: drop "after P7".
  - DEV-714: "the host service" → worker only.
  - DEV-824: specify the minisign-signed feed on GitHub Releases, with stable and beta channels,
    and in-place AppImage replace (opencode's Linux path doesn't do it).
  - DEV-835: add "opencode-rune's per-user setup (`apps/installer`, `win-install`)" as an option.
  - DEV-703: add the acceptance line about migrating a released viewer's Local tokens.
  - DEV-820: the changelog hides the `stream` scope until R2.
- **Architecture plan §12:** change R1's row to the viewer release and add R2. Record the owner's
  decision in the decisions table once made.

## Open questions for the owner

1. **Viewer first?** Release the viewer now and the streamer tools as 0.2.0, instead of one
   release after P7?
2. **Version:** `v0.1.0` (recommended, matches DEV-820) or `v0.0.1`?
3. **Windows in the first release:** keep it, which means waiting on the Windows player (DEV-829),
   or ship Linux first and add Windows in the next minor once DEV-829 works?
4. **Public repo timing:** go public with the streamer and Rainbet code visible but unreleased, or
   hold some of it (for example `docs/stream/`, Rainbet reference data) until it ships?
5. **Update channels:** Stable only at first, or Stable + Beta from day one? (The recommended
   design supports both; Beta costs one more feed file.)
6. **Windows installer:** opencode-rune's per-user setup and folder-swap updates (recommended,
   because the updater reuses it), NSIS, or Velopack? And signing: Azure Trusted Signing or
   unsigned at first (SmartScreen warnings)?
7. **Signing key custody:** who holds the minisign secret key and its offline spare?
