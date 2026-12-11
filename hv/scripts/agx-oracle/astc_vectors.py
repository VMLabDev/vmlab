"""Test vectors of ASTC LDR blocks for card GZ28s (GH15), decoded by an
independent decoder (ARM's astcenc, through the astc-encoder-py package) as
the oracle.

    uv run --no-project --with astc-encoder-py --with numpy python -I astc_vectors.py \
        > hv/crates/vmlab-hv-devices/src/apple/agx/astc_vectors.txt

For each of the 14 footprints: one block of every block mode the footprint
decodes (the rest of the block random, a random partition count), random
blocks that the LDR profile refuses, and void extents. Each line: the
footprint, the block in hex, and `hdr`, `error` or a digest. `hdr` is a
block with an HDR endpoint mode (the script finds the modes itself,
`endpoint_modes`), which the LDR profile makes the error colour in the
texels of its partition, where astcenc decodes them: the line ends with
the FNV-1a 32 of each texel's oracle values (as below) in hex, so a texel
is checked to be either the oracle's or the error colour. `error` is a
block in which the oracle gives NaN in a texel. The digest is the FNV-1a 64 of the oracle's texels, first the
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

def fnv32(b):
    h = 0x811c9dc5
    for x in b:
        h = ((h ^ x) * 0x01000193) & 0xFFFFFFFF
    return h

def results(blocks, bw, bh):
    n = len(blocks)
    f16 = per_block(decode(blocks, bw, bh, a.ASTCProfile.LDR, a.ASTCType.F16), n, bw, bh, 8)
    u8 = per_block(decode(blocks, bw, bh, a.ASTCProfile.LDR_SRGB, a.ASTCType.U8), n, bw, bh, 4)
    out = []
    for h, s in zip(f16, u8):
        halves = np.frombuffer(h, dtype=np.float16)
        texels = "".join(f"{fnv32(h[i * 8:i * 8 + 8] + s[i * 4:i * 4 + 4]):08x}" for i in range(bw * bh))
        out.append(("error" if np.isnan(halves).any() else f"{fnv(h + s):016x}", texels))
    return out

# The weight ranges by H and R: (levels, trits, quints, bits).
WEIGHTS = {0: {2: (0, 0, 1), 3: (1, 0, 0), 4: (0, 0, 2), 5: (0, 1, 0), 6: (1, 0, 1), 7: (0, 0, 3)},
           1: {2: (0, 1, 1), 3: (1, 0, 2), 4: (0, 0, 4), 5: (0, 1, 2), 6: (1, 0, 3), 7: (0, 0, 5)}}

def weight_bits(m):
    """The bits of the weights of block mode m, None for a reserved one."""
    b = lambda i: (m >> i) & 1
    a_, b_ = (m >> 5) & 3, (m >> 7) & 3
    if m & 3:
        r = b(4) | (m & 3) << 1
        sel = (m >> 2) & 3
        if sel == 0: w, h = b_ + 4, a_ + 2
        elif sel == 1: w, h = b_ + 8, a_ + 2
        elif sel == 2: w, h = a_ + 2, b_ + 8
        elif not b(8): w, h = a_ + 2, (b_ & 1) + 6
        else: w, h = (b_ & 1) + 2, a_ + 2
        hb, d = b(9), b(10)
    else:
        if (m >> 2) & 3 == 0: return None
        r = b(4) | ((m >> 2) & 3) << 1
        hb, d = b(9), b(10)
        if b_ == 0: w, h = 12, a_ + 2
        elif b_ == 1: w, h = a_ + 2, 12
        elif b_ == 3:
            if a_ > 1: return None
            w, h = (6, 10) if a_ == 0 else (10, 6)
        else: w, h, hb, d = a_ + 6, ((m >> 9) & 3) + 6, 0, 0
    t, q, bits = WEIGHTS[hb][r]
    n = w * h * (1 + d)
    return n * bits + (-(-8 * n // 5) if t else 0) + (-(-7 * n // 3) if q else 0)

def endpoint_modes(blk):
    """The endpoint modes of a block whose weights fit, else None."""
    v = int.from_bytes(blk, "little")
    m = v & 0x7FF
    if m & 0x1FF == 0x1FC: return None
    wb = weight_bits(m)
    if wb is None or not 24 <= wb <= 96: return None
    parts = ((v >> 11) & 3) + 1
    if parts == 1: return [(v >> 13) & 0xF]
    sel = (v >> 23) & 3
    if sel == 0: return [(v >> 25) & 0xF] * parts
    extra = 3 * parts - 4
    enc = (v >> 23) & 0x3F | ((v >> (128 - wb - extra)) & ((1 << extra) - 1)) << 6
    return [((sel - 1 + ((enc >> (2 + i)) & 1)) << 2) | ((enc >> (2 + parts + 2 * i)) & 3) for i in range(parts)]

HDR = {2, 3, 7, 11, 14, 15}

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
    hdr = []
    for blk, (r, texels) in zip(tries, got):
        m = int.from_bytes(blk, "little") & 0x7FF
        modes = endpoint_modes(blk)
        if modes and HDR & set(modes):
            if r != "error":
                hdr.append((blk, "hdr " + texels))
        elif r == "error":
            errors.append((blk, r))
        else:
            valid.setdefault(m, []).append((blk, r))
    chosen = [rng.choice(v) for _, v in sorted(valid.items())]
    # More multi-partition blocks: they carry the partition function and the
    # endpoint mode pairs.
    multi = [x for v in valid.values() for x in v if (int.from_bytes(x[0], "little") >> 11) & 3]
    chosen += rng.sample(multi, min(48, len(multi)))
    chosen += rng.sample(errors, min(16, len(errors)))
    chosen += rng.sample(hdr, min(4, len(hdr)))
    voids = [void_extent(True) for _ in range(6)] + [void_extent(False) for _ in range(6)]
    chosen += [(b, r) for b, (r, _) in zip(voids, results(voids, bw, bh))]
    for blk, r in chosen:
        out.write(f"{bw}x{bh} {blk.hex()} {r}\n")
