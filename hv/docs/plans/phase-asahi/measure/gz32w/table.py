#!/usr/bin/env python3
"""GZ32w (#2196): a row a case of a GZ28 results .txt: the result, the parts of its render, the
device time of all the parts, the jobs of the case and how each was answered (GD32: Ok, or Late past
JOB_DEADLINE_NS, which the firmware answers with Timeout), the longest job on the host in ms, and
the lines that name a Timeout. Needs the debug lines of `vmlab_hv_devices::apple::agx`."""
import json, re, sys

cases = {}
order = []
for line in open(sys.argv[1], errors="replace"):
    m = re.match(r"^@(\w) dEQP-VK\.spirv_assembly\.(\S+) (.*)$", line.rstrip("\n"))
    if not m:
        continue
    kind, name, rest = m.groups()
    c = cases.setdefault(name, {"r": "-", "parts": 0, "dev": 0, "ok": 0, "late": 0, "past": 0, "most": 0, "timeout": 0})
    if name not in order:
        order.append(name)
    if kind == "R":
        c["r"] = rest
        continue
    if kind == "K":
        c["timeout"] += "Timeout" in rest
        continue
    if kind != "H":
        continue
    try:
        msg = json.loads(rest).get("message", "")
    except ValueError:
        msg = rest
    r = re.search(r"a render of \d+ draws(, part (\d+))? took (\d+) us on the host(, (\d+) us on the device)?", msg)
    if r:
        if r.group(1):
            c["parts"] = max(c["parts"], int(r.group(2)) + 1)
        c["dev"] += int(r.group(5) or r.group(3))
    j = re.search(r"a job of pipe \d+ at \S+ (?:ran|took) (\d+) ns on the host", msg)
    if j:
        c["ok"] += 1
        c["most"] = max(c["most"], int(j.group(1)))
        c["past"] += "past its deadline" in msg
    if "a job past its deadline" in msg and "after" in msg:
        c["late"] += 1
        c["timeout"] += 1
for n in order:
    c = cases[n]
    answer = f"Ok {c['ok']}" + (f", Late {c['late']}" if c["late"] else "")
    print(
        f"| `{n.replace('type.', '')}` | {c['r'].split(' (')[0]} | {c['parts']} | {c['dev'] / 1000:.1f} "
        f"| {answer} | {c['most'] / 1e6:.1f} | {c['past']} | {c['timeout']} |"
    )
