"""Measures one player in the launcher's private Sway session; smoke.py drives it through this too.

Callers must have replaced os.environ with that session's and made a profile holding
fixture.mp4 the working directory.
"""

import contextlib
import fcntl
import json
import math
import os
import re
import socket
import statistics
import struct
import subprocess
import tempfile
import time
from pathlib import Path

from process_metrics import ProcessSampler

ARMS = ("blood", "hidden", "visible", "rust", "mpv")
SIZE = (1280, 720)
# Output width, height and Hz, then the player's client width and height.
CASES = {
    "small": (1280, 720, 60, 1280, 720),
    "window60": (3840, 2160, 60, 2560, 1440),
    "window144": (3840, 2160, 144, 2560, 1440),
    "uhd144": (3840, 2160, 144, 3840, 2160),
}
BLOOD_FLAGS = {"blood": ("--no-overlay",), "hidden": (), "visible": ("--show-controls",)}
OVERLAY_VISIBLE = {
    "blood": {"playing": False, "paused": False},
    "hidden": {"playing": False, "paused": True},
    "visible": {"playing": True, "paused": True},
}
# Idle use of GPU 0 above this means something else is loading the device.
NOISY_GPU_PCT = 10
GPU_KEYS = ("gpu_util_pct", "decoder_util_pct", "power_w")
WARMUP, SAMPLES, SETTLE = 3.0, 4, 1.0
# Keeps every visible run under 20 s, cleanup included.
CAP = 17.5
MPV_OPTIONS = (
    "--no-config", "--ytdl=no", "--load-scripts=no", "--osc=no", "--input-default-bindings=no",
    "--input-vo-keyboard=no", "--input-builtin-drag-and-drop=no", "--hwdec=auto-safe", "--vo=gpu",
    "--gpu-api=opengl", "--gpu-context=x11egl", "--keepaspect=yes", "--mute=yes", "--ao=null",
    "--dump-stats=stats.txt", "--no-border", "--no-input-terminal",
    "--msg-level=all=error",
)
XRANDR_CURRENT = re.compile(r"^[ \t]+(\d+)x(\d+)\S*[ \t]+(?:.*[ \t])?(\d+\.\d+)\*", re.M)
STAT = re.compile(r"^(\d+) value \S+ frame-duration\s*$", re.M)
SPIKE_LINE = re.compile(
    r"^t=\s*[\d.]+s (\w+) .*?pushed=\s*([\d.]+)/s .*@(\d+x\d+) \| rune draws ([\d.]+)/s", re.M
)


class BenchError(RuntimeError):
    pass


def percentile(values, fraction):
    if not values:
        return None
    return round(sorted(values)[round((len(values) - 1) * fraction)], 3)


def mean(values):
    known = [v for v in values if v is not None]
    return round(statistics.fmean(known), 2) if known else None


def frame_times(stats):
    return [int(ns) for ns in STAT.findall(stats)]


def frame_summary(times, start_ns, end_ns):
    """Fresh decoded frames handed to the VO in the window; says nothing about scanout."""
    inside = sorted(t for t in times if start_ns <= t < end_ns)
    gaps = [(b - a) / 1e6 for a, b in zip(inside, inside[1:])]
    return {
        "frames_scheduled": len(inside),
        "frames_per_s": round(len(inside) * 1e9 / (end_ns - start_ns), 2),
        "interval_ms_p50": percentile(gaps, 0.5),
        "interval_ms_p95": percentile(gaps, 0.95),
    }


def rust_evidence(stderr, size=SIZE):
    # A later fallback outranks the earlier self-test success.
    if "copying frames through the CPU" in stderr:
        path = "rune cpu-readback"
    elif "mpv-surface: frames stay on the GPU" in stderr:
        path = "rune gpu-only"
    else:
        raise BenchError("the Rust spike never said which frame path it used; rebuild the spike and rerun")
    rows = SPIKE_LINE.findall(stderr)
    # The first two lines of playback still include startup.
    playing = [r for r in rows if r[0] == "Playing"][2:]
    if len(playing) < 2:
        raise BenchError("the Rust spike printed too few steady playback lines to count pushes and draws")
    sizes = {r[2] for r in playing}
    wanted = f"{size[0]}x{size[1]}"
    if sizes != {wanted}:
        raise BenchError(f"the Rust spike rendered at {sorted(sizes)}, not {wanted}")
    paused = [float(r[3]) for r in rows if r[0] == "Paused"][1:]
    return {
        "path": path,
        "playing_pushes_per_s": mean([float(r[1]) for r in playing]),
        "playing_rune_draws_per_s": mean([float(r[3]) for r in playing]),
        "paused_rune_draws_per_s": mean(paused),
    }


def check_evidence(props, arm):
    wanted = {"mute": True, "current-ao": "null", "current-vo": "libmpv" if arm == "rust" else "gpu"}
    if arm != "rust":
        wanted["current-gpu-context"] = "x11egl"
    wrong = [f"{name}={props.get(name)!r} (wanted {value!r})" for name, value in wanted.items() if props.get(name) != value]
    if Path(props.get("path") or "").name != "fixture.mp4":
        wrong.append("the loaded file is not fixture.mp4")
    if not isinstance(props.get("hwdec-current"), str):
        wrong.append("hwdec-current is unavailable")
    if wrong:
        raise BenchError(f"{arm} is not running the measured setup: {'; '.join(wrong)}")


def tool_output(*command):
    return subprocess.run(command, capture_output=True, text=True, timeout=3, check=True).stdout


def check_display(case_name, outputs, listing):
    """Both displays must report the case's mode; headless modes are virtual, never scanout."""
    width, height, hz = CASES[case_name][:3]
    output = outputs[0] if len(outputs) == 1 else {}
    mode = output.get("current_mode") or {}
    sway = (mode.get("width"), mode.get("height"), mode.get("refresh"), output.get("scale"))
    if sway != (width, height, hz * 1000, 1):
        raise BenchError(
            f"{case_name} needs one {width}x{height} output at {hz * 1000} mHz and scale 1, but private Sway "
            f"reports (width, height, mHz, scale) {sway}; nothing was measured"
        )
    current = [(int(w), int(h), float(rate)) for w, h, rate in XRANDR_CURRENT.findall(listing)]
    # Xwayland derives its rate from CVT timings, so it lands slightly off the output's.
    if len(current) != 1 or current[0][:2] != (width, height) or abs(current[0][2] - hz) > 0.5:
        raise BenchError(
            f"{case_name} needs Xwayland at {width}x{height} near {hz} Hz, but xrandr marks {current} "
            "as current; nothing was measured"
        )
    return {
        "kind": "virtual, not scanout",
        "sway": {"width": width, "height": height, "refresh_mhz": mode["refresh"], "scale": 1},
        "xwayland": {"width": width, "height": height, "refresh_hz": current[0][2]},
    }


def display_mode(case_name):
    outputs = swaymsg("-t", "get_outputs")
    try:
        listing = tool_output("xrandr", "--current")
    except (OSError, subprocess.SubprocessError) as error:
        raise BenchError("xrandr failed, Xwayland's mode is unverified; check it is installed") from error
    return check_display(case_name, outputs, listing)


def classify_gl(report):
    """Reduces glxinfo -B to a class, so no device identifiers reach the results."""
    found = dict(re.findall(r"^[ \t]*OpenGL (vendor|renderer) string:(.*)$", report, re.M))
    renderer = found.get("renderer", "").strip().lower()
    if not renderer:
        return None
    if any(name in renderer for name in ("llvmpipe", "softpipe", "swrast", "software")):
        return "software"
    return "nvidia" if "nvidia" in found.get("vendor", "").lower() else "other"


def gl_class():
    try:
        return classify_gl(tool_output("glxinfo", "-B"))
    except (OSError, subprocess.SubprocessError):
        return None


def parse_gpu(line):
    values = []
    for field in line.strip().split(","):
        try:
            value = float(field)
        except ValueError:
            value = math.nan
        values.append(value if math.isfinite(value) else None)
    return values if len(values) == 3 else None


def gpu_sample():
    query = "--query-gpu=utilization.gpu,utilization.decoder,power.draw"
    try:
        run = subprocess.run(["nvidia-smi", "-i", "0", query, "--format=csv,noheader,nounits"],
                             capture_output=True, text=True, timeout=0.4, check=True)
    except (OSError, subprocess.SubprocessError):
        return None
    return parse_gpu(run.stdout)


def cpu_ticks(pid):
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    except (OSError, IndexError) as error:
        raise BenchError("a measured process ended during a sample") from error
    return int(fields[11]) + int(fields[12])


def find_xwayland(root, proc=Path("/proc")):
    """The one Xwayland below `root`, else None; never looks at processes outside that tree."""
    found, pending = [], [(root, 0)]
    while pending:
        pid, depth = pending.pop()
        for listing in (proc / str(pid) / "task").glob("*/children"):
            try:
                children = [int(child) for child in listing.read_text().split()]
            except OSError:
                continue
            for child in children:
                try:
                    name = (proc / str(child) / "comm").read_text().strip()
                except OSError:
                    continue
                if name == "Xwayland":
                    found.append(child)
                elif depth < 3:
                    pending.append((child, depth + 1))
    return found[0] if len(found) == 1 else None


def sample(pids, sleep):
    """CPU (percent of one core) and whole-device GPU readings at 1 s cadence.

    With a "player" in `pids`, "processes" adds per-process readings; the other GPU keys stay whole-device.
    """
    hz = os.sysconf("SC_CLK_TCK")
    # Server-only baselines have no player to attribute anything to, so they start no monitor.
    scope = ProcessSampler(dict(pids)) if "player" in pids else contextlib.nullcontext()
    with scope as meter:
        # Before the clock starts, so monitor setup is not counted in the CPU window.
        if meter is not None:
            meter.capture()
        start = last_at = time.monotonic()
        first = last = {name: cpu_ticks(pid) for name, pid in pids.items()}
        series = {name: [] for name in pids}
        gpu = []
        for second in range(1, SAMPLES + 1):
            # Mid-interval, so a slow nvidia-smi cannot stretch the window past the last CPU reading.
            sleep(max(0.0, start + second - 0.5 - time.monotonic()))
            gpu.append(gpu_sample())
            sleep(max(0.0, start + second - time.monotonic()))
            now, ticks = time.monotonic(), {name: cpu_ticks(pid) for name, pid in pids.items()}
            for name in pids:
                series[name].append(round((ticks[name] - last[name]) * 100 / hz / (now - last_at), 1))
            last, last_at = ticks, now
            if meter is not None:
                meter.capture()
        processes = None if meter is None else meter.summary()
    result = {f"{name}_cpu_pct": round((last[name] - first[name]) * 100 / hz / (last_at - start), 1) for name in pids}
    result["cpu_pct_samples"] = series
    for index, key in enumerate(GPU_KEYS):
        values = [reading[index] for reading in gpu if reading and reading[index] is not None]
        # A mean over fewer readings would not be comparable between phases or arms.
        result[key] = mean(values) if len(values) == SAMPLES else None
    if processes is not None:
        result["processes"] = processes
    return result


def comparability_notes(gl, idle, playing, paused):
    notes = []
    if gl != "nvidia":
        notes.append(f"Xwayland GL is {gl or 'unknown'}, not confirmed NVIDIA; do not compare with hardware runs")
    busy = idle["gpu_util_pct"]
    if busy is not None and busy > NOISY_GPU_PCT:
        notes.append(f"GPU 0 was {busy}% busy at idle: its whole-device readings are noisy")
    # A paused player draws next to nothing, so more load than playing hints at another client.
    busy, baseline = paused["gpu_util_pct"], playing["gpu_util_pct"]
    if busy is not None and baseline is not None and busy > max(NOISY_GPU_PCT, baseline):
        notes.append(f"GPU 0 was {busy}% busy paused and {baseline}% playing: whole-device readings "
                     "may include other load")
    return notes


def sampling_notes(xwayland, phases):
    notes = []
    if xwayland is None:
        notes.append("Xwayland CPU omitted from idle, playing and paused: its process was not found")
    for name, phase in phases.items():
        missing = [key for key in GPU_KEYS if phase[key] is None]
        if missing:
            notes.append(f"{name}: no {', '.join(missing)}; not all {SAMPLES} GPU readings arrived")
    return notes


def swaymsg(*args):
    try:
        run = subprocess.run(["swaymsg", "-r", *args], capture_output=True, text=True, timeout=3, check=True)
        return json.loads(run.stdout)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        raise BenchError("swaymsg failed; the private Sway session is not answering") from error


def peer_pid(path):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(1)
        sock.connect(path)
        return struct.unpack("3i", sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))[0]


def private_session():
    """Refuses to go on unless both sockets lead to one headless compositor, never a desktop."""
    try:
        outputs = [output["name"] for output in swaymsg("-t", "get_outputs")]
        if len(outputs) != 1 or not outputs[0].startswith("HEADLESS-"):
            raise BenchError("not a private headless Sway session; start this through ./run")
        compositor = peer_pid(os.environ["SWAYSOCK"])
        wayland = os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"])
        if peer_pid(wayland) != compositor:
            raise BenchError("WAYLAND_DISPLAY belongs to another compositor; start this through ./run")
    except (KeyError, OSError) as error:
        raise BenchError("the private Sway environment is incomplete; start this through ./run") from error
    if not Path("fixture.mp4").is_file():
        raise BenchError("fixture.mp4 is missing from the working directory; start this through ./run")
    return compositor, outputs[0]


def view_nodes(node):
    found = [node] if "pid" in node else []
    for child in node.get("nodes", []) + node.get("floating_nodes", []):
        found += view_nodes(child)
    return found


def player_command(arm, executable, fd, case_name="small", provider_fd=None):
    # Without a Wayland socket every player takes X11 (Xwayland).
    env = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET")}
    ipc = f"input-ipc-client=fd://{fd}"
    size = "{}x{}".format(*CASES[case_name][3:])
    if arm in BLOOD_FLAGS:
        return [executable, "--measure", str(fd), *BLOOD_FLAGS[arm]], env
    # The interactive demo, or with `provider_fd` its provider mode; deliberately not one of ARMS.
    if arm == "demo":
        source = ["--demo"] if provider_fd is None else ["--providers", str(provider_fd)]
        return [executable, *source, "--measure", str(fd)], env
    if arm == "mpv":
        return [executable, *MPV_OPTIONS, f"--geometry={size}", f"--{ipc}", "fixture.mp4"], env
    env["SPIKE_MPV_OPTS"] = f"ao=null;dump-stats=stats.txt;load-scripts=no;ytdl=no;{ipc}"
    return [executable, "fixture.mp4", "--render", size, "--secs", "14",
            "--hwdec", "auto-safe", "--mute"], env


class Player:
    """A player process with mpv's JSON IPC on an inherited socket: nothing listens on disk."""

    def __init__(self, arm, executable, case_name="small", provider_fd=None):
        if provider_fd is not None and arm != "demo":
            raise BenchError("only the demo arm takes a provider socket")
        self.arm, self.buffer, self.sequence = arm, b"", 0
        self.sock, theirs = socket.socketpair()
        fd = fcntl.fcntl(theirs.fileno(), fcntl.F_DUPFD, 3)
        self.log = tempfile.TemporaryFile()
        try:
            argv, env = player_command(arm, executable, fd, case_name, provider_fd)
            # The provider socket stays open here; its session owns it.
            inherited = (fd,) if provider_fd is None else (fd, provider_fd)
            self.proc = subprocess.Popen(argv, env=env, pass_fds=inherited, stdin=subprocess.DEVNULL,
                                         stdout=subprocess.DEVNULL, stderr=self.log)
        except OSError as error:
            self.sock.close()
            self.log.close()
            raise BenchError(f"could not start {arm}: {error.strerror}") from error
        finally:
            os.close(fd)
            theirs.close()
        self.deadline = time.monotonic() + CAP

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(1)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()
        # Only now: mpv quits when this socket closes.
        self.sock.close()
        self.log.close()

    def stderr(self):
        self.log.seek(0)
        return self.log.read().decode(errors="replace")

    def fail(self, what):
        tail = re.sub(r"(?<![\w.])/[^\s'\"]+", "<path>", "\n".join(self.stderr().splitlines()[-5:]))
        raise BenchError(f"{self.arm}: {what}" + (f"\nlast stderr:\n{tail}" if tail else ""))

    def sleep(self, seconds):
        if time.monotonic() + seconds > self.deadline:
            self.fail(f"the run would pass its {CAP} s cap; startup or a step was too slow")
        time.sleep(seconds)
        if self.proc.poll() is not None:
            self.fail(f"exited early with status {self.proc.returncode}")

    def send(self, *command):
        self.sequence += 1
        line = json.dumps({"command": command, "request_id": self.sequence}) + "\n"
        try:
            self.sock.settimeout(1)
            self.sock.sendall(line.encode())
        except OSError:
            self.fail(f"mpv IPC closed before {command[0]}")

    def request(self, *command):
        self.send(*command)
        limit = min(time.monotonic() + 3, self.deadline)
        while True:
            while b"\n" in self.buffer:
                line, self.buffer = self.buffer.split(b"\n", 1)
                reply = json.loads(line)
                if reply.get("request_id") == self.sequence:
                    return reply
            left = limit - time.monotonic()
            if left <= 0:
                self.fail(f"mpv IPC did not answer {command[0]} in time")
            try:
                self.sock.settimeout(left)
                chunk = self.sock.recv(65536)
            except TimeoutError:
                continue
            except OSError:
                chunk = b""
            if not chunk:
                self.fail(f"mpv IPC closed during {command[0]}")
            self.buffer += chunk

    def command(self, *command):
        reply = self.request(*command)
        if reply.get("error") != "success":
            self.fail(f"mpv refused {command[0]}: {reply.get('error')}")
        return reply.get("data")

    def get(self, name):
        """None when mpv has no value for it."""
        reply = self.request("get_property", name)
        return reply.get("data") if reply.get("error") == "success" else None

    def wait_for(self, what, ready, timeout=3.0):
        limit = time.monotonic() + timeout
        while not (value := ready()):
            if time.monotonic() > limit:
                self.fail(f"timed out waiting for {what}")
            self.sleep(0.05)
        return value

    def position(self):
        return self.get("time-pos") or 0.0

    def wait_playing(self):
        self.wait_for("playback to start", lambda: self.get("core-idle") is False and self.position() > 0, 6)

    def wait_surface(self, size):
        seen = []

        def ready():
            views = view_nodes(swaymsg("-t", "get_tree"))
            rects = [(v["window_rect"]["width"], v["window_rect"]["height"]) for v in views]
            osd = (self.get("osd-width"), self.get("osd-height"))
            seen[:] = [f"windows {rects}, mpv osd {osd}"]
            if rects == [size] and osd == size and views[0].get("shell") == "xwayland":
                return views[0]

        try:
            return self.wait_for("the surface", ready)
        except BenchError as error:
            raise BenchError(f"{error}\nwanted one X11 window at {size}; saw {''.join(seen)}") from error

    def wait_exit(self):
        try:
            status = self.proc.wait(max(0.1, self.deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            self.fail("did not quit in time")
        if status != 0:
            self.fail(f"exited with status {status}")


def overlay_status(player) -> tuple[bool, int]:
    """Whether the Blood controls are on screen, and how many overlay commands it has submitted."""
    value = player.get("user-data/blood-overlay")
    found = re.fullmatch(r"(on|off):(\d+)", value) if isinstance(value, str) else None
    if not found:
        player.fail(f"user-data/blood-overlay is {value!r}, not on:N or off:N; rebuild the player and rerun")
    return found[1] == "on", int(found[2])


def check_overlay(player, phase, before, after):
    wanted = OVERLAY_VISIBLE[player.arm][phase]
    if before[0] != wanted or after[0] != wanted:
        player.fail(f"the controls were not {'shown' if wanted else 'hidden'} throughout the {phase} sample")
    if after[1] < before[1]:
        player.fail(f"the overlay command count went backwards during the {phase} sample")
    if player.arm == "blood" and after[1]:
        player.fail(f"--no-overlay still submitted {after[1]} overlay commands")
    return {"overlay_visible": wanted, "overlay_calls": after[1] - before[1]}


def overlay_notes(playing, paused):
    """Flags overlay traffic that contradicts what the phase should have drawn."""
    notes = []
    for name, phase in (("playing", playing), ("paused", paused)):
        calls = phase.get("overlay_calls")
        # Nothing should be redrawn while paused or hidden, but visible progress must advance.
        if calls and (name == "paused" or not phase["overlay_visible"]):
            notes.append(f"{name}: {calls} overlay commands while nothing should change")
        elif calls == 0 and name == "playing" and phase["overlay_visible"]:
            notes.append("playing: no overlay commands although visible progress should refresh")
    return notes


def quit_player(player):
    # A raw quit while paused can crash libmpv's VO teardown under Blood; its own quit path does not.
    if player.arm in OVERLAY_VISIBLE:
        player.send("script-message", "blood-key", "quit")
    elif player.arm == "mpv":
        player.send("quit")
    # The Rust spike quits on its own timer.


def counters(player):
    return {
        "overlay": overlay_status(player) if player.arm in OVERLAY_VISIBLE else None,
        "ns": player.command("get_time_us") * 1000,
        "dropped": player.get("frame-drop-count"),
        "decoder_dropped": player.get("decoder-frame-drop-count"),
        "position": player.position(),
    }


def measure_phase(player, servers, phase):
    before = counters(player)
    result = sample({"player": player.proc.pid, **servers}, player.sleep)
    after = counters(player)
    result["window_s"] = round((after["ns"] - before["ns"]) / 1e9, 3)
    for name in ("dropped", "decoder_dropped"):
        known = before[name] is not None and after[name] is not None
        result[name] = after[name] - before[name] if known else None
    result["media_s"] = round(after["position"] - before["position"], 3)
    if player.arm in OVERLAY_VISIBLE:
        result.update(check_overlay(player, phase, before["overlay"], after["overlay"]))
    return result, (before["ns"], after["ns"])


def modified(path):
    try:
        return path.stat().st_mtime_ns
    except FileNotFoundError:
        return None


def evidence(player):
    names = ("path", "current-vo", "current-gpu-context", "hwdec-current", "current-ao", "mute", "video-codec")
    props = {name: player.get(name) for name in names}
    check_evidence(props, player.arm)
    return props


def measure(arm: str, executable: str, case_name: str = "small") -> dict:
    if arm not in ARMS:
        raise BenchError(f"unknown arm {arm!r}; use one of {', '.join(ARMS)}")
    if case_name not in CASES:
        raise BenchError(f"unknown case {case_name!r}; use one of {', '.join(CASES)}")
    size = CASES[case_name][3:]
    compositor, _ = private_session()
    # Sway may still be starting Xwayland, which would inflate the idle baseline.
    time.sleep(1.0)
    mode = display_mode(case_name)
    gl = gl_class()
    # Xwayland may have been re-parented to the launcher, so search from here, not from Sway.
    xwayland = find_xwayland(os.getpid())
    servers = {"compositor": compositor} | ({"xwayland": xwayland} if xwayland else {})
    idle = sample(servers, time.sleep)
    stats = Path("stats.txt")
    stale = modified(stats)
    with Player(arm, executable, case_name) as player:
        player.wait_playing()
        playing_at = time.monotonic()
        player.wait_surface(size)
        player.sleep(max(0.0, playing_at + WARMUP - time.monotonic()))
        playing, playing_window = measure_phase(player, servers, "playing")
        if playing["media_s"] < SAMPLES - 1:
            player.fail(f"playback stalled: {playing['media_s']} s of video in a {SAMPLES} s sample")
        props = evidence(player)
        display_fps = player.get("display-fps")
        player.command("set_property", "pause", True)
        player.wait_for("pause", lambda: player.get("pause") is True)
        if arm in OVERLAY_VISIBLE:
            # The controls appearing belongs to the transition, not to the paused sample.
            shown = OVERLAY_VISIBLE[arm]["paused"]
            player.wait_for("the paused controls", lambda: overlay_status(player)[0] == shown)
        player.sleep(SETTLE)
        paused, paused_window = measure_phase(player, servers, "paused")
        if player.get("pause") is not True or abs(paused["media_s"]) > 0.1:
            player.fail("did not stay paused through the paused sample")
        player.wait_surface(size)
        # A clean exit also flushes the stats.
        quit_player(player)
        player.wait_exit()
        rust = rust_evidence(player.stderr(), size) if arm == "rust" else None
    if modified(stats) in (None, stale):
        raise BenchError(f"{arm} wrote no stats.txt, so there is no frame evidence")
    times = frame_times(stats.read_text(errors="replace"))
    playing.update(frame_summary(times, *playing_window))
    # Intervals mean nothing while paused, and would read as missing evidence.
    paused["frames_scheduled"] = frame_summary(times, *paused_window)["frames_scheduled"]
    if playing["frames_scheduled"] < 2:
        raise BenchError(f"{arm} recorded no frame events during playback; check its mpv version's stats format")
    notes = sampling_notes(xwayland, {"idle": idle, "playing": playing, "paused": paused})
    notes += comparability_notes(gl, idle, playing, paused)
    notes += overlay_notes(playing, paused)
    if playing["dropped"] is None or playing["decoder_dropped"] is None:
        notes.append("drop counters unavailable")
    result = {
        "arm": arm,
        "case": case_name,
        "size": "{}x{}".format(*size),
        "hwdec": props["hwdec-current"],
        "ao": props["current-ao"],
        "path": rust["path"] if rust else "native vo=gpu x11egl",
        "display": "Xwayland",
        "display_mode": mode,
        "display_fps": display_fps,
        "gl": gl,
        "video_codec": props["video-codec"],
        "idle": idle,
        "playing": playing,
        "paused": paused,
        "notes": notes,
    }
    if rust:
        result["rune"] = rust
    return result


def screenshot(output_name, path, view):
    from PIL import Image

    try:
        subprocess.run(["grim", "-o", output_name, str(path)], capture_output=True, timeout=3, check=True)
    except (OSError, subprocess.SubprocessError) as error:
        raise BenchError(f"grim could not capture {path.name}") from error
    outer, inner = view["rect"], view["window_rect"]
    left, top = outer["x"] + inner["x"], outer["y"] + inner["y"]
    with Image.open(path) as image:
        return image.convert("RGB").crop((left, top, left + inner["width"], top + inner["height"]))


def brightness(image):
    from PIL import ImageStat

    return max(ImageStat.Stat(image).mean)
