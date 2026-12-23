# Blood player experiment

A side-by-side video player: Blood owns lifecycle, settings, controls and telemetry, while libmpv,
linked in-process through a small C bridge, decodes and presents into an X11 window. It measures a
**rendering path**, not a language, and is not a claim about GPU cost. The app is unaffected: this
is not a port, and there is no Windows build or mini-player.

## Prerequisites

Linux x86_64 on an NVIDIA desktop (X11 or Xwayland) with:

- libmpv 0.42.0 and libX11 with headers, Blood 0.0.19, `/usr/bin/python3` 3.10 or newer,
  `ffmpeg` with libx264
- for `bench` and `smoke`: Sway, Xwayland, `/dev/dri/renderD128`
- for `smoke` only: `grim`, and Pillow for `/usr/bin/python3`
- for `bench` only: the repository's Rust toolchain, the `mpv` command and `xrandr`; optionally
  `glxinfo`, to confirm NVIDIA GL, and `nvidia-smi`

## Run

```sh
cd experiments/blood
./run                      # interactive, muted, stops after 15 s
./run --loop               # repeats until you press Q or close the window
./run --audio              # audible: the only way this experiment makes sound
./run --no-overlay         # no on-screen controls; keys still work
./run bench [CASE]         # measure; CASE is small (default), window60, window144 or uhd144
./run smoke NEW_DIR        # check the controls and save PNGs; NEW_DIR must not exist yet
```

`--loop`, `--audio` and `--no-overlay` combine in any order. No other arguments, media paths or
URLs are accepted. The only input is a generated, moving 15 s `fixture.mp4` (1920x1080, 30 fps
H.264, 440 Hz AAC tone). The launcher builds what it needs.

The built player takes the same three flags. The harness instead starts it as `--measure FD`,
optionally followed by one of `--no-overlay` or `--show-controls`.

## Controls

| Input | Action |
|---|---|
| `k`, Space, play button | pause or resume |
| Left / Right | seek 2 s back or forward, exact |
| Up / Down | volume up or down 5 percentage points, within 0 to 100 |
| `m`, speaker button | mute or unmute |
| Volume bar | set the volume |
| Seek bar | click or drag; one exact seek on release |
| `f`, corner button | fullscreen |
| Esc | leave fullscreen, otherwise quit |
| `q`, window close | quit |

Controls appear at start and on pointer motion or a key, hide about 1.8 s after the last input,
and stay while paused or dragging. A drag previews the target time, and dragging past either end
clamps to it. Seeks near the end stop half a second short of it. Clicks outside a control do
nothing. Without `--audio`, mute and volume change only
mpv's own state: its audio output stays `null`, so nothing can be heard.

End of file quits unless `--loop` is set. A status line with playback state, position, VO, GPU
context, decoder, window size and drop counters is printed each second; a value mpv cannot supply
shows as unavailable, not zero.

## How the controls are drawn

Blood lays the controls out in the window's physical pixels and builds them as ASS vector events.
The bridge hands that text to mpv's `osd-overlay` command, and mpv's VO composes it over the video
with libass. mpv's own on-screen controller, OSD bar and input handling are off.

- The controls add no per-frame video upload or readback. `hwdec` still says how frames were
  decoded; software decoding uploads them as usual.
- While playing with controls visible, progress refreshes four times a second. While hidden or
  paused there are no periodic overlay writes, only changes caused by input or playback state.
  Unchanged text is not resubmitted, and Blood does no work per video frame.
- libass is a subtitle renderer: no widgets, layout or hit testing. Blood computes all geometry,
  text uses system fonts, and visual effects are limited to what ASS can express.
- libass rendering and blending happen inside mpv, so their cost is part of the player's totals.
- If libmpv cannot take the overlay, the player stops with a message. Use `--no-overlay`.

Blood 0.0.19's `pkg/ui` cannot take external video on Linux: its external texture hooks are stubs.
Embedding the video in a Blood UI needs those imports first; uploading pixels through the CPU
would not test the path of interest.

## Safety

- Players get a private working directory, `HOME` and XDG folders: no mpv config, scripts, ytdl,
  ghost-tv settings or keyring.
- `bench` and `smoke` run inside a private headless Sway, so they take no focus. Interactive
  runs open a window on your desktop.
- Every visible run lasts under 20 s, paused or not, except `--loop`, which you asked for.
- GPU runs take a lock at `/tmp/opencode/ghost-tv-gpu.lock`, one per measurement. If it is held,
  the launcher fails at once; run it again when the other run ends.

## Check the code

```sh
cd experiments/blood
blood check && blood test && blood lint
blood build -o /tmp/opencode/ghost-tv-blood-player
/usr/bin/python3 -B -m unittest test_bench
```

Run `unset ARGV0` first in shells that set it (AppImage terminals), or toolchain proxies misfire.

## Smoke

`./run smoke NEW_DIR` runs the player in the private Sway at 1280x720, not floating. After checking
the compositor and the window's process, it sends X11 events (`XSendEvent`) to that window only,
checks the player's responses and the overlay status, and saves screenshots into `NEW_DIR`.

These events are synthetic: passing does not prove physical keyboard or mouse input, or how your
window manager handles close and fullscreen. Look at the PNGs to judge appearance.

The bridge reports each overlay submission in the mpv property `user-data/blood-overlay`
(`on:N` or `off:N`), which the harness reads over its inherited socket. Nothing listens on disk.

## Benchmark

```sh
./run bench small       # 1280x720@60 output, 1280x720 window
./run bench window60    # 3840x2160@60 output, 2560x1440 window
./run bench window144   # 3840x2160@144 output, 2560x1440 window
./run bench uhd144      # 3840x2160@144 output, 3840x2160 window
```

Each run prints one JSON object per arm on stdout; warnings go to stderr.

| Arm | What runs |
|---|---|
| `blood` | Blood player, `--no-overlay` |
| `hidden` | Blood player, controls auto-hide (they still show while paused) |
| `visible` | Blood player, `--show-controls` |
| `rust` | `spike`: libmpv render API, GPU copy or CPU readback, then Rune composes it |
| `mpv` | standalone mpv with matching settings, drawing straight to its own window |

`blood` against `mpv` compares the same video path with and without a host program. `hidden` and
`visible` against `blood` show what the controls add. The Blood and mpv arms let mpv draw and
letterbox natively; Rust must bring frames into Rune's UI, which in return can clip and draw over
them.

Each arm gets a fresh GPU-backed private Sway and is forced onto X11 (Xwayland). It records an
idle compositor baseline for 4 s, warms up for about 3 s of real playback, plays for 4 s, settles
for 1 s and stays paused for 4 s, sampling each second. Blood players are then quit through their
own handler (`script-message blood-key quit`): a raw IPC `quit` while paused can crash libmpv in VO
teardown.

The display is verified before each player starts:

- Sway's one output must report the case's size and refresh in `current_mode`, at scale 1.
- The mode `xrandr` marks `*` must have the same size and a rate within 0.5 Hz of the case's.

mpv's `display-fps` is recorded when supplied, not checked. `glxinfo` only classifies Xwayland's
GL; without it `gl` is null, the run is noted as not confirmed NVIDIA and `bench` exits with a
failure.

Each JSON object holds:

- **Setup:** `arm`, `case`, `size`, `hwdec`, `ao`, `path`, `display`, `display_mode` (`kind`,
  `sway`, `xwayland`), `display_fps`, `gl`, `video_codec`, `notes`.
- **`idle`, `playing`, `paused` samples:** `compositor_cpu_pct`, `xwayland_cpu_pct`,
  `cpu_pct_samples`, `gpu_util_pct`, `decoder_util_pct`, `power_w`.
- **`playing` and `paused` also:** `player_cpu_pct`, `window_s`, `media_s`, `dropped`,
  `decoder_dropped`, `frames_scheduled`; for Blood arms, `overlay_visible` and `overlay_calls`.
- **`playing` also:** `frames_per_s`, `interval_ms_p50`, `interval_ms_p95`.
- **`rune` (Rust arm):** `path`, `playing_pushes_per_s`, `playing_rune_draws_per_s`,
  `paused_rune_draws_per_s`.

For a result worth quoting:

1. Stop other GPU work, and leave the machine alone.
2. Run one case five times in a row into a new file:
   `for i in 1 2 3 4 5; do ./run bench small >>NEW_FILE.jsonl || break; done`
3. For each arm and metric, report the median of the five values, with the lowest and highest.
4. Read stderr. Drop a whole run that failed or was marked not comparable, and say so.

Compare only when size, refresh, decoder and audio settings match and each arm reports the
expected path. A Rust CPU readback is an unexpected fallback, not comparable with GPU-only results.
The Rust arm renders offscreen at its own target size, so check what it reports.

## Reading the numbers

- **CPU:** `/proc` ticks as a percentage of one core, separately for the player, Sway and the
  private Xwayland (noted if unavailable). None of these is a whole-app total.
- **GPU:** utilization, decoder use and power for all of GPU 0, including unrelated work. Not
  per-process, and nothing here attributes them to the player.
- **Frames and interval p50/p95:** fresh decoded frames mpv scheduled to its VO.
- **Drops:** VO and decoder counters, as separate deltas.
- **Draws:** overlay submissions (Blood updating its controls) and Rune draws (the Rust UI
  repainting) are separate counts. Neither is a count of video or presented frames.

The output, its resolution and its refresh rate belong to a **private virtual display**, not your
monitor. A case fails if the mode is unavailable rather than substituting another. Nothing measures
scanout, so these runs do not show that any path holds 144 Hz on a real screen. The clip stays
1080p30 in every case: larger cases test scaling and composition, not 4K or 144 fps video. One
short clip on one GPU with `ao=null` supports descriptive comparisons only.

## Windows, by hand

The harness is Linux only. Nothing in this section has been run or verified, and it claims no
Windows support. Use the same generated `fixture.mp4` on one device with the same display settings
for every player. Pair `play` with standalone mpv: both muted on the same system audio output.
To make the clip:

```sh
ffmpeg -nostdin -v error -f lavfi -i testsrc2=size=1920x1080:rate=30 -f lavfi \
  -i sine=frequency=440:sample_rate=48000 -t 15 -c:v libx264 -preset veryfast \
  -pix_fmt yuv420p -threads 4 -c:a aac fixture.mp4
```

- **Size:** match 1280x720 physical pixels of video, not DPI-scaled points. Set display scale to
  100% or measure the client area, and record what each player actually renders.
- **Larger sizes:** a 2560x1440 test on a 4K 144 Hz system means 2560x1440 physical pixels.
  `play` fixes its render target at 1280x720, so it cannot measure an identical larger target;
  enlarging its window does not give parity.
- **Timing:** 4 s idle baseline, 3 s warm-up from the first moving frame, then 4 s playing. Where
  pause works, also 1 s to settle and 4 s paused. Sample once a second.
- **Limit:** give `play` `--secs 13`; end every other visible run within 18 s.
- **Record:** decoder, VO or frame path, output size, per-process CPU, GPU 3D, video decode and
  copy engines, and dropped frames. Mark whatever a player does not report as unavailable.

| Player | How | Caveats |
|---|---|---|
| Current Rust path | `play` example, set up as in [`docs/windows-port.md`](../../docs/windows-port.md); run with `--release` and `--secs 13`; record `gpu-only` or `readback` | muted through the system audio output; no pause controls, so compare playing only |
| Standalone mpv | `mpv --no-config --mute=yes --hwdec=auto-safe --geometry=1280x720 --no-border fixture.mp4` | no `--ao=null`, to match `play`; check the actual size, decoder and VO |
| Blood HWND | not written | nothing to measure yet |
| VLC | optional local-file reference | different decoder and renderer |

A Windows bridge would have to own a Win32 parent window and pass a child to libmpv as `wid`, run
its message loop, turn keys, pointer, resize and close into the same event codes and cached window
state, do fullscreen itself, and submit the same overlay and status property. Blood's controls
would sit unchanged above that, but none of this has been tried.

Hand measurements sample differently from the Linux harness, so do not set the two side by side.
A real 4K 144 Hz windowed run belongs in a separate test on real hardware with its own results.