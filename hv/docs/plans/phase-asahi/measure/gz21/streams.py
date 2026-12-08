#!/usr/bin/env python3
"""The control streams of a deqp-vk run under ASAHI_MESA_DEBUG=trace, counted (GZ21).

    streams.py <group> <out-dir> <summary.json>

With the trace flag the Vulkan driver hands each command that it submits to
Mesa's decoder (`agxdecode_drm_cmdbuf` in `hk_queue.c`), which prints the
VDM or CDM stream block by block, the word lists of the programs with
their disassembly, and the fields of the job. AGXDECODE_DUMP_FILE=stderr
puts that text into the output of the run. Counted: the blocks by their
name (a line that is a name alone), and the fields of a job that the
design names.
"""

import json
import os
import re
import sys

LABEL = re.compile(r"^(?!Linking to )[A-Z][A-Za-z0-9 /\-]*$")
FIELD = re.compile(r"^(vdm_ctrl_stream_base|cdm_ctrl_stream_base|sampler_heap|sampler_count|isp_oclqry_base|helper\.binary) = (\S+)")
CASE = re.compile(r"^Test case '([^']+)'")


def main(group, out, summary):
    labels, fields, nonzero = {}, {}, {}
    cases, with_stream = set(), set()
    case = None
    for name in sorted(os.listdir(out)):
        if not name.endswith(".out"):
            continue
        with open(os.path.join(out, name), errors="replace") as f:
            for raw in f:
                ln = raw.rstrip("\n")
                m = CASE.match(ln)
                if m:
                    case = m.group(1)
                    cases.add(case)
                    continue
                m = FIELD.match(ln)
                if m:
                    fields[m.group(1)] = fields.get(m.group(1), 0) + 1
                    if int(m.group(2), 0) != 0:
                        nonzero[m.group(1)] = nonzero.get(m.group(1), 0) + 1
                    if m.group(1).endswith("ctrl_stream_base"):
                        with_stream.add(case)
                    continue
                if LABEL.match(ln) and ln != "DONE":
                    labels[ln] = labels.get(ln, 0) + 1
    with open(summary, "w") as f:
        json.dump(
            {
                "group": group,
                "cases": len(cases),
                "cases_with_a_stream": len(with_stream),
                "job_fields": dict(sorted(fields.items())),
                "job_fields_not_zero": dict(sorted(nonzero.items())),
                "blocks": dict(sorted(labels.items(), key=lambda kv: -kv[1])),
            },
            f,
            indent=1,
        )
        f.write("\n")
    print(f"{group}: {len(with_stream)} of {len(cases)} cases printed a stream, "
          f"{fields.get('vdm_ctrl_stream_base', 0)} render and {fields.get('cdm_ctrl_stream_base', 0)} compute commands", flush=True)


if __name__ == "__main__":
    main(*sys.argv[1:4])
