# Blood player experiment

A side-by-side video player: Blood owns lifecycle, settings, input and telemetry, while libmpv,
linked in-process through a small C bridge, decodes and presents into an X11 window. It measures a
**rendering path**, not a language, and is not a claim about GPU cost. The app is unaffected.

## Prerequisites

Linux x86_64 on an NVIDIA desktop (X11 or Xwayland) with:

- libmpv 0.42.0 and libX11 with headers, Blood 0.0.19, `/usr/bin/python3` 3.10 or newer,
  `ffmpeg` with libx264
- for `bench` and `smoke`: Sway, Xwayland, `/dev/dri/renderD128`
- for `smoke` only: `grim`, and Pillow for `/usr/bin/python3`
- for `bench` only: the repository's Rust toolchain, the `mpv` command, optionally `nvidia-smi`

## Run

```sh
cd experiments/blood
./run                  # interactive, muted
./run --audio          # interactive, audible: the only way this experiment makes sound
./run bench            # measure the Blood, Rust and standalone mpv arms
./run smoke NEW_DIR    # check control dispatch and save preview PNGs; NEW_DIR must not exist yet
```

The launcher builds what it needs; `bench` also builds mpv-surface's `spike` example in release
mode. No media paths or URLs are accepted: the only input is a generated 15 s `fixture.mp4`
(1920x1080, 30 fps H.264, 440 Hz AAC tone). To make the same clip for a manual run:

```sh
ffmpeg -nostdin -v error -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi \
  -i sine=frequency=440:sample_rate=48000 -t 15 -c:v libx264 -preset veryfast \
  -pix_fmt yuv420p -threads 4 -c:a aac fixture.mp4
```

| Key | Action |
|---|---|
| Space | pause or resume |
| Left / Right | seek 2 s back or forward, exact |
| Q, Esc, close button | quit |

`smoke` sends these actions to Blood's dispatch over mpv's IPC. It does not test physical X11 key
presses or the window manager's close button.

End of file also quits. Each second it prints state, position, the VO, GPU context and decoder in
use, window size and drop counters; what mpv cannot supply shows as unavailable, not zero.

## Safety

- Players get a private working directory, `HOME` and XDG folders: no mpv config, scripts, ytdl,
  ghost-tv settings or keyring.
- `bench` and `smoke` run inside a private headless Sway, so they take no focus. Interactive
  runs open a window on your desktop.
- Every visible run lasts under 20 s, paused or not.
- GPU runs take a lock at `/tmp/opencode/ghost-tv-gpu.lock`. If it is held, the launcher fails
  at once; run it again when the other run ends.

## Check the code

```sh
cd experiments/blood
blood check && blood test && blood lint
blood build -o /tmp/opencode/ghost-tv-blood-player
/usr/bin/python3 -B -m unittest test_bench
```

Run `unset ARGV0` first in shells that set it (AppImage terminals), or toolchain proxies misfire.

## What is compared, and why

| Arm | Path to the screen |
|---|---|
| `blood` | libmpv `vo=gpu` (OpenGL, `x11egl`) draws in a child of our X11 window |
| `mpv` | standalone mpv with matching settings: the same path without a host program |
| `rust` | `spike`: libmpv render API, GPU copy or CPU readback, then Rune composes it |

mpv letterboxes natively in the first two, and Blood never draws or copies a frame. The Rust path
must get the frame into Rune's UI. On Linux's GPU path, GL renders, Vulkan
blits into a linear dmabuf and Rune copies that on the GPU. On Windows, GL renders through
`WGL_NV_DX_interop2` into D3D11, and D3D12 receives a copy. The GPU path renders at the wanted
element size; the CPU fallback reads back the video fitted into it, never upscaled. In return
Rune can clip the video and draw UI over it, which a bare child window does not offer.

## Reading the numbers

Each arm gets a fresh GPU-backed private Sway at 1280x720@60, scale 1, and all three are forced
onto X11 (Xwayland). Xwayland first gets 1 s to settle after startup. The arm then idles 4 s before
launch as a compositor-only baseline, warms up for about 3 s of real playback, plays for 4 s,
settles for 1 s and stays paused for 4 s. Samples are 1 s apart.

Each arm prints one JSON object on stdout. Its `path` is the path that actually ran; comparing
different paths is the point. A CPU readback from the Rust arm is an unexpected fallback: it is
not comparable with GPU-only results, and the summary highlights it.

- **CPU:** `/proc` ticks as a percentage of one core, separately for the player, Sway and the
  private Xwayland (noted if unavailable). None of these is a whole-app total.
- **GPU:** utilization, decoder use and power for all of GPU 0. These are device-wide values, not
  per-process counters like Windows' 3D engine figures. Other work contaminates them, and nothing
  here attributes them to the player.
- **Frames and interval p50/p95:** fresh decoded frames mpv scheduled to its VO, from
  `dump-stats`. Not display scanout, and not Rune window draws.
- **Drops:** VO and decoder counters, reported as separate deltas.
- **Size:** the window area from Sway and mpv's OSD size. The Rust render target is a separate
  fixed 1280x720. Rust's own lines report frames pushed and Rune draws.

Comparisons are descriptive: one short run, one clip, one GPU, and no audio output cost
(`ao=null`). Compare only when size, decoder and audio settings match and the expected paths are
confirmed.

## Windows, by hand

The harness is Linux only. Nothing in this section has been run or verified, and it claims no
Windows support. Use the same generated `fixture.mp4` on one device with the same display settings
for every player. Pair `play` with standalone mpv: both muted on the same system audio output.

- **Size:** match 1280x720 physical pixels of video, not DPI-scaled points. Set display scale to
  100% or measure the client area, and record what each player actually renders.
- **Timing:** 4 s idle baseline, 3 s warm-up from the first moving frame, then 4 s playing. Where
  pause works, also 1 s to settle and 4 s paused. Sample once a second.
- **Limit:** give `play` `--secs 13`; end every other visible run within 18 s.
- **Record:** decoder, VO or frame path, output size, per-process CPU, GPU 3D, video decode and
  copy engines, and dropped frames. Mark whatever a player does not report as unavailable.

| Player | How | Caveats |
|---|---|---|
| Current Rust path | `play` example, set up as in [`docs/windows-port.md`](../../docs/windows-port.md); run with `--release` and `--secs 13`; record `gpu-only` or `readback` | muted through the system audio output; no pause controls, so compare playing only |
| Standalone mpv | `mpv --no-config --mute=yes --hwdec=auto-safe --geometry=1280x720 --no-border fixture.mp4` | no `--ao=null`, to match `play`; check the actual size, decoder and VO |
| Blood HWND | not written; it would pass a native child window to libmpv as `wid` | nothing to measure yet |
| VLC | optional local-file reference | different decoder and renderer |

A 4K 144 Hz windowed run belongs in a separate, later test on a real device with its own results.
Hand measurements sample differently from the Linux harness, so do not set the two side by side.

## Missing, and next

Blood 0.0.19's `pkg/ui` cannot take external video on Linux: the shell's external upload stubs
return 0, and the native external sources in `gpu/abi.blood` cover Metal, PixelBuffer and Surface
only. Embedding in a Blood UI needs Linux external image imports there; uploading pixels through
the CPU would not test the path of interest.

Next slice: review measured evidence, then choose between a native child window under a Blood UI
and adding those imports.
