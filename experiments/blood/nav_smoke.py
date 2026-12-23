"""Drives the offline demo's navigation, popups and queue with X11 events on the private Sway.

The launcher's working directory holds offline/, and one player runs every workflow.
"""

import re
from collections import namedtuple
from pathlib import Path

from bench import BenchError, Player, private_session, screenshot
from demo_smoke import FIRST_CARD, SIZE, Demo, x_display
from smoke import KEY_DOWN, KEY_UP, changed

SHIFT, CONTROL, ALT = 1, 4, 8
SYMBOLS = {"Return": 0xFF0D, "Escape": 0xFF1B, "Delete": 0xFFFF, "Left": 0xFF51}
HOME_RAIL, QUEUE_BUTTON = (60, 128), (1165, 28)
SECOND_RAISE = (1212, 171)
# Pages other than Home push the grid down under their heading.
HEADING = 32

Nav = namedtuple("Nav", "mode page panel draft queued first sidebar compact loop")
NAV = re.compile(r"(yt|tw):([a-z]+):(closed|search|palette|queue|settings|themes)"
                 r":(\d+):(\d+):(-?\d+):([012]):([01]):([01])")


def parse_nav(value):
    """The published navigation status, else None."""
    found = NAV.fullmatch(value) if isinstance(value, str) else None
    return Nav(*found.groups()[:3], *map(int, found.groups()[3:])) if found else None


def queue_at(position, top=0):
    """The centre of the queue button on a grid card, by its place in the three-column page."""
    row, column = divmod(position, 3)
    return 256 + column * 338 + 322 - 20, 80 + row * 293 + top + 20


def popup_box(demo):
    """(x, y, width, height) of the one popup stacked above the video frame, else None."""
    # XQueryTree lists children bottom to top.
    kids = demo.children(demo.window)
    above = kids[kids.index(demo.kept[0]) + 1:] if demo.kept[0] in kids else []
    shown = [box for box, visible in map(demo.geometry, above) if visible]
    return shown[0] if len(shown) == 1 else None


def nav_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    _, output_name = private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("nav-smoke needs a new, empty directory so nothing gets overwritten")
    images = []
    with x_display() as (x11, display), Player("demo", executable) as player:
        demo = Demo(player, x11, display)
        demo.surface(SIZE)

        def shot(name):
            # State is published at submission, a little before the screen shows it.
            player.sleep(0.2)
            if name not in images:
                images.append(name)
            return screenshot(output_name, output / name, demo.view)

        def key(name, state=0, quits=False):
            if len(name) == 1 and name.isupper():
                state |= SHIFT
            code = x11.XKeysymToKeycode(display, SYMBOLS.get(name) or ord(name.lower()))
            if not code:
                player.fail(f"the private X keymap has no {name!r} key")
            demo.send(KEY_DOWN, detail=code, state=state)
            if not quits:
                demo.send(KEY_UP, detail=code, state=state)

        def type_text(text):
            for character in text:
                key(character)

        def expect_nav(what, **wanted):
            seen = [None]

            def check():
                seen[0] = player.get("user-data/blood-nav")
                found = parse_nav(seen[0])
                if found and all(getattr(found, k) == v for k, v in wanted.items()):
                    return found

            try:
                return player.wait_for(what, check)
            except BenchError as error:
                raise BenchError(f"{error}\nlast navigation status: {seen[0]!r}") from None

        def opened(panel, **wanted):
            expect_nav(f"the {panel} popup", panel=panel, **wanted)
            return player.wait_for(f"the {panel} popup above the video", lambda: popup_box(demo))

        def closed(**wanted):
            expect_nav("the popup to close", panel="closed", draft=0, **wanted)
            player.wait_for("the popup window to go", lambda: demo.windows() == demo.kept)

        def command(text):
            key("k", CONTROL)
            opened("palette")
            type_text(text)
            expect_nav(f"the {text!r} draft", draft=len(text))
            key("Return")

        def playing(item, loads):
            demo.expect(f"clip {item} as load {loads}", item=item, loads=loads)
            player.wait_for(f"mpv to open clip {item}",
                            lambda: str(player.get("path")).endswith(f"scene-{item}.mp4"))
            player.wait_playing()
            demo.evidence(item)

        demo.expect("the offline collection", view="browse", item=-1, loads=0)
        expect_nav("the initial status", mode="yt", page="home", panel="closed", draft=0, queued=0,
                   first=-1, sidebar=0, compact=0, loop=0)
        shot("home.png")
        demo.click(*FIRST_CARD)
        demo.settled("watch", item=0, loads=1)
        playing(0, 1)
        entry, labels = demo.entry(), demo.decoder_labels()
        key("i")
        demo.settled("mini", item=0, loads=1)

        key("/")
        opened("search")
        type_text("space")
        expect_nav("the search draft", draft=5)
        shot("search.png")
        key("Return")
        closed(page="search")
        demo.settled("mini", "the video to stay docked on the results", item=0, loads=1)
        demo.click(*queue_at(0, HEADING))
        expect_nav("the first result to queue", queued=1, first=1)
        demo.click(*queue_at(1, HEADING))
        expect_nav("the second result to queue", queued=2, first=1)
        shot("results.png")
        if demo.entry() != entry or demo.decoder_labels() != labels or demo.state().loads != 1:
            player.fail("searching or queueing restarted playback")

        key("N")
        expect_nav("Shift+N to take the queue head", queued=1, first=5)
        demo.settled("mini", "Shift+N to keep the video docked", item=1, loads=2)
        playing(1, 2)
        entry = demo.entry()
        position = player.position()
        key("i")
        watch = demo.settled("watch", item=1, loads=2)
        player.wait_for("the restored clip to advance", lambda: player.position() > position + 0.15)
        if demo.entry() != entry:
            player.fail("restoring the mini player loaded the clip again")

        key("k", CONTROL)
        box = opened("palette")
        x, y, width, height = box
        if x < 0 or y < 0 or x + width > SIZE[0] or y + height > SIZE[1]:
            player.fail(f"the palette {box} leaves the window")
        overlap = (max(x, watch.x), max(y, watch.y),
                   min(x + width, watch.x + watch.w), min(y + height, watch.y + watch.h))
        if overlap[2] - overlap[0] < 100 or overlap[3] - overlap[1] < 100:
            player.fail(f"the palette {box} does not cover the video, so stacking is unchecked")
        # Saved before anything is typed, so the picture shows the ordinary palette.
        first = shot("palette.png")
        position = player.position()
        player.wait_for("the video to advance under the palette",
                        lambda: player.position() > position + 0.15)
        if changed(first, shot("palette.png"), overlap):
            player.fail("the video shows through the palette; see palette.png")
        # Each of these is a player shortcut outside a text field.
        type_text("qki mN")
        expect_nav("typed shortcuts to stay in the palette", panel="palette", draft=6, queued=1)
        if player.get("pause") is not False or player.get("mute") is not True:
            player.fail("typing in the palette paused or unmuted the video")
        if demo.state()[:2] != ("watch", 1) or demo.state().loads != 2:
            player.fail("typing in the palette changed the view or the clip")
        key("Escape")
        closed(queued=1)
        demo.settled("watch", "Escape to close only the palette", item=1, loads=2)

        key("k", CONTROL)
        x, y, width, height = opened("palette")
        if x <= HOME_RAIL[0] < x + width and y <= HOME_RAIL[1] < y + height:
            player.fail("the palette covers Home, so an outside click is unchecked")
        demo.click(*HOME_RAIL)
        closed(page="search")
        player.sleep(0.2)
        expect_nav("an outside click to activate nothing", page="search", panel="closed")
        demo.settled("watch", "an outside click to leave the view alone", item=1, loads=2)

        key("Left", ALT)
        demo.settled("mini", "Alt+Left to dock the video", item=1, loads=2)
        demo.click(*HOME_RAIL)
        expect_nav("Home from the rail", page="home")
        demo.click(*queue_at(2))
        expect_nav("a third clip to queue", queued=2, first=5)
        demo.click(*queue_at(3))
        expect_nav("a fourth clip to queue", queued=3, first=5)
        demo.click(*QUEUE_BUTTON)
        opened("queue")
        shot("queue.png")
        # The second row's move-up button: clips 5, 2, 3 become 2, 5, 3 and then 5, 2, 3 again.
        for head in (2, 5):
            demo.click(*SECOND_RAISE)
            expect_nav("move up to reorder the queue", panel="queue", queued=3, first=head)
        # The highlight went up with clip 5, so Delete leaves 2, 3.
        key("Delete")
        expect_nav("Delete to remove the selected clip", panel="queue", queued=2, first=2)
        key("Return")
        closed(queued=1, first=3)
        playing(2, 3)

        player.command("seek", 14.6, "absolute+exact")
        playing(3, 4)
        expect_nav("the end of the file to take the queue head", queued=0, first=-1)
        player.sleep(0.5)
        if (demo.state().item, demo.state().loads) != (3, 4):
            player.fail("one end of file advanced more than once")

        demo.click(*HOME_RAIL)
        demo.settled("mini", item=3, loads=4)
        command("loop")
        closed(loop=1)
        player.wait_for("an empty queue to loop the clip", lambda: player.get("loop-file") == "inf")
        demo.click(*queue_at(1))
        expect_nav("a clip to queue while looping", queued=1, first=1)
        player.wait_for("a queued clip to end the loop", lambda: player.get("loop-file") != "inf")

        command("settings")
        opened("settings")
        shot("settings.png")
        key("Escape")
        closed()
        for sidebar in (2, 0):
            key("b", CONTROL)
            expect_nav("Ctrl+B to toggle the sidebar", sidebar=sidebar)
        command("twitch")
        closed(mode="tw")
        demo.settled("mini", "the video to survive the mode switch", item=3, loads=4)
        shot("twitch.png")
        key("q", quits=True)
        player.wait_exit()
    passed = ("watch mini search enqueue next-docked restore same-entry text-isolation popup-stacking "
              "escape outside-click back queue-reorder queue-remove queue-play end-of-file-once queue-over-loop "
              "settings sidebar twitch quit")
    return {"arm": "demo", "size": "{}x{}".format(*SIZE), "passed": passed.split(), "images": images}