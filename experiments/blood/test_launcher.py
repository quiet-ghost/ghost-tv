import contextlib
import io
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

LAB = Path(__file__).resolve().parent
INHERITED = {"GTV_BLOOD_PROFILE": "inherited", "GTV_BLOOD_SCHEME": "inherited"}
INHERITED_INPUT = {"GTV_BLOOD_A11Y_BUS": "inherited", "GTV_BLOOD_SCALE": "200"}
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
        self.assertFalse((DESKTOP.keys() | {"GTV_BLOOD_SCALE"}) & env.keys())

    def test_demo_without_an_accessibility_bus_still_starts(self):
        command, env, _scheme = self.play(["--demo", "--no-save"])
        self.assertEqual(command, ["player", "--demo"])
        self.assertFalse((INHERITED_INPUT.keys() | {"GTV_BLOOD_REDUCED_MOTION", "XMODIFIERS"}) & env.keys())

    def test_direct_player_is_given_no_input_variables(self):
        extra = DESKTOP | {"XMODIFIERS": "@im=test", "GTV_BLOOD_REDUCED_MOTION": "1"}
        _command, env, _scheme = self.play([], extra=extra)
        self.assertFalse((extra.keys() | INHERITED_INPUT.keys()) & env.keys())
        self.session_call.assert_not_called()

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
        fakes = {
            "build_blood": lambda _work: "player",
            "make_fixture": lambda _work: "fixture",
            "make_offline": lambda _work: "offline",
            "isolated": isolated,
        }
        with mock.patch.dict(sys.modules, modules), mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                contextlib.redirect_stdout(io.StringIO()):
            self.run_globals["run_smoke"](self.root, self.root / "shots", demo=True, typing=True)
            self.run_globals["run_input_bench"](self.root)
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
            for flags in ([], ["--audio"]):
                self.run_globals["parse"](["--providers", "--allow-network", *flags])("work")
                launch.assert_called_with("work", flags)
        for arguments in (
            ["--providers"], ["--allow-network"], ["--providers", "--audio"],
            ["--allow-network", "--providers"], ["--demo", "--providers", "--allow-network"],
            ["--providers", "--allow-network", "--demo"], ["--providers", "--allow-network", "--loop"],
            ["--providers", "--allow-network", "--no-save"], ["--providers", "--allow-network", "--no-overlay"],
            ["--providers", "--allow-network", "--audio", "--audio"], ["--providers", "3"],
            ["provider-smoke"], ["provider-smoke", ""], ["provider-smoke", "--allow-network"],
        ):
            with self.subTest(arguments=arguments):
                self.assertIsNone(self.run_globals["parse"](arguments))

    def test_provider_player_and_session_start_from_a_private_environment(self):
        helper = self.helper()
        seen = {}

        @contextlib.contextmanager
        def session(home, tools):
            seen.update(home=home, tools=tools, env=dict(os.environ), cwd=Path.cwd())
            yield 7

        modules = {
            "PIL": types.SimpleNamespace(Image=None),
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
        outside = self.HOSTILE | INHERITED | INHERITED_INPUT | {
            "DISPLAY": ":99", "HOME": str(self.root / "home"),
            "DBUS_SESSION_BUS_ADDRESS": self.BUS, "TWITCH_CLIENT_ID": "abc123",
        }
        before = Path.cwd()
        with mock.patch.dict(sys.modules, modules), mock.patch.dict(os.environ, outside, clear=True), \
                mock.patch.dict(self.run_globals, fakes), \
                mock.patch.object(subprocess, "Popen") as popen, \
                contextlib.redirect_stderr(io.StringIO()):
            popen.return_value.wait.return_value = 0
            self.run_globals["parse"](["--providers", "--allow-network"])(self.root)

        self.assertEqual(popen.call_args.args[0], ["player", "--providers", "7"])
        self.assertEqual(popen.call_args.kwargs["pass_fds"], (7,))
        self.assertEqual((seen["cwd"], popen.call_args.kwargs["cwd"]), (seen["home"], seen["home"]))
        self.assertEqual(Path.cwd(), before)
        private = self.HOSTILE.keys() | {
            "DBUS_SESSION_BUS_ADDRESS", "TWITCH_CLIENT_ID", "GTV_BLOOD_PROFILE", "GTV_BLOOD_SCALE",
            "GTV_BLOOD_A11Y_BUS",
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
                mock.patch.object(self.run_globals["shutil"], "which", return_value="tool"), \
                contextlib.redirect_stdout(io.StringIO()):
            self.run_globals["parse"](["provider-smoke", str(self.root / "shots")])(self.root)
        self.assertEqual(isolated.call_args.args[2], 55)
        self.assertEqual(isolated.call_args.kwargs, {"offline": "offline"})
        build_worker.assert_not_called()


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
