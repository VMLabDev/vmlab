#!/usr/bin/env python3
"""The programs of a deqp-gles2 run under AGX_MESA_DEBUG=shaders, as a corpus.

    deqp.py <deqp.out> <corpus.jsonl>

Mesa's compiler prints, for each shader it compiles, the NIR of the shader
(its functions named by `decl_function`, in the order it compiles them:
the entry point, then `@preamble`) and
then each function's disassembly, every line with its offset and bytes.
deqp-gles2 prints `Test case '<name>'..` before each case. One line of the
corpus is one distinct part of a program (the main part or the preamble):
Mesa's disassembly up to and
including its `stop` (a fragment main part that falls through to the
epilog Mesa links at draw time has none), whether it is the preamble, the
stage, the first case that made it and the number of shaders that did.
"""

import json
import re
import sys

LINE = re.compile(r"^ *([0-9a-f]+): ((?:[0-9a-f]{2}){2,}) +(\S.*)$")
CASE = re.compile(r"^Test case '([^']+)'")
SHADER = re.compile(r"^shader: MESA_SHADER_(\w+)")
FUNC = re.compile(r"^decl_function (\S+)")


def main(src, dst):
    case, stage, funcs = None, None, []
    parts, seg = [], None
    distinct = {}
    shaders = [0]

    def end_segment():
        nonlocal seg
        if seg:
            parts.append(seg)
        seg = None

    def end_shader():
        nonlocal parts
        end_segment()
        if parts:
            names = funcs if len(funcs) == len(parts) else [None] * len(parts)
            for name, lines in zip(names, parts):
                cut = []
                for ln in lines:
                    cut.append(ln)
                    if LINE.match(ln).group(3).split()[0] == "stop":
                        break
                part = {
                    "stage": stage,
                    "preamble": name is not None and "preamble" in name,
                    "disasm": "\n".join(cut),
                }
                key = json.dumps(part)
                if key in distinct:
                    distinct[key]["shaders"] += 1
                else:
                    distinct[key] = {"case": case, "shaders": 1, **part}
            shaders[0] += 1
        parts = []

    with open(src, errors="replace") as f:
        for raw in f:
            ln = raw.rstrip("\n")
            m = CASE.match(ln)
            if m:
                end_shader()
                case = m.group(1)
                continue
            m = SHADER.match(ln)
            if m:
                end_shader()
                stage, funcs = m.group(1), []
                continue
            m = FUNC.match(ln)
            if m and seg is None and not parts:
                funcs.append(m.group(1))
                continue
            m = LINE.match(ln)
            if m:
                if int(m.group(1), 16) == 0:
                    end_segment()
                    seg = []
                if seg is not None:
                    seg.append(ln)
            elif seg is not None:
                end_segment()
    end_shader()
    with open(dst, "w") as f:
        for p in distinct.values():
            f.write(json.dumps(p, separators=(",", ":")) + "\n")
    print(f"deqp.py: {len(distinct)} distinct parts from {shaders[0]} compiled shaders", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
