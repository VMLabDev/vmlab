"""A per-VM boot logo (card #2887): `boot_logo` on a SeaBIOS VM replaces the
vmlab logo at power-on, read from the screen through the recorder's frame
scan and OCR, as `record` reads the vmlab logo. A snapshot keeps the logo
the VM booted, and a restore brings it back after the file has changed.

Card #2888: vmlab's EDK2 builds read the logo from fw_cfg. An OVMF VM
(x86_64) and an AAVMF VM (aarch64), each on a blank disk, show KESTREL in
place of the vmlab logo, and an OVMF VM without `boot_logo` shows the vmlab
logo compiled into the firmware."""

import contextlib
import re
import shutil
import subprocess
import time

from harness import RESULTS

from scenarios.record import LOGO, early_frames, ocr, png_read

OWNED = [
    "vm.boot_logo", "vm.boot_logo.snapshot", "vm.boot_logo.ovmf", "vm.boot_logo.ovmf.default",
    "vm.boot_logo.aavmf",
]
VM = "logo"
# How much of each recording from power-on is read. A blank disk ends in
# SeaBIOS's "No bootable device" screen within a few seconds.
WINDOW = 25.0


def boot_texts(h, lab, name: str):
    """The upper-cased OCR text of every distinct lit frame of the first
    WINDOW seconds after the VM's power-on, as (time, text)."""
    video = lab / "rec" / f"{name}.mp4"
    h.vmlab("up", VM, "--record", f"{VM}={video}", cwd=lab, timeout=300)
    h.wait_until(
        lambda: "bootable" in h.vmlab("vm", "ocr", VM, cwd=lab, check=False).out,
        timeout=90, interval=3, what="SeaBIOS's boot failure screen",
    )
    h.vmlab("record", "stop", VM, cwd=lab)
    h.vmlab("vm", "stop", VM, "--force", cwd=lab, timeout=120)
    texts = []
    with contextlib.closing(early_frames(video, WINDOW, lab / "rec" / f"{name}.frames")) as frames:
        for at, png in frames:
            _, _, rows = png_read(png, step=8)
            if sum(1 for row in rows for px in row if max(px) > 60) <= 20:
                continue
            texts.append((at, ocr(png).upper()))
    return texts


def centre_ocr(png) -> str:
    """OCR of the middle half of a frame's height, where EDK2 centres its
    logo: the firmware prints its boot messages over the logo from the top
    line down, and tesseract reads a frame of both as the messages alone."""
    crop = png.with_name(png.stem + ".centre.png")
    subprocess.run(
        ["ffmpeg", "-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i", str(png),
         "-vf", "crop=iw:ih/2:0:ih/4", str(crop)],
        check=True, capture_output=True,
    )
    return ocr(crop)


# The lit frames of each EDK2 boot kept with the results, for a failure.
KEPT_FRAMES = 24


def firmware_texts(h, lab, vm: str, name: str, patience: float):
    """The upper-cased OCR text of every distinct lit frame from an EDK2
    VM's power-on until its firmware has given up on the blank disk (the
    UEFI shell or the boot manager on the screen), or `patience` seconds."""
    video = lab / "rec" / f"{name}.mp4"
    started = time.monotonic()
    h.vmlab("up", vm, "--record", f"{vm}={video}", cwd=lab, timeout=300)

    def settled():
        text = h.vmlab("vm", "ocr", vm, cwd=lab, check=False).out.upper()
        return any(word in text for word in ("SHELL", "BOOT MANAGER", "BDSDXE"))

    while time.monotonic() - started < patience and not settled():
        time.sleep(3)
    window = time.monotonic() - started + 5
    h.vmlab("record", "stop", vm, cwd=lab)
    h.vmlab("vm", "stop", vm, "--force", cwd=lab, timeout=120)
    texts = []
    kept = RESULTS / "boot_logo" / name
    with contextlib.closing(early_frames(video, window, lab / "rec" / f"{name}.frames")) as frames:
        for at, png in frames:
            _, _, rows = png_read(png, step=8)
            if sum(1 for row in rows for px in row if max(px) > 60) <= 20:
                continue
            if len(texts) < KEPT_FRAMES:
                kept.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(png, kept / f"{at:07.2f}.png")
            texts.append((at, ocr(png).upper()))
            texts.append((at, centre_ocr(png).upper()))
    return texts


def shows(texts, word: str) -> bool:
    return any(re.search(rf"\b{word}\b", text) for _, text in texts)


def vmlab_logo(texts) -> bool:
    """The vmlab logo is the whole text of its frame (see `record.LOGO`):
    the SeaBIOS banner says `-vmlab` too, and does not count."""
    return any(LOGO.fullmatch(text.strip()) for _, text in texts)


def edk2_logo(texts) -> bool:
    """The vmlab logo on an EDK2 screen: a line that is the logo alone, as
    the centre pass reads it also under the firmware's boot messages."""
    return any(
        LOGO.fullmatch(line.strip()) for _, text in texts for line in text.splitlines()
    )


def summary(texts) -> str:
    return "; ".join(f"{at:.2f}s {' | '.join(t.split())[:60]}" for at, t in texts)[:600]


def use(lab, logo: str):
    shutil.copyfile(lab / f"{logo}.png", lab / "logo.png")


def run(h):
    try:
        with h.lab("boot-logo-lab") as lab:
            (lab / "rec").mkdir()
            use(lab, "kestrel")
            first = boot_texts(h, lab, "kestrel")
            h.ok(
                "vm.boot_logo",
                shows(first, "KESTREL") and not vmlab_logo(first),
                f"the boot of a VM with boot_logo = kestrel.png shows KESTREL and not the vmlab "
                f"logo: {summary(first)}",
            )

            # An offline snapshot keeps the logo; the next start of the
            # changed file shows the change; a restore brings KESTREL back.
            h.vmlab("snapshot", "create", "--vm", VM, "kestrel", cwd=lab, timeout=300)
            use(lab, "osprey")
            changed = boot_texts(h, lab, "osprey")
            h.vmlab("snapshot", "restore", "--vm", VM, "kestrel", cwd=lab, timeout=300)
            restored = boot_texts(h, lab, "restored")
            h.ok(
                "vm.boot_logo.snapshot",
                shows(changed, "OSPREY") and shows(restored, "KESTREL")
                and not shows(restored, "OSPREY") and not vmlab_logo(restored),
                f"after logo.png became OSPREY the boot showed it ({summary(changed)}); after "
                f"restoring the snapshot taken with KESTREL the boot showed it again "
                f"({summary(restored)})",
            )

            ovmf = firmware_texts(h, lab, "ovmf", "ovmf", 120)
            h.ok(
                "vm.boot_logo.ovmf",
                shows(ovmf, "KESTREL") and not edk2_logo(ovmf),
                f"the OVMF boot of a VM with boot_logo = kestrel.png shows KESTREL and not the "
                f"vmlab logo: {summary(ovmf)}",
            )
            plain = firmware_texts(h, lab, "ovmf-plain", "ovmf-plain", 120)
            h.ok(
                "vm.boot_logo.ovmf.default",
                edk2_logo(plain) and not shows(plain, "KESTREL"),
                f"the OVMF boot of a VM without boot_logo shows the vmlab logo: {summary(plain)}",
            )
            arm = firmware_texts(h, lab, "arm", "arm", 420)
            h.ok(
                "vm.boot_logo.aavmf",
                shows(arm, "KESTREL") and not edk2_logo(arm),
                f"the AAVMF boot of an aarch64 VM with boot_logo = kestrel.png shows KESTREL and "
                f"not the vmlab logo: {summary(arm)}",
            )
    finally:
        for f in OWNED:
            if f not in h.results:
                h.ok(f, False, "not reached: the scenario stopped before this step")
