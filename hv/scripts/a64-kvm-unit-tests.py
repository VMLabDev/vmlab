#!/usr/bin/env python3
"""kvm-unit-tests for arm64 on QEMU and on vmlab-hv, with the same pass list.

Phase 3d, DESIGN.md O5: the tests of what the lockstep cannot see, the GIC,
the timer and PSCI with more than one CPU. kvm-unit-tests is GPL-2.0. It is
fetched and built here at test time, runs as a guest image, and nothing of
it is committed or read to write the emulator.

Each test of `arm/unittests.cfg` whose name is selected runs twice with the
arguments of that file: on `qemu-system-aarch64 -machine virt -cpu cortex-a53
-accel tcg`, and on `vmlab-hv` with a machine description of a kernel boot.
The serial output of both is reduced to its result lines (`PASS:`, `FAIL:`,
`SKIP:`, `XFAIL:`, `XPASS:`, `SUMMARY:`, `EXIT: STATUS=`). A test passes here
when both lists are the same. The lists themselves are printed, so a subtest
that fails on both sides shows as what it is: QEMU's answer. A test where
the only difference is a subtest that fails on QEMU and passes on vmlab-hv is
named as that and does not fail the run: it is a place where our device
follows its specification and QEMU's does not.

    python3 scripts/a64-kvm-unit-tests.py --work target/kvm-unit-tests \\
        --vmlab-hv ../target/release/vmlab-hv

With `--gicv3` both sides have a GICv3 without an ITS (phase-aarch64-v8x
DESIGN.md V12): QEMU's `gic-version=3,its=off` and a machine description
with `"gic": "v3-noits"`, and the tests are the `gicv3` variants of `gic`,
the timer and PSCI. With `--its` both sides have a GICv3 with its ITS
(DESIGN.md V7, V12): QEMU's `gic-version=3` and `"gic": "v3"`, and the
tests are those of `--gicv3` and the `its` tests. The migration cases run
on vmlab-hv alone and must pass after restoring into a fresh process.
`--max-smp` is the most CPUs of a test (4 by default).

The build needs `aarch64-linux-gnu-gcc`, or clang with ld.lld and the LLVM
binutils, which are then wrapped under the names of the GNU cross tools.
"""

from __future__ import annotations

import argparse
import configparser
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import socket
import subprocess
import sys
import time

REPOSITORY = "https://gitlab.com/kvm-unit-tests/kvm-unit-tests.git"
# The commit that the results of card C10 were taken at.
REVISION = "32f8ad451c5e9c652b1bbb72a8fadca64dab9dc8"
# What the tests read as their environment, as an initial RAM disk. The
# erratum is a defect of old KVM hosts that makes PSCI CPU_ON unsafe to test
# there. No KVM is in play here, so the test runs.
ENVIRONMENT = "ERRATA_6c7a5dce22b3=y\n"
# The tests of card C10: selftest, gic (the GICv2 of `virt`), timer, psci.
SELECTED = re.compile(r"^(selftest-.*|gicv2-.*|timer|psci)$")
# The tests of V12 on a GICv3 without an ITS.
SELECTED_GICV3 = re.compile(r"^(gicv3-.*|timer|psci)$")
# The tests of V12 on a GICv3 with its ITS.
SELECTED_ITS = re.compile(r"^(gicv3-.*|timer|psci|its-introspection|its-trigger)$")
ITS_MIGRATION = {"its-migration", "its-pending-migration", "its-migrate-unmapped-collection"}
MIGRATION_PROMPT = b"Now migrate the VM, then press a key to continue..."
MAX_SMP = 4
RESULT = re.compile(r"^(PASS|FAIL|SKIP|XFAIL|XPASS|SUMMARY|EXIT: STATUS)\b")
# The tools of the GNU cross toolchain, and what LLVM calls them.
LLVM_TOOLS = {
    "ld": "ld.lld",
    "objcopy": "llvm-objcopy",
    "objdump": "llvm-objdump",
    "ar": "llvm-ar",
    "nm": "llvm-nm",
    "readelf": "llvm-readelf",
    "strip": "llvm-strip",
}
PREFIX = "aarch64-linux-gnu-"


def run(argv: list[str], **kwargs) -> subprocess.CompletedProcess:
    print("+", " ".join(shlex.quote(str(arg)) for arg in argv), flush=True)
    return subprocess.run(argv, check=True, **kwargs)


def checked_dir(path: Path) -> Path:
    """Refuse the paths that a recursive delete must never get."""
    resolved = path.resolve()
    if str(resolved) in ("", "/") or resolved == Path.home().resolve():
        raise SystemExit(f"refusing to work in {resolved}")
    return resolved


def toolchain(work: Path) -> tuple[str, dict[str, str]]:
    """The cross prefix for `configure`, and the environment of the build."""
    if shutil.which(PREFIX + "gcc"):
        return PREFIX, dict(os.environ)
    missing = [tool for tool in ["clang", *LLVM_TOOLS.values()] if not shutil.which(tool)]
    if missing:
        raise SystemExit(f"no {PREFIX}gcc, and no {', '.join(missing)} to stand in for it")
    tools = work / "cross"
    tools.mkdir(parents=True, exist_ok=True)
    wrappers = {name: f'exec {tool} "$@"' for name, tool in LLVM_TOOLS.items()}
    # The Makefiles ask the compiler for its library with GCC's option.
    wrappers["gcc"] = (
        'for arg in "$@"; do\n'
        '  if [ "$arg" = -print-libgcc-file-name ]; then exit 0; fi\n'
        "done\n"
        "exec clang --target=aarch64-linux-gnu -Wno-unknown-warning-option "
        '-Wno-unused-command-line-argument "$@"'
    )
    for name, body in wrappers.items():
        path = tools / (PREFIX + name)
        path.write_text(f"#!/bin/sh\nset -eu\n{body}\n")
        path.chmod(0o755)
    env = dict(os.environ)
    env["PATH"] = f"{tools}{os.pathsep}{env['PATH']}"
    return PREFIX, env


def build(work: Path, revision: str) -> tuple[Path, str]:
    """Fetch and build kvm-unit-tests: its directory and its commit."""
    source = work / "kvm-unit-tests"
    if not (source / ".git").is_dir():
        run(["git", "clone", "--quiet", REPOSITORY, str(source)])
    run(["git", "-C", str(source), "fetch", "--quiet", "origin"])
    run(["git", "-C", str(source), "checkout", "--quiet", "--detach", revision])
    commit = subprocess.run(
        ["git", "-C", str(source), "rev-parse", "HEAD"],
        check=True,
        capture_output=True,
        text=True,
    ).stdout.strip()
    stamp = source / ".vmlab-built"
    if stamp.is_file() and stamp.read_text() == commit:
        return source, commit
    prefix, env = toolchain(work)
    run(
        ["./configure", "--arch=arm64", f"--cross-prefix={prefix}", "--processor=cortex-a53"],
        cwd=source,
        env=env,
    )
    log = work / "build.log"
    with log.open("w") as output:
        done = subprocess.run(
            ["make", "-j8"], cwd=source, env=env, stdout=output, stderr=subprocess.STDOUT
        )
    if done.returncode != 0:
        errors = [line for line in log.read_text().splitlines() if "rror" in line]
        raise SystemExit(f"the build failed, see {log}:\n" + "\n".join(errors[:12])[:3000])
    stamp.write_text(commit)
    return source, commit


class Test:
    def __init__(self, name: str, section: configparser.SectionProxy):
        self.name = name
        self.migrate = name in ITS_MIGRATION
        self.file = section["file"]
        smp = section.get("smp", "1").replace("$MAX_SMP", str(MAX_SMP))
        # `$(($MAX_SMP>4?4:$MAX_SMP))` and its kin: the largest count here.
        numbers = [int(number) for number in re.findall(r"\d+", smp)]
        self.smp = min(max(numbers or [1]), MAX_SMP)
        # The arguments of QEMU were `extra_params`, and are `qemu_params`
        # with the arguments of the test in `test_args`.
        params = section.get("qemu_params", "") + " " + section.get("extra_params", "")
        extra = shlex.split(params.replace("$MAX_SMP", str(MAX_SMP)))
        self.memory = 256
        self.append = " ".join(shlex.split(section.get("test_args", "")))
        self.machine = ""
        self.cpu = ""
        at = 0
        while at < len(extra):
            option, value = extra[at], extra[at + 1] if at + 1 < len(extra) else ""
            if option == "-m":
                self.memory = int(value.rstrip("M"))
            elif option == "-append":
                self.append = value
            elif option == "-machine":
                self.machine = value
            elif option == "-smp":
                self.smp = min(int(value), MAX_SMP)
            elif option == "-cpu":
                self.cpu = value
            else:
                raise SystemExit(f"{name}: no way to give `{option}` to vmlab-hv")
            at += 2
        self.timeout = int(re.sub(r"\D", "", section.get("timeout", "90")) or 90)


def tests(source: Path, only: list[str], gicv3: bool, its: bool) -> list[Test]:
    parser = configparser.ConfigParser(interpolation=None, strict=False)
    parser.read(source / "arm" / "unittests.cfg")
    found = []
    for name in parser.sections():
        section = parser[name]
        if section.get("arch", "arm64") != "arm64":
            continue
        selected = SELECTED_ITS if its else SELECTED_GICV3 if gicv3 else SELECTED
        if (name in only) if only else (selected.match(name) or (its and name in ITS_MIGRATION)):
            found.append(Test(name, section))
    return found


def results(output: str) -> list[str]:
    lines = []
    for line in output.replace("\r", "").splitlines():
        line = line.strip()
        if RESULT.match(line):
            lines.append(line)
    return lines


def verdicts(lines: list[str]) -> dict[str, str]:
    """The verdict of each subtest, by its name."""
    found = {}
    for line in lines:
        verdict, _, name = line.partition(": ")
        if verdict in ("PASS", "FAIL", "SKIP", "XFAIL", "XPASS"):
            found[name] = verdict
    return found


def only_better(qemu: list[str], ours: list[str]) -> bool:
    """Whether the lists differ only where QEMU fails and vmlab-hv passes."""
    theirs, mine = verdicts(qemu), verdicts(ours)
    if theirs.keys() != mine.keys() or not theirs:
        return False
    differing = [name for name in theirs if theirs[name] != mine[name]]
    return bool(differing) and all(
        theirs[name] == "FAIL" and mine[name] == "PASS" for name in differing
    )


def gic_version_3(test: Test, gicv3: bool) -> bool:
    return gicv3 or "gic-version=3" in test.machine


def on_qemu(
    qemu: str, source: Path, test: Test, timeout: int, environment: Path, gicv3: bool, its: bool
) -> str:
    options = [option for option in test.machine.split(",") if option]
    if gic_version_3(test, gicv3 or its):
        options = [o for o in options if not o.startswith(("gic-version=", "its="))]
        options += ["gic-version=3"] + ([] if its else ["its=off"])
    machine = ",".join(["virt", *options])
    argv = [
        qemu, "-nodefaults", "-machine", machine, "-cpu", "cortex-a53", "-accel", "tcg",
        "-display", "none", "-monitor", "none", "-serial", "stdio",
        "-smp", str(test.smp), "-m", str(test.memory),
        "-kernel", str(source / "arm" / test.file), "-append", test.append,
        "-initrd", str(environment),
    ]  # fmt: skip
    try:
        done = subprocess.run(argv, capture_output=True, timeout=timeout, stdin=subprocess.DEVNULL)
        return done.stdout.decode("latin1")
    except subprocess.TimeoutExpired as expired:
        return (expired.stdout or b"").decode("latin1") + "\nEXIT: STATUS=timeout\n"


def on_vmlab_hv(
    binary: Path,
    source: Path,
    test: Test,
    timeout: int,
    scratch: Path,
    environment: Path,
    gicv3: bool,
    its: bool,
) -> str:
    scratch = checked_dir(scratch)
    if scratch.exists():
        shutil.rmtree(scratch)
    scratch.mkdir(parents=True)
    serial = scratch / "serial.log"
    description = {
        "name": test.name, "arch": "aarch64", "accel": "tcg", "machine": "virt",
        "vcpus": test.smp, "memory_mib": test.memory,
        "boot": {
            "kind": "kernel", "kernel": str(source / "arm" / test.file),
            "initrd": str(environment), "cmdline": test.append,
        },
        "disks": [], "nics": [], "ports": [], "serial_log": str(serial),
    }  # fmt: skip
    if test.migrate:
        disk = scratch / "state.qcow2"
        run(["qemu-img", "create", "-q", "-f", "qcow2", str(disk), "16M"])
        description["disks"] = [
            {"id": "state", "path": str(disk), "format": "qcow2", "read_only": False, "vmstate": True},
        ]
        description["ports"] = [
            {"transport": "com1", "name": "console", "socket": str(scratch / "uart.sock")},
        ]
        description["gic"] = "v3"
    elif gic_version_3(test, gicv3 or its):
        description["gic"] = "v3" if its else "v3-noits"
    machine = scratch / "machine.json"
    machine.write_text(json.dumps(description))
    argv = [str(binary), "--machine", str(machine), "--control", str(scratch / "c.sock")]
    if test.migrate:
        return migrate_vmlab_hv(argv, scratch, timeout)
    process = subprocess.Popen(
        argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE
    )
    timed_out = False
    try:
        _, errors = process.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        timed_out = True
        process.terminate()
        try:
            _, errors = process.communicate(timeout=10)
        except subprocess.TimeoutExpired:
            process.kill()
            _, errors = process.communicate()
    output = serial.read_bytes().decode("latin1") if serial.is_file() else ""
    if timed_out:
        output += "\nEXIT: STATUS=timeout\n"
    elif process.returncode != 0:
        tail = errors.decode("latin1")[-600:]
        output += f"\nEXIT: STATUS=vmlab-hv exit {process.returncode}\n"
        print(f"  vmlab-hv said: {tail}")
    return output


@contextmanager
def connect(path: Path, process: subprocess.Popen, deadline: float):
    with socket.socket(socket.AF_UNIX) as connection:
        while process.poll() is None and time.monotonic() < deadline:
            connection.settimeout(max(0.001, deadline - time.monotonic()))
            try:
                connection.connect(str(path))
            except (FileNotFoundError, ConnectionRefusedError):
                time.sleep(0.02)
            else:
                yield connection
                return
        raise RuntimeError(f"vmlab-hv did not serve {path.name}")


def control_call(stream, command: str, **fields):
    request = {"type": "request", "id": 1, "command": {"command": command, **fields}}
    stream.write(json.dumps(request).encode() + b"\n")
    while True:
        reply = json.loads(stream.readline())
        if reply.get("type") == "reply" and reply.get("id") == 1:
            if reply.get("outcome") != "ok":
                raise RuntimeError(f"{command}: {reply}")
            return


def migrate_vmlab_hv(argv: list[str], scratch: Path, timeout: int) -> str:
    """At the guest prompt, close the source before opening the same disk in a new VMM."""
    serial = scratch / "serial.log"
    deadline = time.monotonic() + timeout
    try:
        for restoring in (False, True):
            phase = "restore" if restoring else "source"
            with (scratch / f"{phase}.log").open("wb") as log, subprocess.Popen(
                [*argv, "--paused"], stdin=subprocess.DEVNULL, stdout=log, stderr=log
            ) as process:
                try:
                    with connect(scratch / "c.sock", process, deadline) as control, \
                        control.makefile("rwb", buffering=0) as stream:
                        stream.write(b'{"type":"hello","proto_version":1}\n')
                        if json.loads(stream.readline()).get("type") != "hello":
                            raise RuntimeError("vmlab-hv control handshake failed")
                        if restoring:
                            control_call(stream, "snapshot_load", name="migration")
                            with connect(scratch / "uart.sock", process, deadline) as uart:
                                uart.sendall(b"\n")
                                control_call(stream, "resume")
                                status = process.wait(timeout=max(0, deadline - time.monotonic()))
                        else:
                            control_call(stream, "resume")
                            while process.poll() is None and time.monotonic() < deadline:
                                if serial.is_file() and MIGRATION_PROMPT in serial.read_bytes():
                                    break
                                time.sleep(0.02)
                            else:
                                raise RuntimeError("guest did not request migration")
                            control_call(stream, "pause")
                            control_call(stream, "snapshot_save", name="migration")
                            control_call(stream, "quit")
                            status = process.wait(timeout=max(0, deadline - time.monotonic()))
                        if status:
                            raise RuntimeError(f"{phase} vmlab-hv exited {status}")
                        if not restoring:
                            # A clean exit can leave the bound socket files behind.
                            for name in ("c.sock", "uart.sock"):
                                (scratch / name).unlink(missing_ok=True)
                finally:
                    if process.poll() is None:
                        process.kill()
    except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
        print(f"  migration failed: {error}")
        print((scratch / f"{phase}.log").read_text(errors="replace")[-2000:])
        output = serial.read_bytes().decode("latin1") if serial.is_file() else ""
        return output + "\nEXIT: STATUS=migration failed\n"
    return serial.read_bytes().decode("latin1")


def main() -> int:
    global MAX_SMP
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--work", type=Path, required=True, help="where the tests are built")
    parser.add_argument("--vmlab-hv", type=Path, required=True, help="the vmlab-hv binary")
    parser.add_argument("--qemu", default="qemu-system-aarch64")
    parser.add_argument("--revision", default=REVISION)
    parser.add_argument("--timeout", type=int, default=120, help="seconds for one run")
    parser.add_argument("--gicv3", action="store_true", help="a GICv3 without an ITS (V12)")
    parser.add_argument("--its", action="store_true", help="a GICv3 with its ITS (V7, V12)")
    parser.add_argument("--max-smp", type=int, default=MAX_SMP, help="the most CPUs of a test")
    parser.add_argument("only", nargs="*", help="the tests to run (default: those of card C10)")
    arguments = parser.parse_args()
    MAX_SMP = arguments.max_smp
    work = checked_dir(arguments.work)
    work.mkdir(parents=True, exist_ok=True)
    source, commit = build(work, arguments.revision)
    print(f"kvm-unit-tests at {commit}")
    selected = tests(source, arguments.only, arguments.gicv3, arguments.its)
    if not selected:
        raise SystemExit("no test selected")
    environment = work / "environment"
    environment.write_text(ENVIRONMENT)
    migration_environment = work / "migration-environment"
    # The upstream test skips the unmapped collection case unless the fix
    # is advertised. Assert that behavior in the emulator.
    migration_environment.write_text(ENVIRONMENT + "ERRATA_8c58be34494b=y\n")
    different = 0
    passes_more = 0
    migrations = 0
    migration_failures = 0
    for test in selected:
        timeout = max(arguments.timeout, test.timeout)
        if test.migrate:
            output = on_vmlab_hv(
                arguments.vmlab_hv, source, test, timeout, work / test.name,
                migration_environment, arguments.gicv3, arguments.its,
            )
            lines = results(output)
            passed = (
                output.count(MIGRATION_PROMPT.decode()) == 1
                and "Migration complete" in output
                and any(line.startswith("PASS:") for line in lines)
                and not any(line.startswith(("FAIL:", "SKIP:", "XFAIL:", "XPASS:")) for line in lines)
                and lines[-1] == "EXIT: STATUS=1"
            )
            migrations += 1
            migration_failures += not passed
            print(f"{'PASS' if passed else 'FAIL'}: {test.name} (smp {test.smp}, vmlab-hv migration)")
            for line in lines:
                print(f"    {line}")
            if not passed:
                print(f"    serial tail: {output[-600:].strip()}")
            continue
        started = time.time()
        qemu = results(
            on_qemu(
                arguments.qemu, source, test, timeout, environment, arguments.gicv3, arguments.its
            )
        )
        between = time.time()
        ours_output = on_vmlab_hv(
            arguments.vmlab_hv,
            source,
            test,
            timeout,
            work / "run",
            environment,
            arguments.gicv3,
            arguments.its,
        )
        ours = results(ours_output)
        same = qemu == ours and bool(qemu)
        better = not same and only_better(qemu, ours)
        different += not same and not better
        passes_more += better
        print(
            f"{'same' if same else 'PASSES MORE' if better else 'DIFFERENT'}: {test.name} (smp {test.smp}, {test.memory} MiB, "
            f"`{test.append}`): {len(qemu)} result lines on QEMU in {between - started:.1f} s, "
            f"{len(ours)} on vmlab-hv in {time.time() - between:.1f} s",
            flush=True,
        )
        if same:
            for line in qemu:
                print(f"    {line}")
        else:
            for line in sorted(set(qemu) - set(ours)):
                print(f"    QEMU only:     {line}")
            for line in sorted(set(ours) - set(qemu)):
                print(f"    vmlab-hv only: {line}")
            if not ours:
                print("    vmlab-hv wrote: " + ours_output[-400:].replace("\n", " | "))
    compared = len(selected) - migrations
    if compared:
        print(
            f"{compared} tests: {compared - different - passes_more} give the same results "
            f"as on QEMU, {passes_more} pass subtests that fail on QEMU, {different} differ otherwise"
        )
    if migrations:
        print(f"{migrations} migration tests: {migrations - migration_failures} passed, {migration_failures} failed")
    return 1 if different or migration_failures else 0


if __name__ == "__main__":
    sys.exit(main())
