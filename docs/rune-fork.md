# ghost-tv's Rune fork

## What it is

<https://github.com/quiet-ghost/rune> is a public fork of <https://github.com/anomalyco/rune> (MIT;
its `LICENSE` and notices are kept as they are). ghost-tv builds against one branch of it,
`ghost-tv-79a187d0-gpu-hold`: Rune's commit `79a187d0e481d638f6a61864063f94492e02ff04` plus
ghost-tv's own commits, nothing else. The branch `ghost-tv-79a187d0-app-layer` holds the same commits
but the last, and `ghost-tv-79a187d0` the same but the last two; older ghost-tv commits build from
them. The fork's `dev` is only GitHub's copy of upstream from when the fork was made and isn't used.
Actions are turned off there.

The fork exists only for patches ghost-tv needs and upstream doesn't have; keep it as small as
possible. No push goes upstream and nothing is opened there from it.

## The patches

| Commit subject                                               | What it does | Why ghost-tv needs it | Where it's used |
| ------------------------------------------------------------ | ------------ | --------------------- | --------------- |
| `let a compositor say its transparent window opens opaque`   | Adds `Compositor::opens_opaque`, false by default. On Linux a see-through window that says true comes on screen with a CPU-painted frame, as an opaque one does, and the GPU takes over. About 20 lines of code, plus docs and three tests (two commits). | Without it the first frame waits for Vulkan. | `Punch`, in `crates/mpv-surface/src/native/punch.rs` |
| `feat(windows): let an app show its own video on the window's layers` | Windows only. Adds `AppLayer` and `NativeSurface::set_app_layer`: the window puts an app's swap chain on the layer under its interface that it has for Rune's own clips, while the video's place holds still. About 140 lines of code, plus docs and seven tests. | Without it every video frame is pushed to a `NativeSurface`, and each push redraws the window. | `crates/mpv-surface/src/native/windows.rs` (the layer) and `native/d3d.rs` (which sets it) |
| `feat(linux): let an app hold a window on the CPU while it is in the graphics driver` | Adds `hold_gpu` and `GpuHold`. While a hold is alive, a Linux window that opened on the CPU stays there, fully live. In an app that has taken one, a CPU frame that needs a GPU-only part is painted without it instead of keeping the last frame (not Slug text, unfillable outline glyphs or unknown kinds; ghost-tv draws none). About 60 lines of code, plus docs and five tests. | Without it the hand-over to Vulkan waits on a driver lock that mpv's start holds, and the interface stops answering. | `crates/ghost-player/src/engine.rs` and `crates/mpv-surface/src/lib.rs` |

The first patch leaves Windows, macOS, the web, and see-through windows that don't say so as they
were. The second is Windows only, and leaves Rune's clips and surfaces with no app layer as they
were. The third leaves Windows, macOS, the web, and apps that take no hold as they were. One known
limit of the first: a window that opens this way isn't told whether the compositor can blur behind it
(`Cx::window_backdrop_supported` stays false unless the app asks for a blurred backdrop); ghost-tv
doesn't ask.

## Rules

- Every Rune entry in `Cargo.toml` (3 dependencies, 8 patches) names the fork and one full
  40-character rev. `npm run guardrails` checks this, in the manifests and `Cargo.lock`.
- Never rewrite, force-push or delete a branch of the fork: older ghost-tv commits build from its
  revs.
- Adding or changing a patch is a new commit on top of the current branch, never an amended or
  squashed one.
- A new base gets a new branch named after it, `ghost-tv-<first 8 of the base>`. A patch that has to
  stay apart from the current branch also gets one, started from it and named
  `ghost-tv-<first 8 of the base>-<what it adds>`.

## Adding or changing a patch

1. Commit on the current branch, or a new one ([rules](#rules)). Follow Rune's `AGENTS.md`, with a
   test and a `changelog/unreleased` entry.
2. Run Rune's tests for the area (`cargo test -p rune --lib window::`). The second patch's are
   built on Windows only, and ghost-tv's CI runs none of Rune's: run them on a Windows PC. Some of
   Rune's own tests need a desktop or an idle machine and fail without the patches too: compare
   with the base commit before blaming a patch.
3. Push, put the new rev in all 11 entries, run `cargo update -p rune`, and check that the
   `Cargo.lock` diff is only the source lines.
4. Add or update its row above, then run the [checks](#checks-after-a-change-of-rev).

## Taking a newer Rune

```sh
git clone https://github.com/quiet-ghost/rune
cd rune
git remote add upstream https://github.com/anomalyco/rune
git fetch upstream
git switch -c ghost-tv-<short> <new base>
git cherry-pick 79a187d0..origin/ghost-tv-79a187d0-gpu-hold   # the old base to the current branch
# resolve any conflicts, then test
git push -u origin ghost-tv-<short>
```

Then, in ghost-tv:

- change the rev everywhere, and run `cargo update -p rune`;
- update the 8 patch entries if upstream added, dropped or renamed any (the list is
  `[patch.crates-io]` in Rune's root `Cargo.toml`);
- make `rust-toolchain.toml` match Rune's;
- change the branch and base named in this file.

Expect conflicts. On 25 December 2026 the first patch did not apply by itself to upstream's `dev` at
`fe9b5cfd54` (6,304 commits after the base above): the window code had moved to
`crates/rune-host`. Redone by hand there it was about 25 lines in 6 files, and it compiled with its
three tests passing; it wasn't tried in a window. The larger work in that update is ghost-tv's own:
upstream no longer uses `wgpu`, whose types `crates/mpv-surface` uses for its hole and its shared
frames, and has no `[patch.crates-io]` table left. For the second patch, the window's layer code is
in `crates/rune-host/src/window/win32/video_layer.rs`, surfaces in `crates/rune-media-surface` and
the layer's types in `crates/rune-media-av`; it wasn't tried there. The third wasn't tried there.

## Checks after a change of rev

- `cargo clippy` and `cargo test` as in `AGENTS.md`, `npm run guardrails` and `npm run lint`.
- `scripts/notices`.
- `scripts/linux/start-check.ts` passes ([development.md](development.md#checks)), on an NVIDIA card
  too.
- `scripts/snap-diff --max-percent 0` for a patch; a new base may move glyph pixels.
- CI on Windows. It runs `scripts/windows/native-video-check.ts`, which drives the second patch in
  a real window.
- By hand on a Windows PC, native video ([development.md](development.md#native-video-windows)):
  the video stays on its layer while it rests, the window draws it while it moves, and neither
  change flashes. `RUNE_VIDEO_LOG=1` prints each step to and from the layer.
- By hand on Linux Wayland, the opening speed. Run a release build with `WAYLAND_DEBUG=client` and
  look at the first `wl_surface.attach`: its buffer must come from `wl_shm_pool.create_buffer`
  (painted on the CPU), not from `zwp_linux_buffer_params_v1` (the GPU). The 1x1 `wl_shm` buffer is
  the black backdrop, not a frame.
- Also by hand, watch the start and a video for a black or see-through flash, in light and dark, at
  a fractional scale.

## Dropping the fork

Drop it when upstream has an equivalent of every patch, or when ghost-tv no longer needs them. What
to look for:

- One like `opens_opaque` on its `Compositor` trait.
- A public way for an app to put its own swap chain on the window's video layer (`set_app_layer`,
  `AppLayer`). At `fe9b5cfd54` upstream's surfaces have a `SurfaceVideoSource` trait, hidden from
  its docs, but the window layers only Rune's own clips.
- A public way like `hold_gpu` to keep a window on the CPU while other work of the app's is in the
  graphics driver, or a hand-over that never waits on the driver on the interface's thread.

Then:

1. Point the 11 entries back at `anomalyco/rune`, at a rev that has the equivalents.
2. Change `RUNE_REPO` in `scripts/arch-check.ts`.
3. Adapt `punch.rs`, `native/windows.rs`, `mpv-surface`'s `lib.rs` and `ghost-player`'s `engine.rs` to
   upstream's names.
4. Update the Rune paragraph in `licenses/notices.md`, and `docs/stream/AGENTS.md`.
5. Delete this file and the links to it.

Leave the fork repository in place: older ghost-tv commits still build from it.
