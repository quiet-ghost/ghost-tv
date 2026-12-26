"""Drives the Blood player's controls with real X11 pointer and key events and saves PNGs.

Events go only to the player's own window, on the launcher's private Sway.
"""

import ctypes as ct
import os
import time
from pathlib import Path

from bench import (SIZE, BenchError, Player, brightness, evidence, overlay_status, private_session,
                   screenshot, swaymsg, view_nodes)

ACCENT = (196, 167, 231)
KEYS = {"space": 0x20, "k": 0x6B, "f": 0x66, "m": 0x6D, "q": 0x71, "Escape": 0xFF1B,
        "Left": 0xFF51, "Up": 0xFF52, "Right": 0xFF53, "Down": 0xFF54}
KEY_DOWN, KEY_UP, PRESS, RELEASE, MOTION = 2, 3, 4, 5, 6
HELD = 1 << 8  # Button1Mask
# Event masks the player has to have selected for XSendEvent to reach it.
MASKS = {KEY_DOWN: 1 << 0, KEY_UP: 1 << 1, PRESS: 1 << 2, RELEASE: 1 << 3, MOTION: 1 << 6}


class XInput(ct.Structure):
    # Key, button and motion events share this layout; `detail` is the keycode, button or motion hint.
    _fields_ = [(name, kind) for kind, names in (
        (ct.c_int, "type"), (ct.c_ulong, "serial"), (ct.c_int, "send_event"), (ct.c_void_p, "display"),
        (ct.c_ulong, "window root subwindow time"), (ct.c_int, "x y x_root y_root"),
        (ct.c_uint, "state detail"), (ct.c_int, "same_screen"),
    ) for name in names.split()]


class XEvent(ct.Union):
    _fields_ = [("input", XInput), ("pad", ct.c_long * 24)]


def open_display():
    x11 = ct.CDLL("libX11.so.6")
    signatures = {
        "XOpenDisplay": (ct.c_void_p, [ct.c_char_p]), "XCloseDisplay": (ct.c_int, [ct.c_void_p]),
        "XDefaultRootWindow": (ct.c_ulong, [ct.c_void_p]), "XSync": (ct.c_int, [ct.c_void_p, ct.c_int]),
        "XKeysymToKeycode": (ct.c_ubyte, [ct.c_void_p, ct.c_ulong]),
        "XSendEvent": (ct.c_int, [ct.c_void_p, ct.c_ulong, ct.c_int, ct.c_long, ct.POINTER(XEvent)]),
    }
    for name, (result, arguments) in signatures.items():
        getattr(x11, name).restype, getattr(x11, name).argtypes = result, arguments
    # The launcher's private Xwayland, never Xlib's implicit default.
    display = x11.XOpenDisplay(os.environ["DISPLAY"].encode())
    if not display:
        raise BenchError("cannot open the private X display; start this through ./run")
    return x11, display


def accent_right(image, top, bottom):
    """The rightmost accent-coloured column between two rows, else None."""
    pixels = image.load()
    for x in range(image.width - 1, -1, -1):
        if any(all(abs(a - b) <= 36 for a, b in zip(pixels[x, y], ACCENT)) for y in range(top, bottom)):
            return x


def changed(first, second, box):
    from PIL import ImageChops

    return ImageChops.difference(first.crop(box), second.crop(box)).getbbox() is not None


def peak(image, box):
    return max(high for _, high in image.crop(box).getextrema())


def smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    _, output_name = private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("smoke needs a new, empty directory so nothing gets overwritten")
    x11, display = open_display()
    try:
        with Player("hidden", executable) as player:
            player.wait_playing()
            view = player.wait_surface(SIZE)
            window = view["window"]
            props = evidence(player)
            duration = player.get("duration")
            if not duration or duration < 14:
                player.fail(f"mpv reports duration {duration!r} for the 15 s fixture")

            def send(kind, x=0, y=0, detail=0, state=0):
                views = view_nodes(swaymsg("-t", "get_tree"))
                if len(views) != 1 or (views[0]["pid"], views[0].get("window")) != (player.proc.pid, window):
                    player.fail("the player's window is not the only one; refusing to send input")
                event = XEvent()
                event.input = XInput(type=kind, display=display, window=window,
                                     root=x11.XDefaultRootWindow(display), x=x, y=y, x_root=x, y_root=y,
                                     state=state, detail=detail, same_screen=1)
                mask = MASKS[kind] | (1 << 8 | 1 << 13 if state & HELD else 0)
                if not x11.XSendEvent(display, window, 0, mask, ct.byref(event)):
                    player.fail("XSendEvent refused an input event")
                x11.XSync(display, 0)

            def key(name, quits=False):
                code = x11.XKeysymToKeycode(display, KEYS[name])
                if not code:
                    player.fail(f"the private X keymap has no {name} key")
                send(KEY_DOWN, detail=code)
                # The player ignores repeats of a held key; after quitting there is no window to release to.
                if not quits:
                    send(KEY_UP, detail=code)

            def overlay(on):
                player.wait_for(f"controls {'shown' if on else 'hidden'}",
                                lambda: overlay_status(player)[0] is on)

            def reveal(x, y):
                send(MOTION, x, y)
                overlay(True)

            def click(x, y):
                reveal(x, y)
                send(PRESS, x, y, detail=1)
                send(RELEASE, x, y, detail=1, state=HELD)

            def expect(name, value):
                player.wait_for(f"{name}={value}", lambda: player.get(name) == value)

            def near(name, value, tolerance=0.25):
                def ready():
                    actual = player.get(name)
                    return actual is not None and abs(actual - value) <= tolerance

                player.wait_for(f"{name} near {value:.2f}", ready)

            def bar_x(seconds):
                return round(24 + 1232 * seconds / duration)

            def shot(name):
                # The overlay status is published at submission, a little before the VO draws it.
                player.sleep(0.2)
                return screenshot(output_name, output / name, view)

            click(bar_x(3), 654)
            player.wait_for("a click on the seek bar to seek to 3 s", lambda: 2.9 <= player.position() < 4.5)
            # Off the bar, so the screenshots carry no hover preview.
            send(MOTION, 650, 300)
            first = shot("playing.png")
            player.sleep(0.3)
            start = player.position()
            playing = shot("playing.png")
            fill = accent_right(playing, 646, 663)
            above = (0, 0, 1280, 560)
            if brightness(playing.crop(above)) < 30 or not changed(first, playing, above):
                player.fail("the picture is black or not moving")
            if not overlay_status(player)[0] or fill is None or abs(fill - bar_x(start)) > 48:
                player.fail(f"the seek bar fill (x={fill}) does not show progress at {start:.2f} s")

            click(44, 688)
            expect("pause", True)
            held = player.position()
            # Off the button, so hover styling cannot pass for the icon change.
            send(MOTION, 640, 300)
            # Longer than the auto-hide delay: paused controls must stay.
            player.sleep(2.1)
            paused = shot("paused.png")
            if not overlay_status(player)[0] or abs(player.position() - held) > 0.05:
                player.fail("pausing did not keep the controls up and the position held")
            icons = [image.crop((30, 674, 59, 703)).convert("L").point(lambda v: 255 if v > 200 else 0)
                     for image in (playing, paused)]
            if not all(icon.getbbox() for icon in icons) or not changed(*icons, (0, 0, 29, 29)):
                player.fail("the play button does not show the paused state; see paused.png")

            # Past the whole second, so pixel rounding cannot make the preview read 0:09.
            target = bar_x(10.15)
            reveal(bar_x(held), 654)
            send(PRESS, bar_x(held), 654, detail=1)
            drawn = overlay_status(player)[1]
            send(MOTION, target, 654, state=HELD)
            player.wait_for("a drag preview", lambda: overlay_status(player)[1] > drawn)
            preview = shot("seek.png")
            # A press may seek nowhere until release, so the position must not have moved at all.
            if abs(player.position() - held) > 0.05:
                player.fail("dragging sought before the button was released")
            if not changed(paused, preview, (target - 14, 638, target + 15, 670)):
                player.fail("the drag shows no preview at the pointer; see seek.png")
            send(RELEASE, target, 654, detail=1, state=HELD)
            near("time-pos", (target - 24) * duration / 1232)

            reveal(target, 654)
            send(PRESS, target, 654, detail=1)
            send(MOTION, -60, 300, state=HELD)
            send(RELEASE, -60, 300, detail=1, state=HELD)
            near("time-pos", 0)
            expect("pause", True)

            key("Right")
            near("time-pos", 2)
            key("Left")
            near("time-pos", 0)
            for muted in (False, True):
                click(94, 688)
                expect("mute", muted)
            click(172, 688)
            near("volume", 50, 3)
            volume = player.get("volume")
            key("Up")
            near("volume", volume + 5, 0.5)
            key("Down")
            near("volume", volume, 0.5)
            for muted in (False, True):
                key("m")
                expect("mute", muted)
            expect("current-ao", "null")

            def fullscreen(want):
                player.wait_for(f"fullscreen={want}", lambda: any(
                    bool(node.get("fullscreen_mode")) is want
                    for node in view_nodes(swaymsg("-t", "get_tree"))))
                # The player learns its own state from a later X event.
                player.sleep(0.3)

            click(1236, 688)
            fullscreen(True)
            key("Escape")
            fullscreen(False)
            key("f")
            fullscreen(True)
            key("f")
            fullscreen(False)

            view = player.wait_surface(SIZE)
            click(44, 688)
            expect("pause", False)
            player.wait_for("playback to resume", lambda: player.position() > 0.3)
            key("k")
            expect("pause", True)
            key("space")
            expect("pause", False)

            # 4:3, so the 16:9 video must leave bars above and below.
            swaymsg(f"[con_id={view['id']}] floating enable, resize set width 960 px height 720 px")
            view = player.wait_surface((960, 720))
            picture, bars = (0, 100, 960, 620), ((0, 0, 960, 80), (0, 640, 960, 720))
            moved = time.monotonic()
            reveal(480, 300)
            resized = shot("resized.png")
            if brightness(resized.crop(picture)) < 30 or peak(resized, bars[0]) > 16:
                player.fail("the resized picture is not letterboxed; see resized.png")
            if accent_right(resized, 640, 720) is None or peak(resized, bars[1]) < 150:
                player.fail("the controls did not follow the resize; see resized.png")
            overlay(False)
            if time.monotonic() - moved < 1.2:
                player.fail("the controls hid too soon after pointer motion")
            hidden = shot("hidden.png")
            if brightness(hidden.crop(picture)) < 30 or any(peak(hidden, bar) > 16 for bar in bars):
                player.fail("the hidden picture does not have clean black bars; see hidden.png")
            reveal(500, 320)
            if peak(shot("resized.png"), bars[1]) < 150:
                player.fail("pointer motion did not redraw the hidden controls")

            # Quit from pause: the harder teardown, with the controls still on screen.
            key("k")
            expect("pause", True)
            player.sleep(0.2)
            if not overlay_status(player)[0]:
                player.fail("the controls were not shown when quitting while paused")
            key("q", quits=True)
            player.wait_exit()
    finally:
        x11.XCloseDisplay(display)
    passed = ("motion progress click-seek pause drag-preview drag-seek drag-clamp keys mute volume "
              "fullscreen resume resize letterbox hide reveal paused-quit")
    return {"arm": "blood", "size": "1280x720", "hwdec": props["hwdec-current"], "ao": props["current-ao"],
            "resized": "960x720", "passed": passed.split(),
            "images": ["playing.png", "paused.png", "seek.png", "resized.png", "hidden.png"]}
