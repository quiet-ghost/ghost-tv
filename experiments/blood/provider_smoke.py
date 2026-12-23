"""Drives the provider mode against local mock tools with X11 events on the private Sway.

No case can reach a network, bus or keyring: every tool command is a mock run by the system Python.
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

from bench import BenchError, Player, brightness, private_session, screenshot
from demo_smoke import SIZE, Demo, box, near, picture, x_display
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
WATCH, MINI = (256, 80, 574, 323), (904, 501, 360, 203)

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
        return screenshot(self.output_name, path, self.view)

    def quit(self):
        self.key("q", quits=True)
        self.player.wait_exit()
        messages = self.player.stderr()
        if any(text in messages for text in PRIVATE_TEXT):
            raise BenchError("the player's messages carry provider metadata or addresses")


@contextlib.contextmanager
def provider_player(executable: str, tools, log: Path | None = None, limit: float | None = None):
    """A provider player over a session in the working directory; `limit` is a monotonic deadline."""
    _, output_name = private_session()
    with (
        provider_session(Path.cwd(), tools) as child,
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


def twitch_case(view, shot):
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
    view.expect_status("the mock sign-in to load Following", lambda s: s.cards >= 6 and s.art >= s.cards,
                       6, phase=2, signed=1, dialog=0)
    view.nav("the Twitch side", mode="tw")
    view.idle(0)
    if "streamlink" in view.calls():
        player.fail("signing in started a stream")
    shot("twitch-following.png")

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


def youtube_case(view, shot):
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
    watch = view.settled("watch", loads=1)
    if Path(str(player.get("path"))).name != f"play-{first.play}.mp4":
        player.fail("the video is not the file of its own request")
    view.check_output()
    entry = view.entry()
    steady = view.progress()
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
    return {"file": steady}


def fault_case(view, shot):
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
                       6, phase=5, cards=0, signed=0)
    # The stub never issues an activation code, so this picture holds none.
    shot("twitch-vault-error.png")
    close()
    view.idle(0)
    return {}


def faulty(tools, home):
    return replace(
        tools,
        worker=(*PYTHON, FAIL_ONCE, str(home / "failed-once"), *tools.worker),
        resolver=(),
        twitch=(*PYTHON, NO_CREDENTIALS),
    )


CASES = (("twitch", twitch_case, None), ("youtube", youtube_case, None), ("faults", fault_case, faulty))


def provider_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("provider-smoke needs a new, empty directory so nothing gets overwritten")
    limit = time.monotonic() + TOTAL_CAP
    images, cases = [], {}
    for name, run, adjust in CASES:
        started = time.monotonic()
        with case_home(name) as home:
            tools = mocks(home)
            if adjust:
                tools = adjust(tools, home)
            log = home / "helpers.log"
            with provider_player(executable, spied(tools, log), log, limit) as view:

                def shot(image):
                    if image not in images:
                        images.append(image)
                    return view.shot(output / image)

                measured = run(view, shot)
                view.quit()
        cleanup = time.monotonic() + 1
        while helpers_alive():
            if time.monotonic() > cleanup:
                raise BenchError(f"{name}: helpers outlived the session")
            time.sleep(0.05)
        cases[name] = {"seconds": round(time.monotonic() - started, 1), **measured}
    return {"arm": "providers", "size": "{}x{}".format(*SIZE), "tools": "mock",
            "cases": cases, "images": images}
