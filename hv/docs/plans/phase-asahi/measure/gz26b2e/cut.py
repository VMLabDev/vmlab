#!/usr/bin/env python3
"""Cut a kernel that the renderer refused out of the debug log of a seam
(GZ26b2e, `measure/gz26b4/run.sh debug samples32`) into a corpus line of
the form of `vmlab-hv-agx/tests/corpus/vk_spill.jsonl`: its code from the
bytes the log prints, its disassembly, the descriptors of its state slots
and its uniforms (`compute::translate` logs them with the refusal).

    cut.py <debug log> <name> <corpus.jsonl>

The first kernel the log names is taken.
"""

import json
import re
import sys

CHUNK = re.compile(r"apple/agx: (the kernel of the launch at 0x[0-9a-f]+) refused \((\d+)\):\n(.*)", re.S)
SLOT = re.compile(r"apple/agx: (the kernel of the launch at 0x[0-9a-f]+): state slot (\d+): ([0-9a-f]+)$")
UNIFORMS = re.compile(r"apple/agx: (the kernel of the launch at 0x[0-9a-f]+): the uniforms: ([0-9a-f]+)$")
LINE = re.compile(r"^(preamble|main) +([0-9a-f]+): ((?:[0-9a-f]{2})+) +(\S.*)$")


def main(log, name, out):
    chunks, slots, uniforms, first = {}, {}, {}, None
    for raw in open(log, errors="replace"):
        raw = raw.strip()
        if not raw.startswith("{"):
            continue
        try:
            m = json.loads(raw)["message"]
        except (ValueError, KeyError):
            continue
        c = CHUNK.match(m)
        if c:
            first = first or c.group(1)
            chunks.setdefault(c.group(1), {})[int(c.group(2))] = c.group(3).split("\n")
            continue
        s = SLOT.match(m)
        if s:
            slots.setdefault(s.group(1), {})[s.group(2)] = s.group(3)
            continue
        u = UNIFORMS.match(m)
        if u:
            uniforms.setdefault(u.group(1), u.group(2))
    if first is None:
        sys.exit("no refused kernel in the log")
    parts = {"preamble": [], "main": []}
    for n in sorted(chunks[first]):
        for ln in chunks[first][n]:
            m = LINE.match(ln)
            if not m:
                sys.exit(f"{first}: a line of no form: {ln!r}")
            parts[m.group(1)].append((m.group(3), ln[len(m.group(1)) + 1:]))
    pre = "".join(b for b, _ in parts["preamble"])
    entry = {
        "name": name,
        "code": pre + "".join(b for b, _ in parts["main"]),
        "has_preamble": bool(parts["preamble"]),
        "preamble_offset": 0,
        "main_offset": len(pre) // 2,
        "slots": slots.get(first, {}),
        "uniforms": uniforms.get(first),
        "preamble_disasm": "\n".join(d for _, d in parts["preamble"]),
        "main_disasm": "\n".join(d for _, d in parts["main"]),
    }
    with open(out, "a") as f:
        f.write(json.dumps(entry, separators=(",", ":")) + "\n")
    print(f"{first}: {len(parts['preamble'])} + {len(parts['main'])} instructions, slots {sorted(entry['slots'])}")


if __name__ == "__main__":
    main(*sys.argv[1:])
