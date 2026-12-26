import contextlib
import io
import json
import os
import re
import runpy
import subprocess
import sys
import tempfile
import types
import unittest
from pathlib import Path
from unittest import mock

import viewer_preferences

LAB = Path(__file__).resolve().parent
INHERITED = {"GTV_BLOOD_PROFILE": "inherited", "GTV_BLOOD_SCHEME": "inherited"}
INHERITED_INPUT = {
    "GTV_BLOOD_A11Y_BUS": "inherited", "GTV_BLOOD_SCALE": "200", "GTV_BLOOD_OUTPUTS": "inherited",
    "GTV_BLOOD_VIDEO_DIAG": "1",
}
# Desktop variables that no player may inherit.
DESKTOP = {
    "DBUS_SESSION_BUS_ADDRESS": "unix:path=/nonexistent/bus",
    "WAYLAND_DISPLAY": "wayland-9",
    "GTK_IM_MODULE": "ibus",
    "QT_IM_MODULE": "ibus",
    "NO_AT_BRIDGE": "0",
    "GDK_SCALE": "2",
}
A11Y = "unix:path=/nonexistent/at-spi/bus_0,guid=" + "0" * 32
# Synthetic screens: a 100% one left of a focused 150% one.
LEFT = {"name": "DP-1", "x": -2560, "y": 0, "width": 2560, "height": 1440, "scale": 1.0, "focused": False}
RIGHT = {"name": "DP-2", "x": 0, "y": 0, "width": 3840, "height": 2160, "scale": 1.5, "focused": True}
OUTPUTS = "DP-1,-2560,0,2560,1440,100;DP-2,0,0,3840,2160,150"


class Launch(unittest.TestCase):
    def setUp(self):
        self.run_globals = runpy.run_path(str(LAB / "run"))["parse"].__globals__
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.state = self.root / "state"

    def reply(self, settings):
        """A stand-in for session_call that answers from `settings`, keyed by setting or method."""
        def call(_destination, _path, method, *arguments):
            text = settings.get(arguments[-1] if arguments else method.rpartition(".")[2])
            return None if text is None else subprocess.CompletedProcess([], 0, text, "")

        return mock.Mock(side_effect=call)

    def play(self, arguments, extra=None, settings=None):
        """The player's command and environment, with nothing built, queried or started."""
        offline = self.root / "offline"
        offline.mkdir(exist_ok=True)
        scheme = mock.Mock(return_value="light")
        self.session_call = self.reply(settings or {})
        fakes = {
            "build_blood": lambda _work: "player",
            "make_offline": lambda _work: offline,
            "make_fixture": lambda _work: None,
            "gpu_lock": contextlib.nullcontext,
            "system_scheme": scheme,
            "session_call": self.session_call,
        }
        outside = {"DISPLAY": ":99", "HOME": str(self.root / "home"), "XDG_STATE_HOME": str(self.state)}
        inherited = INHERITED | INHERITED_INPUT | (extra or {})
        with mock.patch.dict(os.environ, outside | inherited, clear=True), \
                mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(subprocess, "Popen") as popen, \
                contextlib.redirect_stderr(io.StringIO()):
            popen.return_value.wait.return_value = 0
            self.run_globals["parse"](arguments)(self.root)
        return popen.call_args.args[0], popen.call_args.kwargs["env"], scheme

    def test_demo_saves_in_the_original_state_folder(self):
        command, env, _scheme = self.play(["--demo", "--loop"])
        folder = self.state / "ghost-tv-blood-demo"
        self.assertEqual(command, ["player", "--demo", "--loop"])
        self.assertEqual(env["GTV_BLOOD_PROFILE"], str(folder))
        self.assertEqual(env["GTV_BLOOD_SCHEME"], "light")
        self.assertNotEqual(env["XDG_STATE_HOME"], str(self.state))
        # Only the player may create it, since only the player checks the path for links.
        self.assertFalse(self.state.exists())

    def test_no_save_and_the_direct_player_are_given_nothing(self):
        for arguments, command in ((["--demo", "--no-save"], ["player", "--demo"]), ([], ["player"])):
            with self.subTest(arguments=arguments):
                got, env, scheme = self.play(arguments)
                self.assertEqual(got, command)
                self.assertFalse(INHERITED.keys() & env.keys())
                scheme.assert_not_called()
                self.assertFalse(self.state.exists())

    def test_demo_is_given_input_method_motion_and_accessibility_only(self):
        _command, env, _scheme = self.play(
            ["--demo", "--no-save"],
            extra=DESKTOP | {"XMODIFIERS": "@im=test"},
            settings={"reduced-motion": "(<uint32 1>,)", "GetAddress": f"('{A11Y}',)\n"},
        )
        self.assertEqual(env["XMODIFIERS"], "@im=test")
        self.assertEqual(env["GTV_BLOOD_REDUCED_MOTION"], "1")
        self.assertEqual(env["GTV_BLOOD_A11Y_BUS"], A11Y)
        self.assertFalse((DESKTOP.keys() | {"GTV_BLOOD_SCALE", "GTV_BLOOD_OUTPUTS"}) & env.keys())

    def test_demo_without_an_accessibility_bus_still_starts(self):
        command, env, _scheme = self.play(["--demo", "--no-save"])
        self.assertEqual(command, ["player", "--demo"])
        self.assertFalse((INHERITED_INPUT.keys() | {"GTV_BLOOD_REDUCED_MOTION", "XMODIFIERS"}) & env.keys())

    def test_direct_player_is_given_no_input_variables(self):
        extra = DESKTOP | {"XMODIFIERS": "@im=test", "GTV_BLOOD_REDUCED_MOTION": "1"}
        _command, env, _scheme = self.play([], extra=extra)
        self.assertFalse((extra.keys() | INHERITED_INPUT.keys()) & env.keys())
        self.session_call.assert_not_called()

    def test_owner_scale_reaches_only_an_interactive_demo(self):
        detect = mock.Mock(return_value={"GTV_BLOOD_OUTPUTS": OUTPUTS})
        scaling = {"GTV_BLOOD_SCALE", "GTV_BLOOD_OUTPUTS", "GTV_BLOOD_UI_SCALE"}
        with mock.patch.dict(self.run_globals, {"hyprland_display": detect}):
            _command, env, _scheme = self.play(["--demo", "--no-save"], extra={"GTV_BLOOD_UI_SCALE": "150"})
            self.assertEqual(env["GTV_BLOOD_SCALE"], "150")
            self.assertEqual(scaling & env.keys(), {"GTV_BLOOD_SCALE"})
            detect.assert_not_called()
            _command, env, _scheme = self.play(["--demo", "--no-save"])
            self.assertEqual(env["GTV_BLOOD_OUTPUTS"], OUTPUTS)
            self.assertEqual(scaling & env.keys(), {"GTV_BLOOD_OUTPUTS"})
            detect.reset_mock()
            _command, env, _scheme = self.play([], extra={"GTV_BLOOD_UI_SCALE": "150"})
            self.assertFalse(scaling & env.keys())
            detect.assert_not_called()

    def test_a_malformed_owner_scale_is_refused_before_building(self):
        build = mock.Mock()
        for value in ("99", "201", "1.5", "150%", "+150", " 150", "0150", "auto"):
            environment = {"DISPLAY": ":99", "GTV_BLOOD_UI_SCALE": value}
            with self.subTest(value=value), mock.patch.dict(os.environ, environment, clear=True), \
                    mock.patch.dict(self.run_globals, {"build_blood": build}), \
                    self.assertRaisesRegex(self.run_globals["Fail"], "from 100 to 200"):
                self.run_globals["parse"](["--demo"])(self.root)
        build.assert_not_called()

    def hyprland(self, option, monitors, environment=None):
        """hyprland_display's result and its calls, with hyprctl replaced by these replies."""
        def reply(command, **_options):
            answer = option if command[2] == "getoption" else monitors
            if isinstance(answer, Exception):
                raise answer
            text = answer if isinstance(answer, bytes) else json.dumps(answer).encode()
            return subprocess.CompletedProcess(command, 0, text, b"")

        if environment is None:
            environment = {
                "HYPRLAND_INSTANCE_SIGNATURE": "test", "XDG_RUNTIME_DIR": str(self.root), "HOME": "inherited",
            }
        output = io.StringIO()
        with mock.patch.dict(os.environ, environment, clear=True), \
                mock.patch.object(subprocess, "run", side_effect=reply) as run, \
                contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            found = self.run_globals["hyprland_display"]()
        self.assertEqual(output.getvalue(), "")
        return found, run.call_args_list

    def test_unscaled_xwayland_is_given_every_screen_whatever_has_focus(self):
        for option in ({"int": 1}, {"bool": True}):
            with self.subTest(option=option):
                found, calls = self.hyprland(option, [LEFT, RIGHT])
                self.assertEqual(found, {"GTV_BLOOD_OUTPUTS": OUTPUTS})
                self.assertEqual(
                    [call.args[0] for call in calls],
                    [
                        ["/usr/bin/hyprctl", "-j", "getoption", "xwayland:force_zero_scaling"],
                        ["/usr/bin/hyprctl", "-j", "monitors"],
                    ],
                )
                for call in calls:
                    self.assertEqual(call.kwargs["timeout"], 1)
                    self.assertNotIn("shell", call.kwargs)
                    self.assertEqual(
                        call.kwargs["env"].keys(), {"HYPRLAND_INSTANCE_SIGNATURE", "XDG_RUNTIME_DIR"}
                    )
        moved = [LEFT | {"focused": True}, RIGHT | {"focused": False}]
        self.assertEqual(self.hyprland({"int": 1}, moved)[0], {"GTV_BLOOD_OUTPUTS": OUTPUTS})

    def test_screen_records_round_scales_turn_sizes_and_skip_inactive_outputs(self):
        output_map = self.run_globals["output_map"]
        for factor, expected in ((0.75, 100), (1, 100), (1.25, 125), (1.666667, 167), (3.0, 200)):
            with self.subTest(factor=factor):
                self.assertEqual(output_map([LEFT | {"scale": factor}]), f"DP-1,-2560,0,2560,1440,{expected}")
        for turn in range(8):
            size = "1440,2560" if turn % 2 else "2560,1440"
            with self.subTest(turn=turn):
                self.assertEqual(
                    output_map([LEFT | {"transform": turn, "y": -1440}]), f"DP-1,-2560,-1440,{size},100"
                )
        inactive = [
            RIGHT | {"name": "DP-3", "disabled": True}, RIGHT | {"name": "DP-4", "mirrorOf": "DP-1"},
        ]
        active = LEFT | {"disabled": False, "mirrorOf": "none", "description": "never passed on"}
        self.assertEqual(output_map([active, *inactive]), "DP-1,-2560,0,2560,1440,100")
        for unmirrored in (None, ""):
            with self.subTest(mirror=unmirrored):
                self.assertEqual(output_map([LEFT | {"mirrorOf": unmirrored}]), "DP-1,-2560,0,2560,1440,100")
        many = [LEFT | {"name": f"DP-{number}"} for number in range(32)]
        self.assertEqual(output_map(many).count(";"), 31)
        self.assertIsNone(output_map([*many, RIGHT | {"name": "HDMI-A-1"}]))

    def test_one_untrusted_screen_drops_the_whole_map(self):
        output_map = self.run_globals["output_map"]
        for change in (
            {"name": ""}, {"name": "DP 2"}, {"name": "DP-2;x"}, {"name": "a,b"}, {"name": "D" * 64},
            {"name": "DP-2\n"}, {"name": None}, {"name": "DP-1"}, {"x": 1.0}, {"x": True}, {"y": "0"},
            {"x": 1_000_001}, {"y": -1_000_001}, {"width": 0}, {"height": 65536}, {"width": None},
            {"scale": 0}, {"scale": 10}, {"scale": "2"}, {"scale": True}, {"scale": float("nan")},
            {"transform": 8}, {"transform": -1}, {"transform": "1"},
        ):
            with self.subTest(change=change):
                self.assertIsNone(output_map([LEFT, RIGHT | change]))
        for monitors in (None, {}, [], [None], [LEFT, "DP-2"], [LEFT | {"disabled": True}]):
            with self.subTest(monitors=monitors):
                self.assertIsNone(output_map(monitors))

    def test_bench_warnings_leave_out_per_process_readings(self):
        processes = {"app": {"rss_hwm_kib": None, "pss_kib": {"peak": None, "samples": [None]}}}
        result = {
            "idle": {"gpu_util_pct": None, "processes": processes},
            "playing": {"vo_drops": 3, "processes": processes},
            "processes": processes,
            "hwdec": None,
        }
        self.assertEqual(
            list(self.run_globals["gaps"](result)),
            ["idle.gpu_util_pct unavailable", "playing.vo_drops=3", "hwdec unavailable"],
        )

    def test_scaled_xwayland_is_not_scaled_again(self):
        for option in ({"int": 0}, {"bool": False}):
            with self.subTest(option=option):
                found, calls = self.hyprland(option, [LEFT, RIGHT])
                self.assertEqual(found, {"GTV_BLOOD_SCALE": "100"})
                self.assertEqual(len(calls), 1)

    def test_unusable_answers_are_left_to_the_player(self):
        for option in ({}, [], {"int": 2}, b"not json", OSError()):
            with self.subTest(option=option):
                found, calls = self.hyprland(option, [LEFT])
                self.assertEqual(found, {})
                self.assertEqual(len(calls), 1)
        for monitors in (
            [], {}, b"\xff", [{"focused": True}], OSError(), subprocess.TimeoutExpired("hyprctl", 1),
            subprocess.CalledProcessError(1, "hyprctl"),
        ):
            with self.subTest(monitors=monitors):
                self.assertEqual(self.hyprland({"int": 1}, monitors)[0], {})
        for environment in ({}, {"XDG_RUNTIME_DIR": str(self.root)}):
            with self.subTest(environment=environment):
                self.assertEqual(self.hyprland({"int": 1}, [LEFT], environment), ({}, []))

    def test_automation_environment_inherits_nothing_from_the_desktop(self):
        outside = DESKTOP | INHERITED | INHERITED_INPUT | {
            "XMODIFIERS": "@im=test", "GTV_BLOOD_REDUCED_MOTION": "1", "GTK_ENABLE_ANIMATIONS": "0",
            "XDG_RUNTIME_DIR": "/nonexistent", "DISPLAY": ":99",
        }
        with mock.patch.dict(os.environ, outside, clear=True):
            env = self.run_globals["base_env"](self.root)
        self.assertFalse(outside.keys() & env.keys())

    def test_reduced_motion_is_set_by_hand_then_by_hints(self):
        for environment, settings, expected in (
            ({"GTV_BLOOD_REDUCED_MOTION": "1"}, {}, True),
            ({"GTV_BLOOD_REDUCED_MOTION": "0", "GTK_ENABLE_ANIMATIONS": "0"}, {}, False),
            ({"GTK_ENABLE_ANIMATIONS": "0"}, {}, True),
            ({}, {"reduced-motion": "(<uint32 1>,)"}, True),
            ({}, {"reduced-motion": "(<uint32 0>,)", "enable-animations": "(<<false>>,)"}, True),
            ({}, {"enable-animations": "(<true>,)"}, False),
            ({}, {}, False),
        ):
            with self.subTest(environment=environment, settings=settings), \
                    mock.patch.dict(os.environ, environment, clear=True), \
                    mock.patch.dict(self.run_globals, {"session_call": self.reply(settings)}):
                self.assertEqual(self.run_globals["reduced_motion"](), expected)

    def test_only_a_single_local_accessibility_address_is_accepted(self):
        for reply, expected in (
            (f"('{A11Y}',)\n", A11Y),
            ("('unix:abstract=/tmp/dbus-test',)\n", "unix:abstract=/tmp/dbus-test"),
            ("('tcp:host=127.0.0.1,port=1',)\n", None),
            ("('unixexec:path=/bin/false',)\n", None),
            ("('autolaunch:',)\n", None),
            ("('unix:path=relative',)\n", None),
            ("('unix:path=/a;tcp:host=127.0.0.1,port=1',)\n", None),
            ("('unix:path=/a,argv1=x',)\n", None),
            ("('',)\n", None),
        ):
            with self.subTest(reply=reply), \
                    mock.patch.dict(self.run_globals, {"session_call": self.reply({"GetAddress": reply})}):
                self.assertEqual(self.run_globals["accessibility_bus"](), expected)

    def test_input_checks_are_routed(self):
        smoke = mock.Mock()
        with mock.patch.dict(self.run_globals, {"run_smoke": smoke}):
            self.run_globals["parse"](["input-smoke", "shots"])("work")
            self.assertIsNone(self.run_globals["parse"](["input-smoke"]))
            self.assertIsNone(self.run_globals["parse"](["input-smoke", "--loop"]))
            self.assertIsNone(self.run_globals["parse"](["input-bench", "small"]))
        smoke.assert_called_once_with("work", "shots", demo=True, typing=True)
        self.assertIs(self.run_globals["parse"](["input-bench"]), self.run_globals["run_input_bench"])

    def test_input_checks_run_isolated_with_their_caps(self):
        pillow = types.SimpleNamespace(Image=None, ImageChops=None, ImageStat=None)
        modules = {
            "PIL": pillow,
            "input_smoke": types.SimpleNamespace(input_smoke=mock.Mock()),
            "input_bench": types.SimpleNamespace(input_bench=mock.Mock()),
        }
        isolated = mock.Mock(return_value={})
        inspect = mock.Mock()
        fakes = {
            "build_blood": lambda _work: "player",
            "make_fixture": lambda _work: "fixture",
            "make_offline": lambda _work: "offline",
            "isolated": isolated,
            "hyprland_display": inspect,
            "scale_override": inspect,
            "session_call": inspect,
        }
        with mock.patch.dict(sys.modules, modules), mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                contextlib.redirect_stdout(io.StringIO()):
            self.run_globals["run_smoke"](self.root, self.root / "shots", demo=True, typing=True)
            self.run_globals["run_input_bench"](self.root)
        inspect.assert_not_called()
        smoke, bench = isolated.call_args_list
        self.assertEqual(smoke.args[2], 55)
        self.assertEqual(smoke.kwargs, {"offline": "offline"})
        self.assertEqual((bench.args[2], bench.args[4]), (19.5, "small"))
        self.assertEqual(bench.kwargs, {"offline": "offline"})

    def test_inherited_names_are_dropped_before_any_action(self):
        seen = []
        names = INHERITED | INHERITED_INPUT
        fakes = {
            "parse": lambda _arguments: lambda _work: seen.append(names.keys() & os.environ.keys()),
            "shared_directory": lambda: self.root,
        }
        with mock.patch.dict(os.environ, names), mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(self.run_globals["signal"], "signal"):
            self.assertEqual(self.run_globals["main"]([]), 0)
        self.assertEqual(seen, [set()])

    def test_restart_check_is_routed_with_the_demo_media(self):
        smoke = mock.Mock()
        with mock.patch.dict(self.run_globals, {"run_smoke": smoke}):
            self.run_globals["parse"](["profile-smoke", "shots"])("work")
            self.assertIsNone(self.run_globals["parse"](["profile-smoke", "--loop"]))
            self.assertIsNone(self.run_globals["parse"](["--no-save"]))
        smoke.assert_called_once_with("work", "shots", demo=True, restart=True)

    def test_private_smokes_take_no_argument_or_flag(self):
        check = mock.Mock()
        with mock.patch.dict(self.run_globals, {"run_private_smoke": check}):
            for command in ("handoff-smoke", "motion-smoke"):
                self.run_globals["parse"]([command])("work")
                check.assert_called_with("work", command)
                for arguments in (
                    [command, "shots"], [command, ""], [command, command], [command, "--audio"],
                    [command, "--loop"], [command, "--allow-network"], ["--demo", command],
                    ["--audio", command], ["--providers", "--allow-network", command],
                ):
                    with self.subTest(arguments=arguments):
                        self.assertIsNone(self.run_globals["parse"](arguments))
        self.assertEqual(check.call_count, 2)

    def test_private_smokes_run_isolated_and_print_their_result(self):
        for command in ("handoff-smoke", "motion-smoke"):
            name = command.replace("-", "_")
            check = mock.Mock(return_value={"check": name})
            modules = {
                "PIL": types.SimpleNamespace(Image=None),
                name: types.SimpleNamespace(**{name: check}),
            }
            isolated = mock.Mock(side_effect=lambda _work, _fixture, _cap, call, *_case, **_media: call())
            outside = mock.Mock()
            fakes = {
                "build_blood": lambda _work: "player",
                "make_fixture": lambda _work: "fixture",
                "make_offline": lambda _work: "offline",
                "isolated": isolated,
                "build_worker": outside,
                "twitch_access": outside,
                "demo_input": outside,
                "session_call": outside,
            }
            output = io.StringIO()
            with self.subTest(command=command), mock.patch.dict(sys.modules, modules), \
                    mock.patch.dict(self.run_globals, fakes), \
                    mock.patch.object(sys, "version_info", (3, 11, 0)), \
                    contextlib.redirect_stdout(output):
                self.run_globals["parse"]([command])(self.root)
                check.assert_called_once_with("player")
                self.assertEqual(isolated.call_args.args[:3], (self.root, "fixture", 55))
                self.assertEqual(isolated.call_args.args[4:], ("small",))
                self.assertEqual(isolated.call_args.kwargs, {"offline": "offline"})
                self.assertEqual(json.loads(output.getvalue()), {"check": name})
                outside.assert_not_called()
        self.assertEqual(list(self.root.iterdir()), [])

    def test_resize_check_and_resource_bench_are_routed(self):
        smoke = mock.Mock()
        with mock.patch.dict(self.run_globals, {"run_smoke": smoke}):
            self.run_globals["parse"](["resize-smoke", "shots"])("work")
        smoke.assert_called_once_with("work", "shots", demo=True, resize=True)
        self.assertIs(self.run_globals["parse"](["resource-bench"]), self.run_globals["run_resource_bench"])
        for arguments in (
            ["resize-smoke"], ["resize-smoke", ""], ["resize-smoke", "--loop"],
            ["resize-smoke", "shots", "--audio"], ["resource-bench", "small"],
            ["resource-bench", "--audio"], ["--demo", "resource-bench"],
        ):
            with self.subTest(arguments=arguments):
                self.assertIsNone(self.run_globals["parse"](arguments))

    def test_resize_check_and_resource_bench_run_isolated_without_the_desktop(self):
        shots = self.root / "shots"
        for arguments, name, cap, passed, case in (
            (["resize-smoke", str(shots)], "resize_smoke", 55, ("player", shots), ()),
            (["resource-bench"], "resource_bench", 19.5, ("player",), ("small",)),
        ):
            check = mock.Mock(return_value={"check": name})
            modules = {
                "PIL": types.SimpleNamespace(Image=None, ImageChops=None, ImageStat=None),
                name: types.SimpleNamespace(**{name: check}),
            }
            isolated = mock.Mock(side_effect=lambda _work, _fixture, _cap, call, *_case, **_media: call())
            outside = mock.Mock()
            fakes = {
                "build_blood": lambda _work: "player",
                "make_fixture": lambda _work: "fixture",
                "make_offline": lambda _work: "offline",
                "isolated": isolated,
                "build_worker": outside,
                "twitch_access": outside,
                "demo_input": outside,
                "hyprland_display": outside,
                "scale_override": outside,
                "session_call": outside,
            }
            output = io.StringIO()
            with self.subTest(name=name), mock.patch.dict(sys.modules, modules), \
                    mock.patch.dict(self.run_globals, fakes), \
                    mock.patch.object(sys, "version_info", (3, 11, 0)), \
                    mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                    contextlib.redirect_stdout(output):
                self.run_globals["parse"](arguments)(self.root)
                check.assert_called_once_with(*passed)
                self.assertEqual(isolated.call_args.args[:3], (self.root, "fixture", cap))
                self.assertEqual(isolated.call_args.args[4:], case)
                self.assertEqual(isolated.call_args.kwargs, {"offline": "offline"})
                self.assertEqual(json.loads(output.getvalue()), {"check": name})
                outside.assert_not_called()

    def test_resize_check_never_overwrites_a_folder(self):
        build = mock.Mock()
        modules = {"PIL": types.SimpleNamespace(Image=None, ImageChops=None, ImageStat=None),
                   "resize_smoke": types.SimpleNamespace(resize_smoke=mock.Mock())}
        with mock.patch.dict(sys.modules, modules), \
                mock.patch.dict(self.run_globals, {"build_blood": build}), \
                mock.patch.object(sys, "version_info", (3, 11, 0)), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                self.assertRaisesRegex(self.run_globals["Fail"], "already exists"):
            self.run_globals["parse"](["resize-smoke", str(self.root)])(self.root)
        build.assert_not_called()

    def test_scheme_follows_the_portal_then_the_theme_hint(self):
        for reply, theme, expected in (
            ("(<uint32 2>,)", "", "light"),
            ("(<uint32 1>,)", "Adwaita:light", "dark"),
            ("(<uint32 0>,)", "Adwaita:light", "light"),
            ("", "", "dark"),
        ):
            with self.subTest(reply=reply, theme=theme), \
                    mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": str(self.root), "GTK_THEME": theme},
                                    clear=True), \
                    mock.patch.object(self.run_globals["shutil"], "which", return_value="gdbus"), \
                    mock.patch.object(subprocess, "run") as run:
                run.return_value = subprocess.CompletedProcess([], 0 if reply else 1, reply, "")
                self.assertEqual(self.run_globals["system_scheme"](), expected)


class Providers(unittest.TestCase):
    BUS = "unix:path=/nonexistent/bus"
    # Stand-ins for what an owner's shell may hold that no provider process or player may see.
    HOSTILE = {
        "HTTPS_PROXY": "inherited", "NODE_OPTIONS": "inherited", "LD_PRELOAD": "inherited",
        "PYTHONPATH": "inherited", "TWITCH_REDIRECT_URI": "inherited", "XDG_CONFIG_DIRS": "inherited",
    }

    def setUp(self):
        self.run_globals = runpy.run_path(str(LAB / "run"))["parse"].__globals__
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)

    def helper(self):
        helper = self.root / "twitch/target/debug/blood-twitch"
        helper.parent.mkdir(parents=True)
        helper.touch(mode=0o700)
        return helper

    def access(self, environment):
        with mock.patch.dict(os.environ, environment, clear=True), \
                mock.patch.dict(self.run_globals, {"LAB": self.root}), \
                contextlib.redirect_stderr(io.StringIO()):
            return self.run_globals["twitch_access"]()

    def test_provider_mode_needs_both_flags_and_mixes_with_nothing(self):
        launch = mock.Mock()
        with mock.patch.dict(self.run_globals, {"interactive_providers": launch}):
            for flags in (
                [], ["--audio"], ["--diagnose"], ["--audio", "--diagnose"], ["--diagnose", "--audio"],
            ):
                self.run_globals["parse"](["--providers", "--allow-network", *flags])("work")
                launch.assert_called_with("work", flags)
        for arguments in (
            ["--providers"], ["--allow-network"], ["--providers", "--audio"],
            ["--allow-network", "--providers"], ["--demo", "--providers", "--allow-network"],
            ["--providers", "--allow-network", "--demo"], ["--providers", "--allow-network", "--loop"],
            ["--providers", "--allow-network", "--no-save"], ["--providers", "--allow-network", "--no-overlay"],
            ["--providers", "--allow-network", "--audio", "--audio"], ["--providers", "3"],
            ["--providers", "--allow-network", "--diagnose", "--diagnose"],
            ["--providers", "--allow-network", "--audio", "--diagnose", "--audio"],
            ["--providers", "--diagnose", "--allow-network"], ["--diagnose", "--providers", "--allow-network"],
            ["--diagnose"], ["--demo", "--diagnose"], ["--loop", "--diagnose"],
            ["provider-smoke"], ["provider-smoke", ""], ["provider-smoke", "--allow-network"],
        ):
            with self.subTest(arguments=arguments):
                self.assertIsNone(self.run_globals["parse"](arguments))

    def launch(self, environment, flags=()):
        """Provider mode with every outside part faked: the session's arguments, Popen and the portal."""
        seen = {}

        @contextlib.contextmanager
        def session(home, tools, **options):
            seen.update(home=home, tools=tools, options=options, env=dict(os.environ), cwd=Path.cwd())
            yield 7

        portal = mock.Mock()
        modules = {
            "PIL": types.SimpleNamespace(Image=None),
            "activation": types.SimpleNamespace(PortalActivation=portal),
            "provider_session": types.SimpleNamespace(provider_session=session),
            "provider_tools": types.SimpleNamespace(Tools=types.SimpleNamespace),
        }
        fakes = {
            "LAB": self.root,
            "build_blood": lambda _work: "player",
            "build_worker": lambda _work: ("node", "main.js"),
            "gpu_lock": contextlib.nullcontext,
            "system_scheme": lambda: "light",
            "session_call": mock.Mock(return_value=None),
        }
        # The saved theater choice must never resolve to the real account's folders.
        outside = {
            "DISPLAY": ":99", "HOME": str(self.root / "home"), "XDG_STATE_HOME": str(self.root / "state"),
        } | environment
        with mock.patch.dict(sys.modules, modules), mock.patch.dict(os.environ, outside, clear=True), \
                mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(sys, "version_info", (3, 11, 0)), \
                mock.patch.object(subprocess, "Popen") as popen, \
                contextlib.redirect_stderr(io.StringIO()):
            popen.return_value.wait.return_value = 0
            self.run_globals["parse"](["--providers", "--allow-network", *flags])(self.root)
        return seen, popen, portal

    def test_provider_player_and_session_start_from_a_private_environment(self):
        helper = self.helper()
        before = Path.cwd()
        seen, popen, portal = self.launch(self.HOSTILE | INHERITED | INHERITED_INPUT | {
            "DBUS_SESSION_BUS_ADDRESS": self.BUS, "TWITCH_CLIENT_ID": "abc123",
        })

        portal.assert_called_once_with(self.BUS)
        self.assertEqual(seen["options"].keys(), {"activate", "theater"})
        self.assertIs(seen["options"]["activate"], portal.return_value)
        self.assertEqual(seen["options"]["theater"].folder, self.root / "state/ghost-tv-blood-viewer")
        self.assertFalse((self.root / "state").exists())
        self.assertEqual(popen.call_args.args[0], ["player", "--providers", "7"])
        self.assertEqual(popen.call_args.kwargs["pass_fds"], (7,))
        self.assertEqual((seen["cwd"], popen.call_args.kwargs["cwd"]), (seen["home"], seen["home"]))
        self.assertEqual(Path.cwd(), before)
        private = self.HOSTILE.keys() | {
            "DBUS_SESSION_BUS_ADDRESS", "TWITCH_CLIENT_ID", "GTV_BLOOD_PROFILE", "GTV_BLOOD_SCALE",
            "GTV_BLOOD_OUTPUTS", "GTV_BLOOD_A11Y_BUS", "GTV_BLOOD_VIDEO_DIAG",
        }
        for env in (seen["env"], popen.call_args.kwargs["env"]):
            self.assertFalse(private & env.keys())
            self.assertEqual(env["HOME"], str(seen["home"]))
        tools = seen["tools"]
        self.assertEqual((tools.vault_bus, tools.client_id), (self.BUS, "abc123"))
        self.assertEqual(tools.twitch, (str(helper),))
        self.assertEqual(tools.worker, ("node", "main.js"))
        self.assertEqual(
            (tools.resolver, tools.fetcher, tools.streamlink),
            (("/usr/bin/yt-dlp",), ("/usr/bin/curl",), ("/usr/bin/streamlink",)),
        )

    def test_diagnostics_are_opt_in_for_the_provider_player_and_session(self):
        self.helper()
        inherited = {"GTV_BLOOD_VIDEO_DIAG": "1"}
        for flags, passed, expected in (
            ((), [], None),
            (("--diagnose",), [], "1"),
            (("--diagnose", "--audio"), ["--audio"], "1"),
            (("--audio", "--diagnose"), ["--audio"], "1"),
        ):
            with self.subTest(flags=flags):
                seen, popen, _portal = self.launch(inherited, flags)
                self.assertEqual(popen.call_args.args[0], ["player", "--providers", "7", *passed])
                for env in (seen["env"], popen.call_args.kwargs["env"]):
                    self.assertEqual(env.get("GTV_BLOOD_VIDEO_DIAG"), expected)

    def test_inherited_diagnostics_never_reach_an_action(self):
        seen = []
        fakes = {
            "parse": lambda _arguments: lambda _work: seen.append(os.environ.get("GTV_BLOOD_VIDEO_DIAG")),
            "shared_directory": lambda: self.root,
        }
        with mock.patch.dict(os.environ, {"GTV_BLOOD_VIDEO_DIAG": "1"}), \
                mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(self.run_globals["signal"], "signal"):
            self.assertEqual(self.run_globals["main"]([]), 0)
        self.assertEqual(seen, [None])

    def video_check(self, check, isolated):
        """`video-smoke` into a new folder with every outside part faked."""
        shots = self.root / "shots"
        cases = {"small": (1, 1, 60, 1, 1)}
        modules = {
            "PIL": types.SimpleNamespace(Image=None),
            "bench": types.SimpleNamespace(CASES=cases),
            "video_smoke": types.SimpleNamespace(video_smoke=check),
        }
        builds = {
            name: mock.Mock(return_value=result)
            for name, result in (
                ("build_blood", "player"), ("make_fixture", "fixture"), ("make_offline", "offline"),
            )
        }
        with mock.patch.dict(sys.modules, modules), \
                mock.patch.dict(self.run_globals, builds | {"isolated": isolated}), \
                mock.patch.object(sys, "version_info", (3, 11, 0)), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"):
            try:
                self.run_globals["parse"](["video-smoke", str(shots)])(self.root)
            finally:
                for build in builds.values():
                    build.assert_called_once()
                self.assertEqual(cases, {"small": (1, 1, 60, 1, 1)})
        return shots

    def test_video_check_runs_both_scales_in_their_own_private_screens(self):
        calls = []

        def isolated(work, fixture, cap, call, case_name, **media):
            # The screen size is listed only while its session runs.
            cases = sys.modules["bench"].CASES
            calls.append((work, fixture, cap, case_name, media, cases[case_name], len(cases)))
            return call()

        def check(_executable, output, scale):
            self.assertEqual(list(output.iterdir()), [])
            return {"scale": scale}

        check = mock.Mock(side_effect=check)
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            shots = self.video_check(check, isolated)
        media = {"offline": "offline", "first_scene": "fixture"}
        self.assertEqual(calls, [
            (self.root, "fixture", 55, "video100", media, (1000, 1260, 60, 1000, 1260), 2),
            (self.root, "fixture", 55, "video150", media, (1500, 1890, 60, 1500, 1890), 2),
        ])
        self.assertEqual(
            check.call_args_list,
            [mock.call("player", shots / "100", 100), mock.call("player", shots / "150", 150)],
        )
        self.assertEqual(
            [json.loads(line) for line in output.getvalue().splitlines()],
            [{"scale": 100}, {"scale": 150}],
        )

    def test_a_failed_video_check_leaves_no_extra_screen_size(self):
        isolated = mock.Mock(side_effect=self.run_globals["Fail"]("stopped"))
        with self.assertRaisesRegex(self.run_globals["Fail"], "stopped"):
            self.video_check(mock.Mock(), isolated)
        isolated.assert_called_once()

    def test_video_check_never_overwrites_a_folder(self):
        build = mock.Mock()
        modules = {
            "PIL": types.SimpleNamespace(Image=None),
            "bench": types.SimpleNamespace(CASES={}),
            "video_smoke": types.SimpleNamespace(video_smoke=mock.Mock()),
        }
        with mock.patch.dict(sys.modules, modules), \
                mock.patch.dict(self.run_globals, {"build_blood": build}), \
                mock.patch.object(sys, "version_info", (3, 11, 0)), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                self.assertRaisesRegex(self.run_globals["Fail"], "already exists"):
            self.run_globals["parse"](["video-smoke", str(self.root)])(self.root)
        build.assert_not_called()
        for arguments in (["video-smoke"], ["video-smoke", ""], ["video-smoke", "--audio"]):
            with self.subTest(arguments=arguments):
                self.assertIsNone(self.run_globals["parse"](arguments))

    def test_without_a_local_bus_no_page_can_be_opened(self):
        self.helper()
        seen, _popen, portal = self.launch({"DBUS_SESSION_BUS_ADDRESS": "autolaunch:"})
        portal.assert_not_called()
        self.assertIsNone(seen["options"]["activate"])

    def test_provider_player_takes_the_owner_scale(self):
        detect = mock.Mock()
        with mock.patch.dict(self.run_globals, {"hyprland_display": detect}):
            seen, popen, _portal = self.launch({"GTV_BLOOD_UI_SCALE": "150"})
        detect.assert_not_called()
        env = popen.call_args.kwargs["env"]
        self.assertEqual(env["GTV_BLOOD_SCALE"], "150")
        self.assertNotIn("GTV_BLOOD_UI_SCALE", env)
        self.assertNotIn("GTV_BLOOD_SCALE", seen["env"])

    def test_only_the_provider_player_is_told_about_the_screens(self):
        detect = mock.Mock(return_value={"GTV_BLOOD_OUTPUTS": OUTPUTS})
        with mock.patch.dict(self.run_globals, {"hyprland_display": detect}):
            seen, popen, _portal = self.launch({})
        self.assertEqual(popen.call_args.kwargs["env"]["GTV_BLOOD_OUTPUTS"], OUTPUTS)
        self.assertNotIn("GTV_BLOOD_OUTPUTS", seen["env"])

    def test_an_old_python_is_refused_with_what_to_do(self):
        build = mock.Mock()
        with mock.patch.object(sys, "version_info", (3, 10, 14)), \
                mock.patch.dict(self.run_globals, {"build_blood": build}):
            for arguments in (
                ["--providers", "--allow-network"], ["provider-smoke", str(self.root / "shots")],
                ["handoff-smoke"], ["motion-smoke"],
            ):
                with self.subTest(arguments=arguments), \
                        self.assertRaisesRegex(self.run_globals["Fail"], "3.11 or newer"):
                    self.run_globals["parse"](arguments)(self.root)
        build.assert_not_called()
        self.assertFalse((self.root / "shots").exists())

    def test_twitch_is_given_only_a_local_bus_and_a_well_formed_client_id(self):
        self.assertEqual(self.access({"DBUS_SESSION_BUS_ADDRESS": self.BUS}), ((), "", ""))
        helper = (str(self.helper()),)
        self.assertEqual(self.access({"DBUS_SESSION_BUS_ADDRESS": self.BUS}), (helper, self.BUS, ""))
        for address in ("tcp:host=127.0.0.1,port=1", "autolaunch:", self.BUS + ";tcp:host=a,port=1"):
            with self.subTest(address=address):
                self.assertEqual(self.access({"DBUS_SESSION_BUS_ADDRESS": address}), (helper, "", ""))
        self.assertEqual(self.access({"TWITCH_CLIENT_ID": "Not an id"}), ((), "", ""))

    def test_worker_is_bundled_into_a_new_folder_without_the_owner_environment(self):
        script = self.root / "sidecars/youtube-worker/build.ts"
        script.parent.mkdir(parents=True)
        script.touch()
        work = self.root / "work"
        work.mkdir()

        def bundle(command, **_options):
            outdir = Path(command[-1])
            # build.ts deletes this folder first.
            self.assertFalse(outdir.exists())
            self.assertIn(work, outdir.parents)
            outdir.mkdir()
            (outdir / "main.js").touch()

        with mock.patch.dict(os.environ, self.HOSTILE, clear=True), \
                mock.patch.dict(self.run_globals, {"ROOT": self.root}), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="/usr/bin/node"), \
                mock.patch.object(subprocess, "run", side_effect=bundle) as run:
            node, main = self.run_globals["build_worker"](work)
        self.assertEqual(node, "/usr/bin/node")
        self.assertTrue(Path(main).is_file())
        self.assertFalse(self.HOSTILE.keys() & run.call_args.kwargs["env"].keys())
        self.assertIn(work, Path(run.call_args.kwargs["cwd"]).parents)

    def test_a_failed_worker_build_leaves_youtube_off(self):
        script = self.root / "sidecars/youtube-worker/build.ts"
        script.parent.mkdir(parents=True)
        script.touch()
        with mock.patch.dict(self.run_globals, {"ROOT": self.root}), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="/usr/bin/node"), \
                mock.patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(1, "node")), \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(self.run_globals["build_worker"](self.root), ())

    def test_provider_check_runs_isolated_with_fakes_only(self):
        modules = {
            "PIL": types.SimpleNamespace(Image=None, ImageChops=None, ImageStat=None),
            "provider_smoke": types.SimpleNamespace(provider_smoke=mock.Mock()),
        }
        isolated = mock.Mock(return_value={})
        build_worker = mock.Mock()
        fakes = {
            "build_blood": lambda _work: "player",
            "build_worker": build_worker,
            "make_fixture": lambda _work: "fixture",
            "make_offline": lambda _work: "offline",
            "isolated": isolated,
        }
        with mock.patch.dict(sys.modules, modules), mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(sys, "version_info", (3, 11, 0)), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                contextlib.redirect_stdout(io.StringIO()):
            self.run_globals["parse"](["provider-smoke", str(self.root / "shots")])(self.root)
        self.assertEqual(isolated.call_args.args[2], 55)
        self.assertEqual(isolated.call_args.kwargs, {"offline": "offline"})
        build_worker.assert_not_called()


class Preference(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.folder = self.root / "state/ghost-tv-blood-viewer"
        self.preference = viewer_preferences.TheaterPreference(self.folder)

    def test_the_folder_comes_from_the_owner_state_home(self):
        for environment, expected in (
            ({"XDG_STATE_HOME": str(self.root / "state")}, self.folder),
            ({"XDG_STATE_HOME": "relative"}, self.root / ".local/state/ghost-tv-blood-viewer"),
            ({}, self.root / ".local/state/ghost-tv-blood-viewer"),
        ):
            with self.subTest(environment=environment), \
                    mock.patch.dict(os.environ, {"HOME": str(self.root)} | environment, clear=True):
                self.assertEqual(viewer_preferences.TheaterPreference.from_environment().folder, expected)

    def test_only_one_private_bit_is_kept(self):
        self.assertFalse(self.preference.load())
        self.assertFalse((self.root / "state").exists())
        for enabled, stored in ((True, b"1\n"), (False, b"0\n")):
            with self.subTest(enabled=enabled):
                self.assertTrue(self.preference.save(enabled))
                self.assertIs(self.preference.load(), enabled)
                self.assertEqual((self.folder / "theater").read_bytes(), stored)
        self.assertEqual([path.name for path in self.folder.iterdir()], ["theater"])
        self.assertEqual([path.name for path in (self.root / "state").iterdir()], [self.folder.name])
        self.assertEqual(self.folder.stat().st_mode & 0o777, 0o700)
        self.assertEqual((self.folder / "theater").stat().st_mode & 0o777, 0o600)

    def test_unexpected_contents_read_as_off(self):
        self.folder.mkdir(parents=True, mode=0o700)
        for stored in (b"", b"1", b"1\n\n", b"true\n"):
            with self.subTest(stored=stored):
                (self.folder / "theater").write_bytes(stored)
                self.assertFalse(self.preference.load())
        (self.folder / "theater").unlink()
        os.mkfifo(self.folder / "theater", 0o600)
        self.assertFalse(self.preference.load())

    def test_links_are_not_followed(self):
        target = self.root / "elsewhere"
        target.write_bytes(b"1\n")
        self.folder.mkdir(parents=True, mode=0o700)
        (self.folder / "theater").symlink_to(target)
        self.assertFalse(self.preference.load())
        self.assertTrue(self.preference.save(False))
        self.assertEqual(target.read_bytes(), b"1\n")
        self.assertFalse((self.folder / "theater").is_symlink())

        linked = self.root / "linked"
        linked.symlink_to(self.root / "state")
        through = viewer_preferences.TheaterPreference(linked / self.folder.name)
        self.assertFalse(through.save(True))
        self.assertFalse(through.load())
        self.assertEqual((self.folder / "theater").read_bytes(), b"0\n")

    def test_an_unsafe_or_unusable_folder_fails_quietly(self):
        self.folder.mkdir(parents=True)
        self.folder.chmod(0o770)
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            self.assertFalse(self.preference.save(True))
            self.assertFalse(self.preference.load())
            blocked = self.root / "file"
            blocked.touch()
            for folder in (blocked / "inside", Path("relative")):
                self.assertFalse(viewer_preferences.TheaterPreference(folder).save(True))
        self.assertEqual(output.getvalue(), "")
        self.assertFalse(list(self.folder.iterdir()))


class Batch(unittest.TestCase):
    """Play.cmd only runs on Windows, so these read it."""

    TEXT = (LAB / "windows/Play.cmd").read_text(encoding="ascii")

    def mode(self, name):
        return re.search(rf"^:{name}\n(.*?)^goto start$", self.TEXT, re.M | re.S)[1]

    def test_only_the_demo_command_saves(self):
        self.assertIn('set "SAVE=1"', self.mode("mode_demo"))
        self.assertNotIn("SAVE", self.mode("mode_demo_temp"))
        for name in ("mode_demo", "mode_demo_temp"):
            self.assertIn('set "ARGS=--demo"\n', self.mode(name))
        self.assertEqual(self.TEXT.count('set "SAVE=1"'), 1)

    def test_the_saved_folder_is_left_for_the_player_to_create(self):
        for line in self.TEXT.splitlines():
            if "mkdir" in line:
                self.assertNotIn("SAVE_IN", line)
                self.assertNotIn("ghost-tv-blood-demo", line)

    def test_inherited_names_are_cleared_before_the_arguments_are_read(self):
        head = self.TEXT.partition("goto usage")[0]
        for name in INHERITED:
            self.assertIn(f'set "{name}="', head)


if __name__ == "__main__":
    unittest.main()
