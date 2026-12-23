"""The comparison of the test pictures (macos-m1-pictures), with scenes that are wrong on purpose."""

import base64
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import re
import struct
import subprocess
import tarfile
import tempfile
import types
import unittest

FOLDER = Path(__file__).resolve().parent / "macos-m1-pictures"
SPEC = importlib.util.spec_from_file_location("macos_m1_pictures", FOLDER / "macos-m1-pictures.py")
PICTURES = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(PICTURES)
SIDE = 8


def picture(change=lambda x, y, pixel: pixel):
    """A picture of our own of 8x8 pixels, blue first: a square on a ground, each pixel through `change`."""
    out = b""
    for y in range(SIDE):
        for x in range(SIDE):
            inside = 2 <= x < 6 and 2 <= y < 6
            out += bytes(change(x, y, [30, 60, 200, 255] if inside else [90, 90, 90, 255]))
    return out


class Compare(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def write(self, name, scenes, form="bgra8", size=4):
        out = self.folder / name
        out.mkdir()
        lines = [{"macos": "1.0", "device": "a test"}]
        for scene, data in scenes.items():
            lines.append({"scene": scene, "format": form, "width": SIDE, "height": SIDE, "row_bytes": SIDE * size})
            (out / f"{scene}.raw").write_bytes(data)
        (out / "index.jsonl").write_text("\n".join(map(json.dumps, lines)))
        return out

    def verdicts(self, reference, got, again=None):
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            code = PICTURES.compare(types.SimpleNamespace(reference=reference, got=got, again=again))
        return code, output.getvalue()

    def one(self, changed, scene="solid_bgra8"):
        return self.verdicts(self.write("a", {scene: picture()}), self.write("b", {scene: changed}))

    def test_a_difference_at_the_limit_passes(self):
        code, text = self.one(picture(lambda x, y, p: [p[0] + 1, *p[1:]]))
        self.assertEqual(code, 0)
        self.assertIn("largest b=1 g=0 r=0 a=0, limit 1", text)

    def test_one_pixel_past_the_limit_fails_and_is_named(self):
        code, text = self.one(picture(lambda x, y, p: [p[0], p[1] + 2, *p[2:]] if (x, y) == (5, 3) else p))
        self.assertEqual(code, 1)
        self.assertIn("largest b=0 g=2 r=0 a=0", text)
        self.assertIn("1 of 64 pixels past it, the first at (5, 3)", text)

    def test_swapped_channels_fail(self):
        code, text = self.one(picture(lambda x, y, p: [p[2], p[1], p[0], p[3]]))
        self.assertEqual(code, 1)
        self.assertIn("largest b=170 g=0 r=170 a=0", text)
        self.assertIn("16 of 64 pixels past it, the first at (2, 2)", text)

    def test_a_missing_part_fails(self):
        code, text = self.one(picture(lambda x, y, p: [90, 90, 90, 255] if y >= 4 else p))
        self.assertEqual(code, 1)
        self.assertIn("8 of 64 pixels past it, the first at (2, 4)", text)

    def test_a_scene_that_was_not_drawn_fails(self):
        a = self.write("a", {"solid_bgra8": picture(), "solid_rgba8": picture()})
        b = self.write("b", {"solid_bgra8": picture()})
        code, text = self.verdicts(a, b)
        self.assertEqual(code, 1)
        self.assertRegex(text, "FAIL +solid_rgba8 +not drawn")

    def test_a_short_file_and_another_format_fail(self):
        a = self.write("a", {"solid_bgra8": picture()})
        code, text = self.verdicts(a, self.write("b", {"solid_bgra8": picture()[:-4]}))
        self.assertEqual(code, 1)
        self.assertIn("252 bytes, not 256", text)
        code, text = self.verdicts(a, self.write("c", {"solid_bgra8": picture()}, form="rgba8"))
        self.assertEqual(code, 1)
        self.assertIn("another size or format", text)

    def test_a_reference_that_differs_from_itself_is_none(self):
        a = self.write("a", {"solid_bgra8": picture()})
        again = self.write("b", {"solid_bgra8": picture(lambda x, y, p: [p[0] + 1, *p[1:]])})
        code, text = self.verdicts(a, self.write("c", {"solid_bgra8": picture()}), again)
        self.assertEqual(code, 1)
        self.assertRegex(text, "no reference +solid_bgra8 +the reference differs from itself")

    def test_a_nan_is_far_from_a_number(self):
        row = [0.5, float("inf"), 0.25, 1.0]
        for changed in ([float("nan"), *row[1:]], [0.5, 2.0, 0.25, 1.0]):
            reference, got = (struct.pack("<4e", *values) for values in (row, changed))
            self.assertEqual(PICTURES.compare_bytes("rgba16f", 1, reference, got, 1000)[1:], (1, (0, 0)))
        same = struct.pack("<4e", float("nan"), *row[1:])
        self.assertEqual(PICTURES.compare_bytes("rgba16f", 1, same, same, 0)[1:], (0, None))

    def test_the_packed_formats_decode_by_their_public_layout(self):
        # Metal's names give the fields from the low bit up: BGR10A2 has blue at bit 0, RG11B10Float has red there
        decode = lambda form, data: [list(pixel) for pixel in PICTURES.FORMATS[form][2](data)]
        self.assertEqual(decode("bgr10a2", struct.pack("<I", 1 | 2 << 10 | 3 << 20 | 1 << 30)), [[1, 2, 3, 1]])
        self.assertEqual(decode("rg11b10f", struct.pack("<I", 15 << 6 | 14 << 17 | 16 << 27)), [[1.0, 0.5, 2.0]])
        self.assertEqual(decode("bgra10xr", struct.pack("<4H", 1 << 6, 2 << 6, 3 << 6, 1023 << 6)), [[1, 2, 3, 1023]])

    def test_each_scene_of_the_program_has_a_limit(self):
        source = (FOLDER / "pictures.js").read_text()
        names = re.findall(r'\bS\.(\w+) =|\bS\["(\w+)', source)
        self.assertGreater(len(names), 30)
        for whole, start in names:
            PICTURES.limit_of(whole or start, "bgra8")

    def test_a_set_is_unpacked_and_no_other_file(self):
        packed = io.BytesIO()
        with tarfile.open(fileobj=packed, mode="w:gz") as archive:
            for name in ("./a_scene.raw", "./index.jsonl", "../out.raw", "./other.sh"):
                member = tarfile.TarInfo(name)
                member.size = 2
                archive.addfile(member, io.BytesIO(b"ok"))
        PICTURES.unpack(base64.b64encode(packed.getvalue()), self.folder / "set")
        self.assertEqual(sorted(path.name for path in self.folder.rglob("*") if path.is_file()), ["a_scene.raw", "index.jsonl"])

    def test_the_command_is_what_stands_after_the_two_dashes(self):
        args = PICTURES.parse(["draw", "out", "--scenes", "ca_*", "curve", "--", "vmlab", "exec", "mac", "--"])
        self.assertEqual((args.scenes, args.command), (["ca_*", "curve"], ["vmlab", "exec", "mac", "--"]))

    def test_the_program_for_the_machine_is_a_shell_script(self):
        text = PICTURES.script(["ca_*"])
        self.assertIn("'ca_*'", text)
        self.assertEqual(subprocess.run(["sh", "-n", "-c", text]).returncode, 0)


if __name__ == "__main__":
    unittest.main()
