#!/usr/bin/env python3
"""Classify the leaf instruction pointers of a riscv64 vmlab-hv run (phase
3c design, section W).

Input: the raw files that `../../phase-3e-aarch64-jit/measure/ipraw.c`
writes ("<dso index> <offset in hex> <unix seconds> <caller>", one line per
sample) and the binary with line tables and frame pointers (`probe.patch`
built as "How to measure again" says).

A sample in the binary is resolved with addr2line to its chain of inlined
functions. The class is decided by the innermost frame whose file is in
the hv workspace (`crates/...`): an inlined frame of `core`, `alloc` or
hashbrown is charged to the code of ours that it was inlined into. A
sample in no mapped object (dso -1) is compiled code: the riscv64 core
writes no perf map, so blocks are not named. A sample in a library is
classed by its first return address in the binary.

usage: rvclass.py <binary> <raw file>... [--window FROM TO] [--top N]
"""
import collections
import re
import subprocess
import sys

# (class, pattern on "<crate path>/<file> <function>"). First match wins.
CLASSES = (
    ("JIT: jump-cache misses served from the block store (the stamp check)",
     r"tcg-rv64/src/exec/jit\.rs .*(serve|current|Current)|vmlab-hv-tcg/src/run\.rs .*serve"),
    ("JIT: entering and leaving compiled code, links",
     r"vmlab-hv-tcg/src/run\.rs|vmlab-hv-tcg-jit/src/(seat|region)\.rs|Jit>::(current|link|unlink|fill)"),
    ("JIT: the thunk of accesses that miss the fast TLB",
     r"tcg-rv64/src/exec/jit\.rs .*(thunk|serve|Env)"),
    ("JIT: compiling a block (lower to the emitter, emit, assemble)",
     r"vmlab-hv-tcg-jit/src/(emit|asm|lib|tlb)\.rs|tcg-rv64/src/exec/jit\.rs .*(compile|lower|shape)"),
    ("JIT: the rest of run_compiled (slot copies, counts)",
     r"tcg-rv64/src/exec/(jit|stats)\.rs"),
    ("translation: decode and lift",
     r"tcg-rv64/src/(decode|compressed|lift/)"),
    ("translation: graph, prune and lower to the block form",
     r"vmlab-hv-tcg-ir/src/native|tcg-rv64/src/exec\.rs .*(lower|translate|fetch|Translator)|dce|schedule|Lowering|Graph"),
    ("interpreter of the block form",
     r"tcg-rv64/src/exec\.rs .*(interpret|Call>::run|access)|vmlab-hv-tcg-ir/src/block\.rs"),
    ("softmmu: the TLB of mmu, the page walk, PMP",
     r"tcg-rv64/src/(mmu|pmp)\.rs"),
    ("guest RAM and the bus (GuestBus)",
     r"vcpu/guest_bus\.rs|vmlab-hv-tcg/src/(memory|code)"),
    ("FP helpers and SoftFloat", r"tcg-rv64/src/helpers|softfloat"),
    ("system: CSRs, traps, interrupts, the AMOs in the loop",
     r"tcg-rv64/src/(csr|trap|state)\.rs|exec\.rs .*(system|atomic|stop|raise|advance)"),
    ("block lookup and the loop (run, run_block, the block store hash)",
     r"tcg-rv64/src/exec(\.rs|/store\.rs)"),
    ("vCPU thread: the slice, the CLINT, the probe",
     r"vcpu/emulated/riscv64\.rs|vcpu\.rs|riscv_virt|clint"),
    ("devices and the VMM", r"vmlab-hv-vmm|vmlab-hv-devices|vmlab-disk"),
)


def classify(chain):
    """The class of a chain of (function, file), innermost first."""
    for function, where in chain:
        if "/crates/" not in where:
            continue
        path = re.sub(r"^.*/crates/", "", where)
        path = re.sub(r":\d+.*$", "", path)
        text = f"{path} {function}"
        for name, pattern in CLASSES:
            if re.search(pattern, text):
                return name, text[:110]
        return "other in our crates", text[:110]
    function, where = chain[0]
    return "std, alloc or a dependency outside the hv crates", f"{function[:80]} {where}"[:110]


def resolve(binary, offsets):
    if not offsets:
        return {}
    out = subprocess.run(["addr2line", "-f", "-i", "-C", "-a", "-e", binary,
                          *("0x" + o for o in offsets)],
                         capture_output=True, text=True, check=True).stdout.splitlines()
    chains, current, index = {}, None, 0
    while index < len(out):
        line = out[index]
        if re.fullmatch(r"0x[0-9a-f]+", line):
            current = chains.setdefault(line[2:].lstrip("0") or "0", [])
            index += 1
        else:
            current.append((line, out[index + 1]))
            index += 2
    return chains


def main():
    args = sys.argv[1:]
    top, window = 25, None
    if "--top" in args:
        at = args.index("--top")
        top = int(args[at + 1])
        del args[at:at + 2]
    if "--window" in args:
        at = args.index("--window")
        window = (int(args[at + 1]), int(args[at + 2]))
        del args[at:at + 3]
    binary, files = args[0], args[1:]
    own, callers = collections.Counter(), collections.Counter()
    compiled = lonely = 0
    for name in files:
        for line in open(name):
            fields = line.split()
            if len(fields) < 2:
                continue
            if window and len(fields) > 2 and not window[0] <= int(fields[2]) < window[1]:
                continue
            if fields[0] == "0":
                own[fields[1]] += 1
            elif fields[0] == "-1":
                compiled += 1
            elif len(fields) > 3 and fields[3] != "-":
                callers[fields[3]] += 1
            else:
                lonely += 1
    chains = resolve(binary, sorted(set(own) | set(callers)))
    classes, leaves = collections.Counter(), collections.Counter()
    for counter, prefix in ((own, ""), (callers, "libc, called from: ")):
        for offset, count in counter.items():
            chain = chains.get(offset.lstrip("0") or "0", [("??", "??")])
            name, leaf = classify(chain)
            classes[prefix + name] += count
            leaves[prefix + leaf] += count
    classes["compiled code (the blocks, the trampoline)"] += compiled
    if lonely:
        classes["libraries, no caller in the binary"] += lonely
    total = sum(classes.values())
    print(f"{total} samples")
    for name, count in classes.most_common():
        print(f"{100 * count / total:6.1f} %  {count:8d}  {name}")
    print()
    for leaf, count in leaves.most_common(top):
        print(f"{100 * count / total:6.1f} %  {count:8d}  {leaf}")


if __name__ == "__main__":
    main()
