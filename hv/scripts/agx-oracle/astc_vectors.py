"""Test vectors of ASTC LDR blocks for card GZ28s (GH15), decoded by an
independent decoder (ARM's astcenc, through the astc-encoder-py package) as
the oracle.

    uv run --no-project --with astc-encoder-py --with numpy python -I astc_vectors.py \
        > hv/crates/vmlab-hv-devices/src/apple/agx/astc_vectors.txt

For each of the 14 footprints: one block of every block mode the footprint
decodes (the rest of the block random, a random partition count), random
blocks that the LDR profile refuses, and void extents. Each line: the
footprint, the block in hex, and either `error` (the oracle gives NaN in a
texel: an error block) or the FNV-1a 64 of the oracle's texels, first the
LDR profile as float16 (four little-endian halves a texel, row by row),
then the LDR sRGB profile as four bytes a texel. astcenc converts the
16-bit value to float16 by truncation, which the test repeats."""
import random, sys
import numpy as np
import astc_encoder as a

FOOTPRINTS = [(4, 4), (5, 4), (5, 5), (6, 5), (6, 6), (8, 5), (8, 6), (8, 8),
              (10, 5), (10, 6), (10, 8), (10, 10), (12, 10), (12, 12)]
rng = random.Random(1995)

def decode(blocks, bw, bh, profile, kind):
    n = len(blocks)
    ctx = a.ASTCContext(a.ASTCConfig(profile, bw, bh, 1))
    img = a.ASTCImage(kind, bw * n, bh, 1)
    out = ctx.decompress(b"".join(blocks), img, a.ASTCSwizzle.from_str("RGBA")).data
    return out

def per_block(data, n, bw, bh, px):
    arr = np.frombuffer(data, dtype=np.uint8).reshape(bh, n * bw * px)
    return [arr[:, i * bw * px:(i + 1) * bw * px].tobytes() for i in range(n)]

def fnv(b):
    h = 0xcbf29ce484222325
    for x in b:
        h = ((h ^ x) * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF
    return h

def results(blocks, bw, bh):
    n = len(blocks)
    f16 = per_block(decode(blocks, bw, bh, a.ASTCProfile.LDR, a.ASTCType.F16), n, bw, bh, 8)
    u8 = per_block(decode(blocks, bw, bh, a.ASTCProfile.LDR_SRGB, a.ASTCType.U8), n, bw, bh, 4)
    out = []
    for h, s in zip(f16, u8):
        halves = np.frombuffer(h, dtype=np.float16)
        out.append("error" if np.isnan(halves).any() else f"{fnv(h + s):016x}")
    return out

def block(mode, parts):
    v = rng.getrandbits(128)
    v &= ~0x1FFF
    v |= mode | (parts - 1) << 11
    return v.to_bytes(16, "little")

def void_extent(good):
    v = 0x1FC | 3 << 10
    if good:
        if rng.random() < 0.5:
            coords = [0x1FFF] * 4
        else:
            s0 = rng.randrange(0, 0x1FFE); s1 = rng.randrange(s0 + 1, 0x2000)
            t0 = rng.randrange(0, 0x1FFE); t1 = rng.randrange(t0 + 1, 0x2000)
            coords = [s0, s1, t0, t1]
    else:
        kind = rng.randrange(3)
        if kind == 0:
            v |= 1 << 9          # HDR
            coords = [0x1FFF] * 4
        elif kind == 1:
            v &= ~(1 << 10)      # a reserved bit clear
            coords = [0x1FFF] * 4
        else:
            s0 = rng.randrange(1, 0x1FFF)
            coords = [s0, s0 - 1, 0, 5]
    for i, c in enumerate(coords):
        v |= c << (12 + 13 * i)
    v |= rng.getrandbits(64) << 64
    return v.to_bytes(16, "little")

out = sys.stdout
for bw, bh in FOOTPRINTS:
    # Every block mode with each partition count, to find the valid ones.
    tries = [block(m, p) for m in range(2048) if m & 0x1FF != 0x1FC for p in (1, 2, 3, 4)]
    got = results(tries, bw, bh)
    valid = {}
    errors = []
    for blk, r in zip(tries, got):
        m = int.from_bytes(blk, "little") & 0x7FF
        if r == "error":
            errors.append((blk, r))
        else:
            valid.setdefault(m, []).append((blk, r))
    chosen = [rng.choice(v) for _, v in sorted(valid.items())]
    # More multi-partition blocks: they carry the partition function and the
    # endpoint mode pairs.
    multi = [x for v in valid.values() for x in v if (int.from_bytes(x[0], "little") >> 11) & 3]
    chosen += rng.sample(multi, min(48, len(multi)))
    chosen += rng.sample(errors, min(16, len(errors)))
    voids = [void_extent(True) for _ in range(6)] + [void_extent(False) for _ in range(6)]
    chosen += list(zip(voids, results(voids, bw, bh)))
    for blk, r in chosen:
        out.write(f"{bw}x{bh} {blk.hex()} {r}\n")
