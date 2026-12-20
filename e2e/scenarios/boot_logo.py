"""A per-VM boot logo (card #2887): `boot_logo` on a SeaBIOS VM replaces the
vmlab logo at power-on, read from the screen through the recorder's frame
scan and OCR, as `record` reads the vmlab logo. A snapshot keeps the logo
the VM booted, and a restore brings it back after the file has changed."""

import contextlib
import re
import shutil

from scenarios.record import LOGO, early_frames, ocr, png_read

OWNED = ["vm.boot_logo", "vm.boot_logo.snapshot"]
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


def shows(texts, word: str) -> bool:
    return any(re.search(rf"\b{word}\b", text) for _, text in texts)


def vmlab_logo(texts) -> bool:
    """The vmlab logo is the whole text of its frame (see `record.LOGO`):
    the SeaBIOS banner says `-vmlab` too, and does not count."""
    return any(LOGO.fullmatch(text.strip()) for _, text in texts)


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
    finally:
        for f in OWNED:
            if f not in h.results:
                h.ok(f, False, "not reached: the scenario stopped before this step")
