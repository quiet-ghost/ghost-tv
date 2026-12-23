# Blood player experiment

A side-by-side video player: Blood owns lifecycle, settings, controls and telemetry, while libmpv,
linked in-process through a small C bridge, decodes and presents into a native window. It measures a
**rendering path**, not a language, and is not a claim about GPU cost. The app is unaffected: this
is not a port. A separate [offline demo](#offline-demo) tries an in-app mini-player inside the lab.

Everything below describes Linux (X11) unless it says otherwise. For the experimental native Windows
prototype, see [Windows](#windows-experimental).

## Prerequisites

Linux x86_64 on an NVIDIA desktop (X11 or Xwayland) with:

- libmpv 0.42.0, libX11 and Cairo (with its Xlib surface) with headers, Blood 0.0.19,
  `/usr/bin/python3` 3.10 or newer, `ffmpeg` with libx264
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
optionally followed by one of `--no-overlay` or `--show-controls`. The offline demo has its own
[commands](#offline-demo).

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

## Offline demo

Browse, search and queue a small local collection, watch a clip, carry it into a draggable in-app
mini-player and bring it back. It runs on Linux and [Windows](windows/README.md#offline-demo) without
reaching any website.

```sh
cd experiments/blood
./run --demo                  # muted; stays until you quit or close the window
./run --demo --loop --audio   # start with single-clip loop on, with sound
./run demo-smoke NEW_DIR      # automated playback check at a small size; NEW_DIR must not exist yet
./run nav-smoke NEW_DIR       # automated navigation check at a small size; NEW_DIR must not exist yet
./run demo-bench              # watch against mini on a private virtual 4K output
```

`--demo` comes first; only `--loop` and `--audio` may follow it. Unlike the runs above, an
interactive demo has no time limit, and it holds the GPU lock until you close it.

The posters and the 12 silent-by-default clips are generated locally from openly licensed stills.
The clips are **motion studies**, a digital camera move over one image with a sine tone, not
excerpts from the films named beside them. [`DEMO-CREDITS.md`](DEMO-CREDITS.md) lists every source.

### Pages

The header has the hamburger, back and forward, search, the queue, the command palette and settings.
The hamburger collapses or expands the sidebar; the sidebar button beside it, or Ctrl+B, hides or
shows it. A narrow window has no sidebar button, and the hamburger hides or shows the sidebar. The
YouTube/Twitch switch is at the top of the sidebar. Both sides use the same 12 local clips.

- **YouTube:** Home lists all 12. Subscriptions lists followed channels, History the clips you have
  opened, and Watch later and Liked what you marked. Shorts is empty: there are no vertical clips.
- **Twitch:** Following lists followed channels, Browse has category tiles for Studio and Space,
  Streams is an archive of the local clips (nothing is live) and Channels has one tile per author.

The sidebar on both sides also opens the Studio and Space pages. Two channels are followed at start
as synthetic sample data, not anyone's subscriptions.

Save, Like and Follow buttons below the video in watch mark the current clip or its author. Search
matches clip titles and authors.

### Queue and loop

Add or remove a clip with the small button on its card; the playing clip cannot be queued, and no
clip is queued twice. In the queue, click a row to play it (which removes it from the queue), move
it up, remove it, play the next one or clear the list.

When a clip ends, the next queued clip plays, in watch or mini as before. With an empty queue,
**Loop single clip** (in settings, or `--loop`) repeats the current clip; otherwise the demo returns
to browsing.

### Input

| Input | Action |
|---|---|
| Click a card | play it, or open its category or channel tile |
| Tab, arrows, Enter; mouse wheel | move through the page and open the focused card; scroll |
| `/` | search, with suggestions |
| Ctrl+K | command palette: commands, settings, clips, pages and recent searches; the wheel scrolls it |
| Ctrl+P | settings: single-clip loop, compact grid, hide or collapse the sidebar, clear recent searches |
| Ctrl+B | hide or show the sidebar |
| Alt+Left, Alt+Right | back and forward; back from watch moves the clip to mini first |
| `+` or `=` | queue or unqueue the focused or hovered clip |
| Shift+N | play the next queued clip, staying in watch or mini |
| `i` | switch between watch and mini |
| Backspace, or the "Mini player" button | watch to mini |
| Drag the mini header or video | move it; on release it snaps to the nearest corner |
| Click the mini video, or its expand button | back to watch |
| Mini pause and close buttons | pause or resume; stop and return to browsing |
| `k`, Space | pause or resume |
| `m` | mute or unmute |
| Escape | close an open panel, else leave fullscreen, then watch to mini, then close mini |
| `q`, window close | quit |

While search or the palette is open, printable keys, including `q`, Space and Shift+N, are typed
text (ASCII only). The usual editing keys work (Left, Right, Home, End, Ctrl+A, Backspace, Delete);
Up, Down and Tab move the selection, and Enter runs it. In the queue, Delete removes the selected
row. A click outside a panel only closes it. Watch keeps the player controls and fullscreen
described above, and while a clip plays the arrow keys seek and change volume as usual.

With a clip open, the palette can also pause, mute, minimize or expand, stop, Save, Like, Follow
and, if clips are queued, play the next one.

There are no accounts, network requests, live streams or real subscription data. History, searches, marks, the
queue and settings live in memory and are gone when the demo closes. The demo borrows ghost-tv's
navigation ideas; it is not the app and does not match it feature for feature.

### How the video stays put

- One libmpv handle and one video child window live for the whole run. Watch and mini only move or
  resize that child's native slot, so the playing clip keeps its decoder instance and is not
  reloaded. Stopping returns to browse and hides the slot; stopping or choosing another clip ends
  that decoder's work, while the handle and window remain.
- Search, the palette, the queue and settings are drawn in a second native child window stacked
  above the video. It does not take focus: input still arrives at the main window.
- mpv still draws straight into its own window (direct VO). The player reads back and uploads no
  video pixels, draws nothing in the parent per frame and does not poll for events.
- The interface around the video is drawn separately and cached: Cairo into an X11 background pixmap
  on Linux, GDI into a memory bitmap on Windows. It is repainted for changes such as view, selection,
  hover or pause, not on playback ticks or while the mini-player is dragged.
- Blood owns the layout, styling, hit testing, input and transitions; C only provides windows and
  drawing primitives. This is not Blood's `pkg/ui`, whose Linux external texture hooks are stubs.

### Automated demo runs

These run in the private Sway, muted, under the same GPU lock, and fail at once if it is held.

- `demo-smoke` drives the demo with synthetic events and saves screenshots into `NEW_DIR`, with the
  same limits as [`smoke`](#smoke). It cannot inspect the decoder object itself: for continuity it
  checks the X11 child window IDs, the playback clock, the video track and codec names with
  `hwdec-current`, and the count of files mpv actually started loading.
- `nav-smoke` drives search, pages and the queue the same way, with synthetic events only.
- `demo-bench` uses a 3840x2160@144 virtual output with a 2560x1440 client, and puts the generated
  1080p30 `fixture.mp4` in place of the first clip, so that watch and mini play the same video. It
  prints JSON; read it as [Reading the numbers](#reading-the-numbers) describes. Nothing is
  established about a physical screen or about real-world media.

Each second the demo prints a `shell=` line with the view, item, count of interface repaints and the
video's rectangle beside the usual status. The harness reads the same state, plus the number of
files loaded, from the mpv property `user-data/blood-shell`:
`view:item:paints:x:y:width:height:loads`.

Navigation state is printed as `nav=` and published as `user-data/blood-nav`, with no typed text:
`mode:page:panel:draft length:queue length:first queued:sidebar:compact:loop`. At start it is
`yt:home:closed:0:0:-1:0:0:0`. An empty queue has first item `-1`; sidebar is `0` expanded, `1`
collapsed or `2` hidden.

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
Embedding the video in a `pkg/ui` interface needs those imports first; uploading pixels through the
CPU would not test the path of interest. The [offline demo](#offline-demo) places a native video
window inside its own interface instead.

## Safety

- Players get a private working directory, `HOME` and XDG folders: no mpv config, scripts, ytdl,
  ghost-tv settings or keyring.
- `bench` and `smoke` run inside a private headless Sway, so they take no focus. Interactive
  runs open a window on your desktop.
- Every visible run lasts under 20 s, paused or not, except `--loop` and `--demo`, which you asked
  for.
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

## Windows (experimental)

A native Windows x64 prototype uses the same Blood controls, state and ASS overlay, with a Win32
window and an in-process libmpv drawing with Direct3D 11. It plays only generated local media: the
fixture, or the offline demo's clips. Its
CI smoke test renders in software (WARP), so it says nothing about GPU performance, and no
measurements from Windows hardware are recorded here. The Linux harness (`./run`, `bench`, `smoke`)
does not run it.

[`windows/README.md`](windows/README.md) covers setup, the two-machine build, pinned downloads and how
to measure it by hand. Those hand measurements sample differently from the Linux harness, so do not
set the two side by side.
