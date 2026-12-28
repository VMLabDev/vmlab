#!/usr/bin/env python3
"""Two outputs of features.c or two folders of pictures.c, compared (card #3630).

  compare.py features MAC GOT...               each question whose answers are not all the same
  compare.py pictures MAC GOT [--again MAC2]   a line for each picture past its limit, then the counts; exit 1 when one is past it
  compare.py times MAC GOT                     the median of both and the factor

The limit of a picture is the largest difference of a channel that counts as the same (LIMITS), written down before the
first comparison. A picture that the Mac does not draw the same twice (--again) is no reference.
"""

import argparse
import collections
import importlib.util
import json
import lzma
from pathlib import Path
import re
import sys

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("macos_m1_pictures", HERE.parent / "macos-m1-pictures/macos-m1-pictures.py")
OLD = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(OLD)
FORMATS = {**OLD.FORMATS, "rgba32u": OLD._items("rgba", "I")}

HALF = 1 / 1024
STEP = 1 / 255 + 1e-6  # of a colour of 8 bits
SRGB = 2.28 * STEP  # the same step at the bright end of the sRGB curve, as a linear value
# The first pattern that fits: the largest difference of a value, in steps for a format of whole numbers, and why. Written before
# the first comparison. That one showed five to be wrong by the formats themselves, and they were put right: the step of 8
# bits is 1/255 and not 1/256, the step of sRGB is wider at the bright end, the blue of RG11B10F has a step of 1/32 near 1, the two
# bits of alpha of BGR10A2 have one of 1/3, and the sizes above 64 are read through a filter
LIMITS = [
    ("glass_into_bgra8", 3, "a filter, a blend and the conversion"), ("glass_into_bgr10a2", 8, "a filter, a blend and the conversion"),
    ("number_(int|long|pack|group|half|float)$", 0, "whole numbers, or one rounding that IEEE 754 names"),
    ("number_(curves|divide)$", 1 / (1 << 19), "Metal allows some last bits of these functions, and the values go up to 13"),
    ("read_nearest_|size_(1x1|2x3|31x33|33x31)_.*_clear$|block_none|block_level1|block_r32f|base_(bgra8|rgba16f)$|touched_", HALF, "a texel as it was written: the last bit of a half float"),
    ("base_.*8s$|target_.*8s$|format_.*8s_nearest", 2 * SRGB, "the curve of sRGB, whose last step each GPU rounds its own way"),
    ("format_.*_nearest", 1 / (1 << 20), "a texel without a filter"),
    (".*rg11b10f", 1 / 16, "two steps of the blue channel near 1, whose numbers have 5 bits after the point"),
    ("(blur|glass)_.*bgr10a2", 1 / 3 + 1 / 64, "one step of the alpha of two bits"),
    ("base_|target_|block\\d", 2 * STEP, "one conversion of a colour into the format, of its own last step at most"),
    ("format_(astc|bc|etc)", 1 / 128, "a block format, whose colours each decoder may round by one step, and a filter"),
    ("format_|read_linear|pixels_|mips_level|mips_way|mips_.*level", 1 / 128, "a filter with weights of 8 bits"),
    ("mips_auto|mips_anisotropy", 1 / 16, "the level comes out of a difference of places, which Metal leaves open"),
    ("bicubic_", 1 / 64, "16 texels with weights of 8 bits"),
    ("many_.*samples4", 2, "an average of 4 samples, rounded"),
    ("many_", 0, "whole pixels of one colour each"),
    ("blur_|block_blur|planes_|bag_|readwrite_|size_|tile_side", 1 / 64, "sums of filtered values, or one blend"),
    ("glass_|layers_|tile_|damage_|between_|alias_|view_|clip_", 1 / 32, "up to 24 blends one after another, each rounded to the format"),
]


def limit_of(scene):
    for pattern, limit, why in LIMITS:
        if re.match(pattern, scene):
            return limit, why
    raise KeyError(f"no limit for {scene}")


def read_answers(path):
    return dict(line.rstrip("\n").split("\t", 1) for line in Path(path).read_text(errors="replace").splitlines() if "\t" in line)


def features(args):
    sets = [read_answers(p) for p in [args.reference, *args.got]]
    names = list(dict.fromkeys(name for answers in sets for name in answers))
    other = [n for n in names if len({answers.get(n) for answers in sets}) > 1]
    for name in other:
        print(name, *(answers.get(name, "not asked") for answers in sets), sep="\t")
    print(f"{len(names)} questions, {len(other)} with different answers", file=sys.stderr)


def wrong_pixels(form, width, reference, got, limit):
    """The largest difference, the count of pixels past the limit, and the box around them."""
    decode, largest, past = FORMATS[form][2], 0, []
    for number, (a, b) in enumerate(zip(decode(reference), decode(got), strict=True)):
        if a != b:
            gap = max(map(OLD.difference, a, b))
            largest = max(largest, gap)
            if gap > limit:
                past.append((number % width, number // width))
    box = (min(x for x, _ in past), min(y for _, y in past), max(x for x, _ in past), max(y for _, y in past)) if past else None
    return largest, len(past), box


def read_picture(folder, scene):
    """The bytes of a picture. The references in `mac` are packed."""
    packed = folder / f"{scene}.raw.xz"
    return lzma.decompress(packed.read_bytes()) if packed.exists() else (folder / f"{scene}.raw").read_bytes()


def pictures(args):
    folders = [args.reference, args.got] + ([args.again] if args.again else [])
    scenes = [OLD.load(f)[1] for f in folders]
    counts, failed = collections.Counter(), False
    for name, entry in scenes[0].items():
        family = name.split("_")[0]
        if "error" in entry:
            print(f"{name}\tno reference: {entry['error']}")
            counts[family, "no reference"] += 1
            continue
        data = read_picture(folders[0], name)
        if args.again and data != read_picture(folders[2], name):
            print(f"{name}\tno reference: the Mac draws it another way each time")
            counts[family, "no reference"] += 1
            continue
        other = scenes[1].get(name, {"error": "not there"})
        if "error" in other:
            print(f"{name}\tNOT DRAWN: {other['error']}")
            counts[family, "not drawn"] += 1
            failed = True
            continue
        limit, _ = limit_of(name)
        largest, past, box = wrong_pixels(entry["format"], entry["width"], data, read_picture(folders[1], name), limit)
        if past:
            total = entry["width"] * entry["height"]
            print(f"{name}\tDIFFERENT: {past} of {total} pixels, largest {largest:.4g}, limit {limit:.4g}, box {box} of {entry['width']}x{entry['height']}")
            counts[family, "different"] += 1
            failed = True
        else:
            counts[family, "same" if largest == 0 else "same within the limit"] += 1
    for family in dict.fromkeys(f for f, _ in counts):
        print(f"{family}:", ", ".join(f"{n} {what}" for (f, what), n in counts.items() if f == family), file=sys.stderr)
    return 1 if failed else 0


def times(args):
    def table(path):
        rows = [line.split("\t") for line in Path(path).read_text().splitlines()[1:]]
        return {r[0]: [float(x) for x in r[1:]] for r in rows if len(r) == 9}
    mac, got = table(args.reference), table(args.got)
    print("scene\tMac first\tmedian\tGPU\tVM first\tmedian\tGPU\tfactor first\tmedian\tGPU")
    for name in mac:
        if name in got:
            a, b = [mac[name][i] for i in (0, 1, 5)], [got[name][i] for i in (0, 1, 5)]
            print(name, *(f"{x:.3f}" for x in a + b), *(f"{y / x:.1f}" if x else "-" for x, y in zip(a, b)), sep="\t")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    verbs = parser.add_subparsers(required=True)
    for name, work in (("features", features), ("pictures", pictures), ("times", times)):
        verb = verbs.add_parser(name)
        verb.add_argument("reference", type=Path)
        verb.add_argument("got", type=Path, nargs="+" if name == "features" else None)
        if name == "pictures":
            verb.add_argument("--again", type=Path)
        verb.set_defaults(work=work)
    args = parser.parse_args()
    return args.work(args)


if __name__ == "__main__":
    sys.exit(main())
