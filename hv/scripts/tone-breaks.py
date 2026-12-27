#!/usr/bin/env python3
"""The breaks of a recorded test tone whose rate was corrected on its way (card #3489).

  tone-breaks.py RECORDING [--tones LEFT,RIGHT] [--from SECONDS] [--wav FILE --seconds N]

A stream that follows another clock does not have the samples of its source, so samples are not compared. The tone is a
sine of its own frequency on each channel, and the phases of both say which frame of the source is heard: with 440 and
443 Hz without doubt over a second. The position must move on evenly. A break is a place where it does not, or where the
tone is not heard:

  missing    frames of the source were left out
  repeated   frames came twice
  waited     silence came between two frames that follow each other: the queue of the player was empty
  replaced   silence came instead of frames, and the source went on: the player itself got the silence
  damaged    the tone is there but not clean

The first and the last 10 ms of the tone are not judged.

RECORDING has two channels of signed 16-bit samples at 48,000 Hz, without a header. The first line of the output has the
numbers of the whole tone, and each break has one line. Exit code 0: no break. 1: breaks. 2: no tone. With --wav the
script writes the tone instead, as a WAV file of N seconds. Needs numpy.
"""

import argparse
import math
import sys
import wave

import numpy as np

RATE = 48_000
# 5 ms: two periods of the tone, and shorter than the shortest cycle of a sound server that is used here.
BLOCK = 240
AMPLITUDE = 8000


def tone(frames, tones, amplitude=AMPLITUDE):
    """The tone at the positions `frames`, which need not be whole, as float samples."""
    return np.stack([amplitude * np.sin(2 * np.pi * f / RATE * frames) for f in tones], 1)


def fit(sound, tones):
    """For each block: the phase of each channel at its first frame, the amplitude, and what is no tone, as a part."""
    count = len(sound) // BLOCK
    phases, sizes, rest = np.empty((count, 2)), np.empty((count, 2)), np.empty((count, 2))
    at = np.arange(BLOCK)
    for channel, f in enumerate(tones):
        base = np.stack([np.sin(2 * np.pi * f / RATE * at), np.cos(2 * np.pi * f / RATE * at)], 1)
        solve = np.linalg.pinv(base).T
        for start in range(0, count, 4096):
            part = sound[start * BLOCK : min(start + 4096, count) * BLOCK, channel].reshape(-1, BLOCK).astype(float)
            found = part @ solve
            span = slice(start, start + len(part))
            size = np.hypot(*found.T)
            phases[span, channel] = np.arctan2(found[:, 1], found[:, 0])
            sizes[span, channel] = size
            rest[span, channel] = np.sqrt(np.mean((part - found @ base.T) ** 2, 1)) / np.maximum(size, 1)
    return phases, sizes, rest


def positions(phases, tones):
    """The frame of the source at the start of each block, modulo the time in which both channels repeat, and that time."""
    common = math.gcd(*(round(f * 1000) for f in tones)) / 1000
    periods = [RATE / f for f in tones]
    first, second = (phases[:, c] / (2 * np.pi) % 1 * periods[c] for c in (0, 1))
    best, error = first, np.full(len(first), np.inf)
    for turn in range(round(tones[0] / common)):
        here = first + turn * periods[0]
        off = np.abs((here - second + periods[1] / 2) % periods[1] - periods[1] / 2)
        better = off < error
        best, error = np.where(better, here, best), np.minimum(off, error)
    return best, RATE / common


def median(values, width):
    """The running median of an odd `width`, with the ends mirrored."""
    padded = np.pad(values, width // 2, mode="reflect")
    return np.median(np.lib.stride_tricks.sliding_window_view(padded, width), 1)


def silent(piece):
    """The frames of `piece` in runs of 12 or more that are silent on both channels. A sine is never silent so long."""
    quiet = np.abs(piece).max(1) <= AMPLITUDE // 1000
    edges = np.flatnonzero(np.diff(np.r_[0, quiet.astype(int), 0]))
    runs = edges[1::2] - edges[::2]
    return int(runs[runs >= 12].sum())


def breaks(sound, tones, skip=0.0):
    """The numbers of the tone, or None without one, and its breaks as (second, kind, silent frames, shift)."""
    phases, sizes, rest = fit(sound, tones)
    loud = np.flatnonzero(sizes.min(1) > 100)
    if len(loud) < 100:
        return None, []
    size = np.median(sizes[loud], 0)
    clean = (np.abs(sizes / size - 1) < 0.02).all(1) & (rest < 0.01).all(1)
    if clean.sum() < 100:
        return None, []
    whole = np.flatnonzero(clean)
    # The last block can have the end of the filter of a resampler in it.
    first, last = whole[0], whole[-1]
    first += round(skip * RATE / BLOCK)
    if last - first < 200:
        return None, []
    clean = clean[first:last]
    position, period = positions(phases[first:last], tones)
    wrap = lambda d: (d + period / 2) % period - period / 2
    # How far each block is from where the block before says it is, over the even pace of the time around it.
    steps = wrap(np.diff(position) - BLOCK)
    known = clean[1:] & clean[:-1]
    if not known.any():
        return None, []
    pace = median(np.interp(np.arange(len(steps)), np.flatnonzero(known), steps[known]), 101)
    jump = known & (np.abs(steps - pace) > 0.3)
    wrong = ~clean
    wrong[1:] |= jump
    wrong[:-1] |= jump

    found = []
    places = np.flatnonzero(wrong)
    groups = np.split(places, np.flatnonzero(np.diff(places) > 3) + 1) if len(places) else []
    for group in groups:
        # The first and the last block are clean, so a group that has one of them begins or ends with a jump there.
        start, end = max(group[0] - 1, 0), min(group[-1] + 1, len(clean) - 1)
        shift = wrap(position[end] - position[start] - (end - start) * BLOCK - pace[start : end].sum())
        quiet = silent(sound[(first + start) * BLOCK : (first + end + 1) * BLOCK])
        if abs(shift) < 0.6:
            kind = "replaced" if quiet else "damaged"
        elif shift > 0:
            kind = "missing"
        else:
            kind = "waited" if quiet else "repeated"
        found.append(((first + start + 1) * BLOCK / RATE, kind, quiet, round(shift)))
    speed = pace / BLOCK * 1e6
    seconds = len(clean) * BLOCK / RATE
    numbers = {"seconds": seconds, "ppm": float(np.median(speed)), "least": float(speed.min()), "most": float(speed.max())}
    return numbers, found


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("recording", nargs="?")
    parser.add_argument("--tones", default="440,443", help="the frequencies of the two channels in Hz (440,443)")
    parser.add_argument("--from", dest="skip", type=float, default=0.0, help="leave out so many seconds of the tone")
    parser.add_argument("--wav", help="write the tone to this WAV file instead")
    parser.add_argument("--seconds", type=int, default=600, help="the length of the WAV file (600)")
    options = parser.parse_args()
    tones = [float(f) for f in options.tones.split(",")]
    if options.wav:
        with wave.open(options.wav, "wb") as out:
            out.setnchannels(2), out.setsampwidth(2), out.setframerate(RATE)
            for second in range(options.seconds):
                out.writeframes(np.rint(tone(np.arange(second * RATE, (second + 1) * RATE), tones)).astype("<i2").tobytes())
        return 0
    if not options.recording:
        parser.error("a recording, or --wav")
    raw = np.fromfile(options.recording, dtype="<i2")
    numbers, found = breaks(raw[: len(raw) // 2 * 2].reshape(-1, 2), tones, options.skip)
    if numbers is None:
        print("no tone")
        return 2
    kinds = {k: sum(b[1] == k for b in found) for k in ("missing", "repeated", "waited", "replaced", "damaged")}
    print(
        "tone %.2f s, rate %+.1f ppm (median, %+.1f to %+.1f), breaks %d:" % (*numbers.values(), len(found)),
        ", ".join(f"{k} {n}" for k, n in kinds.items()),
    )
    for second, kind, quiet, shift in found:
        print(f"{second:.3f} {kind} silent_frames {quiet} shift {shift:+d}")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
