import contextlib
import os
import runpy
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import bench
import demo_smoke
import nav_smoke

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
        self.assertEqual(bench.parse_gpu("-, nan, inf"), [None, None, None])


class FakeMeter:
    """Stands in for ProcessSampler, so no test reads a real process or starts a monitor."""

    SUMMARY = {"player": {"pss_kib": {"mean": None}}}

    def __init__(self, clock=lambda: 0.0):
        self.clock, self.pids, self.captures, self.open, self.closed = clock, None, [], False, False

    def __call__(self, pids):
        self.pids = pids
        return self

    def __enter__(self):
        self.open = True
        return self

    def __exit__(self, *_):
        self.open, self.closed = False, True

    def capture(self):
        assert self.open
        self.captures.append(round(self.clock(), 2))

    def summary(self):
        assert self.open
        return self.SUMMARY


class Sampling(unittest.TestCase):
    def sampled(self, pids, meter, clock, **patches):
        def sleep(seconds):
            clock[0] += seconds

        patches = {"cpu_ticks": mock.Mock(return_value=0), "gpu_sample": lambda: [10.0, 5.0, 40.0]} | patches
        with mock.patch.object(bench.time, "monotonic", lambda: clock[0]), \
                mock.patch.object(bench, "ProcessSampler", meter), \
                mock.patch.multiple(bench, **patches):
            return bench.sample(pids, sleep)

    def test_a_player_is_captured_once_a_second_beside_the_board_readings(self):
        clock = [100.0]
        meter = FakeMeter(lambda: clock[0] - 100)
        result = self.sampled({"player": 1, "compositor": 2}, meter, clock)
        self.assertEqual(meter.pids, {"player": 1, "compositor": 2})
        self.assertEqual(meter.captures, [0.0, 1.0, 2.0, 3.0, 4.0])
        self.assertTrue(meter.closed)
        self.assertEqual(result["processes"], FakeMeter.SUMMARY)
        self.assertEqual([result[key] for key in bench.GPU_KEYS], [10.0, 5.0, 40.0])
        self.assertEqual(result["player_cpu_pct"], 0.0)

    def test_server_only_baselines_start_no_monitor(self):
        meter = mock.Mock()
        result = self.sampled({"compositor": 2}, meter, [100.0])
        meter.assert_not_called()
        self.assertNotIn("processes", result)

    def test_the_monitor_closes_when_a_process_ends_mid_sample(self):
        meter = FakeMeter()
        ticks = mock.Mock(side_effect=[0, bench.BenchError("ended")])
        with self.assertRaises(bench.BenchError):
            self.sampled({"player": 1}, meter, [100.0], cpu_ticks=ticks)
        self.assertTrue(meter.closed)

    def test_gpu_reads_stay_inside_the_window_and_gaps_are_not_averaged(self):
        clock, asked = [100.0], []

        def sleep(seconds):
            clock[0] += seconds

        def gpu_sample():
            asked.append(round(clock[0] - 100, 2))
            clock[0] += 0.02
            return [10.0, None if len(asked) == 2 else 5.0, 40.0]

        with mock.patch.object(bench.time, "monotonic", lambda: clock[0]), \
                mock.patch.object(bench, "ProcessSampler", FakeMeter()), \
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


class Cases(unittest.TestCase):
    def test_blood_arms_differ_only_by_overlay_flag(self):
        for arm, flags in (("blood", ["--no-overlay"]), ("hidden", []), ("visible", ["--show-controls"])):
            argv, _ = bench.player_command(arm, "/bin/player", 7)
            self.assertEqual(argv, ["/bin/player", "--measure", "7", *flags])

    def test_reference_players_follow_the_client_size(self):
        for case, size in (("small", "1280x720"), ("window144", "2560x1440"), ("uhd144", "3840x2160")):
            self.assertIn(f"--geometry={size}", bench.player_command("mpv", "/bin/mpv", 7, case)[0])
            argv = bench.player_command("rust", "/bin/spike", 7, case)[0]
            self.assertEqual(argv[argv.index("--render") + 1], size)
        self.assertIn("--geometry=1280x720", bench.player_command("mpv", "/bin/mpv", 7)[0])

    def test_spike_must_render_at_the_requested_size(self):
        lines = GPU_LINE + spike_line("Playing", "2560x1440") * 4
        self.assertEqual(bench.rust_evidence(lines, (2560, 1440))["path"], "rune gpu-only")
        with self.assertRaises(bench.BenchError):
            bench.rust_evidence(lines, (3840, 2160))

    def test_unknown_case_is_refused(self):
        with self.assertRaisesRegex(bench.BenchError, "unknown case"):
            bench.measure("blood", "/bin/player", "huge")


class Display(unittest.TestCase):
    LISTING = ("Screen 0: minimum 16 x 16, current 3840 x 2160, maximum 32767 x 32767\n"
               "HEADLESS-1 connected 3840x2160+0+0 0mm x 0mm\n"
               "   3840x2160    143.94*+\n"
               "   1920x1080    143.88\n")

    def output(self, refresh=144000, scale=1.0):
        return {"name": "HEADLESS-1", "scale": scale,
                "current_mode": {"width": 3840, "height": 2160, "refresh": refresh}}

    def test_the_requested_virtual_mode_passes(self):
        mode = bench.check_display("window144", [self.output()], self.LISTING)
        self.assertEqual(mode["sway"]["refresh_mhz"], 144000)
        self.assertEqual(mode["xwayland"]["refresh_hz"], 143.94)
        self.assertIn("not scanout", mode["kind"])

    def test_a_substituted_mode_is_refused(self):
        for outputs, listing in (
            ([self.output(refresh=60000)], self.LISTING),
            ([self.output(scale=2.0)], self.LISTING),
            ([self.output(), self.output()], self.LISTING),
            ([self.output()], self.LISTING.replace("143.94*", "59.96*")),
            ([self.output()], self.LISTING.replace("3840x2160    1", "2560x1440    1")),
            ([self.output()], self.LISTING.replace("*", "")),
        ):
            with self.assertRaises(bench.BenchError):
                bench.check_display("window144", outputs, listing)

    def test_gl_is_reduced_to_a_class(self):
        def report(vendor, renderer):
            return f"    OpenGL vendor string: {vendor}\n    OpenGL renderer string: {renderer}\n"

        self.assertEqual(bench.classify_gl(report("NVIDIA Corporation", "NVIDIA GeForce/PCIe/SSE2")), "nvidia")
        self.assertEqual(bench.classify_gl(report("Mesa", "llvmpipe (LLVM 20.1, 256 bits)")), "software")
        self.assertEqual(bench.classify_gl(report("AMD", "AMD Radeon")), "other")
        self.assertIsNone(bench.classify_gl("Error: unable to open display\n"))

    def test_software_gl_and_a_busy_gpu_are_noted(self):
        def gpu(pct):
            return {"gpu_util_pct": pct}

        self.assertEqual(bench.comparability_notes("nvidia", gpu(1.0), gpu(20.0), gpu(1.0)), [])
        self.assertEqual(len(bench.comparability_notes("software", gpu(60.0), gpu(None), gpu(None))), 2)

    def test_a_paused_gpu_busier_than_playing_is_noted(self):
        def notes(playing, paused):
            return bench.comparability_notes("nvidia", {"gpu_util_pct": 1.0}, {"gpu_util_pct": playing},
                                             {"gpu_util_pct": paused})

        self.assertIn("may include other load", notes(12.0, 45.0)[0])
        self.assertEqual(notes(2.0, 8.0), [])
        self.assertEqual(notes(45.0, 30.0), [])
        self.assertEqual(notes(None, 45.0), [])


class Launcher(unittest.TestCase):
    def setUp(self):
        self.parse = runpy.run_path(str(Path(__file__).with_name("run")))["parse"]

    def routed(self, arguments):
        """What the parsed action would call, with nothing built or started; None when refused."""
        calls = []
        fakes = {name: lambda _work, *rest, name=name, **options: calls.append((name, rest, options))
                 for name in ("interactive", "run_smoke", "run_demo_bench")}
        with mock.patch.dict(self.parse.__globals__, fakes):
            action = self.parse(arguments)
            if action is None:
                return None
            action("work")
        return calls

    def test_demo_commands_and_the_flags_they_keep(self):
        for arguments, call in (
            (["--demo"], ("interactive", ([],), {"demo": True})),
            (["--demo", "--loop", "--audio"], ("interactive", (["--loop", "--audio"],), {"demo": True})),
            (["demo-smoke", "shots"], ("run_smoke", ("shots",), {"demo": True})),
            (["demo-bench"], ("run_demo_bench", (), {})),
            (["nav-smoke", "shots"], ("run_smoke", ("shots",), {"demo": True, "nav": True})),
            (["--loop", "--no-overlay"], ("interactive", (["--loop", "--no-overlay"],), {})),
            (["smoke", "shots"], ("run_smoke", ("shots",), {})),
        ):
            with self.subTest(arguments=arguments):
                self.assertEqual(self.routed(arguments), [call])

    def test_bad_demo_commands_are_refused(self):
        for arguments in (["--loop", "--demo"], ["--demo", "--no-overlay"], ["--demo", "--loop", "--loop"],
                          ["demo-smoke"], ["demo-smoke", "--loop"], ["demo-bench", "uhd144"],
                          ["nav-smoke"], ["nav-smoke", "--loop"]):
            with self.subTest(arguments=arguments):
                self.assertIsNone(self.routed(arguments))


class DemoChecks(unittest.TestCase):
    def evidence(self, path):
        props = good_props(**{"path": path, "current-ao": "null"})
        player = mock.Mock()
        player.get.side_effect = props.get
        player.fail.side_effect = bench.BenchError
        return demo_smoke.Demo(player, None, None).evidence(0)

    def test_the_measured_demo_starts_with_the_demo_flag_on_x11(self):
        with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-9"}):
            argv, env = bench.player_command("demo", "/bin/player", 7)
        self.assertEqual(argv, ["/bin/player", "--demo", "--measure", "7"])
        self.assertNotIn("WAYLAND_DISPLAY", env)
        self.assertNotIn("demo", bench.ARMS)

    def test_the_scene_may_be_reported_relative_or_absolute(self):
        with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory):
            # As in demo-bench, where the first scene is a link to the benchmark clip.
            Path("fixture.mp4").touch()
            Path("offline").mkdir()
            Path("offline/scene-0.mp4").symlink_to(Path("fixture.mp4").absolute())
            for path in ("offline/scene-0.mp4", str(Path("offline/scene-0.mp4").absolute())):
                self.assertEqual(self.evidence(path)["path"], path)
            for path in (None, "offline/scene-1.mp4", str(Path("fixture.mp4").absolute()),
                         "/elsewhere/offline/scene-0.mp4"):
                with self.subTest(path=path), self.assertRaises(bench.BenchError) as refused:
                    self.evidence(path)
                self.assertNotIn(directory, str(refused.exception))
                self.assertNotIn("elsewhere", str(refused.exception))


class NavChecks(unittest.TestCase):
    def test_navigation_status_is_parsed_strictly(self):
        self.assertEqual(nav_smoke.parse_nav("yt:home:closed:0:0:-1:0:0:0"),
                         ("yt", "home", "closed", 0, 0, -1, 0, 0, 0))
        for value in (None, "yt:home:closed:0:0:0:0:0", "yt:home:open:0:0:-1:0:0:0",
                      "tw:two words:search:5:0:-1:0:0:0"):
            self.assertIsNone(nav_smoke.parse_nav(value))


class FakePlayer:
    proc = mock.Mock(pid=1)

    def __init__(self, arm, *overlay):
        self.arm, self.overlay = arm, list(overlay)

    def get(self, name):
        return self.overlay.pop(0) if name == "user-data/blood-overlay" else 0

    def command(self, *_):
        return 1_000_000

    def position(self):
        return 1.0

    def sleep(self, _):
        pass

    def send(self, *command):
        self.sent = getattr(self, "sent", []) + [command]

    def fail(self, what):
        raise bench.BenchError(what)


class Overlay(unittest.TestCase):
    def phase(self, arm, phase, *overlay):
        with mock.patch.object(bench, "sample", return_value={}):
            return bench.measure_phase(FakePlayer(arm, *overlay), {}, phase)[0]

    def test_status_is_parsed_strictly(self):
        self.assertEqual(bench.overlay_status(FakePlayer("hidden", "on:12")), (True, 12))
        self.assertEqual(bench.overlay_status(FakePlayer("hidden", "off:0")), (False, 0))
        for value in (None, "on", "maybe:1", "on:-1"):
            with self.assertRaises(bench.BenchError):
                bench.overlay_status(FakePlayer("hidden", value))

    def test_calls_are_counted_within_the_sample(self):
        result = self.phase("visible", "playing", "on:5", "on:21")
        self.assertEqual((result["overlay_visible"], result["overlay_calls"]), (True, 16))
        result = self.phase("hidden", "paused", "on:3", "on:3")
        self.assertEqual((result["overlay_visible"], result["overlay_calls"]), (True, 0))
        self.assertNotIn("overlay_calls", self.phase("mpv", "playing"))

    def test_unexpected_overlay_traffic_is_noted(self):
        def phase(calls, visible):
            return {"overlay_calls": calls, "overlay_visible": visible}

        self.assertEqual(bench.overlay_notes(phase(16, True), phase(0, True)), [])
        self.assertEqual(bench.overlay_notes(phase(0, False), phase(0, False)), [])
        self.assertEqual(bench.overlay_notes({}, {}), [])
        self.assertIn("playing: no overlay commands", bench.overlay_notes(phase(0, True), phase(0, True))[0])
        self.assertEqual(len(bench.overlay_notes(phase(2, False), phase(1, True))), 2)

    def test_each_arm_quits_its_own_way(self):
        own_quit = [("script-message", "blood-key", "quit")]
        expected = {"blood": own_quit, "hidden": own_quit, "visible": own_quit, "mpv": [("quit",)], "rust": []}
        for arm in bench.ARMS:
            with self.subTest(arm=arm):
                player = FakePlayer(arm)
                bench.quit_player(player)
                self.assertEqual(getattr(player, "sent", []), expected[arm])

    def test_wrong_visibility_or_submissions_without_overlay_fail(self):
        for arm, phase, before, after in (
            ("hidden", "playing", "on:1", "off:2"),
            ("hidden", "paused", "off:2", "off:2"),
            ("visible", "playing", "on:4", "off:5"),
            ("blood", "playing", "off:1", "off:1"),
            ("visible", "paused", "on:9", "on:8"),
        ):
            with self.assertRaises(bench.BenchError):
                self.phase(arm, phase, before, after)


if __name__ == "__main__":
    unittest.main()
