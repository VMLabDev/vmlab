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

# What the QEMU boot may take before the script stops it: a bound for the
# script, not for a test.
QEMU_LIMIT = 45 * 60

# Each expected difference: a pattern of the normalised line, the side that
# has it (qemu or ours), and the reason.
ALLOWED = [
    # USB: our DWC2 has the board's devices on its root port (RD3, Q4);
    # QEMU's raspi3b and raspi3ap have none on theirs.
    (r"^usb 1-1", "ours", "QEMU's DWC2 has no device on its root port: ours has the board's hub, network function, keyboard and tablet (RD3, Q4)"),
    (r"^hub 1-1", "ours", "the hub behind our DWC2 (RD3, Q4); QEMU has none"),
    (r"^smsc95xx ", "ours", "the LAN9514's network function behind our hub; QEMU has none"),
    (r"^lan78xx ", "ours", "the 3B+'s LAN7800 behind our hubs; QEMU has none"),
    (r"^input: ", "ours", "the USB keyboard and tablet behind our hub; QEMU has none"),
    (r"^hid-generic ", "ours", "the USB keyboard and tablet behind our hub; QEMU has none"),
    (r"^usbhid ", "ours", "the USB keyboard and tablet behind our hub; QEMU has none"),
    # The firmware stage (RF5, RF6) against a tree given as it is.
    (r"^raspberrypi-firmware soc:firmware: Attached to firmware from", "both", "the firmware date that each mailbox answers (RD1): QEMU's and ours differ by design"),
    # The framebuffer: our tests have a display, QEMU's mailbox reports one.
    (r"^bcm2708_fb soc:fb:", "both", "the framebuffer's size and address differ: each mailbox answers its own allocation (RD7)"),
]

LINE = re.compile(r"^\[\s*\d+\.\d+\]\s+(.*)$")
DRIVER = re.compile(r"^([A-Za-z0-9_.-]+) (\S+): (.*)$")


def normalise(text):
    text = re.sub(r"0x[0-9a-fA-F]+", "0x?", text)
    text = re.sub(r"\b[0-9a-fA-F]{8,}\b", "H", text)
    text = re.sub(r"\b\d+\b", "N", text)
    return text.strip()


def driver_lines(log):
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


def allowed(line, side):
    for pattern, who, reason in ALLOWED:
        if (who == side or who == "both") and re.search(pattern, line):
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
    if os.path.exists(log) and "login:" in open(log, errors="replace").read():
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
    started = time.monotonic()
    child = subprocess.Popen(argv, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        while True:
            text = open(log, errors="replace").read() if os.path.exists(log) else ""
            if "login:" in text:
                print(f"qemu {machine}: the login after {time.monotonic() - started:.0f} s", flush=True)
                break
            if child.poll() is not None:
                sys.exit(f"qemu {machine} ended before the login: {child.stderr.read().decode()}")
            if time.monotonic() - started > QEMU_LIMIT:
                sys.exit(f"qemu {machine}: no login after {QEMU_LIMIT} s")
            time.sleep(2)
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
        qemu = driver_lines(open(qemu_boot(image, work, board), errors="replace").read())
        ours_path = os.path.join(ours_dir, f"raspios-{board}.dmesg")
        if not os.path.exists(ours_path):
            print(f"{board}: no {ours_path}: run just raspi-b1-ro4 first")
            failed = True
            continue
        ours = driver_lines(open(ours_path, errors="replace").read())
        same = ours & qemu
        print(f"\n== {board} (QEMU {BOARDS[board][0]}): {len(ours)} driver lines of ours, "
              f"{len(qemu)} of QEMU, {len(same)} the same")
        for side, lines in (("ours", ours - qemu), ("qemu", qemu - ours)):
            explained, unexplained = [], []
            for line in sorted(lines):
                reason = allowed(line, side)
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
