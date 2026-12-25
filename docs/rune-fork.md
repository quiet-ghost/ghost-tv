# ghost-tv's Rune fork

## What it is

<https://github.com/quiet-ghost/rune> is a public fork of <https://github.com/anomalyco/rune> (MIT;
its `LICENSE` and notices are kept as they are). ghost-tv builds against one branch of it,
`ghost-tv-79a187d0`: Rune's commit `79a187d0e481d638f6a61864063f94492e02ff04` plus ghost-tv's own
commits, nothing else. Its other branch, `dev`, is only GitHub's copy of upstream from when the fork
was made and isn't used. Actions are turned off there.

The fork exists only for patches ghost-tv needs and upstream doesn't have; keep it as small as
possible. No push goes upstream and nothing is opened there from it.

## The patches

| Commit subject                                               | What it does | Why ghost-tv needs it | Where it's used |
| ------------------------------------------------------------ | ------------ | --------------------- | --------------- |
| `let a compositor say its transparent window opens opaque`   | Adds `Compositor::opens_opaque`, false by default. On Linux a see-through window that says true comes on screen with a CPU-painted frame, as an opaque one does, and the GPU takes over. About 20 lines of code, plus docs and three tests (two commits). | Without it the first frame waits for Vulkan. | `Punch`, in `crates/mpv-surface/src/native/punch.rs` |

Windows, macOS, the web, and see-through windows that don't say so are unchanged. One known limit: a
window that opens this way isn't told whether the compositor can blur behind it
(`Cx::window_backdrop_supported` stays false unless the app asks for a blurred backdrop); ghost-tv
doesn't ask.

## Rules

- Every Rune entry in `Cargo.toml` (3 dependencies, 8 patches) names the fork and one full
  40-character rev. `npm run guardrails` checks this, in the manifests and `Cargo.lock`.
- Never force-push or delete a branch of the fork: older ghost-tv commits build from its revs.
- A new base gets a new branch named after it, `ghost-tv-<first 8 of the base>`.

## Adding or changing a patch

1. Commit on the branch. Follow Rune's `AGENTS.md`, with a test and a `changelog/unreleased` entry.
2. Run Rune's tests for the area (`cargo test -p rune --lib window::`). Some of Rune's own tests
   need a desktop or an idle machine and fail without the patches too: compare with the base commit
   before blaming a patch.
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
git cherry-pick 79a187d0..origin/ghost-tv-79a187d0   # the old base to the old branch
# resolve any conflicts, then test
git push -u origin ghost-tv-<short>
```

Then, in ghost-tv:

- change the rev everywhere, and run `cargo update -p rune`;
- update the 8 patch entries if upstream added, dropped or renamed any (the list is
  `[patch.crates-io]` in Rune's root `Cargo.toml`);
- make `rust-toolchain.toml` match Rune's;
- change the branch and base named in this file.

Expect conflicts. On 25 December 2026 the patch did not apply by itself to upstream's `dev` at
`fe9b5cfd54` (6,304 commits after the base above): the window code had moved to
`crates/rune-host`. Redone by hand there it was about 25 lines in 6 files, and it compiled with its
three tests passing; it wasn't tried in a window. The larger work in that update is ghost-tv's own:
upstream no longer uses `wgpu`, whose types `crates/mpv-surface` uses for its hole and its shared
frames, and has no `[patch.crates-io]` table left.

## Checks after a change of rev

- `cargo clippy` and `cargo test` as in `AGENTS.md`, `npm run guardrails` and `npm run lint`.
- `scripts/notices`.
- `scripts/snap-diff --max-percent 0` for a patch; a new base may move glyph pixels.
- CI on Windows.
- By hand on Linux Wayland, the opening speed. Run a release build with `WAYLAND_DEBUG=client` and
  look at the first `wl_surface.attach`: its buffer must come from `wl_shm_pool.create_buffer`
  (painted on the CPU), not from `zwp_linux_buffer_params_v1` (the GPU). The 1x1 `wl_shm` buffer is
  the black backdrop, not a frame.
- Also by hand, watch the start and a video for a black or see-through flash, in light and dark, at
  a fractional scale.

## Dropping the fork

Drop it when upstream has an equivalent of every patch (search its `Compositor` trait for one like
`opens_opaque`), or when ghost-tv no longer needs them:

1. Point the 11 entries back at `anomalyco/rune`, at a rev that has the equivalents.
2. Change `RUNE_REPO` in `scripts/arch-check.ts`.
3. Adapt `punch.rs` to upstream's name.
4. Update the Rune paragraph in `licenses/notices.md`, and `docs/stream/AGENTS.md`.
5. Delete this file and the links to it.

Leave the fork repository in place: older ghost-tv commits still build from it.
