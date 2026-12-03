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
| mpv-surface | yes | unit tests pass (with the pipe's C runtime descriptors); a test pattern and a piped clip play headless (below) | the GPU-only path needs a GPU, so CI runs only the readback path | DEV-829 (libmpv DLL: DEV-840) |
| browser-signin | yes (check) | not run | its own code: Linux keyring (v10/v11 cookies), `HOME`/`XDG_CONFIG_HOME` profile discovery | DEV-830, DEV-832 |
| twitch-core | yes (check) | not run | needs browser-signin's Windows cookie import | DEV-830 |
| ghost-player | yes | 6 pass | — (piped streams: below) | DEV-858 |
| ghost-module-youtube | **no** | — | the cookie file's `OpenOptionsExt::mode` (`resolve.rs`; its test reads `PermissionsExt::mode`). Not compile errors: `XDG_RUNTIME_DIR` | DEV-833 |
| ghost-module-twitch | **no** | — | Streamlink's run config and config folder use `OpenOptionsExt::mode` and `DirBuilderExt::mode` (`relay.rs`). Not compile errors: `xdg-open`, `XDG_*` folders, ghost-sys's stopgap | DEV-832, DEV-833 |
| ghost-tv (apps/desktop) | **no** | — | only the two modules: with their mode calls left out, the app checks and passes clippy on Windows. Not compile errors: XDG paths, the vault in the Secret Service | DEV-831, DEV-833 |

Recorded 2026-12-02 with a local `cargo check --target x86_64-pc-windows-msvc` (and clippy): the
Unix file-mode calls above (one in the YouTube module and its test, two in the Twitch relay) are
the only compile errors left in the workspace. The modules write secrets to those files, so the
Windows side needs its own answer for who may read them, not just a `cfg` (DEV-833). The "not compile errors" entries come
from reading the source: they build, but do the Linux thing.

## The player on Windows (DEV-829)

mpv-surface renders with libmpv's OpenGL renderer on a hidden WGL context. Frames reach Rune by
one of two paths, and the player logs which on stderr (`mpv-surface: frames stay on the GPU …`
or `… copying frames through the CPU instead: <why>`):

- **GPU only:** GL renders into a D3D11 texture through `WGL_NV_DX_interop2`. D3D11 copies it into
  one of three textures shared by name, and Rune's D3D12 device copies that one
  (`NativeSurface::push_shared`, with a shared release fence). The D3D11 device is made on the
  adapter Rune draws with (`adapter_luid`). The path starts once Rune has drawn a window with
  D3D12.
- **Readback:** the same code as on Linux (`crates/mpv-surface/src/readback.rs`): a shader pass
  packs the frame as NV12, `glReadPixels` copies it into a pixel buffer, and the bytes are
  pushed once the GPU is done. If the WGL context can't do that (it needs GL 3.3) or the pass
  fails its self-test, `glReadPixels` reads BGRA and waits, as before. Used when the extension
  is missing, when GL and Rune are on different GPUs, when any step of the GPU path fails, or
  when `MPV_SURFACE_READBACK` is set to anything but `0`. Frames read back are rendered at the
  video's size inside the player, never larger.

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
