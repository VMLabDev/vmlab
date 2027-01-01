"""Shared plumbing for the D2 benchmark suite (bench/README.md).

The suite measures the three D2 workloads (boot to agent ready, sha256 over
256 MiB, `xz -9` over 32 MiB) under QEMU TCG and, once it supports foreign
archs, under `vmlab-hv` with `accel: tcg`. One VM runs at a time, always
inside a `systemd-run --user --scope` memory cap and pinned with `taskset`.

The QEMU argv below is vmlab's own argv for a linux-modern profile VM on the
`virt` machine, as captured in
`.scratch/plans/phase-3-tcg/notes/03-architecture-baseline.md` (scratch driver
`target/p3-research/g3/bench.py`). Do not drift it without re-baselining.
"""

import itertools
import json
import os
import re
import select
import shutil
import socket
import statistics
import struct
import subprocess
import time

BENCH_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_DIR = os.path.dirname(BENCH_DIR)
HISTORY_DIR = os.path.join(BENCH_DIR, "history")
RUN_DIR = os.path.join(BENCH_DIR, "run")

# VMLAB_BENCH_TEMPLATE_ROOT names another root, for a guest made for one
# card (phase-aarch64-v8x K6: `measure/disk16k.py` writes `debian-13-16k`).
TEMPLATE_ROOT = os.environ.get("VMLAB_BENCH_TEMPLATE_ROOT")
DEFAULT_DATA = os.path.expanduser("~/.local/share")
DATA = os.environ.get("XDG_DATA_HOME") or DEFAULT_DATA
GUEST = "/usr/local/lib/vmlab/current/guest"
if not os.path.isdir(GUEST):
    GUEST = os.path.join(DATA, "vmlab/guest")

# What vmlab's firmware::Sources::installed picks on this host (notes/03).
# VMLAB_HV_FIRMWARE_DIR_AARCH64 names another directory of the AAVMF pair,
# as for the virt tests of vmlab-hv (guest/build-firmware.sh aarch64).
AARCH64_FIRMWARE_DIR = os.environ.get(
    "VMLAB_HV_FIRMWARE_DIR_AARCH64",
    os.path.join(GUEST, "firmware/aarch64"),
)
FIRMWARE = {
    "aarch64": (
        os.path.join(AARCH64_FIRMWARE_DIR, "AAVMF_CODE.fd"),
        os.path.join(AARCH64_FIRMWARE_DIR, "AAVMF_VARS.fd"),
    ),
    "riscv64": (
        "/usr/share/edk2/riscv64/RISCV_VIRT_CODE.fd",
        "/usr/share/edk2/riscv64/RISCV_VIRT_VARS.fd",
    ),
}
# The OpenSBI of a riscv64 vmlab-hv run: the one that QEMU's `-bios default`
# loads, so both backends boot the same firmware (3b DESIGN.md F5).
RISCV_SBI = os.environ.get(
    "VMLAB_HV_RISCV_SBI", "/usr/share/qemu/opensbi-riscv64-generic-fw_dynamic.bin"
)
MACHINE_ARG = {"aarch64": "virt", "riscv64": "virt,acpi=off"}

# The safety cap every VM-booting command runs under (wave-4 common brief).
MEMORY_MAX = "24G"


def project_vm_pids(proc_root="/proc"):
    """Count VMs across worktrees, excluding the owner's Android emulator."""
    pids = []
    for pid in os.listdir(proc_root):
        if not pid.isdecimal():
            continue
        try:
            with open(os.path.join(proc_root, pid, "cmdline"), "rb") as f:
                argv = f.read().split(b"\0")
        except FileNotFoundError:
            continue
        if not argv or not argv[0]:
            continue
        executable = os.path.basename(os.fsdecode(argv[0]))
        if executable == "vmlab-hv" or executable.startswith("vmlab-hv-test-") or (
            executable.startswith("qemu-system-") and b"-avd" not in argv
        ):
            pids.append(int(pid))
    return sorted(pids)


def require_vm_slots(count=1):
    """Check the host-wide VM cap immediately before every launch."""
    pids = project_vm_pids()
    limit = int(os.environ.get("VMLAB_HV_TEST_VM_LIMIT", "4"))
    if len(pids) + count > limit:
        raise BenchError(f"need {count} VM slots; running project VM PIDs: {pids}")

# ---------------------------------------------------------------------------
# x86_64 KVM (phase 2, HV-D28): templates, firmware, workloads
# ---------------------------------------------------------------------------

# The firmware binaries the two backends share. vmlab-hv names SeaBIOS
# explicitly; QEMU loads the same file from its own data directory when the
# argv carries no pflash drive (docs/hwref: BIOS vendor SeaBIOS 1.17.0).
SEABIOS = "/usr/share/qemu/bios-256k.bin"
# vmlab's bundled edk2 pair (src/qemu/firmware.rs `bundled_names`, x86_64
# plain pairing) — the highest-priority source on this host.
# VMLAB_BENCH_OVMF_DIR names another directory holding the same two files,
# for a host where the bundle is not installed.
OVMF_DIR = os.environ.get("VMLAB_BENCH_OVMF_DIR") or os.path.join(GUEST, "firmware/x86_64")
OVMF_CODE = os.path.join(OVMF_DIR, "OVMF_CODE_4M.fd")
OVMF_VARS = os.path.join(OVMF_DIR, "OVMF_VARS_4M.fd")
# The iPXE ROM the hv NIC carries (just firmware-ipxe-build). QEMU's NIC
# keeps its own default combo ROM; D16 compares presence and identity, not
# bytes, and neither ROM is on the measured path.
IPXE_ROM = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "target", "ipxe", "virtio-net.rom")

# The x86_64 templates the phase-2 gate runs on (package brief): profile
# shape from vmlab's profiles/shipped.wcl + the template's own template.wcl.
X86_GUESTS = {
    "ubuntu-26.04": {
        "firmware": "seabios",
        "vcpus": 2,
        "memory_mib": 4096,
        "hyperv": False,
    },
    "windows-10": {
        "firmware": "ovmf",
        "vcpus": 4,
        "memory_mib": 8192,
        "hyperv": True,
    },
    "windows-server-2025": {
        "firmware": "ovmf",
        "vcpus": 4,
        "memory_mib": 8192,
        "hyperv": True,
    },
}

# The benchmark network: both backends attach the NIC as a stream-socket
# client of vmlab's switch framing (4-byte big-endian length + one frame).
# The bench serves that socket with bench/netpeer (README §net).
BENCH_NET = {
    "guest_ip": "192.168.50.2",
    "peer_ip": "192.168.50.1",
    "peer_mac": "52:54:00:aa:00:01",
    "guest_mac": "52:54:00:12:34:56",
    # Jumbo frames keep the Python guest tools and the framing peer off the
    # measured ceiling; both backends get the identical host_mtu deviation.
    "mtu": 65520,
    "udp_payload": 65000,
    "port": 5901,
    "g2g_a_ip": "192.168.60.2",
    "g2g_a_mac": "52:54:00:12:34:60",
    "g2g_b_ip": "192.168.60.3",
    "g2g_b_mac": "52:54:00:12:34:61",
}

# Workloads per suite, in report order. x86_64 windows boots to agent ready
# only (package brief); ubuntu carries the full phase-2 set.
TCG_WORKLOADS = ("boot_to_agent_ready", "sha256_256M", "xz_9_32M")
X86_UBUNTU_WORKLOADS = (
    "boot_to_agent_ready",
    "blk_seq_read_mbps",
    "blk_seq_write_mbps",
    "blk_rand_read_4k_iops",
    "blk_rand_write_4k_iops",
    "net_tx_udp_mbps",
    "net_rx_udp_mbps",
    "idle_cpu_pct",
)
X86_WINDOWS_WORKLOADS = ("boot_to_agent_ready",)
# `--suite idle` (card #1197): one VM booted to agent ready, left alone for
# `--idle-settle` seconds, then sampled for IDLE_WINDOW: the host CPU of the
# VM process and KVM's own exit counters summed over its vCPUs, read from
# vmlab-hv's diagnostics report (vm.kvm_stats) and from QEMU's query-stats.
X86_IDLE_WORKLOADS = (
    "boot_to_agent_ready",
    "idle_cpu_pct",
    "idle_exits_per_s",
    "idle_halt_exits_per_s",
    "idle_irq_exits_per_s",
    "idle_hypercalls_per_s",
    "idle_user_exits_per_s",
    "idle_emulations_per_s",
)
# KVM's statistic behind each idle exit workload. `user` exits are those
# KVM hands to the VMM (I/O and MMIO that no in-kernel device takes).
IDLE_EXIT_COUNTERS = {
    "idle_exits_per_s": ("exits",),
    "idle_halt_exits_per_s": ("halt_exits",),
    "idle_irq_exits_per_s": ("irq_exits",),
    "idle_hypercalls_per_s": ("hypercalls",),
    "idle_user_exits_per_s": ("io_exits", "mmio_exits"),
    # Instructions KVM emulates: xAPIC MMIO accesses on a host without APIC
    # virtualization. A Windows guest told to use the Hyper-V APIC MSRs makes
    # few (card #1197: about 2000/s on 4 vCPUs before, under 110/s after).
    "idle_emulations_per_s": ("insn_emulation",),
}
X86_G2G_WORKLOADS = ("net_g2g_a2b_tcp_mbps", "net_g2g_b2a_tcp_mbps")
X86_G2G1500_WORKLOADS = ("net_g2g1500_a2b_tcp_mbps", "net_g2g1500_b2a_tcp_mbps")
X86_G2G_MULTIFLOW_WORKLOADS = (
    "net_g2g1500_multiflow_a2b_tcp_mbps", "net_g2g1500_multiflow_b2a_tcp_mbps",
)
G2G_SUITES = {
    "g2g": {"mtu": 65520, "flows": 1, "vnet": False, "workloads": X86_G2G_WORKLOADS},
    "g2g1500": {"mtu": 1500, "flows": 1, "vnet": True, "workloads": X86_G2G1500_WORKLOADS},
    "g2g-multiflow": {
        "mtu": 1500, "flows": 4, "vnet": True, "workloads": X86_G2G_MULTIFLOW_WORKLOADS,
    },
}

UNIT = {
    "boot_to_agent_ready": "s",
    # Instructions to agent ready divided by that time, in millions a
    # second (card #1142): the speed of an emulated boot, idle time included.
    "boot_mips": "MIPS",
    "sha256_256M": "s",
    "xz_9_32M": "s",
    "blk_seq_read_mbps": "MiB/s",
    "blk_seq_write_mbps": "MiB/s",
    "blk_rand_read_4k_iops": "iops",
    "blk_rand_write_4k_iops": "iops",
    "net_tx_udp_mbps": "Mbit/s",
    "net_rx_udp_mbps": "Mbit/s",
    "net_g2g_a2b_tcp_mbps": "Mbit/s",
    "net_g2g_b2a_tcp_mbps": "Mbit/s",
    **{name: "Mbit/s" for name in X86_G2G1500_WORKLOADS + X86_G2G_MULTIFLOW_WORKLOADS},
    "idle_cpu_pct": "%cpu",
    **{name: "exits/s" for name in IDLE_EXIT_COUNTERS},
}


def workloads(arch, guest="debian-13", suite="full"):
    """The workload list for one run, in report order."""
    if arch != "x86_64":
        return TCG_WORKLOADS
    if suite in G2G_SUITES:
        return G2G_SUITES[suite]["workloads"]
    if suite == "idle":
        return X86_IDLE_WORKLOADS
    return X86_WINDOWS_WORKLOADS if guest.startswith("windows-") else X86_UBUNTU_WORKLOADS


# HV-D28 bars for the x86_64 suite: boot no slower than QEMU (ratio <= 1.00),
# virtio-blk and virtio-net at least 80% of QEMU's throughput. Idle CPU is
# reported against QEMU but gates nothing. TCG arches keep the phase-3 bar
# (>= 1.00x) that bench-report already prints.
D28_BAR = {
    "boot_to_agent_ready": ("<=", 1.00),
    "blk_seq_read_mbps": (">=", 0.80),
    "blk_seq_write_mbps": (">=", 0.80),
    "blk_rand_read_4k_iops": (">=", 0.80),
    "blk_rand_write_4k_iops": (">=", 0.80),
    "net_tx_udp_mbps": (">=", 0.80),
    "net_rx_udp_mbps": (">=", 0.80),
    "net_g2g_a2b_tcp_mbps": (">=", 0.80),
    "net_g2g_b2a_tcp_mbps": (">=", 0.80),
    "idle_cpu_pct": None,
    **{name: None for name in IDLE_EXIT_COUNTERS},
}

# Which way is a regression, for bench-check. Time and idle CPU grow when
# worse. Throughput and boot MIPS shrink when worse.
DIRECTION = {
    name: ("lower" if unit in ("s", "%cpu", "exits/s") else "higher")
    for name, unit in UNIT.items()
}

# The three D2 workloads, in report order (alias for the TCG suites).
WORKLOADS = TCG_WORKLOADS

# Guest-side commands. Fixed inputs, timed host-side; identical to notes/03.
PREP_ARGV = [
    "/bin/sh",
    "-c",
    "dd if=/dev/zero of=/tmp/bench-sha.bin bs=1M count=256 status=none && "
    "yes vmlabbench | head -c 33554432 > /tmp/bench-xz.bin && sync",
]
WORKLOAD_ARGV = {
    "sha256_256M": ["/usr/bin/sha256sum", "/tmp/bench-sha.bin"],
    "xz_9_32M": ["/bin/sh", "-c", "xz -9 -T1 -c /tmp/bench-xz.bin > /tmp/bench.xz"],
}
VERIFY_ARGV = [
    "/bin/sh",
    "-c",
    "xz -dk -c /tmp/bench.xz | cmp - /tmp/bench-xz.bin && echo XZ-OK && "
    "nproc && grep -c processor /proc/cpuinfo",
]

# vmlab guest agent protocol v2 frames (guest/agent-proto): 4-byte magic,
# u32-LE length, kind, u32-LE channel, payload.
AGENT_MAGIC = b"VMLB"
AGENT_PROTO_VERSION = 2

# vmlab-hv control protocol (vmlab-hv-proto): one JSON message per line.
HV_PROTO_VERSION = 1


class BenchError(Exception):
    """A failure that belongs to the suite itself (not a VM measurement)."""


class BackendUnsupported(Exception):
    """The backend cannot run this machine yet; `reason` says why.

    Raised for the `vmlab-hv` backend until phase 3 lands foreign-arch TCG
    support. The runner records the skip and moves on.
    """

    def __init__(self, backend, reason):
        super().__init__(f"{backend} skipped: {reason}")
        self.backend = backend
        self.reason = reason


# ---------------------------------------------------------------------------
# Guest agent client (vmlab.agent.0 on the virtio-serial port)
# ---------------------------------------------------------------------------


def agent_frame(kind, channel, payload):
    return (
        AGENT_MAGIC
        + struct.pack("<I", len(payload))
        + bytes([kind])
        + struct.pack("<I", channel)
        + payload
    )


class ResetMonitor:
    """Observe reset events without sharing a command client's buffered reader."""

    def __init__(self, path, backend, timeout=60):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.buf = b""
        self.generation = 0
        self.backend = backend
        try:
            self.sock.connect(path)
            self.sock.settimeout(timeout)
            if backend == "qemu":
                if "QMP" not in self._message():
                    raise BenchError("reset monitor: QMP greeting is missing")
                self._send({"execute": "qmp_capabilities", "id": 1})
                while True:
                    reply = self._message()
                    self._event(reply)
                    if reply.get("id") == 1:
                        if "error" in reply or "return" not in reply:
                            raise BenchError(f"reset monitor: QMP capabilities failed: {reply}")
                        break
            else:
                self._send({"type": "hello", "proto_version": HV_PROTO_VERSION})
                reply = self._message()
                if reply.get("type") != "hello" or reply.get("proto_version") != HV_PROTO_VERSION:
                    raise BenchError(f"reset monitor: control handshake failed: {reply}")
            self.sock.setblocking(False)
        except BaseException:
            self.sock.close()
            raise

    def _send(self, message):
        self.sock.sendall((json.dumps(message) + "\n").encode())

    def _message(self):
        while b"\n" not in self.buf:
            data = self.sock.recv(65536)
            if not data:
                raise ConnectionError("reset monitor socket closed")
            self.buf += data
        line, self.buf = self.buf.split(b"\n", 1)
        return json.loads(line)

    def _event(self, message):
        reset = (message.get("event") == "RESET" if self.backend == "qemu" else
                 message.get("type") == "event" and message.get("event") == "reset")
        if reset:
            self.generation += 1

    def poll(self):
        while True:
            try:
                self._event(self._message())
            except BlockingIOError:
                return

    def fileno(self):
        return self.sock.fileno()

    def close(self):
        self.sock.close()


class AgentClient:
    """The readiness poller and in-guest exec channel, as vmlab drives them.

    Readiness retries a fresh connection after each failed handshake. The
    port socket can exist before the guest application opens it; both
    backends hold host input until the guest announces PORT_OPEN.
    """

    _channel_ids = itertools.count(1)

    def __init__(self, path, reset_monitor=None):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.buf = b""
        self.channels = {}
        self.reset_monitor = reset_monitor
        if reset_monitor is not None:
            reset_monitor.poll()
        self.reset_generation = reset_monitor.generation if reset_monitor is not None else None

    def _recv_frame(self, timeout):
        self.sock.settimeout(timeout)
        deadline = time.monotonic() + timeout
        while True:
            if self.reset_monitor is not None:
                self.reset_monitor.poll()
                if self.reset_monitor.generation != self.reset_generation:
                    raise ConnectionError("guest reset during agent command")
            i = self.buf.find(AGENT_MAGIC)
            if i < 0:
                self.buf = self.buf[-3:]
            elif i > 0:
                self.buf = self.buf[i:]
            elif len(self.buf) >= 13:
                ln, kind, ch = struct.unpack("<IBI", self.buf[4:13])
                if len(self.buf) >= 13 + ln:
                    payload = self.buf[13 : 13 + ln]
                    self.buf = self.buf[13 + ln :]
                    return kind, ch, payload
            if self.reset_monitor is not None:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise socket.timeout("agent receive timeout")
                ready, _, _ = select.select([self.sock, self.reset_monitor], [], [], remaining)
                if not ready:
                    raise socket.timeout("agent receive timeout")
                if self.reset_monitor in ready:
                    continue
            chunk = self.sock.recv(65536)
            if not chunk:
                raise ConnectionError("agent socket closed")
            self.buf += chunk

    def handshake(self, timeout=3):
        msg = json.dumps(
            {"cmd": "hello", "proto_version": AGENT_PROTO_VERSION, "token": "vmlab-bench"}
        ).encode()
        self.sock.sendall(agent_frame(0, 0, msg))
        kind, ch, payload = self._recv_frame(timeout)
        if kind != 0 or ch != 0:
            raise BenchError(f"unexpected agent frame: kind={kind} channel={ch}")
        return json.loads(payload)

    def exec(self, argv, timeout, idle_timeout=None, stdin_data=None):
        cid = next(self._channel_ids)
        if cid > 0xffffffff:
            raise BenchError("agent channel ID space exhausted")
        self.channels[cid] = {"data": b"", "stderr": b"", "code": None, "eof": False}
        msg = json.dumps({"cmd": "open_exec", "id": cid, "argv": argv}).encode()
        self.sock.sendall(agent_frame(0, 0, msg))
        if stdin_data is not None:
            # Exec stdin rides DATA frames on the channel, closed by `eof`;
            # chunks stay under the agent's initial credit window (the tools
            # this suite copies in are a few tens of KiB).
            for off in range(0, len(stdin_data), 32768):
                self.sock.sendall(agent_frame(1, cid, stdin_data[off : off + 32768]))
            self.sock.sendall(
                agent_frame(0, 0, json.dumps({"cmd": "eof", "id": cid}).encode())
            )
        deadline = time.monotonic() + timeout
        last_data = time.monotonic()
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise TimeoutError(f"exec timeout: {argv[:3]}")
            idle = idle_timeout or timeout
            try:
                kind, ch, payload = self._recv_frame(min(remaining, idle))
            except socket.timeout:
                if time.monotonic() - last_data > idle:
                    raise TimeoutError(f"exec idle: {argv[:3]}") from None
                continue
            last_data = time.monotonic()
            if kind == 0:
                m = json.loads(payload)
                ev = m.get("event")
                if ev in ("window_adjust", "opened") and m.get("id") == cid:
                    continue
                if ev == "eof" and m.get("id") == cid:
                    self.channels[cid]["eof"] = True
                elif ev == "exited" and m.get("id") == cid:
                    self.channels[cid]["code"] = m["code"]
                elif ev == "error":
                    raise BenchError(f"agent error: {m}")
                chan = self.channels[cid]
                if chan["code"] is not None and chan["eof"]:
                    return self.channels.pop(cid)
            elif kind == 1 and ch == cid:
                self.channels[cid]["data"] += payload
            elif kind == 2 and ch == cid:
                self.channels[cid]["stderr"] += payload

    def shutdown(self):
        """Ask the guest for an ACPI powerdown; best effort."""
        try:
            self.sock.sendall(
                agent_frame(
                    0, 0, json.dumps({"cmd": "shutdown", "mode": "powerdown"}).encode()
                )
            )
            self.sock.settimeout(30)
            while True:
                self._recv_frame(30)
        except Exception:
            pass

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass


def wait_for_agent(path, deadline_seconds, vm_exited=None):
    """Dial fresh per attempt, 1 s cadence, like vmlab's readiness poller.

    `vm_exited`, when given, returns the VM's exit code if the process died
    (a crashed VM fails the run immediately instead of running out the
    clock), and None while it lives.
    """
    end = time.monotonic() + deadline_seconds
    while time.monotonic() < end:
        if os.path.exists(path):
            cand = None
            try:
                cand = AgentClient(path)
                hello = cand.handshake(3)
                return cand, hello
            except Exception:
                if cand is not None:
                    cand.close()
        code = vm_exited() if vm_exited else None
        if code is not None:
            raise BenchError(f"VM exited (code {code}) while waiting for the agent")
        time.sleep(1)
    raise TimeoutError(f"agent never answered its handshake on {path}")


# ---------------------------------------------------------------------------
# QMP (QEMU backend)
# ---------------------------------------------------------------------------


def qmp_cont(path, timeout=60):
    """Release the vCPUs: greeting, capabilities, cont (vmlab's sequence)."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    stream = None
    try:
        s.connect(path)
        s.settimeout(timeout)
        stream = s.makefile("rwb")

        def rd():
            line = stream.readline()
            if not line:
                raise BenchError("QMP connection closed before its reply")
            return json.loads(line)

        if "QMP" not in rd():
            raise BenchError("QMP greeting is missing")
        for request_id, command in enumerate(
            ("qmp_capabilities", "cont", "query-status"), start=1
        ):
            request = {"execute": command, "id": request_id}
            stream.write((json.dumps(request) + "\n").encode())
            stream.flush()
            while True:
                reply = rd()
                if reply.get("id") != request_id:
                    continue
                if "error" in reply:
                    raise BenchError(f"QMP {command}: {reply['error']}")
                if "return" not in reply:
                    raise BenchError(f"QMP {command}: reply has no result")
                if command == "query-status" and not reply["return"].get("running"):
                    raise BenchError(f"QMP guest is not running: {reply['return']}")
                break
    finally:
        if stream is not None:
            stream.close()
        s.close()


# ---------------------------------------------------------------------------
# vmlab-hv control client
# ---------------------------------------------------------------------------


KVM_STAT_NAMES = ("exits", "halt_exits", "irq_exits", "hypercalls", "io_exits", "mmio_exits",
                  "insn_emulation")


def sum_vcpu_stats(per_vcpu):
    """Each named KVM statistic summed over a list of {name: value} maps."""
    return {name: sum(int(v.get(name, 0)) for v in per_vcpu) for name in KVM_STAT_NAMES}


def hv_kvm_stats(control_sock, timeout=60):
    """KVM's vCPU statistics of a vmlab-hv VM, summed over its vCPUs: a
    `dump_diagnostics` report on a second control connection, read and
    removed. None when the report carries no statistics."""
    client = HvControlClient(control_sock, timeout)
    try:
        client.request("dump_diagnostics")
        path = client.dumped_path()
    finally:
        client.close()
    try:
        with open(path) as f:
            report = json.load(f)
    finally:
        os.remove(path)
    stats = (report.get("vm") or {}).get("kvm_stats")
    if not stats:
        return None
    return sum_vcpu_stats([v.get("counters") or {} for v in stats["vcpus"]])


def qemu_kvm_stats(qmp_sock, timeout=60):
    """The same statistics of a QEMU VM, from QMP `query-stats`."""
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    try:
        s.connect(qmp_sock)
        s.settimeout(timeout)
        stream = s.makefile("rwb")
        stream.readline()
        reply = None
        for request_id, request in enumerate((
            {"execute": "qmp_capabilities"},
            {"execute": "query-stats", "arguments": {
                "target": "vcpu",
                "providers": [{"provider": "kvm", "names": list(KVM_STAT_NAMES)}]}},
        ), start=1):
            stream.write((json.dumps({**request, "id": request_id}) + "\n").encode())
            stream.flush()
            while True:
                line = stream.readline()
                if not line:
                    raise BenchError("QMP connection closed before its reply")
                reply = json.loads(line)
                if reply.get("id") == request_id:
                    break
            if "error" in reply:
                raise BenchError(f"QMP {request['execute']}: {reply['error']}")
    finally:
        s.close()
    return sum_vcpu_stats([
        {stat["name"]: stat["value"] for stat in vcpu.get("stats", [])}
        for vcpu in reply["return"] if vcpu.get("provider") == "kvm"
    ])


def idle_rates(cpu0, cpu1, stats0, stats1, window):
    """The idle workloads from two samples `window` seconds apart."""
    samples = {"idle_cpu_pct": round((cpu1 - cpu0) / window * 100, 2)}
    if stats0 is not None and stats1 is not None:
        for name, counters in IDLE_EXIT_COUNTERS.items():
            delta = sum(stats1[c] - stats0[c] for c in counters)
            samples[name] = round(delta / window, 1)
    return samples


class HvControlClient:
    """The vmlab-hv control socket: handshake, then one command per request.

    The protocol is client-speaks-first (vmlab-hv-proto server.rs): the
    client's `hello` is answered by the server's `hello` carrying its
    version and capabilities.
    """

    def __init__(self, path, timeout=60):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.sock.settimeout(timeout)
        self.f = self.sock.makefile("rwb")
        self.f.write(
            (json.dumps({"type": "hello", "proto_version": HV_PROTO_VERSION}) + "\n").encode()
        )
        self.f.flush()
        greeting = self._read()
        if greeting.get("type") == "error":
            raise BenchError(f"control handshake rejected: {greeting}")
        if greeting.get("type") != "hello":
            raise BenchError(f"unexpected control greeting: {greeting}")
        if greeting.get("proto_version") != HV_PROTO_VERSION:
            raise BenchError(f"control version mismatch: {greeting}")
        self.hv_version = greeting.get("hv_version", "?")
        self.next_id = 1

    def _read(self):
        line = self.f.readline()
        if not line:
            raise ConnectionError("control socket closed")
        return json.loads(line.decode())

    def request(self, command, **kwargs):
        # The Command enum carries its own serde tag, so it nests:
        # {"command": {"command": "status"}} (proto/tests/wire.rs).
        inner = {"command": command, **kwargs}
        msg = {"type": "request", "id": self.next_id, "command": inner}
        self.next_id += 1
        self.f.write((json.dumps(msg) + "\n").encode())
        self.f.flush()
        while True:
            m = self._read()
            if m.get("type") == "reply" and m.get("id") == self.next_id - 1:
                if m.get("outcome") != "ok":
                    raise BenchError(f"control {command} failed: {m}")
                return m
            if m.get("type") == "event" and m.get("event") == "diagnostics_dumped":
                self.dumped = m["path"]
            # Other events (e.g. run-state changes) are ignored here.

    def dumped_path(self):
        """The report path of the `diagnostics_dumped` event that follows a
        `dump_diagnostics` reply (the event can also precede it)."""
        pending = getattr(self, "dumped", None)
        if pending:
            self.dumped = None
            return pending
        while True:
            m = self._read()
            if m.get("type") == "event" and m.get("event") == "diagnostics_dumped":
                return m["path"]

    def debug(self, operation, **kwargs):
        """One debug request; its response (vmlab-hv-proto debug.rs)."""
        inner = {"command": "debug", "request": {"operation": operation, **kwargs}}
        msg = {"type": "request", "id": self.next_id, "command": inner}
        self.next_id += 1
        self.f.write((json.dumps(msg) + "\n").encode())
        self.f.flush()
        while True:
            m = self._read()
            if m.get("type") == "reply" and m.get("id") == self.next_id - 1:
                if m.get("outcome") != "debug":
                    raise BenchError(f"debug {operation} failed: {m}")
                return m["response"]

    def close(self):
        try:
            self.f.close()
        except Exception:
            pass
        try:
            self.sock.close()
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Templates, overlays, firmware
# ---------------------------------------------------------------------------


def template_dirs(arch, guest):
    if TEMPLATE_ROOT:
        yield os.path.join(TEMPLATE_ROOT, arch, guest)
        return
    yield os.path.join(DATA, "vmlab/templates", arch, guest)
    if DATA == DEFAULT_DATA:
        yield os.path.join("/var/lib/vmlab/templates", arch, guest)


def latest_template(arch, guest):
    """The newest version across the private and shared stores."""
    versions = []
    for guest_dir in template_dirs(arch, guest):
        if not os.path.isdir(guest_dir):
            continue
        for name in os.listdir(guest_dir):
            disk = os.path.join(guest_dir, name, "disk.qcow2")
            if os.path.isfile(disk):
                versions.append((_version_key(name), name))
    if not versions:
        raise BenchError(f"no disk.qcow2 for {arch}/{guest} in the template store")
    return max(versions)[1]


def short_backend(backend):
    return {"qemu": "q", "vmlab-hv": "hv"}[backend]


def run_dir_name(backend, arch, guest, smp, index, suite="full"):
    """A run-directory basename short enough that `<run_dir>/<socket>`
    stays under the 108-byte sun_path limit on every path this repo is
    checked out at (worktrees have long roots)."""
    stamp = time.strftime("%H%M%S")
    if arch == "x86_64":
        guest = {"ubuntu-26.04": "u2604", "windows-10": "win10"}.get(guest, guest[:8])
        tag = {"g2g": "g2g", "g2g1500": "g1500", "g2g-multiflow": "g4"}.get(suite, guest)
        return f"{stamp}-{short_backend(backend)}-x86_{tag}-r{index}"
    return f"{stamp}-{short_backend(backend)}-{arch}-smp{smp}-r{index}"


def _version_key(name):
    return tuple(int(p) if p.isdigit() else p for p in name.split("."))


def template_disk(arch, guest, version):
    """The template's backing disk. The windows-10 template boots its
    sysprep-generalized `standard` variant when one is present — the disk
    vmlab itself picks (labd template resolution, acceptance::template)."""
    for directory in template_dirs(arch, guest):
        base = os.path.join(directory, version)
        if os.path.isfile(os.path.join(base, "disk.qcow2")):
            break
    disk = os.path.join(base, "disk.qcow2")
    if guest == "windows-10":
        standard = os.path.join(base, "variants", "standard", "disk.qcow2")
        if os.path.isfile(standard):
            return standard
    if not os.path.isfile(disk):
        raise BenchError(f"template disk missing: {disk}")
    return disk


def prepare_run_dir(run, arch, guest, version):
    """A fresh qcow2 overlay over the (never-written) template, plus vars."""
    template = template_disk(arch, guest, version)
    overlay = os.path.join(run, "overlay.qcow2")
    subprocess.run(
        ["qemu-img", "create", "-f", "qcow2", "-F", "qcow2", "-b", template, overlay],
        check=True,
    )
    if arch == "x86_64":
        # SeaBIOS carries no VARS; an OVMF repeat gets a pristine copy of
        # vmlab's blank VARS template (the template ships none of its own).
        code, vars_path = (
            (SEABIOS, None)
            if X86_GUESTS[guest]["firmware"] == "seabios"
            else (OVMF_CODE, os.path.join(run, "vars.fd"))
        )
        if vars_path:
            shutil.copyfile(OVMF_VARS, vars_path)
        return overlay, code, vars_path
    code, vars_template = FIRMWARE[arch]
    shutil.copyfile(vars_template, os.path.join(run, "vars.fd"))
    return overlay, code, os.path.join(run, "vars.fd")


# `run.py --no-apicv`: configure VMs as on a host without APIC
# virtualization (a nested host such as WSL2), where KVM emulates every
# xAPIC access a guest makes.
NO_APIC_VIRTUALIZATION = False


def host_apic_virtualization():
    """vmlab's cmdline::host_apic_virtualization: kvm_intel's enable_apicv
    or kvm_amd's avic. Decides the hv-avic enlightenment and QEMU's
    kvm-pit lost-tick global on this host."""
    if NO_APIC_VIRTUALIZATION:
        return False
    for module, param in [("kvm_intel", "enable_apicv"), ("kvm_amd", "avic")]:
        try:
            with open(f"/sys/module/{module}/parameters/{param}") as f:
                if f.read().strip() in ("Y", "y", "1"):
                    return True
        except OSError:
            continue
    return False


# ---------------------------------------------------------------------------
# Noise control
# ---------------------------------------------------------------------------


def pin_cpus(vcpus, override=None):
    """The `taskset -c` window: full physical cores, top of the topology.

    On the SMT host this suite was written on (32 logical CPUs, sibling of
    cpu N is N-16), `16..` is one thread per physical core, away from cpu 0
    where kernel and daemon work concentrates. smp1 gets four cores of room,
    smp4 gets eight; every backend gets the same window for its vcpus.
    """
    if override:
        return override
    cpus = os.cpu_count() or 8
    half = cpus // 2
    width = 4 if vcpus == 1 else 8
    return f"{half}-{min(cpus - 1, half + width - 1)}"

def parse_cpu_list(text):
    """A sysfs/taskset CPU list (`0-3,8,10-11`) as a sorted list of ints."""
    cpus = set()
    for part in text.strip().split(","):
        part = part.strip()
        if not part:
            continue
        if "-" in part:
            low, high = part.split("-", 1)
            cpus.update(range(int(low), int(high) + 1))
        else:
            cpus.add(int(part))
    return sorted(cpus)


def format_cpu_list(cpus):
    """The inverse of parse_cpu_list: runs collapse to `a-b`."""
    parts = []
    for _, run in itertools.groupby(enumerate(sorted(set(cpus))), lambda p: p[1] - p[0]):
        values = [cpu for _, cpu in run]
        parts.append(str(values[0]) if len(values) == 1 else f"{values[0]}-{values[-1]}")
    return ",".join(parts)


SYS_CPU = "/sys/devices/system/cpu"
ALL_CPUS = object()  # read_core_topology: keep every online core


def read_core_topology(root=SYS_CPU, allowed=None):
    """The physical cores of the host, read from sysfs, never hard-coded.

    Returns a list of `{"cpus": [...], "l3": key}`, one per core, where
    `cpus` are the core's SMT threads (`topology/thread_siblings_list`) and
    `l3` names the last-level cache the core shares (`cache/index3`), so
    cores can be kept on one L3. Only online CPUs count, and only cores whose
    every thread is in `allowed` (default: this process's affinity), because
    a core the bench cannot pin whole cannot be reserved.
    """
    try:
        with open(os.path.join(root, "online")) as f:
            online = set(parse_cpu_list(f.read()))
    except OSError as error:
        raise BenchError(f"cannot read the CPU topology under {root}: {error}") from None
    if allowed is None:
        allowed = os.sched_getaffinity(0)
    allowed = online if allowed is ALL_CPUS else set(allowed)
    cores = {}
    for cpu in sorted(online):
        base = os.path.join(root, f"cpu{cpu}")
        try:
            with open(os.path.join(base, "topology", "thread_siblings_list")) as f:
                threads = tuple(c for c in parse_cpu_list(f.read()) if c in online)
        except OSError:
            threads = (cpu,)
        l3 = None
        try:
            with open(os.path.join(base, "cache", "index3", "shared_cpu_list")) as f:
                l3 = f.read().strip()
        except OSError:
            pass
        cores.setdefault(threads, l3)
    return [{"cpus": list(threads), "l3": l3} for threads, l3 in sorted(cores.items())
            if set(threads) <= allowed]


# A core counts as free when no thread of it was busier than this over the
# sample taken before the choice.
IDLE_BUSY = 0.10


def reserve_width(vcpus):
    """How many physical cores a TCG VM gets: one per vCPU thread plus one
    for the process's other threads (I/O, the main loop)."""
    return max(2, vcpus + 1)


def choose_cores(cores, busy, count):
    """Pick `count` whole physical cores for the VM; pure over its inputs.

    `cores` is read_core_topology's list, `busy` maps a CPU to its busy
    fraction over a short sample (a missing CPU counts as idle). A core is
    free when every thread of it, the SMT siblings included, is at most
    IDLE_BUSY busy. The choice, in order: `count` free cores on one L3
    (the L3 group highest in the topology first, away from cpu 0, where
    kernel and daemon work concentrates); else free cores anywhere, highest
    first; else the free ones plus the least busy of the rest. Within each
    step the core highest in the topology wins.

    Returns `(chosen, all_free)`: the chosen cores, highest first, and
    whether each of them was free.
    """
    if count > len(cores):
        raise BenchError(f"need {count} whole cores, the host offers {len(cores)}")

    def load(core):
        return max(busy.get(cpu, 0.0) for cpu in core["cpus"])

    def top_first(group):
        return sorted(group, key=lambda core: -max(core["cpus"]))

    free = [core for core in cores if load(core) <= IDLE_BUSY]
    groups = {}
    for core in free:
        groups.setdefault(core["l3"], []).append(core)
    for group in sorted(groups.values(), key=lambda g: -max(max(c["cpus"]) for c in g)):
        if len(group) >= count:
            return top_first(group)[:count], True
    if len(free) >= count:
        return top_first(free)[:count], True
    rest = sorted((core for core in cores if load(core) > IDLE_BUSY),
                  key=lambda core: (load(core), -max(core["cpus"])))
    return top_first(free) + rest[: count - len(free)], False


PROC_STAT = "/proc/stat"


def read_cpu_times(path=PROC_STAT):
    """Per-CPU `(busy, total)` jiffies from /proc/stat; idle and iowait are
    the idle part. `{}` when the file cannot be read."""
    times = {}
    try:
        with open(path) as f:
            for line in f:
                name, *fields = line.split()
                if not name.startswith("cpu") or name == "cpu":
                    continue
                values = [int(v) for v in fields[:8]]
                idle = values[3] + values[4]
                total = sum(values)
                times[int(name[3:])] = (total - idle, total)
    except (OSError, ValueError, IndexError):
        return {}
    return times


def busy_fractions(before, after):
    """Each CPU's busy fraction between two read_cpu_times samples."""
    fractions = {}
    for cpu, (busy_after, total_after) in after.items():
        if cpu not in before:
            continue
        busy_before, total_before = before[cpu]
        total = total_after - total_before
        fractions[cpu] = (busy_after - busy_before) / total if total > 0 else 0.0
    return fractions


def host_load(before, after, reserved):
    """The load a row is read against: busy CPUs (sums of busy fractions)
    on the reserved CPUs, which holds the VM itself, and on every other CPU
    of the host, which is other work only."""
    fractions = busy_fractions(before, after)
    reserved = set(reserved)
    inside = sum(v for cpu, v in fractions.items() if cpu in reserved)
    outside = sum(v for cpu, v in fractions.items() if cpu not in reserved)
    return {
        "reserved_busy_cpus": round(inside, 2),
        "other_busy_cpus": round(outside, 2),
        "other_cpus": len([cpu for cpu in fractions if cpu not in reserved]),
    }


# How long the bench samples /proc/stat before it chooses its cores.
CHOICE_SAMPLE_SECONDS = 1.0


def reserve_cores(vcpus, override=None, root=SYS_CPU, stat=PROC_STAT,
                  sample_seconds=CHOICE_SAMPLE_SECONDS):
    """The pin of a TCG VM: whole physical cores, the SMT siblings of its
    threads inside the pin so that the bench never puts other work there.

    Returns `(pin, record)`; `record` goes into every history row: the
    cores (each a list of its threads), the pin, whether every sibling of a
    pinned CPU is inside the pin, how the cores were chosen (`free`,
    `loaded` when too few cores were free, `override` for `--cpus`), and the
    busy fraction of every pinned CPU when the choice was made.
    """
    # An override is recorded as given, so every core it touches counts.
    cores = read_core_topology(root, allowed=ALL_CPUS if override else None)
    before = read_cpu_times(stat)
    if sample_seconds:
        time.sleep(sample_seconds)
    busy = busy_fractions(before, read_cpu_times(stat))
    if override:
        pinned = set(parse_cpu_list(override))
        chosen = [core for core in cores if pinned & set(core["cpus"])]
        siblings = all(set(core["cpus"]) <= pinned for core in chosen)
        pin, how = override, "override"
    else:
        chosen, all_free = choose_cores(cores, busy, reserve_width(vcpus))
        pinned = {cpu for core in chosen for cpu in core["cpus"]}
        siblings = True
        pin, how = format_cpu_list(pinned), "free" if all_free else "loaded"
    record = {
        "pin": pin,
        "cores": [core["cpus"] for core in chosen],
        "siblings_reserved": siblings,
        "chosen": how,
        "busy_at_choice": {str(cpu): round(busy.get(cpu, 0.0), 3) for cpu in sorted(pinned)},
    }
    return pin, record


def taskset_prefix(pin):
    return ["taskset", "-c", pin]


def systemd_run_prefix(memory_max=MEMORY_MAX):
    return [
        "systemd-run",
        "--user",
        "--scope",
        "-q",
        "-p",
        f"MemoryMax={memory_max}",
        "-p",
        "MemorySwapMax=0",
        "--",
    ]


def read_governor():
    """The scaling governor, sampled at the bottom, middle and top of the box.

    `None` when cpufreq is absent (the fact is then simply not recorded).
    """
    values = []
    n = os.cpu_count() or 2
    for cpu in {0, n // 2, n - 1}:
        try:
            with open(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor") as f:
                values.append(f.read().strip())
        except OSError:
            return None
    return ",".join(sorted(set(values)))


def read_loadavg():
    try:
        with open("/proc/loadavg") as f:
            return [float(x) for x in f.read().split()[:3]]
    except OSError:
        return None


def process_cpu_seconds(pid):
    """utime+stime of a whole process (all threads) in seconds, or None."""
    try:
        with open(f"/proc/{pid}/stat") as f:
            stat = f.read()
        fields = stat[stat.rindex(")") + 2 :].split()
        # After comm: state(0) ... utime(11) stime(12), in clock ticks.
        ticks = int(fields[11]) + int(fields[12])
        return ticks / os.sysconf("SC_CLK_TCK")
    except (OSError, ValueError, IndexError):
        return None


# ---------------------------------------------------------------------------
# Statistics and history
# ---------------------------------------------------------------------------


def median_and_spread(samples, unit="s"):
    """Median plus max-min spread, the noise figure bench-check compares on."""
    med = statistics.median(samples)
    spread = max(samples) - min(samples)
    digits = 3 if unit in ("iops", "Mbit/s", "MiB/s") else 2
    return round(med, digits), round(spread, digits)

def history_path(arch):
    return os.path.join(HISTORY_DIR, f"{arch}.jsonl")


def append_history(arch, record):
    os.makedirs(HISTORY_DIR, exist_ok=True)
    with open(history_path(arch), "a") as f:
        f.write(json.dumps(record) + "\n")


def read_history(arch):
    path = history_path(arch)
    records = []
    if not os.path.exists(path):
        return records
    with open(path) as f:
        for line in f:
            line = line.strip()
            if line:
                records.append(json.loads(line))
    return records


# The CPU model that QEMU TCG presents to an aarch64 or riscv64 guest when
# the run names none: `max` for the VM templates (vmlab's argv), `cortex-a53`
# for the flat aarch64 images (the lockstep oracle's CPU) and `rv64` for the
# flat rv64gc images (micro.QEMU_MACHINE_ARGS). `--qemu-cpu` chooses another
# one (3e DESIGN.md P6, 3b card C5), and its rows are kept apart from the
# default's.
QEMU_CPU_DEFAULT = {"flat-a64": "cortex-a53", "flat-rv64gc": "rv64"}
QEMU_CPU_ARCHES = ("aarch64", "riscv64")
QEMU_CPU_VM_DEFAULT = "max"


def default_qemu_cpu(guest):
    return QEMU_CPU_DEFAULT.get(guest, QEMU_CPU_VM_DEFAULT)


def qemu_cpu(record):
    """The CPU model of an aarch64 or riscv64 QEMU record, or "" for every
    other record. A record that names none ran its guest's default model."""
    if record.get("backend") != "qemu" or record.get("arch") not in QEMU_CPU_ARCHES:
        return ""
    env = record.get("env") or {}
    named = env.get("qemu_cpu") or (env.get("qemu") or {}).get("cpu")
    return named or default_qemu_cpu(record.get("guest"))


def latest_baseline(records, arch, guest, vcpus, workload):
    """The newest QEMU-backend record for this config, for hv history lines.
    On aarch64 and riscv64 only the guest's default CPU model counts
    (QEMU_CPU_DEFAULT):
    a row of another model is a measurement, not the baseline."""
    for rec in reversed(records):
        if (
            rec.get("backend") == "qemu"
            and rec.get("arch") == arch
            and rec.get("guest") == guest
            and rec.get("vcpus") == vcpus
            and rec.get("workload") == workload
            and qemu_cpu(rec) in ("", default_qemu_cpu(guest))
        ):
            return {
                "median": rec.get("median"),
                "spread": rec.get("spread"),
                "commit": rec.get("commit"),
                "recorded": rec.get("recorded"),
            }
    return None


# The floor keeps tiny absolute spreads (fast workloads, or a lucky set of
# repeats) from making bench-check fail on moves that are pure scheduler
# jitter. Five percent of the previous median, and at least the spreads of
# both runs.
NOISE_FLOOR = 0.05


def jit_mode(record):
    """How the CPU of an aarch64 vmlab-hv record ran, for bench-check (3e
    DESIGN.md card J8): `jit`, `interpreter`, or `jit-check` for a run of K3,
    which measures the check and no speed. A record that names no JIT ran
    the interpreter, its default before J8. An aarch64 QEMU record's mode is
    its CPU model (qemu_cpu, P6), and so is a riscv64 one's. Other records
    have no mode."""
    if record.get("backend") == "qemu":
        return qemu_cpu(record)
    if record.get("backend") != "vmlab-hv" or record.get("arch") != "aarch64":
        return ""
    env = record.get("env") or {}
    if env.get("jit_check"):
        return "jit-check"
    return "jit" if env.get("jit") else "interpreter"


def interpreted_blocks(record):
    """The most blocks that a JIT row ran in the interpreter for a missing
    form (3e DESIGN.md H2b) in one of its repeats, or None without reports."""
    reports = [r for r in (record.get("env") or {}).get("jit_reports") or [] if r]
    counts = [r["refused_blocks"] for r in reports if "refused_blocks" in r]
    return max(counts) if counts else None


def regression_verdict(previous, latest):
    """('ok' | 'better' | 'worse', allowed) for latest vs previous.

    `allowed` is in the workload's own unit: the larger of the two runs'
    spreads, or 5 % of the previous median. Records without a `direction`
    (the TCG suites' seconds) are lower-is-better; the phase-2 throughput
    workloads record direction "higher" and a *drop* beyond the noise is
    the regression.
    """
    allowed = max(
        previous.get("spread") or 0.0,
        latest.get("spread") or 0.0,
        NOISE_FLOOR * previous["median"],
    )
    delta = latest["median"] - previous["median"]
    if latest.get("direction", "lower") == "higher":
        delta = -delta
    if delta > allowed:
        return "worse", round(allowed, 3)
    if delta < -allowed:
        return "better", round(allowed, 3)
    return "ok", round(allowed, 3)


def jit_enabled(environ=None):
    """Whether the aarch64 machine runs the JIT (3e DESIGN.md T1, card J8):
    on unless VMLAB_HV_JIT is 0, off or false, the values that
    `exec::machine_jit_from_environment` reads. VMLAB_HV_JIT_CHECK turns it
    on whatever VMLAB_HV_JIT says."""
    environ = os.environ if environ is None else environ
    off = environ.get("VMLAB_HV_JIT") in ("0", "off", "false")
    return not off or jit_check_enabled(environ)


def jit_check_enabled(environ=None):
    """Whether VMLAB_HV_JIT_CHECK turns K3 on (3e DESIGN.md J2): every
    compiled block is checked against the interpreter, and the JIT is on."""
    environ = os.environ if environ is None else environ
    return environ.get("VMLAB_HV_JIT_CHECK") in ("1", "on", "true")


JIT_REPORT = re.compile(
    r"JIT: (?P<instructions>\d+) instructions, (?P<interpreted_instructions>\d+) of them in the "
    r"interpreter in (?P<interpreted_blocks>\d+) blocks; (?P<compiled_blocks>\d+) blocks compiled, "
    r"(?P<refused_blocks>\d+) refused, (?P<code_bytes>\d+) bytes of code, (?P<resets>\d+) resets "
    r"of the region, (?P<compile_ms>\d+) ms of compiling"
    # The counters of J2, in the lines of a vmlab-hv that has them.
    r"(?:; fallbacks: (?P<refused_runs>\d+) runs of refused blocks, (?P<budget_runs>\d+) at the "
    r"budget; exits: (?P<exits_end>\d+) at the end, (?P<exits_exception>\d+) exceptions, "
    r"(?P<exits_retry>\d+) stores into code, (?P<exits_stop>\d+) stops; K3: "
    r"(?P<checked_blocks>\d+) blocks checked, (?P<checked_instructions>\d+) instructions)?"
    # The exits of card J4 (chaining and the jump cache), when the line has them.
    r"(?:; chaining: (?P<chained>\d+) chained, (?P<jump_hits>\d+) jump cache hits, "
    r"(?P<unlinked>\d+) unlinked, (?P<lookups>\d+) jump cache misses, (?P<entered>\d+) runs "
    r"entered; (?P<links>\d+) links, (?P<unlinks>\d+) unlinks, (?P<fills>\d+) fills"
    r"(?:, (?P<clears>\d+) clears of the jump cache)?)?"
    # The fast TLB of card J3, when the line has it.
    r"(?:; fast TLB: (?P<tlb_accesses>\d+) accesses, (?P<tlb_misses>\d+) misses"
    # The flushes of card J12 and what they cost, when the line has them.
    r"(?:, (?P<tlb_flushes>\d+) flushes, (?P<tlb_scans>\d+) scans, (?P<tlb_flush_ms>\d+) ms "
    r"flushing)?)?"
    # What the CPUs of a machine told each other (card J7), when the line has it.
    r"(?:; machine: (?P<exclusive_loads>\d+) exclusive loads, (?P<exclusive_stores>\d+) "
    r"exclusive stores, "
    # The LSE atomics (phase-aarch64-v8x Y4), when the line has them.
    r"(?:(?P<atomics>\d+) atomics, )?"
    r"(?P<code_mails>\d+) code mails, (?P<code_pages>\d+) code pages, "
    r"(?P<wait_ms>\d+) ms waiting)?"
    # The compiles by cause and the translations (card J11), when the line has them.
    r"(?:; compiles: (?P<compiles_first>\d+) first, (?P<compiles_region>\d+) after a drop of "
    r"the region, (?P<compiles_invalidated>\d+) after an invalidation, (?P<compiles_evicted>\d+) "
    r"after an eviction, (?P<memory_resets>\d+) drops for the memory; translations: "
    r"(?P<translations>\d+) blocks, (?P<translation_ms>\d+) ms)?"
    # The returns to the loop by reason, and the jump cache kept across a new
    # address space (card J10), when the line has them.
    r"(?:; returns: (?P<jump_served>\d+) jump cache misses served in code, "
    r"(?P<returns_terminal>\d+) at a block that the loop ends, (?P<returns_done>\d+) with "
    r"nothing to chain to, (?P<returns_budget>\d+) at the budget, (?P<returns_kicked>\d+) "
    r"kicked; (?P<jump_spaces>\d+) changes of the address space kept the jump cache)?"
    # The superblocks of card J14, when the line has them.
    r"(?:; superblocks: (?P<joins>\d+) joins, (?P<side_exits>\d+) side exits)?"
    # The last instructions of blocks that the thunk ran (card T3-D2), when the
    # line has them. The counts by kind follow in the line, for a reader of the log.
    r"(?:; terminals: (?P<terminal_served>\d+) served in code, (?P<returns_trapped>\d+) served "
    r"then left)?"
    # Why the links were unlinked (card #1284), when the line has it.
    r"(?:; epochs: (?P<epochs_written>\d+) after a store into code, (?P<epochs_moved>\d+) after "
    r"another write, (?P<unlinks_dropped>\d+) unlinks for dropped blocks, (?P<terminal_epoch>\d+) "
    r"terminals left to an epoch)?"
    # What a write into code ended (macos-m1 card #3131), when the line has it.
    r"(?:; code: (?P<code_unlinks>\d+) links cut for writes into it, (?P<pages_ended>\d+) pages "
    r"ended, (?P<blocks_ended>\d+) blocks ended, (?P<epochs_whole>\d+) whole epochs, "
    r"(?P<unpublished>\d+) blocks run once)?")


def last_jit_report(run_dir):
    """The counts of the last JIT line that vmlab-hv wrote to the stderr log
    of a run (one every 1e9 instructions of a vCPU), or None."""
    last = None
    try:
        with open(os.path.join(run_dir, "stderr.log"), errors="replace") as log_file:
            for line in log_file:
                match = JIT_REPORT.search(line)
                if match:
                    last = {
                        key: int(value)
                        for key, value in match.groupdict().items()
                        if value is not None
                    }
    except OSError:
        return None
    return last
