#!/usr/bin/env python3
"""The same test pictures on a real M1 Mac and in the emulated one, compared (card #3027).

  macos-m1-pictures.py draw OUT [--scenes NAME...] -- COMMAND...   draw the scenes where COMMAND runs a program
  macos-m1-pictures.py compare REFERENCE GOT [--again REFERENCE2]  a line a scene, exit 1 when one fails

COMMAND is what stands in front of a program to run it on that machine: `ssh the-mac`, or `vmlab exec the-vm --`.
The scenes are in pictures.js beside this file. OUT gets NAME.raw a scene and index.jsonl.

A scene passes when no channel of no pixel is further from the reference than the scene's limit (LIMITS). A
reference that differs from itself (--again) is none. Files of ca_* scenes hold text in a font of the system: keep
them on the machine that may hold them (C2).
"""

import argparse
import base64
import gzip
import io
import json
from pathlib import Path
import re
import shlex
import struct
import subprocess
import sys
import tarfile

HERE = Path(__file__).resolve().parent
RGBA, BGRA = "rgba", "bgra"


def _bits(order, *widths):
    """A pixel of one little-endian word whose fields start at bit 0."""
    def decode(data):
        size = sum(widths) // 8
        for (word,) in struct.iter_unpack({4: "<I", 8: "<Q"}[size], data):
            pixel = []
            for width in widths:
                pixel.append(word & ((1 << width) - 1))
                word >>= width
            yield pixel
    return order, sum(widths) // 8, decode


def _items(order, code):
    size = struct.calcsize("<" + code)
    return order, size * len(order), lambda data: struct.iter_unpack("<" + code * len(order), data)


def _small_float(word, mantissa):
    exponent, fraction = word >> mantissa, word & ((1 << mantissa) - 1)
    if exponent == 31:
        return float("nan") if fraction else float("inf")
    return (fraction / (1 << mantissa) + (exponent > 0)) * 2.0 ** (max(exponent, 1) - 15)


def _rg11b10(data):
    for (word,) in struct.iter_unpack("<I", data):
        yield _small_float(word & 0x7FF, 6), _small_float(word >> 11 & 0x7FF, 6), _small_float(word >> 22, 5)


def _xr64(data):
    for pixel in struct.iter_unpack("<4H", data):
        yield [value >> 6 for value in pixel]


# Of each format of pictures.js: the channels in the order of memory, the bytes of a pixel, and the pixels of a file.
# Integer channels are in steps of the format, float channels are values.
FORMATS = {
    "a8": _items("a", "B"), "r8": _items("r", "B"), "rg8": _items("rg", "B"), "r16f": _items("r", "e"), "rg16f": _items("rg", "e"),
    "rgba8": _items(RGBA, "B"), "rgba8s": _items(RGBA, "B"), "bgra8": _items(BGRA, "B"), "bgra8s": _items(BGRA, "B"),
    "rgb10a2": _bits(RGBA, 10, 10, 10, 2), "bgr10a2": _bits(BGRA, 10, 10, 10, 2), "rgba16": _items(RGBA, "H"),
    "rgba16f": _items(RGBA, "e"), "rgba32f": _items(RGBA, "f"), "rg11b10f": ("rgb", 4, _rg11b10),
    "bgra10xr": (BGRA, 8, _xr64), "bgr10xr": _bits("bgr_", 10, 10, 10, 2),
}
FLOATS = {"r16f", "rg16f", "rgba16f", "rgba32f", "rg11b10f"}

# The first pattern that fits a scene: the limit of an integer channel in steps, of a float channel as a value, and why
LIMITS = [
    ("(solid|sample|read)_rg11b10f$", 0, 1 / 64, "the blue channel has 5 bits after the point, and the formats leave the rounding open"),
    ("solid_rgba16$", 32, 0, "the colour is a half float, whose own step near 0.9 is 32 of 65535"),
    ("(sample|read)_bgra10xr$", 0, 1 / 510 + 1 / 2048, "the step of the format, whose 10 bits go from -0.75 to 1.25, and that of the half float"),
    ("(sample|read)_bgra8s$", 0, 1 / 512, "the curve of sRGB is read out of 8 bits, and each GPU rounds it its own way"),
    ("kernel_image_[rb]g", 0, 0, "the arithmetic of the kernel in half floats is exact, and the real GPU stores the nearest step"),
    ("load_bgra8", 0, 1 / 255 + 1 / 2048, "one blend, whose last step each GPU rounds its own way, read as a half float"),
    ("solid_|sample_|read_|upload_|surface_|text_", 1, 1 / 1024,
     "one conversion of a constant: the last step of the format, or of a half float near 1. Smaller formats read back exactly"),
    ("fetch_|keep_|other_|own_|varying_|view_of_|blend_|over_|load_|save_|layer_|kernel_|gradient|wide_|gamut_|vary_|attribute_|constant_|quad_swap|samples4", 2, 1 / 512,
     "two roundings: the arithmetic in half floats and the conversion"),
    ("slope", 0, 1 / 64, "a difference of neighbours, times 16, so an error of the interpolation counts 16 times"),
    ("curve", 0, 1 / 256, "pow() is not exact in either GPU"),
    ("blur_|texels_|mips|yuv_|colour_matrix|rounded|shadow", 3, 1 / 256,
     "filter weights have 8 bits in both GPUs and are rounded each in its own way, and a blur has five passes"),
    ("tie_place_", 0, 1 / (1 << 24), "the last step of a coordinate from 0 to 1: the start of a plane in a tile is a float that the two GPUs round one step apart"),
    ("tie_(near|lin)_x[12]_(50|below|above)$", 255, 0,
     "at the border of two texels that last step chooses the texel, for a whole column or row. Look at the pictures: no step may run along a diagonal"),
    ("tie_wrap_", 0, 0, "whole numbers: the texel that the nearest filter takes, and the coordinate that asked for it"),
    ("tie_", 2, 0, "one filter of 8 bits, away from the border: the texel itself is exact"),
    ("ca_", 3, 1 / 128, "passes of Core Animation: a blend, an edge that is smoothed, or a blur, as above"),
]


def limit_of(scene, form):
    for pattern, steps, value, why in LIMITS:
        if re.match(pattern, scene):
            return (value if form in FLOATS else steps), why
    raise KeyError(f"no limit for the scene {scene}")


def difference(a, b):
    """The distance of two channel values. A NaN is only near a NaN, an infinity only near itself."""
    if a == b or (a != a and b != b):
        return 0
    gap = abs(a - b)
    return gap if gap == gap else float("inf")


def compare_bytes(form, width, reference, got, limit):
    """The largest difference of each channel, the count of pixels past `limit` and the first of them as (x, y)."""
    order, _, decode = FORMATS[form]
    largest, past, first = [0] * len(order), 0, None
    for number, (a, b) in enumerate(zip(decode(reference), decode(got), strict=True)):
        if a == b:
            continue
        gaps = [difference(x, y) for x, y in zip(a, b)]
        largest = [max(x, y) for x, y in zip(largest, gaps)]
        if max(gaps) > limit:
            past += 1
            first = first or (number % width, number // width)
    return dict(zip(order, largest)), past, first


def load(folder):
    """The header of a set and its scenes by name."""
    header, scenes = {}, {}
    for line in (folder / "index.jsonl").read_text().splitlines():
        entry = json.loads(line)
        if "scene" in entry:
            scenes[entry["scene"]] = entry
        else:
            header = entry
    return header, scenes


SHAPE = ("format", "width", "height", "row_bytes")


def pixels(folder, entry):
    """The bytes of a scene, or an error that says why its file is no picture."""
    data = (folder / (entry["scene"] + ".raw")).read_bytes()
    want = entry["width"] * FORMATS[entry["format"]][1]
    if entry["row_bytes"] != want or len(data) != want * entry["height"]:
        raise ValueError(f"{len(data)} bytes, not {want * entry['height']}")
    return data


def compare_scene(name, reference, got, again):
    """("pass" | "FAIL" | "no reference", what to say) of a scene. Each argument is (folder, scenes)."""
    entry = reference[1].get(name)
    if entry is None or "error" in entry:
        return "no reference", entry["error"] if entry else "the reference does not have the scene"
    try:
        data = pixels(reference[0], entry)
        if again and pixels(again[0], again[1][name]) != data:
            return "no reference", "the reference differs from itself"
    except (OSError, ValueError, KeyError) as error:
        return "no reference", str(error)
    other = got[1].get(name)
    if other is None or "error" in other:
        return "FAIL", "not drawn: " + (other["error"] if other else "the scene is missing")
    if any(entry[key] != other[key] for key in SHAPE):
        return "FAIL", "another size or format"
    try:
        found = pixels(got[0], other)
    except (OSError, ValueError) as error:
        return "FAIL", str(error)
    limit, _ = limit_of(name, entry["format"])
    largest, past, first = compare_bytes(entry["format"], entry["width"], data, found, limit)
    text = "largest " + " ".join(f"{channel}={value:.4g}" for channel, value in largest.items()) + f", limit {limit:.4g}"
    if not past:
        return "pass", text
    return "FAIL", f"{text}, {past} of {entry['width'] * entry['height']} pixels past it, the first at {first}"


def compare(args):
    (head, scenes), (other_head, others) = load(args.reference), load(args.got)
    again = (args.again, load(args.again)[1]) if args.again else None
    for label, header in (("reference", head), ("compared", other_head)):
        print(f"{label}: macOS {header.get('macos')}, {header.get('device')}")
    if head.get("macos") != other_head.get("macos"):
        print("the versions differ: each compiles our programs itself, and the text and layers of ca_* may differ by it")
    counts = {"pass": 0, "FAIL": 0, "no reference": 0}
    for name in [*scenes, *(name for name in others if name not in scenes)]:
        verdict, text = compare_scene(name, (args.reference, scenes), (args.got, others), again)
        counts[verdict] += 1
        print(f"{verdict:12} {name:22} {text}")
    print(", ".join(f"{count} {verdict}" for verdict, count in counts.items()))
    return 1 if counts["FAIL"] or not counts["pass"] else 0


def script(scenes):
    """The shell program that draws the scenes in a folder of its own and prints the set as text."""
    program = base64.b64encode(gzip.compress((HERE / "pictures.js").read_bytes(), mtime=0)).decode()
    names = " ".join(map(shlex.quote, scenes))
    return ("d=$(mktemp -d) || exit 1; trap 'rm -rf -- \"$d\"' EXIT; "
            f"echo {program} | base64 -D | gunzip > \"$d/pictures.js\"; "
            f"while m=$(osascript -l JavaScript \"$d/pictures.js\" \"$d/set\" {names}); echo \"$m\" >&2; "
            "case $m in more*) ;; *) false;; esac; do :; done; "
            "tar -C \"$d/set\" -czf - . | base64")


def unpack(text, out):
    """Write the files of a set, and nothing but those, into `out`."""
    out.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(base64.b64decode(text))) as archive:
        for member in archive:
            name = member.name.removeprefix("./")
            if member.isfile() and re.fullmatch(r"\w+\.raw|index\.jsonl", name):
                (out / name).write_bytes(archive.extractfile(member).read())


def draw(args):
    if args.out.exists() and any(args.out.iterdir()):
        sys.exit(f"{args.out} is not empty")
    if not args.command:
        sys.exit("name the command that runs a program on the machine, after --")
    program = ["/bin/sh", "-c", script(args.scenes)]
    # ssh gives its words to a shell of the other side, vmlab exec gives them to the program
    if Path(args.command[0]).name == "ssh":
        program = [shlex.join(program)]
    result = subprocess.run([*args.command, *program], stdout=subprocess.PIPE, text=True)
    if result.returncode:
        return result.returncode
    unpack(result.stdout, args.out)
    header, scenes = load(args.out)
    failed = [name for name, entry in scenes.items() if "error" in entry]
    print(f"macOS {header['macos']}: {len(scenes) - len(failed)} scenes in {args.out}, not drawn: {' '.join(failed) or 'none'}")
    return 0


def parse(words):
    """The arguments. What stands after -- is the command, as it is."""
    split = words.index("--") if "--" in words else len(words)
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    verbs = parser.add_subparsers(required=True)
    verb = verbs.add_parser("draw")
    verb.add_argument("out", type=Path)
    verb.add_argument("--scenes", nargs="+", default=[])
    verb.set_defaults(action=draw)
    verb = verbs.add_parser("compare")
    verb.add_argument("reference", type=Path)
    verb.add_argument("got", type=Path)
    verb.add_argument("--again", type=Path, help="a second run of the reference")
    verb.set_defaults(action=compare)
    args = parser.parse_args(words[:split])
    args.command = words[split + 1:]
    return args


def main():
    args = parse(sys.argv[1:])
    return args.action(args)


if __name__ == "__main__":
    sys.exit(main())
