"""The comparison of the GPU programs (macos-m1-gpu), with pictures and answers that are wrong on purpose."""

import contextlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tempfile
import types
import unittest

FOLDER = Path(__file__).resolve().parent / "macos-m1-gpu"
SPEC = importlib.util.spec_from_file_location("macos_m1_gpu", FOLDER / "compare.py")
COMPARE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(COMPARE)


class Compare(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def folder_of(self, name, entries, value=0.5):
        out = self.folder / name
        out.mkdir()
        lines = []
        for scene, changed in entries.items():
            entry = {"scene": scene, "format": "rgba16f", "width": 4, "height": 4, "row_bytes": 32}
            lines.append(entry if changed != "error" else {"scene": scene, "error": "the GPU failed the job, code 98"})
            pixels = [value] * 64
            if isinstance(changed, float):
                pixels[4 * 6 + 1] += changed
            (out / f"{scene}.raw").write_bytes(struct.pack("<64e", *pixels))
        (out / "index.jsonl").write_text("\n".join(map(json.dumps, lines)))
        return out

    def pictures(self, got, scene="layers_bgra8_order0_clear", again=None):
        output, counts = io.StringIO(), io.StringIO()
        args = types.SimpleNamespace(reference=self.folder_of("mac", {scene: None}), got=self.folder_of("got", {scene: got}),
                                     again=self.folder_of("again", {scene: again}) if again else None)
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(counts):
            return COMPARE.pictures(args), output.getvalue(), counts.getvalue()

    def test_a_difference_within_the_limit_is_told_apart_from_the_same_bytes(self):
        code, lines, counts = self.pictures(1 / 64)
        self.assertEqual((code, lines), (0, ""))
        self.assertIn("1 same within the limit", counts)

    def test_a_pixel_past_the_limit_is_named_with_its_place(self):
        code, lines, _ = self.pictures(0.25)
        self.assertEqual(code, 1)
        self.assertIn("1 of 16 pixels", lines)
        self.assertIn("box (2, 1, 2, 1)", lines)

    def test_each_reference_of_the_mac_is_whole_and_has_a_limit(self):
        for scene, entry in COMPARE.OLD.load(FOLDER / "mac")[1].items():
            data = COMPARE.read_picture(FOLDER / "mac", scene)
            self.assertEqual(len(data), entry["row_bytes"] * entry["height"], scene)
            self.assertEqual(COMPARE.wrong_pixels(entry["format"], entry["width"], data, data, COMPARE.limit_of(scene)[0]), (0, 0, None))

    def test_a_scene_that_was_not_drawn_fails(self):
        code, lines, _ = self.pictures("error")
        self.assertEqual(code, 1)
        self.assertIn("NOT DRAWN: the GPU failed the job", lines)

    def test_a_scene_that_the_mac_draws_two_ways_is_no_reference(self):
        code, lines, _ = self.pictures(0.25, again=0.125)
        self.assertEqual(code, 0)
        self.assertIn("no reference", lines)

    def test_a_question_with_another_answer_is_told(self):
        paths = []
        for name, answer in (("a", "yes"), ("b", "no")):
            paths.append(self.folder / name)
            paths[-1].write_text(f"@1\tfamily.Apple8\nfamily.Apple8\t{answer}\nsamples.4\tyes\n")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(io.StringIO()):
            COMPARE.features(types.SimpleNamespace(reference=paths[0], got=paths[1:]))
        self.assertEqual(output.getvalue(), "family.Apple8\tyes\tno\n")

    def test_the_first_limit_that_fits_counts(self):
        for scene, limit in (("format_bgra8_nearest_own", 1 / (1 << 20)), ("format_astc4_nearest", 1 / (1 << 20)), ("block_blur_32x32_33x17", 1 / 64),
                             ("block32_bgra8_100x76", 2 * COMPARE.STEP), ("block_r32f_8x8_64x64", 1 / 1024), ("size_1x1_bgra8_load", 1 / 64), ("size_1x1_bgra8_clear", 1 / 1024)):
            self.assertEqual(COMPARE.limit_of(scene)[0], limit, scene)
        with self.assertRaises(KeyError):
            COMPARE.limit_of("speed_fill")


if __name__ == "__main__":
    unittest.main()
