"""Windows CI smoke for the Blood player: software (WARP) rendering, silent, one private window.

Usage: python smoke.py FOLDER, where FOLDER holds BloodPlayer.exe, fixture.mp4, libmpv-2.dll and the
demo media in offline/. The player probe runs first, then two demo probes as separate processes:
views and the mini player, then search and the queue.

Input is posted only to the window of the process started here, so focus, the pointer and the
keyboard are never touched. Passing says nothing about GPU hardware, frame rate or scanout.
"""

import ctypes as ct
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from collections import deque
from ctypes import wintypes as wt
from pathlib import Path

WINDOW_CLASS = "GhostTvBloodPlayer"
# Hard limit on the player's life, under the 20 s allowed for a visible automated run.
CAP = 18.0
# Extra coverage starts only while resume and close still fit in the cap. A fullscreen round trip
# takes two status lines, the volume step and the drag one each.
FULLSCREEN_BEFORE = 11.5
STEP_BEFORE = 13.0
# The demo's extras are optional in the same way; watch, mini and restore always run.
DEMO_DRAG_BEFORE = 11.0
DEMO_PAUSE_BEFORE = 10.5
DEMO_CLOSE_BEFORE = 13.0
# Searching over the video and reaching its end come last, and only with time left to close.
NAV_SEARCH_PLAYING_BEFORE = 11.0
NAV_END_BEFORE = 14.0
FIXTURE_SECONDS = 15.0
MIN_FRAMES = 30

WM_CLOSE, WM_KEYDOWN, WM_KEYUP = 0x0010, 0x0100, 0x0101
WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0200, 0x0201, 0x0202
MK_LBUTTON = 0x0001
VK_ESCAPE, VK_SPACE, VK_RIGHT, VK_DOWN, VK_F = 0x1B, 0x20, 0x27, 0x28, ord("F")
VK_RETURN, VK_I = 0x0D, ord("I")
# The "=" and "/" keys of the US layout.
VK_EQUALS, VK_SLASH = 0xBB, 0xBF
DEMO_ITEMS = 12

FIELDS = ("state", "time-pos", "current-vo", "current-gpu-context", "hwdec-current", "osd-width",
          "osd-height", "frame-drop-count", "decoder-frame-drop-count", "display-fps",
          "current-ao", "mute", "volume", "user-data/blood-overlay", "client", "fullscreen",
          "cpu-tenths")
FRAME = re.compile(r"^\d+ value \S+ frame-duration\s*$", re.M)


class SmokeError(RuntimeError):
    pass


def number(status, name):
    try:
        return float(status[name])
    except (KeyError, ValueError):
        return None


def overlay(status):
    """(shown, submissions) from on:N or off:N, which mpv may hand over quoted."""
    found = re.fullmatch(r'"?(on|off):(\d+)"?', status["user-data/blood-overlay"])
    if not found:
        raise SmokeError(f"overlay status is {status['user-data/blood-overlay']!r}, not on:N or off:N")
    return found[1] == "on", int(found[2])


def private_environment(work):
    """Only what Windows needs to start a process, with every profile folder inside `work`."""
    root = os.environ["SystemRoot"]
    env = {name: os.environ[name] for name in ("SystemRoot", "SystemDrive", "NUMBER_OF_PROCESSORS",
                                               "PROCESSOR_ARCHITECTURE") if name in os.environ}
    env["PATH"] = os.pathsep.join((str(Path(root, "System32")), root))
    for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "MPV_HOME"):
        folder = work / "profile" / name.lower()
        folder.mkdir(parents=True)
        env[name] = str(folder)
    return env


def load_user32():
    user32 = ct.WinDLL("user32", use_last_error=True)
    callback = ct.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    signatures = {
        "EnumWindows": (wt.BOOL, [callback, wt.LPARAM]),
        "GetWindowThreadProcessId": (wt.DWORD, [wt.HWND, ct.POINTER(wt.DWORD)]),
        "GetClassNameW": (ct.c_int, [wt.HWND, wt.LPWSTR, ct.c_int]),
        "IsWindowVisible": (wt.BOOL, [wt.HWND]),
        "GetClientRect": (wt.BOOL, [wt.HWND, ct.POINTER(wt.RECT)]),
        "GetDpiForWindow": (wt.UINT, [wt.HWND]),
        "PostMessageW": (wt.BOOL, [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]),
        "MapVirtualKeyW": (wt.UINT, [wt.UINT, wt.UINT]),
        "SetProcessDpiAwarenessContext": (wt.BOOL, [ct.c_void_p]),
    }
    for name, (result, arguments) in signatures.items():
        getattr(user32, name).restype, getattr(user32, name).argtypes = result, arguments
    # Per-monitor V2, so sizes and posted coordinates are the player's physical pixels.
    user32.SetProcessDpiAwarenessContext(ct.c_void_p(-4))
    return user32, callback


class Player:
    def __init__(self, executable, work, errors, arguments=("--probe",)):
        self.user32, self.callback = load_user32()
        self.errors = errors
        self.window = None
        self.lines = queue.Queue()
        self.history = deque(maxlen=6)
        # The demo's latest view fields, which it may print apart from the status line.
        self.shell = {}
        self.proc = subprocess.Popen(
            [str(executable), *arguments], cwd=work, env=private_environment(work),
            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=errors,
            text=True, encoding="utf-8", errors="replace")
        self.started = time.monotonic()
        self.deadline = self.started + CAP
        # Enforced from a timer as well, in case a wait or a Win32 call never returns.
        self.watchdog = threading.Timer(CAP, self.proc.kill)
        self.watchdog.daemon = True
        self.watchdog.start()
        self.reader = threading.Thread(target=self.read_output, daemon=True)
        self.reader.start()

    def read_output(self):
        for line in iter(self.proc.stdout.readline, ""):
            if line.startswith("status ") or "shell=" in line or "nav=" in line:
                self.history.append(line.strip()[:600])
                self.lines.put(line)
        self.lines.put(None)

    def stop(self):
        self.watchdog.cancel()
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(1)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(5)
        self.reader.join(1)

    def elapsed(self):
        return time.monotonic() - self.started

    def fail(self, what):
        self.errors.flush()
        stderr = Path(self.errors.name).read_text(encoding="utf-8", errors="replace")[-3000:]
        recent = "\n".join(list(self.history))
        raise SmokeError(f"{what} (after {self.elapsed():.1f} s, exit status {self.proc.poll()})\n"
                         f"latest view fields: {self.shell or '(none)'}\n"
                         f"last status lines:\n{recent or '(none)'}\n"
                         f"end of stderr:\n{stderr or '(empty)'}")

    def limit(self, timeout):
        return min(time.monotonic() + timeout, self.deadline)

    def owns(self, window):
        pid = wt.DWORD()
        name = ct.create_unicode_buffer(64)
        self.user32.GetWindowThreadProcessId(window, ct.byref(pid))
        self.user32.GetClassNameW(window, name, len(name))
        return pid.value == self.proc.pid and name.value == WINDOW_CLASS

    def wait_window(self, timeout):
        limit = self.limit(timeout)
        found = []

        @self.callback
        def visit(window, _):
            if self.owns(window) and self.user32.IsWindowVisible(window):
                found.append(window)
            return True

        while time.monotonic() < limit and self.proc.poll() is None:
            found.clear()
            self.user32.EnumWindows(visit, 0)
            if len(found) == 1:
                self.window = found[0]
                return
            time.sleep(0.05)
        self.fail(f"no single visible {WINDOW_CLASS} window belongs to the player")

    def client_size(self):
        rect = wt.RECT()
        if not self.user32.GetClientRect(self.window, ct.byref(rect)):
            self.fail("GetClientRect failed on the player's window")
        return rect.right, rect.bottom

    def scale(self):
        """The demo's layout scale in percent, limited as the bridge limits it."""
        return max(100, min(self.user32.GetDpiForWindow(self.window) * 100 // 96, 200))

    def drain(self):
        """Forgets status lines printed before the next input."""
        while not self.lines.empty():
            if self.lines.get() is None:
                self.fail("the player ended before the next input")

    def status(self, what, ready, timeout):
        limit = self.limit(timeout)
        while True:
            left = limit - time.monotonic()
            if left <= 0:
                self.fail(f"timed out waiting for {what}")
            try:
                line = self.lines.get(timeout=left)
            except queue.Empty:
                continue
            if line is None:
                self.fail(f"the player's output closed while waiting for {what}")
            fields = dict(word.partition("=")[::2] for word in line.split() if "=" in word)
            self.shell.update((name, fields[name]) for name in ("shell", "item", "paints", "video", "nav")
                              if name in fields)
            if not line.startswith("status "):
                continue
            missing = [name for name in FIELDS if name not in fields]
            if missing:
                self.fail(f"the status line lacks {', '.join(missing)}")
            if fields["mute"] == "no" or fields["current-ao"] not in ("null", "unavailable"):
                self.fail("the probe must stay muted on the null audio output")
            fields = self.shell | fields
            if ready(fields):
                return fields

    def post(self, message, wparam=0, lparam=0):
        # Handles can be reused, so ownership is checked before every message.
        if not self.owns(self.window):
            self.fail("the window no longer belongs to the player; nothing was sent")
        if not self.user32.PostMessageW(self.window, message, wparam, lparam):
            self.fail(f"PostMessageW failed with Win32 error {ct.get_last_error()}")

    def tap(self, key):
        self.drain()
        detail = 1 | (self.user32.MapVirtualKeyW(key, 0) << 16) | (int(key in (VK_RIGHT, VK_DOWN)) << 24)
        self.post(WM_KEYDOWN, key, detail)
        self.post(WM_KEYUP, key, detail | 0xC0000000)

    def type(self, text):
        """Plain unshifted letters and spaces; VK codes of letters are their capitals."""
        for letter in text.upper():
            self.tap(ord(letter))

    def mouse(self, message, x, y, buttons=0):
        self.post(message, buttons, (x & 0xFFFF) | ((y & 0xFFFF) << 16))

    def drag(self, start, end):
        """A left button press at `start` released at `end`; the same point twice is a click."""
        self.drain()
        self.mouse(WM_MOUSEMOVE, *start)
        self.mouse(WM_LBUTTONDOWN, *start, MK_LBUTTON)
        self.mouse(WM_MOUSEMOVE, *end, MK_LBUTTON)
        self.mouse(WM_LBUTTONUP, *end)


def check_rendering(player, status):
    wanted = {"current-vo": "gpu", "current-gpu-context": "d3d11", "hwdec-current": "no"}
    wrong = [f"{name}={status[name]} (wanted {value})"
             for name, value in wanted.items() if status[name] != value]
    width, height = player.client_size()
    if status["client"] != f"{width}x{height}":
        wrong.append(f"client={status['client']} but the window is {width}x{height}")
    if (number(status, "osd-width"), number(status, "osd-height")) != (width, height):
        wrong.append(f"mpv draws at {status['osd-width']}x{status['osd-height']}, "
                     f"not the {width}x{height} client area")
    if status["current-ao"] != "null" or status["mute"] != "yes":
        wrong.append(f"current-ao={status['current-ao']} mute={status['mute']} (wanted null, yes)")
    if wrong:
        player.fail("the probe setup is wrong: " + "; ".join(wrong))
    return width, height


def drag_seek(player, size, current, wanted):
    """Drags along the seek bar, placed as src/controls.blood lays it out; returns the target."""
    width, height = size
    scale = max(100, min(width * 100 // 1280, height * 100 // 720, 300))
    left = 24 * scale // 100
    right = max(width - left, left + 1)
    seek_y = height - 66 * scale // 100

    def at(seconds):
        return left + round((right - left) * seconds / FIXTURE_SECONDS)

    player.drain()
    player.mouse(WM_MOUSEMOVE, at(current), seek_y)
    player.mouse(WM_LBUTTONDOWN, at(current), seek_y, MK_LBUTTON)
    player.mouse(WM_MOUSEMOVE, at(wanted), seek_y, MK_LBUTTON)
    player.mouse(WM_LBUTTONUP, at(wanted), seek_y)
    return (at(wanted) - left) * FIXTURE_SECONDS / (right - left)


def check_fullscreen(player, windowed):
    """F then Escape; each waits until the window and mpv agree on the new size."""
    def settled(full):
        def ready(status):
            width, height = player.client_size()
            return (status["state"] == "paused" and status["fullscreen"] == full
                    and status["client"] == f"{width}x{height}"
                    and (number(status, "osd-width"), number(status, "osd-height")) == (width, height)
                    and ((width, height) == windowed) == (full == "no"))

        return ready

    player.tap(VK_F)
    player.status("F to fill the screen and resize the video", settled("yes"), 2.5)
    # Escape quits a windowed player, so it is sent only after fullscreen is confirmed.
    player.tap(VK_ESCAPE)
    player.status("Escape to restore the window and video size", settled("no"), 2.5)


def drive(player):
    def position(status):
        return number(status, "time-pos")

    def state(wanted, near=None, after=None):
        def ready(status):
            at = position(status)
            return (status["state"] == wanted and at is not None
                    and (near is None or abs(at - near) <= 0.3)
                    and (after is None or at > after))

        return ready

    player.wait_window(6)
    first = player.status(
        "playback to start",
        lambda s: state("playing")(s) and (number(s, "osd-width") or 0) > 0
        and s["current-ao"] != "unavailable", 9)
    size = check_rendering(player, first)

    player.drain()
    player.mouse(WM_MOUSEMOVE, size[0] // 2, size[1] // 3)
    shown = player.status("the controls to show", lambda s: overlay(s)[0], 2.5)
    hidden = player.status("the controls to hide", lambda s: not overlay(s)[0], 4.5)
    if hidden["state"] != "playing" or (position(hidden) or 0) <= position(first) + 0.5:
        player.fail("time-pos did not advance during playback")
    # At least one show, one progress redraw and one hide.
    if overlay(hidden)[1] < 3 or overlay(hidden)[1] <= overlay(shown)[1]:
        player.fail("the visible controls did not update before hiding")

    player.tap(VK_SPACE)
    pressed = time.monotonic()
    paused = player.status("Space to pause", state("paused"), 3)
    # Past the auto-hide delay, so staying visible is meaningful.
    steady = player.status(
        "a later paused status",
        lambda s: state("paused")(s) and time.monotonic() - pressed >= 2.2, 4)
    if not overlay(paused)[0] or not overlay(steady)[0]:
        player.fail("the controls did not stay visible while paused")
    if overlay(steady)[1] - overlay(paused)[1] > 1:
        player.fail("the controls kept redrawing while paused")
    held = position(steady)
    if abs(held - position(paused)) > 0.1:
        player.fail("time-pos moved while paused")
    if held > FIXTURE_SECONDS - 2.5:
        player.fail("too little of the fixture is left to check a seek; startup or rendering is too slow")

    player.tap(VK_RIGHT)
    sought = player.status("Right to seek 2 s while paused", state("paused", near=held + 2), 3)
    held = position(sought)

    skipped = []
    if player.elapsed() < FULLSCREEN_BEFORE:
        check_fullscreen(player, size)
    else:
        skipped.append("fullscreen")

    if player.elapsed() < STEP_BEFORE:
        volume = number(sought, "volume")
        if volume is None or volume < 5:
            player.fail(f"cannot check volume down from volume={sought['volume']}")
        player.tap(VK_DOWN)
        player.status("Down to lower the volume by 5",
                      lambda s: number(s, "volume") == volume - 5, 2.5)
    else:
        skipped.append("volume")

    if player.elapsed() < STEP_BEFORE:
        target = drag_seek(player, size, held, 3.0)
        held = position(player.status("a seek bar drag", state("paused", near=target), 2.5))
    else:
        skipped.append("drag")

    player.tap(VK_SPACE)
    player.status("Space to resume", state("playing", after=held + 0.2), 3)

    player.post(WM_CLOSE)
    try:
        player.proc.wait(max(0.1, player.limit(4) - time.monotonic()))
    except subprocess.TimeoutExpired:
        player.fail("WM_CLOSE did not end the player")
    if player.proc.returncode != 0:
        player.fail("the player exited with an error after WM_CLOSE")
    return size, skipped


def video_box(status):
    """(x, y, width, height) of the demo's video in the window, or None before it is reported."""
    found = re.fullmatch(r"(-?\d+),(-?\d+),(\d+),(\d+)", status.get("video", ""))
    return tuple(map(int, found.groups())) if found else None


def single_load(player, status, loads=1):
    """True once mpv reports `loads` file starts, one per item due; more means a reload."""
    parts = status.get("user-data/blood-shell", "").strip('"').split(":")
    count = int(parts[7]) if len(parts) == 8 and parts[7].isdigit() else 0
    if count > loads:
        player.fail(f"{loads} item(s) should have played but mpv started {count} files")
    return count == loads


def placed(player, view, state, after=None, loads=1):
    """Ready once the demo reports `view` and mpv draws at that video's size, inside the window."""
    def ready(status):
        box, at = video_box(status), number(status, "time-pos")
        if not single_load(player, status, loads):
            return False
        if status.get("shell") != view or status["state"] != state or box is None or at is None:
            return False
        x, y, width, height = box
        client_width, client_height = player.client_size()
        return (width > 0 and height > 0 and x >= 0 and y >= 0
                and x + width <= client_width and y + height <= client_height
                and (number(status, "osd-width"), number(status, "osd-height")) == (width, height)
                and (after is None or at > after))

    return ready


def header_point(player, box, from_right=None):
    """A point in the mini header above `box`: a button by its distance from the right, or the grip."""
    x, y, width, _ = box
    scale = player.scale()
    across = x + 24 * scale // 100 if from_right is None else x + width - from_right * scale // 100
    return across, y - 24 * scale // 100


def drag_mini(player, box):
    """Drags the header to the left edge; the player must snap there and stay mini."""
    grip = header_point(player, box)
    player.drag(grip, (24 * player.scale() // 100, grip[1]))
    ready = placed(player, "mini", "playing")
    return player.status(
        "a header drag to snap the mini player to the left",
        lambda s: ready(s) and video_box(s)[0] < box[0] and video_box(s)[1:] == box[1:], 2.5)


def pause_mini(player, box):
    """Clicks the header's pause button twice and returns the status after playback resumes."""
    button = header_point(player, box, 90)
    player.drag(button, button)
    paused = player.status("the mini pause button", placed(player, "mini", "paused"), 2.5)
    player.drag(button, button)
    return player.status("the mini button to resume",
                         placed(player, "mini", "playing", after=number(paused, "time-pos") + 0.2), 2.5)


def close_mini(player, playing_after):
    player.tap(VK_I)
    mini = player.status("I to return to the mini player",
                         placed(player, "mini", "playing", after=playing_after), 2.5)
    button = header_point(player, video_box(mini), 18)
    player.drag(button, button)
    player.status("the mini close button to stop and return to browse",
                  lambda s: single_load(player, s) and s.get("shell") == "browse"
                  and s.get("item") == "-1" and video_box(s) == (0, 0, 0, 0)
                  and number(s, "time-pos") is None, 2.5)


def drive_demo(player):
    """Browse, watch, mini and watch again on one playing item, checking the video follows."""
    player.wait_window(6)
    player.status("the demo to show its browse view",
                  lambda s: s.get("shell") == "browse" and s.get("item") == "-1", 6)

    player.tap(VK_RETURN)
    watch = player.status("Enter to play the first item in the watch view",
                          placed(player, "watch", "playing", after=0), 5)
    wanted = {"item": "0", "current-vo": "gpu", "current-gpu-context": "d3d11",
              "hwdec-current": "no", "current-ao": "null", "mute": "yes"}
    wrong = [f"{name}={watch.get(name)} (wanted {value})"
             for name, value in wanted.items() if watch.get(name) != value]
    width, height = player.client_size()
    large = video_box(watch)
    if large[2] >= width or large[3] >= height:
        wrong.append(f"the video is {large[2]}x{large[3]}, not inside the {width}x{height} window")
    if wrong:
        player.fail("the demo probe setup is wrong: " + "; ".join(wrong))

    player.tap(VK_I)
    mini = player.status("I to shrink the video into the mini player",
                         placed(player, "mini", "playing", after=number(watch, "time-pos")), 3)
    small = video_box(mini)
    # 360 wide per 100% of scaling, and less only in a window too small for it.
    scale = player.scale()
    full = 360 * scale // 100
    roomy = width >= 960 * scale // 100 and height >= 540 * scale // 100
    if (small[2] > full or (roomy and small[2] != full)
            or small[2] >= large[2] or small[3] >= large[3]):
        player.fail(f"the mini video is {small[2]}x{small[3]} after {large[2]}x{large[3]} "
                    f"at {scale}% scaling")
    latest = player.status("playback to advance in the mini player",
                           placed(player, "mini", "playing", after=number(mini, "time-pos") + 0.5), 4)

    skipped = []
    if player.elapsed() < DEMO_DRAG_BEFORE:
        latest = drag_mini(player, small)
    else:
        skipped.append("mini-drag")
    if player.elapsed() < DEMO_PAUSE_BEFORE:
        latest = pause_mini(player, video_box(latest))
    else:
        skipped.append("mini-pause")

    player.tap(VK_I)
    restored = player.status("I to restore the watch view without reloading",
                             placed(player, "watch", "playing", after=number(latest, "time-pos")), 3)
    if video_box(restored) != large or restored["item"] != "0":
        player.fail(f"restore gave item={restored['item']} video={restored['video']}, "
                    f"not item=0 video={watch['video']}")

    if player.elapsed() < DEMO_CLOSE_BEFORE:
        close_mini(player, number(restored, "time-pos"))
    else:
        skipped.append("mini-close")

    close_demo(player)
    return large, small, skipped


def close_demo(player):
    player.post(WM_CLOSE)
    try:
        player.proc.wait(max(0.1, player.limit(4) - time.monotonic()))
    except subprocess.TimeoutExpired:
        player.fail("WM_CLOSE did not end the demo")
    if player.proc.returncode != 0:
        player.fail("the demo exited with an error after WM_CLOSE")


def nav_fields(status):
    """The demo's navigation status: mode, page, panel, draft length, queue length, first queued
    item, sidebar, compact and loop."""
    return status.get("nav", "").strip('"').split(":")


def navigated(page, panel="closed", draft=0, queued=None):
    """Ready once the demo reports this page, panel and typed length, with at most one queued item."""
    queue_fields = ["0", "-1"] if queued is None else ["1", str(queued)]
    wanted = ["yt", page, panel, str(draft), *queue_fields, "0", "0", "0"]
    return lambda status: nav_fields(status) == wanted


def drive_navigation(player):
    """Searches, queues a result, plays another and lets the queue take over when it ends."""
    player.wait_window(6)
    home = navigated("home")
    player.status("the demo to report its Home page",
                  lambda s: s.get("shell") == "browse" and home(s), 6)
    # "=" queues a hovered card before the focused one, so the demo's pointer is parked on nothing.
    width, height = player.client_size()
    player.mouse(WM_MOUSEMOVE, width - 2, height - 2)

    player.tap(VK_SLASH)
    player.type("space")
    # Typed characters can arrive after later plain keys, so Enter waits for all of them.
    player.status("/ and typing to fill the search box", navigated("home", "search", 5), 3)
    # A pointer resting over a suggestion must not take Enter from the keyboard selection.
    player.mouse(WM_MOUSEMOVE, width // 2, height // 2)
    player.tap(VK_RETURN)
    results = navigated("search")
    player.status("Enter to show the search results",
                  lambda s: s.get("shell") == "browse" and results(s), 2.5)

    # The results are clips 1 and 5; parking the pointer again leaves "=" to the focused first one.
    player.mouse(WM_MOUSEMOVE, width - 2, height - 2)
    player.tap(VK_EQUALS)
    queued, second = "1", "5"
    player.status("= to queue the first result",
                  lambda s: nav_fields(s)[1:6] == ["search", "closed", "0", "1", queued], 2.5)
    waiting = navigated("search", queued=queued)

    player.tap(VK_RIGHT)
    player.tap(VK_RETURN)
    watching = placed(player, "watch", "playing", after=0)
    player.status("Right and Enter to play the second result and keep the queue",
                  lambda s: watching(s) and waiting(s) and s.get("item") == second, 5)
    view = "watch"
    checks, skipped = ["search", "results", "queue", "play"], []

    if player.elapsed() < NAV_SEARCH_PLAYING_BEFORE:
        # Every one of these is a player shortcut outside a text box.
        shortcuts = "qkimf "
        player.tap(VK_SLASH)
        player.type(shortcuts)
        typing = navigated("search", "search", len(shortcuts), queued)
        going = placed(player, "watch", "playing")
        player.status("shortcut letters to stay in the search box while the video plays",
                      lambda s: going(s) and typing(s) and s["fullscreen"] == "no", 3)
        player.tap(VK_RETURN)
        view = "mini"
        shrunk = placed(player, view, "playing")
        player.status("search results to move the same video into the mini player",
                      lambda s: shrunk(s) and waiting(s) and s.get("item") == second, 2.5)
        checks += ["typing", "mini-on-navigate"]
    else:
        skipped.append("search-while-playing")

    if player.elapsed() < NAV_END_BEFORE:
        # Seeking stops just short of the end, so the file then ends by itself.
        for _ in range(10):
            player.tap(VK_RIGHT)
        following = placed(player, view, "playing", loads=2)
        emptied = navigated("search")
        player.status(f"the end of the clip to play the queued item in the {view} view",
                      lambda s: following(s) and emptied(s) and s.get("item") == queued, 3)
        checks.append("queue-advance")
    else:
        skipped.append("queue-advance")

    close_demo(player)
    return checks, skipped


def run_demo(folder, executable, drive_probe):
    """Runs one demo probe on a fresh copy of the media; returns its result and duration."""
    with tempfile.TemporaryDirectory(prefix="blood-demo-", ignore_cleanup_errors=True) as temporary:
        work = Path(temporary)
        shutil.copytree(folder / "offline", work / "offline")
        with open(work / "stderr.txt", "w", encoding="utf-8") as errors:
            player = Player(executable, work, errors, ("--demo", "--probe"))
            try:
                result = drive_probe(player)
                return result, player.elapsed()
            finally:
                player.stop()


def demo_smoke(folder, executable):
    media = [f"cover-{item}.bgra" for item in range(DEMO_ITEMS)]
    media += [f"scene-{item}.mp4" for item in range(DEMO_ITEMS)]
    for name in media:
        if not (folder / "offline" / name).is_file():
            raise SmokeError(f"{folder / 'offline' / name} is missing; build the folder with the demo media")
    (large, small, skipped), seconds = run_demo(folder, executable, drive_demo)
    checks = ["browse", "enter", "d3d11", "mini", "advance", "restore", "single-load", "close"]
    checks += [name for name in ("mini-drag", "mini-pause", "mini-close") if name not in skipped]
    print(f"demo smoke passed in {seconds:.1f} s: watch video {large[2]}x{large[3]}, "
          f"mini {small[2]}x{small[3]}, checks: {' '.join(checks)}")
    if skipped:
        print(f"SKIPPED, not tested (slow run, no time left): {' '.join(skipped)}")
    (checks, skipped), seconds = run_demo(folder, executable, drive_navigation)
    print(f"navigation smoke passed in {seconds:.1f} s, checks: {' '.join(checks)}")
    if skipped:
        print(f"SKIPPED, not tested (slow run, no time left): {' '.join(skipped)}")
    print("Not covered in the demo: clicks on cards, the top bar or panels, the palette, shortcuts "
          "with modifiers, expand, audio.")


def smoke(folder):
    executable = folder / "BloodPlayer.exe"
    for name in ("BloodPlayer.exe", "fixture.mp4", "libmpv-2.dll"):
        if not (folder / name).is_file():
            raise SmokeError(f"{folder / name} is missing; build the folder before running the smoke")
    with tempfile.TemporaryDirectory(prefix="blood-smoke-", ignore_cleanup_errors=True) as temporary:
        work = Path(temporary)
        shutil.copyfile(folder / "fixture.mp4", work / "fixture.mp4")
        with open(work / "stderr.txt", "w", encoding="utf-8") as errors:
            player = Player(executable, work, errors)
            try:
                size, skipped = drive(player)
                seconds = player.elapsed()
            finally:
                player.stop()
            try:
                stats = (work / "stats.txt").read_text(encoding="utf-8", errors="replace")
            except OSError:
                player.fail("the player wrote no stats.txt")
            frames = len(FRAME.findall(stats))
            if frames < MIN_FRAMES:
                player.fail(f"stats.txt records {frames} scheduled frames, fewer than {MIN_FRAMES}")
    checks = ["playback", "d3d11", "overlay-hide", "pause", "seek", "resume", "close", "frames"]
    checks += [name for name in ("fullscreen", "volume", "drag") if name not in skipped]
    print(f"smoke passed in {seconds:.1f} s: client {size[0]}x{size[1]}, {frames} frames scheduled, "
          f"checks: {' '.join(checks)}")
    if skipped:
        print(f"SKIPPED, not tested (slow run, no time left): {' '.join(skipped)}")
    demo_smoke(folder, executable)
    print("WARP software rendering only; this measures no GPU, frame rate or scanout.")


def main(argv):
    if len(argv) != 2 or os.name != "nt":
        print("usage: python smoke.py FOLDER (on Windows, with the built BloodPlayer folder)",
              file=sys.stderr)
        return 2
    smoke(Path(argv[1]).resolve())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))