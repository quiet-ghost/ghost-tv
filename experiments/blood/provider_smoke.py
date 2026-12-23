"""Drives the provider mode against local mock tools with X11 events on the private Sway.

No case can reach a network, bus or keyring: every tool command is a mock run by the system Python,
and the browser, clipboard and saved preference are stand-ins that keep only counts and bits.
For one-off screenshots, use `provider_player` with `mocks(Path.cwd())` inside the private session,
from a fresh `case_home`, and call `shot(path)` on what it yields.
"""

import contextlib
import os
import re
import time
from collections import namedtuple
from dataclasses import replace
from pathlib import Path

from bench import BenchError, Player, brightness, overlay_status, private_session, screenshot
from demo_smoke import (SIZE, THEATER, WATCH, WATCH_STRIP, Demo, box, near, picture, theater_button,
                        x_display)
from nav_smoke import parse_nav
from provider_fake import fake_tools
from provider_session import provider_session
from smoke import KEY_DOWN, KEY_UP, changed

# Below the launcher's 55 s, so a slow case fails with a message before the alarm cuts it off.
TOTAL_CAP = 52
SHIFT, CONTROL = 1, 4
SYMBOLS = {"Return": 0xFF0D, "Escape": 0xFF1B, "Down": 0xFF54}
TWITCH_TAB = (160, 86)
# First grid row below a page heading (Search and Following): card centres and queue buttons.
CARD_X, CARD_Y = (417, 755, 1093), 202
QUEUE_X, QUEUE_Y = (558, 896, 1234), 132
MINI = (904, 501, 360, 203)

Status = namedtuple("Status", "phase cards art pending search play dialog signed")
STATUS = re.compile(r"([0-7]):(\d+):(\d+):(-1|\d+):(\d+):(\d+):([0-5]):([01])")

ROLES = ("worker", "resolver", "fetcher", "twitch", "streamlink")
PYTHON = ("/usr/bin/python3", "-I", "-B", "-c")
HELPERS = {"python3", "ffmpeg", "curl"}
# Records that a helper ran, never what it was asked.
SPY = ("import os,sys;f=os.open(sys.argv[1],os.O_WRONLY|os.O_APPEND|os.O_CREAT,0o600);"
       "os.write(f,(sys.argv[2]+chr(10)).encode());os.close(f);os.execv(sys.argv[3],sys.argv[3:])")
FAIL_ONCE = ("import os,sys;first=not os.path.exists(sys.argv[1]);open(sys.argv[1],'a').close();"
             "sys.exit(1) if first else os.execv(sys.argv[2],sys.argv[2:])")
# The first sign-in waits for an approval that never comes; later calls reach the real stand-in.
HOLD_ONCE = ("import json,os,sys,time;first=not os.path.exists(sys.argv[1]);open(sys.argv[1],'a').close();"
             "first or os.execv(sys.argv[2],sys.argv[2:]);sys.stdin.readline();"
             "print(json.dumps({'state':'device','code':'HELD-CODE'}),flush=True);time.sleep(10)")
# No saved sign-in to restore, and a locked vault for a new one.
NO_CREDENTIALS = ("import json,sys;op=json.loads(sys.stdin.readline())['op'];print(json.dumps("
                  "{'state':'signedout'} if op=='following' else {'state':'error','code':'vault'}))")
# Fixture metadata and thumbnail hosts, none of which belongs in the player's messages.
PRIVATE_TEXT = ("Local orbit", "Local forest", "Local coast", "localone", "localtwo", "ytimg", "jtvnw")


def mocks(home: Path):
    """The fake tools, refused unless every command is a local mock without account access."""
    tools = fake_tools(home)
    commands = [getattr(tools, role) for role in ROLES]
    if tools.vault_bus or tools.client_id or any(c and c[0] != PYTHON[0] for c in commands):
        raise BenchError("fake_tools returned something other than local mocks; nothing was started")
    return tools


def spied(tools, log):
    commands = {role: (*PYTHON, SPY, str(log), role, *cmd) for role in ROLES if (cmd := getattr(tools, role))}
    return replace(tools, **commands)


def helpers_alive():
    """Mock helpers still below this process, zombies included."""
    found, pending = [], [os.getpid()]
    while pending:
        for listing in Path(f"/proc/{pending.pop()}/task").glob("*/children"):
            try:
                children = [int(child) for child in listing.read_text().split()]
            except OSError:
                continue
            for child in children:
                pending.append(child)
                with contextlib.suppress(OSError):
                    name = Path(f"/proc/{child}/comm").read_text().strip()
                    if name in HELPERS:
                        found.append(name)
    return found


class StandIns:
    """The session's browser, clipboard and theater preference; codes are never kept."""

    def __init__(self, theater=False):
        self.theater, self.saved = theater, []
        self.opened = self.copied = 0

    async def activate(self, _code):
        self.opened += 1
        return True

    async def mock_copy(self, _code):
        self.copied += 1
        return True

    def load(self):
        return self.theater

    def save(self, enabled):
        self.saved.append(enabled)
        return True


class ProviderPlayer(Demo):
    """One provider player: its published states, the input sent to it and the helpers it caused."""

    def __init__(self, player, x11, display, output_name, log):
        super().__init__(player, x11, display)
        self.output_name, self.log = output_name, log

    def status(self):
        value = self.player.get("user-data/blood-provider")
        found = STATUS.fullmatch(value) if isinstance(value, str) else None
        return Status(*map(int, found.groups())) if found else None

    def expect_status(self, what, ready=lambda status: True, timeout=4.0, **wanted):
        seen = [None]

        def check():
            status = seen[0] = self.status()
            if status and all(getattr(status, k) == v for k, v in wanted.items()) and ready(status):
                return status

        try:
            return self.player.wait_for(what, check, timeout)
        except BenchError as error:
            raise BenchError(f"{error}\nlast provider status: {seen[0]}") from None

    def nav(self, what, **wanted):
        def check():
            found = parse_nav(self.player.get("user-data/blood-nav"))
            if found and all(getattr(found, k) == v for k, v in wanted.items()):
                return found

        return self.player.wait_for(what, check)

    def key(self, name, state=0, quits=False):
        if len(name) == 1 and name.isupper():
            state |= SHIFT
        code = self.x11.XKeysymToKeycode(self.display, SYMBOLS.get(name) or ord(name.lower()))
        if not code:
            self.player.fail(f"the private X keymap has no {name!r} key")
        self.send(KEY_DOWN, detail=code, state=state)
        if not quits:
            self.send(KEY_UP, detail=code, state=state)

    def draft(self, text):
        """Types into the search popup without submitting."""
        self.key("/")
        self.nav("the search popup", panel="search")
        self.key("a", CONTROL)
        for character in text:
            self.key(character)
        self.nav("the typed query", draft=len(text))

    def search(self, text):
        self.draft(text)
        self.key("Return")
        self.nav("the search to be submitted", panel="closed")

    def results(self, what, cards, newer_than=0):
        return self.expect_status(what, lambda s: s.search > newer_than and s.art >= cards, 6,
                                  phase=2, cards=cards)

    def hold(self, what, seconds, **wanted):
        """Fails if a late reply changes the status."""
        limit = time.monotonic() + seconds
        while time.monotonic() < limit:
            status = self.status()
            if not status or any(getattr(status, k) != v for k, v in wanted.items()):
                self.player.fail(f"{what}: the status became {status}")
            self.player.sleep(0.1)

    def calls(self):
        return self.log.read_text().split() if self.log and self.log.exists() else []

    def idle(self, loads):
        self.expect("nothing to be playing", view="browse", item=-1, loads=loads)
        self.player.wait_for("mpv to be idle", lambda: self.player.get("idle-active") is True)

    def playing(self, loads, previous=0):
        """Waits for the play request after ticket `previous` to start as file number `loads`."""
        status = self.expect_status("the selected video", lambda s: s.play > previous, 7, pending=-1)
        self.player.wait_for("the file to start", lambda: (s := self.state()) and s.loads == loads, 7)
        self.player.wait_for(
            "playback to start",
            lambda: self.player.get("core-idle") is False and self.player.position() > 0, 7)
        return status

    def check_output(self):
        wanted = {"current-vo": "gpu", "current-gpu-context": "x11egl", "current-ao": "null", "mute": True}
        wrong = [name for name, value in wanted.items() if self.player.get(name) != value]
        if not isinstance(self.player.get("hwdec-current"), str):
            wrong.append("hwdec-current")
        if wrong:
            self.player.fail(f"the provider player is not running the checked setup: {', '.join(wrong)}")

    def progress(self, seconds=1.0):
        """Media time and frame drops over a steady stretch."""
        names = {"dropped": "frame-drop-count", "decoder_dropped": "decoder-frame-drop-count"}
        before = {key: self.player.get(name) for key, name in names.items()}
        start = self.player.position()
        self.player.sleep(seconds)
        advanced = self.player.position() - start
        if advanced < seconds / 2:
            self.player.fail(f"playback stalled: {advanced:.2f} s of video in {seconds} s")
        drops = {}
        for key, name in names.items():
            after = self.player.get(name)
            if before[key] is None or after is None:
                self.player.fail(f"mpv reports no {name}")
            drops[key] = after - before[key]
        return {"media_s": round(advanced, 2), **drops}

    def shot(self, path):
        # State is published at submission, a little before the screen shows it.
        self.player.sleep(0.25)
        # The sign-in dialog can hold an activation code.
        if (status := self.status()) and status.dialog == 3:
            self.player.fail("refusing to capture the sign-in dialog")
        return screenshot(self.output_name, path, self.view)

    def quit(self):
        self.key("q", quits=True)
        self.player.wait_exit()
        messages = self.player.stderr()
        if any(text in messages for text in PRIVATE_TEXT):
            raise BenchError("the player's messages carry provider metadata or addresses")


@contextlib.contextmanager
def provider_player(executable: str, tools, log: Path | None = None, limit: float | None = None, *,
                    activate=None, mock_copy=None, theater=None):
    """A provider player over a session in the working directory; `limit` is a monotonic deadline.

    The keyword arguments go to the session as they are; left out, it has no browser, clipboard or
    saved preference.
    """
    _, output_name = private_session()
    session = provider_session(Path.cwd(), tools, activate=activate, mock_copy=mock_copy, theater=theater)
    with (
        session as child,
        x_display() as (x11, display),
        Player("demo", executable, provider_fd=child) as player,
    ):
        if limit is not None:
            player.deadline = min(player.deadline, limit)
        view = ProviderPlayer(player, x11, display, output_name, log)
        view.surface(SIZE)
        yield view


@contextlib.contextmanager
def case_home(name):
    """A private home per case, so no case sees another's media, markers or helper log."""
    home = Path.cwd() / name
    home.mkdir(mode=0o700)
    (home / "offline").mkdir(mode=0o700)
    (home / "fixture.mp4").symlink_to(Path("fixture.mp4").resolve())
    for source in Path("offline").iterdir():
        (home / "offline" / source.name).symlink_to(source.resolve())
    previous = os.environ.get("HOME")
    os.environ["HOME"] = str(home)
    try:
        with contextlib.chdir(home):
            yield home
    finally:
        if previous is None:
            del os.environ["HOME"]
        else:
            os.environ["HOME"] = previous


def media_left():
    return [*Path("media").glob("*.bgra"), *Path("media").glob("play-*.mp4")]


def twitch_case(view, shot, host):
    player = view.player
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0, dialog=0)
    view.idle(0)
    player.sleep(0.4)
    if view.calls():
        player.fail("a helper ran before any action")
    shot("signed-out.png")
    view.key("a")
    view.expect_status("the service picker", dialog=1)
    shot("connect-picker.png")
    view.key("Down")
    view.key("Return")
    view.expect_status("the Twitch sign-in methods", dialog=2)
    shot("twitch-methods.png")
    if view.calls():
        player.fail("choosing a service ran a helper before a sign-in method was chosen")
    # No picture until the dialog closes: it shows the activation code meanwhile.
    view.key("Return")
    view.expect_status("the activation code", timeout=6, phase=7, dialog=3, signed=0)
    player.wait_for("the browser to be asked for", lambda: host.opened == 1)
    # Cancel is selected first, then Copy code and Open again.
    view.key("Down")
    view.key("Return")
    player.wait_for("the code to be copied", lambda: host.copied == 1)
    view.key("Down")
    view.key("Return")
    player.wait_for("the browser to be asked for again", lambda: host.opened == 2)
    view.key("Escape")
    view.expect_status("Escape to cancel the sign-in", dialog=0, signed=0)
    player.wait_for("the waiting helper to be reaped", lambda: "python3" not in helpers_alive())

    view.key("a")
    view.expect_status("the service picker again", dialog=1)
    view.key("Down")
    view.key("Return")
    view.expect_status("the sign-in methods again", dialog=2)
    view.key("Return")
    view.expect_status("the mock sign-in to load Following", lambda s: s.cards >= 6 and s.art >= s.cards,
                       6, phase=2, signed=1, dialog=0)
    player.wait_for("the new code to open the browser", lambda: host.opened == 3)
    view.nav("the Twitch side", mode="tw")
    view.idle(0)
    if "streamlink" in view.calls():
        player.fail("signing in started a stream")
    shot("twitch-following.png")
    if (host.opened, host.copied) != (3, 1):
        player.fail(f"the browser was asked for {host.opened} times and the code copied {host.copied}")

    view.key("a")
    view.expect_status("the account menu", dialog=4)
    shot("account-menu.png")
    view.key("Escape")
    view.expect_status("the account menu to close", dialog=0)
    for queued, x in enumerate(QUEUE_X[1:], 1):
        view.click(x, QUEUE_Y)
        view.nav("a stream to be queued", queued=queued)
    view.idle(0)
    shot("twitch-queued.png")

    view.click(CARD_X[0], CARD_Y)
    view.playing(1)
    watch = view.settled("watch", loads=1)
    if not near(watch[3:7], WATCH, 2):
        player.fail(f"the watch video is at {box(watch)}, not {WATCH}")
    if not str(player.get("path")).startswith("fdclose://"):
        player.fail("the live stream did not arrive through an inherited pipe")
    if "ffmpeg" not in helpers_alive():
        player.fail("the mock relay is not running, so its cleanup cannot be checked")
    view.check_output()
    entry = view.entry()
    first = shot("twitch-watch.png")
    steady = view.progress()
    moving = shot("twitch-watch.png")
    if brightness(moving.crop(box(watch))) < 30 or not changed(first, moving, picture(watch)):
        player.fail("the live picture is black or not moving; see twitch-watch.png")

    view.click(*theater_button(WATCH_STRIP, 40))
    view.settled("watch", "the theater button to widen the stream",
                 lambda s: near(s[3:7], THEATER, 2), item=watch.item, loads=1)
    view.progress(0.5)
    if view.entry() != entry or overlay_status(player)[0]:
        player.fail("theater mode reopened the live stream or showed full screen controls")
    shot("twitch-theater.png")
    view.key("T")
    view.settled("watch", "T to leave theater mode", lambda s: box(s) == box(watch),
                 item=watch.item, loads=1)
    if view.entry() != entry or overlay_status(player)[0]:
        player.fail("leaving theater mode reopened the live stream or showed full screen controls")
    player.wait_for("both theater changes to be saved", lambda: host.saved == [True, False])

    view.key("i")
    mini = view.settled("mini", item=watch.item, loads=1)
    if not near(mini[3:7], MINI, 2):
        player.fail(f"the mini video is at {box(mini)}, not {MINI}")
    view.progress(0.5)
    if view.entry() != entry:
        player.fail("minimizing reopened the live stream")
    shot("twitch-mini.png")

    view.key("a")
    view.expect_status("the account menu over the mini player", dialog=4)
    for _ in range(3):
        view.key("Down")
    view.key("Return")
    view.expect_status("sign out to clear the account", timeout=5,
                       phase=6, cards=0, signed=0, dialog=0, pending=-1)
    view.nav("the queue to be cleared", queued=0)
    view.idle(1)
    player.wait_for("the relay to be reaped", lambda: "ffmpeg" not in helpers_alive())
    player.wait_for("account media to be purged", lambda: not media_left())
    return {"live": steady}


def youtube_case(view, shot, host):
    player = view.player
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0)
    view.draft("local")
    player.sleep(0.4)
    if view.calls():
        player.fail("typing reached a tool before the search was submitted")
    view.key("Return")
    view.results("three results", 3)
    view.nav("the results page", page="search", panel="closed")
    view.idle(0)
    shot("youtube-results.png")

    view.search("slow")
    slow = view.expect_status("a slow search to be pending", phase=1)
    view.search("other")
    other = view.results("the newer search to win", 2, slow.search)
    view.hold("a superseded search replied", 0.6, phase=2, cards=2, search=other.search)
    view.search("slow")
    view.expect_status("another slow search", phase=1)
    view.key("Escape")
    cancelled = view.expect_status("Escape to cancel the search", lambda s: s.phase != 1)
    view.hold("a cancelled search replied", 0.5, phase=cancelled.phase, cards=cancelled.cards)

    view.search("local")
    view.results("the results again", 3, cancelled.search)
    view.idle(0)
    view.click(CARD_X[0], CARD_Y)
    first = view.playing(1)
    # The saved preference opens the first video wide.
    watch = view.settled("watch", "the saved theater mode to apply",
                         lambda s: near(s[3:7], THEATER, 2), loads=1)
    if Path(str(player.get("path"))).name != f"play-{first.play}.mp4":
        player.fail("the video is not the file of its own request")
    view.check_output()
    entry = view.entry()
    if host.saved:
        player.fail("applying the saved theater mode saved it again")
    view.key("t")
    view.settled("watch", "t to leave theater mode", lambda s: near(s[3:7], WATCH, 2),
                 item=watch.item, loads=1)
    player.wait_for("the theater change to be saved", lambda: host.saved == [False])
    steady = view.progress()
    if view.entry() != entry:
        player.fail("leaving theater mode reloaded the video")
    shot("youtube-watch.png")

    view.search("local")
    view.settled("mini", "the video to dock over the results", item=watch.item, loads=1)
    view.results("results beside the docked video", 3, first.search)
    view.click(QUEUE_X[1], QUEUE_Y)
    view.nav("a result to be queued", queued=1)
    if view.entry() != entry:
        player.fail("searching or queueing restarted playback")
    shot("youtube-queued.png")
    view.key("N")
    second = view.playing(2, first.play)
    view.nav("the queue head to be taken", queued=0)
    view.settled("mini", "the next video to stay docked", loads=2)
    if view.entry() == entry or Path(str(player.get("path"))).name != f"play-{second.play}.mp4":
        player.fail("Next did not load the queued video")
    shot("youtube-dock.png")

    entry = view.entry()
    view.search("unplayable")
    view.expect_status("the unplayable result", lambda s: s.cards >= 1 and s.search > second.search,
                       6, phase=2)
    view.click(CARD_X[0], CARD_Y)
    view.expect_status("the refusal to be reported", timeout=6, phase=5, pending=-1)
    if view.entry() != entry or view.state().loads != 2:
        player.fail("a refused video replaced the one playing")
    view.progress(0.5)

    view.click(*TWITCH_TAB)
    view.expect_status("the service switch to drop YouTube", phase=6, cards=0, signed=0, pending=-1)
    view.nav("the Twitch side", mode="tw", queued=0)
    view.idle(2)
    player.wait_for("the other service's media to be purged", lambda: not media_left())
    player.sleep(0.4)
    if {"twitch", "streamlink"} & set(view.calls()):
        player.fail("switching services ran a Twitch helper by itself")
    # A t typed into a search is text, not a change of view.
    if host.saved != [False]:
        player.fail("typing changed the saved theater mode")
    return {"file": steady}


def fault_case(view, shot, host):
    player = view.player
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0)
    view.search("local")
    failed = view.expect_status("the failed search", timeout=6, phase=5, cards=0)
    shot("youtube-failed.png")
    player.sleep(0.4)
    if view.calls().count("worker") != 1:
        player.fail("a failed search was retried by itself")
    view.key("r")
    view.results("the manual retry", 3, failed.search)

    view.click(CARD_X[0], CARD_Y)
    view.expect_status("the missing resolver to be reported", phase=5, pending=-1)
    view.idle(0)
    shot("missing-tool.png")

    view.click(*TWITCH_TAB)
    view.expect_status("signed-out Twitch", phase=6, cards=0, signed=0)
    if "twitch" in view.calls():
        player.fail("switching to Twitch looked for a saved sign-in")

    def choose(method):
        view.key("a")
        view.expect_status("the service picker", dialog=1)
        view.key("Down")
        view.key("Return")
        view.expect_status("the sign-in methods", dialog=2)
        for _ in range(method):
            view.key("Down")
        view.key("Return")

    def close():
        # Escape may step back through the dialog before leaving it.
        for _ in range(3):
            if not view.status().dialog:
                break
            view.key("Escape")
            player.sleep(0.2)
        view.expect_status("the dialog to close", dialog=0)

    choose(1)
    # Signed out is also the state before the request, so wait for the helper too.
    view.expect_status("the absent saved sign-in",
                       lambda s: view.calls().count("twitch") == 1 and s.phase in (5, 6),
                       6, cards=0, signed=0)
    close()
    choose(0)
    view.expect_status("the locked vault to be reported", lambda s: view.calls().count("twitch") == 2,
                       6, phase=5, cards=0, signed=0, dialog=3)
    view.key("Return")
    view.expect_status("the way back to the sign-in methods", dialog=2)
    player.sleep(0.4)
    if view.calls().count("twitch") != 2:
        player.fail("a failed sign-in was retried by itself")
    close()
    view.idle(0)
    if host.opened or host.copied or host.saved:
        player.fail("a failed sign-in reached the browser, clipboard or saved preference")
    return {}


def held(tools, home):
    return replace(tools, twitch=(*PYTHON, HOLD_ONCE, str(home / "held-once"), *tools.twitch))


def faulty(tools, home):
    return replace(
        tools,
        worker=(*PYTHON, FAIL_ONCE, str(home / "failed-once"), *tools.worker),
        resolver=(),
        twitch=(*PYTHON, NO_CREDENTIALS),
    )


# Name, checks, changes to the mock tools and the saved theater mode.
CASES = (("twitch", twitch_case, held, False), ("youtube", youtube_case, None, True),
         ("faults", fault_case, faulty, False))


def provider_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("provider-smoke needs a new, empty directory so nothing gets overwritten")
    limit = time.monotonic() + TOTAL_CAP
    images, cases = [], {}
    for name, run, adjust, theater in CASES:
        started = time.monotonic()
        with case_home(name) as home:
            tools = mocks(home)
            if adjust:
                tools = adjust(tools, home)
            log = home / "helpers.log"
            host = StandIns(theater)
            with provider_player(executable, spied(tools, log), log, limit, activate=host.activate,
                                 mock_copy=host.mock_copy, theater=host) as view:

                def shot(image):
                    if image not in images:
                        images.append(image)
                    return view.shot(output / image)

                measured = run(view, shot, host)
                view.quit()
        cleanup = time.monotonic() + 1
        while helpers_alive():
            if time.monotonic() > cleanup:
                raise BenchError(f"{name}: helpers outlived the session")
            time.sleep(0.05)
        cases[name] = {"seconds": round(time.monotonic() - started, 1), **measured}
    return {"arm": "providers", "size": "{}x{}".format(*SIZE), "tools": "mock",
            "cases": cases, "images": images}
