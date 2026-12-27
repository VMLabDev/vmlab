"""tone-breaks.py finds made-up faults in a corrected tone, and none in a clean one (card #3489)."""

import importlib.util
from pathlib import Path
import unittest

import numpy as np

spec = importlib.util.spec_from_file_location("tone_breaks", Path(__file__).with_name("tone-breaks.py"))
tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tool)

TONES = [440.0, 443.0]
SECONDS = 12
RATE = tool.RATE


def corrected(ppm, swing=0.0):
    """The positions of a tone that is read `ppm` faster, with a rate that swings slowly by `swing` around it."""
    at = np.arange(SECONDS * RATE)
    speed = 1 + (ppm + swing * np.sin(2 * np.pi * at / RATE / 5)) * 1e-6
    return np.cumsum(speed) + 0.37


def sound(positions):
    """The tone at `positions` as 16-bit samples, silence where they are NaN, and silence around it."""
    samples = np.nan_to_num(tool.tone(positions, TONES))
    return np.pad(np.rint(samples).astype("<i2"), ((1234, 777), (0, 0)))


class Tone(unittest.TestCase):
    def found(self, positions):
        numbers, found = tool.breaks(sound(positions), TONES)
        self.assertIsNotNone(numbers)
        return numbers, found

    def test_a_clean_corrected_tone_has_no_break(self):
        for ppm, swing in ((0, 0), (100, 0), (-100, 50), (1000, 200), (-1000, 1000), (0, 2000)):
            with self.subTest(ppm=ppm, swing=swing):
                numbers, found = self.found(corrected(ppm, swing))
                self.assertEqual(found, [])
                if not swing:
                    self.assertAlmostEqual(numbers["ppm"], ppm, delta=2)

    def test_each_fault_is_found_with_its_kind_and_size(self):
        cut = 5 * RATE + 77
        for ppm in (0, 100, -1000):
            clean = corrected(ppm, 50)
            for frames in (1, 2, 48, 109, 256, 512, 2400, 20_000):
                left, right = clean[:cut], clean[cut:]
                hole = np.full(frames, np.nan)
                silent = frames >= 48
                faults = {
                    "missing": (np.r_[left, clean[cut + frames :]], frames),
                    "repeated": (np.r_[left, clean[cut - frames :]], -frames),
                }
                if silent:
                    faults["waited"] = (np.r_[left, hole, right], -frames)
                    faults["replaced"] = (np.r_[left, hole, clean[cut + frames :]], 0)
                for kind, (positions, shift) in faults.items():
                    with self.subTest(ppm=ppm, frames=frames, kind=kind):
                        _, found = self.found(positions)
                        self.assertEqual(len(found), 1, found)
                        second, what, quiet, moved = found[0]
                        self.assertEqual(what, kind)
                        # The shift is in frames of the source, of which a corrected tone moves more or fewer.
                        self.assertAlmostEqual(moved, shift * (1 + ppm * 1e-6), delta=1)
                        self.assertAlmostEqual(second, (cut + 1234) / RATE, delta=0.02)
                        if kind in ("waited", "replaced"):
                            self.assertAlmostEqual(quiet, frames, delta=3)

    def test_many_faults_are_counted_one_by_one(self):
        positions = corrected(-100)
        for second in range(2, 10):
            positions[second * RATE : second * RATE + 512] = np.nan
        positions[11 * RATE] += 5000
        _, found = self.found(positions)
        self.assertEqual([b[1] for b in found], ["replaced"] * 8 + ["damaged"])

    def test_a_fault_in_the_first_and_the_last_blocks_is_found(self):
        for cut in (700, 1000, 1300, SECONDS * RATE - 700):
            with self.subTest(cut=cut):
                clean = corrected(100)
                _, found = self.found(np.r_[clean[:cut], clean[cut - 1 :]])
                self.assertEqual([b[1] for b in found], ["repeated"])

    def test_silence_alone_is_no_tone(self):
        self.assertEqual(tool.breaks(np.zeros((RATE, 2), "<i2"), TONES), (None, []))


if __name__ == "__main__":
    unittest.main()
