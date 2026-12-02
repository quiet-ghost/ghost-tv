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
| ghost-update | yes | unit and loopback tests (the folder swap's logic; real-machine checks in docs/releasing.md) | — | DEV-837 |
| ghost-sys | yes | 2 pass | a stopgap backend: `terminate` kills the child (no clean stop) and logs it, `end_with_parent` does nothing (Job Objects) | DEV-832 |
| mpv-surface | yes | unit tests pass; a test pattern plays headless (below) | the GPU-only path needs a GPU, so CI runs only the readback path | DEV-829 (libmpv DLL: DEV-840) |
| browser-signin | yes (check) | not run | its own code: Linux keyring (v10/v11 cookies), `HOME`/`XDG_CONFIG_HOME` profile discovery | DEV-830, DEV-832 |
| twitch-core | yes (check) | not run | needs browser-signin's Windows cookie import | DEV-830 |
| ghost-player | **no** | — | `engine.rs` uses `std::os::fd` (the `Pipe` seam already has a Windows type) | DEV-829 |
| ghost-module-youtube | **no** | — | needs ghost-player. Its own code: the cookie file uses `OpenOptionsExt::mode` and `XDG_RUNTIME_DIR` | DEV-829, DEV-833 |
| ghost-module-twitch | **no** | — | needs ghost-sys and ghost-player. Its own code: `xdg-open`, Unix file modes and `std::os::fd` in the relay | DEV-829, DEV-832, DEV-833 |
| ghost-tv (apps/desktop) | **no** | — | needs all of the above. Its own code: XDG paths, the vault in the Secret Service | DEV-831, DEV-833 |

Since DEV-829, ghost-player is the only crate that fails to compile itself. The modules and the app
stop at it, so the compiler has not checked their own code on Windows yet. The "its own code"
entries come from reading the source, and more errors may show once ghost-player builds.

## The player on Windows (DEV-829)

mpv-surface renders with libmpv's OpenGL renderer on a hidden WGL context. Frames reach Rune by
one of two paths, and the player logs which on stderr (`mpv-surface: frames stay on the GPU …`
or `… copying frames through the CPU instead: <why>`):

- **GPU only:** GL renders into a D3D11 texture through `WGL_NV_DX_interop2`. D3D11 copies it into
  one of three textures shared by name, and Rune's D3D12 device copies that one
  (`NativeSurface::push_shared`, with a shared release fence). The D3D11 device is made on the
  adapter Rune draws with (`adapter_luid`). The path starts once Rune has drawn a window with
  D3D12.
- **Readback:** `glReadPixels` into a byte frame. Used when the extension is missing, when GL and
  Rune are on different GPUs, when any step of the GPU path fails, or when `MPV_SURFACE_READBACK`
  is set.

libmpv is `libmpv-2.dll`, loaded at run time from beside the executable, from
`MPV_SURFACE_LIBMPV`, or from the path an embedder passes to `load_libmpv`. `PATH` is never
searched. The app will bundle a libmpv built in our CI (DEV-840). For testing,
`node scripts/fetch-libmpv-windows.ts` fetches mpv's own LGPL build (v0.42.0, pinned by SHA-256)
into `target/libmpv-windows/`.

CI has no GPU. The Windows job plays a generated test pattern headless with that libmpv and Mesa's
software GL, so it covers loading the DLL, the WGL context, mpv's renderer and the readback path.
It does not cover the GPU-only path, which needs a real GPU and a Rune window. To check playback
on a Windows machine:

```sh
node scripts/fetch-libmpv-windows.ts
cargo run -p mpv-surface --example zerocopy_probe          # GL, and whether WGL_NV_DX_interop2 works
cargo run -p mpv-surface --example play -- <file.mp4> --libmpv target/libmpv-windows --secs 20
```

`play` prints the frame path once a second: `gpu-only` or `readback`.

## Scripts and sidecars

| Part | On Windows | Blocker | Issue |
| --- | --- | --- | --- |
| YouTube worker: typecheck, lint, build | pass | — | — |
| YouTube worker tests, without the Linux keyring's | pass (18 files, 100 tests) | — | — |
| YouTube worker: `chromium-keyring.test.ts`, `browser-session.test.ts` | 3 of 20 fail | Tests fake `secret-tool` with a shell script. The worker protocol's `AbsolutePath` requires a leading `/`, so a `C:\…` profile folder is refused as an invalid request | DEV-830 |
| Guardrails (`npm run guardrails`) | pass | — | — |
| Stream sidecars: lint, format, typecheck, contract | pass | — | — |
| Stream sidecars: `bun test` | 562 pass, 10 fail | Host service tests assume POSIX file modes (0600) and paths, and SQLite files are still locked (`EBUSY`) at cleanup | DEV-845 |
| Host service: compile, smoke test | compiles; the smoke test fails | Shutdown by SIGTERM: the service exits with 143 and leaves `service.json` behind | DEV-845 |

Fixed while setting up the job (portable code that should already have worked): `build.ts` and
`worker-bundle.test.ts` turned file URLs into paths with `URL.pathname` (`/D:/…` on Windows), and
the worker bundle test passed `--import` a bare `D:\…` path. stream-legacy's `paths.rs` tests used
drive-less paths, which are not absolute on Windows.

Seen but not fixed here: the app starts the worker with `node --import <instrument.js path>`
(`apps/desktop/src/telemetry/mod.rs`). On Windows, Node needs a `file://` URL for `--import`
(DEV-833 or DEV-834).
