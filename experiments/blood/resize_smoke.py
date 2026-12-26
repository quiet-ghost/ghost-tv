"""Resizes the offline demo faster than it can repaint and checks every picture for stale pixels.

The launcher's working directory holds offline/. Each of the two players is briefly stopped while
Sway resizes its window, so the screen shows exactly what the X server holds before any repaint.
The pointer is a Wayland virtual pointer on the private compositor, so clicks take the real path.
"""

import contextlib
import json
import os
import signal
import socket
import struct
import time
from pathlib import Path

import bench
from bench import BenchError, Player, private_session, screenshot
from demo_smoke import FIRST_CARD, SIZE, Demo, x_display
from nav_smoke import popup_box
from smoke import KEY_DOWN, KEY_UP

SMALL, BIG, TALL, WIDE = (820, 620), (1200, 680), (620, 700), (1240, 430)
# The picture for each client size, and the mini player's in its default lower right corner.
WATCH = {BIG: (252, 76, 568, 320), TALL: (84, 72, 504, 284), WIDE: (256, 72, 451, 254),
         SMALL: (84, 72, 704, 396)}
MINI = {size: (size[0] - 376, size[1] - 219, 360, 203) for size in (SIZE, SMALL, BIG, TALL, WIDE)}
# The mini picture at BIG once dragged to the upper left.
SNAPPED = (248, 120, 360, 203)
# Left, top and width of the command palette; its height follows its rows.
PALETTE = {SMALL: (70, 48, 680), BIG: (260, 48, 680), TALL: (8, 50, 604), WIDE: (280, 35, 680)}
# The first two recommendation thumbnails beside the picture.
CARDS = {BIG: ((840, 104, 144, 81), (840, 197, 144, 81)),
         WIDE: ((810, 72, 168, 94), (810, 182, 168, 94))}
# The player's own page colour. A scrim may darken it, while bare compositor output is black.
BASE = (0x19, 0x17, 0x24)
CONTROL = 4
# Longer than Sway waits for a client before it shows a resize anyway.
STALL_S = 0.3


class VirtualPointer:
    """A pointer device on the private compositor, spoken in plain Wayland to need no extra tool."""

    def __init__(self):
        private_session()
        self.socket = socket.socket(socket.AF_UNIX)
        self.buffer, self.last_id = b"", 1
        try:
            self.socket.settimeout(2)
            self.socket.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))
            registry = self._new_id()
            self._send(1, 1, struct.pack("=I", registry))
            interface = b"zwlr_virtual_pointer_manager_v1\0"
            found = [body[:4] for sender, opcode, body in self._roundtrip()
                     if sender == registry and opcode == 0 and body[8:8 + len(interface)] == interface]
            if not found:
                raise BenchError("the private Sway offers no virtual pointer; no pointer input was sent")
            manager = self._new_id()
            padded = interface + bytes(-len(interface) % 4)
            self._send(registry, 0, found[0] + struct.pack("=I", len(interface)) + padded
                       + struct.pack("=II", 1, manager))
            self.device = self._new_id()
            self._send(manager, 0, struct.pack("=II", 0, self.device))
            self._roundtrip()
        except BaseException:
            self.socket.close()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.socket.close()

    def _new_id(self):
        self.last_id += 1
        return self.last_id

    def _send(self, target, opcode, body=b""):
        self.socket.sendall(struct.pack("=II", target, (8 + len(body)) << 16 | opcode) + body)

    def _read(self):
        while len(self.buffer) < 8 or len(self.buffer) < struct.unpack_from("=I", self.buffer, 4)[0] >> 16:
            chunk = self.socket.recv(4096)
            if not chunk:
                raise BenchError("the private Sway closed the virtual pointer")
            self.buffer += chunk
        sender, word = struct.unpack_from("=II", self.buffer)
        body, self.buffer = self.buffer[8:word >> 16], self.buffer[word >> 16:]
        return sender, word & 0xFFFF, body

    def _roundtrip(self):
        done, events = self._new_id(), []
        self._send(1, 0, struct.pack("=I", done))
        while True:
            event = self._read()
            if event[0] == done:
                return events
            if event[:2] == (1, 0):
                raise BenchError("the private Sway refused a virtual pointer request")
            events.append(event)

    def _event(self, opcode, *values):
        stamp = int(time.monotonic() * 1000) & 0xFFFFFFFF
        self._send(self.device, opcode, struct.pack(f"={len(values) + 1}I", stamp, *values))
        self._send(self.device, 4)
        self._roundtrip()

    def move(self, x, y):
        self._event(1, x, y, *SIZE)

    def button(self, down):
        # BTN_LEFT.
        self._event(2, 0x110, int(down))


@contextlib.contextmanager
def stalled(demo, executable):
    """Stops this run's own player, so nothing it draws can hide what the server shows."""
    player = demo.player
    proc = player.proc
    if (proc.poll() is not None or demo.view["pid"] != proc.pid
            or Path(f"/proc/{proc.pid}/exe").resolve() != Path(executable).resolve()):
        player.fail("cannot identify the fixture player; it was not stopped")
    try:
        proc.send_signal(signal.SIGSTOP)
        yield
    finally:
        proc.send_signal(signal.SIGCONT)


def count(mask):
    return mask.histogram()[255]


def differing(first, second):
    """A mask of the pixels where any channel differs."""
    from PIL import ImageChops

    red, green, blue = ImageChops.difference(first, second).split()
    return ImageChops.lighter(ImageChops.lighter(red, green), blue).point(lambda v: 255 if v else 0)


def tiled(image, sizes):
    """Offsets where the window's top left shows up again one earlier window size away."""
    from PIL import ImageChops

    found = []
    offsets = {(0, width) for width, _ in sizes} | {(1, height) for _, height in sizes}
    for axis, offset in sorted(offsets):
        left, top = (offset, 0) if axis == 0 else (0, offset)
        # The rail and the header: chrome the native video never covers.
        for width, height in ((56, 300), (210, 44)):
            width, height = min(width, image.width - left), min(height, image.height - top)
            if min(width, height) < 40:
                continue
            patch = image.crop((0, 0, width, height))
            again = image.crop((left, top, left + width, top + height))
            # A flat patch would match any other flat patch.
            if patch.getcolors(10) is None and ImageChops.difference(patch, again).getbbox() is None:
                found.append(f"{'xy'[axis]}={offset}")
                break
    return found


class Run:
    """One demo player and the evidence its resizes leave in the output folder."""

    def __init__(self, demo, pointer, executable, output, output_name, report):
        self.demo, self.pointer, self.executable = demo, pointer, executable
        self.output, self.output_name, self.report = output, output_name, report

    def capture(self, name):
        image = screenshot(self.output_name, self.output / name, self.demo.view)
        image.save(self.output / name)
        if name not in self.report["images"]:
            self.report["images"].append(name)
        return image

    def park(self):
        """Keeps hover styling and the cursor out of compared pictures."""
        self.pointer.move(SIZE[0] - 1, SIZE[1] - 1)

    def stable(self, name):
        previous = None
        limit = time.monotonic() + 1.5
        while True:
            self.demo.player.sleep(0.12)
            image = self.capture(name)
            if previous is not None and previous.tobytes() == image.tobytes():
                return image
            if time.monotonic() > limit:
                self.demo.player.fail(f"the paused picture never settled; see {name}")
            previous = image

    def click(self, x, y):
        self.pointer.move(x - 2, y)
        self.pointer.move(x, y)
        self.demo.player.sleep(0.05)
        self.pointer.button(True)
        self.pointer.button(False)

    def drag(self, start, end):
        self.pointer.move(start[0] - 2, start[1])
        self.pointer.move(*start)
        self.demo.player.sleep(0.05)
        self.pointer.button(True)
        self.pointer.move((start[0] + end[0]) // 2, (start[1] + end[1]) // 2)
        self.pointer.move(*end)
        self.demo.player.sleep(0.05)
        self.pointer.button(False)

    def resize(self, size):
        bench.swaymsg(f"[con_id={self.demo.view['id']}] floating enable, resize set width {size[0]} px "
                      f"height {size[1]} px, move position 0 px 0 px")
        self.demo.surface(size)
        outer, inner = self.demo.view["rect"], self.demo.view["window_rect"]
        # Pointer positions are given as client pixels.
        if (outer["x"] + inner["x"], outer["y"] + inner["y"]) != (0, 0):
            self.demo.player.fail("Sway did not keep the window at the output's corner")

    def settled(self, view, rect):
        return self.demo.settled(view, f"the {view} picture at {rect}",
                                 lambda s: (s.x, s.y, s.w, s.h) == rect, loads=1)

    def stall(self, name, before, sizes):
        """Resizes through `sizes` with the player stopped and checks what no repaint has covered."""
        from PIL import Image, ImageChops

        demo, target = self.demo, sizes[-1]
        with stalled(demo, self.executable):
            for size in sizes:
                self.resize(size)
                # Sway's tree runs ahead of the X server, and a resize sent too soon merges with the next.
                demo.player.wait_for(f"the X window to reach {size} while the player is stopped",
                                     lambda: demo.geometry(demo.window)[0][2:] == size, 1)
                demo.player.sleep(0.05)
            time.sleep(STALL_S)
            children = [box for box, shown in map(demo.geometry, demo.children(demo.window)) if shown]
            image = self.capture(f"during-{name}.png")
        # Only what every size along the way covered may have kept its old pixels.
        mask = Image.new("L", image.size, 255)
        widths, heights = zip(before, *sizes)
        mask.paste(0, (0, 0, min(widths), min(heights)))
        for x, y, width, height in children:
            mask.paste(0, (x, y, x + width, y + height))
        exposed = count(mask)
        if not exposed:
            demo.player.fail(f"{name} exposed nothing, so it checks nothing")
        histogram = image.histogram(mask)
        colour = tuple(max(range(256), key=histogram[c * 256:(c + 1) * 256].__getitem__) for c in range(3))
        foreign = count(ImageChops.multiply(differing(image, Image.new("RGB", image.size, colour)), mask))
        safe = max(colour) > 2 and all(found <= base + 2 for found, base in zip(colour, BASE))
        repeats = tiled(image, (before, *sizes[:-1]))
        self.report["during"].append(
            {"name": name, "from": "{}x{}".format(*before), "to": "{}x{}".format(*target),
             "exposed_px": exposed, "foreign_px": foreign, "colour": "#%02x%02x%02x" % colour,
             "tiled": repeats, "image": f"during-{name}.png"})
        if foreign or repeats or not safe:
            self.report["corrupt"].append(f"during-{name}.png")

    def compare(self, name, reference):
        """A settled picture must match an earlier one at this size everywhere outside the video."""
        state = self.demo.state()
        self.park()
        image = self.stable(f"after-{name}.png")
        mask = differing(image, reference)
        mask.paste(0, (state.x, state.y, state.x + state.w, state.y + state.h))
        stale = count(mask)
        self.report["after"].append({"name": name, "stale_px": stale, "image": f"after-{name}.png"})
        if stale:
            self.report["corrupt"].append(f"after-{name}.png")

    def recommendations(self, image, size, name):
        first, second = CARDS[size]
        aligned = all(image.crop((x, y, x + w, y + h)).getcolors(15) is None
                      and image.crop((x - 12, y, x - 3, y + h)).getcolors(4) is not None
                      for x, y, w, h in (first, second))
        x, y, width, height = first
        if not aligned or image.crop((x, y + height + 2, x + width, second[1] - 2)).getcolors(4) is None:
            self.demo.player.fail(f"the recommendations are not where the layout puts them; see {name}")

    def start(self):
        """Plays the first card and pauses, so every later picture of one size is the same."""
        demo, player = self.demo, self.demo.player
        demo.surface(SIZE)
        self.park()
        demo.expect("the offline collection", view="browse", loads=0)
        # The new pointer device reaches Xwayland a moment after the compositor.
        player.sleep(0.2)
        self.click(*FIRST_CARD)
        demo.settled("watch", item=0, loads=1)
        player.wait_playing()
        demo.evidence(0)
        demo.key("k")
        player.wait_for("pause", lambda: player.get("pause") is True)
        self.park()
        # The pause feedback has to leave before pictures can be compared.
        player.sleep(0.5)
        return demo.entry()

    def finish(self, entry):
        demo = self.demo
        if demo.entry() != entry or demo.state().loads != 1:
            demo.player.fail("resizing replaced or reloaded the playing file")
        demo.key("q", quits=True)
        demo.player.wait_exit()


def watch_resizes(run):
    entry = run.start()
    references = {}
    for name, size in (("small", SMALL), ("big", BIG)):
        run.resize(size)
        run.settled("watch", WATCH[size])
        run.park()
        references[size] = run.stable(f"ref-{name}.png")
    run.recommendations(references[BIG], BIG, "ref-big.png")

    def transition(name, before, sizes):
        run.stall(name, before, sizes)
        run.settled("watch", WATCH[sizes[-1]])
        run.compare(name, references[sizes[-1]])

    run.resize(SMALL)
    run.settled("watch", WATCH[SMALL])
    transition("grow", SMALL, (BIG,))
    for name, size in (("tall", TALL), ("wide", WIDE)):
        run.resize(size)
        run.settled("watch", WATCH[size])
        run.park()
        references[size] = run.stable(f"ref-{name}.png")
    transition("wide-tall", WIDE, (TALL,))
    transition("tall-wide", TALL, (WIDE,))
    transition("shrink-grow", WIDE, (SMALL, TALL, BIG))

    # Live resizes, captured without waiting for the player.
    sizes = (SMALL, TALL, BIG, WIDE, SMALL, BIG)
    seen = [BIG]
    for index, size in enumerate(sizes):
        run.resize(size)
        name = f"churn-{index}.png"
        repeats = tiled(run.capture(name), [other for other in seen if other != size])
        seen.append(size)
        run.report["churn"].append({"size": "{}x{}".format(*size), "tiled": repeats, "image": name})
        if repeats:
            run.report["corrupt"].append(name)
    run.settled("watch", WATCH[BIG])
    run.compare("churn", references[BIG])
    run.finish(entry)


def overlay_resizes(run):
    demo, player = run.demo, run.demo.player
    entry = run.start()
    demo.key("i")
    run.settled("mini", MINI[SIZE])
    run.resize(BIG)
    run.settled("mini", MINI[BIG])
    run.park()
    reference = run.stable("ref-mini.png")
    run.resize(SMALL)
    run.settled("mini", MINI[SMALL])
    run.stall("mini", SMALL, (BIG,))
    run.settled("mini", MINI[BIG])
    run.compare("mini", reference)

    # Away and back by the header, so the moved native window must leave nothing behind.
    for start, end, rect in ((MINI[BIG], (300, 130), SNAPPED), (SNAPPED, (900, 600), MINI[BIG])):
        run.drag((start[0] + 40, start[1] - 24), end)
        run.settled("mini", rect)
    run.compare("dragged", reference)

    def palette(size, name):
        left, top, width = PALETTE[size]
        x, y = MINI[size][:2]

        def placed():
            box = popup_box(demo)
            return box if (box and box[:3] == (left, top, width) and top + box[3] <= size[1]
                           and demo.frame_at() == (x, y - 48)) else None

        box = player.wait_for(f"the palette and mini player to fit {size}", placed)
        player.sleep(0.2)
        image = run.capture(name)
        area = (left, top, left + width, top + box[3])
        if image.crop(area).getcolors(8) is not None:
            player.fail(f"the palette is blank; see {name}")
        return box, area

    run.resize(SMALL)
    run.settled("mini", MINI[SMALL])
    code = demo.x11.XKeysymToKeycode(demo.display, ord("k"))
    demo.send(KEY_DOWN, detail=code, state=CONTROL)
    demo.send(KEY_UP, detail=code, state=CONTROL)
    palette(SMALL, "palette-small.png")
    run.stall("palette", SMALL, (BIG,))
    for size, name in ((BIG, "palette-big.png"), (TALL, "palette-tall.png"), (WIDE, "palette-wide.png")):
        if size != BIG:
            run.resize(size)
        box, area = palette(size, name)

    # The pointer must reach a popup row through the popup's own window. Only the right half is
    # compared, as the screenshot holds the cursor too.
    half = (area[0] + box[2] // 2, *area[1:])
    plain = run.capture("palette-wide.png").crop(half)
    run.pointer.move(box[0] + 100, box[1] + 148)
    run.pointer.move(box[0] + 102, box[1] + 150)
    player.wait_for("the hovered palette row to light up",
                    lambda: run.capture("palette-hover.png").crop(half).tobytes() != plain.tobytes())
    demo.key("Escape")
    player.wait_for("the palette window to go", lambda: demo.windows() == demo.kept)

    x, y, width, height = MINI[WIDE]
    run.click(x + width // 2, y + height // 2)
    run.settled("watch", WATCH[WIDE])
    run.park()
    run.recommendations(run.stable("expanded.png"), WIDE, "expanded.png")

    # The strip's play button, where the resized layout puts it.
    x, y, width, height = WATCH[WIDE]
    for paused in (False, True):
        run.click(x + 13, y + height + 8 + 40)
        player.wait_for(f"the play button to set pause={paused}", lambda: player.get("pause") is paused)
    run.finish(entry)


def resize_smoke(executable: str, output: Path) -> dict:
    """Saves PNGs into the empty `output`; raises BenchError on a failed check or a stale picture."""
    _, output_name = private_session()
    if not output.is_dir() or any(output.iterdir()):
        raise BenchError("resize-smoke needs a new, empty directory so nothing gets overwritten")
    report = {"during": [], "after": [], "churn": [], "corrupt": [], "images": []}
    for workflow in (watch_resizes, overlay_resizes):
        with VirtualPointer() as pointer, x_display() as (x11, display), Player("demo", executable) as player:
            workflow(Run(Demo(player, x11, display), pointer, executable, output, output_name, report))
    # Kept beside the pictures, so a failed run still has its counts.
    (output / "report.json").write_text(json.dumps(report))
    if report["corrupt"]:
        worst = max((found["foreign_px"] for found in report["during"]), default=0)
        stale = max((found["stale_px"] for found in report["after"]), default=0)
        raise BenchError(
            f"stale or repeated pixels in {', '.join(report['corrupt'])} (up to {worst} foreign pixels "
            f"before a repaint, {stale} after); see report.json"
        )
    passed = ("grow tall-wide wide-tall shrink-grow live-churn mini palette native-child-move "
              "video-alignment recommendation-alignment overlay-alignment keyboard pointer same-entry")
    return {"arm": "demo", "size": "{}x{}".format(*SIZE), "passed": passed.split(), **report}
