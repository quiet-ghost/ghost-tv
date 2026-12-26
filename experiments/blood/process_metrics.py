"""Per-process CPU, memory and NVIDIA readings for the bench harness's own process tree.

Use `with ProcessSampler({"player": pid}) as meter`, `meter.capture()` at each sample point, then
`meter.summary()`. Only this process and its descendants are read; anything unmeasured is None.

Limits: sampled peaks miss spikes between captures, and `rss_hwm_kib` covers the process's whole
life. PSS shares mapped pages between processes; RSS counts them in each, so summed RSS overstates.
`pmon` reports about once a second, averaging utilization since its previous report. A reading goes to
the capture nearest its arrival, so captures without one stay None. `summary()` never waits, so it
uses only the reports that have arrived. `pmon` omits processes without a GPU context, so an "app"
GPU total is None unless every member is listed. `gpu_decode_pct` excludes JPEG and OFA.
"""

import bisect
import collections
import contextlib
import fcntl
import os
import select
import stat
import statistics
import struct
import subprocess
import termios
import threading
import time
from pathlib import Path
from typing import NamedTuple

PROC = Path("/proc")
NVIDIA_DEVICE = Path("/dev/nvidia0")
NVIDIA_MAJOR = 195
# The count only bounds the life of a monitor whose harness was killed.
PMON = ("/usr/bin/nvidia-smi", "pmon", "-i", "0", "-s", "um", "-d", "1", "-c", "600")
PMON_ENV = {"PATH": "/usr/bin", "LC_ALL": "C"}
# Rows are cut to the terminal's width.
PTY_SIZE = (50, 200)
# Output column to metric. Any column outside PMON_COLUMNS means the layout is not understood.
PMON_METRICS = {"sm": "gpu_sm_pct", "dec": "gpu_decode_pct", "fb": "vram_mib"}
PMON_COLUMNS = {"gpu", "pid", "type", "mem", "enc", "jpg", "ofa", "ccpm", "command", *PMON_METRICS}
METRICS = ("pss_kib", "rss_kib", *PMON_METRICS.values())
# Labels summed into "app"; the display servers are not part of the app.
APP_LABELS = ("player", "relay", "broker_harness")
# Just over half the report interval.
TOLERANCE_S = 0.6
# Rows for one process closer together than this belong to the same report.
SAME_REPORT_S = 0.5
POLL_S = 0.05
TERMINATE_S = 0.5
MAX_LINE = 4096
MAX_OUTPUT = 4 * 1024 * 1024
MAX_READINGS = 4096
MAX_TREE = 512


class Stat(NamedTuple):
    ticks: int
    started: int


def read_stat(pid):
    """None for a process that is gone or a zombie."""
    try:
        text = (PROC / str(pid) / "stat").read_text(errors="replace")
        fields = text.rsplit(")", 1)[1].split()
        if fields[0] in ("Z", "X"):
            return None
        return Stat(int(fields[11]) + int(fields[12]), int(fields[19]))
    except (OSError, IndexError, ValueError):
        return None


def read_kib(pid, filename, *names):
    found = dict.fromkeys(names)
    try:
        with open(PROC / str(pid) / filename, errors="replace") as lines:
            for line in lines:
                name, _, rest = line.partition(":")
                parts = rest.split()
                if name in found and len(parts) == 2 and parts[0].isdigit() and parts[1] == "kB":
                    found[name] = int(parts[0])
    except OSError:
        pass
    return found


def descendants(root):
    """Walks down from `root`, so no process outside its tree is ever opened."""
    found, pending = set(), [root]
    while pending and len(found) < MAX_TREE:
        for listing in (PROC / str(pending.pop()) / "task").glob("*/children"):
            try:
                children = [int(child) for child in listing.read_text().split()]
            except (OSError, ValueError):
                continue
            pending.extend(child for child in children if child not in found)
            found.update(children)
    return found


class PmonStream:
    """Turns `pmon` output, in any fragments, into rows for the wanted pids on GPU 0.

    Names, other processes' rows and the text itself are not kept.
    """

    def __init__(self, pids):
        self._pids = frozenset(pids)
        self._columns, self._partial, self._overlong = None, b"", False

    def feed(self, data):
        """[(pid, {metric: int or None})] for the lines that `data` completes."""
        *lines, self._partial = (self._partial + data).split(b"\n")
        rows = []
        for line in lines:
            if self._overlong:
                self._overlong = False
            elif len(line) <= MAX_LINE and (row := self._parse(line.decode(errors="replace").rstrip("\r"))):
                rows.append(row)
        if len(self._partial) > MAX_LINE:
            self._partial, self._overlong = b"", True
        return rows

    def _parse(self, line):
        if line.startswith("#"):
            names = line[1:].split()
            # The heading repeats; the units line under it has no "pid".
            if "pid" in names:
                known = set(names) <= PMON_COLUMNS and len(set(names)) == len(names)
                self._columns = names if known and names[0] == "gpu" and names[-1] == "command" else None
            return None
        if self._columns is None:
            return None
        # The command is last and may contain spaces.
        parts = line.split(maxsplit=len(self._columns) - 1)
        if len(parts) != len(self._columns):
            return None
        row = dict(zip(self._columns, parts))
        if row["gpu"] != "0" or not row["pid"].isdecimal() or int(row["pid"]) not in self._pids:
            return None
        return int(row["pid"]), {
            metric: int(row[column]) if row.get(column, "-").isdecimal() else None
            for column, metric in PMON_METRICS.items()
        }


def has_nvidia():
    try:
        info = os.stat(NVIDIA_DEVICE)
    except OSError:
        return False
    return stat.S_ISCHR(info.st_mode) and os.major(info.st_rdev) == NVIDIA_MAJOR


def stop(process):
    """Terminates, then kills, and reaps; also when interrupted while waiting."""
    if process.poll() is not None:
        return
    try:
        process.terminate()
        with contextlib.suppress(subprocess.TimeoutExpired):
            process.wait(TERMINATE_S)
    finally:
        if process.poll() is None:
            process.kill()
            with contextlib.suppress(subprocess.TimeoutExpired):
                process.wait(1)


class PmonMonitor:
    """One running `pmon`, read in the background so that each row gets its arrival time."""

    def __init__(self, process, fd, pids):
        self.process, self.fd = process, fd
        self.readings = collections.deque(maxlen=MAX_READINGS)
        self.ended = threading.Event()
        self._stream = PmonStream(pids)
        self._received = 0
        self._stopping = threading.Event()
        self._thread = None

    @classmethod
    def start(cls, pids):
        """None when the tool cannot be run."""
        try:
            fd, terminal = os.openpty()
        except OSError:
            return None
        process = None
        try:
            # A private pseudo-terminal, because into a pipe the tool could hold rows back.
            # termios.tcsetwinsize needs Python 3.11.
            fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", *PTY_SIZE, 0, 0))
            process = subprocess.Popen(
                PMON, stdin=subprocess.DEVNULL, stdout=terminal, stderr=subprocess.DEVNULL,
                env=PMON_ENV, cwd="/", start_new_session=True,
            )
            os.set_blocking(fd, False)
            monitor = cls(process, fd, pids)
            monitor.start_reader()
            return monitor
        except BaseException as error:
            try:
                if process is not None:
                    stop(process)
            finally:
                os.close(fd)
            if isinstance(error, (OSError, termios.error)):
                return None
            raise
        finally:
            os.close(terminal)

    def start_reader(self):
        self._thread = threading.Thread(target=self._read, daemon=True)
        self._thread.start()

    def _read(self):
        while not self._stopping.is_set() and not self.ended.is_set():
            self.pump(POLL_S)

    def pump(self, timeout):
        """One bounded read; False when there was nothing to take."""
        waiter = select.poll()
        waiter.register(self.fd, select.POLLIN)
        if not waiter.poll(timeout * 1000):
            return False
        try:
            data = os.read(self.fd, MAX_LINE)
        except BlockingIOError:
            return False
        except OSError:
            # A pseudo-terminal reports its far end closing as an error.
            data = b""
        self._received += len(data)
        if not data or self._received > MAX_OUTPUT:
            self.ended.set()
            return False
        now = time.monotonic()
        self.readings.extend((now, pid, values) for pid, values in self._stream.feed(data))
        return True

    def close(self):
        if self.fd is None:
            return
        self._stopping.set()
        try:
            if self._thread is not None:
                self._thread.join(1)
        finally:
            fd, self.fd = self.fd, None
            try:
                stop(self.process)
            finally:
                os.close(fd)
                self._stream = None
                self.ended.set()


def align(readings, times):
    """GPU samples per capture from (arrival, values) readings; each reading is used at most once."""
    reports = []
    for at, values in readings:
        if reports and at - reports[-1][0] < SAME_REPORT_S:
            # Two rows for one process have no safe way to be combined.
            reports[-1] = (reports[-1][0], dict.fromkeys(values))
        else:
            reports.append((at, values))
    nearest = {}
    for at, values in reports:
        after = bisect.bisect_left(times, at)
        close = [(abs(times[i] - at), i) for i in (after - 1, after) if 0 <= i < len(times)]
        if not close:
            continue
        gap, index = min(close)
        if gap <= TOLERANCE_S and (index not in nearest or gap < nearest[index][0]):
            nearest[index] = (gap, values)
    return {
        metric: [nearest[i][1][metric] if i in nearest else None for i in range(len(times))]
        for metric in PMON_METRICS.values()
    }


def series(samples):
    known = [value for value in samples if value is not None]
    start = samples[0] if samples else None
    end = samples[-1] if samples else None
    return {
        "start": start,
        "end": end,
        "peak": max(known, default=None),
        "delta": None if start is None or end is None else end - start,
        "mean": round(statistics.fmean(known), 2) if known else None,
        "samples": list(samples),
    }


def gpu_series(samples):
    """Also summarizes the values that did arrive, as most runs miss some."""
    known = [value for value in samples if value is not None]
    return series(samples) | {
        "first_observed": known[0] if known else None,
        "last_observed": known[-1] if known else None,
        "observed_delta": known[-1] - known[0] if len(known) > 1 else None,
        "valid_count": len(known),
    }


def summarize(samples):
    return {
        metric: (gpu_series if metric in PMON_METRICS.values() else series)(samples[metric])
        for metric in METRICS
    }


def total(values):
    """None if any part is unknown: a partial sum would read as a smaller total."""
    values = list(values)
    return None if not values or None in values else sum(values)


class ProcessSampler:
    """Samples the labelled processes; neither `capture()` nor `summary()` waits for the GPU tool."""

    def __init__(self, pids: dict[str, int]):
        own = os.getpid()
        children = descendants(own)
        self._pids = dict(pids)
        # Start times tell a tracked process from a later one that reuses its pid.
        self._tracked = {}
        for label, pid in self._pids.items():
            if (pid == own or pid in children) and (found := read_stat(pid)):
                self._tracked[label] = (pid, found.started)
        self._samples = {label: {metric: [] for metric in ("pss_kib", "rss_kib")} for label in self._pids}
        self._readings = {label: collections.deque(maxlen=MAX_READINGS) for label in self._pids}
        self._hwm = dict.fromkeys(self._pids)
        self._cpu = {label: [] for label in self._pids}
        self._times = []
        self._monitor = None
        # An idle board is the harness's own concern; only a child player starts the GPU tool.
        self._gpu = self._pids.get("player") in children and "player" in self._tracked and has_nvidia()

    def __enter__(self):
        if self._gpu and self._monitor is None:
            self._monitor = PmonMonitor.start({pid for pid, _ in self._tracked.values()})
        return self

    def __exit__(self, *_):
        if self._monitor is not None:
            self._monitor.close()

    def _read(self, label):
        if label not in self._tracked:
            return None
        pid, started = self._tracked[label]
        found = read_stat(pid)
        if found is None or found.started != started:
            del self._tracked[label]
            return None
        return found

    def _accept(self):
        """Takes the monitor's rows while their processes can still be shown to be the tracked ones."""
        if self._monitor is None:
            return
        while self._monitor.readings:
            at, pid, values = self._monitor.readings.popleft()
            for label in list(self._tracked):
                if self._tracked[label][0] == pid and self._read(label):
                    self._readings[label].append((at, values))

    def capture(self):
        self._accept()
        self._times.append(time.monotonic())
        for label in self._pids:
            found = self._read(label)
            self._cpu[label].append((time.monotonic(), found.ticks if found else None))
            memory = {"VmRSS": None, "VmHWM": None}
            pss = None
            if found:
                pid = self._tracked[label][0]
                memory = read_kib(pid, "status", *memory)
                pss = read_kib(pid, "smaps_rollup", "Pss")["Pss"]
                # The pid may have changed hands during those reads.
                if not self._read(label):
                    memory, pss = dict.fromkeys(memory), None
            self._samples[label]["pss_kib"].append(pss)
            self._samples[label]["rss_kib"].append(memory["VmRSS"])
            if memory["VmHWM"] is not None:
                self._hwm[label] = max(memory["VmHWM"], self._hwm[label] or 0)

    def summary(self):
        self._accept()
        hz = os.sysconf("SC_CLK_TCK")
        samples = {
            label: self._samples[label] | align(self._readings[label], self._times) for label in self._pids
        }
        result = {}
        for label in self._pids:
            cpu = None
            points = self._cpu[label]
            if len(points) > 1:
                (began, first), (ended, last) = points[0], points[-1]
                if first is not None and last is not None and ended > began:
                    cpu = round((last - first) * 100 / hz / (ended - began), 1)
            result[label] = summarize(samples[label]) | {"rss_hwm_kib": self._hwm[label], "cpu_pct": cpu}
        if "player" in self._pids:
            members = [label for label in APP_LABELS if label in self._pids]
            app = summarize({
                metric: [total(at) for at in zip(*(samples[m][metric] for m in members))]
                for metric in METRICS
            })
            cpu = total(result[member]["cpu_pct"] for member in members)
            result["app"] = app | {"rss_hwm_kib": None, "cpu_pct": None if cpu is None else round(cpu, 1)}
        return result
