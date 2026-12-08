#!/usr/bin/env python3
"""Join the lines of agx-oracle/libagx.c with libagx_shaders.h (GZ17b).

    libagx.py <libagx_shaders.h> <libagx-raw.jsonl> <libagx.jsonl>

The header is the output of Mesa's build: the enumeration of the programs,
the function that picks a kernel's variant from its compile-time argument,
and the packed structure of each kernel's arguments with an offset assertion
for each field. Each line gets the kernel's name, its variant and the values
of the compile-time arguments that pick it, and the fields of its argument structure
(name, C type, byte offset) and the structure's size: the bytes a launch
uploads and maps as uniforms from u0 (agx_usc_words_precomp).
"""

import json
import re
import sys


def main():
    header_path, raw_path, out_path = sys.argv[1:4]
    header = open(header_path).read()

    enum = re.search(r"enum libagx_program \{(.*?)\};", header, re.S).group(1)
    programs = {}
    for name, value in re.findall(r"LIBAGX_([A-Z0-9_]+) = (\d+),", enum):
        programs[int(value)] = name

    # The variant function of a kernel with a compile-time argument.
    # Its arguments in order; the first is the least significant digit of
    # the variant's index, each of the base that its suffix names.
    selectors = {}
    for k, params in re.findall(
        r"static inline unsigned\s+LIBAGX_([A-Z0-9_]+)\(((?:unsigned \w+__\d+(?:, )?)+)\)",
        header,
    ):
        selectors[k.lower()] = [
            (n, int(b)) for n, b in re.findall(r"unsigned (\w+__(\d+))", params)
        ]

    structs = {}
    for name, body in re.findall(r"struct libagx_(\w+)_args \{(.*?)\} PACKED;", header, re.S):
        fields = []
        for line in body.strip().splitlines():
            m = re.match(r"\s*(.+?)\s+(\w+)(\[\d+\])?;", line)
            if m:
                fields.append([m.group(2), m.group(1) + (m.group(3) or "")])
        offsets = dict(
            re.findall(
                r"offsetof\(struct libagx_%s_args, (\w+)\) == (\d+)" % name, header
            )
        )
        size = re.search(r"sizeof\(struct libagx_%s_args\) == (\d+)" % name, header)
        structs[name] = {
            "args": [
                {"name": f, "type": t, "offset": int(offsets[f])}
                for f, t in fields
                if f in offsets
            ],
            "args_size": int(size.group(1)) if size else 0,
        }

    out = []
    for line in open(raw_path):
        p = json.loads(line)
        enum_name = programs[p["program"]]
        m = re.match(r"(.*)_(\d+)$", enum_name)
        base = enum_name.lower()
        variant = None
        if m and m.group(1).lower() in selectors:
            base, variant = m.group(1).lower(), int(m.group(2))
        entry = {"name": base, "variant": variant}
        if variant is not None:
            rest, args = variant, {}
            for n, b in selectors[base]:
                args[n] = rest % b
                rest //= b
            entry["variant_args"] = args
        entry.update(structs.get(base, {"args": [], "args_size": 0}))
        entry.update(p)
        out.append(entry)
    with open(out_path, "w") as fp:
        for e in out:
            fp.write(json.dumps(e, separators=(",", ":")) + "\n")
    kernels = len({e["name"] for e in out})
    print(f"libagx: {len(out)} programs of {kernels} kernels", file=sys.stderr)


if __name__ == "__main__":
    main()
