#!/usr/bin/env python3
"""Run a command under the reserved-core pin of the bench (card #1205): whole
physical cores chosen free by bench/lib.py's reserve_cores, their SMT
siblings inside the pin. Prints the record of the choice and the host load
over the run, as a bench row has them."""
import pathlib
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[3] / "bench"))
import lib  # noqa: E402

pin, record = lib.reserve_cores(1)
print(f"pin: {record}", flush=True)
before = lib.read_cpu_times()
status = subprocess.run(["taskset", "-c", pin, *sys.argv[1:]]).returncode
print(f"host load: {lib.host_load(before, lib.read_cpu_times(), lib.parse_cpu_list(pin))}", flush=True)
sys.exit(status)
