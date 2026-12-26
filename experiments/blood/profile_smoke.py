"""Drives the demo's settings, themes and restart-safe profile with X11 events on the private Sway.

The launcher's working directory holds offline/. Players run one after another, each capped on its
own, and only their environment names a throwaway profile inside that directory.
"""

import contextlib
import os
import signal
from collections import namedtuple
from pathlib import Path

from bench import BenchError, Player, private_session, screenshot
from demo_smoke import FIRST_CARD, SIZE, Demo, x_display
from nav_smoke import (CONTROL, HOME_RAIL, QUEUE_BUTTON, SECOND_RAISE, SHIFT, SYMBOLS, parse_nav,
                       popup_box, queue_at)
from smoke import KEY_DOWN, KEY_UP, changed

# Seconds; armed again for each player, so none stays on screen for 20 s.
CAP = 19.5
STATE_LIMIT = 32768
PROFILE_VARIABLES = ("GTV_BLOOD_PROFILE", "GTV_BLOOD_SCHEME")
KEYS = SYMBOLS | {"Tab": 0xFF09, "Right": 0xFF53, "Down": 0xFF54}
# The sidebar, which no popup or video covers, so only a theme change repaints it differently.
RAIL_AREA = (0, 0, 232, 720)
# The host's fixed popup backdrop, which must not show around rounded corners in a light theme.
STALE_BACKDROP = (0x19, 0x17, 0x24)
# Rows of the settings tabs, counted from the top.
CLEAR_SEARCHES, CLEAR_HISTORY, RESET = 3, 4, 5
GENERAL, APPEARANCE, PLAYBACK = 0, 1, 2
PURPLE = 8

Look = namedtuple("Look", "theme effective scheme dark hue tab confirm storage history saved liked "
                          "followed recent volume resume")
FRESH = Look("rosepine", "rosepine", 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 100, 1)


def parse_look(value):
    """The published appearance and library status, else None."""
    fields = value.split(":") if isinstance(value, str) else []
    if len(fields) != len(Look._fields) or not all(field.isdigit() for field in fields[2:]):
        return None
    return Look(*fields[:2], *map(int, fields[2:]))


class Viewer(Demo):
    """One demo player driven by keyboard and pointer."""

    def __init__(self, player, x11, display, output_name, output, images):
        super().__init__(player, x11, display)
        self.output_name, self.output, self.images = output_name, output, images

    def shot(self, name):
        # State is published at submission, a little before the screen shows it.
        self.player.sleep(0.2)
        if name not in self.images:
            self.images.append(name)
        return screenshot(self.output_name, self.output / name, self.view)

    def themed_corners(self, name):
        x, y, width, height = self.player.wait_for("the popup above the video", lambda: popup_box(self))
        image = self.shot(name)
        corners = [(cx, cy) for cx in (x, x + width - 1) for cy in (y, y + height - 1)]
        if any(image.getpixel(corner) == STALE_BACKDROP for corner in corners):
            self.player.fail(f"a popup corner kept the dark backdrop; see {name}")

    def key(self, name, state=0, quits=False):
        if len(name) == 1 and name.isupper():
            state |= SHIFT
        code = self.x11.XKeysymToKeycode(self.display, KEYS.get(name) or ord(name.lower()))
        if not code:
            self.player.fail(f"the private X keymap has no {name!r} key")
        self.send(KEY_DOWN, detail=code, state=state)
        if not quits:
            self.send(KEY_UP, detail=code, state=state)

    def keys(self, *names):
        for name in names:
            self.key(name)

    def type_text(self, text):
        for character in text:
            self.key(character)

    def published(self, what, property_name, parse, wanted):
        seen = [None]

        def check():
            seen[0] = self.player.get(property_name)
            found = parse(seen[0])
            if found and all(getattr(found, k) == v for k, v in wanted.items()):
                return found

        try:
            return self.player.wait_for(what, check)
        except BenchError as error:
            # Both statuses carry counts and names only.
            raise BenchError(f"{error}\nwanted {wanted}; last status: {seen[0]!r}") from None

    def nav(self, what, **wanted):
        return self.published(what, "user-data/blood-nav", parse_nav, wanted)

    def look(self, what, **wanted):
        return self.published(what, "user-data/blood-look", parse_look, wanted)

    def closed(self, **wanted):
        return self.nav("the popup to close", panel="closed", draft=0, **wanted)

    def escape(self):
        self.key("Escape")
        self.closed()

    def palette(self):
        self.key("k", CONTROL)
        self.nav("the palette", panel="palette", draft=0)

    def command(self, text):
        self.palette()
        self.type_text(text)
        self.nav(f"the {text!r} draft", draft=len(text))
        self.key("Return")

    def settings(self, tab, row=0):
        """Opens settings and walks to a row by keyboard, without activating it."""
        self.key("p", CONTROL)
        self.nav("Ctrl+P to open settings", panel="settings")
        self.look("settings to open on General", tab=GENERAL, confirm=0)
        for step in range(1, tab + 1):
            self.key("Tab")
            self.look(f"Tab to reach settings tab {step}", tab=step)
        for _ in range(row):
            self.key("Down")

    def filter_themes(self, text, theme):
        """Types into the open theme picker and waits for the live preview."""
        self.type_text(text)
        self.nav(f"the {text!r} filter", panel="themes", draft=len(text))
        return self.look(f"a live preview of {theme}", effective=theme)

    def pick_theme(self, text, theme):
        self.command("theme")
        self.nav("the theme picker", panel="themes", draft=0)
        self.filter_themes(text, theme)
        self.key("Return")
        self.closed()
        return self.look(f"{theme} to be committed", theme=theme, effective=theme)

    def cycle_accent(self):
        self.settings(APPEARANCE, 1)
        self.key("Return")

        def picked():
            found = parse_look(self.player.get("user-data/blood-look"))
            return found if found and found.hue else None

        return self.player.wait_for("Enter to pick another accent", picked).hue

    def panel_open(self):
        return self.nav("the navigation status").panel != "closed"

    def left_picker(self):
        """Waits for the theme picker to go; returning to the settings behind it is closed too."""
        def gone():
            found = parse_nav(self.player.get("user-data/blood-nav"))
            return found if found and found.panel != "themes" else None

        if self.player.wait_for("the theme picker to close", gone).panel != "closed":
            self.nav("the return to settings", panel="settings")
            self.look("the Appearance tab", tab=APPEARANCE)
            self.escape()

    def confirm_row(self, row, confirm, **erased):
        """Cancels a destructive row by Escape and by the default, then accepts it."""
        before = self.look("the status before confirming")
        kept = {name: getattr(before, name) for name in erased}
        # The highlight after a cancel is not promised, so every attempt starts from a fresh panel.
        for cancel in ("Escape", "Return"):
            self.settings(GENERAL, row)
            self.key("Return")
            self.look("a confirmation", confirm=confirm)
            self.key(cancel)
            self.look(f"{cancel} to cancel and keep everything", confirm=0, **kept)
            self.nav("settings to stay open", panel="settings")
            self.escape()
        self.settings(GENERAL, row)
        self.key("Return")
        self.look("a confirmation", confirm=confirm)
        self.keys("Right", "Return")
        self.look("the confirmed action", confirm=0, **erased)
        if self.panel_open():
            self.escape()

    def playing(self, item, loads):
        self.expect(f"clip {item} as load {loads}", item=item, loads=loads)
        self.player.wait_for(f"mpv to open clip {item}",
                             lambda: str(self.player.get("path")).endswith(f"scene-{item}.mp4"))
        self.player.wait_playing()
        self.evidence(item)

    def near(self, name, wanted, tolerance):
        def ready():
            actual = self.player.get(name)
            return actual is not None and abs(actual - wanted) <= tolerance

        self.player.wait_for(f"{name} near {wanted}", ready)

    def browsing_only(self):
        """Nothing was loaded or advanced by restoring a profile."""
        self.expect("a browse-only start", view="browse", item=-1, loads=0)
        before = self.nav("the restored navigation status")
        self.player.sleep(0.8)
        state = self.state()
        if (state.view, state.item, state.loads) != ("browse", -1, 0) or not self.player.get("idle-active"):
            self.player.fail("the restored demo started playing by itself")
        if self.nav("the restored navigation status").queued != before.queued:
            self.player.fail("the restored queue advanced by itself")

    def quit(self):
        # In a text field, q would only be typed.
        self.closed()
        self.key("q", quits=True)
        self.player.wait_exit()


@contextlib.contextmanager
def player_environment(profile):
    """Names the throwaway profile, or none, for the player started inside."""
    previous = {name: os.environ.pop(name, None) for name in PROFILE_VARIABLES}
    os.environ["GTV_BLOOD_SCHEME"] = "dark"
    if profile is not None:
        os.environ["GTV_BLOOD_PROFILE"] = str(profile)
    try:
        yield
    finally:
        for name, value in previous.items():
            os.environ.pop(name, None)
            if value is not None:
                os.environ[name] = value


def state_of(profile):
    """The state file's bytes and identity, else None; callers never print the bytes."""
    path = profile / "state.txt"
    if not path.exists() and not path.is_symlink():
        return None
    info = path.lstat()
    return path.read_bytes(), info.st_mtime_ns, info.st_ino


def checked_state(profile):
    found = state_of(profile)
    if found is None or (profile / "state.txt").is_symlink():
        raise BenchError("a clean quit after changes left no regular state.txt in the profile")
    data = found[0]
    if not 0 < len(data) <= STATE_LIMIT:
        raise BenchError(f"state.txt is {len(data)} bytes, outside 1 to {STATE_LIMIT}")
    # "zzdraft" is typed and abandoned; the rest would be a saved path.
    leaked = [what for what, needle in (("a draft", b"zzdraft"), ("a media file", b".mp4"),
                                        ("a directory", os.fsencode(Path.cwd())))
              if needle in data]
    if leaked:
        raise BenchError(f"state.txt holds {' and '.join(leaked)}")
    return found


def make_profile(name):
    profile = Path.cwd() / name / "ghost-tv-blood-demo"
    profile.mkdir(mode=0o700, parents=True)
    return profile


def browse_fresh(viewer, _):
    viewer.expect("the offline collection", view="browse", item=-1, loads=0)
    viewer.nav("the fresh navigation status", page="home", panel="closed", queued=0, compact=0, loop=0)
    if viewer.look("the fresh appearance") != FRESH:
        viewer.player.fail(f"a new profile did not start from the defaults {FRESH}")
    viewer.settings(PLAYBACK)
    viewer.escape()
    viewer.command("theme")
    viewer.nav("the theme picker", panel="themes")
    viewer.filter_themes("nord", "nord")
    viewer.escape()
    viewer.look("Escape to drop the preview", theme="rosepine", effective="rosepine")


def set_appearance(viewer, picks):
    viewer.click(*FIRST_CARD)
    viewer.settled("watch", item=0, loads=1)
    viewer.playing(0, 1)
    entry = viewer.entry()

    viewer.settings(PLAYBACK)
    viewer.key("Return")
    viewer.nav("loop from the Playback tab", loop=1)
    viewer.player.wait_for("the playing clip to loop", lambda: viewer.player.get("loop-file") == "inf")
    viewer.shot("settings-playback.png")
    viewer.escape()

    viewer.settings(GENERAL)
    viewer.player.wait_for("settings above the video", lambda: popup_box(viewer))
    viewer.shot("settings-general.png")
    viewer.escape()

    viewer.settings(APPEARANCE)
    for scheme, dark in ((1, 0), (2, 1), (0, 1)):
        viewer.key("Return")
        viewer.look("Enter to cycle the scheme", scheme=scheme, dark=dark)
    viewer.escape()

    viewer.command("accent purple")
    viewer.look("Rose Pine's purple", theme="rosepine", hue=PURPLE)
    viewer.settings(APPEARANCE)
    viewer.shot("settings-appearance.png")
    viewer.keys("Down", "Down", "Return")
    viewer.nav("the theme picker from settings", panel="themes", draft=0)
    before = viewer.shot("themes.png")
    viewer.filter_themes("dracula", "dracula")
    viewer.look("a preview to leave the choice alone", theme="rosepine", hue=0)
    preview = viewer.shot("preview-dracula.png")
    if not changed(before, preview, RAIL_AREA):
        viewer.player.fail("the live preview did not repaint the sidebar; see preview-dracula.png")
    viewer.key("Escape")
    viewer.look("Escape to restore Rose Pine", theme="rosepine", effective="rosepine", hue=PURPLE)
    viewer.left_picker()

    viewer.command("theme")
    viewer.nav("the theme picker", panel="themes", draft=0)
    viewer.filter_themes("tokyo", "tokyonight")
    viewer.key("k", CONTROL)
    viewer.nav("Ctrl+K to replace the picker", panel="palette", draft=0)
    viewer.look("Ctrl+K to restore Rose Pine", theme="rosepine", effective="rosepine")
    viewer.key("z")
    viewer.nav("typing in the palette", draft=1)
    paints = viewer.state().paints
    viewer.key("z")
    viewer.nav("more typing in the palette", draft=2)
    if viewer.state().paints != paints:
        viewer.player.fail("typing in the palette repainted the whole window")
    viewer.escape()

    viewer.pick_theme("nord", "nord")
    viewer.look("Nord to start with its own accent", hue=0)
    picks["nord"] = viewer.cycle_accent()
    viewer.shot("accent-nord.png")
    viewer.escape()
    if viewer.entry() != entry or viewer.state().loads != 1:
        viewer.player.fail("changing the appearance loaded the clip again")


def commit_appearance(viewer, picks):
    viewer.browsing_only()
    viewer.nav("loop to survive the restart", loop=1)
    viewer.look("Nord and its accent to survive the restart", theme="nord", hue=picks["nord"], storage=1)

    viewer.settings(APPEARANCE, 2)
    viewer.key("Return")
    viewer.nav("the theme picker from settings", panel="themes")
    viewer.filter_themes("dracula", "dracula")
    viewer.key("Return")
    viewer.nav("a commit to return to settings", panel="settings")
    viewer.look("Dracula on the Appearance tab", theme="dracula", effective="dracula", tab=APPEARANCE, hue=0)
    viewer.escape()
    picks["dracula"] = viewer.cycle_accent()
    viewer.shot("accent-dracula.png")
    viewer.escape()

    viewer.pick_theme("rosepine", "rosepine")
    viewer.look("Rose Pine to keep its accent", hue=PURPLE)
    viewer.pick_theme("dracula", "dracula")
    viewer.look("Dracula to keep its accent", hue=picks["dracula"])
    viewer.command("light")
    viewer.look("the light scheme", scheme=1, dark=0)


def fill_library(viewer, picks):
    viewer.browsing_only()
    viewer.look("the appearance to survive the restart", theme="dracula", hue=picks["dracula"], scheme=1,
                dark=0, history=1, volume=100)
    viewer.shot("restored-theme.png")

    viewer.command("iss over earth")
    viewer.settled("watch", item=2, loads=1)
    viewer.playing(2, 1)
    for text, wanted in (("bookmark", {"saved": 1}), ("like", {"liked": 1}),
                         ("follow orbital", {"followed": 3})):
        viewer.command(text)
        viewer.closed()
        viewer.look(f"{text!r} to change the library", **wanted)
    viewer.key("i")
    viewer.settled("mini", item=2, loads=1)

    for count, position in enumerate((1, 3, 0), 1):
        viewer.click(*queue_at(position))
        viewer.nav("a clip to queue", queued=count, first=1)
    viewer.click(*QUEUE_BUTTON)
    viewer.nav("the queue popup", panel="queue")
    viewer.click(*SECOND_RAISE)
    viewer.nav("move up to reorder the queue", queued=3, first=3)
    viewer.escape()

    viewer.key("/")
    viewer.nav("the search field", panel="search")
    viewer.type_text("space")
    viewer.nav("the search draft", draft=5)
    viewer.key("Return")
    viewer.closed(page="search")
    viewer.look("the search to be remembered", recent=1)
    viewer.key("/")
    viewer.nav("the search field", panel="search")
    viewer.type_text("zzdraft")
    viewer.nav("an abandoned draft", draft=7)
    viewer.escape()
    viewer.click(*HOME_RAIL)
    viewer.nav("Home from the rail", page="home")

    viewer.key("N")
    viewer.nav("Shift+N to take the queue head", queued=2, first=1)
    viewer.settled("mini", item=3, loads=2)
    viewer.playing(3, 2)

    viewer.settings(GENERAL)
    viewer.key("Return")
    viewer.nav("the compact grid", compact=1)
    viewer.keys("Down", "Down", "Return")
    viewer.nav("the collapsed sidebar", sidebar=1)
    viewer.escape()
    viewer.settings(PLAYBACK, 1)
    for resume in (0, 1):
        viewer.key("Return")
        viewer.look("Enter to toggle resume", resume=resume)
    viewer.keys("Down", "Left", "Left")
    viewer.look("two steps down in volume", volume=90)
    viewer.near("volume", 90, 0.5)
    viewer.escape()

    viewer.key("k")
    viewer.player.wait_for("pause", lambda: viewer.player.get("pause") is True)
    viewer.player.command("seek", 7, "absolute+exact")
    viewer.near("time-pos", 7, 0.3)
    # Progress reaches memory with the once-a-second status report.
    viewer.player.sleep(1.3)


def restore_library(viewer, picks):
    viewer.browsing_only()
    viewer.look("everything to survive the restart", theme="dracula", effective="dracula", scheme=1, dark=0,
                hue=picks["dracula"], storage=1, history=3, saved=1, liked=1, followed=3, recent=1, volume=90,
                resume=1)
    viewer.nav("the preferences and queue to survive", page="home", sidebar=1, compact=1, loop=1, queued=2,
               first=1)
    viewer.command("queue")
    viewer.nav("the restored queue", panel="queue")
    viewer.shot("restored-queue.png")
    # Raising the second row shows which clip it was, then puts the order back.
    for head in (0, 1):
        viewer.click(*SECOND_RAISE)
        viewer.nav("the restored queue order", queued=2, first=head)
    viewer.escape()

    viewer.command("sintel dragon")
    viewer.settled("watch", item=3, loads=1)
    viewer.playing(3, 1)
    position = viewer.player.position()
    if not 6 <= position < 11:
        viewer.player.fail(f"the clip resumed at {position:.2f} s, not from about 7 s")
    viewer.near("volume", 90, 0.5)
    viewer.shot("restored-watch.png")
    # Paused, so the clip cannot end and advance the queue during the checks below.
    viewer.key("k")
    viewer.player.wait_for("pause", lambda: viewer.player.get("pause") is True)

    # Still light Dracula, and both popups now lie over the video.
    viewer.settings(APPEARANCE)
    viewer.themed_corners("settings-light.png")
    viewer.escape()
    viewer.command("queue")
    viewer.nav("the queue over the video", panel="queue")
    viewer.themed_corners("queue-light.png")
    viewer.escape()

    viewer.pick_theme("nord", "nord")
    viewer.look("Nord's accent to survive", hue=picks["nord"])
    viewer.command("accent default")
    viewer.look("the theme's own accent", hue=0)
    viewer.pick_theme("rosepine", "rosepine")
    viewer.look("Rose Pine's accent to survive", hue=PURPLE)
    viewer.confirm_row(CLEAR_HISTORY, 2, history=0)
    # A later progress report must not bring the cleared history or position back.
    viewer.player.sleep(1.2)
    viewer.look("the history to stay cleared", history=0)


def check_erased(viewer, picks):
    viewer.browsing_only()
    viewer.look("the cleared history to survive", theme="rosepine", history=0, recent=1, saved=1)
    viewer.command("sintel dragon")
    viewer.settled("watch", item=3, loads=1)
    viewer.playing(3, 1)
    position = viewer.player.position()
    if position >= 4:
        viewer.player.fail(f"cleared progress still resumed the clip, at {position:.2f} s")
    viewer.confirm_row(CLEAR_SEARCHES, 1, recent=0)


def leave_untouched(viewer, _):
    viewer.expect("the offline collection", view="browse", item=-1, loads=0)
    viewer.nav("nothing carried into another profile", page="home", panel="closed", queued=0, sidebar=0,
               compact=0, loop=0)
    if viewer.look("the appearance of another profile") != FRESH:
        viewer.player.fail(f"another writable profile did not start from the defaults {FRESH}")


def stay_ephemeral(viewer, _):
    defaults = FRESH._replace(storage=0)
    viewer.expect("the offline collection", view="browse", item=-1, loads=0)
    viewer.nav("an empty queue without a profile", queued=0, compact=0, loop=0)
    if viewer.look("the appearance without a profile") != defaults:
        viewer.player.fail(f"a demo without a profile did not start from the defaults {defaults}")
    viewer.pick_theme("nord", "nord")
    viewer.command("light")
    viewer.look("the light scheme", scheme=1)
    viewer.click(*queue_at(1))
    viewer.nav("a clip to queue", queued=1)
    viewer.confirm_row(RESET, 3, theme="rosepine", effective="rosepine", scheme=0)
    viewer.nav("reset to empty the queue", queued=0)
    if viewer.look("the status after reset") != defaults:
        viewer.player.fail(f"reset did not restore the defaults {defaults}")


def keep_corrupt(viewer, _):
    viewer.expect("the offline collection", view="browse", item=-1, loads=0)
    viewer.look("an unreadable profile to be read-only", storage=2, theme="rosepine")
    viewer.command("dark")
    viewer.look("changes to work in memory", scheme=2)


def profile_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    _, output_name = private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("profile-smoke needs a new, empty directory so nothing gets overwritten")
    images, picks = [], {}
    saved, corrupt = make_profile("saved"), make_profile("corrupt")
    (corrupt / "state.txt").write_bytes(b"not a ghost-tv profile\n")
    with x_display() as (x11, display):

        def run(profile, steps, argument):
            """One player from start to clean quit; the file may change only as it closes."""
            before = state_of(profile) if profile else None
            # The launcher's SIGALRM handler turns an overrun into a failure.
            if callable(signal.getsignal(signal.SIGALRM)):
                signal.setitimer(signal.ITIMER_REAL, CAP)
            with player_environment(profile):
                player = Player("demo", executable)
            with player:
                viewer = Viewer(player, x11, display, output_name, output, images)
                viewer.surface(SIZE)
                steps(viewer, argument)
                if profile and state_of(profile) != before:
                    player.fail("the profile was written while the player was still open")
                viewer.quit()

        run(saved, browse_fresh, None)
        if state_of(saved) is not None:
            raise BenchError("a launch that changed nothing wrote a profile")
        for steps in (set_appearance, commit_appearance, fill_library, restore_library, check_erased):
            before = state_of(saved)
            run(saved, steps, picks)
            if checked_state(saved) == before:
                raise BenchError(f"{steps.__name__} changed the demo but quitting saved nothing")

        kept = state_of(saved), state_of(corrupt), sorted(Path.cwd().rglob("state.txt"))
        run(make_profile("untouched"), leave_untouched, None)
        run(None, stay_ephemeral, None)
        run(corrupt, keep_corrupt, None)
        if (state_of(saved), state_of(corrupt), sorted(Path.cwd().rglob("state.txt"))) != kept:
            raise BenchError("an untouched, ephemeral or read-only session wrote a profile")
    passed = ("fresh-no-write settings-keyboard live-preview escape ctrl-k-restore filtered-commit "
              "per-theme-accent scheme no-reload-on-style history save like follow queue-reorder search "
              "advance volume resume-toggle write-on-close-only no-private-text restart no-autoplay "
              "resume light-popup-corners confirm-cancel clear-history clear-searches reset "
              "untouched-profile-no-write ephemeral corrupt-read-only quit")
    return {"arm": "demo", "size": "{}x{}".format(*SIZE), "passed": passed.split(), "images": images}
