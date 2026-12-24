"""Checks that provider video is visibly on screen and that a stream without it says so.

The launcher runs `video_smoke` once per UI scale, with the generated test pattern as the first
scene. Every helper is a local mock on the private Sway, so screenshots hold only fixtures.
"""

import contextlib
import os
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import replace
from pathlib import Path

from PIL import Image, ImageChops, ImageStat

import demo_smoke
import provider_smoke
from bench import BenchError, private_session, swaymsg
from provider_smoke import PYTHON, StandIns, case_home, helpers_alive, mocks, provider_player

# Below the launcher's 55 s, for one scale.
TOTAL_CAP = 52
DIAG = "GTV_BLOOD_VIDEO_DIAG"
LIVE_RED = (0xAB, 0x3B, 0x5E)
# Positions at 100%: the sidebar button, then two cards once the sidebar is collapsed.
MENU, FIRST_CARD, SECOND_CARD = (28, 28), (170, 187), (462, 172)
DIAG_LINE = re.compile(r"blood-video [A-Za-z0-9 _=.,:;+%()/-]{1,200}")
DIAG_PATH = re.compile(r"(?:[ =:(])/")
SECRETS = (*provider_smoke.PRIVATE_TEXT, "Local", "FAKE-CODE", "DemoClip", "fixture", "youtube:",
           "twitch:", "http", "fdclose")

# Stands in for Streamlink: a file names the kind of stream, and every argument it is given is unused.
# It never starts a child of its own: stopping the session would leave that one a zombie.
RELAY = """
import os, sys, time
kind = open(sys.argv[1]).read()
if kind == "empty":
    sys.exit(1)
if kind in ("audio", "fmp4"):
    command = ["/usr/bin/ffmpeg", "-nostdin", "-v", "quiet", "-protocol_whitelist", "file", "-re", "-i",
               sys.argv[2]]
    if kind == "audio":
        command += ["-map", "0:a", "-c", "copy", "-f", "mpegts", "pipe:1"]
    else:
        command += ["-c", "copy", "-movflags", "+frag_keyframe+empty_moov+default_base_moof",
                    "-frag_duration", "500000", "-f", "mp4", "pipe:1"]
    os.execv(command[0], command)

def send(data):
    sys.stdout.buffer.write(data)
    sys.stdout.buffer.flush()

with open(sys.argv[3], "rb") as stream:
    # Three packets hold the stream's tables and no picture.
    send(stream.read(188 * 3))
    if kind != "truncated":
        if kind == "delayed":
            time.sleep(2.5)
        chunks = 0
        while data := stream.read(188 * 125):
            send(data)
            chunks += 1
            # Long enough for the player to run dry, after a few seconds of picture.
            if kind == "refill" and chunks == 90:
                time.sleep(4.7)
            time.sleep(0.01)
"""


def is_pattern(image):
    """Whether an RGB picture is bright, with several saturated colour bands."""
    bands = {}
    for count, colour in image.getcolors(image.width * image.height):
        if max(colour) > 180 and max(colour) - min(colour) > 140:
            hue = tuple(channel > 128 for channel in colour)
            bands[hue] = bands.get(hue, 0) + count
    total = image.width * image.height
    return (ImageStat.Stat(image.convert("L")).mean[0] >= 60 and sum(bands.values()) >= total // 5
            and sum(count >= total // 100 for count in bands.values()) >= 4)


class Screen:
    """One player at one scale, and the evidence read from its window."""

    def __init__(self, view, output, case, scale, images):
        self.view, self.player = view, view.player
        self.output, self.case, self.scale, self.images = output, case, scale, images

    def px(self, units):
        return round(self.scale * units / 100)

    def shot(self, label):
        name = f"{self.case}-{label}.png"
        if name not in self.images:
            self.images.append(name)
        return self.view.shot(self.output / name)

    def video(self, what, phase, timeout=6.0):
        """Waits for the player's published video state."""
        self.player.wait_for(what, lambda: self.player.get("user-data/blood-video") == phase, timeout)

    def interior(self, image, state):
        """A small copy of the picture, away from its edges and the mini player's progress rail."""
        rect = self.view.view["window_rect"]
        if (state.w <= 100 or state.h <= 100 or state.x < 0 or state.y < 0
                or state.x + state.w > rect["width"] or state.y + state.h > rect["height"]):
            self.player.fail(f"the video is not inside the window: {state}")
        area = (state.x + state.w * 8 // 100, state.y + state.h * 15 // 100,
                state.x + state.w * 92 // 100, state.y + state.h * 80 // 100)
        return image.crop(area).resize((180, 100), Image.Resampling.NEAREST)

    def moving_picture(self, label, state):
        """The test pattern's bright colour bands are displayed, and their pixels change."""
        self.video(f"the {label} video to be ready", "2")
        first = None
        for _ in range(3):
            last = self.interior(self.shot(label), state)
            # Black before the first picture would otherwise count as motion.
            if not is_pattern(last):
                continue
            if first is None:
                first = last
            elif max(ImageStat.Stat(ImageChops.difference(first, last)).mean) > 0.8:
                return
        problem = "the picture is not moving" if is_pattern(last) else "the test pattern is not on screen"
        self.player.fail(f"{problem}; see {self.case}-{label}.png")

    def live_mark(self, image, state, header=False):
        """Whether the red dot beside LIVE is under the watch video, or in the mini header."""
        if header:
            area, dot = (state.x, state.y - self.px(48), state.x + state.w, state.y), self.px(6)
        else:
            bottom = state.y + state.h
            area, dot = (state.x, bottom, state.x + state.w, bottom + self.px(52)), self.px(8)
        strip = image.crop(area)
        red = sum(count for count, colour in strip.getcolors(strip.width * strip.height)
                  if all(abs(a - b) <= 8 for a, b in zip(colour, LIVE_RED)))
        return red >= dot * dot // 3

    def wait_live(self, state, header=False):
        self.player.wait_for("LIVE once the video is ready",
                             lambda: self.live_mark(self.shot("live"), state, header), 6)

    def waiting(self, state):
        """A stream without a picture yet shows black, and does not claim to be live."""
        self.video("the stream to be waiting", "1")
        image = self.shot("waiting")
        if ImageStat.Stat(self.interior(image, state).convert("L")).mean[0] > 30:
            self.player.fail("a picture is on screen before any video arrived")
        if self.live_mark(image, state) or self.player.get("video-params/w") is not None:
            self.player.fail("a stream with no video yet is shown as live")

    def waiting_full_screen(self, state):
        """In full screen the waiting words are all there is, white over black."""
        view = self.view
        width, height = provider_smoke.SIZE
        view.key("f")
        view.settled("watch", "full screen while waiting",
                     lambda s: demo_smoke.box(s) == (0, 0, width, height))
        image = self.shot("waiting-fullscreen")
        middle = image.crop((width * 17 // 100, height * 45 // 100,
                             width * 815 // 1000, height * 55 // 100)).convert("L")
        white = sum(middle.histogram()[201:])
        if self.player.get("user-data/blood-video") != "1":
            self.player.fail("the video arrived before the full screen wait could be checked")
        if ImageStat.Stat(middle).mean[0] > 30 or white < 300:
            self.player.fail(f"the waiting words are not on screen; see {self.case}-waiting-fullscreen.png")
        view.key("Escape")
        view.settled("watch", "Escape to leave full screen",
                     lambda s: demo_smoke.box(s) == demo_smoke.box(state))

    def browse(self, service):
        view = self.view
        view.expect_status("the signed-out start", phase=0)
        if service == "twitch":
            view.key("a")
            view.expect_status("the service picker", dialog=1)
            view.key("Down")
            view.key("Return")
            view.expect_status("the sign-in methods", dialog=2)
            view.key("Return")
            # Nothing is captured until the dialog showing the code has closed.
            view.expect_status("the mock sign-in", lambda s: s.art >= 6, 6, dialog=0, phase=2, signed=1)
            view.nav("the Twitch side", mode="tw")
        else:
            view.search("orbit")
            view.results("the guest results", 3)
        view.click(*map(self.px, MENU))
        self.player.sleep(0.52)


def playback(screen, service):
    """One video through theater, a popup, the mini player, a resize and a replacement."""
    view, player, live = screen.view, screen.player, service == "twitch"
    screen.browse(service)
    view.click(*map(screen.px, FIRST_CARD))
    first = view.playing(1)
    watch = view.settled("watch", loads=1)
    if live:
        screen.wait_live(watch)
    screen.moving_picture("saved-theater", watch)
    view.check_output()
    entry = view.entry()
    if live:
        # Only ever unmuted onto the null output checked above.
        player.command("set_property", "mute", False)
        player.wait_for("unmute on the null output", lambda: player.get("mute") is False)

    def relaid(name, mode, fits):
        state = view.settled(mode, f"the {name} layout", fits, loads=1)
        if view.entry() != entry:
            player.fail(f"the {name} step reloaded the video")
        screen.moving_picture(name, state)
        return state

    def as_saved(state):
        return state.w == watch.w

    view.key("t")
    relaid("toggled", "watch", lambda s: s.w < watch.w)
    view.key("t")
    view.settled("watch", "theater mode to return", as_saved, loads=1)
    if live:
        view.key("a")
        view.expect_status("the account menu", dialog=4)
        view.key("Escape")
        view.expect_status("the account menu to close", dialog=0)
    else:
        view.key("/")
        view.nav("the search popup", panel="search")
        view.key("Escape")
        view.nav("the search popup to close", panel="closed")
    relaid("popup-closed", "watch", as_saved)

    view.key("i")
    mini = relaid("mini", "mini", lambda s: True)
    if live:
        screen.wait_live(mini, header=True)
    view.key("i")
    relaid("restored", "watch", as_saved)

    full = provider_smoke.SIZE
    small = (screen.px(880), screen.px(696))
    swaymsg(f"[con_id={view.view['id']}] floating enable, resize set width {small[0]} px "
            f"height {small[1]} px, move position 20 px 20 px")
    view.surface(small)
    relaid("resized", "watch", lambda s: s.w < watch.w and s.x + s.w <= small[0])
    swaymsg(f"[con_id={view.view['id']}] floating disable")
    view.surface(full)
    view.settled("watch", "the window to grow back", as_saved, loads=1)
    drops = [player.get("frame-drop-count"), player.get("decoder-frame-drop-count")]

    view.key("i")
    view.settled("mini", loads=1)
    view.click(*map(screen.px, SECOND_CARD))
    view.playing(2, first.play)
    replaced = view.settled("watch", "the replacement to open", loads=2)
    if view.entry() == entry:
        player.fail("the replacement kept the first playlist entry")
    if live:
        screen.wait_live(replaced)
    screen.moving_picture("replacement", replaced)
    source = (player.get("width"), player.get("height"))
    if source != (1920, 1080) or player.get("current-ao") != "null":
        player.fail(f"expected the 1080p fixture on the null output, got {source}")
    return {"video": "{}x{}".format(*source), "dropped": drops[0], "decoder_dropped": drops[1]}


def failed(screen, what, previous, loads, timeout=6.0):
    """The play request after ticket `previous` ends in an error, with nothing left running."""
    view = screen.view
    status = view.expect_status(what, lambda s: s.play > previous, timeout, phase=5, pending=-1)
    view.expect(f"{what} to return to browsing", view="browse", item=-1, loads=loads)
    screen.player.wait_for("mpv to be idle", lambda: screen.player.get("idle-active") is True)
    screen.player.wait_for("the relay to be reaped", lambda: not helpers_alive())
    return status.play


def slow_start(screen, mode):
    """An empty relay and one with no picture fail; a late one waits, then plays."""
    view = screen.view
    screen.browse("twitch")
    mode.write_text("empty")
    view.click(*map(screen.px, FIRST_CARD))
    previous = failed(screen, "the empty stream", 0, 0)
    mode.write_text("truncated")
    view.key("r")
    failed(screen, "the stream that ends before any picture", previous, 1)
    mode.write_text("delayed")
    view.key("r")
    state = view.settled("watch", "the retried stream to open", loads=2)
    screen.waiting(state)
    if screen.scale == 100:
        screen.waiting_full_screen(state)
    screen.video("the late video to arrive", "2")
    screen.wait_live(state)
    screen.moving_picture("delayed", view.settled("watch", loads=2))
    return {}


def no_picture(screen, mode):
    """Audio alone is reported, not played as live; a manual retry then shows fragmented MP4."""
    view = screen.view
    screen.browse("twitch")
    mode.write_text("audio")
    view.click(*map(screen.px, FIRST_CARD))
    state = view.expect("the audio-only stream to open", view="watch", loads=1)
    screen.waiting(state)
    failed(screen, "the stream with no video", 0, 1, 9)
    mode.write_text("fmp4")
    view.key("r")
    state = view.expect("the retried stream to open", view="watch", loads=2)
    screen.video("the fragmented MP4 to show", "2")
    screen.wait_live(state)
    screen.moving_picture("fragmented-mp4", view.settled("watch", loads=2))
    return {}


def refill(screen, mode):
    """A stream that runs dry says it is buffering instead of live, then carries on."""
    view = screen.view
    screen.browse("twitch")
    mode.write_text("refill")
    view.click(*map(screen.px, FIRST_CARD))
    view.expect("the stream to open", view="watch", loads=1)
    screen.video("the first picture", "2")
    state = view.settled("watch", loads=1)
    screen.video("the stream to run dry", "3")
    if screen.live_mark(screen.shot("buffering"), state):
        screen.player.fail("a stream that is buffering is shown as live")
    screen.video("the stream to recover", "2")
    screen.wait_live(state)
    screen.moving_picture("refilled", view.settled("watch", loads=1))
    return {}


# Name, checks, then the diagnostics the player and the provider session must each write.
FAULTS = (
    ("slow-start", slow_start,
     ("phase=waiting", "stage=first-decoded-frame", "surface=mapped"), ("relay=accepted",)),
    ("no-picture", no_picture, ("phase=no-video", "container=mov"), ()),
)


@contextlib.contextmanager
def opted_in():
    """Turns diagnostics on and collects what this process, which hosts the session, writes."""
    lines = []
    sys.stderr.flush()
    saved = os.dup(2)
    with tempfile.TemporaryFile(dir=Path.cwd()) as log:
        os.environ[DIAG] = "1"
        os.dup2(log.fileno(), 2)
        try:
            yield lines
        finally:
            sys.stderr.flush()
            os.dup2(saved, 2)
            os.close(saved)
            os.environ.pop(DIAG, None)
            log.seek(0)
            lines.extend(log.read().decode(errors="replace").splitlines())


def check_diagnostics(source, lines, markers):
    found = [line for line in lines if line.startswith("blood-video ")]
    if not 0 < len(found) <= 80:
        raise BenchError(f"the {source} wrote {len(found)} diagnostic lines, not between 1 and 80")
    # The offending line is not repeated, since it may hold what must not be printed.
    if any(not DIAG_LINE.fullmatch(line) or DIAG_PATH.search(line) or any(s in line for s in SECRETS)
           for line in found):
        raise BenchError(f"the {source} diagnostics are not limited to fixed words and numbers")
    if missing := [marker for marker in markers if not any(marker in line for line in found)]:
        raise BenchError(f"the {source} diagnostics lack {', '.join(missing)}")


def check_silent(name, messages):
    if any(line.startswith("blood-video ") for line in messages):
        raise BenchError(f"{name}: diagnostics were written without being asked for")


@contextlib.contextmanager
def scaled(size, scale):
    """Sizes the shared provider helpers' window and mini header for this scale."""
    previous = provider_smoke.SIZE, demo_smoke.HEADER, os.environ.get("GTV_BLOOD_SCALE")
    provider_smoke.SIZE, demo_smoke.HEADER = size, round(previous[1] * scale / 100)
    os.environ["GTV_BLOOD_SCALE"] = str(scale)
    os.environ.pop(DIAG, None)
    try:
        yield
    finally:
        provider_smoke.SIZE, demo_smoke.HEADER = previous[:2]
        if previous[2] is None:
            os.environ.pop("GTV_BLOOD_SCALE", None)
        else:
            os.environ["GTV_BLOOD_SCALE"] = previous[2]


def video_smoke(executable: str, output: Path, scale: int) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("video-smoke needs a new, empty directory so nothing gets overwritten")
    output = output.absolute()
    clip = Path("offline/scene-0.mp4").resolve()
    if clip != Path("fixture.mp4").resolve():
        raise BenchError("video-smoke needs the test pattern as the first scene; start it through ./run")
    # Remuxed ahead of time, so that the relay needs no process of its own to serve MPEG-TS.
    live = Path("live.ts").resolve()
    remux = ("/usr/bin/ffmpeg", "-nostdin", "-v", "quiet", "-protocol_whitelist", "file", "-i", str(clip),
             "-c", "copy", "-f", "mpegts", str(live))
    try:
        subprocess.run(remux, check=True, timeout=3)
    except (OSError, subprocess.SubprocessError):
        raise BenchError("video-smoke could not remux the test pattern; check /usr/bin/ffmpeg") from None
    size = (1000 * scale // 100, 1260 * scale // 100)
    limit = time.monotonic() + TOTAL_CAP
    images, cases = [], {}

    def run(name, body, relay=False):
        started = time.monotonic()
        with case_home(name) as home:
            tools, mode, host = mocks(home), home / "relay-mode", StandIns(True)
            if relay:
                tools = replace(tools, streamlink=(*PYTHON, RELAY, str(mode), str(clip), str(live)))
            with provider_player(executable, tools, limit=limit, activate=host.activate,
                                 mock_copy=host.mock_copy, theater=host) as view:
                screen = Screen(view, output, name, scale, images)
                measured = body(screen, mode) if relay else body(screen)
                view.quit()
                messages = view.player.stderr().splitlines()
        cleanup = time.monotonic() + 1
        while helpers_alive():
            if time.monotonic() > cleanup:
                raise BenchError(f"{name}: helpers outlived the session")
            time.sleep(0.05)
        cases[name] = {"seconds": round(time.monotonic() - started, 1), **measured}
        return messages

    with scaled(size, scale):
        for name, service in (("twitch-mpegts", "twitch"), ("guest-mp4", "youtube")):
            check_silent(name, run(name, lambda screen: playback(screen, service)))
        # Stream faults do not depend on the scale, so each runs once to stay within the launcher's cap.
        if scale == 100:
            for name, body, player_markers, session_markers in FAULTS:
                with opted_in() as session:
                    messages = run(name, body, relay=True)
                check_diagnostics("player", messages, player_markers)
                check_diagnostics("provider session", session, session_markers)
        else:
            check_silent("refill", run("refill", refill, relay=True))
    return {"arm": "video", "size": "{}x{}".format(*size), "scale": scale, "tools": "mock",
            "cases": cases, "images": images}
