import contextlib
import io
import os
import re
import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
INHERITED = {"GTV_BLOOD_PROFILE": "inherited", "GTV_BLOOD_SCHEME": "inherited"}


class Launch(unittest.TestCase):
    def setUp(self):
        self.run_globals = runpy.run_path(str(LAB / "run"))["parse"].__globals__
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.state = self.root / "state"

    def play(self, arguments):
        """The player's command and environment, with nothing built or started."""
        offline = self.root / "offline"
        offline.mkdir(exist_ok=True)
        scheme = mock.Mock(return_value="light")
        fakes = {
            "build_blood": lambda _work: "player",
            "make_offline": lambda _work: offline,
            "make_fixture": lambda _work: None,
            "gpu_lock": contextlib.nullcontext,
            "system_scheme": scheme,
        }
        outside = {"DISPLAY": ":99", "HOME": str(self.root / "home"), "XDG_STATE_HOME": str(self.state)}
        with mock.patch.dict(os.environ, outside | INHERITED, clear=True), \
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

    def test_inherited_names_are_dropped_before_any_action(self):
        seen = []
        fakes = {
            "parse": lambda _arguments: lambda _work: seen.append(INHERITED.keys() & os.environ.keys()),
            "shared_directory": lambda: self.root,
        }
        with mock.patch.dict(os.environ, INHERITED), mock.patch.dict(self.run_globals, fakes), \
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
