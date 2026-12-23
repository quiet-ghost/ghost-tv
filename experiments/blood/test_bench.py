import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import bench

GPU_LINE = "mpv-surface: frames stay on the GPU (self-test passed in 3ms)\n"
CPU_LINE = "mpv-surface: the GPU-only frame path failed, copying frames through the CPU from now on: x\n"


def spike_line(phase, size="1280x720", draws="29.97003"):
    return (f"t=  4.0s {phase} hwdec=nvdec pushed= 30.0/s render p50 0.10 p95 0.20 ms readback p50 0.00 "
            f"p95 0.00 max 0.00 ms @{size} | rune draws {draws}/s | cpu 5% rss 90 MB\n")


def good_props(**changes):
    props = {"path": "fixture.mp4", "mute": True, "current-ao": "null", "current-vo": "gpu",
             "current-gpu-context": "x11egl", "hwdec-current": "no"}
    return {**props, **changes}


class Stats(unittest.TestCase):
    def test_counts_only_frame_events_inside_the_window(self):
        text = ("5 value 0.033 frame-duration\n100000000 value 0.033 frame-duration\n110000000 start video-draw\n"
                "133000000 value 0.033 frame-duration\n200000000 value 0.033 frame-duration\n"
                "900000000 value 0.033 frame-duration\n")
        summary = bench.frame_summary(bench.frame_times(text), 100_000_000, 600_000_000)
        self.assertEqual(summary["frames_scheduled"], 3)
        self.assertEqual(summary["frames_per_s"], 6.0)
        self.assertEqual(summary["interval_ms_p50"], 33.0)
        self.assertEqual(summary["interval_ms_p95"], 67.0)

    def test_empty_window_has_no_intervals(self):
        self.assertIsNone(bench.frame_summary([], 0, 1_000_000_000)["interval_ms_p50"])

    def test_gpu_fields_the_driver_lacks_stay_unknown(self):
        self.assertEqual(bench.parse_gpu("12, [N/A], 45.5\n"), [12.0, None, 45.5])
        self.assertIsNone(bench.parse_gpu("No devices were found"))


class Sampling(unittest.TestCase):
    def test_gpu_reads_stay_inside_the_window_and_gaps_are_not_averaged(self):
        clock, asked = [100.0], []

        def sleep(seconds):
            clock[0] += seconds

        def gpu_sample():
            asked.append(round(clock[0] - 100, 2))
            clock[0] += 0.02
            return [10.0, None if len(asked) == 2 else 5.0, 40.0]

        with mock.patch.object(bench.time, "monotonic", lambda: clock[0]), \
                mock.patch.object(bench, "cpu_ticks", return_value=0), \
                mock.patch.object(bench, "gpu_sample", gpu_sample):
            result = bench.sample({"player": 1}, sleep)
        self.assertEqual(asked, [0.5, 1.5, 2.5, 3.5])
        self.assertAlmostEqual(clock[0], 104.0)
        self.assertEqual(result["power_w"], 40.0)
        self.assertIsNone(result["decoder_util_pct"])
        notes = bench.sampling_notes(2, {"playing": result})
        self.assertEqual(len(notes), 1)
        self.assertIn("playing: no decoder_util_pct", notes[0])

    def test_xwayland_is_found_only_inside_our_own_tree(self):
        with tempfile.TemporaryDirectory() as directory:
            proc = Path(directory)

            def process(pid, name, children=""):
                (proc / f"{pid}/task/{pid}").mkdir(parents=True)
                (proc / f"{pid}/comm").write_text(f"{name}\n")
                (proc / f"{pid}/task/{pid}/children").write_text(children)

            process(1, "python3", "2")
            process(2, "sway", "3")
            process(3, "Xwayland")
            process(4, "python3", "5")
            process(5, "Xwayland")
            process(6, "python3")
            self.assertEqual(bench.find_xwayland(1, proc), 3)
            # Adopted by the launcher.
            self.assertEqual(bench.find_xwayland(4, proc), 5)
            self.assertIsNone(bench.find_xwayland(6, proc))
        self.assertIn("Xwayland", bench.sampling_notes(None, {})[0])


class Gates(unittest.TestCase):
    def test_spike_path_and_steady_lines(self):
        lines = GPU_LINE + spike_line("Playing", draws="1") * 2 + spike_line("Playing") * 2
        result = bench.rust_evidence(lines)
        self.assertEqual(result["path"], "rune gpu-only")
        self.assertEqual(result["playing_rune_draws_per_s"], 29.97)
        self.assertEqual(bench.rust_evidence(lines + CPU_LINE)["path"], "rune cpu-readback")

    def test_spike_without_evidence_is_rejected(self):
        for text in (spike_line("Playing") * 4, GPU_LINE, GPU_LINE + spike_line("Playing", "640x360") * 4):
            with self.assertRaises(bench.BenchError):
                bench.rust_evidence(text)

    def test_only_the_measured_setup_passes(self):
        bench.check_evidence(good_props(), "blood")
        bench.check_evidence(good_props(**{"current-vo": "libmpv", "current-gpu-context": None}), "rust")
        for change in ({"mute": False}, {"current-ao": "pipewire"}, {"path": "other.mp4"},
                       {"hwdec-current": None}, {"current-gpu-context": "wayland"}):
            with self.assertRaises(bench.BenchError):
                bench.check_evidence(good_props(**change), "mpv")

    def test_a_desktop_output_is_refused(self):
        with mock.patch.object(bench, "swaymsg", return_value=[{"name": "DP-1"}]):
            with self.assertRaises(bench.BenchError):
                bench.private_session()

    def test_every_arm_is_pushed_to_x11(self):
        with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-9", "DISPLAY": ":9"}):
            for arm in bench.ARMS:
                argv, env = bench.player_command(arm, "/bin/player", 7)
                self.assertNotIn("WAYLAND_DISPLAY", env)
                self.assertIn("7", " ".join(argv) + env.get("SPIKE_MPV_OPTS", ""))

    def test_floating_windows_are_found(self):
        tree = {"nodes": [{"floating_nodes": [{"pid": 4, "nodes": []}]}]}
        self.assertEqual([node["pid"] for node in bench.view_nodes(tree)], [4])


if __name__ == "__main__":
    unittest.main()
