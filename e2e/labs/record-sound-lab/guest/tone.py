"""Plays a tone without a break, and marks moments in sound and picture.

    python3 tone.py <seconds> <seconds between marks>

The tone is 440 Hz. A mark is 0.3 s of 1000 Hz, and the screen is white while
the sound card plays it. Prints how many times the card ran out of sound.
"""

import array
import errno
import fcntl
import math
import os
import pathlib
import sys
import threading
import time

import alsa  # hv/crates/vmlab-hv-tests/tests/audio_alsa.py

RATE = 48_000
MARK = 0.3
# 170 ms, so that a busy host makes no break in the guest.
os.environ["ALSA_BUFFER_FRAMES"] = "8192"

seconds, every = int(sys.argv[1]), int(sys.argv[2])
total = seconds * RATE
marks = [at * RATE for at in range(1, seconds, every)]
status = next(pathlib.Path("/proc/asound").glob("card0/pcm0p/sub0/status"))
played_out = threading.Event()


def in_mark(frame):
    return any(at <= frame < at + MARK * RATE for at in marks)


def paint(screen, white):
    if screen.name == "/dev/fb0":
        w, h = map(int, pathlib.Path("/sys/class/graphics/fb0/virtual_size").read_text().split(","))
        depth = int(pathlib.Path("/sys/class/graphics/fb0/bits_per_pixel").read_text())
        screen.seek(0)
        screen.write((b"\xff" if white else b"\0") * (w * h * depth // 8))
    else:
        screen.write(b"\033[?25l\033[%dm\033[2J" % (107 if white else 40))


def flash():
    path = "/dev/fb0" if os.path.exists("/dev/fb0") else "/dev/tty1"
    with open(path, "wb", buffering=0) as screen:
        white = False
        paint(screen, white)
        while not played_out.is_set():
            # The frame that the card plays now.
            frame = 0
            for line in status.read_text().splitlines():
                if line.startswith("hw_ptr"):
                    frame = int(line.split(":")[1])
            if in_mark(frame) != white:
                white = not white
                paint(screen, white)
            time.sleep(0.002)
        paint(screen, False)


def tone(hertz, frames):
    """`frames` of it, which are whole periods."""
    pcm = array.array("h")
    for frame in range(1200):
        pcm.extend([int(12_000 * math.sin(math.tau * hertz * frame / RATE))] * 2)
    return pcm.tobytes() * (frames // 1200)


# Made before the first write, so that a slow guest plays it whole too.
sound = bytearray(tone(440, total))
for mark in marks:
    sound[4 * mark:4 * (mark + int(MARK * RATE))] = tone(1000, int(MARK * RATE))

alsa.unmute()
card = os.open("/dev/snd/pcmC0D0p", os.O_RDWR)
period = alsa.negotiate(card, RATE, 2)
fcntl.ioctl(card, alsa.IOCTL_PREPARE)
threading.Thread(target=flash).start()
breaks = 0
try:
    for start in range(0, len(sound), 4 * period):
        try:
            os.write(card, sound[start:start + 4 * period])
        except OSError as error:
            if error.errno != errno.EPIPE:
                raise
            breaks += 1
            fcntl.ioctl(card, alsa.IOCTL_PREPARE)
    fcntl.ioctl(card, alsa.IOCTL_DRAIN)
finally:
    played_out.set()
    os.close(card)
print(f"breaks={breaks}")
