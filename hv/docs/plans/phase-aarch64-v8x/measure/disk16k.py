#!/usr/bin/env python3
"""K6 of DESIGN.md (card Y7): a copy of the Debian 13 aarch64 template with
Debian's 16K kernel (`linux-image-arm64-16k`) as its only kernel.

    python3 disk16k.py <template disk.qcow2> <out dir> [firmware dir]

It writes `<out dir>/debian-13-16k/<version>/disk.qcow2`, a qcow2 overlay
over the template disk (the template is never written), and a
`template.wcl` beside it, so that `bench/run.py --guest debian-13-16k` finds
it under `VMLAB_BENCH_TEMPLATE_ROOT=<out dir>/..`. The work runs in QEMU's
`virt` with `-cpu max`, TCG and user networking: the guest's agent runs
`apt-get` over the bench's agent client. QEMU is a tool here, as the bench's
QEMU backend is.
"""

import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
BENCH = os.path.join(HERE, "..", "..", "..", "..", "bench")
sys.path.insert(0, BENCH)

import lib  # noqa: E402

VERSION = "13.16k.1"

# Run in the guest as root through the agent, step by step.
STEPS = [
    # The template has no NIC of its own: the virtio-net device of this run
    # gets QEMU's user network by hand, and nothing of it stays.
    "dev=$(ls /sys/class/net | grep -v '^lo$' | head -1); ip link set \"$dev\" up; "
    "ip addr add 10.0.2.15/24 dev \"$dev\" 2>/dev/null; "
    "ip route replace default via 10.0.2.2; "
    "cp -a /etc/resolv.conf /root/resolv.conf.k6 2>/dev/null; "
    "rm -f /etc/resolv.conf; echo 'nameserver 10.0.2.3' > /etc/resolv.conf; "
    "ip -br addr",
    "DEBIAN_FRONTEND=noninteractive apt-get -q update",
    "DEBIAN_FRONTEND=noninteractive apt-get -q install -y linux-image-arm64-16k",
    # The 4K kernels go, so that the boot loader has the 16K one only.
    "for p in $(dpkg-query -W -f '${Package}\\n' 'linux-image-*' | grep -v -- -16k); do "
    "echo \"purge $p\"; done",
    "DEBIAN_FRONTEND=noninteractive apt-get -q purge -y "
    "$(dpkg-query -W -f '${Package}\\n' 'linux-image-*' | grep -v -- -16k)",
    "update-grub 2>&1 | tail -5; ls /boot; grep -c menuentry /boot/grub/grub.cfg",
    "apt-get clean; rm -f /etc/resolv.conf; "
    "if [ -e /root/resolv.conf.k6 ] || [ -L /root/resolv.conf.k6 ]; then "
    "mv /root/resolv.conf.k6 /etc/resolv.conf; fi; ls -l /etc/resolv.conf; sync",
]


def log(message):
    print(f"[{time.strftime('%H:%M:%S')}] {message}", flush=True)


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    template = os.path.abspath(sys.argv[1])
    out = os.path.abspath(sys.argv[2])
    firmware = sys.argv[3] if len(sys.argv) > 3 else lib.AARCH64_FIRMWARE_DIR
    if not os.path.isfile(template) or not out or out == "/":
        sys.exit("a template disk and an output directory, please")
    target = os.path.join(out, "debian-13-16k", VERSION)
    os.makedirs(target, exist_ok=True)
    disk = os.path.join(target, "disk.qcow2")
    if os.path.exists(disk):
        sys.exit(f"{disk} exists")
    subprocess.run(
        ["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", template, disk],
        check=True,
    )
    run = os.path.join(out, "run-k6")
    os.makedirs(run, exist_ok=True)
    vars_fd = os.path.join(run, "vars.fd")
    shutil.copyfile(os.path.join(firmware, "AAVMF_VARS.fd"), vars_fd)
    agent = os.path.join(run, "agent.sock")
    argv = [
        "qemu-system-aarch64", "-machine", "virt", "-accel", "tcg", "-cpu", "max",
        "-smp", "4", "-m", "2048M", "-display", "none", "-monitor", "none",
        "-serial", f"file:{os.path.join(run, 'serial.log')}",
        "-drive", f"if=pflash,format=raw,readonly=on,file={os.path.join(firmware, 'AAVMF_CODE.fd')}",
        "-drive", f"if=pflash,format=raw,file={vars_fd}",
        "-chardev", f"socket,id=vagent0,path={agent},server=on,wait=off",
        "-device", "virtio-serial-pci",
        "-device", "virtserialport,chardev=vagent0,name=vmlab.agent.0",
        "-blockdev", f"driver=qcow2,node-name=disk0,file.driver=file,file.filename={disk}",
        "-device", "virtio-blk-pci,drive=disk0",
        "-netdev", "user,id=n0", "-device", "virtio-net-pci,netdev=n0",
    ]
    log("launching " + " ".join(argv))
    vm = subprocess.Popen(argv, stdout=subprocess.DEVNULL,
                          stderr=open(os.path.join(run, "stderr.log"), "wb"),
                          start_new_session=True)
    try:
        client, hello = lib.wait_for_agent(agent, 1800, vm.poll)
        log(f"agent ready: {hello}")
        for step in STEPS:
            log(f"$ {step}")
            result = client.exec(["/bin/sh", "-c", step], 3600, 1800)
            print(result["data"].decode(errors="replace")[-4000:], flush=True)
            print(result["stderr"].decode(errors="replace")[-2000:], flush=True)
            if result["code"] != 0:
                raise SystemExit(f"step exited {result['code']}")
        client.shutdown()
        client.close()
        vm.wait(300)
    finally:
        if vm.poll() is None:
            vm.kill()
            vm.wait()
    with open(os.path.join(target, "template.wcl"), "w") as file:
        file.write(
            'template_meta "debian-13-16k" {\n  arch = "aarch64"\n'
            f'  version = "{VERSION}"\n'
            f'  origin = "{template} with linux-image-arm64-16k (disk16k.py)"\n}}\n'
        )
    log(f"done: {disk}")


if __name__ == "__main__":
    main()
