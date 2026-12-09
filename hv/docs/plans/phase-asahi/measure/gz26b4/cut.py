#!/usr/bin/env python3
"""Cut the programs that write or read spilled render targets out of the
debug log of a seam of GZ26b4 (`run.sh debug <mode>`) into corpus lines of
the form of `vmlab-hv-agx/tests/corpus/vk_spill.jsonl`: for each program
that stores (or that the translation refused), its code from the bytes the
log prints, its disassembly, and the descriptor table and the uniforms the
device read for it.

    cut.py <debug log> <prefix> <corpus.jsonl>

The background program is named `<prefix>background`, a fragment shader
`<prefix>fragment` (the first of each).
"""

import json
import re
import sys

CHUNK = re.compile(r"apple/agx: (.+?) (stores|refused) \((\d+)\):\n(.*)", re.S)
TABLE = re.compile(r"apple/agx: (.+?): the descriptor table at u\d+, (0x[0-9a-f]+): ([0-9a-f]+)$")
UNIFORMS = re.compile(r"apple/agx: (.+?): the uniforms: ([0-9a-f]+)$")
LINE = re.compile(r"^(preamble|main) +([0-9a-f]+): ((?:[0-9a-f]{2})+) +(\S.*)$")


def main(log, prefix, out):
    programs, tables, uniforms, order = {}, {}, {}, []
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
            what, n = c.group(1), int(c.group(3))
            if what not in programs:
                programs[what] = {}
                order.append(what)
            programs[what][n] = c.group(4).split("\n")
            continue
        t = TABLE.match(m)
        if t:
            tables.setdefault(t.group(1), (int(t.group(2), 16), t.group(3)))
            continue
        u = UNIFORMS.match(m)
        if u:
            uniforms.setdefault(u.group(1), u.group(2))
    seen = set()
    lines = []
    for what in order:
        name = prefix + ("background" if what.startswith("the background") else "fragment")
        if name in seen:
            continue
        parts = {"preamble": [], "main": []}
        for n in sorted(programs[what]):
            for ln in programs[what][n]:
                m = LINE.match(ln)
                if not m:
                    sys.exit(f"{what}: a line of no form: {ln!r}")
                parts[m.group(1)].append((m.group(3), ln[len(m.group(1)) + 1:]))
        pre = "".join(b for b, _ in parts["preamble"])
        code = pre + "".join(b for b, _ in parts["main"])
        table = tables.get(what)
        entry = {
            "name": name,
            "code": code,
            "has_preamble": bool(parts["preamble"]),
            "preamble_offset": 0,
            "main_offset": len(pre) // 2,
            "table_va": table[0] if table else None,
            "table": table[1] if table else None,
            "uniforms": uniforms.get(what),
            "preamble_disasm": "\n".join(d for _, d in parts["preamble"]),
            "main_disasm": "\n".join(d for _, d in parts["main"]),
        }
        seen.add(name)
        lines.append(json.dumps(entry, separators=(",", ":")))
    with open(out, "a") as f:
        for ln in lines:
            f.write(ln + "\n")
    print(f"{len(lines)} programs: {sorted(seen)}")


if __name__ == "__main__":
    main(*sys.argv[1:])
