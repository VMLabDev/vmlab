#!/usr/bin/env python3
"""The hwref diff of a booted riscv64 template (phase 3b DESIGN.md O4, card
C10): boot the template on QEMU and on vmlab-hv, ask each guest how it sees
the machine, and compare the answers after the approved differences.

Both backends run the machine of the bench (`bench/backends.py`): the `virt`
machine, 2 GiB, the template's overlay on virtio-blk, the agent on a
virtio-serial port, EDK2 `RISCV_VIRT` and QEMU's OpenSBI (DESIGN.md F5).
QEMU runs the CPU of M2, which is the instruction set of P2, without the
xHCI and the tablet of vmlab's argv: 3b presents no USB (V4), so the two
machines differ only where the design says. vmlab-hv gets the PCI slots
that QEMU gives the two functions (the serial port at 1, the disk at 2).

The guest is asked for its kernel, its PCI functions (`/sys/bus/pci`), its
interrupts, `/proc/cpuinfo`, and the lines of the kernel log about SBI, the
ISA and the timer. Counts and times are taken out. What may differ is
`approved-differences-riscv.json`, each pattern with its reason.

QEMU is the test oracle only. Each run is one process under the memory cap
of the bench, pinned, for one to three minutes.

    python3 scripts/hwref/riscv_boot.py --output /tmp/riscv-boot
    python3 scripts/hwref/riscv_boot.py --output /tmp/riscv-boot --smp 2

`<output>/qemu.json` and `<output>/vmlab-hv.json` hold the answers, and
`<output>/diff.json` what differs. The exit code is 1 when a difference is
not approved, 2 when a boot failed.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import shutil
import socket
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent.parent / "bench"))

import backends  # noqa: E402
import lib  # noqa: E402

# The CPU of the measurement M2: RV64GC with Zba, Zbb and Zbs, Sv48.
CPU = ("rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,"
       "sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off")

PCI = (
    "cd /sys/bus/pci/devices && for d in *; do "
    "echo $d $(cat $d/vendor $d/device $d/subsystem_vendor $d/subsystem_device $d/class) "
    "irq=$(cat $d/irq) driver=$(basename $(readlink $d/driver 2>/dev/null) 2>/dev/null); done"
)

# What the guest is asked, as (key, argv). Each answer is kept as lines.
QUESTIONS = [
    ("kernel", ["uname", "-srm"]),
    ("pci", ["sh", "-c", PCI]),
    ("interrupts", ["cat", "/proc/interrupts"]),
    ("cpuinfo", ["cat", "/proc/cpuinfo"]),
    ("sbi_log", ["sh", "-c",
                 "dmesg | grep -i -E 'sbi|riscv|isa|timer|clint|plic|interrupt-controller|"
                 "hart|mmu|cpu[0-9]'"]),
    ("device_tree", ["sh", "-c",
                     "cd /proc/device-tree && find . -name compatible | sort | "
                     "while read f; do echo $f $(tr '\\0' ' ' < $f); done"]),
]

TIMESTAMP = re.compile(r"^\[\s*\d+\.\d+\]\s*")


def normalize(key: str, lines: list[str]) -> list[str]:
    """The answer without what changes from one boot to the next."""
    out = []
    for line in lines:
        line = TIMESTAMP.sub("", line.rstrip())
        if key == "interrupts":
            # The counts of each CPU column go; the line, the chip, the
            # input, the type and the name stay.
            words = line.split()
            if words and words[0].endswith(":"):
                words = [words[0]] + [w for w in words[1:] if not w.isdigit()]
            line = " ".join(words)
        if key == "cpuinfo" and line.startswith("BogoMIPS"):
            continue
        if key == "sbi_log":
            # A process number, and the ratio that the kernel measures for
            # unaligned accesses at each boot.
            line = re.sub(r"\[\d+\]", "[<pid>]", line)
            line = re.sub(r"access is \d+\.\d+,", "access is <n>,", line)
            line = re.sub(r"\b\d+(\.\d+)? ?(ms|us|ns|MHz|KHz|kHz)\b", "<n> \\2", line)
            line = re.sub(r"0x[0-9a-f]{8,16}", "<address>", line)
            line = re.sub(r"\b[0-9a-f]{16}\b", "<address>", line)
        out.append(line)
    return out


def diff(qemu: dict, ours: dict, approved: dict) -> list[dict]:
    """Every line that one side has and the other has not, with the
    approved pattern that covers it, if one does."""
    found = []
    for key, _ in QUESTIONS:
        left = normalize(key, qemu.get(key, []))
        right = normalize(key, ours.get(key, []))
        patterns = [(re.compile(entry["pattern"]), entry["reason"])
                    for entry in approved.get(key, [])]
        for side, mine, other in (("qemu", left, right), ("vmlab-hv", right, left)):
            rest = list(other)
            for line in mine:
                if line in rest:
                    rest.remove(line)
                    continue
                reason = next((r for p, r in patterns if p.search(line)), None)
                found.append({"key": key, "only": side, "line": line,
                              "approved": reason})
    return found


def quit_qemu(path: str) -> None:
    with socket.socket(socket.AF_UNIX) as stream:
        stream.settimeout(30)
        stream.connect(path)
        reader = stream.makefile("r")
        reader.readline()
        for command in ("qmp_capabilities", "quit"):
            stream.sendall(json.dumps({"execute": command}).encode() + b"\n")
            reader.readline()


def log(message: str) -> None:
    print(time.strftime("[%H:%M:%S]"), message, flush=True)


def boot(kind: str, run: str, template: str, version: str, smp: int, deadline: float,
         hv_bin: str) -> dict:
    """One boot to agent ready, the questions asked, the machine stopped."""
    overlay, code_fd, vars_fd = lib.prepare_run_dir(run, "riscv64", template, version)
    pin = lib.pin_cpus(smp)
    if kind == "qemu":
        real_argv = backends.qemu_vm_argv

        def argv(*positional, **named):
            words = real_argv(*positional, **named)
            for device in ("qemu-xhci", "usb-tablet"):
                at = words.index(device)
                del words[at - 1:at + 1]
            return words

        backends.qemu_vm_argv = argv
        backend = backends.QemuBackend(run, "riscv64", smp, pin, overlay, code_fd, vars_fd,
                                       log, CPU)
    else:
        backend = backends.HvBackend(run, "riscv64", smp, pin, overlay, code_fd, vars_fd,
                                     log, hv_bin)
        with open(backend.machine_path) as f:
            desc = json.load(f)
        desc["console_pci"] = {"bus": 0, "device": 1, "function": 0}
        desc["disks"][0]["pci"] = {"bus": 0, "device": 2, "function": 0}
        with open(backend.machine_path, "w") as f:
            json.dump(desc, f, indent=1)
    result: dict = {"backend": kind}
    session = backend.launch()
    try:
        backend.release_cpus()
        # vmlab-hv names its version in the handshake of `release_cpus`.
        result["version"] = backend.backend_version()
        agent, hello = lib.wait_for_agent(backend.agent_socket(), deadline,
                                          vm_exited=session.exit_code)
        result["boot_to_agent_ready_s"] = round(session.elapsed(), 2)
        result["agent"] = {key: hello.get(key) for key in ("agent_version", "os")}
        log(f"{kind}: agent ready after {result['boot_to_agent_ready_s']} s")
        for key, command in QUESTIONS:
            answer = agent.exec(command, 120)
            result[key] = answer["data"].decode(errors="replace").strip().splitlines()
            if answer["code"]:
                result[key + "_exit"] = answer["code"]
        agent.close()
    except Exception as error:  # the result says what failed
        result["error"] = repr(error)
    finally:
        if kind == "qemu":
            backends.qemu_vm_argv = real_argv
        try:
            if kind == "qemu":
                quit_qemu(backend.qmp_sock)
            else:
                backend.quit()
            session.wait_exit(60)
        except Exception as error:
            result["quit_error"] = repr(error)
        session.kill()
    return result


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--template", default="debian-13")
    parser.add_argument("--smp", type=int, default=1)
    parser.add_argument("--deadline", type=float, default=600)
    parser.add_argument("--hv-bin", default=os.path.join(lib.REPO_DIR, "target/release/vmlab-hv"))
    parser.add_argument("--again", action="store_true",
                        help="compare the answers already in --output, boot nothing")
    parser.add_argument("--approved", type=Path,
                        default=HERE / "approved-differences-riscv.json")
    args = parser.parse_args()
    if str(args.output) in ("", "/"):
        parser.error("--output names a directory for the result")
    args.output.mkdir(parents=True, exist_ok=True)
    version = lib.latest_template("riscv64", args.template)
    results = {}
    for kind in ("qemu", "vmlab-hv"):
        if args.again:
            results[kind] = json.loads((args.output / f"{kind}.json").read_text())
            continue
        # A short run directory: the sockets must fit in a sun_path.
        run = tempfile.mkdtemp(prefix="rb-")
        try:
            result = boot(kind, run, args.template, version, args.smp, args.deadline,
                          args.hv_bin)
            serial = os.path.join(run, "serial.log")
            if os.path.isfile(serial):
                shutil.copyfile(serial, args.output / f"{kind}-serial.log")
        finally:
            if os.path.basename(run).startswith("rb-"):
                shutil.rmtree(run, ignore_errors=True)
        result.update(template=args.template, template_version=version, smp=args.smp)
        (args.output / f"{kind}.json").write_text(json.dumps(result, indent=2) + "\n")
        results[kind] = result
    if any("error" in result for result in results.values()):
        for kind, result in results.items():
            if "error" in result:
                log(f"{kind}: {result['error']}")
        return 2
    approved = json.loads(args.approved.read_text())
    found = diff(results["qemu"], results["vmlab-hv"], approved)
    (args.output / "diff.json").write_text(json.dumps(found, indent=2) + "\n")
    open_ = [entry for entry in found if entry["approved"] is None]
    for entry in found:
        mark = "approved" if entry["approved"] else "NOT APPROVED"
        log(f"{entry['key']}: only {entry['only']}: {entry['line']!r} ({mark})")
    log(f"{len(found)} lines differ, {len(open_)} of them not approved")
    return 1 if open_ else 0


if __name__ == "__main__":
    sys.exit(main())
