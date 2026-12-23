"""Drives the demo's text editing, IME, private clipboard, context menus, keyboard focus and AT-SPI tree.

Synthetic input and the clipboard are only used inside the launcher's headless Sway. Three players
run one after another on one throwaway profile, plus a private D-Bus for the accessibility checks.
"""

import ast
import contextlib
import os
import re
import select
import shutil
import subprocess
from collections import namedtuple
from pathlib import Path

from bench import BenchError, Player, peer_pid, private_session
from demo_smoke import FIRST_CARD, SIZE, x_display
from nav_smoke import CONTROL, HOME_RAIL, SHIFT
from profile_smoke import Viewer, make_profile, player_environment
from smoke import HELD, KEY_DOWN, KEY_UP, MOTION, PRESS, RELEASE, changed

PRIVATE_ROOT = "/tmp/opencode/gtv-blood-run."
TOOL_PATH = "/usr/local/bin:/usr/bin:/bin"
EXTRA_KEYS = {"BackSpace": 0xFF08, "Home": 0xFF50, "End": 0xFF57, "Menu": 0xFF67, "F10": 0xFFC7}
BUTTON3_HELD = 1 << 10

# Combining accent, CJK, right-to-left and a joined emoji, so byte, code point and cluster counts differ.
ACCENTED, JOINED = "e\u0301", "\U0001F469\u200D\U0001F680"
SAMPLE = f"{ACCENTED} \u65E5\u672C \u05E9\u05DC\u05D5\u05DD {JOINED}"
BYTES = len(SAMPLE.encode())

# The search popup's input at 1280x720: its box, both ends of its text and a point inside it.
FIELD = (264, 8, 904, 48)
# The start is left of the text, on the icon, so the caret lands at 0 whatever the font's metrics.
TEXT_START, TEXT_END, IN_FIELD = (284, 28), (839, 28), (384, 28)
SETTINGS_BUTTON, SETTINGS_AREA = (1248, 28), (1224, 4, 1272, 52)
# The gutter between the sidebar and the first column, and a card far from the first one's menu.
EMPTY, FAR_CARD = (244, 400), (1100, 560)
CHROME_SETTINGS = 107
ATSPI_FOCUSED = 12

Edit = namedtuple("Edit", "caret anchor preedit menu item tip toast")
EDIT = re.compile(r"(\d+):(\d+):(\d+):([012]):(-?\d+):(-?\d+):([01])")


def parse_edit(value):
    """The published editing and feedback status, else None."""
    found = EDIT.fullmatch(value) if isinstance(value, str) else None
    return Edit(*map(int, found.groups())) if found else None


def parse_string(reply):
    """The string in a gdbus reply such as ('entry',) or (<'Settings'>,), else None."""
    found = re.fullmatch(r"""\(<?(['"].*['"])>?,\)""", (reply or "").strip())
    return ast.literal_eval(found[1]) if found else None


def has_state(reply, state):
    """Whether an AT-SPI GetState reply, two 32-bit words, has `state` set."""
    words = [int(word) for word in re.findall(r"\d+", (reply or "").replace("uint32", ""))]
    return len(words) == 2 and bool(words[state // 32] >> state % 32 & 1)


def descends_from(pid, ancestor):
    while pid > 1:
        if pid == ancestor:
            return True
        pid = int(Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()[1])
    return False


def private_environment():
    """Refuses unless input and clipboard can only reach this launcher's own headless session."""
    _, output_name = private_session()
    for name in ("HOME", "XDG_RUNTIME_DIR", "SWAYSOCK"):
        value = os.environ.get(name, "")
        if not value or not os.path.realpath(value).startswith(PRIVATE_ROOT):
            raise BenchError(f"{name} is not inside a private run folder; start this through ./run")
    number = re.fullmatch(r":(\d+)", os.environ.get("DISPLAY", ""))
    if not number:
        raise BenchError("DISPLAY is not a local private X display; start this through ./run")
    try:
        # An X server this launcher did not start could share its clipboard with a desktop.
        owned = descends_from(peer_pid(f"/tmp/.X11-unix/X{number[1]}"), os.getpid())
    except OSError as error:
        raise BenchError("the private X display cannot be verified; start this through ./run") from error
    if not owned:
        raise BenchError("DISPLAY belongs to another session; nothing was sent to it")
    return output_name


def tool(name):
    found = shutil.which(name, path=TOOL_PATH)
    if not found:
        raise BenchError(f"input-smoke needs {name} in {TOOL_PATH}; install it and rerun")
    return found


def stop(process):
    process.terminate()
    try:
        process.wait(1)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


class Clipboard:
    """The private display's CLIPBOARD selection, through xsel."""

    def __init__(self):
        self.command = [tool("xsel"), "--display", os.environ["DISPLAY"], "--clipboard"]
        self.owner = None

    def get(self):
        try:
            return subprocess.run([*self.command, "--output"], stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=1, check=True).stdout
        except (OSError, subprocess.SubprocessError):
            return None

    def offer(self, player, text):
        self.close()
        # Kept in the foreground, so it can be stopped rather than left holding the selection.
        self.owner = subprocess.Popen([*self.command, "--input", "--nodetach"], stdin=subprocess.PIPE,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.owner.stdin.write(text.encode())
        self.owner.stdin.close()
        player.wait_for("xsel to own the private clipboard", lambda: self.get() == text.encode())

    def expect(self, player, what, text):
        player.wait_for(f"{what} to reach the private clipboard", lambda: self.get() == text.encode())

    def close(self):
        if self.owner:
            stop(self.owner)
            self.owner = None


@contextlib.contextmanager
def private_bus():
    """A D-Bus of our own with no service activation, standing in for the accessibility bus."""
    runtime = Path(os.environ["XDG_RUNTIME_DIR"])
    socket_path, config = runtime / "a11y.sock", runtime / "a11y.conf"
    config.write_text(
        f"<busconfig><type>session</type><listen>unix:path={socket_path}</listen><auth>EXTERNAL</auth>"
        '<policy context="default"><allow send_destination="*" eavesdrop="true"/>'
        '<allow eavesdrop="true"/><allow own="*"/></policy></busconfig>'
    )
    daemon = subprocess.Popen(
        [tool("dbus-daemon"), f"--config-file={config}", "--nofork", "--print-address=1"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )
    try:
        ready = select.select([daemon.stdout], [], [], 3)[0]
        address = os.read(daemon.stdout.fileno(), 4096).decode().strip() if ready else ""
        if not address.startswith(f"unix:path={socket_path}"):
            raise BenchError("the private D-Bus did not start; check dbus-daemon")
        yield address
    finally:
        stop(daemon)
        daemon.stdout.close()


class Accessibility:
    """Reads one player's AT-SPI objects on the private bus with gdbus."""

    ROOT = "/org/a11y/atspi/accessible/root"

    def __init__(self, player, address):
        self.player = player
        self.command = [tool("gdbus"), "call", "--address", address, "--timeout", "1",
                        "--dest", f"org.ghosttv.Blood.p{player.proc.pid}"]

    def call(self, path, method, *arguments):
        """gdbus's printed reply, or None while the object does not answer."""
        command = [*self.command, "--object-path", path, "--method", method, *arguments]
        try:
            return subprocess.run(command, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                  encoding="utf-8", timeout=2, check=True).stdout
        except (OSError, subprocess.SubprocessError):
            return None

    def property(self, path, name):
        return self.call(path, "org.freedesktop.DBus.Properties.Get", "'org.a11y.atspi.Accessible'",
                         f"'{name}'")

    def children(self):
        reply = self.call(self.ROOT, "org.a11y.atspi.Accessible.GetChildren")
        return re.findall(r"'(/org/a11y/atspi/[^']*)'", reply or "")

    def tree(self):
        """{name: path} of the application's children, else None."""
        names = {}
        for path in self.children():
            name = parse_string(self.property(path, "Name"))
            if name is None:
                return None
            names[name] = path
        return names or None

    def showing(self, what, *wanted):
        """Waits until every wanted name is in the tree."""
        def ready():
            names = self.tree()
            return names if names and all(name in names for name in wanted) else None

        return self.player.wait_for(what, ready)

    def role(self, path):
        return parse_string(self.call(path, "org.a11y.atspi.Accessible.GetRoleName"))

    def focused(self, name):
        def ready():
            path = (self.tree() or {}).get(name)
            state = path and self.call(path, "org.a11y.atspi.Accessible.GetState")
            return path if has_state(state, ATSPI_FOCUSED) else None

        return self.player.wait_for(f"{name} to have accessibility focus", ready)


class Typist(Viewer):
    """A viewer that also edits text, opens context menus and reads the editing status."""

    def key(self, name, state=0, quits=False):
        if name not in EXTRA_KEYS:
            return super().key(name, state, quits)
        code = self.x11.XKeysymToKeycode(self.display, EXTRA_KEYS[name])
        if not code:
            self.player.fail(f"the private X keymap has no {name} key")
        self.send(KEY_DOWN, detail=code, state=state)
        self.send(KEY_UP, detail=code, state=state)

    def menu_key(self):
        """The Menu key, or its equivalent Shift+F10 where the private X keymap has none."""
        if self.x11.XKeysymToKeycode(self.display, EXTRA_KEYS["Menu"]):
            self.key("Menu")
        else:
            self.key("F10", SHIFT)

    def edit(self, what, **wanted):
        return self.published(what, "user-data/blood-edit", parse_edit, wanted)

    def compose(self, digits):
        """Starts the Ctrl+Shift+U entry and leaves it uncommitted."""
        self.key("U", CONTROL)
        self.type_text(digits)
        self.player.wait_for("a preedit", lambda: (found := parse_edit(
            self.player.get("user-data/blood-edit"))) and found.preedit > 0)

    def draft(self, what, length, caret=None, anchor=None):
        self.nav(what, panel="search", draft=length)
        if caret is not None:
            self.edit(what, caret=caret, anchor=caret if anchor is None else anchor, preedit=0)

    def open_search(self):
        self.key("/")
        self.draft("the empty search field", 0)

    def right_click(self, x, y):
        self.send(MOTION, x, y)
        self.send(PRESS, x, y, detail=3)
        self.send(RELEASE, x, y, detail=3, state=BUTTON3_HELD)

    def shift_click(self, x, y):
        self.send(MOTION, x, y, state=SHIFT)
        self.send(PRESS, x, y, detail=1, state=SHIFT)
        self.send(RELEASE, x, y, detail=1, state=SHIFT | HELD)

    def popup(self):
        """The one visible child window while no video is on screen: the search popup or a menu."""
        shown = [box for box, visible in map(self.geometry, self.children(self.window)) if visible]
        return shown[0] if len(shown) == 1 else None

    def menu(self, what, kind):
        self.edit(what, menu=kind, item=0)
        x, y, width, height = self.player.wait_for(f"{what} on screen", self.popup)
        if x < 0 or y < 0 or x + width > SIZE[0] or y + height > SIZE[1]:
            self.player.fail(f"{what} leaves the window")

    def silent(self):
        state = self.state()
        if (state.view, state.item, state.loads) != ("browse", -1, 0):
            self.player.fail("an editing or menu action reached the grid behind it and loaded a clip")


def edit_text(typist, clipboard):
    """Typing, composition, selection, the clipboard and the edit menu; ends by confirming a search."""
    player = typist.player
    typist.expect("the offline collection", view="browse", item=-1, loads=0)
    typist.open_search()
    typist.type_text("iss ")
    typist.draft("typed ASCII", 4, 4)
    plain = typist.shot("plain.png")

    typist.compose("65e5")
    typist.nav("composition to leave the draft alone", panel="search", draft=4)
    if not changed(plain, typist.shot("compose.png"), FIELD):
        player.fail("the preedit is not painted; see compose.png")
    typist.key("Return")
    typist.draft("Enter to commit without submitting", 7, 7)

    typist.compose("672c")
    typist.keys("Left", "Down")
    typist.key("k", CONTROL)
    typist.key("Escape")
    typist.draft("Escape to cancel only the preedit, with shortcuts swallowed", 7, 7)

    typist.key("Left", SHIFT)
    typist.edit("Shift+Left to select one character", caret=4, anchor=7)
    typist.key("c", CONTROL)
    clipboard.expect(player, "Ctrl+C", "\u65E5")
    typist.draft("Copy to keep the text", 7, 4, 7)
    typist.key("x", CONTROL)
    typist.draft("Ctrl+X to cut the selection", 4, 4)
    clipboard.expect(player, "Ctrl+X", "\u65E5")
    typist.key("v", CONTROL)
    typist.draft("Ctrl+V to paste it back", 7, 7)

    clipboard.offer(player, SAMPLE)
    typist.key("a", CONTROL)
    typist.edit("Ctrl+A to select everything", caret=7, anchor=0)
    typist.key("v", CONTROL)
    typist.draft("a Unicode paste to replace the selection", BYTES, BYTES)
    unicode = typist.shot("unicode.png")

    typist.key("Home")
    typist.key("Right")
    typist.draft("one step over a combining accent", BYTES, len(ACCENTED.encode()))
    typist.key("End", SHIFT)
    typist.edit("Shift+End to extend the selection", caret=BYTES, anchor=len(ACCENTED.encode()))
    typist.key("c", CONTROL)
    clipboard.expect(player, "a partial Copy", SAMPLE[len(ACCENTED):])

    joined = len(JOINED.encode())
    typist.key("End")
    typist.key("Left", SHIFT)
    typist.edit("a joined emoji to select as one character", caret=BYTES - joined, anchor=BYTES)
    typist.key("x", CONTROL)
    clipboard.expect(player, "cutting the emoji", JOINED)
    typist.draft("the whole emoji to go", BYTES - joined, BYTES - joined)
    typist.key("v", CONTROL)
    typist.draft("the emoji to return", BYTES, BYTES)
    typist.key("BackSpace")
    typist.draft("Backspace to delete the whole emoji", BYTES - joined, BYTES - joined)
    typist.key("v", CONTROL)
    typist.draft("the emoji to return again", BYTES, BYTES)

    for refused in ("x" * 1025, "two\nlines"):
        clipboard.offer(player, refused)
        typist.key("v", CONTROL)
        player.sleep(0.3)
        typist.draft("an oversized or multi-line paste to change nothing", BYTES, BYTES)

    typist.press(*TEXT_START)
    typist.drag(*TEXT_END)
    typist.release(*TEXT_END)
    typist.edit("a pointer drag to select everything", caret=BYTES, anchor=0)
    if not changed(unicode, typist.shot("selection.png"), FIELD):
        player.fail("the selection is not painted; see selection.png")
    typist.click(*TEXT_START)
    typist.edit("a click to place the caret", caret=0, anchor=0)
    typist.shift_click(*TEXT_END)
    typist.edit("Shift+click to extend to the end", caret=BYTES, anchor=0)

    typist.right_click(*IN_FIELD)
    typist.menu("the edit menu", 2)
    typist.shot("edit-menu.png")
    typist.click(*HOME_RAIL)
    typist.edit("an outside click to close only the menu", menu=0, caret=BYTES, anchor=0)
    typist.draft("the search field to stay", BYTES)
    player.wait_for("the search popup to return", lambda: (typist.popup() or ())[:2] == FIELD[:2])

    typist.right_click(*IN_FIELD)
    typist.menu("the edit menu", 2)
    typist.key("Down")
    typist.edit("Down to highlight Cut", menu=2, item=1)
    typist.key("Return")
    typist.draft("Cut from the menu", 0, 0)
    typist.edit("the menu to close", menu=0)
    clipboard.expect(player, "the menu's Cut", SAMPLE)
    typist.key("v", CONTROL)
    typist.draft("the sample to return", BYTES, BYTES)

    typist.silent()
    typist.key("Return")
    typist.closed(page="search")
    typist.look("the confirmed search to be remembered", recent=1)


def use_menus(typist, clipboard):
    """Runs after a restart: the retained search, clip menus, a tooltip and toasts."""
    player = typist.player
    typist.browsing_only()
    typist.look("the confirmed search to survive the restart", recent=1, storage=1)
    typist.open_search()
    typist.key("Return")
    typist.closed(page="search")
    typist.click(*HOME_RAIL)
    typist.nav("Home from the rail", page="home")

    typist.right_click(*FIRST_CARD)
    typist.menu("the clip menu", 1)
    typist.shot("clip-menu.png")
    typist.click(*FAR_CARD)
    typist.edit("an outside click to close the menu", menu=0)
    player.wait_for("the menu window to go", lambda: typist.popup() is None)
    player.sleep(0.2)
    typist.silent()
    typist.right_click(*EMPTY)
    player.sleep(0.2)
    typist.edit("no menu on empty space", menu=0)

    typist.right_click(*FIRST_CARD)
    typist.menu("the clip menu", 1)
    typist.key("Return")
    typist.nav("the menu to queue the clip", queued=1, first=0)
    typist.edit("a toast for the queued clip", menu=0, toast=1)
    typist.shot("toast.png")
    for downs, wanted in ((1, {"saved": 1}), (2, {"liked": 1})):
        typist.key("F10", SHIFT)
        typist.menu("Shift+F10 to open the clip menu", 1)
        for step in range(1, downs + 1):
            typist.key("Down")
            typist.edit("Down to move the highlight", item=step)
        typist.key("Return")
        typist.look("the menu to mark the focused clip", **wanted)
    typist.menu_key()
    typist.menu("the menu key to open the clip menu", 1)
    typist.key("Escape")
    typist.edit("Escape to close the menu", menu=0)
    typist.silent()

    typist.send(MOTION, *SETTINGS_BUTTON)
    typist.edit("a tooltip on the settings button", tip=CHROME_SETTINGS)
    typist.shot("tooltip.png")
    typist.send(MOTION, *EMPTY)
    typist.edit("the tooltip to leave", tip=-1)
    player.wait_for("the toast to expire", lambda: (found := parse_edit(
        player.get("user-data/blood-edit"))) and not found.toast, 5)


def read_tree(typist, address):
    """Keyboard focus and the AT-SPI tree, which never repeats typed or remembered text."""
    player = typist.player
    typist.browsing_only()
    access = Accessibility(player, address)
    player.wait_for("the accessibility service", lambda: parse_string(access.property(access.ROOT, "Name")))
    names = access.showing("the grid and controls", "Big Buck Bunny meadow", "Settings")
    counted = re.search(r"<(?:int32 )?(\d+)>", access.property(access.ROOT, "ChildCount") or "")
    if not counted or int(counted[1]) != len(access.children()) or not 0 < int(counted[1]) <= 48:
        player.fail("the accessibility child count does not match its bounded child list")
    if not access.role(names["Settings"]):
        player.fail("the Settings control has no accessibility role")

    state = access.call(names["Big Buck Bunny meadow"], "org.a11y.atspi.Accessible.GetState")
    if not has_state(state, ATSPI_FOCUSED):
        player.fail("the first card does not start with accessibility focus")
    before = typist.shot("unfocused.png")
    # Backwards from the first card goes straight to Settings, the last control.
    typist.key("Tab", SHIFT)
    access.focused("Settings")
    if not changed(before, typist.shot("focus.png"), SETTINGS_AREA):
        player.fail("the focused control has no visible ring; see focus.png")
    for _ in range(2):
        typist.key("Return")
        typist.nav("Enter on the focused control to open settings", panel="settings")
        typist.escape()

    typist.open_search()
    entry = access.focused("Search offline videos")
    if "entry" not in (access.role(entry) or ""):
        player.fail("the search field is not exposed as an entry")
    typist.type_text("qzx")
    typist.draft("typed text", 3, 3)
    names = access.showing("the search field", "Search offline videos")
    if any("qzx" in name or "\u65E5" in name for name in names):
        player.fail("the accessibility tree repeats typed or remembered text")
    typist.menu_key()
    typist.edit("the menu key to open the edit menu", menu=2)
    access.showing("the menu items", "Copy", "Cut", "Paste", "Select all")
    typist.key("Escape")
    typist.edit("Escape to close the menu", menu=0)
    typist.draft("the search field to stay", 3, 3)
    typist.escape()
    typist.silent()


@contextlib.contextmanager
def accessibility_bus_named(address):
    os.environ["GTV_BLOOD_A11Y_BUS"] = address
    try:
        yield
    finally:
        os.environ.pop("GTV_BLOOD_A11Y_BUS", None)


def retained(profile):
    """The confirmed search must be on disk byte for byte; the file's text is never printed."""
    path = profile / "state.txt"
    if not path.is_file() or f"recent={SAMPLE}".encode() not in path.read_bytes().split(b"\n"):
        raise BenchError("the confirmed Unicode search was not retained intact in the temporary profile")


def input_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on the first failed check."""
    output_name = private_environment()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("input-smoke needs a new, empty directory so nothing gets overwritten")
    images, profile = [], make_profile("input")
    clipboard = Clipboard()

    with x_display() as (x11, display), private_bus() as address:
        menu_keycode = x11.XKeysymToKeycode(display, EXTRA_KEYS["Menu"])

        def run(steps, argument, bus=contextlib.nullcontext()):
            with player_environment(profile), bus:
                player = Player("demo", executable)
            with player:
                typist = Typist(player, x11, display, output_name, output, images)
                typist.surface(SIZE)
                steps(typist, argument)
                typist.quit()
                if "\u65E5" in player.stderr():
                    raise BenchError("the player logged typed or pasted text")
            retained(profile)

        try:
            run(edit_text, clipboard)
            run(use_menus, clipboard)
            clipboard.close()
            run(read_tree, address, accessibility_bus_named(address))
        finally:
            clipboard.close()
    passed = ("type compose-commit compose-cancel compose-swallows-keys grapheme-selection copy cut paste "
              "unicode paste-refusal drag-select shift-click edit-menu outside-dismiss confirmed-search "
              "restart no-autoplay clip-menu shift-f10 toast tooltip keyboard-focus at-spi-tree "
              "no-private-text quit").split()
    # Never claimed where Shift+F10 had to stand in for it.
    if menu_keycode:
        passed.append("menu-key")
    return {"arm": "demo", "size": "{}x{}".format(*SIZE), "passed": passed, "images": images}
