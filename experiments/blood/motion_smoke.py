"""Checks the player's motion, and its absence under reduced motion, on the private Sway.

One provider player runs for each setting, over mock guest results only. Movement is read from the
player's X windows, so nothing takes a screenshot or touches a browser or clipboard.
"""

import contextlib
import os
import time

import bench
from bench import BenchError, overlay_status, private_session
from demo_smoke import SIZE, RESIZED, THEATER, THEATER_STRIP, WATCH, WATCH_STRIP, near, theater_button
from provider_smoke import CARD_X, CARD_Y, MINI, case_home, helpers_alive, mocks, provider_player
from smoke import MOTION

# Below the launcher's 55 s, so a slow case fails with a message before the alarm cuts it off.
TOTAL_CAP = 50
REDUCED = "GTV_BLOOD_REDUCED_MOTION"
# Far shorter than any movement, so one cannot start and finish between two looks.
POLL = 0.005
# Seconds to watch for each movement, all longer than the movement itself.
POPUP_SPAN, GUIDE_SPAN, FLIGHT_SPAN = 0.3, 0.5, 0.6
# A paused player must redraw nothing for QUIET seconds, at some point within REST_LIMIT.
QUIET, REST_LIMIT = 1.0, 4.0
MENU = (28, 28)
# The watch video with the guide folded to its icons.
FOLDED = (84, 72, 738, 415)
# On the watch strip: two buttons, both ends of a volume drag and of a seek, and a spot with no control.
PLAY, MUTE = (269, 438), (297, 438)
VOLUME_FROM, VOLUME_TO = (328, 438), (373, 438)
SEEK_FROM, SEEK_TO = (318, 406), (529, 406)
AWAY = (600, 438)
# What the two drags ask for: a percentage, and seconds into the 15 s clip.
VOLUME, SEEK_S = 64, 7.23


@contextlib.contextmanager
def motion_setting(reduced):
    """Sets what the next player is started with, and puts the previous value back."""
    previous = os.environ.pop(REDUCED, None)
    if reduced:
        os.environ[REDUCED] = "1"
    try:
        yield
    finally:
        os.environ.pop(REDUCED, None)
        if previous is not None:
            os.environ[REDUCED] = previous


def watched(view, probe, seconds):
    """Everything `probe` returned while looking for `seconds`."""
    seen, end = [], time.monotonic() + seconds
    while time.monotonic() < end:
        seen.append(probe())
        view.player.sleep(POLL)
    return seen


def caught(view, probe, what):
    """Returns as soon as `probe` holds, to interrupt a movement while it is under way."""
    end = time.monotonic() + 1
    while not probe():
        if time.monotonic() > end:
            view.player.fail(f"{what} was never seen part way")
        view.player.sleep(POLL)


def expect_motion(view, what, moved, reduced):
    if moved and reduced:
        view.player.fail(f"{what} passed through places in between despite reduced motion")
    if not moved and not reduced:
        view.player.fail(f"{what} jumped instead of moving")


def popup_top(view):
    """Where the popup window is, or None without one. Only for a view with no video on screen."""
    shown = [box for box, mapped in map(view.geometry, view.children(view.window)) if mapped]
    return shown[-1][1] if shown else None


def frame(view):
    """The video's frame, which includes the mini header once it has landed."""
    return view.geometry(view.kept[0])[0]


def in_flight(view):
    return MINI[2] + 2 < frame(view)[2] < WATCH[2] - 2


def settled_watch(view, what, rect):
    return view.settled("watch", what, lambda s: near(s[3:7], rect, 2), loads=1)


def settled_mini(view, what):
    return view.settled("mini", what, lambda s: near(s[3:7], MINI, 2), loads=1)


def popup_checks(view, reduced):
    player = view.player

    def top():
        return popup_top(view)

    view.key("a")
    entered = watched(view, top, POPUP_SPAN)
    view.expect_status("the service picker", dialog=1)
    rest = top()
    if rest is None:
        player.fail("the service picker has no popup window")
    expect_motion(view, "the popup's entrance", any(y not in (None, rest) for y in entered), reduced)

    view.key("Escape")
    left = watched(view, top, POPUP_SPAN)
    view.expect_status("Escape to close the picker", dialog=0)
    player.wait_for("the popup window to go", lambda: top() is None)
    expect_motion(view, "the popup's exit", any(y not in (None, rest) for y in left), reduced)

    view.key("a")
    player.wait_for("the picker to come back to its place", lambda: top() == rest)
    view.key("Escape")
    if not reduced:
        caught(view, lambda: top() not in (None, rest), "the popup's exit")
    view.key("a")
    view.expect_status("the picker to reopen during its exit", dialog=1)
    player.wait_for("the reopened picker to settle", lambda: top() == rest)
    # Longer than the exit, which must not go on to remove the reopened picker.
    player.sleep(POPUP_SPAN)
    if top() != rest:
        player.fail("the interrupted exit moved or removed the reopened picker")
    view.key("Escape")
    view.expect_status("the reopened picker to close", dialog=0)
    player.wait_for("the popup window to go again", lambda: top() is None)


def guide_checks(view, reduced):
    for what, rect in (("the guide folding", FOLDED), ("the guide unfolding", WATCH)):
        view.click(*MENU)
        seen = watched(view, lambda: frame(view), GUIDE_SPAN)
        settled_watch(view, f"{what} to settle", rect)
        between = any(FOLDED[0] + 2 < box[0] < WATCH[0] - 2 for box in seen)
        expect_motion(view, what, between, reduced)


def dock_checks(view, reduced):
    view.key("i")
    seen = watched(view, lambda: frame(view), FLIGHT_SPAN)
    settled_mini(view, "the video to dock")
    between = any(MINI[2] + 2 < box[2] < WATCH[2] - 2 for box in seen)
    expect_motion(view, "docking the video", between, reduced)

    view.key("i")
    if not reduced:
        caught(view, lambda: in_flight(view), "expanding the video")
    view.key("i")
    settled_mini(view, "the reversed flight to dock again")
    # Longer than a flight, so the abandoned one cannot still land.
    view.player.sleep(FLIGHT_SPAN)
    settled_mini(view, "the video to stay docked")
    view.key("i")
    settled_watch(view, "the video to expand", WATCH)


def theater_checks(view):
    view.click(*theater_button(WATCH_STRIP, 60))
    settled_watch(view, "the theater button to widen the video", THEATER)
    view.key("t")
    settled_watch(view, "t to leave theater mode", WATCH)
    view.key("t")
    settled_watch(view, "t to enter theater mode", THEATER)
    view.click(*theater_button(THEATER_STRIP, 60))
    settled_watch(view, "the theater button to narrow the video", WATCH)


def strip_checks(view):
    player = view.player

    def becomes(name, value):
        player.wait_for(f"{name}={value}", lambda: player.get(name) is value)

    view.click(*PLAY)
    becomes("pause", False)
    view.click(*PLAY)
    becomes("pause", True)
    view.click(*MUTE)
    becomes("mute", False)
    view.click(*MUTE)
    becomes("mute", True)
    view.press(*VOLUME_FROM)
    view.drag(*VOLUME_TO)
    view.release(*VOLUME_TO)
    player.wait_for("the volume drag to apply",
                    lambda: abs((player.get("volume") or 0) - VOLUME) <= 2)
    view.press(*SEEK_FROM)
    view.drag(*SEEK_TO)
    view.release(*SEEK_TO)
    player.wait_for("the seek drag to apply", lambda: abs(player.position() - SEEK_S) < 0.5)


def rest_check(view):
    """Fails if the paused watch page never stops redrawing."""
    player = view.player
    view.send(MOTION, *AWAY)

    def reading():
        return view.state(), overlay_status(player)[1]

    limit = time.monotonic() + REST_LIMIT
    last, since = reading(), time.monotonic()
    while time.monotonic() - since < QUIET:
        if time.monotonic() > limit:
            player.fail(f"the paused watch page kept redrawing: {last}")
        player.sleep(0.05)
        if (now := reading()) != last:
            last, since = now, time.monotonic()


def resize_check(view, reduced):
    view.key("i")
    if not reduced:
        caught(view, lambda: in_flight(view), "docking before the resize")
    bench.swaymsg(f"[con_id={view.view['id']}] floating enable, "
                  f"resize set width {RESIZED[0]} px height {RESIZED[1]} px")
    view.surface(RESIZED)

    def landed(state):
        inside = state.x >= 0 and state.y >= 0
        inside = inside and state.x + state.w <= RESIZED[0] and state.y + state.h <= RESIZED[1]
        return inside and (state.w, state.h) == MINI[2:]

    view.settled("mini", "the resized window to land the video inside it", landed, loads=1)


def motion_case(view, reduced):
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0, dialog=0)
    popup_checks(view, reduced)

    view.search("local")
    view.results("three guest results", 3)
    view.click(CARD_X[0], CARD_Y)
    view.playing(1)
    settled_watch(view, "the watch view to settle", WATCH)
    view.check_output()
    entry = view.entry()
    view.key("k")
    view.player.wait_for("pause", lambda: view.player.get("pause") is True)

    guide_checks(view, reduced)
    dock_checks(view, reduced)
    theater_checks(view)
    strip_checks(view)
    rest_check(view)
    resize_check(view, reduced)
    if view.entry() != entry:
        view.player.fail("moving the video around loaded its file again")


def motion_smoke(executable: str) -> dict:
    """Runs the normal then the reduced case; raises BenchError on the first failed check."""
    private_session()
    limit = time.monotonic() + TOTAL_CAP
    cases = {}
    # A new player also gets the full-size window back after the previous case resized its own.
    for name, reduced in (("normal", False), ("reduced", True)):
        started = time.monotonic()
        with case_home(f"motion-{name}") as home, motion_setting(reduced):
            with provider_player(executable, mocks(home), limit=limit) as view:
                motion_case(view, reduced)
                view.quit()
        cleanup = time.monotonic() + 1
        while helpers_alive():
            if time.monotonic() > cleanup:
                raise BenchError(f"motion {name}: helpers outlived the session")
            time.sleep(0.05)
        cases[name] = {"seconds": round(time.monotonic() - started, 1)}
    return {"arm": "providers", "size": "{}x{}".format(*SIZE), "tools": "mock", "cases": cases}
