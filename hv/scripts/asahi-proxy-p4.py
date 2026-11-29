"""P4 of phase asahi (card Z1): m1n1's proxy, reached through the serial
socket of the Apple M1 machine, reads and writes memory.

m1n1 without a payload waits on its serial port for a host program. This
script drives it with m1n1's own client library (proxyclient/, MIT at
v1.9.9), which is fetched with the m1n1 source and never committed
(scripts/asahi-m1n1.sh). The library opens a serial device by path; here it
gets a unix socket in its place, whose reads wait for the bytes they ask for
with no time limit: the machine runs on the emulator.

Usage: python3 -I asahi-proxy-p4.py <proxyclient directory> <serial socket> [cpus]
Run it with pyserial and construct (uv run --with pyserial --with
construct). It prints one line per check and exits 0 when all pass.

With a CPU count (card Z2), it also starts the other CPUs through the proxy
and calls a function on each, which wakes it from its WFI with a fast IPI,
and arms the virtual timer of the boot CPU, whose FIQ m1n1's handler takes
and masks.
"""

import socket
import sys


class SocketDevice:
    """The part of a pyserial `Serial` that the proxy client uses."""

    def __init__(self, path):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.connect(path)
        self.timeout = None

    def read(self, size=1):
        data = b""
        while len(data) < size:
            block = self.sock.recv(size - len(data))
            if not block:
                break
            data += block
        return data

    def write(self, data):
        self.sock.sendall(data)
        return len(data)

    def flushInput(self):
        pass

    def flushOutput(self):
        pass

    def close(self):
        self.sock.close()


def check(what, ok):
    print(("ok   " if ok else "FAIL ") + what, flush=True)
    if not ok:
        sys.exit(1)


def main():
    proxyclient, path = sys.argv[1], sys.argv[2]
    sys.path.insert(0, proxyclient)
    from m1n1.proxy import M1N1Proxy, UartInterface

    iface = UartInterface(SocketDevice(path))
    proxy = M1N1Proxy(iface)
    iface.nop()
    proxy.nop()
    check("the proxy answers NOP", True)

    base = proxy.get_base()
    check(f"m1n1 runs at {base:#x}, in RAM at 0x800000000", base >= 0x8_0000_0000)

    bootargs, revision = proxy.get_bootargs_rev()
    check(f"the boot arguments at {bootargs:#x} are revision {revision}", revision == 2)

    # A word and a block, written and read back, far above m1n1 and its
    # heap in the 8 GiB of the machine.
    address = 0x9_0000_0000
    proxy.write32(address, 0x1234_5678)
    check("write32 then read32", proxy.read32(address) == 0x1234_5678)
    proxy.write64(address + 8, 0x0102_0304_0506_0708)
    check("write64 then read64", proxy.read64(address + 8) == 0x0102_0304_0506_0708)
    block = bytes((i * 7) & 0xFF for i in range(4096))
    iface.writemem(address + 0x1000, block)
    check("writemem then readmem, 4 KiB", iface.readmem(address + 0x1000, len(block)) == block)

    # The serial port's own status through the proxy: the transmitter is
    # empty (UTRSTAT, TXBE and TXE).
    status = proxy.read32(0x2_3520_0010)
    check(f"UTRSTAT of the serial port reads {status:#x}", status & 0x6 == 0x6)
    if len(sys.argv) > 3:
        z2(proxy, int(sys.argv[3]))
    print("P4 passed", flush=True)


def affinity(cpu):
    """MPIDR_EL1 of an M1 core, without its fixed bits."""
    return cpu if cpu < 4 else 0x10100 | (cpu - 4)


def z2(proxy, cpus):
    """An IPI and a timer FIQ through the proxy (P4 of card Z2)."""
    from m1n1.proxyutils import ProxyUtils

    utils = ProxyUtils(proxy)
    proxy.smp_start_secondaries()
    for cpu in range(1, cpus):
        check(f"CPU {cpu} started", proxy.smp_is_alive(cpu))
        # A secondary starts with its MMU off: m1n1 turns it on in a call
        # to it, the first IPI that it takes.
        proxy.mmu_init_secondary(cpu)
    # Each secondary waits in m1n1's deep WFI until a fast IPI: a call is
    # an IPI to it, and the function reads its MPIDR_EL1.
    for cpu in range(1, cpus):
        mpidr = utils.mrs(
            "MPIDR_EL1", call=lambda address, *args, cpu=cpu: proxy.smp_call_sync(cpu, address, *args)
        )
        check(f"CPU {cpu} woke by a fast IPI and read MPIDR_EL1 {mpidr:#x}", mpidr & 0xFFFFFF == affinity(cpu))
    midr = utils.mrs("MIDR_EL1")
    check(f"the boot CPU is an Icestorm: MIDR_EL1 {midr:#x}", (midr >> 4) & 0xFFF == 0x22 and midr >> 24 == 0x61)
    # The virtual timer of the boot CPU, which runs with its FIQs unmasked:
    # due at once, enabled and unmasked. m1n1's FIQ handler masks it
    # (CNTV_CTL_EL0 reads 7 afterwards) and counts an exception.
    now = utils.mrs("CNTVCT_EL0")
    utils.msr("CNTV_CVAL_EL0", now)
    op = 0xD5000000 | (3 << 19) | (3 << 16) | (14 << 12) | (3 << 8) | (1 << 5)
    utils.exec(op, 1, ignore_exceptions=True)
    control = utils.mrs("CNTV_CTL_EL0")
    check(f"the timer FIQ was taken and masked: CNTV_CTL_EL0 {control:#x}", control == 7)


if __name__ == "__main__":
    main()
