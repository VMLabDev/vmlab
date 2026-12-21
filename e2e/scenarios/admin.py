"""Host-wide administration: the `vmlab lab` verbs against a running lab, the
supervisor's own lifecycle, and an emulated aarch64 guest.
An x86_64 scratch VM on vmlab-hv exercises the lab verbs; the aarch64 guest
has a lab of its own, which automatic selection puts on vmlab-hv's emulator
on a vmlab run, and a QEMU run pins to QEMU, since QEMU runs no x86 guest
and that guest is all it has (PRD §22).
"""

import json
import os
import pathlib
import shutil
import subprocess
import time

from harness import WORK, redact_osk
from scenarios.core import machine_pid, sh

LAB = "e2e-admin"
QEMU_NAME = f"vmlab:{LAB}/arm01"


def pids(pattern: str) -> list[int]:
    p = subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True)
    return [int(x) for x in p.stdout.split()]


def alive(pid: int) -> bool:
    """Running, as opposed to gone or a zombie nobody has reaped yet (the
    container's PID 1 does not reap, so an exited daemon lingers as `Z`)."""
    try:
        stat = pathlib.Path(f"/proc/{pid}/stat").read_text()
    except FileNotFoundError:
        return False
    return stat.rsplit(")", 1)[1].split()[0] != "Z"


def argv_of(pid: int) -> list[str]:
    return [redact_osk(arg) for arg in pathlib.Path(f"/proc/{pid}/cmdline").read_text().split("\0")]


def listed(h) -> dict[str, str]:
    """`vmlab lab list` as name → state."""
    rows = h.vmlab("lab", "list").out.splitlines()
    return {c[0]: c[1] for c in (r.split() for r in rows[1:]) if len(c) >= 2}


ROOTS = "e2e-roots"


def two_roots(h):
    """Two checkouts declaring one lab name (ADR-0011): only one holds the
    name, the other is refused by name everywhere — `status` included
    (#148) — and a full `down` releases the name so the other can `up` with
    the clones it was handed (#142), or `vmlab lab move` hands them over
    (#143)."""
    with h.lab("admin-roots", under="a") as a, h.lab("admin-roots", under="b") as b:
        h.vmlab("up", cwd=a, timeout=300)
        st = h.vmlab("status", cwd=b, check=False)
        dn = h.vmlab("down", cwd=b, check=False, timeout=120)
        still = bool(machine_pid(ROOTS, "blank"))
        h.ok(
            "lab.status.conflict",
            st.code == 5 and str(a) in st.text and "blank" not in st.out
            and dn.code == 5 and still,
            f"status in b: exit {st.code} {st.text.strip()[:160]!r}; "
            f"down in b: exit {dn.code}, a's VM still running={still}",
        )

        def release():
            h.vmlab("down", cwd=a, timeout=300)
            # Checked at once: the release waits for the daemon to go.
            assert not [p for p in pids(f"__labd --lab {ROOTS} ") if alive(p)], "a's daemon outlived `down`"
            assert ROOTS not in listed(h), h.vmlab("lab", "list").out
            # b takes over a's provisioned disks, as a moved worktree would.
            shutil.rmtree(b / ".vmlab", ignore_errors=True)
            (a / ".vmlab").rename(b / ".vmlab")
            up = h.vmlab("up", cwd=b, timeout=300, check=False)
            assert up.code == 0, up.text
            rows = h.vmlab("lab", "list").out
            assert listed(h).get(ROOTS) == "running" and str(b) in rows, rows
            back = h.vmlab("status", cwd=a, check=False)
            assert back.code == 5 and str(b) in back.text, back.text
            # By name from anywhere, the other remedy the conflict names.
            h.vmlab("lab", "stop", ROOTS, cwd=WORK, timeout=300)
            assert ROOTS not in listed(h), h.vmlab("lab", "list").out
            return True

        h.check(
            "lab.down.release",
            release,
            "down in a reaped the daemon and unlisted the lab; b came up on a's disks; "
            "status in a was then refused naming b; lab stop by name released it",
        )

        def move():
            # b holds the working data now and the name is released, so the
            # move back to a has to be told where the lab lives (#143).
            disk = b / ".vmlab" / "vms" / "blank" / "disk0.qcow2"
            inode = disk.stat().st_ino
            unknown = h.vmlab("lab", "move", ROOTS, cwd=a, check=False)
            assert unknown.code == 1 and "--from" in unknown.text, unknown.text
            mv = h.vmlab("lab", "move", ROOTS, "--from", str(b), cwd=a, check=False, timeout=120)
            assert mv.code == 0 and f"now lives in {a}" in mv.out, mv.text
            # One filesystem: the clone was renamed, not rebuilt or copied.
            moved = a / ".vmlab" / "vms" / "blank" / "disk0.qcow2"
            assert not (b / ".vmlab").exists() and moved.stat().st_ino == inode, mv.text
            rows = h.vmlab("lab", "list").out
            assert ROOTS in rows and str(a) in rows, rows
            up = h.vmlab("up", cwd=a, timeout=300, check=False)
            assert up.code == 0, up.text
            busy = h.vmlab("lab", "move", ROOTS, cwd=b, check=False)
            assert busy.code == 5 and "still has machines running" in busy.text, busy.text
            assert machine_pid(ROOTS, "blank"), "the refused move stopped a's VM"
            h.vmlab("down", cwd=a, timeout=300)
            return True

        h.check(
            "lab.move",
            move,
            "lab move without --from on a released lab asked for it; with --from it renamed "
            "b's clone into a and registered a; a came up on it; a move while it ran exited 5",
        )


def down_isolation(h, attempts=1):
    """Exercise a lab-scoped release with a live peer on the same supervisor.

    In #324 the peer's daemon and the shared supervisor received termination
    signals. Check the peer's guest boot ID so a restart cannot pass.
    """
    with h.lab("admin-down-a") as a, h.lab("admin-down-b") as b:
        h.vmlab("up", cwd=b)
        h.wait_ready(b, "guest")
        boot = sh(h, b, "guest", "cat /proc/sys/kernel/random/boot_id").out.strip()
        assert boot, "lab B returned no boot ID"

        for attempt in range(1, attempts + 1):
            h.vmlab("up", cwd=a)
            h.vmlab("down", cwd=a)
            labs = listed(h)
            assert "e2e-down-a" not in labs, f"attempt {attempt}: lab A is still registered"
            assert labs.get("e2e-down-b") == "running", f"attempt {attempt}: {labs}"
            peer = sh(h, b, "guest", "cat /proc/sys/kernel/random/boot_id", timeout=30)
            assert peer.out.strip() == boot, f"attempt {attempt}: lab B rebooted"
            h.log.write(f"Down isolation attempt {attempt}/{attempts} passed\n")
    return True


INSTANCES = "e2einst"


def instances_and_restart(h):
    """Issue #2507: `lab.instances.isolation` and `daemon.restart`.

    Two instances of one lab file, each in a directory of its own, each with
    a VM and the smbd of its SMB share. Instance B's lab daemon is killed,
    which leaves its VM and its smbd running with no daemon, and B is started
    again: that start reaps B's orphans. It once asked B's smbd to end with
    SIGTERM, which smbd passes on to its process group, vmlabd's, and vmlabd
    then released every lab. Instance A's guest must keep its boot ID and
    vmlabd its pid.

    Then vmlabd itself gets SIGTERM. It exits and leaves both labs running;
    the next vmlabd, auto-started by the CLI, lists both running, and both
    guests answer with their boot IDs unchanged.
    """
    env = {i: {"VMLAB_INSTANCE": i} for i in ("a", "b", "c")}
    # A declared name with no hyphen takes the instance as it is.
    name = {i: f"{INSTANCES}-{i}" for i in env}

    def boot_id(lab, i, **kw):
        out = sh(h, lab, "guest", "cat /proc/sys/kernel/random/boot_id", env=env[i], **kw).out.strip()
        assert out, f"instance {i} returned no boot ID"
        return out

    def wait_ready(lab, i):
        h.wait_until(
            lambda: "ready=yes" in h.vmlab("status", "-v", cwd=lab, env=env[i], check=False).out,
            timeout=300, interval=2, what=f"instance {i}'s guest to report ready")

    def supervisor():
        sup = [p for p in pids("__supervisord") if alive(p)]
        assert len(sup) == 1, f"supervisor pids {sup}"
        return sup[0]

    with h.lab("admin-instances", under="inst-a") as a, h.lab("admin-instances", under="inst-b") as b, \
            h.lab("admin-instances", under="inst-c") as c:
        labs = {"a": a, "b": b}
        try:
            for i, lab in labs.items():
                h.vmlab("up", cwd=lab, env=env[i], timeout=300)
                wait_ready(lab, i)
            boots = {i: boot_id(lab, i) for i, lab in labs.items()}
            sup = supervisor()

            def isolation():
                daemons = [p for p in pids(f"__labd --lab {name['b']} ") if alive(p)]
                assert len(daemons) == 1, f"instance b's lab daemons: {daemons}"
                smbd = [p for p in pids(f"smbd .*{b}/") if alive(p)]
                assert smbd, "instance b runs no smbd"
                os.kill(daemons[0], 9)
                h.wait_until(lambda: not alive(daemons[0]), timeout=30, what="instance b's lab daemon to die")
                h.vmlab("up", cwd=b, env=env["b"], timeout=300)
                assert alive(sup) and supervisor() == sup, "vmlabd was restarted by instance b's start"
                state = listed(h)
                assert state.get(name["a"]) == "running", state
                assert state.get(name["b"]) == "running", state
                assert boot_id(a, "a", timeout=30) == boots["a"], "instance a's guest rebooted"
                return True

            h.check("lab.instances.isolation", isolation,
                    "a start that reaped instance b's orphans left instance a's guest and vmlabd running")

            def destroy_stale():
                # Instance c is a stale lab of the same project: its lab daemon
                # died and left its guest and smbd running. Destroying it reaps
                # them while instances a and b run (the operator's report on
                # #2507: a destroy ended vmlabd as the start did).
                wait_ready(b, "b")
                before = {i: boot_id(lab, i) for i, lab in labs.items()}
                h.vmlab("up", cwd=c, env=env["c"], timeout=300)
                wait_ready(c, "c")
                sup = supervisor()
                daemons = [p for p in pids(f"__labd --lab {name['c']} ") if alive(p)]
                assert len(daemons) == 1, f"instance c's lab daemons: {daemons}"
                assert [p for p in pids(f"smbd .*{c}/") if alive(p)], "instance c runs no smbd"
                os.kill(daemons[0], 9)
                h.wait_until(lambda: not alive(daemons[0]), timeout=30, what="instance c's lab daemon to die")
                h.vmlab("destroy", "--discard-guest-changes", cwd=c, env=env["c"], timeout=300)
                assert alive(sup) and supervisor() == sup, "vmlabd was restarted by instance c's destroy"
                left = [p for p in pids(f"smbd .*{c}/") + pids(f"{name['c']}/vms/guest/") if alive(p)]
                assert not left, f"instance c's destroy left its processes running: {left}"
                state = listed(h)
                assert name["c"] not in state, state
                for i, lab in labs.items():
                    assert state.get(name[i]) == "running", state
                    assert boot_id(lab, i, timeout=30) == before[i], f"instance {i}'s guest rebooted"
                return True

            h.check("lab.instances.destroy", destroy_stale,
                    "destroying a stale instance with orphans left instances a and b and vmlabd running")

            def restart():
                wait_ready(b, "b")
                before = {i: boot_id(lab, i) for i, lab in labs.items()}
                daemons = {i: [p for p in pids(f"__labd --lab {name[i]} ") if alive(p)] for i in labs}
                old = supervisor()
                os.kill(old, 15)
                h.wait_until(lambda: not alive(old), timeout=60, what="vmlabd to exit on SIGTERM")
                for i, ds in daemons.items():
                    assert ds and all(alive(p) for p in ds), f"instance {i}'s lab daemon ended with vmlabd"
                # `lab list` reads a running supervisor only; start the next
                # one as the next `up` or `exec` would.
                h.vmlab("daemon", "start")
                assert supervisor() != old, "no new vmlabd"
                state = listed(h)
                assert state.get(name["a"]) == "running", state
                assert state.get(name["b"]) == "running", state
                for i, lab in labs.items():
                    assert boot_id(lab, i, timeout=30) == before[i], f"instance {i}'s guest rebooted"
                return True

            h.check("daemon.restart", restart,
                    "after SIGTERM vmlabd exited, both instances kept their guests, and the next vmlabd listed both running")
        finally:
            for i, lab in {**labs, "c": c}.items():
                h.run(["vmlab", "destroy", "--discard-guest-changes"], cwd=lab, env=env[i],
                      check=False, timeout=300)


def emulated_aarch64(h):
    """`arch.emulated`: the aarch64 and riscv64 guests of `admin-lab`, in a
    lab of their own. A vmlab run leaves them to automatic selection, which
    puts the aarch64 guests on vmlab-hv's emulated `virt` machine (PRD §22,
    phase 3d), whose virtio GPU the firmware draws on, and the riscv64 guest
    on its emulated riscv64 `virt` machine (§22.7, phase 3b), to the UEFI
    shell on the serial console and on its virtio GPU (#1442). A QEMU run pins the aarch64 guest
    to QEMU under TCG, the troubleshooting route, which draws a screen too,
    and starts no riscv64 guest."""
    with h.lab("admin-lab") as lab:

        def on_vmlab_hv():
            h.vmlab("up", cwd=lab, timeout=300)
            pid = machine_pid(LAB, "arm01")
            assert pid, "no vmlab-hv process for arm01"
            assert pathlib.Path(argv_of(int(pid))[0]).name == "vmlab-hv", argv_of(int(pid))
            assert not [p for p in pids(QEMU_NAME) if alive(p)], "arm01 also has a QEMU process"
            desc = json.loads(machine_json(LAB, "arm01").read_text())
            assert (desc["arch"], desc["accel"], desc.get("machine")) == ("aarch64", "tcg", "virt"), desc
            boot = desc["boot"]
            # vmlab's own AAVMF: the image carries no qemu-efi-aarch64.
            assert boot["firmware"] == "aavmf", boot
            assert boot["code"] == "/usr/share/vmlab/guest/firmware/aarch64/AAVMF_CODE.fd", boot
            assert desc["display"]["device"] == "virtio-gpu", desc["display"]
            assert desc.get("tablet") and desc.get("usb_keyboard"), desc
            h.wait_until(lambda: "UEFI" in h.vmlab("logs", "arm01", "-n", "200", cwd=lab, check=False).out,
                         timeout=180, what="the aarch64 firmware on the serial console")
            png = WORK / "arm01.png"
            png.unlink(missing_ok=True)
            h.vmlab("vm", "screenshot", "arm01", str(png), cwd=lab)
            data = png.read_bytes()
            assert data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) > 1000, f"{len(data)} bytes"
            # Up to 8 vCPUs no `gic` key: vmlab-hv's GICv2, and the
            # description an existing machine's snapshots know.
            assert desc["vcpus"] == 1 and "gic" not in desc, desc
            # More than 8 vCPUs: the GICv3 with its ITS (phase-aarch64-v8x V8).
            assert machine_pid(LAB, "arm16"), "no vmlab-hv process for arm16"
            big = json.loads(machine_json(LAB, "arm16").read_text())
            assert (big["vcpus"], big.get("gic")) == (16, "v3"), big
            h.wait_until(lambda: "UEFI" in h.vmlab("logs", "arm16", "-n", "200", cwd=lab, check=False).out,
                         timeout=180, what="the 16-vCPU aarch64 firmware on the serial console")
            riscv64()
            return True

        def riscv64():
            # The riscv64 leg (phase 3b O7): vmlab-hv, never QEMU, on the
            # bundled OpenSBI and EDK2 RISCV_VIRT.
            pid = machine_pid(LAB, "rv01")
            assert pid, "no vmlab-hv process for rv01"
            assert pathlib.Path(argv_of(int(pid))[0]).name == "vmlab-hv", argv_of(int(pid))
            assert not [p for p in pids("qemu-system-riscv64") if alive(p)], "a qemu-system-riscv64 runs"
            desc = json.loads(machine_json(LAB, "rv01").read_text())
            assert (desc["arch"], desc["accel"], desc.get("machine")) == ("riscv64", "tcg", "virt"), desc
            boot = desc["boot"]
            fw = "/usr/share/vmlab/guest/firmware/riscv64"
            assert boot["firmware"] == "riscv_virt", boot
            assert boot["code"] == f"{fw}/RISCV_VIRT_CODE.fd", boot
            assert boot["sbi"] == f"{fw}/fw_dynamic.bin", boot
            # The display (#1442): a 2D virtio-gpu, and the xHCI of the
            # tablet and the keyboard.
            assert desc["display"]["device"] == "virtio-gpu", desc["display"]
            assert desc.get("tablet") and desc.get("usb_keyboard"), desc
            assert desc["vcpus"] == 1, desc

            def shell():
                out = h.vmlab("logs", "rv01", "-n", "2000", cwd=lab, check=False).out
                return "OpenSBI" in out and "UEFI Interactive Shell" in out and "Shell>" in out

            h.wait_until(shell, timeout=300, what="OpenSBI and the riscv64 UEFI shell on the serial console")
            # The firmware draws its shell on the virtio GPU too.
            png = WORK / "rv01.png"
            png.unlink(missing_ok=True)
            h.vmlab("vm", "screenshot", "rv01", str(png), cwd=lab)
            data = png.read_bytes()
            assert data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) > 1000, f"{len(data)} bytes"

        def on_qemu():
            # arm16 stays down: QEMU's `virt` argv has the GICv2 of 8 vCPUs.
            h.vmlab("up", "arm01", cwd=lab, timeout=300)
            qemu = [p for p in pids(QEMU_NAME) if alive(p)]
            assert qemu, "no QEMU process for arm01"
            argv = argv_of(qemu[0])
            assert argv[0].endswith("qemu-system-aarch64"), argv[0]
            assert "tcg" in argv[argv.index("-accel") + 1], argv
            # vmlab's own AAVMF: the image carries no qemu-efi-aarch64.
            assert any(a.startswith("if=pflash") and "/usr/share/vmlab/guest/firmware/aarch64/AAVMF_CODE.fd" in a
                       for a in argv), [a for a in argv if "pflash" in a]
            # The firmware is aarch64 code running under emulation: it has to
            # get as far as drawing its shell before the screen means anything.
            h.wait_until(lambda: "UEFI" in h.vmlab("logs", "arm01", "-n", "200", cwd=lab, check=False).out,
                         timeout=120, what="the aarch64 firmware on the serial console")
            png = WORK / "arm01.png"
            png.unlink(missing_ok=True)
            h.vmlab("vm", "screenshot", "arm01", str(png), cwd=lab)
            data = png.read_bytes()
            assert data[:8] == b"\x89PNG\r\n\x1a\n" and len(data) > 1000, f"{len(data)} bytes"
            return True

        # Inside the check, so a guest that does not come up fails this
        # feature and not the rest of the scenario.
        if h.hypervisor == "qemu":
            h.check("arch.emulated", on_qemu,
                    "qemu-system-aarch64 -accel tcg; the bundled AAVMF reached its UEFI shell on serial; "
                    "vm screenshot wrote a PNG")
        else:
            h.check("arch.emulated", on_vmlab_hv,
                    "vmlab-hv's emulated virt machine on the bundled AAVMF reached UEFI on serial; "
                    "no QEMU; vm screenshot of its virtio GPU wrote a PNG; "
                    "a 16-vCPU machine got the GICv3 and reached UEFI on serial; "
                    "a riscv64 machine on vmlab-hv reached OpenSBI and the UEFI shell on serial, "
                    "no qemu-system-riscv64; vm screenshot of its virtio GPU wrote a PNG")
        # Both labs are `e2e-admin`: this one goes before the next comes up.
        h.destroy(lab)


def machine_json(lab: str, vm: str) -> pathlib.Path:
    """The machine description vmlab wrote for a vmlab-hv machine."""
    run = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    return run / "vmlab" / "labs" / lab / "vms" / vm / "machine.json"


def run(h):
    emulated_aarch64(h)
    if h.hypervisor == "qemu":
        # QEMU runs no x86 guest: the aarch64 guest is all a QEMU run has.
        return
    vm = "blank"
    with h.lab("admin-hv") as lab:
        h.vmlab("up", cwd=lab, timeout=300)

        # -- lab verbs -------------------------------------------------------
        h.check("lab.list",
                lambda: listed(h).get(LAB) == "running" and str(lab) in h.vmlab("lab", "list").out,
                "e2e-admin listed running with its directory")
        h.check("lab.info",
                lambda: vm in (i := h.vmlab("lab", "info", LAB).out) and str(lab) in i,
                f"names {vm} and the lab directory")

        refused = h.vmlab("lab", "restart", LAB, check=False)
        refused_ok = refused.code != 0 and "still has machines running" in refused.text

        def stop():
            h.vmlab("lab", "stop", LAB, timeout=300)
            h.wait_until(lambda: not machine_pid(LAB, vm), timeout=60,
                         what=f"{vm}'s hypervisor process to exit")
            # A full stop by name is a full `down`: the daemon is reaped and
            # the name released (#142), checked at once since the release
            # waits for the daemon.
            assert not [p for p in pids(f"__labd --lab {LAB} ") if alive(p)], "the lab daemon outlived `lab stop`"
            assert LAB not in listed(h), h.vmlab("lab", "list").out
            assert (lab / ".vmlab" / "vms" / vm).exists(), "clones were not retained"
            return True

        h.check("lab.stop", stop, "hypervisor exited, the lab daemon reaped and the lab unlisted, clone retained")

        def restart():
            before = [p for p in pids(f"__labd --lab {LAB}") if alive(p)]
            # From the lab's directory: the stop released the registration,
            # so the directory is what says where the lab lives.
            r = h.vmlab("lab", "restart", LAB, cwd=lab)
            assert "restarted" in r.out, r.out
            after = [p for p in pids(f"__labd --lab {LAB}") if alive(p)]
            assert after and set(after) != set(before), f"labd pids {before} -> {after}"
            assert vm in h.vmlab("lab", "info", LAB).out
            return True

        h.ok("lab.restart", refused_ok and h.check("lab.restart", restart),
             f"refused while running ({refused.text.strip()[:90]!r}); after stop a new lab daemon answers")

        # `destroy` returns only once the lab daemon and everything it owns
        # have gone, so an `up` straight after it starts clean.
        def destroy_then_up():
            h.vmlab("destroy", cwd=lab, timeout=300)
            left = [p for p in pids(f"__labd --lab {LAB} ") if alive(p)]
            assert not left, f"destroy returned with the lab daemon still running: {left}"
            assert LAB not in listed(h), h.vmlab("lab", "list").out
            h.vmlab("up", cwd=lab, timeout=300)
            assert listed(h).get(LAB) == "running", h.vmlab("lab", "list").out
            return True

        h.check("lab.destroy", destroy_then_up,
                "destroy returned with the lab daemon gone and the lab unlisted; an immediate up succeeded")

        def destroy_named():
            h.vmlab("lab", "destroy", LAB, cwd=WORK, timeout=300)
            # Checked at once, not polled: the release waits for the daemon.
            assert LAB not in listed(h), h.vmlab("lab", "list").out
            assert not (lab / ".vmlab").exists(), "the lab's .vmlab survived"
            return True

        h.check("lab.destroy.named", destroy_named, "destroyed by name from outside the lab: gone from list, .vmlab removed")

    two_roots(h)
    h.check("lab.down.isolation", lambda: down_isolation(h),
            "down released lab A while lab B's same-named guest kept its boot ID")
    instances_and_restart(h)

    # -- the supervisor ---------------------------------------------------------
    def daemon():
        # Give the destroyed lab's daemon time to go, so the stop is the
        # supervisor's alone.
        h.wait_until(lambda: not [p for p in pids("__labd") if alive(p)], timeout=60, what="lab daemons to exit")
        h.vmlab("daemon", "start")
        s = h.vmlab("daemon", "status").out
        assert "vmlabd" in s and "not running" not in s, s
        sup = [p for p in pids("__supervisord") if alive(p)]
        assert len(sup) == 1, f"supervisor pids {sup}"
        h.vmlab("daemon", "stop")
        # Checked at once, not polled: `stop` returns only once it is gone.
        assert not alive(sup[0]), "the supervisor outlived `vmlab daemon stop`"
        assert "not running" in h.vmlab("daemon", "status").out
        h.vmlab("daemon", "start")
        s = h.vmlab("daemon", "status").out
        assert "not running" not in s and [p for p in pids("__supervisord") if alive(p)], s
        return True

    h.check("daemon.lifecycle", daemon,
            "status running; stop returned with the supervisor already gone; status not running; start brought it back")
