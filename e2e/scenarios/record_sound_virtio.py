"""The sound of a recording (§11.1) from a virtio-snd: an aarch64 Linux guest on
vmlab-hv's emulator, with the measurements of `record_sound`.

The template is copied from `VMLAB_E2E_LEGACY_STORE`, as the legacy guests are.
"""

from harness import ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.record_sound import play, put_tone, whole

FEATURE = "record.sound.virtio"
TEMPLATE = "aarch64/alpine-3.23/3.23.10"


def run(h):
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        h.ok(FEATURE, False, str(error))
        return
    with h.lab("record-sound-virtio") as lab:
        video = lab / "rec.mp4"

        def measure():
            h.vmlab("up", cwd=lab, timeout=1800)
            h.wait_ready(lab, "snd", timeout=1200)
            # The image does not load it by itself.
            h.vmlab("exec", "snd", "--", "modprobe", "virtio_snd", cwd=lab)
            h.wait_until(lambda: h.vmlab("exec", "snd", "--", "test", "-e", "/dev/snd/pcmC0D0p", cwd=lab,
                                         check=False).code == 0, timeout=30, what="the sound card of the guest")
            cards = h.vmlab("exec", "snd", "--", "cat", "/proc/asound/cards", cwd=lab).out
            assert "virtio" in cards.lower(), f"the sound cards of the guest: {cards}"
            put_tone(h, lab)
            h.vmlab("record", "start", "snd", "-o", str(video), cwd=lab)
            count = play(h, lab, 20)
            h.vmlab("record", "stop", "snd", cwd=lab)
            whole(h, video, count, 20)

        h.check(FEATURE, measure, "a tone of 20 s without a break, within 80 ms of the picture")
