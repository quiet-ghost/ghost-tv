import os
import unittest
from unittest import mock

import input_smoke
from bench import BenchError


class Parsing(unittest.TestCase):
    def test_edit_status_holds_seven_numbers_and_nothing_else(self):
        self.assertEqual(input_smoke.parse_edit("7:4:0:2:1:-1:1"), (7, 4, 0, 2, 1, -1, 1))
        for value in (None, "", "7:4:0:2:1:-1", "7:4:0:3:1:-1:1", "7:4:0:2:1:-1:1:text"):
            with self.subTest(value=value):
                self.assertIsNone(input_smoke.parse_edit(value))

    def test_gdbus_strings_keep_quotes_and_escapes(self):
        for reply, text in (("(<'Settings'>,)\n", "Settings"), ("('entry',)\n", "entry"),
                            ('(<"Tom\'s clip">,)', "Tom's clip"), ("(<'a\\u200db'>,)", "a\u200db")):
            with self.subTest(reply=reply):
                self.assertEqual(input_smoke.parse_string(reply), text)
        self.assertIsNone(input_smoke.parse_string(None))
        self.assertIsNone(input_smoke.parse_string("(<3>,)"))

    def test_states_are_two_words_of_bits(self):
        self.assertTrue(input_smoke.has_state("([uint32 4096, 0],)", 12))
        self.assertTrue(input_smoke.has_state("([uint32 0, 1],)", 32))
        self.assertFalse(input_smoke.has_state("([uint32 2048, 0],)", 12))
        self.assertFalse(input_smoke.has_state(None, 12))


class MenuKey(unittest.TestCase):
    def test_shift_f10_stands_in_for_a_missing_menu_key(self):
        for code, sent in ((135, mock.call("Menu")), (0, mock.call("F10", input_smoke.SHIFT))):
            typist = input_smoke.Typist.__new__(input_smoke.Typist)
            typist.x11 = mock.Mock(**{"XKeysymToKeycode.return_value": code})
            typist.display = None
            with self.subTest(code=code), mock.patch.object(typist, "key") as key:
                typist.menu_key()
                self.assertEqual(key.mock_calls, [sent])


class Guard(unittest.TestCase):
    def test_a_desktop_environment_is_refused(self):
        inside = input_smoke.PRIVATE_ROOT + "test"
        private = {"HOME": inside, "XDG_RUNTIME_DIR": inside, "SWAYSOCK": inside, "DISPLAY": ":9"}
        outside = [{name: "/run/user/1000"} for name in ("HOME", "XDG_RUNTIME_DIR", "SWAYSOCK")]
        for change in (*outside, {"DISPLAY": "remote:0"}, {"HOME": ""}):
            with self.subTest(change=change), \
                    mock.patch.object(input_smoke, "private_session", return_value=(1, "HEADLESS-1")), \
                    mock.patch.dict(os.environ, private | change, clear=True), \
                    self.assertRaises(BenchError):
                input_smoke.private_environment()

    def test_an_x_server_from_another_session_is_refused(self):
        inside = input_smoke.PRIVATE_ROOT + "test"
        private = {"HOME": inside, "XDG_RUNTIME_DIR": inside, "SWAYSOCK": inside, "DISPLAY": ":9"}
        with mock.patch.object(input_smoke, "private_session", return_value=(1, "HEADLESS-1")), \
                mock.patch.object(input_smoke, "peer_pid", return_value=1), \
                mock.patch.dict(os.environ, private, clear=True), \
                self.assertRaises(BenchError):
            input_smoke.private_environment()


if __name__ == "__main__":
    unittest.main()
