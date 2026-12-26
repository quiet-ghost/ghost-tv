"""Times input-to-drawing latency in the offline demo with X11 events sent only to its window.

The launcher's working directory holds offline/ and fixture.mp4, and one player runs every cycle.
Nothing is ever loaded, so no video exists to be read: pixels come from the popup window alone.
"""

import ctypes as ct
import os
import re
import time
from collections import namedtuple
from pathlib import Path

import bench
from bench import BenchError, Player, private_session
from demo_smoke import SIZE, Demo, sample_seconds, x_display
from smoke import KEY_DOWN, KEY_UP, MASKS, PRESS, RELEASE, XEvent, XInput

# Two columns, so the twelve cards scroll; any taller and every palette command fits without scrolling.
SMALL = (640, 270)
CARD = (250, 130)
CONTROL = 4
ESCAPE, BACKSPACE, UP, DOWN = 0xFF1B, 0xFF08, 0xFF52, 0xFF54
# Never a word the player would print by itself, so finding it in the log means typed text leaked.
TYPED = "qzxv"
# The time budget below still ends the run early where cycles are slow.
WARMUP_CYCLES, MIN_CYCLES, MAX_CYCLES = 2, 5, 50
# Seconds from the start: no cycle begins that would run past the first, and nothing past the second.
CYCLES_END, DEADLINE = 11.0, 16.5
IDLE_S, SETTLE_S = 2, 0.75
ACK_TIMEOUT = 1.0
POLL_S = 0.001
Z_PIXMAP = 2

Edit = namedtuple("Edit", "caret anchor preedit menu selected tip toast")
EDIT = re.compile(r"(\d+):(\d+):(\d+):([012]):(-?\d+):(-?\d+):([01])")

BOUNDARIES = {
    "start": "just before XSendEvent submits the key or button press",
    "popup_open": "the popup window is viewable and its pixels can be read",
    "edit": "user-data/blood-edit reports the new caret and the popup's pixels changed",
    "palette_select": "the popup's pixels changed",
    "palette_scroll": "the popup's pixels changed",
    "popup_close": "the popup window has left the X tree",
    "menu_open": "user-data/blood-edit reports the menu and its popup's pixels can be read",
    "menu_select": "user-data/blood-edit reports the new row and the popup's pixels changed",
    "menu_close": "user-data/blood-edit reports no menu and the popup window has left the X tree",
    "grid_scroll": "user-data/blood-shell reports another root paint, published after the draw was flushed",
}


class XImage(ct.Structure):
    # The leading fields of Xlib's XImage, only ever read through the pointer Xlib returns.
    _fields_ = [(name, kind) for kind, names in (
        (ct.c_int, "width height xoffset format"), (ct.c_void_p, "data"),
        (ct.c_int, "byte_order bitmap_unit bitmap_bit_order bitmap_pad depth bytes_per_line bits_per_pixel"),
    ) for name in names.split()]


def parse_edit(value):
    """The published editing status, else None."""
    found = EDIT.fullmatch(value) if isinstance(value, str) else None
    return Edit(*map(int, found.groups())) if found else None


def summarize(samples):
    """Count and latency percentiles in ms for each kind of event."""
    return {name: {"count": len(values), "p50_ms": bench.percentile(values, 0.5),
                   "p95_ms": bench.percentile(values, 0.95)}
            for name, values in samples.items()}


def resident_kb(pid, proc=Path("/proc")):
    try:
        status = (proc / str(pid) / "status").read_text()
    except OSError as error:
        raise BenchError("the measured player ended before its memory could be read") from error
    found = re.search(r"^VmRSS:\s+(\d+) kB$", status, re.M)
    if not found:
        raise BenchError("the measured player reports no resident size")
    return int(found[1])


def memory_summary(samples, settled):
    """Resident sizes after warm-up and each cycle; the later half shows whether growth levelled off."""
    return {"after_warmup_kb": samples[0], "after_cycles_kb": samples[-1], "max_kb": max(samples),
            "late_growth_kb": samples[-1] - samples[len(samples) // 2], "after_idle_kb": settled,
            "samples_kb": samples}


class Session:
    """One player in the small window: input, popup pixels and the latencies between them."""

    def __init__(self, demo):
        self.demo, self.player = demo, demo.player
        self.x11, self.display = demo.x11, demo.display
        self.samples = {name: [] for name in BOUNDARIES if name != "start"}
        self.probes = []
        self.recording = False
        get = self.x11.XGetImage
        get.restype = ct.POINTER(XImage)
        get.argtypes = [ct.c_void_p, ct.c_ulong, ct.c_int, ct.c_int, ct.c_uint, ct.c_uint, ct.c_ulong, ct.c_int]

    def check_window(self):
        views = bench.view_nodes(bench.swaymsg("-t", "get_tree"))
        if len(views) != 1 or (views[0]["pid"], views[0].get("window")) != (self.player.proc.pid, self.demo.window):
            self.player.fail("the player's window is not the only one; refusing to send input")

    def inject(self, kind, x=0, y=0, detail=0, state=0):
        """Demo.send without its compositor query, which would be timed; check_window runs per cycle."""
        event = XEvent()
        event.input = XInput(type=kind, display=self.display, window=self.demo.window,
                             root=self.x11.XDefaultRootWindow(self.display), x=x, y=y, x_root=x, y_root=y,
                             state=state, detail=detail, same_screen=1)
        if not self.x11.XSendEvent(self.display, self.demo.window, 0, MASKS[kind], ct.byref(event)):
            self.player.fail("XSendEvent refused an input event")
        self.x11.XSync(self.display, 0)

    def key(self, keysym, state=0, quits=False):
        code = self.x11.XKeysymToKeycode(self.display, keysym)
        if not code:
            self.player.fail("the private X keymap lacks a key the bench needs")
        self.inject(KEY_DOWN, detail=code, state=state)
        if not quits:
            self.inject(KEY_UP, detail=code, state=state)

    def button(self, number, x, y):
        self.inject(PRESS, x, y, detail=number)
        self.inject(RELEASE, x, y, detail=number)

    def popup(self):
        """(window, box) of the only mapped child; with nothing loaded that is the popup, else None."""
        found = []
        for window in self.demo.children(self.demo.window):
            box, visible = self.demo.geometry(window)
            if visible:
                found.append((window, box))
        return found[0] if len(found) == 1 else None

    def picture(self):
        """The popup's size and pixels, else None. Never reads the player window or a video window."""
        found = self.popup()
        if not found:
            return None
        window, (_, _, width, height) = found
        began = time.perf_counter()
        image = self.x11.XGetImage(self.display, window, 0, 0, width, height, ct.c_ulong(-1).value, Z_PIXMAP)
        if not image:
            return None
        info = image.contents
        pixels = bytearray(ct.string_at(info.data, info.bytes_per_line * info.height))
        # The unused byte of a 24-bit pixel may differ between otherwise equal drawings.
        if info.bits_per_pixel == 32:
            pixels[3::4] = bytes(len(pixels) // 4)
        self.x11.XFree(info.data)
        self.x11.XFree(image)
        if self.recording:
            self.probes.append((time.perf_counter() - began) * 1000)
        return width, height, bytes(pixels)

    def edit_status(self):
        return parse_edit(self.player.get("user-data/blood-edit"))

    def shell_state(self):
        state = self.demo.state()
        if not state or state.loads or state.view != "browse":
            self.player.fail("the bench left the browse view or loaded a video")
        return state

    def measure(self, name, submit, ready):
        """Times `submit` until `ready` first holds, polling without the slower Player.wait_for."""
        began = time.perf_counter()
        submit()
        while not ready():
            if time.perf_counter() - began > ACK_TIMEOUT or time.monotonic() > self.player.deadline:
                self.player.fail(f"no drawing acknowledged a {name} event in time")
            if self.player.proc.poll() is not None:
                self.player.fail(f"exited during a {name} event")
            time.sleep(POLL_S)
        if self.recording:
            self.samples[name].append((time.perf_counter() - began) * 1000)

    def redraw(self, name, submit, status=lambda: True):
        before = self.picture()
        if before is None:
            self.player.fail(f"no popup to read before a {name} event")

        def ready():
            after = self.picture()
            return after is not None and after != before and status()

        self.measure(name, submit, ready)

    def palette(self):
        self.measure("popup_open", lambda: self.key(ord("k"), CONTROL), lambda: self.picture() is not None)

        def caret(wanted):
            def check():
                found = self.edit_status()
                return found is not None and found.caret == wanted

            return check

        for count, letter in enumerate(TYPED, 1):
            self.redraw("edit", lambda: self.key(ord(letter)), caret(count))
        for count in reversed(range(len(TYPED))):
            self.redraw("edit", lambda: self.key(BACKSPACE), caret(count))
        for keysym in (DOWN,) * 3 + (UP,) * 3:
            self.redraw("palette_select", lambda: self.key(keysym))
        _, (x, y, width, height) = self.popup()
        # X11 buttons 5 and 4 are the wheel going down and up.
        for number in (5, 5, 4, 4):
            self.redraw("palette_scroll", lambda: self.button(number, x + width // 2, y + height // 2))
        self.measure("popup_close", lambda: self.key(ESCAPE), lambda: self.popup() is None)

    def context_menu(self):
        def opened():
            found = self.edit_status()
            return found is not None and found.menu == 1 and self.picture() is not None

        self.measure("menu_open", lambda: self.button(3, *CARD), opened)
        row = self.edit_status().selected

        def selected(wanted):
            def check():
                found = self.edit_status()
                return found is not None and found.selected == wanted

            return check

        for keysym, step in ((DOWN, 1), (DOWN, 1), (UP, -1), (UP, -1)):
            row += step
            self.redraw("menu_select", lambda: self.key(keysym), selected(row))

        def closed():
            found = self.edit_status()
            return found is not None and found.menu == 0 and self.popup() is None

        self.measure("menu_close", lambda: self.key(ESCAPE), closed)

    def grid(self):
        # A repaint left over from closing the menu must not acknowledge the first step.
        self.player.sleep(0.05)
        for number in (5, 5, 4, 4):
            paints = self.shell_state().paints
            self.measure("grid_scroll", lambda: self.button(number, *CARD),
                         lambda: self.shell_state().paints > paints)

    def cycle(self):
        self.check_window()
        self.palette()
        self.context_menu()
        self.grid()


def quiet(session):
    """True once no tooltip or toast is left to expire."""
    found = session.edit_status()
    return found is not None and found.menu == 0 and found.tip == -1 and not found.toast


def input_bench(executable: str) -> dict:
    """Latency, memory and idle cost of editing and scrolling; raises BenchError on a missed drawing."""
    started = time.monotonic()
    compositor, _ = private_session()
    mode, gl = bench.display_mode("small"), bench.gl_class()
    xwayland = bench.find_xwayland(os.getpid())
    servers = {"compositor": compositor} | ({"xwayland": xwayland} if xwayland else {})
    with x_display() as (x11, display), Player("demo", executable) as player:
        player.deadline = min(player.deadline, started + DEADLINE)
        demo = Demo(player, x11, display)
        demo.surface(SIZE)
        demo.expect("the offline collection", view="browse", item=-1, loads=0)
        bench.swaymsg(f"[con_id={demo.view['id']}] floating enable, "
                      f"resize set width {SMALL[0]} px height {SMALL[1]} px")
        demo.surface(SMALL)
        player.sleep(0.3)
        session = Session(demo)
        for _ in range(WARMUP_CYCLES):
            session.cycle()
        session.recording = True
        memory, cycles, longest = [resident_kb(player.proc.pid)], 0, 0.0
        while cycles < MAX_CYCLES and (cycles < MIN_CYCLES or time.monotonic() + longest < started + CYCLES_END):
            began = time.monotonic()
            session.cycle()
            longest = max(longest, time.monotonic() - began)
            cycles += 1
            memory.append(resident_kb(player.proc.pid))
        player.wait_for("tooltips and toasts to expire", lambda: quiet(session))
        player.sleep(SETTLE_S)
        state, overlay = session.shell_state(), player.get("user-data/blood-overlay")
        with sample_seconds(IDLE_S):
            idle = bench.sample({"player": player.proc.pid, **servers}, player.sleep)
        idle["root_paints"] = session.shell_state().paints - state.paints
        idle["overlay_unchanged"] = player.get("user-data/blood-overlay") == overlay
        idle["popup_shown"] = session.popup() is not None
        settled = resident_kb(player.proc.pid)
        if TYPED in player.stderr():
            raise BenchError("the player wrote typed text to its log")
        session.check_window()
        session.key(ord("q"), quits=True)
        player.wait_exit()
    notes = bench.sampling_notes(xwayland, {"idle": idle})
    if gl != "nvidia":
        notes.append(f"Xwayland GL is {gl or 'unknown'}, not confirmed NVIDIA; do not compare with hardware runs")
    if idle["root_paints"] or not idle["overlay_unchanged"] or idle["popup_shown"]:
        notes.append("something was still being drawn during the idle sample")
    notes += [
        "latencies end at what an X client or mpv IPC can observe, not at scanout",
        f"resolution is limited by {POLL_S * 1000:g} ms polling plus the status query and popup read",
        "GPU readings cover the whole device",
    ]
    return {"arm": "demo", "size": "{}x{}".format(*SMALL), "display": "Xwayland", "display_mode": mode, "gl": gl,
            "warmup_cycles": WARMUP_CYCLES, "cycles": cycles, "latency": summarize(session.samples),
            "popup_read_ms": {"p50": bench.percentile(session.probes, 0.5),
                              "p95": bench.percentile(session.probes, 0.95)},
            "boundaries": BOUNDARIES, "memory": memory_summary(memory, settled), "idle": idle, "notes": notes}
