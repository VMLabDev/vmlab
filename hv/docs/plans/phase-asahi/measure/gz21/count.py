#!/usr/bin/env python3
"""The programs of a deqp-vk run under AGX_MESA_DEBUG=shaders, counted (GZ21).

    count.py <group> <out-dir> <results> <summary.json> <corpus.jsonl>

Mesa's compiler prints, for each shader it compiles, the NIR of the shader
(`shader: MESA_SHADER_<stage>`, its functions named by `decl_function`),
then its own IR three times, then each function's disassembly, every line
with its offset and bytes. deqp-vk prints `Test case '<name>'..` before
each case. <out-dir> holds the outputs of shimrun.py.

Counted for GU15:

- the instructions of the distinct parts (a main part or a preamble, as
  hv/scripts/agx-oracle/deqp.py cuts them), by Mesa's mnemonic;
- the texture handles of the NIR. The Vulkan driver gives every texture
  and image as `@bindless_image_agx (<offset>) (desc_set=<n>)`: the
  descriptor is in memory at the set's address plus the offset (GF35). An
  offset that NIR prints with its value is a constant, rung 1 of GD18. Any
  other is computed. Each handle is put with the function that holds it:
  the preamble, which runs once for a draw and copies the descriptor into
  a texture state register (`tex_state_store`), or the main part, which
  runs for each thread. In the main part an offset that is a
  `@load_preamble` is a uniform register that the preamble wrote: it is
  the same for every thread of the draw. Only an offset that the main part
  computes itself differs between threads and needs rung 2. The cases with
  such a program are counted by the third part of their name;
- the texture and the sampler operand of each sample and image instruction
  of the distinct parts: a state register (`ts<n>`, `ss<n>`) or not, and
  the copies of a descriptor into a state register, which Mesa's
  disassembly prints as a `load` with that register as its target.

<corpus.jsonl> gets the distinct parts in the format of deqp.py.
"""

import json
import os
import re
import sys

LINE = re.compile(r"^ *([0-9a-f]+): ((?:[0-9a-f]{2}){2,}) +(\S.*)$")
CASE = re.compile(r"^Test case '([^']+)'")
SHADER = re.compile(r"^shader: MESA_SHADER_(\w+)")
FUNC = re.compile(r"^decl_function (\S+)")
IMPL = re.compile(r"^impl (\S+) \{")
HANDLE = re.compile(r"%(\d+) = @bindless_(image|sampler)_agx \(%(\d+)( \(0x[0-9a-f]+\))?[,)]")
DEF = re.compile(r"%(\d+) = (\S+)")
USE = re.compile(r"%(\d+)")
# The operand of a texture in Mesa's disassembly: a state register or memory.
TEXOPS = ("smpf", "smpi", "imgw", "imgwblk")


class Count:
    def __init__(self):
        self.cases = set()
        self.shaders = 0
        self.by_stage = {}
        self.distinct = {}
        self.tex_shaders = 0
        self.computed_shaders = 0
        self.main_shaders = 0
        self.main_computed_shaders = 0
        self.tex_keys = set()
        self.computed_keys = set()
        self.main_keys = set()
        self.main_computed_keys = set()
        self.handles = {}
        self.tex_cases = {}
        self.main_computed_cases = {}
        self.first_computed = []

    def shader(self, case, stage, funcs, parts, handles, nir_key):
        self.shaders += 1
        self.by_stage[stage] = self.by_stage.get(stage, 0) + 1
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
            if key in self.distinct:
                self.distinct[key]["shaders"] += 1
            else:
                self.distinct[key] = {"case": case, "shaders": 1, **part}
        images = [h for h in handles if h[0] == "image"]
        sub = ".".join((case or "").split(".")[:3])
        if images:
            self.tex_shaders += 1
            self.tex_keys.add(nir_key)
            self.tex_cases.setdefault(sub, set()).add(case)
        if any(not h[1] for h in images):
            self.computed_shaders += 1
            self.computed_keys.add(nir_key)
        if any(h[2].startswith("main") for h in images):
            self.main_shaders += 1
            self.main_keys.add(nir_key)
        if any(h[2] == "main, by the thread" for h in images):
            self.main_computed_shaders += 1
            if nir_key not in self.main_computed_keys and len(self.first_computed) < 20:
                self.first_computed.append(case)
            self.main_computed_keys.add(nir_key)
            self.main_computed_cases.setdefault(sub, set()).add(case)
        for kind, const, where in handles:
            k = f"{kind} {'constant' if const else 'computed'} in {where}"
            self.handles[k] = self.handles.get(k, 0) + 1


def scan(path, count):
    case, stage, funcs = None, None, []
    parts, seg = [], None
    handles, nir, where, defs = [], [], "main", {}

    def end_segment():
        nonlocal seg
        if seg:
            parts.append(seg)
        seg = None

    def end_shader():
        nonlocal parts, handles, nir
        end_segment()
        if stage is not None and (parts or nir):
            count.shader(case, stage, funcs, parts, handles, hash((stage, "\n".join(nir))))
        parts, handles, nir = [], [], []

    with open(path, errors="replace") as f:
        for raw in f:
            ln = raw.rstrip("\n")
            m = CASE.match(ln)
            if m:
                end_shader()
                case, stage = m.group(1), None
                count.cases.add(case)
                continue
            m = SHADER.match(ln)
            if m:
                end_shader()
                stage, funcs, where = m.group(1), [], "main"
                continue
            if stage is None:
                continue
            m = FUNC.match(ln)
            if m and seg is None and not parts:
                funcs.append(m.group(1))
                continue
            m = IMPL.match(ln)
            if m:
                where = "the preamble" if "preamble" in m.group(1) else "main"
                defs = {}
                continue
            m = LINE.match(ln)
            if m:
                if int(m.group(1), 16) == 0:
                    end_segment()
                    seg = []
                if seg is not None:
                    seg.append(ln)
                continue
            if seg is not None:
                end_segment()
            if "%" in ln and not parts:
                # A line of NIR, without the numbers of its values.
                nir.append(USE.sub("%", ln.strip()))
                m = DEF.search(ln)
                if m:
                    defs[m.group(1)] = m.group(2)
                m = HANDLE.search(ln)
                if m:
                    const = m.group(4) is not None
                    place = where
                    if where == "main" and not const:
                        uniform = defs.get(m.group(3)) == "@load_preamble"
                        place = "main, from a uniform register" if uniform else "main, by the thread"
                    handles.append((m.group(2), const, place))
    end_shader()


def main(group, out, results, summary, corpus):
    count = Count()
    for name in sorted(os.listdir(out)):
        if name.endswith(".out"):
            scan(os.path.join(out, name), count)
    status = {}
    with open(results) as f:
        for ln in f:
            s = ln.split()[-1]
            status[s] = status.get(s, 0) + 1
    mnemonics, texops, examples = {}, {}, {}
    instructions = 0
    for p in count.distinct.values():
        for ln in p["disasm"].split("\n"):
            if not ln:
                continue
            text = LINE.match(ln).group(3)
            op = text.split()[0]
            mnemonics[op] = mnemonics.get(op, 0) + 1
            instructions += 1
            operands = [o.strip() for o in text[len(op) :].split(",")]
            if op == "load" and re.fullmatch(r"(ts|ss)\d+", operands[0]):
                # The state store of a preamble: Mesa's disassembly prints it
                # as a load into a texture or sampler state register.
                kind = "texture" if operands[0].startswith("ts") else "sampler"
                where = "constant" if re.fullmatch(r"\d+", operands[2]) else "in a register"
                k = f"load: copy into a {kind} state register, offset {where}"
                texops[k] = texops.get(k, 0) + 1
                examples.setdefault(k, text)
            elif op in TEXOPS:
                form = "texture state register" if any(re.fullmatch(r"ts\d+", o) for o in operands) else "texture from memory"
                if op in ("smpf", "smpi"):
                    form += ", sampler state register" if any(re.fullmatch(r"ss\d+", o) for o in operands) else ", sampler by register"
                k = f"{op}: {form}"
                texops[k] = texops.get(k, 0) + 1
                examples.setdefault(k, text)
    with open(corpus, "w") as f:
        for p in count.distinct.values():
            f.write(json.dumps(p, separators=(",", ":")) + "\n")
    with open(summary, "w") as f:
        json.dump(
            {
                "group": group,
                "cases": sum(status.values()),
                "status": dict(sorted(status.items())),
                "cases_that_compiled": len(count.cases),
                "shaders": count.shaders,
                "shaders_by_stage": dict(sorted(count.by_stage.items())),
                "distinct_parts": len(count.distinct),
                "distinct_preambles": sum(1 for p in count.distinct.values() if p["preamble"]),
                "instructions": instructions,
                "mnemonics": dict(sorted(mnemonics.items(), key=lambda kv: -kv[1])),
                "texture_instructions": dict(sorted(texops.items())),
                "texture_instruction_examples": dict(sorted(examples.items())),
                "shaders_with_a_texture_handle": count.tex_shaders,
                "shaders_with_a_computed_handle": count.computed_shaders,
                "shaders_with_a_handle_in_main": count.main_shaders,
                "shaders_with_a_handle_computed_by_the_thread": count.main_computed_shaders,
                "distinct_shaders_with_a_texture_handle": len(count.tex_keys),
                "distinct_shaders_with_a_computed_handle": len(count.computed_keys),
                "distinct_shaders_with_a_handle_in_main": len(count.main_keys),
                "distinct_shaders_with_a_handle_computed_by_the_thread": len(count.main_computed_keys),
                "handles": dict(sorted(count.handles.items())),
                "cases_with_a_texture_handle_by_subgroup": {
                    k: len(v) for k, v in sorted(count.tex_cases.items())
                },
                "cases_with_a_handle_computed_by_the_thread_by_subgroup": {
                    k: len(v) for k, v in sorted(count.main_computed_cases.items())
                },
                "first_cases_with_a_handle_computed_by_the_thread": count.first_computed,
            },
            f,
            indent=1,
        )
        f.write("\n")
    print(
        f"{group}: {count.shaders} shaders, {len(count.distinct)} distinct parts, "
        f"{instructions} instructions, {count.tex_shaders} shaders with a texture handle, "
        f"{count.computed_shaders} with a computed one, {count.main_computed_shaders} computed by the thread",
        flush=True,
    )


if __name__ == "__main__":
    main(*sys.argv[1:6])
