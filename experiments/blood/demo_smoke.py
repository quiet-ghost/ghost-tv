"""Checks and measures the offline demo with X11 events sent only to its window on the private Sway.

The launcher's working directory holds offline/, and both entry points take one player each.
"""

import contextlib
import ctypes as ct
import os
import re
import time
from collections import namedtuple
from pathlib import Path

import bench
from bench import BenchError, Player, brightness, overlay_status, private_session, screenshot
from smoke import (ACCENT, HELD, KEY_DOWN, KEY_UP, KEYS, MASKS, MOTION, PRESS, RELEASE, XEvent, XInput,
                   changed, open_display)

SIZE, RESIZED = (1280, 720), (960, 540)
MINI, HEADER = (360, 203), 48
# The initial theme's accent fills both the mini rail and the seek bar, so only the place tells them
# apart: the rail hugs the video's bottom edge, the seek bar is SEEK_DOWN below it. ACCENT is the
# unthemed fill.
RAIL = (235, 188, 186)
SEEK_DOWN = 16
# Where the video sits at 1280x720: the watch view, theater mode and the mini player in two corners.
WATCH, THEATER = (256, 72, 566, 318), (232, 56, 1040, 544)
MINI_AT, SNAPPED_AT = (904, 501), (248, 120)
# Left, top and width of the control strip under each. It is 60 high with a seek bar, 40 live.
WATCH_STRIP, THEATER_STRIP = (256, 398, 566), (256, 604, 566)
FIRST_CARD = (400, 170)
DEMO_KEYS = KEYS | {"i": 0x69, "t": 0x74, "Return": 0xFF0D, "Tab": 0xFF09}
VIEWABLE = 2
CASE = "window144"
# Shorter than the baseline's, so both views and a pause fit one 15 s clip and one visible run.
SAMPLE_S, WARMUP_S = 3, 2.0

State = namedtuple("State", "view item paints x y w h loads")
STATE = re.compile(r"(browse|watch|mini):(-?\d+):(\d+):(-?\d+):(-?\d+):(\d+):(\d+):(\d+)")


class WindowAttributes(ct.Structure):
    _fields_ = [(name, kind) for kind, names in (
        (ct.c_int, "x y width height border_width depth"), (ct.c_void_p, "visual"), (ct.c_ulong, "root"),
        (ct.c_int, "kind bit_gravity win_gravity backing_store"), (ct.c_ulong, "backing_planes backing_pixel"),
        (ct.c_int, "save_under"), (ct.c_ulong, "colormap"), (ct.c_int, "map_installed map_state"),
        (ct.c_long, "all_event_masks your_event_mask do_not_propagate_mask"),
        (ct.c_int, "override_redirect"), (ct.c_void_p, "screen"),
    ) for name in names.split()]


# mpv may destroy its window between two queries, and Xlib's default handler would end this process.
IGNORE_X_ERRORS = ct.CFUNCTYPE(ct.c_int, ct.c_void_p, ct.c_void_p)(lambda _display, _event: 0)


@contextlib.contextmanager
def x_display():
    x11, display = open_display()
    window = ct.POINTER(ct.c_ulong)
    signatures = {
        "XQueryTree": (ct.c_int, [ct.c_void_p, ct.c_ulong, window, window, ct.POINTER(window),
                                  ct.POINTER(ct.c_uint)]),
        "XGetWindowAttributes": (ct.c_int, [ct.c_void_p, ct.c_ulong, ct.POINTER(WindowAttributes)]),
        "XFree": (ct.c_int, [ct.c_void_p]),
        "XSetErrorHandler": (ct.c_void_p, [ct.c_void_p]),
    }
    for name, (result, arguments) in signatures.items():
        getattr(x11, name).restype, getattr(x11, name).argtypes = result, arguments
    previous = x11.XSetErrorHandler(ct.cast(IGNORE_X_ERRORS, ct.c_void_p))
    try:
        yield x11, display
    finally:
        x11.XCloseDisplay(display)
        x11.XSetErrorHandler(previous)


class Demo:
    """One demo player: its published shell state, its X windows and the input sent to it."""

    def __init__(self, player, x11, display):
        self.player, self.x11, self.display = player, x11, display
        self.view = self.window = None
        # The frame, the video slot and mpv's window, once seen; every later view and file keeps them.
        self.kept = []

    def surface(self, size):
        def ready():
            views = bench.view_nodes(bench.swaymsg("-t", "get_tree"))
            ours = len(views) == 1 and views[0]["pid"] == self.player.proc.pid
            if not ours or views[0].get("shell") != "xwayland":
                return None
            rect = views[0]["window_rect"]
            return views[0] if (rect["width"], rect["height"]) == size else None

        self.view = self.player.wait_for(f"one {size[0]}x{size[1]} X11 window", ready, 6)
        self.window = self.view["window"]

    def send(self, kind, x=0, y=0, detail=0, state=0):
        views = bench.view_nodes(bench.swaymsg("-t", "get_tree"))
        if len(views) != 1 or (views[0]["pid"], views[0].get("window")) != (self.player.proc.pid, self.window):
            self.player.fail("the player's window is not the only one; refusing to send input")
        event = XEvent()
        event.input = XInput(type=kind, display=self.display, window=self.window,
                             root=self.x11.XDefaultRootWindow(self.display), x=x, y=y, x_root=x, y_root=y,
                             state=state, detail=detail, same_screen=1)
        mask = MASKS[kind] | (1 << 8 | 1 << 13 if state & HELD else 0)
        if not self.x11.XSendEvent(self.display, self.window, 0, mask, ct.byref(event)):
            self.player.fail("XSendEvent refused an input event")
        self.x11.XSync(self.display, 0)

    def key(self, name, quits=False):
        code = self.x11.XKeysymToKeycode(self.display, DEMO_KEYS[name])
        if not code:
            self.player.fail(f"the private X keymap has no {name} key")
        self.send(KEY_DOWN, detail=code)
        # After quitting there is no window to release to.
        if not quits:
            self.send(KEY_UP, detail=code)

    def press(self, x, y):
        self.send(MOTION, x, y)
        self.send(PRESS, x, y, detail=1)

    def drag(self, x, y):
        self.send(MOTION, x, y, state=HELD)

    def release(self, x, y):
        self.send(RELEASE, x, y, detail=1, state=HELD)

    def click(self, x, y):
        self.press(x, y)
        self.release(x, y)

    def state(self):
        value = self.player.get("user-data/blood-shell")
        found = STATE.fullmatch(value) if isinstance(value, str) else None
        return State(found[1], *map(int, found.groups()[1:])) if found else None

    def expect(self, what, ready=lambda state: True, **wanted):
        seen = [None]

        def check():
            state = seen[0] = self.state()
            if state and all(getattr(state, k) == v for k, v in wanted.items()) and ready(state):
                return state

        try:
            return self.player.wait_for(what, check)
        except BenchError as error:
            raise BenchError(f"{error}\nlast shell state: {seen[0]}, windows: {self.windows()}") from None

    def children(self, window):
        root, parent, count = ct.c_ulong(), ct.c_ulong(), ct.c_uint()
        found = ct.POINTER(ct.c_ulong)()
        if not self.x11.XQueryTree(self.display, window, ct.byref(root), ct.byref(parent), ct.byref(found),
                                   ct.byref(count)):
            return []
        kids = found[:count.value] if found else []
        if found:
            self.x11.XFree(found)
        return kids

    def geometry(self, window):
        """(x, y, width, height) in the parent, and whether the window is on screen."""
        found = WindowAttributes()
        if not self.x11.XGetWindowAttributes(self.display, window, ct.byref(found)):
            return (), False
        return (found.x, found.y, found.width, found.height), found.map_state == VIEWABLE

    def windows(self):
        """The single child at each level below the player's window, as far as there is one."""
        found, window = [], self.window
        while len(found) < 3 and len(kids := self.children(window)) == 1:
            window = kids[0]
            found.append(window)
        return found

    def settled(self, view, what=None, fits=lambda state: True, **wanted):
        """Waits until the published rect, the X windows and mpv's OSD size all agree."""
        header = HEADER if view == "mini" else 0

        def placed(state):
            windows = self.windows()
            if len(windows) != 3 or not fits(state):
                return False
            frame, slot, video = map(self.geometry, windows)
            return (frame == ((state.x, state.y - header, state.w, state.h + header), True)
                    and slot == ((0, header, state.w, state.h), True)
                    and video == ((0, 0, state.w, state.h), True)
                    and (self.player.get("osd-width"), self.player.get("osd-height")) == (state.w, state.h))

        state = self.expect(what or f"the {view} view to settle", placed, view=view, **wanted)
        windows = self.windows()
        if self.kept and windows != self.kept:
            self.player.fail(f"a video window was replaced on the way to the {view} view")
        self.kept = windows
        return state

    def idle(self, what, loads):
        state = self.expect(what, view="browse", item=-1, loads=loads)
        self.player.wait_for("mpv to be idle", lambda: self.player.get("idle-active") is True)
        self.player.wait_for("the video frame to hide", lambda: not self.geometry(self.kept[0])[1])
        if self.windows() != self.kept:
            self.player.fail(f"{what}: a video window was dropped or replaced")
        return state

    def frame_at(self):
        return self.geometry(self.kept[0])[0][:2]

    def entry(self):
        """mpv's id for the loaded playlist entry; loading the file again would give a new one."""
        found = self.player.get("playlist/0/id")
        if not isinstance(found, int):
            self.player.fail("mpv reports no playlist entry for the loaded file")
        return found

    def decoder_labels(self):
        """The video track, codec and hardware path; not proof that the decoder object survived."""
        names = ("current-tracks/video/id", "video-codec", "hwdec-current")
        return tuple(self.player.get(name) for name in names)

    def evidence(self, item):
        names = ("path", "current-vo", "current-gpu-context", "hwdec-current", "current-ao", "mute",
                 "video-codec")
        props = {name: self.player.get(name) for name in names}
        wanted = {"current-vo": "gpu", "current-gpu-context": "x11egl", "current-ao": "null", "mute": True}
        wrong = [f"{k}={props[k]!r} (wanted {v!r})" for k, v in wanted.items() if props[k] != v]
        # mpv may report an absolute path. Links stay unresolved, so the bench's swapped clip keeps the
        # scene's name. The message leaves the profile's path out.
        if Path(props["path"] or "").absolute() != Path(f"offline/scene-{item}.mp4").absolute():
            wrong.append(f"the loaded file is not offline/scene-{item}.mp4")
        if not isinstance(props["hwdec-current"], str):
            wrong.append("hwdec-current is unavailable")
        if wrong:
            self.player.fail(f"the demo is not running the checked setup: {'; '.join(wrong)}")
        return props


def near(actual, wanted, tolerance=12):
    return len(actual) == len(wanted) and all(abs(a - b) <= tolerance for a, b in zip(actual, wanted))


def box(state):
    return state.x, state.y, state.x + state.w, state.y + state.h


def theater_button(strip, height):
    x, y, width = strip
    return x + width - 43, y + height - 20


def picture(state):
    """The upper middle of the video, clear of the controls and progress rail, which change by themselves."""
    return (state.x + state.w // 10, state.y + state.h // 10,
            state.x + state.w * 9 // 10, state.y + state.h * 11 // 20)


def colour_run(image, area, colour):
    """The longest horizontal run of flat `colour` in `area`; tight, so artwork does not count."""
    pixels, longest = image.load(), 0
    for y in range(area[1], area[3]):
        run = 0
        for x in range(area[0], area[2]):
            run = run + 1 if all(abs(a - b) <= 12 for a, b in zip(pixels[x, y], colour)) else 0
            longest = max(longest, run)
    return longest


def demo_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    _, output_name = private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("demo-smoke needs a new, empty directory so nothing gets overwritten")
    with x_display() as (x11, display), Player("demo", executable) as player:
        demo = Demo(player, x11, display)
        demo.surface(SIZE)

        def shot(name):
            # State is published at submission, a little before the screen shows it.
            player.sleep(0.2)
            return screenshot(output_name, output / name, demo.view)

        def expect_property(name, value):
            player.wait_for(f"{name}={value}", lambda: player.get(name) == value)

        demo.expect("the offline collection", view="browse", item=-1, loads=0)
        browse = shot("browse.png")
        x, y = FIRST_CARD
        if browse.crop((x - 60, y - 30, x + 60, y + 30)).getcolors(15):
            player.fail("the first card shows no picture; see browse.png")

        demo.click(*FIRST_CARD)
        watch = demo.settled("watch", item=0, loads=1)
        if not near(watch[3:7], WATCH, 2):
            player.fail(f"the watch video is at {box(watch)}, not {WATCH[2]}x{WATCH[3]} at {WATCH[:2]}")
        player.wait_playing()
        props, entry, labels = demo.evidence(0), demo.entry(), demo.decoder_labels()
        position = [player.position()]

        def still_playing():
            """The same playlist entry and decoder labels, with a position that only moves forward."""
            now = player.position()
            if (now < position[0] or demo.entry() != entry or demo.decoder_labels() != labels
                    or demo.state().loads != 1):
                player.fail(f"playback restarted or changed: {position[0]:.2f} s, then {now:.2f} s")
            player.wait_for("the position to advance", lambda: player.position() > now + 0.15)
            position[0] = player.position()

        first = shot("watch.png")
        still_playing()
        moving = shot("watch.png")
        if brightness(moving.crop(box(watch))) < 30 or not changed(first, moving, picture(watch)):
            player.fail("the watch picture is black or not moving; see watch.png")

        # The strip under the picture is always there; controls over the video are full screen's alone.
        player.wait_for("enough progress for the seek bar", lambda: player.position() > 1.5)
        demo.send(MOTION, watch.x + watch.w // 2, watch.y + watch.h // 2)
        image = shot("controls.png")
        if overlay_status(player)[0]:
            player.fail("the watch view shows full screen controls over the video; see controls.png")
        left, _, right, bottom = box(watch)
        seek = bottom + SEEK_DOWN
        if colour_run(image, (left, seek - 4, right, seek + 4), RAIL) < 16:
            player.fail("the control strip shows no themed seek bar; see controls.png")
        if colour_run(image, (left, bottom - 5, right, bottom), RAIL) >= 8:
            player.fail("the mini rail shows along the bottom of the watch view; see controls.png")

        demo.click(*theater_button(WATCH_STRIP, 60))
        demo.settled("watch", "the theater button to widen the video",
                     lambda s: near(s[3:7], THEATER, 2), item=0, loads=1)
        still_playing()
        image = shot("theater.png")
        if overlay_status(player)[0]:
            player.fail("theater mode shows full screen controls; see theater.png")
        demo.key("t")
        demo.settled("watch", "t to leave theater mode", lambda s: box(s) == box(watch), item=0, loads=1)
        still_playing()
        image = shot("unwidened.png")
        # The row of theater mode's seek bar, which the narrower page must have painted over.
        stale = THEATER[1] + THEATER[3] + 4 + 8
        if colour_run(image, (left, stale - 4, right, stale + 4), RAIL) >= 16:
            player.fail("theater mode's seek bar was left on the page; see unwidened.png")
        demo.key("i")
        mini = demo.settled("mini", item=0, loads=1)
        if (mini.w, mini.h) != MINI or not near((mini.x, mini.y), MINI_AT, 1):
            player.fail(f"the mini video is at {box(mini)}, not {MINI[0]}x{MINI[1]} at {MINI_AT}")
        still_playing()
        first = shot("mini.png")
        still_playing()
        small = shot("mini.png")
        left, top, right, bottom = box(mini)
        if brightness(small.crop(box(mini))) < 30 or not changed(first, small, picture(mini)):
            player.fail("the mini picture is black or not moving; see mini.png")
        if colour_run(small, (left, bottom - 5, right, bottom), RAIL) < 8:
            player.fail("the mini player shows no progress rail; see mini.png")
        above = (left, top, right, bottom - 8)
        if colour_run(small, above, RAIL) >= 16 or colour_run(small, above, ACCENT) >= 16:
            player.fail("the full controls were left over in the mini player; see mini.png")

        for muted in (False, True):
            demo.key("m")
            expect_property("mute", muted)
        header_y = mini.y - HEADER // 2
        demo.click(right - 90, header_y)
        expect_property("pause", True)
        player.sleep(0.3)
        held, drawn = player.position(), overlay_status(player)[1]
        player.sleep(0.5)
        if abs(player.position() - held) > 0.05 or overlay_status(player)[1] != drawn:
            player.fail("the paused mini player moved or kept redrawing")
        demo.click(right - 90, header_y)
        expect_property("pause", False)
        still_playing()

        # The header is grabbed 40 px in from the left, and must stay under the pointer.
        demo.send(MOTION, left + 40, header_y)
        # Leaving the pause button repaints its hover, which is not part of the drag.
        player.sleep(0.2)
        paints = demo.state().paints
        demo.press(left + 40, header_y)
        demo.drag(500, 300)
        player.wait_for("the mini player to follow the pointer",
                        lambda: near(demo.frame_at(), (500 - 40, 300 - HEADER // 2), 4))
        demo.drag(-60, -60)
        player.wait_for("the drag to stay inside the window",
                        lambda: 0 <= demo.frame_at()[0] < 460 and demo.frame_at()[1] >= 0)
        if demo.state().paints != paints:
            player.fail("dragging repainted the window instead of only moving the mini player")
        demo.release(-60, -60)
        snapped = demo.settled("mini", "the mini player to snap to the upper left",
                               lambda s: near((s.x, s.y), SNAPPED_AT), loads=1)
        still_playing()
        dragged = shot("dragged.png")
        if not changed(small, dragged, box(mini)) or brightness(dragged.crop(box(snapped))) < 30:
            player.fail("the mini player left its old picture behind or lost the new one; see dragged.png")

        # A drag that starts on the picture is not a click.
        demo.press(snapped.x + 180, snapped.y + 100)
        demo.drag(snapped.x + 300, snapped.y + 180)
        demo.release(snapped.x + 300, snapped.y + 180)
        player.sleep(0.3)
        if demo.state()[:2] != ("mini", 0) or box(demo.state()) != box(snapped) or player.get("pause"):
            player.fail("dragging the mini picture activated something")

        demo.click(snapped.x + snapped.w - 54, snapped.y - HEADER // 2)
        restored = demo.settled("watch", item=0, loads=1)
        if box(restored) != box(watch):
            player.fail(f"restore put the video at {box(restored)}, not {box(watch)}")
        still_playing()
        image = shot("restored.png")
        if brightness(image.crop(box(restored))) < 30:
            player.fail("the restored picture is black; see restored.png")
        if colour_run(image, (restored.x, box(restored)[3] - 5, *box(restored)[2:]), RAIL) >= 8:
            player.fail("the mini rail was left over in the watch view; see restored.png")

        demo.key("Escape")
        again = demo.settled("mini", item=0, loads=1)
        demo.click(again.x + again.w // 2, again.y + again.h // 2)
        demo.settled("watch", "a click on the mini picture to expand it", item=0, loads=1)

        demo.key("f")
        demo.settled("watch", "the video to fill the fullscreen window", lambda s: box(s) == (0, 0, *SIZE))
        demo.send(MOTION, SIZE[0] // 2, SIZE[1] // 2)
        player.wait_for("the full screen controls", lambda: overlay_status(player)[0])
        demo.key("Escape")
        demo.settled("watch", "Escape to leave fullscreen", lambda s: box(s) == box(watch))
        player.wait_for("the full screen controls to go", lambda: not overlay_status(player)[0])
        still_playing()

        bench.swaymsg(f"[con_id={demo.view['id']}] floating enable, "
                      f"resize set width {RESIZED[0]} px height {RESIZED[1]} px")
        demo.surface(RESIZED)

        def inside(state):
            return state.x >= 0 and state.y >= 0 and box(state)[2] <= RESIZED[0] and box(state)[3] <= RESIZED[1]

        demo.settled("watch", "the watch view to fit the resized window",
                     lambda s: inside(s) and box(s) != box(watch), item=0, loads=1)
        demo.key("i")
        resized = demo.settled("mini", fits=lambda s: inside(s) and (s.w, s.h) == MINI, item=0, loads=1)
        still_playing()

        demo.click(box(resized)[2] - 18, resized.y - HEADER // 2)
        demo.idle("close to stop and return to browse", 1)

        demo.key("Tab")
        demo.key("Return")
        second = demo.settled("watch", "a later selection to play", loads=2)
        player.wait_playing()
        demo.evidence(second.item)
        if demo.entry() == entry:
            player.fail("the later selection kept the first playlist entry")
        demo.key("Escape")
        demo.settled("mini", loads=2)
        demo.key("Escape")
        demo.idle("Escape in the mini player to stop", 2)

        demo.key("Return")
        demo.settled("watch", loads=3)
        player.wait_playing()
        player.command("seek", 14.6, "absolute+exact")
        demo.idle("the end of the file to return to browse", 3)

        # Quit from a paused mini player: the harder teardown.
        demo.key("Return")
        demo.settled("watch", loads=4)
        player.wait_playing()
        demo.key("i")
        demo.settled("mini", loads=4)
        demo.key("k")
        expect_property("pause", True)
        player.sleep(0.2)
        demo.key("q", quits=True)
        player.wait_exit()
    passed = ("browse select motion continuity same-entry same-decoder-labels one-video-window osd-size "
              "control-strip theater mini mute pause resume "
              "live-drag clamp snap no-drag-click expand restore no-stale-overlay fullscreen resize close "
              "reselect escape end-of-file paused-quit")
    return {"arm": "demo", "size": "{}x{}".format(*SIZE), "resized": "{}x{}".format(*RESIZED),
            "mini": "{}x{}".format(*MINI), "hwdec": props["hwdec-current"], "ao": props["current-ao"],
            "passed": passed.split(),
            "images": ["browse.png", "watch.png", "controls.png", "theater.png", "unwidened.png", "mini.png",
                       "dragged.png", "restored.png"]}


@contextlib.contextmanager
def sample_seconds(seconds):
    """bench.sample reads its length from the module; the baseline value is put back afterwards."""
    previous, bench.SAMPLES = bench.SAMPLES, seconds
    try:
        yield
    finally:
        bench.SAMPLES = previous


def demo_phase(demo, servers, name, entry):
    """One sample in a view that must not change, with what the player redrew meanwhile."""
    before, drawn = demo.state(), overlay_status(demo.player)[1]
    result, window = bench.measure_phase(demo.player, servers, name)
    after = demo.state()
    if (after[:2] != before[:2] or box(after) != box(before) or after.loads != 1 or demo.entry() != entry
            or demo.windows() != demo.kept):
        demo.player.fail(f"the view, file or video window changed during the {name} sample")
    result |= {"view": after.view, "video": f"{after.w}x{after.h}",
               "window": "{}x{}".format(*bench.CASES[CASE][3:]),
               "root_paints": after.paints - before.paints,
               "overlay_calls": overlay_status(demo.player)[1] - drawn}
    return result, window


def demo_notes(phases):
    notes = [f"{name}: {phase['root_paints']} root repaints during a static sample"
             for name, phase in phases.items() if phase["root_paints"]]
    mini, paused = phases["mini"], phases["paused"]
    # At most 4 Hz, with one redraw of slack for the window edges.
    if mini["overlay_calls"] > 4 * mini["window_s"] + 1:
        notes.append(f"mini: {mini['overlay_calls']} overlay commands, more than 4 per second")
    if paused["overlay_calls"]:
        notes.append(f"paused: {paused['overlay_calls']} overlay commands while nothing should change")
    if any(phase["dropped"] is None or phase["decoder_dropped"] is None for phase in phases.values()):
        notes.append("drop counters unavailable")
    return notes


def demo_bench(executable: str) -> dict:
    """Watch, mini and paused mini on one 1080p30 file at a 2560x1440 client on 4K 144 Hz."""
    compositor, _ = private_session()
    if Path("offline/scene-0.mp4").resolve() != Path("fixture.mp4").resolve():
        raise BenchError("demo-bench needs offline/scene-0.mp4 linked to fixture.mp4; start it through ./run")
    # Sway may still be starting Xwayland, which would inflate the idle baseline.
    time.sleep(1.0)
    mode = bench.display_mode(CASE)
    gl = bench.gl_class()
    xwayland = bench.find_xwayland(os.getpid())
    servers = {"compositor": compositor} | ({"xwayland": xwayland} if xwayland else {})
    stats = Path("stats.txt")
    stale = bench.modified(stats)
    phases, windows = {}, {}
    with sample_seconds(SAMPLE_S):
        idle = bench.sample(servers, time.sleep)
        with x_display() as (x11, display), Player("demo", executable) as player:
            demo = Demo(player, x11, display)
            demo.surface(bench.CASES[CASE][3:])
            demo.expect("the offline collection", view="browse", loads=0)
            demo.key("Return")
            demo.settled("watch", item=0, loads=1)
            player.wait_playing()
            entry = demo.entry()
            player.sleep(WARMUP_S)
            phases["watch"], windows["watch"] = demo_phase(demo, servers, "watch", entry)
            props, display_fps = demo.evidence(0), player.get("display-fps")
            demo.key("i")
            demo.settled("mini", fits=lambda s: (s.w, s.h) == MINI, item=0, loads=1)
            player.sleep(bench.SETTLE)
            phases["mini"], windows["mini"] = demo_phase(demo, servers, "mini", entry)
            for name in ("watch", "mini"):
                if phases[name]["media_s"] < SAMPLE_S - 1:
                    player.fail(f"playback stalled in the {name} sample: {phases[name]['media_s']} s of video")
            demo.key("k")
            player.wait_for("pause", lambda: player.get("pause") is True)
            player.sleep(bench.SETTLE)
            phases["paused"], windows["paused"] = demo_phase(demo, servers, "paused", entry)
            if player.get("pause") is not True or abs(phases["paused"]["media_s"]) > 0.1:
                player.fail("did not stay paused through the paused sample")
            # Blood's own quit path; a raw quit while paused can crash the VO teardown.
            player.send("script-message", "blood-key", "quit")
            # A clean exit also flushes the stats.
            player.wait_exit()
        notes = bench.sampling_notes(xwayland, {"idle": idle, **phases})
    if bench.modified(stats) in (None, stale):
        raise BenchError("the demo wrote no stats.txt, so there is no frame evidence")
    times = bench.frame_times(stats.read_text(errors="replace"))
    for name in ("watch", "mini"):
        phases[name].update(bench.frame_summary(times, *windows[name]))
        if phases[name]["frames_scheduled"] < 2:
            raise BenchError(f"no frame events in the {name} sample; check mpv's stats format")
    phases["paused"]["frames_scheduled"] = bench.frame_summary(times, *windows["paused"])["frames_scheduled"]
    notes += bench.comparability_notes(gl, idle, phases["watch"], phases["paused"])
    notes += demo_notes(phases)
    if props["hwdec-current"] == "no":
        notes.append("no hardware decoder; do not compare with hardware runs")
    return {"arm": "demo", "case": CASE, "size": "{}x{}".format(*bench.CASES[CASE][3:]),
            "hwdec": props["hwdec-current"], "ao": props["current-ao"], "path": "native vo=gpu x11egl",
            "display": "Xwayland", "display_mode": mode, "display_fps": display_fps, "gl": gl,
            "video_codec": props["video-codec"], "idle": idle, **phases, "notes": notes}
