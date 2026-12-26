"""Checks the input bench's parsing and summaries; starts no player and needs no display."""

import tempfile
import unittest
from pathlib import Path

from bench import BenchError
from input_bench import BOUNDARIES, SMALL, memory_summary, parse_edit, resident_kb, summarize


class InputBenchTest(unittest.TestCase):
    def test_edit_status_parses_all_seven_fields(self):
        found = parse_edit("4:1:0:1:2:-1:0")
        self.assertEqual((found.caret, found.anchor, found.preedit), (4, 1, 0))
        self.assertEqual((found.menu, found.selected, found.tip, found.toast), (1, 2, -1, 0))

    def test_edit_status_rejects_anything_else(self):
        for value in (None, 4, "", "4:1:0:1:2:-1", "4:1:0:3:2:-1:0", "4:1:0:1:2:-1:0:text"):
            self.assertIsNone(parse_edit(value), value)

    def test_summaries_give_counts_and_percentiles(self):
        found = summarize({"edit": [float(n) for n in range(1, 21)], "grid_scroll": []})
        self.assertEqual(found["edit"], {"count": 20, "p50_ms": 11.0, "p95_ms": 19.0})
        self.assertEqual(found["grid_scroll"], {"count": 0, "p50_ms": None, "p95_ms": None})

    def test_every_timed_event_states_its_boundary(self):
        self.assertIn("start", BOUNDARIES)
        self.assertNotIn("scanout", " ".join(BOUNDARIES.values()))

    def test_window_is_short_enough_for_the_palette_to_scroll(self):
        # All commands fit in the 343 px popup of a 360 px window, and a wheel step then changes nothing.
        self.assertLess(SMALL[1], 343)

    def test_resident_size_comes_from_the_named_process(self):
        with tempfile.TemporaryDirectory() as directory:
            process = Path(directory) / "42"
            process.mkdir()
            (process / "status").write_text("Name:\tplayer\nVmRSS:\t   1234 kB\n")
            self.assertEqual(resident_kb(42, Path(directory)), 1234)
            with self.assertRaises(BenchError):
                resident_kb(43, Path(directory))

    def test_memory_growth_is_measured_over_the_later_half(self):
        found = memory_summary([100, 180, 200, 201, 202], 199)
        self.assertEqual(found["after_warmup_kb"], 100)
        self.assertEqual(found["late_growth_kb"], 2)
        self.assertEqual((found["max_kb"], found["after_idle_kb"]), (202, 199))


if __name__ == "__main__":
    unittest.main()
