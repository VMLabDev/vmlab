#!/usr/bin/env python3
"""Group the programs that corpus.c prints by their code: one line for each
distinct program, with the keys (format, operation, samples) that make it;
a key of a layered program (corpus.c --layered) also says "layered".
Refuses a corpus in which Mesa's disassembler reported an error."""

import json
import sys

KEY = ("format", "op", "samples", "physical_format", "tib_offset", "sample_size",
       "spilled", "reserved_preamble", "layered")


def main(src, dst):
    programs = {}
    for line in open(src):
        row = json.loads(line)
        if row.get("preamble_disasm_errors") or row["main_disasm_errors"]:
            sys.exit(f"Mesa's disassembler reported an error: {row['format']} {row['op']}")
        prog = {k: v for k, v in row.items() if k not in KEY and not k.endswith("_errors")}
        ident = json.dumps(prog, sort_keys=True)
        programs.setdefault(ident, dict(prog, keys=[]))["keys"].append({k: row[k] for k in KEY if k in row})
    with open(dst, "w") as out:
        for prog in programs.values():
            out.write(json.dumps(prog, sort_keys=True, separators=(",", ":")) + "\n")
    keys = sum(len(p["keys"]) for p in programs.values())
    print(f"{keys} keys, {len(programs)} distinct programs")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
