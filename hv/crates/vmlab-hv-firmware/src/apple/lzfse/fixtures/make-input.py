#!/usr/bin/env python3
"""The made-up input of an LZFSE fixture (card #1699), written to stdout.

    make-input.py text|noise|run SEED LENGTH

`text` is words of a fixed list chosen by xorshift64*, `noise` the high byte
of each draw, `run` the byte `a` repeated. `lzfse/tests.rs` makes the same
bytes with the same generator, and compares each fixture's output with them.
"""

import sys

WORDS = ["vmlab", "kernel", "collection", "boot", "stage", "the", "of", "a",
         "segment", "memory", "map", "tree", "trust", "cache", "entry", "level",
         "slide", "page", "region", "arguments", "serial", "port", "and", "to"]
MASK = (1 << 64) - 1


def draws(seed):
    state = seed
    while True:
        state ^= state >> 12
        state ^= (state << 25) & MASK
        state ^= state >> 27
        yield (state * 0x2545F4914F6CDD1D) & MASK


def text(seed, length):
    out = bytearray()
    source = draws(seed)
    while len(out) < length:
        value = next(source)
        out += WORDS[value % len(WORDS)].encode()
        out += b"\n" if (value >> 32) % 11 == 0 else b" "
    return bytes(out[:length])


def noise(seed, length):
    source = draws(seed)
    return bytes(next(source) >> 56 for _ in range(length))


def main():
    kind, seed, length = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
    if kind == "text":
        data = text(seed, length)
    elif kind == "noise":
        data = noise(seed, length)
    elif kind == "run":
        data = b"a" * length
    else:
        sys.exit("the kind is text, noise or run")
    sys.stdout.buffer.write(data)


if __name__ == "__main__":
    main()
