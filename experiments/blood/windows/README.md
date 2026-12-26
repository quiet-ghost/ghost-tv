# Blood player for Windows (experimental)

A prototype of the Blood player experiment for native Windows x64. It opens a Win32 window, and
libmpv, loaded into the same process, decodes and draws into a child of it with Direct3D 11, so no
video frame passes through the player's own code. It plays only generated local media: `fixture.mp4`
(15 s, 1920x1080 at 30 fps, H.264 and a 440 Hz tone), or the clips of the
[offline demo](#offline-demo). It is not a port of ghost-tv; only the demo has a mini-player.

The experiment's YouTube and Twitch provider mode is **Linux only**. The Windows player rejects
`--providers`, `Play.cmd` has no command for it, and nothing here signs in or uses the network to play.

## What you need

- 64-bit Windows 10 or 11 on a CPU with AVX2 (Intel Haswell, AMD Zen or newer).
- The Microsoft Visual C++ Redistributable for x64.
- A GPU with Direct3D 11. If it cannot decode the clip in hardware, the status line shows
  `hwdec-current=no`.

There is no installer and nothing needs administrator rights. You need to be allowed to download
from GitHub and to run the downloaded programs. If Windows, antivirus or your organisation's policy
blocks one, stop there; do not work around it.

## Run

The `ghost-tv-blood-windows-x64` test artifact of the **Blood Windows prototype** workflow expires
after 14 days. Extract it into a new folder of its own. It does not include libmpv, so fetch that once:

```bat
Play.cmd prepare
```

This downloads the official LGPL libmpv build listed under [Pinned downloads](#pinned-downloads),
checks the SHA-256 of the archive and of the DLL, and puts only `libmpv-2.dll` beside the program. It needs the `curl.exe` and `tar.exe` that ship with
Windows 10 1803 or later.

| Command | What it runs |
|---|---|
| `Play.cmd` | muted, looping, controls hide on their own |
| `Play.cmd off` | muted, looping, no on-screen controls |
| `Play.cmd shown` | muted, looping, controls always shown |
| `Play.cmd audio` | looping **with sound** |
| `Play.cmd once` | muted, the 15 s clip once, controls hide on their own |
| `Play.cmd once-off` | muted, once, no on-screen controls |
| `Play.cmd once-shown` | muted, once, controls always shown |
| `Play.cmd demo` | the [offline demo](#offline-demo), muted, [saving your choices](#what-is-saved) |
| `Play.cmd demo-temp` | the offline demo, muted, reading and writing no profile |

`Play.cmd` checks the DLL's hash and runs the player with a private temporary profile and working
folder, `%TEMP%\BloodPlayer-<number>-<number>`, which it removes on a normal exit; the only thing
kept is the file `demo` [saves](#what-is-saved). It passes no other
arguments on. If you stop it from the console (Ctrl+C or closing the console window), that folder
can stay behind: once the player has ended, delete it by hand.

After `prepare` you can also start the program from this folder yourself:
`.\BloodPlayer.exe [--loop] [--audio] [--no-overlay | --show-controls]`. A direct run skips the hash
check and the private temporary folders; the player still loads no mpv config or scripts, and saves
nothing. Without `--audio` it opens no sound output, and without `--loop` it quits at the end of the
clip.

`--probe` is for the CI smoke test only. It forces WARP (Direct3D in software) and software
decoding, so nothing it reports is a GPU measurement. The smoke test posts input to that window to
check playback, the controls, pause, seek and close, and tries further controls only if time allows;
its last lines say what ran. It does not test a GPU.

## Offline demo

```bat
Play.cmd demo
```

It needs the same one-time `Play.cmd prepare`, then opens a collection of 12 local clips you can
browse, search, queue, watch, move into a draggable in-app mini-player and restore. It is muted and
runs until you quit or close the window. Single-clip loop is off until you turn it on in settings.
Nothing is fetched while it runs.

The clips are **motion studies**: a digital camera move over one openly licensed still, with a sine
tone. They are not excerpts from the films named beside them. Credits are in `DEMO-CREDITS.md`,
beside this file in the download and one folder up in the source tree.

The switch at the top of the sidebar changes between a YouTube side (Home, Shorts, Subscriptions, History, Watch later,
Liked) and a Twitch side (Following, Browse, Streams, Channels), both built from the same local
clips, with Studio and Space pages on both. Shorts is empty, as there are no vertical clips, and
nothing is live. There are no accounts, network requests or real data; the two channels a new
profile follows are synthetic samples.

The demo's layout is the same as on Linux: a 56 px header, a sidebar of 232 px from a window width of
1100 design pixels (150 px from 900 to 1099), 16:9 cards, and a darkened background behind the palette,
theme list and settings. At 1280x720 the grid has three columns. The video is not dimmed.

### Watch and theater

In watch, a control strip under the video, never over it, has play or pause, next (only with something
queued), mute, volume, a seek bar, mini-player, theater and fullscreen. Where the page is at least
1000 design pixels wide, recommendations sit beside the video, queued clips first; edit the queue in
its panel. In theater view (`t`) the video area spans the window beside the sidebar and the rest moves
below it, without reloading the clip. Fullscreen uses the on-video [controls](#controls) instead. On a
short window, scroll to reach what does not fit.

| Input | Action |
|---|---|
| Click a card; Tab, Shift+Tab or arrows, then Enter | play a clip, or open its category or channel tile; Tab also reaches the header and sidebar controls |
| Right-click, Menu or Shift+F10 | context menu for a clip, or for the text field |
| Mouse wheel | scroll the page, or a long panel such as the palette |
| `/` | search, with suggestions |
| Ctrl+K | command palette: commands, settings, clips, pages, recent searches and playback actions |
| Ctrl+P | [settings and themes](#settings-and-themes), opening on General |
| Ctrl+B | hide or show the sidebar, as does the header's sidebar button; the hamburger collapses it (in a narrow window it hides or shows it) |
| Alt+Left, Alt+Right | back and forward; back from watch moves the clip to mini first |
| Card queue button, `+` or `=` | queue or unqueue a clip |
| Shift+N | play the next queued clip, staying in watch or mini |
| `i`, Backspace, or the mini-player button | watch to mini-player; `i` also returns |
| `t`, or the theater button | in watch, switch between the default and theater view |
| Click the watch video (not in fullscreen) | pause or resume |
| Drag the mini header or video | move it; on release it snaps to the nearest corner |
| Click the mini video, or its expand button | back to watch |
| Mini pause and close buttons | pause or resume; stop and return to browsing |
| `k`, Space | pause or resume |
| `m` | mute or unmute |
| Escape | cancel composition; else close a menu or panel, else leave fullscreen, then watch to mini, then close mini |
| `q`, window close | quit |

While search, the palette or the theme list is open, typing goes to its [text field](#text-input), and
unrelated shortcuts are blocked. Up, Down and Tab move the selection and Enter runs it. A click outside
a panel only closes it. The queue panel plays, moves up, removes (also with Delete) or clears queued clips.

When a clip ends, the next queued clip plays. With an empty queue it repeats if **Loop single clip**
is on, and otherwise the demo returns to browsing.

### Text input

The search, palette and theme fields accept Unicode, including your Windows input methods. Left and
Right move by whole character (grapheme cluster), Ctrl+Left and Ctrl+Right by word, Home and End to
the ends, and Shift extends the selection. Backspace and Delete remove a character or the selection,
and a word with Ctrl. Ctrl+A selects all. Click places the caret, Shift+click extends and dragging
selects.

Composed text is underlined until committed. Meanwhile shortcuts, Enter and the arrows are ignored by
the demo. Escape, a mouse click or losing focus cancels the composition, as on Linux.

Ctrl+C, Ctrl+X and Ctrl+V, or the context menu's Copy, Cut and Paste, use the Windows clipboard, only
while a field is open and only when you ask. A paste with a line break or other control character, or
one that would pass the field's 1024 bytes of UTF-8, is rejected whole; nothing is cut short.

Uniscribe shapes text with the installed fonts. The caret moves in logical order, which in
right-to-left and mixed text differs from the visual order. Search ignores letter case, including on
accented letters (`ÉTÉ` matches `Été`), but does not normalise: `e` does not match `é`, nor do composed
and decomposed spellings match each other.

### Menus, messages and accessibility

The clip menu has queue, Save, Like and Follow. Resting on a control names it, and actions and
failures show a short message; both stay off the video, expire and are hidden in fullscreen.

The sidebar, the move between watch and mini-player, selection and hover tints and messages are
animated; nothing animates at rest. All of it is immediate when Windows has client area animations
turned off, or when `GTV_BLOOD_REDUCED_MOTION=1` is set for `Play.cmd` or the player. How the motion
looks has not been judged on Windows hardware.

Through MSAA the demo exposes the names, roles, focus and selection of at most 48 visible items, with
notifications. This is not full accessibility. It is read-only: nothing can be activated through it,
it has no text interface, and it exposes no typed text, search history or paths. No screen reader has been tested.

### Settings and themes

Settings is drawn over the video and has General (grid, sidebar, clearing and reset), Appearance
(color scheme, accent, theme) and Playback (loop, resume, volume) tabs. Tab changes tabs, Up and Down
move between rows, Left and Right change the volume, Enter acts, Escape closes, and everything can be
clicked. Clearing and reset ask first, with Cancel selected.

All 47 bundled themes are offered in light and dark, with a preview while you pick and an accent
remembered per theme. A new profile uses Rosé Pine, the System scheme and the theme's own accent.
System uses the Windows app mode (`AppsUseLightTheme`), read once when
`Play.cmd demo` starts, and is dark if that cannot be read. With `Play.cmd demo-temp` it is always
dark. In the command palette, type `theme`, `light`, `dark`, `system`, `accent purple` or
`accent default`.

The [main README](../README.md#settings-and-themes) has the rest; in the download, this file stands
alone.

### What is saved

`Play.cmd demo` keeps one text file, `%LOCALAPPDATA%\ghost-tv-blood-demo\state.txt`, using your real
`%LOCALAPPDATA%`. `Play.cmd demo-temp`, the other modes and `BloodPlayer.exe` run directly keep
nothing.

It holds appearance and layout choices (theater view included), loop, volume, resume, history, playback positions, Save, Like
and Follow marks, recent searches and queue order, but not what was playing, mute or sound. It uses
schema version 1 and is at most 32768 bytes. An empty `state.lock` beside it keeps a second demo out
and can remain after the demo closes. It is not
encrypted, so anyone who can read it can see your history and searches. No login or credential store
is used.

Recent searches may contain Unicode. Earlier builds read printable ASCII up to 64 bytes only, and
treat a profile with a longer or non-ASCII search as damaged: they open read-only and leave it as it
is. Clear recent searches before going back to one. The same applies to a profile saved with theater
view on: switch it off and quit before going back.

It is written once, when the demo closes cleanly, and only if something changed: stopping from the
console loses that run's changes. With the controls hidden, progress is noted in memory once a
second, so a saved position can trail where you quit by about a second. The next start opens on
browse and plays nothing until you choose. A clip left between 1 and 14 s of its 15 s then continues
from there, unless resume is off.

If the file is damaged, from an unknown version or unsafe to use, or another demo holds it, the run
is read-only and the file is left as it is. To start over after damage, close the demo and move
`state.txt` aside yourself. Reset clears the choices in the demo but deletes no files. A stored clip or
channel that the library no longer has is ignored, and dropped the next time a changed profile is
saved.

The folder must be on a plain drive path (`C:\...`, not a network `\\server` path) shorter than 230
characters, with no junction, symbolic link or other reparse point along it; otherwise the run is
read-only. A read-only `state.txt` still loads; saving then fails at exit, with a message, and the
file is left intact.

In watch, the keys under [Controls](#controls) below work too, except that Escape follows the table
above.
While a clip plays, including in the mini-player, the arrow keys seek and change volume; Tab still
moves through the page behind the mini-player. One in-process libmpv and one video child window stay
alive for the whole run. Switching between watch and mini, or dragging, moves that window and
reloads nothing, so the playing clip keeps its decoder instance; stopping or choosing another clip
ends that decoder's work. Direct3D 11 still draws into the window directly. The interface around it
is drawn with GDI into a cached memory bitmap, apart from the video. Search, the palette, the queue
and settings use a second child window stacked above the video, which does not take focus.

With `--demo`, the player needs the generated `offline` folder in its working folder, which
`Play.cmd demo` and `demo-temp` set up. The automated Windows smoke test (`smoke.py`, run by CI)
also runs the demo with `--demo --probe`, in software, so it says nothing about GPU performance. It
includes a save-and-restart check of two launches on a temporary profile, never yours, then two more
WARP launches, one with that profile's lock held and one on an unsupported version, which must be
read-only and leave the file as it was. For text input it posts Unicode characters, including
surrogate pairs, and asks the window for its MSAA object; it runs no real input method. The virtual 4K
demo benchmark, `./run nav-smoke NEW_DIR`, `./run profile-smoke NEW_DIR`, `./run input-smoke NEW_DIR`
and `./run input-bench` are Linux only, so no input timing is measured on Windows.

## Controls

On-video controls of the fixture player. The offline demo takes the same keys in watch, and shows
these controls in fullscreen only; see [Watch and theater](#watch-and-theater).

| Input | Action |
|---|---|
| `k`, Space, play button | pause or resume |
| Left / Right | seek 2 s back or forward |
| Up / Down | volume up or down 5 points |
| `m`, speaker button | mute or unmute |
| Volume bar, seek bar | click or drag |
| `f`, corner button | fullscreen |
| Esc | leave fullscreen, otherwise quit |
| `q`, window close | quit |

## Read the status line

The player prints one line a second.

| Field | Meaning |
|---|---|
| `client` | window client area in physical pixels |
| `osd-width`, `osd-height` | the size mpv draws at |
| `current-vo`, `current-gpu-context` | expected `gpu` and `d3d11` |
| `hwdec-current` | decoder in use; `d3d11va` when hardware decoding works, `no` for the software fallback |
| `mute`, `volume`, `current-ao` | muted runs show `mute=yes` and `current-ao=null` |
| `user-data/blood-overlay` | `on:N` or `off:N`: whether the controls are up, and how many times they have been submitted to mpv (drawn or cleared) since start |
| `display-fps` | refresh rate mpv reports for the display, not a count of presented frames |
| `time-pos` | playback clock; while playing it should advance one second per second |
| `frame-drop-count`, `decoder-frame-drop-count` | running totals; subtract the first line of a window from its last to get its drops |
| `cpu-tenths` | this process's CPU since the previous line, in tenths of a percent of one core: `250` is 25% |

A value that cannot be read shows as `unavailable`, which is not zero.

Subtract the `N` in `user-data/blood-overlay` the same way. It should not grow with `--no-overlay` or
while the controls stay hidden, grows several times a second while they are shown during playback,
and should be nearly still while paused without input.

The window opens with a 2560x1440 client area if that fits the desktop's work area, and smaller if it
does not. Check `client=` before calling a run 2560x1440.

## Measure by hand

This compares 2560x1440 physical pixels of video in a window, for example on a 4K 144 Hz desktop.
Use the monitor as it is already set, without changing its mode, and record the resolution, refresh
rate and scaling that Windows shows. The clip stays 1080p30, so this tests scaling and composition,
not 4K or 144 fps video.

### Reference player

Standalone mpv 0.42.0 is a separate download (GPL). In PowerShell, fetch it into a fresh folder:

```powershell
$ref = (New-Item -ItemType Directory "$env:TEMP\mpv-ref-$([guid]::NewGuid())").FullName
Invoke-WebRequest https://github.com/mpv-player/mpv/releases/download/v0.42.0/mpv-v0.42.0-x86_64-w64-mingw32-full.zip -OutFile "$ref\mpv.zip"
if ((Get-FileHash "$ref\mpv.zip" -Algorithm SHA256).Hash -ne 'c7d4ff6a67dd33659f71d81efa56335fea2213c7522fd67235f3abf0d9ea1dbd') { throw 'SHA-256 mismatch; do not use this download' }
Expand-Archive "$ref\mpv.zip" "$ref\mpv"
```

Do this in a PowerShell window used for nothing else, starting in the player's folder. The changed
variables last only until that window closes; your global and user settings are not touched. mpv gets
a private profile, config folder and working folder, with a copy of the same clip:

```powershell
$app = (Get-Location).Path
New-Item -ItemType Directory "$ref\run", "$ref\config", "$ref\home", "$ref\temp" | Out-Null
Copy-Item "$app\fixture.mp4" "$ref\run"
$env:HOME = $env:USERPROFILE = $env:APPDATA = $env:LOCALAPPDATA = "$ref\home"
$env:TEMP = $env:TMP = "$ref\temp"
$env:MPV_HOME = "$ref\config"
Set-Location "$ref\run"
& "$ref\mpv\mpv.com" --no-config "--config-dir=$ref\config" --load-scripts=no --ytdl=no --osc=no `
  --osd-level=0 --osd-bar=no --vo=gpu --gpu-api=d3d11 --gpu-context=d3d11 --d3d11-warp=no `
  --hwdec=d3d11va --mute=yes --ao=null --hidpi-window-scale=no --geometry=2560x1440 `
  '--term-status-msg=t=${time-pos} vo=${current-vo} ctx=${current-gpu-context} hwdec=${hwdec-current} size=${osd-width}x${osd-height} drops=${frame-drop-count}/${decoder-frame-drop-count} fps=${display-fps} mute=${mute} current-ao=${current-ao}' `
  .\fixture.mp4
```

When you have finished with the reference, run `Set-Location $app; Remove-Item -Recurse -Force $ref`
and close that window.

VLC can be an optional extra reference, but its decoder, renderer and settings differ: report it
separately, not as a like-for-like result.

### Timeline

Run one player at a time, with other work closed, and leave the mouse alone.

1. 4 s idle baseline, before starting the player.
2. 3 s warm-up from the first moving frame.
3. 4 s playing.
4. Press Space, let it settle for 1 s, then 4 s paused.
5. Press `q`.

Sample once a second, and do not loop, so that `time-pos` never wraps. Start the player through
`Play.cmd`, which checks the DLL's hash and gives it a private profile. Compare these arms:

| Arm | Command |
|---|---|
| off | `Play.cmd once-off` |
| hidden | `Play.cmd once` (controls show again while paused) |
| visible | `Play.cmd once-shown` |
| reference | the mpv command above |

Repeat each arm five times and report the median with the lowest and highest. Compare runs only if
size, decoder, VO, GPU context, mute and audio output (`current-ao=null`) match.

### CPU and GPU

For CPU, use `cpu-tenths` for the player. To compare it with mpv, read both processes the same way,
on Task Manager's **Details** tab, whose CPU column is a share of all cores.

For per-process GPU use by engine, run this in a second PowerShell window once the video is moving:

```powershell
$id = (Get-Process BloodPlayer).Id   # for the reference, use the PID of mpv.exe
Get-Counter "\GPU Engine(pid_${id}_*)\Utilization Percentage" -SampleInterval 1 -MaxSamples 10 |
  ForEach-Object { $_.CounterSamples | Where-Object CookedValue -gt 0 | Format-Table InstanceName, CookedValue -AutoSize }
```

Instance names end in the engine type, such as `3D`, `VideoDecode` or `Copy`; keep them apart
rather than adding them up. Counter names are translated on non-English Windows. Task Manager's
**Performance** tab shows the same engines for the whole GPU.

These counters do not give a player's full cost: composition is charged to `dwm.exe`, adapter-wide
graphs include every other program, and short bursts can fall between samples. Record `dwm.exe` too
if you can, and mark anything you cannot read as unavailable. None of this shows what reached the
screen: `display-fps` and low drop counts do not prove that every refresh was met.

## Build it yourself

The build takes two machines, or Linux under WSL2 and Windows on one, both with a checkout of the
same commit. CI does the same: an Ubuntu 24.04 job makes the intermediate files and a Windows job
builds from them.

1. On x86_64 Linux, from the repository root. You need `clang`, `python3`, `curl`, `tar`, `unzip`
   and network access to GitHub and PyPI:

   ```sh
   seed="$(mktemp -d)/seed"
   bash experiments/blood/windows/emit.sh "$seed"
   echo "$seed"
   ```

   This writes the program as LLVM IR for Windows (`ir/`), `fixture.mp4`, the demo's media
   (`offline/`) and Blood's licence notices (`notices/blood/`).

2. Copy that `seed` folder to Windows. You need PowerShell 7, Visual Studio Build Tools with the C++
   desktop workload and a Windows SDK, and LLVM (`clang` and `lld-link`); version 20 or newer is
   recommended for this route, and the linker must apply `/dependentloadflag`, which the build
   checks. From the repository root, naming a new or empty output folder:

   ```powershell
   pwsh -File experiments/blood/windows/build.ps1 -Seed C:\path\to\seed -OutDir C:\path\to\BloodPlayer
   ```

The build also links the Windows SDK's `imm32`, `usp10`, `ole32`, `oleaut32`, `oleacc` and `uuid`
libraries, for input methods, text shaping and accessibility. Nothing further is downloaded.

The output folder is ready to run. Unlike the CI artifact, it already holds `libmpv-2.dll`.

## Pinned downloads

| File | Used for | SHA-256 |
|---|---|---|
| [Blood 0.0.19, Linux x86_64](https://github.com/anomalyco/blood/releases/download/v0.0.19/blood-0.0.19-linux-x86_64.tar.gz) | step 1; Blood publishes no Windows archive for this version | `1ed9c1a22f26a5de04901a0cd2ac4e5dc86fc74dc1151231d30cc01f88a1b9c8` |
| [imageio-ffmpeg 0.6.0 wheel](https://files.pythonhosted.org/packages/a0/2d/43c8522a2038e9d0e7dbdf3a61195ecc31ca576fb1527a528c877e87d973/imageio_ffmpeg-0.6.0-py3-none-manylinux2014_x86_64.whl) | FFmpeg that makes the clip and demo media in step 1; not shipped | `c7e46fcec401dd990405049d2e2f475e2b397779df2519b544b8aab515195282` |
| [libmpv 0.42.0, LGPL](https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip) | step 2 and `Play.cmd prepare` | `8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce` |
| `libmpv-2.dll` inside it | checked before playing | `94fb87247732c59915cd59808bc582e843a71c22214b7b6c1e5563aa8149cef4` |
| [mpv 0.42.0, full](https://github.com/mpv-player/mpv/releases/download/v0.42.0/mpv-v0.42.0-x86_64-w64-mingw32-full.zip) | manual reference only | `c7d4ff6a67dd33659f71d81efa56335fea2213c7522fd67235f3abf0d9ea1dbd` |

## Licences

`LICENSE` covers ghost-tv, `LICENSE.LGPL` covers libmpv and `notices/blood/` covers the Blood code
built into the program. `LICENSE.opencode-rune` covers the demo's theme colors.
`DEMO-CREDITS.md` credits the images the offline demo is made from.
