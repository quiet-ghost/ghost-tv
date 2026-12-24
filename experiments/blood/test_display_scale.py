"""Builds test_display_scale.c over a stand-in X server and runs it; needs no display."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parent


@unittest.skipUnless(sys.platform == "linux", "the X11 scale rules are Linux only")
class DisplayScaleTest(unittest.TestCase):
    def test_scale_follows_the_screen_under_the_window(self):
        compiler = shutil.which("clang") or shutil.which("cc")
        self.assertIsNotNone(compiler, "install clang to check the scale rules")
        with tempfile.TemporaryDirectory(prefix="gtv-scale.") as directory:
            binary = Path(directory) / "display-scale"
            # libX11 only for the resource database; the C file stands in for everything else.
            built = subprocess.run(
                [
                    compiler, "-std=c17", "-Wall", "-Wextra", "-Werror",
                    str(LAB / "test_display_scale.c"), "-o", str(binary), "-lX11",
                ],
                cwd=directory, capture_output=True, text=True, timeout=60,
            )
            self.assertEqual(built.returncode, 0, built.stderr)
            ran = subprocess.run(
                [str(binary)], cwd=directory, env={}, capture_output=True, text=True, timeout=10
            )
            self.assertEqual(ran.returncode, 0, ran.stderr)


if __name__ == "__main__":
    unittest.main()
