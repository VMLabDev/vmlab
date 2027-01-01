"""Records from the microphone for some seconds, and says what was in it.

    python3 hear.py <seconds>

The loudest sample, how many samples are loud, the distance of the upward zero
crossings of the loud part in samples, and the time of its first loud sample at the
realtime clock of the host in nanoseconds, which KVM gives the guest through /dev/ptp0.
"""

import array
import fcntl
import json
import os
import subprocess
import sys
import time

import alsa  # hv/crates/vmlab-hv-tests/tests/audio_alsa.py

RATE = 48_000
LOUD = 3_000

subprocess.run(["modprobe", "ptp_kvm"], check=False)
try:
    clock = ((~os.open("/dev/ptp0", os.O_RDONLY)) << 3) | 3
except OSError:
    clock = None

alsa.unmute()
card = os.open("/dev/snd/pcmC0D0c", os.O_RDWR)
period = alsa.negotiate(card, RATE, 2)
fcntl.ioctl(card, alsa.IOCTL_PREPARE)
fcntl.ioctl(card, alsa.IOCTL_START)
heard = array.array("h")
first = None
for _ in range(int(sys.argv[1]) * RATE // period):
    part = array.array("h", os.read(card, 4 * period))
    now = time.clock_gettime_ns(clock) if clock is not None else 0
    left = part[::2]
    heard.extend(left)
    if first is None:
        at = next((n for n, sample in enumerate(left) if abs(sample) > LOUD), None)
        if at is not None:
            first = now - (len(left) - at) * 1_000_000_000 // RATE
loud = [n for n, sample in enumerate(heard) if abs(sample) > LOUD]
part = heard[loud[0]:loud[-1]] if loud else []
ups = [n for n in range(1, len(part)) if part[n - 1] < 0 <= part[n]]
print(json.dumps({"peak": max(map(abs, heard), default=0), "loud": len(loud), "first": first if clock else None,
                  "gaps": sorted(b - a for a, b in zip(ups, ups[1:]))}))
