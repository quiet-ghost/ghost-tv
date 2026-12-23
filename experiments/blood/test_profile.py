"""Native checks of profile.c. Everything happens inside fresh temporary directories."""

import ctypes
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

LAB = Path(__file__).resolve().parent
LIMIT = 32768
PROFILE = "GTV_BLOOD_PROFILE"
SCHEME = "GTV_BLOOD_SCHEME"

build = None


def setUpModule():
    global build
    if sys.platform != "linux":
        raise unittest.SkipTest("builds the Linux side of profile.c; CI covers Windows")
    build = tempfile.TemporaryDirectory(prefix="blood-profile-build-")
    compiler = os.environ.get("BLOOD_CC", "clang")
    env = {key: value for key, value in os.environ.items() if key != "ARGV0"}
    subprocess.run(
        [compiler, "-std=c17", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC",
         str(LAB / "profile.c"), "-o", str(Path(build.name, "profile.so"))],
        env=env,
        check=True,
        timeout=60,
    )


def tearDownModule():
    if build:
        build.cleanup()


def load(path):
    library = ctypes.CDLL(str(path))
    library.tv_profile_read.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
    library.tv_profile_read.restype = ctypes.c_int32
    library.tv_profile_write.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
    library.tv_profile_write.restype = ctypes.c_int32
    library.tv_profile_close.argtypes = []
    library.tv_profile_close.restype = None
    library.tv_system_dark.argtypes = []
    library.tv_system_dark.restype = ctypes.c_int32
    return library


def native_variable(name):
    """What C code sees, which os.environ does not notice being cleared."""
    getenv = ctypes.CDLL(None).getenv
    getenv.argtypes, getenv.restype = [ctypes.c_char_p], ctypes.c_char_p
    return getenv(name.encode())


class Case(unittest.TestCase):
    def setUp(self):
        environment = mock.patch.dict(os.environ)
        environment.start()
        self.addCleanup(environment.stop)
        os.environ.pop(PROFILE, None)
        os.environ.pop(SCHEME, None)
        temporary = tempfile.TemporaryDirectory(prefix="blood-profile-")
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.folder = self.root / "ghost-tv-blood-demo"
        self.state = self.folder / "state.txt"
        self.library = load(Path(build.name, "profile.so"))
        self.addCleanup(self.library.tv_profile_close)

    def read(self, path=None, library=None, capacity=LIMIT):
        """(result, bytes) of one read with the profile variable naming `path`."""
        os.environ[PROFILE] = str(path or self.folder)
        out = ctypes.create_string_buffer(capacity)
        result = (library or self.library).tv_profile_read(out, capacity)
        return result, out.raw[: max(result, 0)]

    def write(self, data, library=None):
        return (library or self.library).tv_profile_write(data, len(data))

    def seed(self, data=b"old"):
        self.folder.mkdir(mode=0o700, exist_ok=True)
        self.state.write_bytes(data)
        self.state.chmod(0o600)

    def assert_refused(self, path=None):
        self.assertEqual(self.read(path)[0], -2)
        self.assertEqual(self.write(b"new"), -1)


class Ephemeral(Case):
    def test_no_variable_means_no_storage(self):
        out = ctypes.create_string_buffer(LIMIT)
        self.assertEqual(self.library.tv_profile_read(out, LIMIT), -1)
        self.assertEqual(self.write(b"new"), -1)
        self.assertEqual(list(self.root.iterdir()), [])

    def test_write_needs_a_read_and_stops_at_close(self):
        self.assertEqual(self.write(b"new"), -1)
        self.assertEqual(self.read()[0], 0)
        self.library.tv_profile_close()
        self.library.tv_profile_close()
        self.assertEqual(self.write(b"new"), -1)
        self.assertFalse(self.state.exists())

    def test_scheme_is_light_only_when_named_and_is_consumed(self):
        for value, dark in (("light", 0), ("dark", 1), ("Light", 1), ("", 1)):
            with self.subTest(value=value):
                os.environ[SCHEME] = value
                self.assertEqual(self.library.tv_system_dark(), dark)
                self.assertIsNone(native_variable(SCHEME))
        self.assertEqual(self.library.tv_system_dark(), 1)


class Storage(Case):
    def test_round_trip_is_exact_private_and_leaves_no_temporary(self):
        data = b"v1\n\x00\xff\r\n"
        self.assertEqual(self.read(), (0, b""))
        self.assertIsNone(native_variable(PROFILE))
        self.assertEqual(self.write(data), 0)
        self.library.tv_profile_close()
        self.assertEqual(self.read(), (len(data), data))
        self.assertEqual(stat.S_IMODE(self.folder.stat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE(self.state.stat().st_mode), 0o600)
        self.assertFalse((self.folder / "state.tmp").exists())

    def test_missing_parents_are_created_private(self):
        folder = self.root / "state" / "ghost-tv-blood-demo"
        self.assertEqual(self.read(folder)[0], 0)
        self.assertEqual(stat.S_IMODE(folder.parent.stat().st_mode), 0o700)

    def test_replacement_never_rewrites_the_old_file(self):
        self.seed(b"old contents")
        self.assertEqual(self.read()[0], 12)
        with open(self.state, "rb") as before:
            self.assertEqual(self.write(b"new"), 0)
            self.assertEqual(before.read(), b"old contents")
        self.assertEqual(self.state.read_bytes(), b"new")

    def test_lengths_are_bounded(self):
        self.assertEqual(self.read()[0], 0)
        self.assertEqual(self.write(b""), -1)
        self.assertEqual(self.write(b"x" * (LIMIT + 1)), -1)
        self.assertFalse(self.state.exists())
        self.assertEqual(self.write(b"x" * LIMIT), 0)
        self.library.tv_profile_close()
        self.assertEqual(self.read()[0], LIMIT)

    def test_empty_or_oversized_files_are_left_alone(self):
        for data, capacity in ((b"", LIMIT), (b"x" * (LIMIT + 1), LIMIT + 8), (b"four", 3)):
            with self.subTest(length=len(data), capacity=capacity):
                self.seed(data)
                self.assertEqual(self.read(capacity=capacity)[0], -2)
                self.assertEqual(self.write(b"new"), -1)
                self.assertEqual(self.state.read_bytes(), data)

    def test_only_one_instance_holds_the_profile(self):
        copy = Path(build.name, f"second-{self.root.name}.so")
        shutil.copyfile(Path(build.name, "profile.so"), copy)
        second = load(copy)
        self.addCleanup(second.tv_profile_close)
        self.seed()
        self.assertEqual(self.read()[0], 3)
        self.assertEqual(self.read(library=second)[0], -2)
        self.assertEqual(self.write(b"second", second), -1)
        self.assertEqual(self.write(b"first"), 0)
        self.library.tv_profile_close()
        self.assertEqual(self.read(library=second), (5, b"first"))

    def test_read_only_state_is_read_but_not_replaced(self):
        self.seed()
        self.state.chmod(0o400)
        self.assertEqual(self.read(), (3, b"old"))
        self.assertEqual(self.write(b"new"), -1)
        self.assertEqual(self.state.read_bytes(), b"old")

    @unittest.skipIf(os.geteuid() == 0, "root can write to a read-only folder")
    def test_read_only_folder_keeps_the_old_state(self):
        self.seed()
        self.assertEqual(self.read()[0], 3)
        self.folder.chmod(0o500)
        try:
            self.assertEqual(self.write(b"new"), -1)
        finally:
            self.folder.chmod(0o700)
        self.assertEqual(self.state.read_bytes(), b"old")


class Changed(Case):
    """Writers that ignore the lock: an editor, or a player with a newer schema."""

    def assert_kept(self, data):
        self.assertEqual(self.write(b"new"), -1)
        if data is None:
            self.assertFalse(self.state.exists())
        else:
            self.assertEqual(self.state.read_bytes(), data)
        self.assertFalse((self.folder / "state.tmp").exists())

    def test_changed_contents_are_not_overwritten(self):
        cases = {
            "same length": b"new",
            "shorter": b"o",
            "newer schema": b"version 99\nfuture\n",
            "emptied": b"",
            "oversized": b"x" * (LIMIT + 1),
        }
        for what, data in cases.items():
            with self.subTest(what):
                self.seed()
                self.assertEqual(self.read(), (3, b"old"))
                self.state.write_bytes(data)
                self.assert_kept(data)
                self.library.tv_profile_close()

    def test_atomically_replaced_state_is_not_overwritten(self):
        self.seed()
        self.assertEqual(self.read()[0], 3)
        other = self.folder / "editor"
        other.write_bytes(b"edited")
        os.replace(other, self.state)
        self.assert_kept(b"edited")

    def test_created_state_is_not_overwritten(self):
        for data in (b"created", b""):
            with self.subTest(data=data):
                self.state.unlink(missing_ok=True)
                self.assertEqual(self.read()[0], 0)
                self.state.write_bytes(data)
                self.assert_kept(data)
                self.library.tv_profile_close()

    def test_removed_state_is_not_recreated(self):
        self.seed()
        self.assertEqual(self.read()[0], 3)
        self.state.unlink()
        self.assert_kept(None)

    def test_own_save_becomes_the_new_baseline(self):
        self.assertEqual(self.read()[0], 0)
        self.assertEqual(self.write(b"first"), 0)
        self.assertEqual(self.write(b"second"), 0)
        self.state.write_bytes(b"edited")
        self.assert_kept(b"edited")


class Unsafe(Case):
    def test_only_the_exact_absolute_folder_is_accepted(self):
        root = str(self.root)
        paths = (
            "ghost-tv-blood-demo",
            f"{root}/other",
            f"{root}/ghost-tv-blood-demo-2",
            f"{root}/ghost-tv-blood-demo/",
            f"{root}//ghost-tv-blood-demo",
            f"{root}/./ghost-tv-blood-demo",
            f"{root}/a/../ghost-tv-blood-demo",
            f"/{'a' * 5000}/ghost-tv-blood-demo",
        )
        for path in paths:
            with self.subTest(path=path[:200]):
                self.assert_refused(path)
                self.assertIsNone(native_variable(PROFILE))
        self.assertEqual(list(self.root.iterdir()), [])

    def test_linked_parent_or_folder_is_not_followed(self):
        target = self.root / "target"
        target.mkdir(mode=0o700)
        (self.root / "link").symlink_to(target)
        self.assert_refused(self.root / "link" / "ghost-tv-blood-demo")
        self.folder.symlink_to(target)
        self.assert_refused()
        self.assertEqual(list(target.iterdir()), [])

    def test_folders_others_can_change_are_refused(self):
        self.folder.mkdir(mode=0o700)
        self.folder.chmod(0o770)
        self.assert_refused()
        shared = self.root / "shared"
        shared.mkdir()
        shared.chmod(0o777)
        self.assert_refused(shared / "ghost-tv-blood-demo")
        self.assertEqual(list(shared.iterdir()), [])

    def test_linked_or_special_files_are_refused(self):
        other = self.root / "other"
        other.write_bytes(b"keep")
        plants = {
            "state symlink": ("state.txt", lambda path: path.symlink_to(other)),
            "state hard link": ("state.txt", lambda path: os.link(other, path)),
            "state directory": ("state.txt", lambda path: path.mkdir()),
            "state pipe": ("state.txt", lambda path: os.mkfifo(path)),
            "lock symlink": ("state.lock", lambda path: path.symlink_to(other)),
        }
        for number, (what, (name, plant)) in enumerate(plants.items()):
            with self.subTest(what):
                folder = self.root / str(number) / "ghost-tv-blood-demo"
                folder.mkdir(mode=0o700, parents=True)
                plant(folder / name)
                self.assert_refused(folder)
                self.assertEqual(other.read_bytes(), b"keep")

    def test_links_planted_after_the_read_are_not_written_through(self):
        other = self.root / "other"
        other.write_bytes(b"keep")
        self.assertEqual(self.read()[0], 0)
        (self.folder / "state.tmp").symlink_to(other)
        self.assertEqual(self.write(b"new"), 0)
        self.assertEqual(self.state.read_bytes(), b"new")
        self.state.unlink()
        self.state.symlink_to(other)
        self.assertEqual(self.write(b"newer"), -1)
        self.assertEqual(other.read_bytes(), b"keep")


if __name__ == "__main__":
    unittest.main()
