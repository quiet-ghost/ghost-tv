import json
import os
import struct
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import process_metrics
from process_metrics import PmonMonitor, PmonStream, ProcessSampler

HARNESS, PLAYER, RELAY, COMPOSITOR, XWAYLAND, FOREIGN = 10, 11, 12, 13, 14, 99

HEADER = ("# gpu         pid   type     sm    mem    enc    dec    jpg    ofa     fb   ccpm    command\n"
          "# Idx           #    C/G      %      %      %      %      %      %     MB     MB    name\n")


def pmon_row(pid, sm="7", dec="3", fb="120", gpu="0", command="synthetic player"):
    return f"    {gpu}  {pid:>10}      G  {sm:>5}      1      -  {dec:>5}      -      -  {fb:>5}      0    {command}\n"


class FakePmon:
    """Stands in for Popen: the test writes the tool's output into a plain pipe."""

    def __init__(self, stubborn=False):
        self.stubborn, self.output, self.returncode = stubborn, None, None
        self.terminated = self.killed = False

    def __call__(self, args, *, stdout, **options):
        self.args, self.options, self.output = args, options, os.dup(stdout)
        return self

    def write(self, text):
        os.write(self.output, text.encode())

    def hang_up(self):
        if self.output is not None:
            os.close(self.output)
            self.output = None

    def poll(self):
        return self.returncode

    def terminate(self):
        self.terminated = True
        if not self.stubborn:
            self.returncode = -15

    def kill(self):
        self.killed, self.returncode = True, -9

    def wait(self, timeout=None):
        if self.returncode is None:
            raise subprocess.TimeoutExpired("synthetic", timeout)
        return self.returncode


class Fixture(unittest.TestCase):
    """A synthetic /proc and clock; nothing here reads the real ones or starts a process."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.proc = Path(directory.name)
        self.clock = 100.0
        self.patch(process_metrics, "PROC", self.proc)
        self.patch(process_metrics.os, "getpid", mock.Mock(return_value=HARNESS))
        self.patch(process_metrics.os, "sysconf", mock.Mock(return_value=100))
        self.patch(process_metrics.time, "monotonic", lambda: self.clock)
        self.nvidia = self.patch(process_metrics, "has_nvidia", mock.Mock(return_value=False))
        self.openpty = self.patch(process_metrics.os, "openpty", mock.Mock(side_effect=os.pipe))
        self.ioctl = self.patch(process_metrics.fcntl, "ioctl", mock.Mock())
        self.popen = self.patch(process_metrics.subprocess, "Popen", mock.Mock(side_effect=FileNotFoundError))
        self.process(HARNESS, children=f"{PLAYER} {RELAY} {COMPOSITOR}")
        self.process(PLAYER)
        self.process(RELAY)
        self.process(COMPOSITOR, children=str(XWAYLAND))
        self.process(XWAYLAND)
        self.process(FOREIGN)

    def patch(self, target, name, value):
        patcher = mock.patch.object(target, name, value)
        patcher.start()
        self.addCleanup(patcher.stop)
        return value

    def process(self, pid, children="", ticks=0, started=500, rss=1000, pss=800, hwm=1500):
        root = self.proc / str(pid)
        (root / "task" / str(pid)).mkdir(parents=True, exist_ok=True)
        fields = ["S"] + ["0"] * 19
        fields[11], fields[19] = str(ticks), str(started)
        (root / "stat").write_text(f"{pid} (odd ) name) {' '.join(fields)}\n")
        (root / "task" / str(pid) / "children").write_text(children)
        (root / "status").write_text(f"Name:\tsynthetic\nVmHWM:\t{hwm} kB\nVmRSS:\t{rss} kB\n")
        (root / "smaps_rollup").write_text(f"00000000-ffffffff ---p 0 00:00 0 [rollup]\nPss: {pss} kB\n")


class Memory(Fixture):
    def test_memory_cpu_and_app_total_exclude_the_display_servers(self):
        pids = {"player": PLAYER, "relay": RELAY, "broker_harness": HARNESS,
                "compositor": COMPOSITOR, "xwayland": XWAYLAND}
        with ProcessSampler(pids) as meter:
            meter.capture()
            self.clock += 2
            self.process(PLAYER, ticks=50, rss=1300, pss=900, hwm=1700)
            meter.capture()
            result = meter.summary()
        player = result["player"]
        self.assertEqual(player["rss_kib"], {"start": 1000, "end": 1300, "peak": 1300, "delta": 300,
                                             "mean": 1150, "samples": [1000, 1300]})
        self.assertEqual(player["rss_hwm_kib"], 1700)
        self.assertEqual(player["cpu_pct"], 25.0)
        self.assertEqual(result["app"]["pss_kib"]["samples"], [2400, 2500])
        self.assertEqual(result["app"]["cpu_pct"], 25.0)
        self.assertIsNone(result["app"]["rss_hwm_kib"])
        self.assertEqual(result["xwayland"]["rss_kib"]["end"], 1000)
        self.popen.assert_not_called()

    def test_denied_pss_stays_unknown_in_the_total_too(self):
        rollup = self.proc / str(RELAY) / "smaps_rollup"
        rollup.unlink()
        rollup.mkdir()
        with ProcessSampler({"player": PLAYER, "relay": RELAY}) as meter:
            meter.capture()
            result = meter.summary()
        self.assertIsNone(result["relay"]["pss_kib"]["start"])
        self.assertEqual(result["relay"]["rss_kib"]["start"], 1000)
        self.assertIsNone(result["app"]["pss_kib"]["peak"])
        self.assertIsNone(result["player"]["cpu_pct"])

    def test_a_reused_pid_is_not_measured(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.clock += 1
            self.process(PLAYER, started=900, rss=9999)
            meter.capture()
            result = meter.summary()["player"]
        self.assertEqual(result["rss_kib"]["samples"], [1000, None])
        self.assertIsNone(result["rss_kib"]["delta"])
        self.assertIsNone(result["cpu_pct"])

    def test_processes_outside_the_tree_are_ignored(self):
        self.nvidia.return_value = True
        for pid in (FOREIGN, 1):
            with ProcessSampler({"player": pid}) as meter:
                meter.capture()
                result = meter.summary()
            self.assertEqual(result["player"]["rss_kib"]["samples"], [None])
        self.popen.assert_not_called()


class Parsing(unittest.TestCase):
    def test_columns_are_read_by_name_and_dashes_are_unknown(self):
        text = HEADER + pmon_row(PLAYER, sm="-") + pmon_row(FOREIGN) + pmon_row(RELAY, gpu="1")
        self.assertEqual(PmonStream({PLAYER, RELAY}).feed(text.encode()),
                         [(PLAYER, {"gpu_sm_pct": None, "gpu_decode_pct": 3, "vram_mib": 120})])
        older = b"# gpu pid type sm mem enc dec command\r\n 0 11 G 5 1 - 2 synthetic\r\n"
        self.assertEqual(PmonStream({PLAYER}).feed(older),
                         [(PLAYER, {"gpu_sm_pct": 5, "gpu_decode_pct": 2, "vram_mib": None})])

    def test_only_completed_lines_count_however_they_are_split(self):
        data = (HEADER + pmon_row(PLAYER) + HEADER + pmon_row(PLAYER, fb="130")).encode()
        stream = PmonStream({PLAYER})
        rows = [row for at in range(len(data)) for row in stream.feed(data[at:at + 1])]
        self.assertEqual([values["vram_mib"] for _, values in rows], [120, 130])
        self.assertEqual(stream.feed(pmon_row(PLAYER).rstrip("\n").encode()), [])

    def test_unrecognised_output_and_overlong_lines_give_nothing(self):
        for text in (pmon_row(PLAYER), "# gpu pid type surprise command\n 0 11 G 5 x\n",
                     HEADER + "# gpu pid type surprise command\n" + pmon_row(PLAYER),
                     "No devices were found\n"):
            self.assertEqual(PmonStream({PLAYER}).feed(text.encode()), [])
        stream = PmonStream({PLAYER})
        stream.feed(HEADER.encode())
        self.assertEqual(stream.feed(b"x" * (process_metrics.MAX_LINE + 1)), [])
        self.assertEqual(stream.feed(pmon_row(PLAYER).encode()), [])
        self.assertEqual(len(stream.feed(pmon_row(PLAYER).encode())), 1)


class Gpu(Fixture):
    def setUp(self):
        super().setUp()
        self.nvidia.return_value = True
        self.pmon = self.tool()
        self.start_reader = PmonMonitor.start_reader
        # Reads happen when a test asks, at the synthetic time it has set.
        self.patch(PmonMonitor, "start_reader", lambda monitor: None)

    def tool(self, **options):
        pmon = FakePmon(**options)
        self.addCleanup(pmon.hang_up)
        self.popen.side_effect = pmon
        return pmon

    def report(self, meter, text, at=None):
        if at is not None:
            self.clock = at
        self.pmon.write(text)
        while meter._monitor.pump(0):
            pass

    def test_one_monitor_serves_every_capture(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.report(meter, HEADER + pmon_row(PLAYER, fb="100"), at=100.1)
            self.clock = 101.0
            meter.capture()
            self.report(meter, pmon_row(PLAYER, fb="140", command="private-name"), at=101.1)
            result = meter.summary()
        vram = result["player"]["vram_mib"]
        self.assertEqual(vram["samples"], [100, 140])
        self.assertEqual((vram["delta"], vram["observed_delta"], vram["valid_count"]), (40, 40, 2))
        self.assertEqual(result["app"]["vram_mib"]["peak"], 140)
        self.assertNotIn("private-name", json.dumps(result))
        self.popen.assert_called_once()
        self.assertEqual(self.pmon.args[:2], ("/usr/bin/nvidia-smi", "pmon"))
        self.assertEqual(set(self.pmon.options["env"]), {"PATH", "LC_ALL"})
        self.assertTrue(self.pmon.options["start_new_session"])
        self.assertEqual(self.pmon.options["stdin"], subprocess.DEVNULL)
        self.assertEqual(self.pmon.options["stderr"], subprocess.DEVNULL)
        size = self.ioctl.call_args.args[2]
        self.assertEqual(struct.unpack("HHHH", size)[:2], process_metrics.PTY_SIZE)

    def test_a_reading_fills_only_the_nearest_capture_within_tolerance(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            for at in (100.0, 100.5, 101.0, 103.0):
                self.clock = at
                meter.capture()
            meter._monitor.readings.extend(
                (at, PLAYER, {"gpu_sm_pct": sm, "gpu_decode_pct": None, "vram_mib": None})
                for at, sm in ((100.4, 1), (102.0, 2), (103.3, 3)))
            result = meter.summary()["player"]
        self.assertEqual(result["gpu_sm_pct"]["samples"], [None, 1, None, 3])
        self.assertEqual(result["gpu_decode_pct"]["valid_count"], 0)
        self.assertIsNone(result["gpu_decode_pct"]["first_observed"])

    def test_summary_does_not_wait_for_a_running_tool(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            with mock.patch.object(meter._monitor.ended, "wait") as wait:
                result = meter.summary()
            wait.assert_not_called()
            self.assertFalse(meter._monitor.ended.is_set())
        self.assertEqual(result["player"]["vram_mib"]["samples"], [None])

    def test_what_has_not_fully_arrived_by_summary_stays_unknown(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.report(meter, HEADER + pmon_row(PLAYER, fb="100"))
            self.clock = 101.0
            meter.capture()
            self.report(meter, pmon_row(PLAYER, fb="140").rstrip("\n"))
            vram = meter.summary()["player"]["vram_mib"]
        self.assertEqual(vram["samples"], [100, None])
        self.assertIsNone(vram["end"])
        self.assertIsNone(vram["delta"])
        self.assertEqual((vram["first_observed"], vram["last_observed"]), (100, 100))
        self.assertIsNone(vram["observed_delta"])

    def test_two_rows_in_one_report_are_unknown(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.report(meter, HEADER + pmon_row(PLAYER) + pmon_row(PLAYER))
            result = meter.summary()
        self.assertEqual(result["player"]["vram_mib"]["samples"], [None])

    def test_rows_are_dropped_when_the_pid_has_changed_hands(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.report(meter, HEADER + pmon_row(PLAYER))
            self.process(PLAYER, started=900)
            result = meter.summary()
        self.assertEqual(result["player"]["vram_mib"]["samples"], [None])

    def test_an_unlisted_helper_leaves_the_app_total_unknown(self):
        with ProcessSampler({"player": PLAYER, "relay": RELAY}) as meter:
            meter.capture()
            self.report(meter, HEADER + pmon_row(PLAYER))
            result = meter.summary()
        self.assertEqual(result["player"]["gpu_sm_pct"]["start"], 7)
        self.assertIsNone(result["relay"]["gpu_sm_pct"]["start"])
        self.assertIsNone(result["app"]["gpu_sm_pct"]["start"])
        self.assertEqual(result["app"]["gpu_sm_pct"]["valid_count"], 0)

    def test_a_tool_that_exits_or_cannot_start_reads_as_unknown(self):
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            self.pmon.hang_up()
            self.assertFalse(meter._monitor.pump(0))
            self.assertTrue(meter._monitor.ended.is_set())
            result = meter.summary()
        self.assertEqual(result["player"]["vram_mib"]["samples"], [None])

        ends = os.pipe()
        self.openpty.side_effect = [ends]
        self.popen.side_effect = FileNotFoundError
        with ProcessSampler({"player": PLAYER}) as meter:
            meter.capture()
            result = meter.summary()
        self.assertEqual(result["player"]["vram_mib"]["samples"], [None])
        self.assertEqual(result["player"]["rss_kib"]["samples"], [1000])
        for fd in ends:
            with self.assertRaises(OSError):
                os.fstat(fd)

    def test_an_interrupt_stops_the_reader_and_reaps_a_stubborn_tool(self):
        self.patch(PmonMonitor, "start_reader", self.start_reader)
        self.pmon = self.tool(stubborn=True)
        with self.assertRaises(KeyboardInterrupt):
            with ProcessSampler({"player": PLAYER}) as meter:
                meter.capture()
                raise KeyboardInterrupt
        self.assertTrue(self.pmon.terminated)
        self.assertTrue(self.pmon.killed)
        self.assertFalse(meter._monitor._thread.is_alive())
        self.assertIsNone(meter._monitor.fd)

    def test_an_interrupt_during_startup_leaves_no_tool_running(self):
        self.patch(PmonMonitor, "start_reader", mock.Mock(side_effect=KeyboardInterrupt))
        with self.assertRaises(KeyboardInterrupt):
            with ProcessSampler({"player": PLAYER}):
                pass
        self.assertTrue(self.pmon.terminated)


class Device(unittest.TestCase):
    def test_a_plain_file_is_not_a_gpu(self):
        with tempfile.NamedTemporaryFile() as plain, \
                mock.patch.object(process_metrics, "NVIDIA_DEVICE", Path(plain.name)):
            self.assertFalse(process_metrics.has_nvidia())


if __name__ == "__main__":
    unittest.main()
