"""The Apple M1 machine (phase asahi, card Z15): a lab VM with `board =
"j274"` boots the m1n1 Mach-O it names on vmlab-hv's emulator, reaches agent
readiness through the second serial port, and runs `vmlab exec`.

The suite cannot make the Mach-O: `hv/scripts/asahi-linux.sh <dir> <m1n1>
z15 <agent>` builds it from pinned sources (m1n1 v1.9.9, Linux, busybox and
the aarch64 vmlab-agent). `VMLAB_E2E_ASAHI_M1N1` names it; without it the
feature skips, naming what is missing.
"""

import os
import pathlib
import shutil

from harness import ScenarioFailed

FEATURE = "vm.asahi"
VARIABLE = "VMLAB_E2E_ASAHI_M1N1"


def exercise(h, lab, m1n1: pathlib.Path) -> bool:
    shutil.copyfile(m1n1, lab / "m1n1.macho")
    h.vmlab("validate", cwd=lab)
    h.vmlab("up", cwd=lab, timeout=1800)
    try:
        line = h.machine_line(lab, "mac")
        if "hypervisor=vmlab" not in line:
            raise ScenarioFailed(f"mac does not run on vmlab-hv: {line}")
        h.wait_ready(lab, "mac", timeout=1200)
        model = h.vmlab("exec", "mac", "--", "cat", "/sys/firmware/devicetree/base/model", cwd=lab).out
        if "Mac mini" not in model:
            raise ScenarioFailed(f"the guest's tree names {model!r}")
        port = h.vmlab("exec", "mac", "--", "cat", "/sys/firmware/devicetree/base/chosen/vmlab,agent-uart",
                       cwd=lab).out
        if "serial@235208000" not in port:
            raise ScenarioFailed(f"the agent's port is {port!r}")
        cores = h.vmlab("exec", "mac", "--", "nproc", cwd=lab).out.strip()
        if cores != "4":
            raise ScenarioFailed(f"nproc gave {cores!r}")
        h.log.write(f"[asahi] {model.strip(chr(0)).strip()}, {cores} cores, agent on {port.strip(chr(0))}\n")
        return True
    finally:
        h.vmlab("down", cwd=lab, check=False, timeout=300)


def run(h):
    if h.hypervisor != "vmlab":
        h.skip(FEATURE, "a board machine runs on vmlab-hv only")
        return
    given = os.environ.get(VARIABLE)
    if not given or not pathlib.Path(given).is_file():
        h.skip(FEATURE, f"set {VARIABLE} to the Mach-O of hv/scripts/asahi-linux.sh's stage z15")
        return
    with h.lab("asahi") as lab:
        h.check(FEATURE, lambda: exercise(h, lab, pathlib.Path(given)),
                "m1n1 on the Apple M1 machine, agent readiness on the second serial port, exec")
