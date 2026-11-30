#!/usr/bin/env python3
"""RO3 of phase raspi with the QEMU side, for group B1 (card RC13).

The same Raspberry Pi OS Lite image boots on QEMU's machine of a board and
on vmlab-hv. QEMU has no firmware stage: it gets the image's own kernel and
the board's tree from the boot partition, the root of the image's
`cmdline.txt` and `ignore_loglevel`, so its serial console carries every
line of the kernel's log. Our side is the `dmesg` that
`s1_raspi_b1_acceptance.rs` wrote through the agent (`just raspi-b1-ro4`),
which holds every line whatever the console's level.

The driver lines of both logs (`<driver> <device>: <text>`) are compared
after normalising: the time stamp goes, and numbers, addresses and hex words
become placeholders. Each line that only one side has must match a line of
ALLOWED, which gives its reason; any other is printed and the script exits
with 1.

QEMU has `raspi3b` and `raspi3ap` of group B1, and no Zero 2 W, 3B+, CM3 or
CM3+: for those boards RO3 is our side alone, in the test.

QEMU is the test oracle only (S6). Nothing here is a product path.

Usage: raspi-ro3.py <raw image> <directory of our dmesg files> <work directory> [board...]
"""

import os
import re
import subprocess
import sys
import time

# Our board, QEMU's machine, the tree that the board's firmware loads, its RAM.
BOARDS = {
    "pi3b": ("raspi3b", "bcm2710-rpi-3-b.dtb", "1G"),
    "pi3aplus": ("raspi3ap", "bcm2710-rpi-3-b-plus.dtb", "512M"),
}

# What the QEMU boot may take before the script stops it, and how long its
# log may stay the same: bounds for the script, not for a test.
QEMU_LIMIT = 45 * 60
QEMU_STALL = 10 * 60

# The last line of the kernel's own boot, before it runs the initial RAM
# disk (ours) or the root's init (QEMU's): where the compare ends when QEMU
# does not reach the login.
INIT = "Freeing unused kernel memory"

# The first line of each boot: QEMU's raspi3b resets its machine at about
# 8 s of the first boot of this image, in systemd's start, and boots again.
BOOTING = "Booting Linux on physical CPU"

# Each expected difference: a pattern of the normalised line (numbers are
# N, hex words H), the side that has it (qemu, ours or both), the reason, and
# the boards it holds on (None: every board).
ALLOWED = [
    # USB: our DWC2 has the board's devices on its root port (RD3, Q4);
    # QEMU's raspi3b and raspi3ap have none on theirs.
    (r"^(usb|hub) N-N", "ours", "the hub, the network function, the keyboard and the tablet on our DWC2's root port (RD3, Q4); QEMU's DWC2 has no device", None),
    (r"^(smsc95xx|lan78xx|usbhid|hid-generic) ", "ours", "the network function and the HID devices behind our hub (RD3, Q4); QEMU has none", None),
    # What each mailbox answers.
    (r"^raspberrypi-firmware soc:firmware: Attached to firmware from", "both", "the firmware date and variant that each mailbox answers: QEMU's and ours differ by design (RD1)", None),
    (r"^bcm2708_fb soc:fb: Registered framebuffer", "both", "each mailbox allocates its own framebuffer size (RD7): 1024x768 on ours, 800x600 on QEMU's", None),
    (r"^bcm2835_vchiq H\.mailbox: (failed to set channelbase|arm: Could not initialize vchiq platform)", "ours", "VCHIQ_INIT answers failure by design (RD1); QEMU's log has no line of `bcm2835_vchiq` before user space", None),
    (r"^(raspberrypi-exp-gpio|reg-fixed-voltage cam1_regulator|leds-gpio leds)", "qemu", "QEMU's mailbox does not answer the GPIO expander's tags, which ours answers (RD1, the expander directions of the 3B); the camera regulator and the LEDs hang on the expander", None),
    (r"^platform leds: deferred probe pending: leds-gpio: Failed to get GPIO '/leds/led-act'", "ours", "the activity LED is on the firmware's virtual GPIO, a tag that our mailbox does not answer (RQ1: GPIO functions are out of scope); QEMU fails the same LEDs on the expander", None),
    # The firmware stage against a tree given as it is.
    (r"^bcm2835-aux-uart H\.serial: (error -EINVAL: unable to register N port|probe with driver bcm2835-aux-uart failed)", "qemu", "QEMU's `-append` replaces the tree's `bootargs` and with them `8250.nr_uarts=1`; our firmware stage keeps them and adds the port where a tree lacks it (RF6)", None),
    (r"^serial serial\w+: tty port ttyAMA\w+ registered", "qemu", "the Bluetooth node on the PL011, which our firmware stage turns off because the board has no radio (RF6)", None),
    (r"^mmc-bcm2835 H\.mmcnr: ", "qemu", "the radio's SDHCI, whose node our firmware stage turns off (RF6: no radio)", None),
    (r"^CPU features: (kernel page table isolation forced ON by KASLR|detected: Kernel page table isolation)", "ours", "our firmware stage writes `kaslr-seed` into `/chosen` as the board's firmware does, so KASLR and with it KPTI are on; QEMU's tree has no seed (\"KASLR disabled due to lack of seed\")", None),
    # The CPU at its entry (RK2).
    (r"^kvm \[N\]: ", "both", "QEMU enters the kernel at EL2, which brings up KVM; ours enters at EL1 as the board's firmware leaves it (RK2): \"HYP mode not available\"", None),
    (r"^(CPU features: detected: (PMUv\w+|N-bit EL[01] Support)|hw perfevents: )", "qemu", "QEMU's cortex-a53 has the PMU and AArch32 at EL0 and EL1; our model has neither (RK2, the allow-list of the ID registers)", None),
    # The root: ours mounts it from the initial RAM disk after the kernel's
    # own boot; QEMU mounts it before init.
    (r"^EXT4-fs \(mmcblk\w+\): (mounted filesystem|orphan cleanup)", "qemu", "QEMU's boot has no initial RAM disk and mounts the root before init; ours runs the image's `initramfs8` (the firmware stage loads it, RF4), which mounts it after the end of the compare", None),
    # QEMU's raspi3ap stops in its probe of the power domains.
    (r"^(Internal error: synchronous external abort|Hardware name: )", "qemu", "QEMU's raspi3ap takes an external abort when `bcm2835-power` reads the ASB at 0x3f00a000, which it does not map, and its boot stops there; ours answers the ASB (RD3)", ["pi3aplus"]),
    (r"^(bcm2835-power bcm2835-power: ASB register ID|sdhost-bcm2835 H\.mmc: loaded)", "ours", "lines that come after QEMU's raspi3ap stopped at its external abort", ["pi3aplus"]),
]

LINE = re.compile(r"^\[\s*\d+\.\d+\]\s+(.*)$")
DRIVER = re.compile(r"^([A-Za-z0-9_.-]+) (\S+): (.*)$")


def normalise(text):
    text = re.sub(r"0x[0-9a-fA-F]+", "0x?", text)
    text = re.sub(r"\b[0-9a-fA-F]{8,}\b", "H", text)
    text = re.sub(r"\b\d+\b", "N", text)
    return text.strip()


def first_boot(log):
    second = log.find(BOOTING, log.find(BOOTING) + 1)
    return log[:second] if second > 0 else log


def driver_lines(log, to_init=False):
    """The normalised driver lines of the first boot in `log`."""
    log = first_boot(log)
    if to_init and INIT in log:
        log = log[: log.index(INIT)]
    lines = set()
    for raw in log.splitlines():
        match = LINE.match(raw.strip("\r"))
        if not match:
            continue
        body = match.group(1)
        if not DRIVER.match(body) or body.startswith("systemd"):
            continue
        lines.add(normalise(body))
    return lines


def allowed(line, side, board):
    for pattern, who, reason, boards in ALLOWED:
        if (
            who in (side, "both")
            and (boards is None or board in boards)
            and re.search(pattern, line)
        ):
            return reason
    return None


def extract(image, work, names):
    """Copy files of the image's boot partition into work."""
    out = subprocess.run(["sfdisk", "-J", image], check=True, capture_output=True, text=True).stdout
    import json

    start = json.loads(out)["partitiontable"]["partitions"][0]["start"]
    for name in names:
        subprocess.run(
            ["mcopy", "-o", "-i", f"{image}@@{start * 512}", f"::{name}", os.path.join(work, name)],
            check=True,
            env=dict(os.environ, MTOOLS_SKIP_CHECK="1"),
        )


def qemu_boot(image, work, board):
    machine, tree, ram = BOARDS[board]
    log = os.path.join(work, f"qemu-{board}.log")
    if os.path.exists(log) and os.path.exists(log + ".done"):
        return log
    kernel = os.path.join(work, "Image")
    if not os.path.exists(kernel):
        packed = os.path.join(work, "kernel8.img")
        with open(kernel, "wb") as f:
            if subprocess.run(["gzip", "-t", packed], capture_output=True).returncode == 0:
                subprocess.run(["gzip", "-dc", packed], check=True, stdout=f)
            else:
                f.write(open(packed, "rb").read())
    cmdline = open(os.path.join(work, "cmdline.txt")).read().split()
    root = [w for w in cmdline if w.startswith("root=")]
    # QEMU's SD card is a power of two: an overlay of 4 GiB on the image.
    overlay = os.path.join(work, f"sd-{board}.qcow2")
    if os.path.exists(overlay):
        os.remove(overlay)
    subprocess.run(
        ["qemu-img", "create", "-q", "-f", "qcow2", "-b", os.path.abspath(image), "-F", "raw", overlay, "4G"],
        check=True,
    )
    # The PL011 is serial1 in the base tree, so its tty is ttyAMA1.
    append = " ".join(
        ["console=ttyAMA1,115200", *root, "rootfstype=ext4", "fsck.repair=yes", "rootwait",
         "ignore_loglevel", "systemd.mask=userconfig.service"]
    )
    argv = [
        "qemu-system-aarch64", "-M", machine, "-m", ram,
        "-kernel", kernel, "-dtb", os.path.join(work, tree), "-append", append,
        "-drive", f"if=sd,index=0,format=qcow2,file={overlay}",
        "-serial", f"file:{log}", "-serial", "null",
        "-display", "none", "-monitor", "none", "-nodefaults",
    ]
    print("qemu:", " ".join(argv), flush=True)
    started = changed = time.monotonic()
    size = -1
    child = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        while True:
            text = open(log, errors="replace").read() if os.path.exists(log) else ""
            now = time.monotonic()
            if "login:" in text:
                print(f"qemu {machine}: the login after {now - started:.0f} s", flush=True)
                break
            if text.count(BOOTING) > 1:
                print(f"qemu {machine}: the machine reset before the login, after "
                      f"{now - started:.0f} s: the compare ends at {INIT!r}", flush=True)
                break
            if len(text) != size:
                size, changed = len(text), now
            if child.poll() is not None:
                sys.exit(f"qemu {machine} ended before the login: {child.stderr.read().decode()}")
            if now - started > QEMU_LIMIT or now - changed > QEMU_STALL:
                print(f"qemu {machine}: no login after {now - started:.0f} s, its log the same "
                      f"for {now - changed:.0f} s: the compare ends at {INIT!r}", flush=True)
                break
            time.sleep(2)
        open(log + ".done", "w").close()
    finally:
        child.kill()
        child.wait()
        os.remove(overlay)
    return log


def main():
    if len(sys.argv) < 4:
        sys.exit(__doc__)
    image, ours_dir, work = sys.argv[1:4]
    boards = sys.argv[4:] or list(BOARDS)
    os.makedirs(work, exist_ok=True)
    extract(image, work, ["kernel8.img", "cmdline.txt"] + sorted({t for _, t, _ in BOARDS.values()}))
    failed = False
    for board in boards:
        qemu_log = open(qemu_boot(image, work, board), errors="replace").read()
        to_init = "login:" not in first_boot(qemu_log)
        qemu = driver_lines(qemu_log, to_init)
        ours_path = os.path.join(ours_dir, f"raspios-{board}.dmesg")
        if not os.path.exists(ours_path):
            print(f"{board}: no {ours_path}: run just raspi-b1-ro4 first")
            failed = True
            continue
        ours = driver_lines(open(ours_path, errors="replace").read(), to_init)
        same = ours & qemu
        print(f"\n== {board} (QEMU {BOARDS[board][0]}{', to user space' if to_init else ''}): "
              f"{len(ours)} driver lines of ours, "
              f"{len(qemu)} of QEMU, {len(same)} the same")
        for side, lines in (("ours", ours - qemu), ("qemu", qemu - ours)):
            explained, unexplained = [], []
            for line in sorted(lines):
                reason = allowed(line, side, board)
                (explained if reason else unexplained).append((line, reason))
            print(f"-- only {side}: {len(lines)}, {len(explained)} allowed, {len(unexplained)} not")
            for line, reason in explained:
                print(f"   allowed: {line}\n            ({reason})")
            for line, _ in unexplained:
                print(f"   NOT ALLOWED: {line}")
            failed |= bool(unexplained)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
