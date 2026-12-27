#!/usr/bin/env python3
"""The latency of sound: from the call of a program in the guest to the frame in PipeWire (card #3523).

  click-latency.py record AGENT_SOCKET LOG [--program PATH] [--clicks N] FRAMES...
  click-latency.py report LOG TAP

`record` drives hv/scripts/macos-m1-click/click.c, which is in the guest at PATH, over the socket of the agent. It plays N
clicks with each size of the program's buffer and writes what the guest says to LOG. Meanwhile the example `monitor_tap`
of vmlab-hv-devices listens to the null sink, and its output is TAP.

`report` gives the least, the median and the largest latency for each size, and its parts in the guest. The clocks of the
guest and of the host are set against each other by the shortest round trip: the answer is taken to be from its middle, so
half of that round trip is the most by which all numbers can be wrong together. LOG has these lines, all times in
nanoseconds, the host's of CLOCK_MONOTONIC:

  PING <host, sent> <guest> <host, received>
  SET <frames of the buffer>
  CLICK <number> <guest: the call> <guest: the IOProc that wrote it> <guest: the time that macOS gives the frame>

Exit code 1: a click was not heard.
"""

import argparse
import bisect
import importlib.util
import json
import pathlib
import statistics
import struct
import sys
import time

# A click is heard after its call and before the next one: the program leaves 350 ms.
LONGEST = 300_000_000


def offset(pings):
    """What to add to a time of the guest for the time of the host, and the most by which it is wrong."""
    sent, guest, received = min(pings, key=lambda p: p[2] - p[0])
    return (sent + received) // 2 - guest, (received - sent) // 2


def read(log, tap):
    """The clicks of each set as (frames, [(call, written, output, heard or None)]), in times of the host, and the error."""
    lines = [line.split() for line in log.splitlines()]
    shift, error = offset([tuple(map(int, l[1:4])) for l in lines if l[:1] == ["PING"]])
    heard = sorted(int(l.split()[3]) for l in tap.splitlines() if l.startswith("CLICK "))
    sets = []
    for line in lines:
        if line[:1] == ["SET"]:
            sets.append((int(line[1]), []))
        elif line[:1] == ["CLICK"]:
            call, written, output = (int(t) + shift for t in line[2:5])
            # A clock that is wrong by `error` can put the click before its call.
            at = bisect.bisect_left(heard, call - error)
            found = at < len(heard) and heard[at] - call < LONGEST
            sets[-1][1].append((call, written, output, heard[at] if found else None))
    return sets, error


def spread(values):
    """Least, median and largest, in milliseconds."""
    return tuple(v / 1e6 for v in (min(values), statistics.median(values), max(values)))


PARTS = [
    ("call to frame in PipeWire", 0, 3),
    ("  call to IOProc", 0, 1),
    ("  IOProc to macOS's time of the frame", 1, 2),
    ("  that time to the frame in PipeWire", 2, 3),
]


def report(log, tap):
    sets, error = read(log, tap)
    print(f"clocks: wrong by {error / 1e6:.2f} ms at most")
    lost = 0
    for frames, clicks in sets:
        whole = [c for c in clicks if c[3] is not None]
        lost += len(clicks) - len(whole)
        print(f"buffer of {frames} frames: {len(clicks)} clicks, {len(whole)} heard")
        for name, a, b in PARTS if whole else []:
            print("  %-40s least %6.2f  median %6.2f  largest %6.2f ms" % (name, *spread([c[b] - c[a] for c in whole])))
    return 1 if lost or not sets else 0


class Guest:
    """The click program in the guest, over the agent."""

    def __init__(self, agent, program):
        agent.channel += 1
        self.agent, self.number, self.rest, self.lines = agent, agent.channel + 1000, b"", []
        agent.send({"cmd": "open_exec", "id": self.number, "argv": [program], "env": []})

    def say(self, text):
        self.agent.socket.sendall(b"VMLB" + struct.pack("<IBI", len(text), 1, self.number) + text.encode())

    def line(self, seconds):
        """The next line, and when the host had it."""
        if not self.lines:
            for kind, channel, payload in self.agent.frames(seconds):
                now = time.monotonic_ns()
                if channel == self.number:
                    *whole, self.rest = (self.rest + payload).split(b"\n")
                    self.lines = [(line.decode(), now) for line in whole]
                elif self.ended(kind, payload):
                    raise RuntimeError("the click program ended")
                if self.lines:
                    break
            else:
                raise RuntimeError("the guest says nothing")
        return self.lines.pop(0)

    def ended(self, kind, payload):
        message = json.loads(payload) if kind == 0 else {}
        return message.get("event") == "exited" and message.get("id") == self.number

    def close(self):
        self.agent.send({"cmd": "eof", "id": self.number})
        any(self.ended(kind, payload) for kind, _, payload in self.agent.frames(10))


def record(guest, log, clicks, sizes):
    """Play the clicks in the guest, with round trips before and after each set."""

    def pings():
        for _ in range(100):
            sent = time.monotonic_ns()
            guest.say("P\n")
            line, received = guest.line(10)
            print("PING", sent, line.removeprefix("PONG "), received, file=log)
            time.sleep(0.005)

    pings()
    for size in sizes:
        print("SET", size, file=log)
        guest.say(f"G {size} {clicks}\n")
        while True:
            line, _ = guest.line(10)
            if line.startswith("CLICK "):
                print(line, file=log)
            elif line == f"DONE {size}":
                break
            elif not line.startswith("MARK "):
                raise RuntimeError(f"{line}, for a buffer of {size}")
        pings()
    guest.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    verbs = parser.add_subparsers(dest="verb", required=True)
    one = verbs.add_parser("record")
    one.add_argument("agent"), one.add_argument("log"), one.add_argument("frames", type=int, nargs="+")
    one.add_argument("--program", default="/tmp/click"), one.add_argument("--clicks", type=int, default=50)
    one = verbs.add_parser("report")
    one.add_argument("log", type=pathlib.Path), one.add_argument("tap", type=pathlib.Path)
    options = parser.parse_args()
    if options.verb == "report":
        return report(options.log.read_text(), options.tap.read_text())
    spec = importlib.util.spec_from_file_location("base", pathlib.Path(__file__).with_name("macos-m1-base.py"))
    base = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(base)
    with open(options.log, "w") as log:
        record(Guest(base.Agent(options.agent), options.program), log, options.clicks, options.frames)
    return 0


if __name__ == "__main__":
    sys.exit(main())
