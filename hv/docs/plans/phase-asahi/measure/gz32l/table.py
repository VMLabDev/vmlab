#!/usr/bin/env python3
"""GZ32l (#2165): a row a case of a GZ28 results .txt: the result, the renders run whole, the parts,
the device time of all the render's submissions and of the longest, the render pass on the host, and
whether the model answered Timeout (a job past JOB_TIMEOUT_NS)."""
import json, re, sys
cases = {}
order = []
for line in open(sys.argv[1], errors="replace"):
    m = re.match(r"^@(\w) dEQP-VK\.spirv_assembly\.(\S+) (.*)$", line.rstrip("\n"))
    if not m:
        continue
    kind, name, rest = m.groups()
    c = cases.setdefault(name, {"r": "-", "whole": 0, "parts": 0, "dev": 0, "most": 0, "pass": 0, "timeout": 0, "refused": 0, "steps": 0})
    if name not in order:
        order.append(name)
    if kind == "R":
        c["r"] = rest
    elif kind == "H":
        try:
            msg = json.loads(rest).get("message", "")
        except Exception:
            msg = rest
        r = re.search(r"a render of \d+ draws(, part (\d+))? took (\d+) us on the host(, (\d+) us on the device)?, (\d+) counted steps", msg)
        if r:
            if r.group(1):
                c["parts"] = max(c["parts"], int(r.group(2)) + 1)
            else:
                c["whole"] += 1
            dev = int(r.group(5) or r.group(3))
            c["dev"] += dev
            c["most"] = max(c["most"], dev)
            c["steps"] += int(r.group(6))
            if msg.endswith("refused"):
                c["refused"] += 1
        p = re.search(r"render pass (\d+) us", msg)
        if p:
            c["pass"] += int(p.group(1))
        if "ns on the host" in msg and "took" in msg and "a job of pipe" in msg:
            c["timeout"] += 1
    elif kind == "K" and "Timeout" in rest:
        c["timeout"] += 1
for n in order:
    c = cases[n]
    print(f"| `{n.replace('type.', '')}` | {c['r'].split(' (')[0]} | {c['whole']} | {c['parts']} | {c['steps']:,} | {c['dev']/1000:.1f} | {c['most']/1000:.1f} | {c['pass']/1000:.1f} | {'yes' if c['timeout'] else 'no'} |")
