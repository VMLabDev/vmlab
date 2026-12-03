"""A Raspberry Pi 4B machine (phase raspi RC8): a template built from the
published Raspberry Pi OS Lite image, a lab VM on it that reaches agent
readiness through the board's UART, and `apt update` through the lab's NAT.

The template build fetches the image (about 500 MiB), writes the agent's
first-boot files to its boot partition and boots it on vmlab-hv's emulator
until cloud-init has installed the agent, so the scenario runs only on a
vmlab-hv run.
"""

from harness import E2E, ScenarioFailed

FEATURE = "vm.raspi"
TEMPLATE = "aarch64/e2e-raspios"


def has_template(h) -> bool:
    listed = h.vmlab("template", "list", check=False).out
    return "e2e-raspios" in listed


def exercise(h, lab) -> bool:
    if not has_template(h):
        built = h.vmlab("template", "build", "--version", "1.0.0", cwd=E2E / "templates" / "raspi",
                        timeout=3600, check=False)
        if built.code != 0 or not has_template(h):
            raise ScenarioFailed(f"the Raspberry Pi template did not build: {built.text.strip()[-400:]}")
    h.vmlab("validate", cwd=lab)
    h.vmlab("up", cwd=lab, timeout=1800)
    try:
        line = h.machine_line(lab, "pi")
        if "hypervisor=vmlab" not in line:
            raise ScenarioFailed(f"pi does not run on vmlab-hv: {line}")
        h.wait_ready(lab, "pi", timeout=1200)
        model = h.vmlab("exec", "pi", "--", "cat", "/proc/device-tree/model", cwd=lab).out
        if "Raspberry Pi 4 Model B" not in model:
            raise ScenarioFailed(f"the guest's tree names {model!r}")
        cores = h.vmlab("exec", "pi", "--", "nproc", cwd=lab).out.strip()
        if cores != "4":
            raise ScenarioFailed(f"nproc gave {cores!r}")
        h.log.write(f"[raspi] {model.strip(chr(0)).strip()}, {cores} cores, on vmlab-hv\n")
        # The UART agent can answer before the guest installs its DHCP route.
        h.wait_until(
            lambda: h.vmlab("exec", "pi", "--", "ip", "-4", "route", "show", "default", cwd=lab).out.strip(),
            what="the Pi's IPv4 default route from DHCP",
        )
        # The Lite image has limited disk space. Fetch package indexes without
        # translation indexes, and fail even on transient fetch errors.
        h.vmlab("exec", "pi", "--", "apt", "-o", "Acquire::Languages=none",
                "-o", "APT::Update::Error-Mode=any", "update", cwd=lab)
        return True
    finally:
        h.vmlab("down", cwd=lab, check=False, timeout=300)


def run(h):
    if h.hypervisor != "vmlab":
        h.skip(FEATURE, "a board machine runs on vmlab-hv only")
        return
    with h.lab("raspi") as lab:
        h.check(FEATURE, lambda: exercise(h, lab),
                "template from the published image, agent readiness on the board's UART, apt update through NAT")
