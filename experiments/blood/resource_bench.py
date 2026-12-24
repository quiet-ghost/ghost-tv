"""One short offline resource sample of the provider player: idle, a mock live stream, resizes, pause.

`resource_bench` runs inside the launcher's private Sway session. Per-process figures come from
`ProcessSampler`, whole-board ones from `bench.gpu_sample`; the two are never mixed.
"""

import os
import stat
import time
from pathlib import Path

import bench
from bench import BenchError, overlay_status, private_session
from demo_smoke import RESIZED, SIZE, box
from process_metrics import ProcessSampler
from provider_smoke import (CARD_X, CARD_Y, StandIns, case_home, helpers_alive, mocks,
                            provider_player)

# Seconds from before the player starts; the launcher's own cap for this run is 19.5.
PLAYER_CAP = 17.5
STEP = 0.5
IDLE_S, WARMUP_S, PLAYING_S, SETTLED_S, PAUSED_S = 1.5, 1.0, 2.0, 1.0, 1.5
CYCLES, RESIZE_STEP_S = 3, 0.35
METRICS = ("pss_kib", "rss_kib", "gpu_sm_pct", "gpu_decode_pct", "vram_mib")
# The compositor and Xwayland serve the player but are not the application.
APP = ("player", "relay", "broker_harness")
GPU_DEVICE = Path("/dev/nvidia0")


def gpu_device_present(device=GPU_DEVICE):
    try:
        return stat.S_ISCHR(device.stat().st_mode)
    except OSError:
        return False


def relay_pid(root, proc=Path("/proc")):
    """The one ffmpeg that is a direct child of `root`, else None; reads no other process."""
    found = []
    for listing in (proc / str(root) / "task").glob("*/children"):
        try:
            children = listing.read_text().split()
        except OSError:
            continue
        for child in children:
            try:
                name = (proc / child / "comm").read_text().strip()
            except OSError:
                continue
            if name == "ffmpeg":
                found.append(int(child))
    return found[0] if len(found) == 1 else None


def cpu_ticks(pids):
    found = {}
    for label, pid in pids.items():
        try:
            found[label] = bench.cpu_ticks(pid)
        except BenchError:
            # The relay may reach the end of its clip; the other figures still stand.
            found[label] = None
    return found


def cpu_percent(before, after, seconds):
    """Percent of one core for each label, and for the application when all its parts are known."""
    hz = os.sysconf("SC_CLK_TCK")
    used = {}
    for label, start in before.items():
        end = after.get(label)
        known = start is not None and end is not None and seconds > 0
        used[label] = round((end - start) * 100 / hz / seconds, 1) if known else None
    parts = [used[label] for label in APP if label in used]
    if "player" in used:
        used["app"] = None if None in parts else round(sum(parts), 1)
    return used


def counters(view):
    player, state = view.player, view.state()
    return {
        "media_s": player.get("time-pos"),
        "dropped": player.get("frame-drop-count"),
        "decoder_dropped": player.get("decoder-frame-drop-count"),
        "paints": state.paints if state else None,
        "overlay_calls": overlay_status(player)[1],
    }


def change(before, after):
    return None if before is None or after is None else round(after - before, 3)


class Meter:
    """One ProcessSampler and the named stretches of its captures."""

    def __init__(self, sampler, pids, launched, board):
        self.sampler, self.pids, self.launched, self.board = sampler, pids, launched, board
        self.count = 0
        self.phases = {}

    def begin(self, name):
        self.name, self.first = name, self.count
        self.at, self.readings = [], []
        self.ticks, self.started = cpu_ticks(self.pids), time.monotonic()
        self.capture()

    def capture(self, board=False):
        self.sampler.capture()
        self.count += 1
        self.at.append(round(time.monotonic() - self.launched, 3))
        # Without the device no GPU tool is run at all.
        if board and self.board:
            self.readings.append(bench.gpu_sample())

    def end(self):
        seconds = time.monotonic() - self.started
        board = {}
        for index, key in enumerate(bench.GPU_KEYS):
            board[key] = bench.mean([row[index] for row in self.readings if row])
        phase = self.phases[self.name] = {
            "captures": [self.first, self.count - 1],
            "at_s": self.at,
            "seconds": round(seconds, 3),
            "cpu_pct": cpu_percent(self.ticks, cpu_ticks(self.pids), seconds),
            "board": board | {"readings": sum(row is not None for row in self.readings)},
        }
        return phase

    def steady(self, name, player, seconds):
        self.begin(name)
        start = time.monotonic()
        for step in range(1, round(seconds / STEP) + 1):
            player.sleep(max(0.0, start + step * STEP - time.monotonic()))
            # One board reading a second, away from the phase's edges.
            self.capture(board=step % 2 == 1)
        return self.end()


def played(view, meter, name, seconds):
    """A steady phase with the player's own counters across it."""
    before = counters(view)
    phase = meter.steady(name, view.player, seconds)
    after = counters(view)
    phase.update({key: change(before[key], after[key]) for key in before})
    return phase


def phase_stats(values):
    """Unread endpoints stay unknown; `observed_delta` spans only the readings that exist."""
    known = [value for value in values if value is not None]
    first, last = (values[0], values[-1]) if values else (None, None)
    return {
        "start": first,
        "end": last,
        "peak": max(known) if known else None,
        "delta": change(first, last),
        "mean": bench.mean(known),
        "readings": len(known),
        "observed_delta": change(known[0], known[-1]) if len(known) >= 2 else None,
    }


def attach(phases, summary):
    """Cuts a meter's sample lists into its phases."""
    for phase in phases.values():
        first, last = phase["captures"]
        phase["processes"] = {
            label: {
                metric: phase_stats(metrics[metric]["samples"][first:last + 1])
                for metric in METRICS if metric in metrics
            }
            for label, metrics in summary.items()
        }


def against_idle(phases):
    idle = phases["idle"]["processes"]
    for name, phase in phases.items():
        if name == "idle":
            continue
        for label, metrics in phase["processes"].items():
            for metric, found in metrics.items():
                baseline = idle.get(label, {}).get(metric, {}).get("mean")
                found["mean_vs_idle"] = change(baseline, found["mean"])


def sign_in(view):
    """The mock Twitch sign-in, ending on its live list with every helper for it finished."""
    view.key("a")
    view.expect_status("the service picker", dialog=1)
    view.key("Down")
    view.key("Return")
    view.expect_status("the Twitch sign-in methods", dialog=2)
    view.key("Return")
    view.expect_status("the mock sign-in to load Following", lambda s: s.cards >= 6 and s.art >= s.cards,
                       6, phase=2, signed=1, dialog=0)
    view.nav("the Twitch side", mode="tw")
    view.idle(0)


def resize(view, size, fits):
    """Resizes the private window and returns how long the video took to follow, in ms."""
    began = time.monotonic()
    bench.swaymsg(f"[con_id={view.view['id']}] floating enable, "
                  f"resize set width {size[0]} px height {size[1]} px")
    view.surface(size)
    view.settled("watch", "the video to follow the window to {}x{}".format(*size), fits, loads=1)
    return round((time.monotonic() - began) * 1000)


def resize_cycles(view, meter):
    full = box(view.settled("watch", loads=1))

    def shrunk(state):
        left, top, right, bottom = box(state)
        inside = left >= 0 and top >= 0 and right <= RESIZED[0] and bottom <= RESIZED[1]
        return inside and box(state) != full

    steps = [(RESIZED, shrunk), (SIZE, lambda state: box(state) == full)] * CYCLES
    resizes = []
    before = counters(view)
    meter.begin("resize")
    start = time.monotonic()
    for number, (size, fits) in enumerate(steps, 1):
        resizes.append({"size": "{}x{}".format(*size), "settle_ms": resize(view, size, fits)})
        view.player.sleep(max(0.0, start + number * RESIZE_STEP_S - time.monotonic()))
        meter.capture(board=number % 3 == 0)
    phase = meter.end()
    after = counters(view)
    phase.update({key: change(before[key], after[key]) for key in before})
    phase["resizes"] = resizes


def measure(view, launched, servers, board):
    player = view.player
    view.expect_status("the signed-out start", timeout=6, cards=0, play=0, signed=0, dialog=0)
    view.idle(0)
    player.sleep(0.5)
    base_pids = {"player": player.proc.pid, "broker_harness": os.getpid()} | servers
    with ProcessSampler(base_pids) as sampler:
        idle = Meter(sampler, base_pids, launched, board)
        idle.steady("idle", player, IDLE_S)
        idle_summary = sampler.summary()
    attach(idle.phases, idle_summary)

    sign_in(view)
    view.click(CARD_X[0], CARD_Y)
    view.playing(1)
    view.settled("watch", loads=1)
    if not str(player.get("path")).startswith("fdclose://"):
        player.fail("the mock live stream did not arrive through an inherited pipe")
    entry = view.entry()
    relay = player.wait_for("the mock relay process", lambda: relay_pid(os.getpid()), 2)
    hwdec = player.get("hwdec-current")

    # A second sampler, because the relay does not exist while idle.
    pids = base_pids | {"relay": relay}
    with ProcessSampler(pids) as sampler:
        active = Meter(sampler, pids, launched, board)
        # Start-up work is not part of steady playback.
        player.sleep(WARMUP_S)
        playing = played(view, active, "playing", PLAYING_S)
        if playing["media_s"] is None or playing["media_s"] < PLAYING_S / 2:
            player.fail(f"playback stalled: {playing['media_s']} s of video in {PLAYING_S} s")
        resize_cycles(view, active)
        player.sleep(0.3)
        played(view, active, "settled", SETTLED_S)
        player.command("set_property", "pause", True)
        player.wait_for("pause", lambda: player.get("pause") is True)
        player.sleep(0.3)
        paused = played(view, active, "paused", PAUSED_S)
        if player.get("pause") is not True or paused["media_s"] is None or abs(paused["media_s"]) > 0.1:
            player.fail("did not stay paused through the paused sample")
        active_summary = sampler.summary()
    attach(active.phases, active_summary)

    if view.entry() != entry or view.state().loads != 1:
        player.fail("the stream was loaded again during the run")
    phases = idle.phases | active.phases
    against_idle(phases)
    return {
        "hwdec": hwdec,
        "phases": phases,
        "meters": {"idle": idle_summary, "active": active_summary},
    }


def notes(servers, board):
    found = [
        "broker_harness is one process: the session broker plus this benchmark's polling and sampling",
        "app is player + relay + broker_harness, never compositor or Xwayland; idle has no relay",
        "the relay is a stand-in ffmpeg reading a synthetic local clip, not a streaming service",
        "null means unavailable, not zero; rss_hwm_kib covers a process's whole life",
        "app GPU totals are often null (every helper needs a GPU context): inspect the player's",
        "any capture, the first too, may lack a GPU reading: check the readings counts",
        "delta needs both endpoints; observed_delta spans the first to last numeric reading",
        "phase captures index the sample lists of the idle meter for idle and the active meter otherwise",
        "one short run can neither show nor rule out a leak",
    ]
    if board:
        found.append("board readings cover all of GPU 0, including other clients")
    else:
        found.append("no NVIDIA device: no GPU tool was run and board readings are null")
    if "xwayland" not in servers:
        found.append("Xwayland was not found, so it is not measured")
    return found


def resource_bench(executable: str) -> dict:
    """Raises BenchError when the mock stream does not play, resize or pause as expected."""
    compositor, _ = private_session()
    xwayland = bench.find_xwayland(os.getpid())
    servers = {"compositor": compositor} | ({"xwayland": xwayland} if xwayland else {})
    board = gpu_device_present()
    gl = bench.gl_class()
    with case_home("resources") as home:
        host = StandIns()
        launched = time.monotonic()
        with provider_player(executable, mocks(home), limit=launched + PLAYER_CAP,
                             activate=host.activate, mock_copy=host.mock_copy) as view:
            measured = measure(view, launched, servers, board)
            view.quit()
            seconds = round(time.monotonic() - launched, 1)
    cleanup = time.monotonic() + 1
    while helpers_alive():
        if time.monotonic() > cleanup:
            raise BenchError("resource-bench: helpers outlived the session")
        time.sleep(0.05)
    return {
        "arm": "resources",
        "size": "{}x{}".format(*SIZE),
        "resized": "{}x{}".format(*RESIZED),
        "tools": "mock",
        "gl": gl,
        "gpu_device": board,
        "seconds": seconds,
        **measured,
        "notes": notes(servers, board),
    }
