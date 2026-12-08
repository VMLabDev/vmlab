#!/usr/bin/env python3
"""The programs of a deqp-gles2 run under AGX_MESA_DEBUG=shaders, as a corpus.

    deqp.py <deqp.out> <corpus.jsonl>

Mesa's compiler prints, for each shader it compiles, the NIR of the shader
(its functions named by `decl_function`, in the order it compiles them) and
then each function's disassembly, every line with its offset and bytes.
deqp-gles2 prints `Test case '<name>'..` before each case. One line of the
corpus is one distinct program: its parts, each Mesa's disassembly up to and
including its `stop`, whether the part is the preamble, the stage, the first
case that made it and the number of cases that did.
"""

import json
import re
import sys

LINE = re.compile(r"^ *([0-9a-f]+): ((?:[0-9a-f]{2}){2,}) +(\S.*)$")
CASE = re.compile(r"^Test case '([^']+)'")
SHADER = re.compile(r"^shader: MESA_SHADER_(\w+)")
FUNC = re.compile(r"^decl_function (\w+)")


def main(src, dst):
    case, stage, funcs = None, None, []
    parts, seg = [], None
    programs = {}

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
            out = []
            for name, lines in zip(names, parts):
                cut = []
                for ln in lines:
                    cut.append(ln)
                    if LINE.match(ln).group(3).split()[0] == "stop":
                        break
                out.append({"preamble": name == "preamble", "disasm": "\n".join(cut)})
            key = json.dumps(out)
            if key in programs:
                programs[key]["cases"] += 1
            else:
                programs[key] = {"case": case, "cases": 1, "stage": stage, "parts": out}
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
        for p in programs.values():
            f.write(json.dumps(p, separators=(",", ":")) + "\n")
    cases = sum(p["cases"] for p in programs.values())
    print(f"deqp.py: {len(programs)} distinct programs from {cases} compiled shaders", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
