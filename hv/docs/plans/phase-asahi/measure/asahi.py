#!/usr/bin/env python3
"""Count what the open guest software of an Apple M1 touches.

Usage:
  asahi.py sysregs DIR [--skip PART]...   the distinct SYS_IMP_APL_ register
                                          names in the C and assembly files
                                          under DIR, and the files that use the
                                          Apple instruction words
  asahi.py adt     DIR                    the Apple device tree paths and
                                          property names that m1n1 reads, by
                                          file (DIR is the src directory)
  asahi.py dts     FILE.dts[i]...         the nodes of device tree sources:
                                          name, first compatible, and whether
                                          the node has an IOMMU, a mailbox or a
                                          power domain. Then the counts
  asahi.py dump    FILE.md                the rows of the vendor register table
                                          of the Asahi documentation page
                                          "System Register Dumps"

Only the Python standard library. Every input is data: nothing in it is run,
and nothing of it is copied into the repo. DESIGN.md names the versions that
were read. The tool reads text with regular expressions. It does not compile C
and it does not run the C preprocessor over a device tree source.
"""

import os
import re
import sys

SOURCE_SUFFIXES = (".c", ".S", ".h", ".rs")
APL_NAME = re.compile(r"\bSYS_IMP_APL_\w+")
# The Apple instruction words are in the range 0x0020xxxx (the Asahi page
# "Apple Proprietary Instructions"). A source uses one as a literal word.
APL_WORD = re.compile(r"\b0x0020[01][0-9a-fA-F]{3}\b")
ADT_PATH = re.compile(r'adt_path_offset(?:_trace)?\(\s*\w+,\s*"([^"]+)"')
ADT_PROP = re.compile(
    r"(?:adt_getprop|ADT_GETPROP|ADT_GETPROP_ARRAY|adt_getprop_copy|"
    r'adt_get_reg|adt_get_property)\([^;]*?"([^"]+)"',
    re.S,
)
DTS_NODE = re.compile(r"\n(\t+)(?:(\w+): )?([\w,-]+)@([0-9a-f,]+) \{")
DUMP_ROW = re.compile(r"\| (.+?) \| (s3_(\d)_c15_c\d+_\d) \| (RW|RO|WO) \|")


def read(path):
    with open(path, encoding="utf-8", errors="replace") as handle:
        return handle.read()


def sources(root, skip):
    for folder, _, names in sorted(os.walk(root)):
        relative = os.path.relpath(folder, root)
        if any(part in relative.split(os.sep) for part in skip):
            continue
        for name in sorted(names):
            if name.endswith(SOURCE_SUFFIXES):
                yield os.path.join(folder, name)


def sysregs(root, skip):
    defined, used, words = set(), {}, []
    for path in sources(root, skip):
        text = read(path)
        relative = os.path.relpath(path, root)
        if APL_WORD.search(text) and not relative.endswith(".h"):
            words.append(relative)
        for line in text.splitlines():
            names = APL_NAME.findall(line)
            if line.lstrip().startswith("#define") and names:
                defined.add(names[0])
                names = names[1:]
            if relative.endswith(".h"):
                continue
            for name in names:
                used.setdefault(name, set()).add(relative)
    print(f"defined: {len(defined)}")
    print(f"used in .c, .S and .rs files: {len(used)}")
    for name in sorted(used):
        print(f"  {name}: {' '.join(sorted(used[name]))}")
    print(f"files with an Apple instruction word: {' '.join(words) or 'none'}")


def adt(root):
    paths, total = {}, set()
    for path in sources(root, ()):
        text = read(path)
        relative = os.path.relpath(path, root)
        for found in ADT_PATH.findall(text):
            paths.setdefault(found, set()).add(relative)
        props = sorted(set(ADT_PROP.findall(text)))
        if props:
            total.update(props)
            print(f"{relative}: {' '.join(props)}")
    print(f"distinct property and compatible names: {len(total)}")
    print(f"distinct paths: {len(paths)}")
    for found in sorted(paths):
        print(f"  {found}: {' '.join(sorted(paths[found]))}")


def dts(files):
    nodes, compatibles = 0, {}
    with_iommu = with_mailbox = with_domain = 0
    for path in files:
        text = read(path)
        for match in DTS_NODE.finditer(text):
            body = text[match.end():]
            end = body.find("\n" + match.group(1) + "};")
            body = body[: end if end >= 0 else 0]
            compatible = re.search(r'compatible = "([^"]+)"', body)
            if not compatible:
                continue
            nodes += 1
            first = compatible.group(1)
            compatibles[first] = compatibles.get(first, 0) + 1
            marks = []
            if re.search(r"\biommus = ", body):
                marks.append("iommu")
                with_iommu += 1
            if re.search(r"\bmboxes = ", body):
                marks.append("mailbox")
                with_mailbox += 1
            if re.search(r"\bpower-domains = ", body):
                marks.append("power-domain")
                with_domain += 1
            if 'status = "disabled"' in body:
                marks.append("disabled")
            name = f"{match.group(3)}@{match.group(4)}"
            print(f"{name}  {first}  {' '.join(marks)}")
    print(f"nodes with an address and a compatible: {nodes}")
    print(f"distinct first compatibles: {len(compatibles)}")
    for first in sorted(compatibles):
        print(f"  {compatibles[first]:3}  {first}")
    print(
        f"behind an IOMMU: {with_iommu}, with a mailbox: {with_mailbox}, "
        f"in a power domain: {with_domain}"
    )


def dump(path):
    text = read(path)
    cut = text.find("\n## ", text.find("\n| Name | Register |"))
    table = text if cut < 0 else text[:cut]
    rows = DUMP_ROW.findall(table)
    named = [row for row in rows if not row[0].lower().startswith("unknow")]
    access, by_op1 = {}, {}
    for _, _, op1, kind in rows:
        access[kind] = access.get(kind, 0) + 1
        by_op1[op1] = by_op1.get(op1, 0) + 1
    print(f"rows: {len(rows)}")
    print(f"named: {len(named)}")
    print("access: " + ", ".join(f"{k} {access[k]}" for k in sorted(access)))
    print("by op1: " + ", ".join(f"{k}: {by_op1[k]}" for k in sorted(by_op1)))


def main(argv):
    if len(argv) < 3:
        sys.exit(__doc__)
    command, rest = argv[1], argv[2:]
    if command == "sysregs":
        skip = [rest[i + 1] for i, word in enumerate(rest) if word == "--skip"]
        sysregs(rest[0], skip)
    elif command == "adt":
        adt(rest[0])
    elif command == "dts":
        dts(rest)
    elif command == "dump":
        dump(rest[0])
    else:
        sys.exit(__doc__)


if __name__ == "__main__":
    main(sys.argv)
