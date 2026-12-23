"""Windows CI smoke for the Blood player: software (WARP) rendering, silent, one private window.

Usage: python smoke.py FOLDER, where FOLDER holds BloodPlayer.exe, fixture.mp4 and libmpv-2.dll.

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
FIXTURE_SECONDS = 15.0
MIN_FRAMES = 30

WM_CLOSE, WM_KEYDOWN, WM_KEYUP = 0x0010, 0x0100, 0x0101
WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0200, 0x0201, 0x0202
MK_LBUTTON = 0x0001
VK_ESCAPE, VK_SPACE, VK_RIGHT, VK_DOWN, VK_F = 0x1B, 0x20, 0x27, 0x28, ord("F")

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
    def __init__(self, executable, work, errors):
        self.user32, self.callback = load_user32()
        self.errors = errors
        self.window = None
        self.lines = queue.Queue()
        self.history = deque(maxlen=6)
        self.proc = subprocess.Popen(
            [str(executable), "--probe"], cwd=work, env=private_environment(work),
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
            if line.startswith("status "):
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
            fields = dict(word.partition("=")[::2] for word in line.split()[1:])
            missing = [name for name in FIELDS if name not in fields]
            if missing:
                self.fail(f"the status line lacks {', '.join(missing)}")
            if fields["mute"] == "no" or fields["current-ao"] not in ("null", "unavailable"):
                self.fail("the probe must stay muted on the null audio output")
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

    def mouse(self, message, x, y, buttons=0):
        self.post(message, buttons, (x & 0xFFFF) | ((y & 0xFFFF) << 16))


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