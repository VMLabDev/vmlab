#!/usr/bin/env python3
"""Cut the output of vk_sample.c under AGX_MESA_DEBUG=shaders into the
corpus of asahi GZ23 (tests/corpus/vk_sample.jsonl), or with `compute`
the output of vk_kernel.c into the kernel corpus of #1843
(tests/corpus/vk_kernel.jsonl).

    vk_split.py <output> <glsl-dir> <corpus.jsonl> [compute]

In the compute form a program is a compute shader, its GLSL is
`<name>.comp` (none for the driver's own kernels, `copy_*`), and its line
also holds the local size that the NIR names (`workgroup_size`). A second
compute shader under one name is named `<name>.<n>`.

For each `=== <name>` the fragment shader that Mesa's compiler printed
after it: its functions (`decl_function`, the preamble's name holds
`preamble`) and the disassembly of each, every line with its offset and
bytes, cut at the first `stop`. One line per program: the name, the GLSL,
and the preamble's and the main part's disassembly as Mesa prints them.
A name that starts with `vs_` is a vertex shader (GZ28x): the vertex
program printed after it, its GLSL `<name>.vert`, and `"stage":"vertex"`
in its line.
"""

import json
import re
import sys

LINE = re.compile(r"^ *([0-9a-f]+): ((?:[0-9a-f]{2}){2,}) +(\S.*)$")
SHADER = re.compile(r"^shader: MESA_SHADER_(\w+)")
FUNC = re.compile(r"^decl_function (\S+)")
WORKGROUP = re.compile(r"^workgroup[-_]size: (\d+), (\d+), (\d+)")
NAME = re.compile(r"^=== (\S+)")


def main(output, glsl_dir, corpus, mode="fragment"):
    compute = mode == "compute"
    want = "COMPUTE" if compute else "FRAGMENT"
    programs = []
    name = stage = None
    funcs, parts, seg = [], [], None
    local = None
    count = {}

    def end_shader():
        nonlocal funcs, parts, seg, local
        if seg:
            parts.append(seg)
        seg = None
        vertex = bool(name) and name.startswith("vs_") and not compute
        if name and stage == ("VERTEX" if vertex else want) and parts:
            cut = []
            for lines in parts:
                out = []
                for ln in lines:
                    out.append(ln)
                    if LINE.match(ln).group(3).split()[0] == "stop":
                        break
                cut.append("\n".join(out))
            names = funcs if len(funcs) == len(cut) else ["main"] * len(cut)
            pre = [c for f, c in zip(names, cut) if "preamble" in f]
            main_ = [c for f, c in zip(names, cut) if "preamble" not in f]
            if len(main_) != 1 or len(pre) > 1:
                sys.exit(f"{name}: {len(main_)} main parts and {len(pre)} preambles")
            if compute:
                n = count.get(name, 0)
                count[name] = n + 1
                path = f"{glsl_dir}/{name}.comp"
                try:
                    with open(path) as g:
                        glsl = g.read()
                except FileNotFoundError:
                    glsl = None
                entry = {
                    "name": name if n == 0 else f"{name}.{n}",
                    "glsl": glsl,
                    "local": local,
                    "preamble": pre[0] if pre else None,
                    "main": main_[0],
                }
            else:
                with open(f"{glsl_dir}/{name}.{'vert' if vertex else 'frag'}") as g:
                    glsl = g.read()
                entry = {
                    "name": name,
                    "glsl": glsl,
                    "preamble": pre[0] if pre else None,
                    "main": main_[0],
                }
                if vertex:
                    entry["stage"] = "vertex"
            programs.append(entry)
        funcs, parts = [], []
        local = None

    with open(output, errors="replace") as f:
        for raw in f:
            ln = raw.rstrip("\n")
            m = NAME.match(ln)
            if m:
                end_shader()
                name, stage = m.group(1), None
                continue
            m = SHADER.match(ln)
            if m:
                end_shader()
                stage = m.group(1)
                continue
            m = WORKGROUP.match(ln)
            if m and seg is None and not parts:
                local = [int(x) for x in m.groups()]
                continue
            m = FUNC.match(ln)
            if m and seg is None and not parts:
                funcs.append(m.group(1))
                continue
            m = LINE.match(ln)
            if m:
                if int(m.group(1), 16) == 0:
                    if seg:
                        parts.append(seg)
                    seg = []
                if seg is not None:
                    seg.append(ln)
                continue
            if seg is not None:
                parts.append(seg)
                seg = None
    end_shader()
    seen = set()
    with open(corpus, "w") as f:
        for p in programs:
            if p["name"] in seen:
                continue
            seen.add(p["name"])
            f.write(json.dumps(p, separators=(",", ":")) + "\n")
    print(f"{len(seen)} programs")


if __name__ == "__main__":
    main(*sys.argv[1:])
