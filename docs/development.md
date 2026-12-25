# Developing ghost-tv

How ghost-tv works in detail, how to run and test it, and how the tree is laid out. For what
ghost-tv is, see the [README](../README.md); for where it's going, `docs/architecture-plan.md`.

- [Feature reference](#feature-reference)
- [Streamer tools](#streamer-tools)
- [Run it](#run-it)
- [Crash reports](#crash-reports)
- [Signing in](#signing-in)
- [Layout](#layout)
- [Checks](#checks)
- [Workflow](#workflow)
- [Licences and third-party notices](#licences-and-third-party-notices)

## Feature reference

What works today, in detail.

- Search with an infinite, virtualized thumbnail grid (only on-screen rows are built; cards are
  memoized, so scrolling commits no view work).
- Search suggestions as you type, in a list under the field: your recent searches (the last 20,
  kept between launches; × or **Shift+Delete** forgets one), your pages, channels and videos the
  app already has (the feed, the queue, the video playing), and YouTube's own autocomplete
  (asked 150 ms after typing stops, one request at a time, never with your session's cookies,
  cached for the session). Local matches are **fuzzy**: letters in order, typos skipped
  (`lfhphp` finds "lofi hip hop"), case and accents ignored, every word must match, best first,
  matched letters lit. ↑/↓ and Enter run one (Enter alone searches what's typed), Tab completes
  the field with it, Esc closes the list.
- Watch page with **embedded playback**: libmpv renders on its own GL context at the player's
  on-screen size and Rune draws the frames. On Linux Wayland mpv instead draws straight into a
  surface under the window ([Native video](#native-video-linux-wayland)), as it can on
  [Windows](#native-video-windows) when asked; the path described here draws the frames while the
  video moves and wherever native can't be used (with native on, Windows' Direct3D renderer draws
  those). On Linux, frames stay on the GPU: mpv renders into Vulkan memory
  shared with OpenGL, Vulkan copies it into a dmabuf, and Rune copies that into its own texture
  (`crates/mpv-surface/src/vk_bridge.rs`). A self-test sends a few frames through it first. Where
  that isn't available, fails, or is known to show wrongly, frames are read back through the CPU
  instead, at the video's own size inside the player rather than the player's: on Intel's Vulkan
  driver Rune's copy sometimes draws blank and the video flickers, so Intel GPUs read back.
  Frames read back are copied as BGRA into a pixel buffer the render thread collects once the GPU
  is done, at most a 60 fps frame later, instead of waiting in `glReadPixels`
  (`crates/mpv-surface/src/readback.rs`). If the pixel buffer can't start or fails, `glReadPixels`
  waits, and stderr says why. A frame is copied only when mpv has a new one: a 30 fps video on a
  240 Hz display copies 30 a second, a paused one none. Frames aren't converted on the GPU before
  the copy (NV12 would read back 1.5 bytes a pixel instead of 4): on Mesa's llvmpipe a draw near
  mpv's first video frame, in mpv's GL context or in a second one sharing its objects, left mpv
  rendering black for the whole run in about 1 start in 130 (15 of 2,000), against none of 2,000
  without one. See "Black playback on llvmpipe" below.
  `MPV_SURFACE_READBACK=1` forces readback; `MPV_SURFACE_READBACK=0` tries the GPU-only path even
  on Intel. Hardware decode (NVDEC/VA-API, zero-copy into GL on both) and A/V sync are mpv's. Play/pause, seek bar, mute, full screen, keyboard shortcuts. If the embedded
  renderer can't start, videos open in mpv's own window instead.
- The seek bar shows what's loaded, as YouTube's does: a lighter fill for each range of mpv's
  demuxer cache (`demuxer-cache-state`'s `seekable-ranges`, observed: mpv sends it about four
  times a second while the cache fills, and stops once the cache is idle and playback is paused), so ranges left by seeking around
  show apart. The mini-player's bar too; not a live stream's. A change redraws only when a range
  end moves about a pixel (1/2048 of the length on the page, a point of the mini-player's bar).
- Stream resolution is the app's own (`apps/desktop/src/resolve.rs`), not mpv's yt-dlp hook: yt-dlp's
  `visionos` client answers in ~1.4 s with URLs usable at once, where its default TV clients add a
  ~5 s `available_at` wait (mpv's hook ignores it and gets 403s). Default clients are the fallback.
- Streams reach mpv as one URL, or an `edl://` joining separate video and audio
  (`crates/ghost-player/src/stream.rs`). YouTube sends a request for the rest of a file at about
  playback speed, so mpv's buffer never got ahead and playback kept pausing; it sends ranges of
  yt-dlp's `http_chunk_size` (10 MiB) at full speed. So mpv fetches each URL in ranges of that size,
  as its own yt-dlp hook does: `stream-lavf-o=request_size=…` for FFmpeg's http (the bundled
  libmpv; FFmpeg 8.1 or newer, older ones ignore it) and `curl-max-request-size` for a system libmpv
  that fetches with libcurl. Every other load clears both. `GHOST_TV_MPV_LOG=all=info scripts/dev`
  shows mpv's cache lines; adding `ffmpeg=trace` (bundled) or `curl=trace` (system libmpv) shows each
  request's `Range`.
- Fast starts: resting the pointer on a card for 800 ms resolves it in the background. Measured
  click → playing: ~1.1 s after a hover, ~2.3 s without, ~1.8 s for a live stream. Background
  lookups start at least 3 s apart, so skimming a grid doesn't look like a bot to YouTube.
- YouTube's "confirm you're not a bot" check: background lookups pause for 10 minutes, and a
  video you click is retried once with your signed-in session (Settings › Playback → "Use my account if
  YouTube asks", on by default; never used for background lookups). The session goes to yt-dlp as a
  private cookie file in `$XDG_RUNTIME_DIR`, deleted when the lookup ends.
- Player controls: volume slider and mute, quality menu (Auto or 2160p–360p; switching keeps your
  place, and Auto fills the player up to 1440p), theater mode, full screen with controls that hide
  when the pointer rests (double-click the video to toggle it).
- Play queue: the button on a thumbnail's corner (shown on hover) adds it; the queue plays in order
  as each video ends, its next video is resolved ahead, and it's kept between launches.
- Mini-player, as on YouTube and Twitch: leave the watch page while something plays (Back, `Esc`,
  the guide, a search, a channel link, the palette, switching between YouTube and Twitch) and it
  keeps playing in a card in the window's corner, so you can browse and search meanwhile. `i`,
  the mini-player button by the quality menu, or "Mini player" in the palette sends it there on
  purpose. The card shows the channel's avatar and "Watching <name>" (a video's title on YouTube),
  the live video, a thin progress bar (a LIVE dot for streams), and on hover expand and
  play/pause; a click on the video, `i` or "Expand player" brings it back to the watch page where
  it was (a stream at the same point, nothing reopens), flying between the two on one spring. ×
  (or "Stop playback") stops it, and a Twitch stream's Streamlink with it. Drag the card anywhere:
  it snaps to the nearest corner, which is kept in settings. The player keys (`space`/`k`, `m`,
  `j`/`l`, `Shift+N`) work on it while you're not typing; the queue goes on playing in it, and
  Twitch's ad-break notice shows on it. Opening another video replaces what's playing and goes to
  the watch page. A video that failed or ended stops instead of going to the corner.
- Channel pages: click a channel's name (under the video, or on a card) for its banner, handle,
  subscribers and Videos / Shorts / Live / Playlists tabs, with Latest / Popular / Oldest. Playlists
  open as their own pages. **Alt+←** goes back.
- Live streams: a timeline over YouTube's rewind window (about an hour); drag back to rewind, click
  LIVE to return. Each jump reopens the stream (FFmpeg can't seek inside a live playlist), so it
  takes a second or two, as on YouTube.
- Up next (from the current feed), responsive two-column / stacked layout.
- Account menu: your avatar at the top right opens it, with your name and handle, Settings, Theme
  and Appearance submenus ("All themes…" opens the palette's theme list), and sign-in and
  sign-out for YouTube and Twitch (↑/↓, Enter, Esc). Signed out, a gear and Sign in take its place.
- Command palette on **Ctrl+K** (Cmd+K on macOS), as opencode's: a compact search over the
  commands that work where you are, with their keys (Search, Home, Subscriptions or Following,
  switch service, Refresh, Theater, Full screen and Mini player on the watch page, Expand player and
  Stop playback while something plays, Change theme…, Toggle
  light/dark, Settings, sign-in and -out), and **Recent**: the searches, videos, streams and
  channels you opened last, with how long ago (the last 20 are kept between launches). Typing
  filters them fuzzily, adds the settings and themes that match and a last row that searches
  YouTube (in Twitch mode, Twitch) for what's typed. ↑/↓, Enter, Esc, or the
  mouse. **Change theme…** lists the themes and previews the highlighted one live: Enter keeps
  it, Esc puts the old one back, Backspace in the empty field goes back to the commands.
- Settings page on **Ctrl+P** (Cmd+P on macOS), the palette or the account menu, laid out as
  opencode-rune's: pages in a rail grouped as preferences (General, Appearance, Playback,
  Shortcuts), Accounts, then About, beside the open page's header and cards of rows. From 1008 pt
  wide the two are centred in 1056; from 800 the rail narrows; below that a bar with Back and a
  page menu takes its place. General: the service to browse, clearing recent searches and
  recently watched, where the files are, and Updates. Appearance: System/Light/Dark and OpenCode's 47 themes (`crates/ghost-ui/assets/themes/`)
  as a small swatch grid. Playback: default quality, theater mode, "Use my account if YouTube
  asks". Accounts: YouTube and Twitch sign-in, and whether Twitch perks are on. The rail's search finds any setting, fuzzily in
  names (`ctppcn` finds the Catppuccin themes); Enter opens its page with it marked for 1.8 s.
  Ctrl+F (Cmd+F) puts the keys in it; Esc clears it, then leaves Settings, as Back does. Changes
  apply at once. About: the logo and wordmark, the version (press it to copy it), credits, links,
  the licence and typefaces, and **Third-party notices**: the `THIRD_PARTY_NOTICES.md` a release
  ships, read at run time from beside the executable (Windows), from
  `usr/share/licenses/ghost-tv/` (the AppImage), or in a development build from `target/` after
  `scripts/notices`; without one it says notices ship with releases.
- Bottom-left corner: the version on shipped builds, a `dev` tag on development builds.
- **Updates** (shipped builds): ghost-tv checks its signed release feed on GitHub 10 s after it
  starts and every 6 hours (Settings › General › "Check for updates", on), and the palette's
  "Check for updates" checks now. A newer version shows a notice in the bottom-left corner with
  **Update**, which downloads it, checks its signature, size and SHA-256, and replaces the
  AppImage (or, on Windows, the install folder) in place, then offers **Restart**. With
  "Update ghost-tv automatically" on (off by default) that happens in the background, and the
  update runs from the next start. The previous version is kept until the new one has started
  once; one that doesn't start is undone on the next launch. A copy that can't replace itself (a
  cargo build, Flatpak, Snap) links the release page instead. Settings › General ›
  Updates shows the last check, with Check now. How releases feed it, and the signing keys: `docs/releasing.md`.
- **yt-dlp and Streamlink updates** (shipped builds): Settings › General › Updates › "Update
  yt-dlp and Streamlink automatically" (on by default, separate from "Check for updates") checks
  ghost-tv's signed tools list 20 s after start-up and once a day (sooner after a failure,
  backing off from 15 minutes). A newer tested version is downloaded, checked (signature, size,
  SHA-256, a `--version` start-up check) and unpacked into `tools/<tool>/<version>_<id>/` (`<id>`: the first 12 hex digits of the archive's
  SHA-256) in the data
  folder (`~/.local/share/ghost-tv/tools/`, `%LOCALAPPDATA%\ghost-tv\tools\`); the next video or
  stream uses it, never one already playing (each looks yt-dlp or Streamlink up when it starts).
  The previous version and the one ghost-tv ships stay as fallbacks. Start-up checks never run on
  the UI thread: the app checks the updated versions on a thread at start-up and the updater checks
  a new one before using it, and until a version's check has passed a play uses the version before
  it. A version that fails its check (tried twice) is skipped for a week for that archive, and the
  app says so once. Turning the setting off stops updating; versions already downloaded stay in
  use (they were verified, and are newer than the shipped ones). The row shows the versions in use
  and the last check; a failed update says which tool and that the current one still works, as a
  toast the first time (or when checking was asked for) and in the row after that. The list is
  verified with its own built-in keys (`GHOST_TV_TOOLS_PUBKEY*` at build time); a build without
  them doesn't update tools. QuickJS-NG and libmpv change only with app releases. Lookup order and
  the files: `crates/ghost-sys/src/tools.rs`, `crates/ghost-sys/src/managed.rs`; the list and its
  rules: `docs/releasing.md`, "The tools list".
- Sign in by importing your session from a browser you already use, or in a real browser window
  (see below), then Home, Shorts, Subscriptions, History, Watch later and Liked videos.
- Shorts have their own guide entry: vertical cards, six across in a desktop window, with title and
  views; a click plays one on the watch page, pillarboxed. YouTube has no Shorts grid feed (its
  Shorts page is a swipe player whose sequence names most entries by id alone), so the list is the
  Shorts shelves from your Home and Subscriptions feeds, about 20 per load; later Home pages are
  checked for more shelves. Home and Subscriptions leave Shorts out of their grids.
- Refresh: the button by Settings on your feeds, or **F5** / **Ctrl+R** on any page of videos, asks
  YouTube for the page again (the worker caches no feeds) and starts at the top.
- The session is kept in the OS keyring (Secret Service; Credential Manager on Windows), never in
  a file.
- **Twitch** (live), switched to with YouTube | Twitch at the top of the guide:
  - Twitch opens on **Following**, the live channels you follow, after you approve ghost-tv with a
    code at twitch.tv/activate. Its tokens are kept in the keyring too.
  - The guide's other Twitch pages, as on twitch.tv and in streamlink-twitch-gui (each also in the
    palette), all paged as you scroll:
    - **Browse**: the top categories as box-art cards. A category opens its live streams, most
      watched first, with language chips (All, your locale's language, then Twitch's biggest).
    - **Streams**: the top live streams across Twitch, with the same chips.
    - **Channels**: every channel you follow, live (ringed in red, with viewers and the title)
      first, then offline.
    - **Search** (the top field in Twitch mode): channels (live first) and categories. The
      suggestions under the field are Twitch's matches. A `twitch.tv/<login>` link still plays the
      channel; signed out, a bare name does too.
    - **Channel pages**, from a card's avatar or name, the watch page's channel row, Channels and
      search: avatar, followers, description, the offline image as a banner, the stream on now
      (or the last title and category, and "Wait for the stream"). Follow and Subscribe open
      twitch.tv: Twitch's API can only read whether you follow or subscribe, not change it.
      "Subscribed" needs the `user:read:subscriptions` scope: sign in to Twitch again once after
      updating (Settings › Accounts › Twitch).
  - **Twitch perks**: with your twitch.tv web session (imported from a browser, or from the sign-in
    window), Streamlink plays as you, so Turbo and channel subscriptions skip ads and
    subscriber-only streams open. Settings › Accounts shows whether it's on and turns it off.
  - Streams play in the same embedded player. The system `streamlink` relays them into a pipe
    libmpv reads, and filters out Twitch's ads: an ad break shows "Ad break · about N s" and the
    stream resumes on its own. Low latency is on, and HEVC/AV1 renditions (1440p) are offered.
  - The quality menu lists the stream's heights.
  - "Chat" opens the channel in Chatterino, when it's installed.
  - See `docs/twitch-plan.md`.

Measured on a desktop GPU under Wayland, release build, whole process CPU in steady playback,
when frames read back came from a `glReadPixels` that waits:

| Case | GPU only (default) | CPU readback (`MPV_SURFACE_READBACK=1`) |
| --- | --- | --- |
| Local 4K60 file rendered at 3840×2160 (`examples/spike`) | ~7% of one core, 0.3 ms hand-off | ~49%, 2.4 ms readback |
| Local 4K60 file rendered at 1920×1080 (`examples/spike`) | ~7%, 0.3 ms | ~19%, 0.7 ms |
| Real YouTube 1080p60 in the app at 1914×1077 | ~8% | ~18% |

The same desktop (NVIDIA, Wayland, 240 Hz), a generated 1080p60 H.264 clip, release build, whole
process CPU over 10 s of steady playback (median of three interleaved runs), before and after
frames read back went through a pixel buffer:

| Case | GPU only (default) | Readback, waiting | Readback, pixel buffer |
| --- | --- | --- | --- |
| Read back at 1920×1080 (`examples/spike --render 1920x1080`) | ~5.5% | ~16.5%, 0.7 ms on the render thread | ~15.2%, 0.34 ms |
| Read back at 1280×720 (`examples/play`) | ~5.4% | ~8.5% | ~7.2% |

Most of what's left is Rune uploading the 4-byte BGRA frame on its own thread.

On an Intel laptop (Core Ultra 7 258V, Arc 140V, Mesa 26.2, Wayland at 2880×1800), local 1080p60
file in `examples/spike`, release build (debug within a few points), whole process CPU:

| Player size | Readback (default on Intel) | GPU only (`MPV_SURFACE_READBACK=0`, flickers) |
| --- | --- | --- |
| 2880×1620 | ~43% | ~20% |
| 1920×1080 | ~38% | ~28% |

Readback there renders at the video's 1920×1080, not the player's 2880×1620, and mpv decodes with
`vaapi` (frames stay on the GPU until the readback), where it used to copy them through the CPU
(`vaapi-copy`, ~89% at 2880×1620). The readback column is from the readback that waits; it
hasn't been measured again on Intel since frames read back go through a pixel buffer.

On the GPU path the cost no longer grows with the player's size. What's left is mostly Rune's own
frame work and mpv's network, demux and audio; decode, scaling and drawing are on the GPU.

### Black playback on llvmpipe

On Mesa's software GL (llvmpipe) mpv sometimes renders nothing but black for a whole run, with
nothing in its log, no GL error, and its own render target black: the first frame (black before
the video arrives, as always) is followed by more black. Counting runs whose 60th frame is
entirely black: with a warm Mesa shader cache, none of 2,000 headless starts of the readback
path and none of 1,480 on `master` before it; with the cache off
(`MESA_SHADER_CACHE_DISABLE=true`), 34 of 1,000 on `master` and 25 of 1,000 with the pixel
buffer. It still happens with llvmpipe's own threads off (`LP_NUM_THREADS=0`) and one run at a
time. Extra GL work near mpv's first video frame makes it likelier: a conversion pass drawing in
mpv's context, or in a second context sharing its objects, raised it to about 1 in 130 with a
warm cache. The cause is unknown; whether a cold cache on Intel's iris driver does the same is
untested. To reproduce, 1,000 runs, 12 at a time, of:

    MESA_SHADER_CACHE_DISABLE=true LIBGL_ALWAYS_SOFTWARE=1 MPV_SURFACE_READBACK=1 \
      target/release/examples/headless <testsrc2 clip> --hwdec no --frames 70

On an NVIDIA machine also set
`__EGL_VENDOR_LIBRARY_FILENAMES=/usr/share/glvnd/egl_vendor.d/50_mesa.json`: without it glvnd
gives EGL to NVIDIA's driver, whatever `LIBGL_ALWAYS_SOFTWARE` says.

The headless checks (`examples/headless`, `examples/play --headless`) fail when every frame read
back is black, when the frames after the first picture all are, or when fewer than half of those
differ from the frame before (`Glance::check_moving`). CI runs them on runners whose shader cache
starts cold, so each check gets three tries.

### Direct video, and its switch

"Native video" in the code and below is **Direct video** in Settings › Playback. What decides, first
match wins (`apps/desktop/src/shell/native_video.rs`):

1. `GHOST_TV_VIDEO_BACKEND`, for one run. The switch is locked and its row says why.
2. The person's choice, `direct_video` in `settings.json`. It's left out of the file until they press
   the switch, so a new default reaches everyone who never did.
3. The default: on for Linux; for Windows, `ON_BY_DEFAULT_ON_WINDOWS`.

What pressing it does while videos play:

| | Turned off | Turned on |
| --- | --- | --- |
| Linux, started with it on | At once: the window draws the video | At once |
| Linux, started with it off | (it is off) | After a restart, which the row offers: only a window opened for it can show it |
| Windows | At once: OpenGL takes over in the same player | At once: Direct3D takes over in the same player |

The row adds a line when the switch alone would mislead: the variable decides, a restart is needed, or
the standard method is used and why (`Unusable` in mpv-surface: not Wayland, the desktop, the graphics
card, Remote Desktop, a failure). When the crash guard (below) stopped it, the switch shows off;
turning it on clears the guard's count and tries again. Turning it on under Windows counts as a start
for the guard, as Direct3D starts then. If Direct3D doesn't answer within 8 s of that, its thread is
stuck in the driver with the player's only renderer: the picture stops, sound goes on, the run counts as
a bad one, and the row (or a toast) says that a restart brings the picture back.

### Native video (Linux Wayland)

The default on Linux Wayland, in every build: libmpv draws straight into a surface under the app's
window. "Offscreen", where mpv renders offscreen and the window draws each frame (the path described
above), is the fallback, what Windows uses [by default](#native-video-windows), and a
troubleshooting switch.

Every build reads `GHOST_TV_VIDEO_BACKEND`. `native` asks for native; `offscreen` makes the window
draw the frames, and `default` is another name for it; unset leaves it to [the
switch](#direct-video-and-its-switch). `offscreen` is named for what mpv does there, and says nothing
about which of the two is the default. To run both:

    scripts/dev --release
    GHOST_TV_VIDEO_BACKEND=offscreen scripts/dev --release

A shipped build prints nothing when native works. A build with a channel, or an explicit `native`,
prints one line once 30 frames have shown:
`mpv-surface: video backend in use: native (… decoder nvdec), <w>x<h>`. A fallback is said once:
`video backend in use: offscreen (native isn't available: <why>); playback is unchanged`. How
offscreen's frames travel (GPU or CPU) is said when offscreen is in use; where native is announced it
says `while the video moves, the window draws it: …`. `MPV_SURFACE_NATIVE_LOG=1` prints each phase
and how long each handover took.

**How it works.** libmpv's OpenGL render API draws into a Wayland subsurface under Rune's window. The
window is see-through and Rune's frame is cleared at the player, in paint order, so the corners,
menus, controls and gradients drawn after it stay over the video, and input stays the window's. A
black backdrop under the video hides any mismatch. While the video's place moves (a resize,
scrolling, the flight to the mini-player) or can't be reached (partly outside the window, inside an
isolated layer), Rune draws the frames; after 150 ms at rest the surface takes over. There is one mpv
core throughout.

- When the video starts to move, the window waits for its first drawn frame and shows it in that same
  frame, so the picture never blinks. The wait is at most 50 ms (about 2 ms on an RTX 4090, 17 to
  45 ms with everything drawn in software); if no frame comes, the surface follows with a black edge.
- In a cross-fade (entering or leaving full screen) the window draws.
- With no video on screen, the page's background is drawn opaque and the window tells the compositor
  it is opaque, except two small squares at the bottom corners, so nothing is blended or blurred
  behind it. A see-through page there would also make scrolling cost several times the GPU time.

**Fallback.** Playback goes offscreen, without restarting, on: X11; no graphics card, or only a
virtual machine's; a compositor without `wl_subcompositor` or `wp_viewporter`; no
`libwayland-egl.so.1`; a GPU that can't present a see-through window; Vulkan running in software; EGL
or mpv's renderer failing at the start or while playing; or a start that takes longer than 8 s (if the
offscreen start then takes as long too, videos open in mpv's own window).

A driver that crashes or hangs would do so at every launch, so `native-video-start` in the state
folder counts, for each build, the runs that ended while native was starting, before the window's own
GPU had drawn, or while the first video was going to the window's surface. After two in a row that
build starts offscreen. While an update is on trial one is enough, of any build: the updater takes
back a version that didn't start cleanly. Where Vulkan runs in software the window stays on Rune's
CPU painter until the first video, which goes offscreen and moves it to that driver; the next launch
is offscreen from the start (the marker's last number is 3), so its window is opaque. Drawing a see-through one with that driver takes
over 20 times the CPU while scrolling.
Turning Direct video on in Settings, or `GHOST_TV_VIDEO_BACKEND=native`, tries again.

Native needs nothing from libmpv that the bundled build lacks: it uses the render API and EGL, not
mpv's own Wayland or X11 output (so not `wid`).

**What redraws the window while a video plays.** Offscreen, the video's own frames; native, nothing
but the seek bar and its clock, and for a live stream nothing at all. Rune draws and presents a
frame for every call to the app's waker, whether or not anything changed, so `mpv-surface` calls it
only for what shows (`apply_property`). mpv lengthens a stream it reads from a pipe, as Twitch's,
with every packet, up to about 107 times a second at 60 fps. So while playing, the length and what's
loaded don't wake the window; the player looks at them, as at the clock, 10 times a second (4 in the
mini-player, 1 for a live stream or while paused), and Rune draws only when that changed something.
The player keeps one timer for this (`ghost_player::Tick`): Rune keeps every `wake_after` until it's
due, so one asked for at each poll polls again 100 ms later, and the polls pile up to the display's
refresh rate.

**Cost of opening.** The window's first frame comes 101 ms after the process starts, and 106 ms when
the driver's shader cache is empty (the first start after installing the app or a driver). Rune paints
it on the CPU because the app says its see-through window opens opaque (`Compositor::opens_opaque`, a
patch in ghost-tv's Rune, `docs/rune-fork.md`). Vulkan is made meanwhile and takes over after about
0.4 s (about 1.3 s with an empty shader cache) with no visible change. Without the patch the first
frame waits for Vulkan: 334 ms, or 1.2 s with an empty cache. Measured on the RTX 4090 desktop: a
private headless Sway, a release viewer build, the median of 12 starts, or 6 with an empty cache.

**Limits.**

- A player partly outside the window is drawn by Rune.
- At a scale where whole points aren't whole pixels, the surface is up to 3 points larger than the
  hole on each side.
- A compositor that blends translucent windows (blur, opacity rules) treats the window as one.
  Checked under Hyprland with blur and with an opacity rule.

**Measured, RTX 4090 desktop:** a private headless Sway, a virtual 3840x2160 144 Hz output, a release
viewer build, a generated 1080p30 H.264 clip, nvdec, the median of 3 interleaved runs. GPU is
milliseconds per second from timestamp queries (mpv's pass, the app's Vulkan submissions, the
compositor's pass); CPU is percent of one core, app + compositor.

| Case                                 | GPU offscreen | GPU native | CPU offscreen | CPU native   |
| ------------------------------------ | ------------- | ---------- | ------------- | ------------ |
| Watch page, 2560x1440 window         | 12.8          | 4.5        | 5.9 + 1.5     | 4.6 + 1.8    |
| Mini-player, 2560x1440 window        | 10.8          | 2.8        | 6.5 + 1.4     | 5.0 + 1.9    |
| Watch page, 1280x720 window          | 6.1           | 2.8        | 4.7 + 1.0     | 3.0 + 1.5    |
| Watch page, 3840x2160 window at 1.5x | 23.2          | 8.2        | not measured  | not measured |
| Theater, 3840x2160 window            | 24.0          | 10.9       | not measured  | not measured |

VRAM (947 against 938 MiB) and memory (PSS 386 against 374 MiB) barely differ.

**Measured, Intel laptop** (Core Ultra 7 258V, Arc 140V, Mesa 26.3.1, power-saver profile): a private
headless Sway at 2880x1800 120 Hz, scale 1.875, a 1536x960-point window, the same clip, VA-API, the
bundled libmpv, the mean of 3 interleaved 10 s runs. Render engine and decoder are the app's busy time
from the xe driver's fdinfo; clocks weren't held equal, so it is busy time, not work.

| Case        | CPU offscreen | CPU native | Render offscreen | Render native | Decoder, both |
| ----------- | ------------- | ---------- | ---------------- | ------------- | ------------- |
| Watch page  | 28.5%         | 14.8%      | 21.9%            | 6.2%          | 9.8%          |
| Mini-player | 19.6%         | 15.5%      | 19.5%            | 4.5%          | 9.7%          |

GPU memory is 311 against 294 MiB and PSS 152 against 144 MiB on the watch page. No displayed frame
showed the window underneath or a blank video in steady playback, scrolling or mini-player moves.

**A Twitch stream at 1080p60, RTX 4090 desktop:** the same setup, theater in a 3007x2022 window (the
video at 2767x1556), the stream fed through a pipe at its own pace, medians of 3 interleaved 8 s runs.
Standalone mpv plays the same stream at the video's size. Nothing dropped a frame.

|                                 | Native         | Offscreen      | mpv (`vo=gpu`) |
| ------------------------------- | -------------- | -------------- | -------------- |
| Window / video commits a second | 0 / 60         | 60 / none      | 60             |
| CPU, app + compositor           | 3.9 + 3.3%     | 7.1 + 3.2%     | 3.7 + 2.0%     |
| GPU ms per second, everything   | 10.5           | 34.0           | 11.8           |
| VRAM / PSS                      | 1049 / 378 MiB | 1111 / 392 MiB | 874 / 280 MiB  |

About 8.5 of native's 10.5 ms is mpv scaling the picture (Lanczos), as standalone mpv does.

**With no video** (RTX 4090, 2560x1440 window at 60 Hz, app + compositor GPU ms per second): at rest
nothing is drawn, as offscreen. Scrolling, native against offscreen: 5.3 + 2.8 against 5.1 + 2.4 under
Sway, 3.0 + 2.6 against 3.1 + 2.6 under Hyprland, and with blur 2.9 + 2.6 against 3.1 + 2.6, all
within the spread between runs.

Not measured: AMD, GNOME, KDE. The desktop's numbers are from a virtual display and the laptop's from
a headless one, with one 30 fps clip each.

### Native video (Windows)

Off by default; Settings › Playback › Direct video turns it on, and `GHOST_TV_VIDEO_BACKEND=native`
does for one run. How it draws, when the window draws instead, what falls back to what and the lines
each logs: [windows-port.md](windows-port.md#native-video).

    $env:GHOST_TV_VIDEO_BACKEND = "native"

It prints `ghost-tv: video backend requested: native` at launch and, after 30 frames on the layer,
`mpv-surface: video backend in use: native (libmpv draws into a DirectComposition layer under the
window; decoder <d>), <w>x<h>`. `RUNE_VIDEO_LOG=1` prints each step to and from the layer.

**Crash guard.** The `native-video-start` count described above is kept here too. An explicit
`native` starts it over and is never refused: if a driver crashes or hangs with it, unset the variable.

**Forced failures.** In a build with mpv-surface's `faults` feature, which the app never enables,
`MPV_SURFACE_FAULT=<name>` makes one thing fail: `device`, `renderer` or `hang` at the start,
`layer` or `present` for the layer, `share` for the shared textures, `lost` for the device after 60
frames. `moved` starts Direct3D again after 60 frames, as when Rune draws with another adapter;
`early` does so while the first file is loading. The `switch` runs turn native on and off while the
clip plays and while it's paused, once with Direct3D failing to start and once with it hanging.

**The check.** `examples/native_check` plays a clip in a real window and reads it off the screen;
the script makes the clip, runs it healthy and once per fault, and checks the logs. On a Windows PC
(no Mesa needed with a GPU), leaving the window alone while it runs:

    cargo build -p mpv-surface --features faults --example native_check --example playback_timing
    node scripts/fetch-libmpv-windows.ts
    cp target/libmpv-windows/libmpv-2.dll target/debug/examples/
    node scripts/windows/native-video-check.ts --example target/debug/examples/native_check.exe --timing target/debug/examples/playback_timing.exe --out target/native-video

**The time it takes.** The script then runs `examples/playback_timing` in turn with native video and
with the window drawing, and fails if native starts later or loses more time: making the player (on
its own thread, and on the window's), from loading to the first picture on the screen, what loops and resizes lose
against the wall clock, seeking, and switching to another file. It works on Linux too; `--samples`
keeps the player's clock every 5 ms. A player must not wait for the window while it starts: made on
the window's thread, it would be waiting for itself. That is also why Direct3D starts on the adapter
Rune is likely to pick, and starts again on the other if Rune picks another.

CI runs the same on a runner with no GPU: WARP and one 1024x768 screen. That shows the layer, the
hand-overs to the window and each fallback working there. Only a real PC shows:

- what it costs, against offscreen;
- HDR;
- several monitors, with other scales and refresh rates, and moving between them;
- hardware decoding (the check's clip is raw video);
- a real driver reset or GPU removal;
- the player's own fast transitions (full screen, theater, the mini-player) in the app.

**What it costs**, measured on 25 December 2026 on Windows with an RTX 3080 Ti and nothing else
running. Each value is the mean of four runs, two at 1920x1080 and two at 2543x1369, with six counter
samples a run:

|                                    | Window draws | Native    |
| ---------------------------------- | ------------ | --------- |
| 3D engine, this process            | 4.8%         | 0.31%     |
| Video decode engine                | 18%          | 28%       |
| GPU clock                          | 1008 MHz     | 545 MHz   |
| Graphics card's power              | 60 W         | 42 W      |
| CPU, of one core                   | 12.9%        | 5.7%      |
| Working set                        | 324 MB       | 230 MB    |
| Private memory                     | 957 MB       | 472 MB    |
| GPU memory                         | 634 MB       | 232 MB    |
| Decoder                            | nvdec        | d3d11va   |

No frame was dropped. The larger share for decoding may come from the lower clock, or from the other
decoder: neither was measured by itself. Limits: a small program with one full-window video, not the app; one silent 15 s 1080p60 H.264 clip
on a loop; one graphics card; no 4K display attached, so the larger size was cut to 2543x1369.
Presents weren't recorded.

## Streamer tools

Off on a fresh install, which stays viewer-only: no Stream mode, no service, no tray. Settings ›
General › **Streamer tools** turns them on:

- A **Stream** mode joins YouTube and Twitch in the guide's switch (and the palette's "Switch to
  Stream"). It is the standalone ghost-stream app as one transitional module,
  `modules/stream-legacy`, in its own Rosé Pine look, with its own sidebar, pages and settings (open
  them from its account menu: `Ctrl+K` and `Ctrl+P` stay ghost-tv's palette and settings, so its
  chat channel switcher is the button at the end of the chat tabs). See docs/architecture-plan.md
  §12, P5; P6 splits it into modules, P7 brings it to ghost-tv's themes and settings.
- Its service starts: the Bun HostService (`sidecars/host-service`, compiled to
  `ghost-stream-service`) with its SQLite data in `~/.local/share/ghost-stream/`. It outlives the
  window; turning streamer tools off stops it.
- A tray icon: closing the window keeps ghost-tv running there (the video stops); its menu opens
  the window, stops hosting, or quits (stopping the service).
- Network-facing pieces stay closed until each is turned on: hosting for crew (OpenTunnel) waits
  for its own switch and notice, then resumes on later starts only while left on; the OBS
  websocket waits for a connection to be set up; the OBS overlay listener for its settings.
- The streamer tools sign in to Twitch through the service (its own device sign-in), separately
  from ghost-tv's Following sign-in until P7 makes one identity.

## Run it

Requirements: Rust (the toolchain in `rust-toolchain.toml` installs itself through rustup), Node.js
22.18+, `mpv`/`libmpv`, EGL, `yt-dlp` (the system package; `GHOST_TV_YTDLP` overrides the
path). Signing in imports from a browser you use (Chromium-family or Firefox; Chromium-family ones
need `secret-tool`, from libsecret, when they keep their cookie key in the keyring) or opens a
Chromium-family browser (Helium, Chromium, Chrome, Brave, Vivaldi or Edge) in a sign-in window.
yt-dlp needs a JavaScript runtime for YouTube's challenges when its fast client fails (bot
checks, age-gated videos, some live streams), and enables only Deno by default. ghost-tv passes
`deno` when it's on `PATH`, otherwise QuickJS-NG's `qjs` (`GHOST_TV_QJS`, then the copy packages
ship in `tools/`, then `PATH`; `scripts/dev` fetches a pinned one when there's no `deno`). With
neither, most videos still play; the others fail to resolve. Node isn't used.
Twitch needs `streamlink` 7.5 or newer (`GHOST_TV_STREAMLINK` overrides the path). Its sign-in
uses ghost-tv's own Twitch app (a Public client, so its id isn't secret), built in
(`BUILT_IN_CLIENT_ID` in `crates/twitch-core/src/helix.rs`); `TWITCH_CLIENT_ID` overrides it for
development, e.g. `TWITCH_CLIENT_ID=…` in `.env` in the main checkout, which git ignores. `scripts/dev` reads only its `TWITCH_*` and `SENTRY_DSN_*` lines, from this
checkout's `.env`, then the main checkout's (so every worktree shares it), then
`~/.config/ghost-tv/dev.env`; the first to set a variable wins. The streamer tools also need
[Bun](https://bun.sh) 1.4.5: `scripts/dev` builds their service when they're on in your settings
(or with `--stream`), and points the app at it (`GHOST_STREAM_SERVICE`).

```sh
scripts/dev             # builds what changed (worker packages, worker, app; the streamer service
                        # when streamer tools are on) and runs it
scripts/dev --release   # optimised build: smoother video, slower to compile
scripts/dev --watch     # rebuilds and restarts on every save (needs inotify-tools)
scripts/dev --stream    # also builds the streamer service, whatever the settings say
scripts/dev --viewer    # the viewer build v0.1.0 ships: no streamer tools (--no-default-features)
scripts/dev -- --scene grid   # arguments after -- go to the app (scenes: debug builds only)
cargo clippy -p ghost-tv --no-default-features --all-targets -- -D warnings   # and cargo test: the
                                              # viewer build (CI's viewer job; snap-diff --viewer)
```

Settings live in `~/.config/ghost-tv/settings.json`, the queue in
`~/.local/state/ghost-tv/queue.json`, recent searches in `~/.local/state/ghost-tv/searches.json`
and the palette's recently opened list in `~/.local/state/ghost-tv/recent.json`.

The sidebar: the menu button expands it (icons and labels) or folds it to a slim rail of icons;
the panel button beside it, or `Ctrl+B`, hides it entirely and shows it again as it was. Both
are kept in settings. In a narrow window the menu opens the guide over the video instead.

Keys: `Ctrl+K` command palette, `Ctrl+P` settings, `Ctrl+B` hide/show sidebar, `/` search, `Alt+←` back, `F5`/`Ctrl+R` refresh. On the watch page: `space`/`k` play/pause, `j`/`l` ±10 s,
`←`/`→` ±5 s, `↑`/`↓` volume, `m` mute, `t` theater, `f` full screen, `i` mini-player, `Shift+N`
next in the queue (media keys work too), `Esc` closes a menu, then leaves full screen, then the
page (into the mini-player while it plays). With the mini-player over a page: `space`/`k`, `m`,
`j`/`l`, `Shift+N` as on the watch page, and `i` brings it back.

## Crash reports

With `SENTRY_DSN_APP` (and `SENTRY_DSN_WORKER` for the YouTube worker) set, in `.env` for
`scripts/dev`, panics and errors go to Sentry: the player failing, the worker stopping, a clicked
video that can't start, with stream-resolution failures as breadcrumbs and logs, and traces of
some resolutions and worker requests. Development builds always send them; release builds only once Settings › General › "Send crash and error
reports" is on (off by default; turning it off stops the app at once, the worker at its next
start). Without a DSN nothing is set up. Every report is scrubbed first (`apps/desktop/src/telemetry/scrub.rs`,
`sidecars/youtube-worker/src/sentry-scrub.ts`), every key and every string value: cookie,
authorization and token values (also in JSON escaped inside a string, at any depth), session
cookies, stream-URL queries, `edl://` URLs, emails, handles and the signed-in accounts' names, the
hostname, and home folders (as `~`): the user's own (`$HOME`, `%USERPROFILE%` on Windows), any
`/home/<name>` or `/Users/<name>`, and any `<drive>:\Users\<name>`, also as Git Bash, WSL and
Cygwin write it (`/c/Users/`, `/mnt/c/Users/`, `/cygdrive/c/Users/`). Windows paths match in any
case, with either slash, doubled or not. A drive letter right after a `/` counts only in a `file:`
URL, so a web URL's path (`https://x.test/a:/users/b`) stays. A Windows profile name runs to a
character Windows forbids in file names, so a name with spaces goes whole (with nothing after it, so
do the words that follow, unless a quote before the path closes after the name). The user's own
Windows home folder also ends at a space, quote or punctuation, unless what follows is a longer
folder's name. Keys that scrub to the same key keep one value (the last in key order). Both
scrubbers run the same cases (`sidecars/youtube-worker/src/sentry-scrub-home-cases.json`).

Release builds carry both DSNs, built in at compile time from `GHOST_TV_SENTRY_DSN_APP` and
`GHOST_TV_SENTRY_DSN_WORKER` (`option_env!`, like `GHOST_TV_CHANNEL`); the app hands the worker
its DSN when it starts the worker. `SENTRY_DSN_APP` and `SENTRY_DSN_WORKER` at run time override
them, for development; a blank one counts as unset. The release workflow (DEV-821) must set both
from GitHub Actions variables (`vars.GHOST_TV_SENTRY_DSN_APP`, `vars.GHOST_TV_SENTRY_DSN_WORKER`)
in the build step's environment. DSNs only allow sending events, so building them in is fine, but
they stay out of the repo. Built in or not, the consent rule above holds: a release build sends
nothing until the setting is on.

Development reports name the Rust functions and the worker's TypeScript files directly (debug info
in the binary; the worker runs with `--enable-source-maps`). Release reports carry addresses and
the worker bundle's positions, which Sentry turns into functions and source lines with the files
each release uploads (`docs/releasing.md`, "Sentry").

The worker loads Sentry only with reports on, and sets up just the integrations it uses
(`instrument.ts`), not Sentry's defaults, which hook some 40 server frameworks, databases and AI
SDKs. A release build's worker then answers its first request after about 315 ms at 121 MiB
(105 ms and 104 MiB with reports off); nearly all of the difference is loading Sentry's modules.

Volume is kept within Sentry's free Developer plan, whose monthly quotas are small (anything past
a quota is dropped until the next month):

- Errors: the same error (the app: its area, summary and detail; the worker: its exception types
  and messages) goes once per 10 minutes. Repeats within that time become breadcrumbs carrying
  their count, and the next event for that error has `repeats` in its extra data, so a player
  stuck failing is one event, not hundreds. This holds within one process: an app (or worker)
  that is started again sends its first one again.
- Traces: 1 in 10 in development and 1 in 50 in release, for stream resolutions and worker
  requests. A worker request is one span plus its HTTP calls; the Effect spans inside it are not
  sent.
- Logs: warnings and errors only (failed requests by their error code, failures the app
  recovers from), never info.
- Context: the OS (the worker sends only its name and version), the runtime (Node or Rust), and
  the release and environment. Device (CPU, memory, architecture, boot time), locale, timezone,
  process memory and the list of installed packages are not sent.
- Loaded programs: the app's reports name one, ghost-tv's own program, by its file name alone
  (`ghost-tv.exe`, `ghost-tv`), with its build identifiers (debug ID, code ID, its debug file's
  name), load address and size: what Sentry matches the debug files a release uploads by. Never
  the folder it runs from, and nothing about other libraries or software in the process
  (`apps/desktop/src/telemetry/images.rs`). The list is read once reports are on, on a thread of
  its own; a report sent before it's read, or if reading it fails, goes without it.

## Signing in

**Connect** (the account menu's Sign in and Connect accounts…, the top bar's Sign in, the Twitch
page, Settings › Accounts or the palette's "Connect account…") lists the services with the
account each is signed in as. Pick one to see its ways to sign in, wait for the one you picked
(Cancel stops it; a failure says why, with Try again), then its account (avatar, name, Sign out).
The same dialog takes Kick or a streamer tool later: each is another service with its own ways in.

- **YouTube → Sign in with browser** (first): Google refuses sign-in inside embedded browsers, so
  this opens your installed Chromium-family browser on a separate, throwaway profile (a private
  folder under `$XDG_RUNTIME_DIR`, `--password-store=basic`) at the login page. Once you're
  signed in, the app reads that profile's cookies for the service, closes the window and deletes
  the profile; your own browser profiles aren't involved. If the window doesn't close by itself
  within ~30 s (Chromium writes cookies to disk periodically), close it yourself: the app reads the
  cookies as it exits. `GHOST_TV_BROWSER=/path/to/browser` picks the browser.
- **YouTube → Import from <browser>**, one entry per browser profile found: Helium, Chrome,
  Chromium, Brave, Vivaldi, Edge and Opera (in `~/.config`, Flatpak's `~/.var/app` and Snap), and
  Firefox, LibreWolf, Zen, Floorp and Waterfox (from `profiles.ini`). Import is opt-in: a profile
  is read only when you pick it, once, and only the cookies the service needs: youtube.com's
  cookies for YouTube, twitch.tv's `auth-token` cookie for Twitch's perks. Nothing else in the
  profile is read (the query selects those hosts and names only). The cookie database is copied
  (with its WAL) into a private folder in `$XDG_RUNTIME_DIR` (mode 0700), read, and deleted.
  Chromium-family browsers encrypt the values with a key in the system keyring ("Chromium Safe
  Storage", "Chrome Safe Storage", "Brave Safe Storage"…; Helium uses Chromium's), read with
  `secret-tool`, which asks to unlock the keyring if it's locked. While that prompt is up the
  dialog says it's waiting for the keyring, with Cancel; after 60 s the import stops, importing
  nothing. Browsing keeps working meanwhile. Firefox's are in the clear
  (default container only).
- **Twitch** starts its device sign-in at once: the code shows large in the dialog and
  twitch.tv/activate opens with it filled in (Copy code and Open twitch.tv/activate are there if
  the browser didn't open). That gives Following. Then the dialog offers **Enable Twitch perks
  (ad-free with Turbo/subs)**: the twitch.tv web session, by a browser window or an import as
  above, so Streamlink plays as you. "Not now" skips it; Settings › Accounts or the dialog's
  Twitch account turns it on later. A `TWITCH_CLIENT_ID` that isn't a client id turns the
  device sign-in off: Connect's Twitch fails at once, saying so (the perks still connect).

A YouTube session is verified with YouTube before it's kept. A Twitch web session is checked with
Twitch (`id.twitch.tv/oauth2/validate`, which also gives the login shown) and then goes to
Streamlink as `twitch-api-header=Authorization=OAuth …` in each run's private config file (mode
0600, deleted once Streamlink has read it), never on its command line. Following uses the device
sign-in's own tokens. Sessions and tokens are kept only in the OS keyring, never in a file or a
log. The account pictures are YouTube's account photo and Twitch's profile image (Helix `users`).

## Layout

```
apps/desktop/         the Rune app (package and binary `ghost-tv`)
  src/app.rs          state, navigation, account, queue and worker-reply handling
  src/connect.rs      the Connect dialog's flow (services, sign-in steps, accounts) as a state machine
  src/ui/             top bar + sidebar, grid, Shorts grid, watch page, command palette,
                      settings page, icons
  src/palette.rs      the command palette's rows, keys and actions (commands, recent, themes)
  src/settings_page.rs  the settings page's pages and rows as data, and their search
  src/settings.rs     saved settings, queue, recent searches and visits (write-behind JSON)
  src/fuzzy.rs        fuzzy matching (palette, settings search, search suggestions)
  src/telemetry.rs    Sentry crash and error reports; src/scrub.rs what they must never carry
  src/suggest.rs      the search field's suggestions: local matches and YouTube's autocomplete
  src/theme.rs        OpenCode's themes mapped onto rune-kit
  src/playback.rs     embedded player lifecycle, mpv-window fallback
  src/resolve.rs      yt-dlp stream resolution and format choice per quality
  src/platform.rs     YouTube | Twitch: a card's platform and the window's mode
  src/twitch/         relay.rs Streamlink → pipe → mpv and its log; helix.rs Twitch's API;
                      auth.rs device sign-in; web.rs the web session Streamlink plays with;
                      mod.rs the Twitch side's state; avatars.rs channels' images
  src/ui/twitch.rs    Twitch's guide entries and pages; ui/twitch_pages.rs Browse, Channels,
                      search, and the category, Streams and channel page headers
  src/thumbs.rs       thumbnail fetch pool + disk cache + off-thread decode
  src/signin.rs       the sign-in window's throwaway profile; src/vault.rs keyring
  src/browsers.rs     installed browsers and their profiles, for "Import from <browser>"
crates/ghost-update/  the updater: the signed feed (minisign), downloads checked against it, the
                      AppImage replace and the Windows folder swap, the opt-in rule, its worker
                      (shown by apps/desktop/src/shell/update.rs and ui/update.rs)
crates/ghost-sys/     the OS process calls std has no safe API for (SIGTERM, parent-death
                      signal), behind safe functions; a cfg(unix) backend and a Windows
                      stopgap that kills instead of stopping cleanly (DEV-832)
crates/mpv-surface/   libmpv → surfaceless EGL (Windows: hidden WGL) → rune::NativeSurface
                      (GPU-only dmabuf or D3D11 path, readback fallback)
  src/vk_bridge.rs    Vulkan images shared with GL, blitted into linear dmabufs for Rune
  src/native/         native video: mpv drawing under the app's window (Linux Wayland; Windows)
  src/win/            Windows: libmpv-2.dll at run time, WGL, WGL_NV_DX_interop2 into D3D11
                      textures Rune opens by name, and native video's D3D11 device and
                      composition layer (docs/windows-port.md)
  examples/zerocopy_probe.rs  checks the GPU-only path on this machine without mpv
  examples/play.rs    plays a local file and prints the frame path (`--headless`, `--libmpv`)
  examples/native_check.rs  checks Windows' native video in a real window
  examples/playback_timing.rs  times starting, loops, resizes, seeks and switching, native or not
  examples/spike.rs   playback benchmark (`cargo run -p mpv-surface --example spike -- <url>`)
sidecars/youtube-worker/  YouTube.js JSON-lines worker (TypeScript); `browser-session.ts` reads a
                      browser profile's session (`browser-cookies.ts` the databases,
                      `chromium-keyring.ts` Chromium's key); `instrument.ts` sets up Sentry
                      (preloaded with `node --import` when reports are on), `sentry-scrub.ts`
                      scrubs its reports, `sentry-volume.ts` keeps them few and small
  build.ts            esbuild bundle into dist/ (main.js, instrument.js, source maps): about
                      100 ms to start instead of 380 ms unbundled
modules/stream-legacy/  the streamer tools: the standalone app (`ghost-stream`) as one transitional
                      module (its State in one slot, its poll a system, its view the Stream page,
                      its keys in the lowest band, its scenes `stream-*`); service/ finds or starts
                      the service, app/worker.rs talks to it off the UI thread
crates/stream-contract/  the service API's Rust types, generated (typify) from the Zod schemas in
                      sidecars/packages/contract (`bun run contract:generate`)
sidecars/             a Bun workspace (package.json, bun.lock) for the streamer tools' JS:
  host-service/       the HostService (Hono, twurple, drizzle/SQLite), compiled to one binary
  overlay/            the OBS bonus-hunt overlay (browser source, served on loopback)
  packages/domain/    the stream domain (ledger, hunts, Twitch, host) and its reference data
  packages/contract/  the Zod schemas the desktop's contract is generated from
  scripts/            build (compile the service, contract fixtures), maintenance, test fixtures
docs/stream/          the standalone app's CONTEXT.md, AGENTS.md and specs (paths as they were there)
scripts/dev           the development runner
scripts/guardrails.ts arch-check.ts (crate layers, unsafe allowlist, one rune source and rev, …)
                      and file-size.ts, with their lists (*-exceptions.txt, unsafe-allowlist.txt)
scripts/snap-diff.ts  renders every scene with a base build and this tree's, compares pixels
scripts/screenshots.ts  the README/site screenshots; screenshot-images.ts fetches their images
scripts/dev-channel/  numbers and publishes the build every merge makes (docs/dev-channel.md)
scripts/appimage/, scripts/windows/, scripts/release/  the packages, their tests, and releases
                      (docs/releasing.md)
apps/site/            the website at ghost-tv.quietghost.dev (static, on Cloudflare; apps/site/README.md)
```

The layout follows `docs/architecture-plan.md` (§2): `apps/` the shell, `modules/` the product
areas, `crates/` shared crates, `sidecars/` the JS processes.

## Checks

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings   # the lints are [workspace.lints] + clippy.toml
npm test
npm run typecheck                             # the worker and scripts/
npm run lint                                  # oxlint + the anti-slop rules for sidecars/ and scripts/
npm run guardrails                            # or scripts/guardrails.sh: arch-check + file size
scripts/snap-diff --max-percent 0             # every scene vs origin/master (needs ImageMagick)
scripts/dev -- --snap grid.png --scene grid   # headless render with sample data; scenes: grid,
                                              # watch, theater, mini, mini-light, mini-twitch,
                                              # mini-twitch-light, settings, settings-search,
                                              # settings-empty, settings-fuzzy, palette,
                                              # palette-search, palette-themes, search-suggest,
                                              # quality, themed, themed-light, channel, shorts,
                                              # twitch, twitch-code, twitch-browse,
                                              # twitch-category, twitch-streams, twitch-channels,
                                              # twitch-search, twitch-suggest, twitch-channel,
                                              # twitch-channel-offline, sign-in, sign-in-twitch,
                                              # settings-accounts, settings-accounts-out,
                                              # update-available, update-ready, update-settings,
                                              # update-ready-dev, settings-about-dev (as a dev
                                              # channel build shows them),
                                              # settings-<page>-dark/-light (general, appearance,
                                              # playback, shortcuts, accounts, about) and
                                              # settings-notices-dark/-light, in Rosé Pine
# the streamer tools' 107 scenes are stream-<name> (as the standalone app named them):
#   scripts/dev -- --snap home.png --scene stream-home --size 1240x800
scripts/screenshots   # the README/site screenshots, with openly licensed sample images
                      # (docs/images/CREDITS.md) fetched into target/screenshot-images/; scenes
                      # draw them with GHOST_TV_SCENE_IMAGES=<dir> and --snap … --settle
# The demo scenes (demo, demo-signed-out, demo-queued; app/scenes/demo.rs) go anywhere in the
# app on sample data, for recordings: with GHOST_TV_SCENE_IMAGES and GHOST_TV_SCENE_DEMO=<reels>
# set, a --script run's pages, suggestions, sign-in and playback answer after a real session's
# waits. Debug builds' headless runs only.
(cd sidecars && bun install && bun run check)   # their lint, format, typecheck, contract, tests
(cd sidecars && bun run build:service && bun run test:service)   # the compiled service + smoke
GHOST_STREAM_SERVICE=$PWD/sidecars/build/service/ghost-stream-service \
  cargo test -p ghost-module-stream-legacy -- --ignored   # the supervisor against the real service
GHOST_TV_KEYRING=memory scripts/dev   # debug builds: sessions and the streamer service's token key
                                    # stay in memory for the run, never the OS keyring (isolated test
                                    # runs; release builds ignore it)
GHOST_TV_SMOKE="lofi" cargo run -p ghost-tv         # debug: search, play, report, quit
                                    # (+ GHOST_TV_SMOKE_QUALITY=720 switches quality halfway)
GHOST_TV_SMOKE="twitch.tv/<login>" cargo run -p ghost-tv   # the same for a Twitch stream
                                    # (+ GHOST_TV_SMOKE_MINI=1: a third on the watch page, a third in the
                                    #  mini-player, a third in it while browsing; CPU per third)
GHOST_TV_SMOKE_TWITCH_SIGN_IN=1 cargo run -p ghost-tv      # prints the Twitch sign-in code, then Following
GHOST_TV_STREAMLINK_LOG=1 cargo run -p ghost-tv     # Streamlink's log on stderr
GHOST_TV_MPV_LOG=all=info cargo run -p ghost-tv      # mpv's log on stderr
GHOST_TV_UPDATE_FEED=http://127.0.0.1:8000/stable.json cargo run -p ghost-tv   # debug: check a test
                                    # update feed (built with GHOST_TV_UPDATE_PUBKEY*; docs/releasing.md).
                                    # A build versioned 0.0.0-dev-N takes the folder instead, laid out
                                    # as published: latest, dev-<N>/dev.json and .minisig
                                    # (GHOST_TV_DEV_PUBKEY*; docs/dev-channel.md)
GHOST_TV_TOOLS_LIST=http://127.0.0.1:8000 GHOST_TV_TOOLS_TEST_PUBKEY=RW… cargo run -p ghost-tv
                                    # debug: check test tools lists served as published (latest,
                                    # tools-<sequence>/tools.json and .minisig), signed with that
                                    # key; its tools go to tools-test/ in the data folder, which
                                    # release builds never read (docs/releasing.md, "The tools list")
```

Debug builds print Rune performance warnings (blocking the UI thread, commits during scroll,
idle redraws); keep them at zero.

## Workflow

- Work on a branch, ideally in its own git worktree: `scripts/dev` reads `.env` from the
  worktree, then from the main checkout, so every worktree shares one `.env`.
- Open a pull request to `master`. CI (`.github/workflows/ci.yml`) builds the workspace, runs
  clippy with `-D warnings` and the tests, the YouTube worker's typecheck, lint and tests, the
  guardrails, and the streamer tools' sidecar checks.
- CI doesn't run `scripts/snap-diff` (it needs a GPU adapter and builds the base twice): run it
  locally before merging a change that could move pixels.
- Each merge to `master` becomes a dev build that machines on the dev channel take by themselves
  (`.github/workflows/dev.yml`; docs/dev-channel.md). The pull request's title is what they show as
  "what changed".
- The website (`apps/site`) deploys from `master` by `.github/workflows/site.yml` when a push
  touches it; see `apps/site/README.md`.

## Licences and third-party notices

ghost-tv is MIT (`LICENSE`). Code copied into the repo keeps its licence beside it (for example
`crates/ghost-kernel/LICENSE.opencode-rune`, `tools/oxlint/anti-slop/LICENSE`). Rune comes from
ghost-tv's fork (`docs/rune-fork.md`).

Releases ship a `THIRD_PARTY_NOTICES.md` listing every library and asset they include, with its
licence. It isn't kept in the repo: the release workflow generates it with `scripts/notices` (from
`licenses/notices.md`, `licenses/about.toml` for cargo-about 0.9.3, and the lockfiles). To see it
locally, run `npm ci`, `bun install` in `sidecars/`, then `scripts/notices`; it writes
`target/THIRD_PARTY_NOTICES.md`. CI runs it when dependencies change, so a dependency under a
licence that isn't accepted fails the pull request (`.github/workflows/notices.yml`).
