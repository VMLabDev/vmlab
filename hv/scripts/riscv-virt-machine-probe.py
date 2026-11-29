#!/usr/bin/env python3
"""Record what QEMU's riscv64 `virt` machine puts in place before its first
instruction (phase 3b, DESIGN.md V1, V3 and O4, card C7).

For each size of RAM and each count of harts, QEMU 11 starts under qtest
with the CPU of M2 stopped (`-S`, the CPU properties do not apply under `accel=qtest`), vmlab's firmware argv (OpenSBI by `-bios`, EDK2 in the two flash
banks) and no instruction runs. The script reads, through qtest:

- the reset ROM at 0x1000: its words, the address of the device tree that
  it hands OpenSBI in `a1`, and the `fw_dynamic_info` record that it hands
  in `a2`,
- the device tree at that address, as bytes,
- the fw_cfg device over MMIO: its signature, its numeric items and its
  file directory with every file's bytes.

`-machine dumpdtb=` gives the same tree from the command line; the script
keeps the tree that is in RAM, which is the one the firmware reads.

This is black-box observation of a running program (L10): no QEMU source is
read. The output is `docs/hwref/riscv-virt-machine.json`.
"""

import argparse
import base64
import datetime
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROM = 0x1000
ROM_WORDS = 32
FW_CFG = 0x1010_0000
CPU = (
    "rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,"
    "sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off"
)


class Qtest:
    def __init__(self, argv):
        self.process = subprocess.Popen(
            argv,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            text=True,
        )

    def command(self, line):
        self.process.stdin.write(line + "\n")
        self.process.stdin.flush()
        while True:
            answer = self.process.stdout.readline()
            if not answer:
                raise RuntimeError(f"QEMU closed qtest at {line!r}")
            if answer.startswith(("IRQ", "[")):
                continue
            if not answer.startswith("OK"):
                raise RuntimeError(f"{line!r}: {answer.strip()}")
            return answer.split()[1:]

    def read(self, address, size):
        out = bytearray()
        while size:
            n = min(size, 4096)
            (value,) = self.command(f"read {address:#x} {n}")
            out += bytes.fromhex(value[2:])
            address += n
            size -= n
        return bytes(out)

    def u64(self, address):
        return int.from_bytes(self.read(address, 8), "little")

    def close(self):
        # A stopped machine outlives the end of its qtest stream.
        self.process.stdin.close()
        self.process.terminate()
        self.process.wait(timeout=10)


def fw_cfg_select(q, key):
    # The selector is a big-endian 16-bit register: qtest writes the guest's
    # little-endian bytes.
    q.command(f"writew {FW_CFG + 8:#x} {int.from_bytes(key.to_bytes(2, 'big'), 'little'):#x}")


def fw_cfg_bytes(q, key, size):
    fw_cfg_select(q, key)
    # The data register reads up to 8 bytes of the stream at once, in
    # stream order.
    out = bytearray()
    while len(out) < size:
        n = min(8, size - len(out))
        n = 1 << (n.bit_length() - 1)
        (value,) = q.command(f"read {FW_CFG:#x} {n}")
        out += bytes.fromhex(value[2:])
    return bytes(out)


def fw_cfg(q):
    signature = fw_cfg_bytes(q, 0x0000, 4)
    ident = int.from_bytes(fw_cfg_bytes(q, 0x0001, 4), "little")
    numeric = {}
    for key, size in [(0x02, 16), (0x05, 2), (0x0E, 4), (0x0F, 2), (0x19, 4)]:
        numeric[f"{key:#06x}"] = fw_cfg_bytes(q, key, size).hex()
    count = int.from_bytes(fw_cfg_bytes(q, 0x0019, 4), "big")
    directory = fw_cfg_bytes(q, 0x0019, 4 + 64 * count)[4:]
    files = []
    for i in range(count):
        entry = directory[64 * i : 64 * (i + 1)]
        size = int.from_bytes(entry[0:4], "big")
        select = int.from_bytes(entry[4:6], "big")
        name = entry[8:].split(b"\0")[0].decode()
        data = fw_cfg_bytes(q, select, size) if size <= 65536 else b""
        files.append(
            {
                "name": name,
                "select": f"{select:#06x}",
                "size": size,
                "data": base64.b64encode(data).decode(),
            }
        )
    return {
        "signature": signature.decode(errors="replace"),
        "id": ident,
        "numeric": numeric,
        "files": files,
    }


def probe(qemu, bios, code, vars_, memory, harts, work):
    vars_copy = work / f"vars-{memory}-{harts}.fd"
    shutil.copyfile(vars_, vars_copy)
    argv = [
        qemu,
        "-machine", "virt,acpi=off",
        "-accel", "tcg",
        "-S",
        "-qtest", "stdio",
        "-cpu", CPU,
        "-m", str(memory),
        "-smp", str(harts),
        "-bios", str(bios),
        "-drive", f"if=pflash,format=raw,unit=0,file={code},readonly=on",
        "-drive", f"if=pflash,format=raw,unit=1,file={vars_copy}",
        "-display", "none",
        "-nodefaults",
    ]
    q = Qtest(argv)
    try:
        rom = [int.from_bytes(q.read(ROM + 4 * i, 4), "little") for i in range(ROM_WORDS)]
        # The data words after the code: QEMU's ROM loads them PC-relative.
        # The script finds the tree by its magic among the 64-bit words.
        words = [q.u64(ROM + 8 * i) for i in range(ROM_WORDS)]
        dtb_at = next(
            w for w in words if 0x8000_0000 <= w and q.read(w, 4) == b"\xd0\x0d\xfe\xed"
        )
        dtb_size = int.from_bytes(q.read(dtb_at + 4, 4), "big")
        dtb = q.read(dtb_at, dtb_size)
        # The record is in the ROM after the code: found by its magic
        # ("OSBI"), at an 8-byte boundary.
        page = q.read(ROM, 0x200)
        info_at = ROM + next(
            at
            for at in range(0, len(page) - 8, 8)
            if int.from_bytes(page[at : at + 8], "little") == 0x4942534F
        )
        info = [q.u64(info_at + 8 * i) for i in range(5)]
        record = {
            "memory_mib": memory,
            "harts": harts,
            "rom_words": [f"{w:#010x}" for w in rom],
            "dtb_address": f"{dtb_at:#x}",
            "dtb_size": dtb_size,
            "dtb": base64.b64encode(dtb).decode(),
            "fw_dynamic_info_address": f"{info_at:#x}",
            "fw_dynamic_info": {
                "magic": f"{info[0]:#x}",
                "version": info[1],
                "next_addr": f"{info[2]:#x}",
                "next_mode": info[3],
                "options": info[4],
            },
            "fw_cfg": fw_cfg(q),
        }
    finally:
        q.close()
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--qemu", default="qemu-system-riscv64")
    parser.add_argument(
        "--bios", default="/usr/share/qemu/opensbi-riscv64-generic-fw_dynamic.bin"
    )
    parser.add_argument("--code", default="/usr/share/edk2/riscv64/RISCV_VIRT_CODE.fd")
    parser.add_argument("--vars", default="/usr/share/edk2/riscv64/RISCV_VIRT_VARS.fd")
    parser.add_argument("--out", default="docs/hwref/riscv-virt-machine.json")
    args = parser.parse_args()
    version = subprocess.run(
        [args.qemu, "--version"], capture_output=True, text=True, check=True
    ).stdout.splitlines()[0]
    runs = []
    with tempfile.TemporaryDirectory() as work:
        for memory, harts in [(64, 1), (1024, 1), (2048, 1), (2048, 2), (3072, 1), (4096, 1), (8192, 2)]:
            runs.append(probe(args.qemu, args.bios, args.code, args.vars, memory, harts, Path(work)))
    out = {
        "qemu": version,
        "recorded": datetime.date.today().isoformat(),
        "cpu": CPU,
        "runs": runs,
    }
    Path(args.out).write_text(json.dumps(out, indent=1) + "\n")
    for run in runs:
        print(
            run["memory_mib"], run["harts"], run["dtb_address"], run["dtb_size"],
            run["fw_dynamic_info"], [f["name"] for f in run["fw_cfg"]["files"]],
        )


if __name__ == "__main__":
    main()
