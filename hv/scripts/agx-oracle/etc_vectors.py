"""Test vectors of ETC2 and EAC blocks for card GZ10 (GH6), decoded by an
independent decoder (the texture2ddecoder package) as the oracle.

    uv run --with texture2ddecoder python -I etc_vectors.py \
        > hv/crates/vmlab-hv-devices/src/apple/agx/etc_vectors.txt

Each line: the format, the block in hex, and the 16 pixels row by row as
RGBA8 in hex. The oracle gives EAC as 8 bits: the 11-bit value shifted
right by 3, a signed one offset by 1023 first."""
import random, sys
import texture2ddecoder as t

rng = random.Random(1754)

def rgb_block(mode, punch=False):
    while True:
        v = rng.getrandbits(64)
        def put(start, size, x):
            nonlocal v
            v &= ~(((1 << size) - 1) << start)
            v |= (x & ((1 << size) - 1)) << start
        def field(start, size):
            return (v >> start) & ((1 << size) - 1)
        def over(c, d):
            d = d - 8 if d >= 4 else d
            return not (0 <= c + d <= 31)
        if mode == "individual":
            put(33, 1, 0)
            if punch:
                continue
            return v
        if not punch:
            put(33, 1, 1)
        r, g, b = over(field(59, 5), field(56, 3)), over(field(51, 5), field(48, 3)), over(field(43, 5), field(40, 3))
        got = "T" if r else "H" if g else "planar" if b else "diff"
        if got == mode:
            return v

out = sys.stdout
modes = ["individual", "diff", "T", "H", "planar"]
def emit(fmt, blocks, fn, bpb):
    data = b"".join(blocks)
    img = fn(data, 4 * len(blocks), 4)
    w = 4 * len(blocks)
    for n, blk in enumerate(blocks):
        px = []
        for y in range(4):
            for x in range(4):
                at = (y * w + 4 * n + x) * 4
                bb, gg, rr, aa = img[at:at + 4]
                px.append(bytes([rr, gg, bb, aa]))
        out.write(f"{fmt} {blk.hex()} {b''.join(px).hex()}\n")

def be(v):
    return v.to_bytes(8, "big")

rgb = [be(rgb_block(m)) for m in modes for _ in range(8)]
emit("rgb8", rgb, t.decode_etc2, 8)
a1 = [be(rgb_block(m, punch=True)) for m in modes[1:] for _ in range(12)]
emit("rgb8a1", a1, t.decode_etc2a1, 8)
def eac():
    v = rng.getrandbits(64)
    return be(v)
rgba = [eac() + be(rgb_block(m)) for m in modes for _ in range(4)]
emit("rgba8", rgba, t.decode_etc2a8, 16)
r11 = [eac() for _ in range(24)] + [bytes([rng.getrandbits(8), rng.getrandbits(4)]) + rng.randbytes(6) for _ in range(8)]
emit("r11", r11, t.decode_eacr, 8)
emit("r11s", r11, t.decode_eacr_signed, 8)
rg = [eac() + eac() for _ in range(16)]
emit("rg11", rg, t.decode_eacrg, 16)
emit("rg11s", rg, t.decode_eacrg_signed, 16)
