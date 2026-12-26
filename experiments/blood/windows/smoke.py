"""Windows CI smoke for the Blood player: software (WARP) rendering, silent, one private window.

Usage: python smoke.py FOLDER, where FOLDER holds BloodPlayer.exe, fixture.mp4, libmpv-2.dll and the
demo media in offline/. The player probe runs first, then two demo probes as separate processes:
views and the mini player, then search and the queue. Then two demo launches share a temporary
profile: the first changes preferences and the library, the second must restore them without playing.
Last, two short launches find that profile locked, then from an unsupported version, and must leave it
as it is. Two more share another profile to edit non-ASCII text, use the context menus, read the
window through MSAA and find the saved search again after a restart. The Windows clipboard is never
read or written, and IME composition is not exercised.

Input is posted only to the window of the process started here, so focus, the pointer and the
keyboard are never touched. Passing says nothing about GPU hardware, frame rate or scanout.
"""

import contextlib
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
import uuid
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
DEMO_THEATER_BEFORE = 7.0
DEMO_DRAG_BEFORE = 11.0
DEMO_PAUSE_BEFORE = 10.5
DEMO_CLOSE_BEFORE = 13.0
# Searching over the video and reaching its end come last, and only with time left to close.
NAV_SEARCH_PLAYING_BEFORE = 11.0
NAV_END_BEFORE = 14.0
FIXTURE_SECONDS = 15.0
MIN_FRAMES = 30

WM_CLOSE, WM_KEYDOWN, WM_KEYUP, WM_CHAR = 0x0010, 0x0100, 0x0101, 0x0102
WM_MOUSEMOVE, WM_LBUTTONDOWN, WM_LBUTTONUP = 0x0200, 0x0201, 0x0202
WM_RBUTTONDOWN, WM_RBUTTONUP = 0x0204, 0x0205
MK_LBUTTON, MK_RBUTTON, MK_SHIFT = 0x0001, 0x0002, 0x0004
VK_ESCAPE, VK_SPACE, VK_RIGHT, VK_DOWN, VK_F = 0x1B, 0x20, 0x27, 0x28, ord("F")
VK_RETURN, VK_I = 0x0D, ord("I")
VK_TAB, VK_LEFT = 0x09, 0x25
VK_BACK, VK_HOME, VK_APPS = 0x08, 0x24, 0x5D
# MSAA's client object, integer variant, roles and focus bit.
OBJID_CLIENT, VT_I4, STATE_FOCUSED = 0xFFFFFFFC, 3, 0x4
ROLE_MENUITEM, ROLE_LISTITEM, ROLE_TEXT, ROLE_BUTTON = 0x0C, 0x22, 0x2A, 0x2B
ACCESS_LIMIT = 48
# Accented, CJK and right-to-left text, then a combining mark and a joined emoji, each one grapheme.
EDIT_HEAD = "\u6f22\u5b57 \u05e9\u05dc\u05d5\u05dd \u00e9"
EDIT_TAIL = ("e\u0301", "\U0001F468\u200D\U0001F469\u200D\U0001F467")
EDIT_QUERY = "zqxv \u05e9\u05dc\u05d5\u05dd e\u0301 \U0001F469"
# Fragments of what is typed above, which the player must never print or expose.
PRIVATE = ("zqxv", "\u6f22\u5b57", "\u05e9\u05dc\u05d5\u05dd", "\U0001F469")
# The "=" and "/" keys of the US layout.
VK_EQUALS, VK_SLASH = 0xBB, 0xBF
DEMO_ITEMS = 12
# The only profile folder name the player accepts, and the largest state file it writes.
PROFILE_DIR = "ghost-tv-blood-demo"
STATE_LIMIT = 32768
# Far enough into a clip that playback from the start cannot pass for a resume.
RESUME_AT = 9.0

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
    def __init__(self, executable, work, errors, arguments=("--probe",), extra=None):
        self.user32, self.callback = load_user32()
        self.errors = errors
        self.window = None
        self.lines = queue.Queue()
        self.history = deque(maxlen=6)
        # The demo's latest view fields, which it may print apart from the status line.
        self.shell = {}
        self.leaked = False
        self.proc = subprocess.Popen(
            [str(executable), *arguments], cwd=work,
            env=private_environment(work) | (extra or {}),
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
            self.leaked = self.leaked or any(word in line for word in PRIVATE)
            views = ("shell=", "nav=", "look=", "edit=")
            if line.startswith("status ") or any(name in line for name in views):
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
            views = ("shell", "item", "paints", "video", "nav", "look", "edit")
            self.shell.update((name, fields[name]) for name in views if name in fields)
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

    def text(self, text):
        """Posts characters themselves, which keeps their order against later keys and clicks."""
        self.drain()
        # One message per UTF-16 unit, so characters outside the basic plane arrive as surrogates.
        units = text.encode("utf-16-le")
        for at in range(0, len(units), 2):
            self.post(WM_CHAR, int.from_bytes(units[at:at + 2], "little"), 1)

    def mouse(self, message, x, y, buttons=0):
        self.post(message, buttons, (x & 0xFFFF) | ((y & 0xFFFF) << 16))

    def drag(self, start, end):
        """A left button press at `start` released at `end`; the same point twice is a click."""
        self.drain()
        self.mouse(WM_MOUSEMOVE, *start)
        self.mouse(WM_LBUTTONDOWN, *start, MK_LBUTTON)
        self.mouse(WM_MOUSEMOVE, *end, MK_LBUTTON)
        self.mouse(WM_LBUTTONUP, *end)


class Variant(ct.Structure):
    _fields_ = [("vt", wt.WORD), ("reserved", wt.WORD * 3), ("value", ct.c_ssize_t),
                ("extra", ct.c_void_p)]


def variant_number(variant):
    return variant.value & 0xFFFFFFFF if variant.vt == VT_I4 else 0


def com_method(pointer, index, *arguments):
    """A method of a COM object by its place in the vtable."""
    table = ct.cast(pointer, ct.POINTER(ct.POINTER(ct.c_void_p))).contents
    return ct.WINFUNCTYPE(ct.c_long, ct.c_void_p, *arguments)(table[index])


@contextlib.contextmanager
def com_apartment():
    ole32 = ct.WinDLL("ole32")
    ole32.CoInitializeEx.restype, ole32.CoInitializeEx.argtypes = ct.c_long, [ct.c_void_p, wt.DWORD]
    ole32.CoUninitialize.restype, ole32.CoUninitialize.argtypes = None, []
    result = ole32.CoInitializeEx(None, 0)
    if result < 0:
        raise SmokeError(f"COM could not be initialized for MSAA: HRESULT {result & 0xFFFFFFFF:#x}")
    try:
        yield
    finally:
        ole32.CoUninitialize()


def accessible(player):
    """(role, state, name) for each child of the player window's MSAA client object."""
    if not player.owns(player.window):
        player.fail("the window no longer belongs to the player; MSAA was not queried")
    oleacc, oleaut32 = ct.WinDLL("oleacc"), ct.WinDLL("oleaut32")
    oleacc.AccessibleObjectFromWindow.restype = ct.c_long
    oleacc.AccessibleObjectFromWindow.argtypes = [wt.HWND, wt.DWORD, ct.c_void_p,
                                                  ct.POINTER(ct.c_void_p)]
    oleaut32.SysStringLen.restype, oleaut32.SysStringLen.argtypes = wt.UINT, [ct.c_void_p]
    oleaut32.SysFreeString.restype, oleaut32.SysFreeString.argtypes = None, [ct.c_void_p]
    accessible_iid = uuid.UUID("618736e0-3c3d-11cf-810c-00aa00389b71")
    iid = (ct.c_ubyte * 16).from_buffer_copy(accessible_iid.bytes_le)
    root = ct.c_void_p()
    result = oleacc.AccessibleObjectFromWindow(player.window, OBJID_CLIENT, iid, ct.byref(root))
    if result != 0 or not root:
        return []
    try:
        count = ct.c_long()
        # IAccessible: get_accChildCount 8, get_accName 10, get_accRole 13, get_accState 14.
        if com_method(root, 8, ct.POINTER(ct.c_long))(root, ct.byref(count)) != 0:
            return []
        if count.value > ACCESS_LIMIT:
            player.fail(f"MSAA lists {count.value} children, more than {ACCESS_LIMIT}")
        nodes = []
        for child in range(1, count.value + 1):
            which = Variant(vt=VT_I4, value=child)
            text, role, state = ct.c_void_p(), Variant(), Variant()
            name = ""
            if com_method(root, 10, Variant, ct.POINTER(ct.c_void_p))(root, which,
                                                                      ct.byref(text)) == 0 and text:
                name = ct.wstring_at(text, oleaut32.SysStringLen(text))
                oleaut32.SysFreeString(text)
            com_method(root, 13, Variant, ct.POINTER(Variant))(root, which, ct.byref(role))
            com_method(root, 14, Variant, ct.POINTER(Variant))(root, which, ct.byref(state))
            nodes.append((variant_number(role), variant_number(state), name))
        return nodes
    finally:
        com_method(root, 2)(root)


def wait_accessible(player, what, ready, timeout=2.5):
    """Polls MSAA, which answers at once, unlike the once-a-second status line."""
    limit = player.limit(timeout)
    while True:
        nodes = accessible(player)
        if any(word in name for _, _, name in nodes for word in PRIVATE):
            player.fail("MSAA exposes typed text")
        if ready(nodes):
            return nodes
        if time.monotonic() >= limit or player.proc.poll() is not None:
            player.fail(f"MSAA never showed {what}")
        time.sleep(0.05)


def has_node(role, name, focused=False):
    return lambda nodes: any(
        node_role == role and node_name == name and (not focused or state & STATE_FOCUSED)
        for node_role, state, node_name in nodes)


def text_menu(selected):
    """Ready once exactly the text menu is listed with `selected` focused."""
    def ready(nodes):
        items = [(name.casefold(), bool(state & STATE_FOCUSED))
                 for role, state, name in nodes if role == ROLE_MENUITEM]
        return items == [(name, name == selected)
                         for name in ("copy", "cut", "paste", "select all")]

    return ready


def clip_menu(nodes):
    focused = [bool(state & STATE_FOCUSED) for role, state, _ in nodes if role == ROLE_MENUITEM]
    return len(focused) > 1 and focused[0] and not any(focused[1:])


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
    """Drags along the seek bar, placed as src/controls.blood lays it out in a video of `size`;
    returns the target."""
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


def drag_strip(player, box, wanted):
    """Drags the seek bar in the control strip under the demo's watch video at `box`."""
    x, y, width, height = box
    seek_y = y + height + 16 * layout_scale(player) // 100
    target = x + round(width * wanted / FIXTURE_SECONDS)
    player.drain()
    # Pressed mid-bar, which is on the slider however far its ends are inset.
    player.mouse(WM_MOUSEMOVE, x + width // 2, seek_y)
    player.mouse(WM_LBUTTONDOWN, x + width // 2, seek_y, MK_LBUTTON)
    player.mouse(WM_MOUSEMOVE, target, seek_y, MK_LBUTTON)
    player.mouse(WM_LBUTTONUP, target, seek_y)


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


def check_theater(player, large):
    """t then T: the same file widens and then returns to exactly where it was."""
    def toggled(wide):
        ready = placed(player, "watch", "playing")

        def check(status):
            if not ready(status) or status.get("item") != "0" or overlay(status)[0]:
                return False
            box = video_box(status)
            return box[2] > large[2] and box[3] > large[3] if wide else box == large

        return check

    player.text("t")
    player.status("t to open theater mode", toggled(True), 2.5)
    player.text("T")
    player.status("T to leave theater mode", toggled(False), 2.5)


def drive_demo(player):
    """Browse, watch, mini and watch again on one playing item, checking the video follows."""
    player.wait_window(6)
    # Without a profile folder the demo must report that nothing is stored.
    player.status("the demo to show its browse view with no stored profile",
                  lambda s: s.get("shell") == "browse" and s.get("item") == "-1"
                  and look_fields(s)[7:8] == ["0"], 6)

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
    if player.scale() == 100 and (width, height) == (960, 540) and large != (170, 76, 480, 270):
        wrong.append(f"the video is at {watch['video']}, not 480x270 at 170,76")
    if wrong:
        player.fail("the demo probe setup is wrong: " + "; ".join(wrong))

    skipped = []
    if player.elapsed() < DEMO_THEATER_BEFORE:
        check_theater(player, large)
    else:
        skipped.append("theater")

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
        shortcuts = "qkimft "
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


def look_fields(status):
    """The demo's appearance status: committed theme, shown theme, scheme, dark, accent, tab,
    confirmation, storage, history, saved, liked, followed and recent counts, volume and resume."""
    return status.get("look", "").strip('"').split(":")


def layout_scale(player):
    """The shell's scale, which a small window holds below the DPI scale."""
    width, height = player.client_size()
    return max(100, min(player.scale(), width * 100 // 640, height * 100 // 360))


def click(player, point):
    """Clicks, then parks the pointer on nothing so hover cannot steal a keyboard selection."""
    player.drag(point, point)
    width, height = player.client_size()
    player.mouse(WM_MOUSEMOVE, width - 2, height - 2)


def open_settings(player):
    """Clicks the top bar's settings button: posted keys cannot hold Control for Ctrl+P."""
    scale = layout_scale(player)

    def px(units):
        return units * scale // 100

    width, height = player.client_size()
    wide = width >= px(900)
    size = px(36 if wide else 32)
    top = px(44 if width < px(600) or height < px(400) else 56)
    left = width - px(50) if wide else width - size - px(6)
    click(player, (left + size // 2, (top - size) // 2 + size // 2))


def save_and_like(player, box):
    """Clicks Save and Like under the watch page's control strip, where src/chrome.blood puts labelled
    buttons."""
    x, y, width, height = box
    scale = layout_scale(player)

    def px(units):
        return units * scale // 100

    client_width, client_height = player.client_size()
    # A wide window has them below the title and channel; a smaller one packs them higher.
    middle = y + height + px(203 if client_width >= px(1100) else 144)
    if width < px(322) or middle + px(17) > client_height - px(6):
        player.fail(f"the watch page has no room for Save and Like under a {width}x{height} video")
    across = x + px(120) + px(8)
    click(player, (across + px(96) // 2, middle))
    click(player, (across + px(96) + px(8) + px(90) // 2, middle))


def drive_profile_change(player):
    """Changes the theme and settings and builds a small library; returns what must come back."""
    player.wait_window(6)
    fresh = "rosepine:rosepine:0:1:0:0:0:1:0:0:0:2:0:100:1".split(":")
    home = navigated("home")
    player.status("a new profile with default preferences",
                  lambda s: s.get("shell") == "browse" and home(s) and look_fields(s) == fresh, 6)

    # Appearance: Light scheme, then the theme list.
    open_settings(player)
    for key in (VK_TAB, VK_RETURN, VK_DOWN, VK_DOWN, VK_RETURN):
        player.tap(key)
    player.text("dracula")
    player.status("a light preview of Dracula that leaves the committed theme alone",
                  lambda s: look_fields(s)[:4] == ["rosepine", "dracula", "1", "0"]
                  and nav_fields(s)[2:4] == ["themes", "7"], 3)
    player.tap(VK_RETURN)
    player.status("Enter to apply Dracula and return to the Appearance tab",
                  lambda s: look_fields(s)[:4] == ["dracula", "dracula", "1", "0"]
                  and look_fields(s)[5:6] == ["1"] and nav_fields(s)[2:3] == ["settings"], 2.5)
    player.tap(VK_ESCAPE)

    open_settings(player)
    # Next accent; then Playback: loop on and volume down; then General: compact grid.
    for key in (VK_TAB, VK_DOWN, VK_RETURN, VK_TAB, VK_RETURN, VK_DOWN, VK_DOWN, VK_LEFT, VK_TAB,
                VK_RETURN, VK_ESCAPE):
        player.tap(key)
    changed = ["yt", "home", "closed", "0", "0", "-1", "0", "1", "1"]
    themed = player.status(
        "the accent, loop, volume and compact settings to apply",
        lambda s: nav_fields(s) == changed and look_fields(s)[4:5] not in ([], ["0"])
        and look_fields(s)[13:] == ["95", "1"], 3)
    accent = look_fields(themed)[4]

    # Search, queue the first result and play the second.
    player.text("/space")
    player.tap(VK_RETURN)
    player.text("=")
    player.tap(VK_RIGHT)
    player.tap(VK_RETURN)
    watching = placed(player, "watch", "playing", after=0)
    watch = player.status(
        "a search, a queued clip and another playing",
        lambda s: watching(s) and s.get("item") == "5"
        and nav_fields(s) == ["yt", "search", "closed", "0", "1", "1", "0", "1", "1"]
        and number(s, "volume") == 95, 3.5)

    box = video_box(watch)
    player.text(" ")
    drag_strip(player, box, RESUME_AT)
    save_and_like(player, box)

    def kept(status):
        at = number(status, "time-pos")
        return (status["state"] == "paused" and at is not None and abs(at - RESUME_AT) <= 0.5
                and look_fields(status)[8:13] == ["1", "1", "1", "2", "1"])

    player.status("pause, seek, Save and Like", kept, 3)
    # The position is recorded once a second, so wait for a report after the seek settled.
    player.drain()
    position = number(player.status("a second paused report", kept, 2.5), "time-pos")
    close_demo(player)
    return accent, position


def drive_profile_restore(player, accent, position):
    """The restart shows the saved state without playing, then resumes the chosen clip."""
    player.wait_window(6)
    look = ["dracula", "dracula", "1", "0", accent, "0", "0", "1", "1", "1", "1", "2", "1", "95", "1"]
    nav = ["yt", "home", "closed", "0", "1", "1", "0", "1", "1"]

    def idle(status):
        return (single_load(player, status, 0) and status.get("shell") == "browse"
                and status.get("item") == "-1" and number(status, "time-pos") is None
                and look_fields(status) == look and nav_fields(status) == nav)

    player.status("the saved preferences and library on the browse view", idle, 6)
    seen = time.monotonic()
    player.status("the restored queue to stay idle",
                  lambda s: time.monotonic() - seen >= 1.5 and idle(s), 3)

    # The only recent search leads back to the same results.
    player.text("/")
    for key in (VK_RETURN, VK_RIGHT, VK_RETURN):
        player.tap(key)
    resumed = placed(player, "watch", "playing", after=position - 1)
    status = player.status("the clip to resume at its saved position",
                           lambda s: resumed(s) and s.get("item") == "5"
                           and number(s, "volume") == 95, 3.5)
    if number(status, "time-pos") > position + 4:
        player.fail(f"resumed at {status['time-pos']} s, far past the saved {position:.1f} s")
    close_demo(player)


def edit_fields(status):
    """The demo's editor status: caret, anchor, preedit bytes, menu, menu row, tooltip and toast."""
    parts = status.get("edit", "").strip('"').split(":")
    try:
        return [int(part) for part in parts] if len(parts) == 7 else []
    except ValueError:
        return []


def searching(text, anchor=None, queued=None):
    """Ready once the search box holds `text`, by byte count, with the caret at its end."""
    size = len(text.encode())
    box = navigated("home", "search", size, queued)
    wanted = [size, size if anchor is None else anchor, 0, 0]
    return lambda status: box(status) and edit_fields(status)[:4] == wanted


def modified_click(player, point, down, up, held, released=0):
    player.drain()
    player.mouse(WM_MOUSEMOVE, *point)
    player.mouse(down, *point, held)
    player.mouse(up, *point, released)
    width, height = player.client_size()
    player.mouse(WM_MOUSEMOVE, width - 2, height - 2)


def drive_unicode_edit(player):
    """Edits mixed-script text by grapheme and selection, then searches for non-ASCII text."""
    player.wait_window(6)
    home = navigated("home")
    player.status("the Home page with an idle editor",
                  lambda s: s.get("shell") == "browse" and home(s)
                  and edit_fields(s)[2:4] == [0, 0], 6)
    wait_accessible(
        player, "the Settings button and the first clip",
        lambda nodes: has_node(ROLE_BUTTON, "Settings")(nodes)
        and has_node(ROLE_LISTITEM, "Big Buck Bunny meadow")(nodes))
    scale = layout_scale(player)
    width, _ = player.client_size()
    # Inside the top bar's search field and right of everything typed here.
    field = (width // 2 + 40 * scale // 100, 28 * scale // 100)
    entry = has_node(ROLE_TEXT, "Search offline videos", True)

    player.text("/")
    player.status("/ to open the search box", searching(""), 3)
    wait_accessible(player, "the focused search box", entry)
    mixed = EDIT_HEAD + "".join(EDIT_TAIL)
    player.text(mixed)
    player.status("non-ASCII text and surrogate pairs in the search box", searching(mixed), 2.5)

    player.tap(VK_BACK)
    player.tap(VK_BACK)
    player.status("two Backspaces to remove two whole graphemes", searching(EDIT_HEAD), 2.5)

    size = len(EDIT_HEAD.encode())
    player.tap(VK_HOME)
    modified_click(player, field, WM_LBUTTONDOWN, WM_LBUTTONUP, MK_LBUTTON | MK_SHIFT, MK_SHIFT)
    player.status("Home and Shift+click to select the whole text",
                  searching(EDIT_HEAD, anchor=0), 2.5)

    player.tap(VK_RIGHT)
    modified_click(player, field, WM_RBUTTONDOWN, WM_RBUTTONUP, MK_RBUTTON)
    wait_accessible(player, "the text menu after a right click", text_menu("copy"))
    player.tap(VK_ESCAPE)
    wait_accessible(player, "the search box after Escape closed the menu", entry)
    player.tap(VK_APPS)
    wait_accessible(player, "the text menu after the Menu key", text_menu("copy"))
    for _ in range(3):
        player.tap(VK_DOWN)
    # Enter waits for this, so it can never run a clipboard action.
    wait_accessible(player, "Select all focused", text_menu("select all"))
    player.tap(VK_RETURN)
    player.status("Select all from the menu", searching(EDIT_HEAD, anchor=0), 2.5)

    player.text(EDIT_QUERY)
    player.status("typing to replace the selection", searching(EDIT_QUERY), 2.5)
    player.tap(VK_RETURN)
    results = navigated("search")
    player.status("Enter to run the non-ASCII search", results, 2.5)
    close_demo(player)


def drive_unicode_restore(player):
    """The restart keeps the non-ASCII recent search; also runs a clip's context menu."""
    player.wait_window(6)
    home = navigated("home")
    player.status("the restart to accept the saved non-ASCII search",
                  lambda s: s.get("shell") == "browse" and home(s)
                  and look_fields(s)[7:8] == ["1"] and look_fields(s)[12:13] == ["1"], 6)

    player.tap(VK_APPS)
    wait_accessible(player, "the first clip's menu", clip_menu)
    player.tap(VK_RETURN)
    queued = navigated("home", queued=0)
    player.status("the clip menu to queue the first clip",
                  lambda s: queued(s) and edit_fields(s)[3:4] == [0], 2.5)

    player.text("/")
    player.status("/ to open the search box", searching("", queued=0), 3)
    wait_accessible(player, "the focused search box",
                    has_node(ROLE_TEXT, "Search offline videos", True))
    player.tap(VK_RETURN)
    results = navigated("search", queued=0)
    player.status("Enter to repeat the saved search", results, 2.5)
    close_demo(player)


def unicode_smoke(folder, executable):
    """Two launches that share a temporary profile: edit and search, then restart."""
    with tempfile.TemporaryDirectory(prefix="blood-unicode-", ignore_cleanup_errors=True) as temporary:
        profile = Path(temporary).resolve() / PROFILE_DIR
        profile.mkdir()
        extra = {"GTV_BLOOD_PROFILE": str(profile)}
        state = profile / "state.txt"
        saved = f"\nrecent={EDIT_QUERY}\n".encode()
        with com_apartment():
            _, first = run_demo(folder, executable, drive_unicode_edit, extra)
            if not state.is_file() or saved not in state.read_bytes():
                raise SmokeError("the profile did not keep the non-ASCII search as UTF-8")
            _, second = run_demo(folder, executable, drive_unicode_restore, extra)
            if saved not in state.read_bytes():
                raise SmokeError("the restarted demo lost the non-ASCII search")
    print(f"unicode smoke passed in {first:.1f} s and {second:.1f} s, checks: surrogates graphemes "
          "shift-click text-menu clip-menu select-all replace search restart msaa no-typed-text")


@contextlib.contextmanager
def held_unshared(file):
    """Holds `file` open without sharing, as a running player holds its lock."""
    kernel32 = ct.WinDLL("kernel32", use_last_error=True)
    kernel32.CreateFileW.restype = wt.HANDLE
    kernel32.CreateFileW.argtypes = [wt.LPCWSTR, wt.DWORD, wt.DWORD, ct.c_void_p, wt.DWORD,
                                     wt.DWORD, wt.HANDLE]
    kernel32.CloseHandle.restype, kernel32.CloseHandle.argtypes = wt.BOOL, [wt.HANDLE]
    # GENERIC_READ | GENERIC_WRITE, share nothing, OPEN_ALWAYS, FILE_ATTRIBUTE_NORMAL.
    handle = kernel32.CreateFileW(str(file), 0xC0000000, 0, None, 4, 0x80, None)
    if handle == wt.HANDLE(-1).value:
        raise SmokeError(f"could not hold the temporary lock file: Win32 error {ct.get_last_error()}")
    try:
        yield
    finally:
        kernel32.CloseHandle(handle)


def drive_read_only(player):
    """Defaults and read-only storage, then a change that a writable run would save."""
    player.wait_window(6)
    look = "rosepine:rosepine:0:1:0:0:0:2:0:0:0:2:0:100:1".split(":")
    home = navigated("home")
    player.status("default preferences and a read-only profile",
                  lambda s: s.get("shell") == "browse" and home(s) and look_fields(s) == look, 6)
    # The first General setting is the compact grid.
    open_settings(player)
    player.tap(VK_RETURN)
    player.status("the compact grid setting to apply",
                  lambda s: nav_fields(s)[7:8] == ["1"], 2.5)
    close_demo(player)


def check_read_only(folder, executable, profile, what):
    state = profile / "state.txt"
    before = state.read_bytes()
    _, seconds = run_demo(folder, executable, drive_read_only, {"GTV_BLOOD_PROFILE": str(profile)})
    if state.read_bytes() != before or (profile / "state.tmp").exists():
        raise SmokeError(f"the demo wrote to {what}")
    return seconds


def profile_smoke(folder, executable):
    """Launches that share nothing but a temporary profile folder."""
    with tempfile.TemporaryDirectory(prefix="blood-profile-", ignore_cleanup_errors=True) as temporary:
        # Resolved, so the player is not handed a short 8.3 form of the path.
        profile = Path(temporary).resolve() / PROFILE_DIR
        profile.mkdir()
        extra = {"GTV_BLOOD_PROFILE": str(profile)}
        (accent, position), first = run_demo(folder, executable, drive_profile_change, extra)
        state = profile / "state.txt"
        if not state.is_file() or not 0 < state.stat().st_size <= STATE_LIMIT:
            raise SmokeError(f"closing the demo left no state.txt of 1 to {STATE_LIMIT} bytes "
                             "in its temporary profile")
        _, second = run_demo(folder, executable,
                             lambda player: drive_profile_restore(player, accent, position), extra)
        # The state is still good here, so only the held lock can make it read-only.
        with held_unshared(profile / "state.lock"):
            locked = check_read_only(folder, executable, profile, "a locked profile")
        state.write_bytes(b"ghost-tv-blood-profile 2\nend\n")
        unsupported = check_read_only(folder, executable, profile, "an unsupported profile")
    print(f"profile smoke passed in {first:.1f} s, {second:.1f} s, {locked:.1f} s and "
          f"{unsupported:.1f} s, checks: fresh-defaults theme-preview theme scheme accent settings "
          "library restore no-autoplay resume locked-read-only unsupported-read-only")


def run_demo(folder, executable, drive_probe, extra=None):
    """Runs one demo probe on a fresh copy of the media; returns its result and duration."""
    with tempfile.TemporaryDirectory(prefix="blood-demo-", ignore_cleanup_errors=True) as temporary:
        work = Path(temporary)
        shutil.copytree(folder / "offline", work / "offline")
        with open(work / "stderr.txt", "w", encoding="utf-8") as errors:
            player = Player(executable, work, errors, ("--demo", "--probe"), extra)
            try:
                result = drive_probe(player)
                seconds = player.elapsed()
            finally:
                player.stop()
        stderr = (work / "stderr.txt").read_text(encoding="utf-8", errors="replace")
        if player.leaked or any(word in stderr for word in PRIVATE):
            raise SmokeError("the player printed typed text")
        return result, seconds


def demo_smoke(folder, executable):
    media = [f"cover-{item}.bgra" for item in range(DEMO_ITEMS)]
    media += [f"scene-{item}.mp4" for item in range(DEMO_ITEMS)]
    for name in media:
        if not (folder / "offline" / name).is_file():
            raise SmokeError(f"{folder / 'offline' / name} is missing; build the folder with the demo media")
    (large, small, skipped), seconds = run_demo(folder, executable, drive_demo)
    checks = ["browse", "enter", "d3d11", "mini", "advance", "restore", "single-load", "close"]
    checks += [name for name in ("theater", "mini-drag", "mini-pause", "mini-close") if name not in skipped]
    print(f"demo smoke passed in {seconds:.1f} s: watch video {large[2]}x{large[3]}, "
          f"mini {small[2]}x{small[3]}, checks: {' '.join(checks)}")
    if skipped:
        print(f"SKIPPED, not tested (slow run, no time left): {' '.join(skipped)}")
    (checks, skipped), seconds = run_demo(folder, executable, drive_navigation)
    print(f"navigation smoke passed in {seconds:.1f} s, checks: {' '.join(checks)}")
    if skipped:
        print(f"SKIPPED, not tested (slow run, no time left): {' '.join(skipped)}")
    profile_smoke(folder, executable)
    unicode_smoke(folder, executable)
    print("Not covered in the demo: clicks on cards or panel rows, the palette, Control shortcuts, "
          "expand, audio, IME composition, the Windows clipboard.")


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