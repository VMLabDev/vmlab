#!/usr/bin/env python3
"""Make rv64-3b.json (DESIGN.md O1, G2) from the pinned model's rv64d_v128_e64.json."""
import json, re, sys
text = open(sys.argv[1]).read()
# Strip // comments outside strings.
out = []
for line in text.splitlines():
    in_string = False
    cut = len(line)
    i = 0
    while i < len(line):
        c = line[i]
        if c == '"' and (i == 0 or line[i - 1] != '\\'):
            in_string = not in_string
        elif not in_string and line.startswith("//", i):
            cut = i
            break
        i += 1
    out.append(line[:cut])
config = json.loads("\n".join(out))
base = config["base"]
base["privileged_isa_version"] = "Privileged_ISA_1_12"
base["medeleg"]["delegatable_bits"]["value"] = "0x0000_0000_0000_b3ff"
base["mideleg"]["delegatable_bits"]["value"] = "0x0000_0000_0000_0222"
# Card C4: `mstatus.VS` read-only zero (no V, as QEMU without V), and `misa`
# read-only: a write changes no extension, as QEMU's `misa` without
# `misa-w` (DESIGN.md G2).
base["mstatus"]["vs_legal_states"] = "ExtContext_Off"
ext = config["extensions"]
ext["V"]["support_level"] = "Disabled"
on = {"M", "A", "F", "D", "B", "S", "U", "Zicntr", "Zicsr", "Zifencei", "Zihintpause", "Zihpm",
      "Zca", "Zcd", "Sv39", "Sv48", "Svbare", "Svade",
      # Properties of the hart that add no instruction.
      "Zic64b", "Ziccamoa", "Ziccamoc", "Ziccif", "Zicclsm", "Ziccrse", "Ssccptr", "Sscounterenw",
      "Ssstrict", "Sstvala", "Sstvecd"}
changed = []
def walk(name, node):
    if isinstance(node, dict) and "supported" in node and isinstance(node["supported"], bool):
        want = name in on
        if node["supported"] != want:
            changed.append(f"{name}: {node['supported']} -> {want}")
            node["supported"] = want
for name, node in ext.items():
    walk(name, node)
    if isinstance(node, dict) and "mutable_misa" in node:
        node["mutable_misa"] = False
    if name == "Stateen":
        for sub in ("Smstateen", "Ssstateen"):
            walk(sub, node[sub])
json.dump(config, open(sys.argv[2], "w"), indent=2)
open(sys.argv[2], "a").write("\n")
print("\n".join(changed))
