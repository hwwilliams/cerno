"""Tests what tools/speed.py concludes, with small scripts in place of the speed tests (#337).

    python3 tools/test_speed.py
"""

import argparse
import contextlib
import io
import tempfile
import unittest
from pathlib import Path

import speed

FRAMES = "240 frames: median {0} ms, p99 {1} ms, worst 30.000 ms"
LIMIT = "thread 'x' (1) panicked at y.rs:1:2:\np99 was 20ms"
BROKEN = "thread 'x' (1) panicked at y.rs:1:2:\nonly 3 of 49 cells had thumbnails"


class Compare(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)
        (self.folder / "samples").mkdir()
        speed.OUTPUT = self.folder / "output.txt"
        speed.MOST_SECONDS = 1
        speed.wait_for_quiet = lambda minutes: None
        # These tests may run on a busy computer.
        speed.MOST_OTHERS = float("inf")

    def program(self, side, *runs):
        """A script whose n-th run does what the n-th of `runs` says, and later ones the last."""
        script = self.folder / side
        cases = "".join(f"{i}) {run} ;;\n" for i, run in enumerate(runs[:-1], 1))
        script.write_text(
            '#!/bin/sh\necho >> "$0.runs"\ncase $(wc -l < "$0.runs") in\n'
            f"{cases}*) {runs[-1]} ;;\nesac\n",
            encoding="utf-8",
        )
        script.chmod(0o755)
        return {"scroll_speed": script}

    def compare(self, base, change):
        sides = {"base": self.program("base", *base), "change": self.program("change", *change)}
        given = argparse.Namespace(runs=5, wait=0)
        with contextlib.redirect_stdout(io.StringIO()) as self.printed:
            return speed.compare("scroll_speed", sides, self.folder / "samples", given)

    def runs(self, side):
        return len((self.folder / f"{side}.runs").read_text(encoding="utf-8"))

    def test_every_run_slower_counts(self):
        slower = self.compare([frames(7), frames(8)], [frames(9)])
        numbers = ["Scroll, median, ms", "Scroll, 99%, ms"]
        self.assertEqual(slower, [f"scroll_speed: {what}" for what in numbers])
        self.assertEqual(self.runs("change"), 5)

    def test_overlapping_runs_end_the_test_early(self):
        self.assertEqual(self.compare([frames(7), frames(9)], [frames(8)]), [])
        self.assertEqual(self.runs("change"), 2)

    def test_a_number_that_stands_apart_gets_every_run(self):
        slower = self.compare([frames(7), frames(9)], [frames(8, slowest=20)])
        self.assertEqual(slower, ["scroll_speed: Scroll, 99%, ms"])
        self.assertEqual(self.runs("change"), 5)

    def test_a_small_change_is_the_same(self):
        self.assertEqual(self.compare([frames(100)], [frames(109)]), [])

    def test_a_missed_time_limit_keeps_its_numbers(self):
        slower = self.compare([frames(20, LIMIT)], [frames(30, LIMIT)])
        self.assertEqual(len(slower), 2)
        self.assertIn("missed a time limit. p99 was 20ms", self.printed.getvalue())

    def test_any_other_failure_gives_no_result(self):
        hangs = f"{frames(7)}; exec sleep 5"
        for bad in [frames(5, BROKEN), "exit 101", "exit 0", "kill -SEGV $$", hangs]:
            for base, change in [([frames(7)], [frames(7), bad]), ([bad], [frames(7)])]:
                with self.subTest(base=base, change=change), self.assertRaises(speed.CantTell):
                    for side in ["base", "change"]:
                        (self.folder / f"{side}.runs").unlink(missing_ok=True)
                    self.compare(base, change)

    def test_a_computer_that_stays_busy_gives_no_result(self):
        speed.MOST_OTHERS = float("-inf")
        with self.assertRaises(speed.NeverQuiet):
            self.compare([frames(7)], [frames(7)])


class Read(unittest.TestCase):
    def test_units_and_repeated_lines(self):
        line = "{0}: 6 photos, median {1} on one thread, {2} a second on 8\n"
        output = line.format("JPEG preview", "950.5 µs", 990)
        output += line.format("RAF preview", "1.2s", 9)
        numbers = speed.read("thumb_speed", output)
        self.assertEqual(numbers["JPEG preview, one thread, ms"], 0.9505)
        self.assertEqual(numbers["RAF preview, one thread, ms"], 1200)
        self.assertEqual(numbers["RAF preview, all threads, a second"], 9)
        names = ["From the disk", "From memory", "With the cache filled"]
        opened = "{}: first screen {} ms, every photo's details 9 ms\n"
        output = "".join(opened.format(name, time) for name in names for time in [1, 5, 3])
        self.assertEqual(speed.read("open_speed", output)["From memory, first screen, ms"], 3)

    def test_less_of_a_rate_is_slower(self):
        self.assertEqual(speed.verdict("a second", [10, 11], [7, 8])[1], "SLOWER")
        self.assertEqual(speed.verdict("a, ms", [10, 11], [7, 8])[1], "faster")
        self.assertEqual(speed.verdict("a, ms", [0, 0], [8, 9])[1], "SLOWER")


def frames(milliseconds, failure=None, slowest=None):
    """Shell commands that print what the scrolling test does, and then fail with `failure`."""
    line = f"echo '{FRAMES.format(milliseconds, slowest or milliseconds)}'"
    return f'{line}; cat <<"END"\n{failure}\nEND\nexit 101' if failure else line


if __name__ == "__main__":
    unittest.main()
