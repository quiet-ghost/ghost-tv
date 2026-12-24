# Blood player experiment

A side-by-side video player: Blood owns lifecycle, settings, controls and telemetry, while libmpv,
linked in-process through a small C bridge, decodes and presents into a native window. It measures a
**rendering path**, not a language, and is not a claim about GPU cost. The app is unaffected: this
is not a port. A separate [offline demo](#offline-demo) tries an in-app mini-player, settings, themes
and a locally saved library inside the lab. An opt-in [provider mode](#provider-mode-opt-in-linux-only)
puts the same interface over YouTube search and Twitch; it is the only mode that uses the network.

Everything below describes Linux (X11) unless it says otherwise. Provider mode is Linux only. The
experimental native Windows prototype is offline only: see [Windows](#windows-experimental).

## Prerequisites

Linux x86_64 on an NVIDIA desktop (X11 or Xwayland) with:

- libmpv 0.42.0, libX11, libXrandr and Cairo (with its Xlib surface) with headers,
  `/usr/bin/python3` 3.10 or newer ([provider mode](#what-it-needs), `provider-smoke`, `handoff-smoke`,
  `motion-smoke`, `resize-smoke`, `resource-bench` and `video-smoke` need 3.11), `ffmpeg` with libx264. The libXrandr
  headers come with `libxrandr` on Arch and `libxrandr-dev` on Debian
- Blood: `./run` uses the `blood` on `PATH`, or else `~/.local/bin/blood`, and `package.blood` pins no
  version. The Linux build was built and tested with 0.0.21. The Windows CI job is older:
  [`windows/emit.sh`](windows/emit.sh) downloads 0.0.19, pinned by SHA-256. No Windows run with 0.0.21
  is claimed
- PangoCairo and GLib/GIO (`gio-2.0`) with headers, for text fields and accessibility. The include
  paths in `package.blood` are Arch Linux's
- for `bench` and `smoke`: Sway, Xwayland, `/dev/dri/renderD128`
- for the `smoke` commands: `grim`, and Pillow for `/usr/bin/python3`
- for [`resize-smoke` and `resource-bench`](#resize-check-and-resource-measurement): Sway, Xwayland,
  `/dev/dri/renderD128` and Pillow for `/usr/bin/python3`; `resize-smoke` also needs `grim`.
  `resource-bench` can use `nvidia-smi` for GPU figures and `glxinfo` to identify Xwayland's GL
- for `input-smoke`: also `xsel`, `dbus-daemon` and `gdbus`
- for `bench`, `demo-bench` and `input-bench`: `xrandr`
- for `bench` only: the repository's Rust toolchain and the `mpv` command; optionally `glxinfo`, to
  confirm NVIDIA GL, and `nvidia-smi`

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
URLs are accepted ([provider mode](#provider-mode-opt-in-linux-only) is a separate command). The only input is a generated, moving 15 s
`fixture.mp4` (1920x1080, 30 fps H.264, 440 Hz AAC tone). The launcher builds what it needs.

The built player takes the same three flags. The harness instead starts it as `--measure FD`,
optionally followed by one of `--no-overlay` or `--show-controls`. The offline demo has its own
[commands](#offline-demo). These runs, `smoke` and `bench` save nothing.

## Controls

These are the on-video controls of the fixture player, which `smoke` and `bench` run. The offline
demo and provider mode show them in fullscreen only; otherwise their watch page has a
[control strip](#watch-and-theater) under the video.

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
./run --demo                  # muted; saves your choices; stays until you quit or close the window
./run --demo --no-save        # read and write no profile
./run --demo --loop --audio   # loop the current clip for this run, with sound
./run demo-smoke NEW_DIR      # automated playback check at a small size; NEW_DIR must not exist yet
./run nav-smoke NEW_DIR       # automated navigation check at a small size; NEW_DIR must not exist yet
./run profile-smoke NEW_DIR   # automated settings and restart check; NEW_DIR must not exist yet
./run input-smoke NEW_DIR     # automated text, clipboard and focus check; NEW_DIR must not exist yet
./run input-bench             # input and scroll timing on a private virtual display
./run demo-bench              # watch against mini on a private virtual 4K output
```

`--demo` comes first; only `--loop`, `--audio` and `--no-save` may follow it. Unlike the runs above,
an interactive demo has no time limit, and it holds the GPU lock until you close it.

`--loop` applies to that run only and is never saved; **Loop single clip** in settings is the saved
choice. Either one repeats the current clip while the queue is empty. The demo is silent without
`--audio`, which is not saved either.

The posters and the 12 silent-by-default clips are generated locally from openly licensed stills.
The clips are **motion studies**, a digital camera move over one image with a sine tone, not
excerpts from the films named beside them. [`DEMO-CREDITS.md`](DEMO-CREDITS.md) lists every source.

### Pages

The header has the hamburger, wordmark, navigation buttons, search, the queue and settings; Ctrl+K
opens the command palette. A button that cannot act is not shown. The hamburger collapses or expands the sidebar; the sidebar button beside it, or Ctrl+B, hides or
shows it. A narrow window has no sidebar button, and the hamburger hides or shows the sidebar. The
YouTube/Twitch switch is at the top of the sidebar. Both sides use the same 12 local clips.

- **YouTube:** Home lists all 12. Subscriptions lists followed channels, History the clips you have
  opened, and Watch later and Liked what you marked. Shorts is empty: there are no vertical clips.
- **Twitch:** Following lists followed channels, Browse has category tiles for Studio and Space,
  Streams is an archive of the local clips (nothing is live) and Channels has one tile per author.

The sidebar on both sides also opens the Studio and Space pages. A new or reset profile follows two
channels as synthetic sample data, not anyone's subscriptions.

Save, Like and Follow buttons below the video in watch mark the current clip or its author. Search
matches clip titles and authors.

### Queue and loop

Add or remove a clip with the small button on its card; the playing clip cannot be queued, and no
clip is queued twice. In the queue, click a row to play it (which removes it from the queue), move
it up, remove it, play the next one or clear the list.

When a clip ends, the next queued clip plays, in watch or mini as before. With an empty queue,
**Loop single clip** (or `--loop`) repeats the current clip; otherwise the demo returns to browsing.

### Input

| Input | Action |
|---|---|
| Click a card | play it, or open its category or channel tile |
| Tab, Shift+Tab, arrows, Enter; mouse wheel | [move focus](#keyboard-focus) and activate it; scroll |
| Right-click, Menu or Shift+F10 | open the [context menu](#context-menus) |
| `/` | search, with suggestions |
| Ctrl+K | command palette: commands, settings, clips, pages and recent searches; the wheel scrolls it |
| Ctrl+P | [settings](#settings-and-themes), opening on General |
| Ctrl+B | hide or show the sidebar |
| Alt+Left, Alt+Right | back and forward; back from watch moves the clip to mini first |
| `+` or `=` | queue or unqueue the focused or hovered clip |
| Shift+N | play the next queued clip, staying in watch or mini |
| `i` | switch between watch and mini |
| `t`, or the theater button | in watch, switch between the default and [theater](#watch-and-theater) view |
| Click the watch video (not in fullscreen) | pause or resume |
| Backspace, or the "Mini player" button | watch to mini |
| Drag the mini header or video | move it; on release it snaps to the nearest corner |
| Click the mini video, or its expand button | back to watch |
| Mini pause and close buttons | pause or resume; stop and return to browsing |
| `k`, Space | pause or resume |
| `m` | mute or unmute |
| Escape | cancel composition; else close a menu or panel, else leave fullscreen, then watch to mini, then close mini |
| `q`, window close | quit |

While search, the palette or the theme list is open, typing goes to its [text field](#text-fields),
including `q`, `t`, Space and Shift+N, and unrelated shortcuts are blocked. Ctrl+K still toggles the
palette, or returns from the theme list to the commands, unless text is being composed. Up, Down and
Tab move the selection (Shift+Tab goes back), and Enter runs it. In the queue, Delete removes the
selected row. A click outside a panel only closes it. The [keys above](#controls) work in watch too,
except that Escape follows this table, and while a clip plays the arrow keys seek and change volume
as usual.

With a clip open, the palette can also pause, mute, minimize or expand, stop, Save, Like, Follow
and, if clips are queued, play the next one.

The palette also reaches themes and appearance: type `theme` or `change theme` and press Enter for
the theme list; `light`, `dark` or `system` sets the color scheme; `accent purple` or
`accent default` sets the accent.

### Text fields

Search, the command palette and theme search share one single-line editor.

| Input | Action |
|---|---|
| Left, Right, Home, End | move the caret; Left and Right step over one whole character as you see it |
| Ctrl+Left, Ctrl+Right | move by word |
| Shift with any of the above | extend the selection |
| Ctrl+A | select all |
| Backspace, Delete | delete the selection, or one character |
| Ctrl+Backspace, Ctrl+Delete | delete by word |
| Ctrl+C, Ctrl+X, Ctrl+V | [copy, cut, paste](#clipboard) |
| Click, Shift+click, drag | place the caret, extend, select |

A character here is a Unicode grapheme cluster (UAX #29), so an accented letter or an emoji sequence
is not split. The field scrolls to keep the caret in view.

### Input methods

Composed text from an input method appears underlined at the caret and replaces the selection only
when you commit it. While composing, shortcuts, Enter and the arrows are ignored by the demo, Escape
cancels the composition before it would close the panel, and the context menu does not open. Losing
focus or closing the field cancels it too. The candidate window is asked to open below the caret.

- **Linux:** input arrives through X11's input method protocol (XIM), so an input method needs to
  offer XIM, also under Xwayland, and the desktop needs `XMODIFIERS` set for it (for Fcitx5,
  `@im=fcitx`). A server without inline composition support may show the composition itself, or
  give the demo nothing to underline. Without an input method, Ctrl+Shift+U, then the hexadecimal code
  point, then Enter types that character; Escape cancels.
- **Windows:** the system's input methods (IMM32) and ordinary Unicode character input.

Fcitx5 Pinyin was tried through XIM on a private Sway with Xwayland, with its `UseOnTheSpot=True`
setting: "ni hao" showed as inline composition, Escape cancelled it, and Space committed 你好. That was
a separate test: the automated runs, including `input-smoke` with its Ctrl+Shift+U entry, use no real
input method.

### Clipboard

Copy and Cut act on the selection only; a cut removes it only once the copy has succeeded. These and
Paste use the system clipboard (`CLIPBOARD` on X11), only while a text field is open and only when
you ask. A paste arrives a moment after the request and is not applied to a different field.

Pasted text must be a single line without control characters, and the field must stay within its
limit. Otherwise the whole paste is rejected with a message; nothing is cut short. A trailing line
break also counts. On X11, copied text may not outlive the demo unless a clipboard manager keeps it.

### Context menus

Right-click a clip card or a queue button, or press Menu or Shift+F10 for the focused card: queue or
unqueue, Save, Like and Follow. In a text field the menu has Copy, Cut, Paste and Select all, and
keeps what you typed and selected. Escape or a click outside closes a menu and does nothing else.
Empty space has no menu.

### Keyboard focus

Tab and Shift+Tab move through the cards and on to the controls in the header and sidebar; Shift+Tab
from the first card goes to the Settings button. The watch control strip's buttons are included. A
focused control has a ring, and Enter activates it. Closing a panel puts focus back.

### Tooltips and messages

Resting the pointer on a control or queue button names it. Actions and failures show a short message.
Both are drawn in the interface around the video, never over it, and are not shown in fullscreen. A
tooltip clears when the pointer leaves the control; a message times out by itself.

### Accessibility

The demo describes what is visible to the platform's accessibility interface: names, roles, focus and
selection of at most 48 items, such as controls, clip titles, menu items, settings rows and the queue.

- **Windows:** MSAA, with focus and change notifications.
- **Linux:** AT-SPI. Every interactive `./run --demo`, including with `--no-save`, asks the desktop's
  session bus for its accessibility bus and, if there is one, publishes this description there. It is
  not opt-in, so other programs on that bus can read it. The built player run directly publishes only
  on a bus whose address is given in `GTV_BLOOD_A11Y_BUS`; `input-smoke` gives it a private one.

This is a read-only subset of names, roles, focus and selection, not full accessibility or screen
reader support. Nothing can be activated through it, it has no
text interface, and what you type, your search history and file paths are never exposed.

On Linux, embedding in a private AT-SPI registry, the children's roles and focus, and detaching were
separately checked with GDBus. That does not check spoken feedback, and no screen reader has been
tested.

### Reduced motion

The sidebar glides as it collapses or expands, the video moves between watch and mini-player as the
same window, the sign-in dialogs and account menu ease in and out, selection and hover tints fade,
and messages slide in briefly. The command palette itself appears at once. Nothing animates at rest.
With reduced motion these changes are immediate, and messages still expire. It is on with
`GTV_BLOOD_REDUCED_MOTION=1`, and also:

- **Linux:** with `GTK_ENABLE_ANIMATIONS=0`. An interactive `./run --demo` (including with
  `--no-save`) or `./run --providers` also asks the desktop portal, and turns it on if the portal
  reports reduced motion or GNOME's animations turned off. There, `GTV_BLOOD_REDUCED_MOTION` set to
  any other value overrides these hints. The built player run directly asks no portal.
- **Windows:** when client area animations are turned off.

The launcher reads these from your environment for interactive demo and provider runs only; its
automated runs do not pass them on.

### Unicode limits

- A field holds at most 1024 bytes of UTF-8, which is fewer characters outside ASCII. One commit or
  paste from the system is limited to 4096 bytes before that check.
- Text is shaped by Pango on Linux and Uniscribe on Windows with the fonts installed; a missing font
  shows as a placeholder. The caret moves in logical order, which in right-to-left and mixed text
  differs from the visual order.
- Search ignores letter case, including on accented letters (`ÉTÉ` matches `Été`), but does not
  normalise: `e` does not match `é`, nor do composed and decomposed spellings match each other.
- The interface itself is in English.

The demo has no accounts, network requests, live streams or real subscription data. It borrows
ghost-tv's look, navigation and settings ideas; it is not the app and does not match it feature for
feature.

### Layout

The demo and provider mode share one layout, modelled on the desktop app's. Sizes are design pixels:

- A 56 px header. The sidebar is 232 px wide from a window width of 1100, and 150 px from 900 to 1099;
  narrower windows fold or hide it.
- From 1100: cards are 16:9, at least 270 px wide (170 with compact grid), 16 px apart and at most six
  across. At 1280x720 that is three columns of 322x181.
- At 1280x720, with the sidebar expanded, the watch video is 566x318 (1040x544 in theater view), and
  the mini-player is 360x203.
- The command palette, theme list, settings and sign-in dialogs darken the interface behind them. The
  video is neither dimmed nor read. In a desktop-size window, at least 1100x660, Settings is a page
  under the header, and the header is not darkened.

This is parity of layout and style only, not of pixels. Controls with nothing behind them here are
left out. In the interface, Linux draws text with Pango in Inter if it is installed, and otherwise in
a fallback (Adwaita Sans, then the system sans-serif); Windows uses Segoe UI.

On Linux, an interactive demo or provider run chooses its scale like this:

1. `GTV_BLOOD_UI_SCALE`, a whole percentage from 100 to 200, for example
   `GTV_BLOOD_UI_SCALE=150 ./run --demo`, always wins, on every screen. Any other value stops the launch
   with a message.
2. On Hyprland with `xwayland:force_zero_scaling` on, the window takes the scale of the screen that
   shows most of it, whichever screen has focus. It follows the window as it opens, moves or is
   resized, also between screens with different scales, and keeps the current scale on an exact tie.
3. On Hyprland with that option off, Hyprland already enlarges the window, so the player stays at 100%.
4. Elsewhere, or if the screens cannot be read or matched, the X display's `Xft.dpi`, and otherwise
   100%.

For the second case, the launcher reads each enabled screen's connector name, position, size and
scale once, at launch. The player matches them to XRandR's monitors and follows XRandR layout
changes, but it does not reread the scales: after adding a screen or changing a scale or
`force_zero_scaling`, quit and launch again.

The result is held to 100 to 200%. A window too small for it draws the interface smaller, down to
100%, to keep room for at least 640x360 design pixels.

### Watch and theater

The offline demo and provider mode share this page.

- **Default view:** the video, with its control strip, title and author below it. Where the page is
  at least 1000 px wide, recommendations sit in a column beside them.
- **Theater view:** `t` or the theater button. The video area spans the window beside the sidebar, and
  the rest, recommendations included, moves below it. `t` or the button switches back. The clip is
  not reloaded. In a text field, `t` is just a letter.
- **Control strip:** always shown under the video, never over it: play or pause, next (only with
  something queued), mute, volume, a seek bar (not for a live stream), mini-player, theater and
  fullscreen. There are no quality, chat or rewind-live controls.
- **Queue:** queued items come first in the recommendations, as small numbered rows. Reorder, remove
  or clear them in the queue panel. The mini-player keeps its own header buttons and progress line.
- **Fullscreen:** the [on-video controls](#controls) replace the strip.

On a short window, scroll to reach what does not fit. In theater view, where the content overflows,
the picture may become compact while you scroll.

### Settings and themes

Settings is drawn over the video in the same window. Changes apply at once. Tab moves from General to
Appearance to Playback and round again, Up and Down move between rows, Enter acts and Escape closes.
Everything can also be clicked.

| Tab | Rows |
|---|---|
| General | compact grid, show the sidebar, collapse the sidebar, clear recent searches, clear history, reset |
| Appearance | color scheme (System, Light, Dark), accent color, theme search and a gallery of all themes |
| Playback | loop single clip, resume, volume (Left and Right change it by 5) |

All 47 bundled themes are offered, each in light and dark. A new profile starts on Rosé Pine with
the System scheme and the theme's own accent. Highlighting a theme in the theme list previews it;
Enter or a click keeps it, and closing the list any other way restores the previous one. An accent
pick is remembered per theme, and only the accents that theme has are offered.

The theme colors the demo's interface, its player controls and the mini-player's progress line.
Badges on posters and videos and the white playback icons keep their own colors, and the players
outside the demo are unchanged.

System uses a light or dark hint read once at launch, and only by a launch that saves. `./run --demo`
asks the desktop portal (`org.freedesktop.appearance`, `color-scheme`); without a stated preference it
takes light from a `GTK_THEME` ending in `:light` or `-light`, and otherwise dark. With `--no-save`,
System is always dark. The built player run directly is dark unless `GTV_BLOOD_SCHEME=light` is set.

The palettes are built into the program: [`generate_themes.py`](generate_themes.py) writes
`src/theme_data.blood` from the app's bundled themes, and no theme file is read while it runs. Unlike
the app, it also adjusts the neutral text colors, secondary ones included, to keep at least 4.5:1
contrast on the surfaces they are drawn over. Those themes come from opencode-rune, under
[`LICENSE.opencode-rune`](LICENSE.opencode-rune).

Clearing recent searches, clearing history and resetting each ask first, with Cancel selected: press
Right then Enter, or click the labelled button. Clearing history also clears saved positions, and the
open clip's position is not recorded again until a clip is next loaded. Reset returns preferences,
library and queue to a new profile's without stopping playback, and deletes no files.

### What is saved

An interactive `./run --demo` keeps one text file:

```text
${XDG_STATE_HOME:-$HOME/.local/state}/ghost-tv-blood-demo/state.txt
```

On Windows it is under [`%LOCALAPPDATA%`](windows/README.md#what-is-saved). The file uses schema version
1 and is at most 32768 bytes. An empty `state.lock` beside it keeps a second demo out and can remain
after the demo closes.

- **Saved:** theme, color scheme, accent picks, loop, compact grid, sidebar state, theater view,
  mini-player corner, the YouTube/Twitch side, volume, resume, history, playback positions, Save, Like and Follow marks,
  recent searches and queue order.
- **Not saved:** what was playing, `--loop`, `--audio`, mute, anything half-typed, an open panel or a
  theme preview.
- **When:** once, on a clean close, and only if something changed. Nothing is written while you watch,
  so a crash or a killed process loses that run's changes. With the controls hidden, progress is noted
  in memory once a second, so a saved position can trail where you quit by about a second.
- **Restarting:** the demo opens on browse. Nothing plays, and the restored queue does not start,
  until you choose something.
- **Resume:** a clip left between 1 and 14 s of its 15 s continues from there. Under 1 s, from 14 s,
  or at the end, the position is forgotten. With resume off, positions are neither used nor recorded,
  and earlier ones are kept.
- **Retired names:** a stored clip or channel that the library no longer has is ignored, and dropped
  the next time a changed profile is saved.
- **Problems:** if the file is damaged, from an unknown version or unsafe to use, or another demo
  holds it, the run is read-only and the file is left as it is. To start over after damage, close the
  demo and move `state.txt` aside yourself; reset does not repair it.
- **Paths:** a symbolic link anywhere in the folder's path is not supported, and makes the run
  read-only. A read-only `state.txt` still loads; saving then fails at exit, with a message, and the
  file is left intact.

The file is not encrypted, so anyone who can read it can see your history and recent searches. It
holds no media paths, and no login or keyring is involved. `--no-save`, `demo-bench`, `input-bench`,
`demo-smoke`, `nav-smoke` and the player run directly read and write no profile of yours;
`profile-smoke` and `input-smoke` create temporary profiles of their own.

Recent searches may now contain any text the field accepts, under the same schema version 1. Earlier
builds of the demo read printable ASCII up to 64 bytes only: they treat a profile holding a longer or
non-ASCII search as damaged, open read-only and leave the file as it is. Clear recent searches in this
build before going back to one.

Theater view adds a line to the profile only while it is on. Earlier builds do not know it and treat
such a profile as damaged, as above: switch theater view off and quit before going back to one.

### How the video stays put

- One libmpv handle and one video child window live for the whole run. Watch and mini only move or
  resize that child's native slot, so the playing clip keeps its decoder instance and is not
  reloaded. Stopping returns to browse and hides the slot; stopping or choosing another clip ends
  that decoder's work, while the handle and window remain.
- Search, the palette, the queue, settings and context menus are drawn in a second native child window stacked
  above the video. It does not take focus: input still arrives at the main window.
- mpv still draws straight into its own window (direct VO). The player reads back and uploads no
  video pixels, draws nothing in the parent per frame and does not poll for events.
- The interface around the video is drawn separately and cached: Cairo into an off-screen X11 pixmap
  on Linux, GDI into a memory bitmap on Windows. It is repainted for changes such as view, selection,
  hover or pause, not on playback ticks or while the mini-player is dragged. The control strip is the
  exception: while a seekable clip plays, it alone is redrawn four times a second.
- Blood owns the layout, styling, hit testing, editing, input and transitions; C only provides
  windows, drawing primitives and the system's text input, shaping, clipboard and accessibility.
- Tooltips, messages and [animations](#reduced-motion) wake the player only while they need to.
  Apart from the control strip, nothing is redrawn periodically once they are done. This is not
  Blood's `pkg/ui`, whose Linux external texture hooks are stubs.
- On Linux the interface windows have a solid background, and damaged areas are copied from the
  cache. While a window is larger than its last drawing, the new area stays plain. The drawing is not
  set as the window's background: X11 would tile it, repeating old content after a resize.

### Automated demo runs

These run in the private Sway, muted, under the same GPU lock, and fail at once if it is held.

- `demo-smoke` drives the demo with synthetic events and saves screenshots into `NEW_DIR`, with the
  same limits as [`smoke`](#smoke). It cannot inspect the decoder object itself: for continuity it
  checks the X11 child window IDs, the playback clock, the video track and codec names with
  `hwdec-current`, and the count of files mpv actually started loading.
- `nav-smoke` drives search, pages and the queue the same way, with synthetic events only.
- `input-smoke` drives text editing, menus and focus at 1280x720, types Unicode through the
  Ctrl+Shift+U entry, and uses `xsel` and a private D-Bus to check clipboard and accessibility. The
  clipboard and buses are the private session's, never yours. It restarts the player on a temporary
  profile to check that a Unicode search is kept.
- [`input-bench`](#input-and-scroll-timing) times input and scrolling.
- `profile-smoke` launches the demo several times, one after another. Restarts on one temporary
  profile check that settings, theme, library and resume position survive without autoplay; further
  runs check that a demo without a profile, or with a damaged one, writes nothing. It never touches
  your own profile or reads your color scheme.
- `demo-bench` uses a 3840x2160@144 virtual output with a 2560x1440 client, and puts the generated
  1080p30 `fixture.mp4` in place of the first clip, so that watch and mini play the same video. It
  prints JSON; read it as [Reading the numbers](#reading-the-numbers) describes. Nothing is
  established about a physical screen or about real-world media.
- `./run motion-smoke` checks the [animations](#reduced-motion) with synthetic input. It takes no
  other arguments, runs on Linux only and needs Python 3.11 or newer. It takes no action on your
  desktop and uses no network.

Each second the demo prints a `shell=` line with the view, item, count of interface repaints and the
video's rectangle beside the usual status. The harness reads the same state, plus the number of
files loaded, from the mpv property `user-data/blood-shell`:
`view:item:paints:x:y:width:height:loads`.

Editing state is printed as `edit=` and published as `user-data/blood-edit`, as numbers only:
`caret:anchor:composition bytes:menu:menu item:tooltip:message`. Caret and anchor are byte offsets,
menu is `0` none, `1` clip or `2` text, the item counts from zero, tooltip is a control id or `-1`,
and message is `1` while one shows.

Navigation state is printed as `nav=` and published as `user-data/blood-nav`, with no typed text:
`mode:page:panel:draft length:queue length:first queued:sidebar:compact:loop`. On a new profile it
starts as `yt:home:closed:0:0:-1:0:0:0`. An empty queue has first item `-1`; sidebar is `0`
expanded, `1` collapsed or `2` hidden.

Appearance and library state is printed as `look=` and published as `user-data/blood-look`:
`theme:effective theme:scheme:dark:accent:settings tab:confirmation:storage:history:saved:liked:followed:recent:volume:resume`.
The themes are ids and the rest are numbers: scheme is `0` System, `1` Light or `2` Dark, and storage
is `0` none, `1` writable or `2` read-only. The last items before volume are counts. A new profile
without storage reads `rosepine:rosepine:0:1:0:0:0:0:0:0:0:2:0:100:1`. No typed text or path is
printed.

### Input and scroll timing

`./run input-bench` runs the offline demo in the private Sway on a 1280x720 output, resizes its
window to 640x270, sends it synthetic input and prints JSON. After two warm-up cycles it measures up
to 50 cycles, as many as fit its time budget. Its timings are what the harness
observes: from sending an event until the player reports the result or the popup's pixels show it.
They include X11 delivery, the player's handling and the harness's own waiting.
They are not key-to-screen or wheel-to-screen latency, and say nothing about a physical keyboard, an
input method, frame pacing, scrolling smoothness, a real display or Windows.

Run it several times with other work stopped, report the median with the lowest and highest, and
compare only runs made on the same machine with the same build settings. No results are recorded here.

## Provider mode (opt-in, Linux only)

The demo's interface over two real services: anonymous YouTube search and playback, and Twitch with
a device code sign-in. It is an experiment beside the app, not a replacement for it, and it shares no
sign-in, profile or settings with the app or the demo.

**Against the real services, the owner has checked only Twitch sign-in and an earlier stream, by
hand.** A later live stream showed black, and why is not yet known. The sign-in check predates the
current dialogs: opening the activation page, **Copy code** and **Open again** have not been verified
there. Treat everything else as unverified, including the
[playback handling](#when-video-does-not-appear), for which there is only evidence from local
generated media. See [what is and is not tested](#tested-and-deferred).

```sh
cd experiments/blood
cargo build --manifest-path twitch/Cargo.toml --locked   # once, for Twitch
./run --providers --allow-network                        # muted
./run --providers --allow-network --audio                # with sound
./run --providers --allow-network --diagnose             # also print video diagnostics
```

`--allow-network` is required. Only `--audio` and [`--diagnose`](#diagnostics) may follow it, each
once and in either order; neither can be combined with `--demo`, a benchmark or a smoke run. Starting
provider mode contacts neither service and reads no keyring;
requests follow from what you do. Like the demo, it holds the GPU lock while open.
[`GTV_BLOOD_UI_SCALE`](#layout) enlarges its interface too.

### What it needs

The [prerequisites](#prerequisites) for an interactive run, `/usr/bin/python3` 3.11 or newer, and:

| For | Needed |
|---|---|
| both | `/usr/bin/curl`, and Pillow for `/usr/bin/python3` |
| YouTube search | Node.js 22.18 or newer, with the repository's npm packages already installed (`npm ci` at the root) |
| YouTube playback | a current `/usr/bin/yt-dlp` that accepts `--no-js-runtimes` and `--extractor-retries` |
| Twitch sign-in and lists | `cargo` for the build above, `/usr/bin/secret-tool` (libsecret) and an unlocked Secret Service keyring on your session bus |
| Twitch playback | `/usr/bin/streamlink` 7.5 or newer |
| opening Twitch's activation page | PyGObject (`gi`) for `/usr/bin/python3`, and a desktop portal that can open links, on a local session bus |

The launcher installs and downloads no tools. It bundles the existing
[`sidecars/youtube-worker`](../../sidecars/youtube-worker) into a temporary folder on each provider
launch, and uses the helper only if it is at `twitch/target/debug/blood-twitch`. If your Cargo setup
puts build output elsewhere, add `--target-dir twitch/target` to the build. A missing piece shows as
an error when you use that feature; the other side keeps working.

The helper signs in with ghost-tv's public Twitch client id; set `TWITCH_CLIENT_ID` to use another.
It asks only to read the channels you follow (`user:read:follows`).

### Using it

**YouTube** is always signed out; its entry in the account dialog only explains why. Type a search
and press Enter; nothing is sent while you type. Click a result to play it. The whole clip is fetched
before it starts, so expect a wait.

**Twitch** opens signed out, and everything there needs a sign-in:

1. Press the account button at the top right, or `a`, and pick Twitch.
2. Choose **Sign in with device code**. A short code appears, and your desktop portal is asked, once,
   to open Twitch's activation page with that code in your default browser.
3. In the browser, check that the address is `twitch.tv` and the code matches, sign in there if asked,
   and approve only if you agree to what it lists. Nothing is approved for you, and the player asks
   for no password.
4. Following loads with your live followed channels. Streams lists top streams, and search looks for
   live channels.

While the code is shown, the dialog offers:

- **Cancel**, selected at first. Escape does the same. Clicking outside does not cancel.
- **Copy code**, which puts the code on your X11 clipboard (`CLIPBOARD`) only when you choose it. A
  clipboard manager may keep it; without one, it may not outlive the player.
- **Open again**, which asks the portal once more, for example after you closed the page.

Arrows, Tab and Shift+Tab move between them, and Enter activates the selected one.

If no page opens, type `twitch.tv/activate` into a browser yourself and enter the code. The automatic
page's address is `https://www.twitch.tv/activate?public=true&device-code=` followed by the short code
on screen. Your browser may keep that address in its history, and browser sync or extensions may see
it. A failed sign-in is not retried by itself: go back and choose again.

On a later launch, choose **Use saved sign-in**, which reads the sign-in this experiment saved in your
keyring and needs no new code. It is never restored by itself. An expiring sign-in is refreshed, and for the same account the new token pair can replace the saved one before Twitch has
validated it. A saved pair is always validated before use. An interruption during the refresh or the
keyring save can mean signing in again. After you approve a code, cancelling or quitting cannot
guarantee that an already saved sign-in is rolled back.

**Sign out** in the account menu deletes the saved sign-in from your keyring. Sign out before
quitting and wait for it to succeed: closing during sign-out can leave the sign-in saved. Signing out
does not revoke the authorisation at Twitch: do that under Connections in your Twitch settings, which
may also disconnect other apps using the same client id, including ghost-tv.

| Input | Action |
|---|---|
| Account button, `a` | sign in, or the account menu |
| `r` | retry what failed; nothing retries by itself |
| Escape | cancel a pending request or sign-in, then as in the demo |
| Ctrl+K, `i`, `+`, Shift+N | palette, mini-player, queue and next, as in the demo |

`a` and `r` type normally in a text field. The queue works as in the demo; the playing video
continues until the next one is ready. Switching between YouTube and Twitch, or signing out, stops
playback and clears what was loaded, including the queue.

### When video does not appear

Watch and the mini-player show **Waiting for video…** (**Loading…** where space is narrow) until the
player has decoded a first video frame, and **Buffering…** if playback later stops to fill its cache.
Neither a running clock nor sound counts as video.

A slow start recovers by itself if a frame is decoded in time. These limits end playback, each with
a message that ends "Press R to retry, or choose something else"; time you spend paused does not count:

- 15 s from when the player is handed the stream or file, with no decoded video frame ("No video
  arrived in time"). For Twitch, the relay first has up to 20 s of its own to deliver the start of
  the stream;
- 5 s of playing with no video track, as with audio only ("No video in this stream");
- 30 s stuck buffering after the first frame ("Buffering timed out").

A stream or file that ends before any video fails too, with a "Playback failed" message. Press `r`
to try again; nothing retries by itself, and a retry may fail the same way.

The player reads the live pipe as MPEG-TS, or as MP4 when the stream is clearly recognised as
fragmented MP4. No other container is tried, and how the relay is asked for the stream is unchanged.

### Diagnostics

With `--diagnose`, the player and the launcher also print lines starting with `blood-video ` to
standard error: playback stages, the relay's progress, the container, the video output, GPU context,
decoder and audio output, sizes, buffering and how playback ended. They are built from fixed words and
bounded numbers, with no account or channel name, title, address, code or file path. Nothing extra is
printed without the flag.

To report a problem, share only those lines: no screenshot, no full terminal log and no
credentials. A decoded frame or a named video output does not prove that a picture reached your
screen, so also say what you saw.

### Limits

- **No [YouTube sign-in](#youtube-sign-in)**, so no subscriptions, personal Home, history or likes.
- **YouTube playback is narrow.** yt-dlp runs with no external JavaScript runtimes and no extractor
  retries, so some videos will not play. It needs public videos that offer one MP4 file with both
  picture and sound, often at low resolution, up to 96 MiB. No live streams or playlists. Videos that
  need sign-in, age checks or other verification fail, and nothing tries to get around that.
- **Twitch is live only,** with no past broadcasts, clips or chat. A live stream arrives through a
  pipe, so seeking and resume do not apply.
- **Twitch playback is anonymous** even when you are signed in: ads play, subscription and Turbo perks
  do not apply, and subscriber-only streams do not play.
- A search or list shows at most eight results, with no further pages. At most 12 items are held,
  counting the queue and what is playing; remove queued items if a new page does not fit.
- Save, Like, Follow, history and saved positions are not available.
- Proxies are ignored, so a network that requires one will not work.
- There is no Windows version.

YouTube or Twitch may refuse requests or change how they answer. Treat that as the end of the attempt:
there is no bypass.

### YouTube sign-in

Sign-in is blocked: the repository has no approved, configured Google OAuth client and no adapter for
an approved API client. YouTube search and playback stay signed out, without cookies. No credential
setting is supported yet, and no password, cookie or client secret should be shared or committed.

To unblock it, the project owner would, in a Google Cloud project:

1. Enable YouTube Data API v3.
2. Configure the OAuth consent screen for testing.
3. Create an OAuth client of type **Desktop app**.
4. Use the `youtube.readonly` scope for reading subscriptions.

The player then still needs a separate change: a supported library integration with PKCE, a `state`
check on a loopback redirect, and its own isolated token storage. Official API access to personal
data is also not signed-in playback, and may not cover every page YouTube shows.

### Where your data goes

The launcher and player talk over a private socket pair; nothing listens for connections. Separate
processes do the network work, without your configuration, cookies or browser profiles:

| What you do | Who contacts what |
|---|---|
| search YouTube | the bundled worker asks YouTube; `curl` fetches thumbnails from its image hosts |
| play a YouTube result | `yt-dlp` asks YouTube, then `curl` fetches the file from its media hosts |
| sign in, list or search on Twitch | the Rust helper talks to Twitch's sign-in and API hosts; `curl` fetches thumbnails |
| play a Twitch channel | Streamlink, not signed in, relays the stream to the player through a pipe |

The exception is Twitch's activation page: the launcher hands its address, code included, to your
desktop portal, and your own browser opens it with your usual profile.

Each service sees your IP address and what you ask it for. Of these processes, only the Rust helper
handles session tokens. It stores them in your keyring under service `ghost-tv-blood.twitch-v1`,
account `twitch`, separate from the app's sign-in, and passes them to `secret-tool` on standard
input. There is no file fallback: without a usable keyring, sign-in fails. As with any keyring entry,
other programs running as you may be able to read it while the keyring is unlocked.

### What is left behind

- Thumbnails and fetched video sit in a private temporary folder, removed when the run exits normally.
  Killing the launcher can leave a `gtv-blood-run.*` folder in `/tmp/opencode`; delete it once
  nothing is using it.
- Searches, results, queue, theme and settings last for the session only, and the demo's profile is
  never read or written. The one exception is theater view: an interactive provider run remembers
  whether it is on, in a `ghost-tv-blood-viewer` folder of its own that holds no account data. If
  that cannot be saved, the choice lasts for the session.
- The Twitch sign-in stays in your keyring until you sign out.
- `twitch/target/` holds the helper you built.

The window shows your account name, your followed channels and, briefly, a sign-in code. Keep those
out of screenshots, recordings, issues and commits. As in the demo, the player may publish what is on
screen to your [accessibility bus](#accessibility); the sign-in code is left out.

### Tested and deferred

The automated checks use stand-in tools, generated media and an in-memory keyring. They are built to
exercise the wire protocol, input validation, cancellation, the sign-in states and native playback of
local files and a local live pipe.

```sh
cd experiments/blood
./run provider-smoke NEW_DIR                              # NEW_DIR must not exist yet
./run handoff-smoke                                       # no other arguments
./run video-smoke NEW_DIR                                 # NEW_DIR must not exist yet
/usr/bin/python3 -B -m unittest discover
cargo test --manifest-path twitch/Cargo.toml --locked
```

`provider-smoke` needs what [`smoke`](#smoke) does, runs in the private Sway, muted, and replaces
every provider tool with a local stand-in: no worker, helper build, account, keyring, browser or
clipboard. Its screenshots
hold made-up data only. Passing says nothing about the real services.

`video-smoke` needs what `provider-smoke` does. In the private Sway, at 100% and 150% scale, it
plays generated media through a stand-in relay (MPEG-TS) and as a guest MP4 clip, and checks that the
moving test picture is really drawn inside the player's window, not just reported as playing. It also
checks this across layout changes, the mini-player, replacing the video and resizing. At 100% only,
the stand-in relay also simulates an empty stream, one truncated before any picture, one delayed before
its first frame (with the waiting note checked in fullscreen too), and audio with no video followed
by a manual retry that gets fragmented MP4; these runs also check for expected markers in what
`--diagnose` prints. At 150% only, one stream runs dry after video has started and must show
buffering, then recover. The 15 s and 30 s limits are not part of `video-smoke`. Audio, when
unmuted, goes only to mpv's `null` output. It takes the [normal GPU lock](#safety), saves
screenshots into `NEW_DIR` and overwrites nothing; each player runs at most 17.5 s and each size at
most 55 s. It uses no network, account, keyring, browser or clipboard, and says nothing about a real
service, your compositor or your screen.

`handoff-smoke` checks the sign-in dialogs' hand-off to the browser and clipboard on Linux, with
Python 3.11 or newer. It runs in the private Sway with a stand-in account helper, and only counts what
would have been opened or copied. It takes no screenshots, takes no action on your desktop and uses
no network.

**Deferred to you**, because it needs your network, accounts and desktop. Nothing here is verified
until you have tried it:

- [ ] Launch: both sides are signed out and empty, with no keyring prompt.
- [ ] YouTube, signed out: search, see thumbnails, play a short public video with `--audio`.
- [ ] Watch, mini-player and back; queue a second result and press Shift+N.
- [ ] Twitch: sign in with a device code, see the activation page open, approve it yourself, and see
      Following load.
- [ ] While a code is shown, try **Copy code** and **Open again**.
- [ ] Play a live channel, try the mini-player, then stop it; try Streams and a search.
- [ ] Cancel a sign-in with Escape, and confirm that no code stays on screen.
- [ ] Try theater view, the control strip and fullscreen at your own scale; quit, relaunch and check
      that theater view was remembered.
- [ ] Quit and relaunch: choose **Use saved sign-in** and confirm the right account.
- [ ] Sign out, relaunch and choose **Use saved sign-in**: it should report that you are signed out.
- [ ] After quitting, no `streamlink`, `yt-dlp`, worker or helper process of the run remains.

## How the controls are drawn

Controls are drawn in one of two ways:

- **On the video**, in the fixture player and in fullscreen in the demo and provider mode: Blood lays
  them out in the window's physical pixels and builds them as ASS vector events. The bridge hands that
  text to mpv's `osd-overlay` command, and mpv's VO composes it over the video with libass.
- **Under the video**, on the watch page outside fullscreen: the
  [control strip](#watch-and-theater) is not ASS. It is part of the
  [cached interface](#how-the-video-stays-put), and only its part of that cache is redrawn when it
  changes.

mpv's own on-screen controller, OSD bar and input handling are off. The rest of this section is about
the ASS controls.

- The controls add no per-frame video upload or readback. `hwdec` still says how frames were
  decoded; software decoding uploads them as usual.
- While playing with controls visible, progress refreshes four times a second. While hidden or
  paused there are no periodic overlay writes, only changes caused by input or playback state.
  Unchanged text is not resubmitted, and Blood does no work per video frame.
- libass is a subtitle renderer: no widgets, layout or hit testing. Blood computes all geometry,
  text uses system fonts, and visual effects are limited to what ASS can express.
- libass rendering and blending happen inside mpv, so their cost is part of the player's totals.
- If libmpv cannot take the overlay, the player stops with a message. Use `--no-overlay`.

Blood's `pkg/ui` is not used to host the video. In 0.0.21, its external texture hook is a
[stub on Linux](https://github.com/anomalyco/blood/blob/37743b769c9addf5c6ed0357caede6d6e8979992/pkg/ui/linux/shell_linux.c#L2254-L2263)
and [uploads through the CPU on Windows](https://github.com/anomalyco/blood/blob/37743b769c9addf5c6ed0357caede6d6e8979992/pkg/ui/win/shell_win.c#L3376-L3396),
which would not test the path of interest. It has no supported child-window API on either system, so
the experiment keeps its own native windows, with mpv drawing into one.

## Safety

- Players get a private working directory, `HOME` and XDG folders: no mpv config, scripts, ytdl or
  ghost-tv settings. Only [provider mode](#where-your-data-goes) uses a keyring, through its Twitch
  helper. A run keeps no file but the interactive demo's [profile](#what-is-saved) and provider
  mode's [theater setting](#what-is-left-behind), and mpv is told where neither is.
- Automated runs never read or write your clipboard, buses or input method settings. An interactive
  demo does use your session: it asks the session bus for [portal settings](#reduced-motion) and the
  [accessibility bus](#accessibility), and uses the clipboard when you copy, cut or paste. Provider
  mode also asks the portal to open the [activation page](#using-it) and writes the clipboard when you
  choose **Copy code**.
- `bench` and `smoke` run inside a private headless Sway, so they take no focus. Interactive
  runs open a window on your desktop.
- Every visible run lasts under 20 s, paused or not, except `--loop`, `--demo` and `--providers`,
  which you asked for.
- GPU runs take a lock at `/tmp/opencode/ghost-tv-gpu.lock`, one per measurement. If it is held,
  the launcher fails at once; run it again when the other run ends.

## Check the code

```sh
cd experiments/blood
blood check && blood test && blood lint
blood build -o /tmp/opencode/ghost-tv-blood-player
/usr/bin/python3 -B generate_themes.py --check   # src/theme_data.blood matches the bundled themes
/usr/bin/python3 -B -m unittest discover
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

## Resize check and resource measurement

Linux only.

```sh
cd experiments/blood
./run resize-smoke NEW_DIR   # window resize check; NEW_DIR must not exist yet
./run resource-bench         # CPU, memory and GPU use of one short playback, as JSON
```

Both run muted in a private Sway at 1280x720, with generated media: no network, account, keyring,
browser or clipboard. They take the [normal GPU lock](#safety) and fail at once if it is held. No
player runs for more than 17.5 s. The whole run, not counting the build and setup, is capped at 55 s
for `resize-smoke` and 19.5 s for `resource-bench`.

`resize-smoke` checks the [offline demo](#offline-demo) only, not provider mode. It resizes two demo
players, saves screenshots and `report.json` into `NEW_DIR`, and overwrites nothing. It says nothing
about your own compositor or screens.

`resource-bench` runs the provider interface with local stand-ins for the provider tools. It plays
15 s of generated media through a local live pipe, loaded once, and samples while idle, playing,
being resized, settled and paused. `idle` is sampled before sign-in, with no stream or relay. The
other four phases, with the stream loaded, share a second meter. It measures its own private player,
not one you have open. It reports each process separately:

| Label | Process |
|---|---|
| `player` | the Blood player |
| `relay` | the `ffmpeg` stand-in that feeds the live pipe |
| `broker_harness` | the Python process that serves the player and also runs the measurement |
| `compositor`, `xwayland` | the private Sway and its Xwayland |
| `app` | `player`, `relay` and `broker_harness` together, never the display servers |

`bench`, `demo-bench` and `input-bench` samples also gain a `processes` report for the processes
they track.

- **Memory:** `pss_kib` and `rss_kib` in KiB. RSS counts a shared page in full in every process
  that maps it, so adding RSS counts it more than once. PSS divides it among them, which makes it the
  better figure for a total. `rss_hwm_kib` is a process's highest RSS since it started, with no
  combined value.
- **CPU:** `cpu_pct`, from `/proc` ticks between samples, as a percentage of one core.
- **GPU, per process:** `gpu_sm_pct`, `gpu_decode_pct` and `vram_mib` from `nvidia-smi pmon` on
  GPU 0. `pmon` runs continuously while a meter samples, reporting about once a second, and each
  reading is matched to the nearest sample. Samples without a reading stay `null`. Read `player` for
  the player's own GPU use.
- **Whole board:** the separate GPU utilization, decoder and power figures include all other work on
  the GPU. Do not read them as the player's use.

The memory and per-process GPU metrics each give `start`, `end`, `peak`, `delta`, `mean` and the
`samples` in order. `null` means unavailable, for example without the driver or permission, or when
the tool gave no value for that sample. It does not mean zero. A GPU `delta` is only ever an observed
change between valid samples: a missing endpoint is not filled in, so check it against `samples`.

The `app` total includes the measurement harness and a stand-in relay, so it is not the cost of a
real session. It leaves out the display servers and memory the kernel or driver does not report for a
process. An `app` GPU value also needs a reading for every process in it, and `pmon` does not list
those without GPU work, so it is often `null`. Sampling is periodic and can miss short peaks. Live
playback may buffer up to 96 MiB ahead and 32 MiB behind, so memory growth in a short run is not
evidence of a leak, and a short run cannot rule one out either.

No results from real hardware are recorded or claimed here. The reports hold figures under fixed
labels, not process ids, names, command lines or raw tool output.

To get numbers you can repeat:

1. Quit any open demo or provider player with `q`, and stop other GPU work.
2. Run it five times into a new file:
   `for i in 1 2 3 4 5; do ./run resource-bench >>NEW_FILE.jsonl || break; done`
3. Report the median with the lowest and highest, and compare only runs made on the same machine with
   the same build settings.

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
