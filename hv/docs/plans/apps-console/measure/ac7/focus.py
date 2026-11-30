#!/usr/bin/env python3
"""focus.py <lab socket> <machine> <rounds> -- PROGRAM ARGS...: the focus round
trip of AC7 through the broker (DESIGN.md B6, Q4).

It opens a shared app of the mode `console` with `machine.app_open` on the lab
daemon's socket, connects to the session's control socket as the viewer does,
and once two windows are open sends `focus` to each in turn, `rounds` times,
one every 0.7 s. The round trip of each is the time from writing `focus` on
the control socket to reading the `focused` with the same `seq`: viewer ->
labd -> agent -> helper and back. It prints every record and request as JSON
lines with the milliseconds since the start, then a summary line with the
median, and closes the windows.
"""
import json
import socket
import statistics
import struct
import sys
import time

def main():
    split = sys.argv.index("--")
    lab, machine, rounds = sys.argv[1], sys.argv[2], int(sys.argv[3])
    argv = sys.argv[split + 1:]
    start = time.monotonic()
    def out(**what):
        what["ms"] = round((time.monotonic() - start) * 1000, 3)
        print(json.dumps(what), flush=True)

    lab_sock = socket.socket(socket.AF_UNIX)
    lab_sock.connect(lab)
    req = {"type": "req", "id": 1, "cmd": "machine.app_open",
           "args": {"machine": machine, "mode": "console", "argv": argv}}
    lab_sock.sendall((json.dumps(req) + "\n").encode())
    reader = lab_sock.makefile("r")
    while True:
        reply = json.loads(reader.readline())
        if reply.get("type") == "resp" and reply.get("id") == 1:
            break
    if "ok" not in reply or reply["ok"] is None:
        out(open_refused=reply)
        sys.exit(1)
    out(opened=reply["ok"])
    ctl = socket.socket(socket.AF_UNIX)
    ctl.connect(reply["ok"]["control"])
    buf = b""

    def send(record):
        body = json.dumps(record).encode()
        ctl.sendall(struct.pack("<I", len(body)) + body)

    def records(timeout):
        nonlocal buf
        ctl.settimeout(timeout)
        try:
            chunk = ctl.recv(65536)
        except socket.timeout:
            return []
        if not chunk:
            raise SystemExit("the control socket closed")
        buf += chunk
        got = []
        while len(buf) >= 4:
            n = struct.unpack("<I", buf[:4])[0]
            if len(buf) < 4 + n:
                break
            got.append(json.loads(buf[4:4 + n]))
            buf = buf[4 + n:]
        return got

    windows, sent, trips, oks = [], {}, [], 0
    seq, next_at, deadline = 0, None, time.monotonic() + 120
    while True:
        now = time.monotonic()
        if now > deadline:
            raise SystemExit(f"timed out: windows {windows}, {len(trips)} round trips")
        if len(windows) >= 2 and seq < rounds and (next_at is None or now >= next_at):
            seq += 1
            wid = windows[seq % len(windows)]
            sent[seq] = time.monotonic()
            send({"record": "focus", "id": wid, "seq": seq})
            next_at = now + 0.7
        if seq == rounds and len(trips) == rounds:
            break
        for record in records(0.05):
            kind = record.get("record")
            if kind == "focused":
                trip = (time.monotonic() - sent[record["seq"]]) * 1000
                trips.append(trip)
                oks += bool(record["ok"])
                out(record=record, round_trip_ms=round(trip, 3))
                continue
            out(record=record)
            if kind == "window_opened":
                windows.append(record["id"])
                if len(windows) == 1:
                    send({"record": "raise", "id": record["id"]})
            elif kind == "window_closed" and record["id"] in windows:
                windows.remove(record["id"])
            elif kind in ("exited", "failed"):
                raise SystemExit(f"the session ended: {record}")
    out(summary={"rounds": len(trips), "ok": oks,
                 "median_ms": round(statistics.median(trips), 3),
                 "min_ms": round(min(trips), 3), "max_ms": round(max(trips), 3),
                 "mean_ms": round(statistics.mean(trips), 3)})
    for wid in list(windows):
        send({"record": "close", "id": wid})
    end = time.monotonic() + 15
    while time.monotonic() < end:
        try:
            for record in records(0.5):
                out(record=record)
                if record.get("record") in ("exited", "failed"):
                    return
        except SystemExit:
            return

main()
