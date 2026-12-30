"""The sound of a recording (§11.1) from a Windows guest on the Intel HDA: the
measurements of `record_sound`, without the restarts.

The tone program paints the screen, so it runs on the desktop of the autologon
login, through a task of the Task Scheduler. The template is copied from
`VMLAB_E2E_LEGACY_STORE`, as the legacy guests are.
"""

import time

from harness import ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.record_sound import cuts_in_step, heard, in_step

FEATURE = "record.sound.windows"
TEMPLATE = "x86_64/windows-11/26100.1742.11"
M = "win"
GUEST = r"C:\Users\Public\tone"


def run(h):
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        h.ok(FEATURE, False, str(error))
        return
    with h.lab("record-sound-windows") as lab:
        rec = lab / "rec"
        rec.mkdir()

        def system(*argv, check=True):
            return h.vmlab("exec", "--user", "SYSTEM", M, "--", *argv, cwd=lab, check=check, timeout=180)

        def result(name):
            r = system("cmd.exe", "/c", "type", rf"{GUEST}\{name}", check=False)
            return r.out.strip() if r.code == 0 else ""

        def tone(seconds, every, name):
            command = (rf"powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden "
                       rf"-File {GUEST}\tone.ps1 {seconds} {every} {GUEST}\{name}")
            system("schtasks.exe", "/create", "/f", "/tn", "tone", "/sc", "once", "/st", "23:59",
                   "/ru", "dev", "/it", "/tr", command)
            system("schtasks.exe", "/run", "/tn", "tone")
            h.wait_until(lambda: result(name), timeout=seconds + 120, interval=1, what="the tone to end")
            assert result(name) == "done", f"the tone program {result(name)}"
            return len(range(1, seconds, every))

        def record(name, *options):
            h.vmlab("record", "start", M, "-o", str(rec / name), *options, cwd=lab)

        def stop():
            h.vmlab("record", "stop", M, cwd=lab)

        def start():
            h.vmlab("up", cwd=lab, timeout=3600)
            h.wait_ready(lab, M, timeout=900)
            h.wait_until(lambda: "explorer.exe" in system("tasklist.exe", "/fi", "imagename eq explorer.exe",
                                                          check=False).out.lower(),
                         timeout=600, interval=3, what="the desktop of the autologon login")
            system("cmd.exe", "/c", "mkdir", GUEST)
            h.vmlab("cp", str(lab / "guest/tone.ps1"), rf"{M}:{GUEST}\tone.ps1", cwd=lab)
            # The first run compiles the program and wakes the audio service.
            tone(2, 5, "warm.txt")
            time.sleep(10)

        def whole():
            record("tone.mp4")
            count = tone(20, 5, "whole.txt")
            stop()
            in_step(h, rec / "tone.mp4", count)
            _, stretches, breaks = heard(rec / "tone.mp4")
            assert len(stretches) == 1 and not breaks, f"sound {stretches}, breaks {breaks}"
            length = stretches[0][1] - stretches[0][0]
            assert abs(length - 20) < 0.05, f"{length:.3f} s of sound, not 20"

        def cuts():
            record("cuts.mp4", "--compress-idle=2", "--timeline")
            count = tone(6, 10, "first.txt")
            time.sleep(12)
            count += tone(6, 10, "second.txt")
            time.sleep(12)
            stop()
            cuts_in_step(h, rec / "cuts.mp4", count, [6, 6])

        if not h.check(FEATURE, start, "a Windows 11 desktop plays the first tone"):
            return
        h.check(FEATURE, whole, "a tone of 20 s without a break, within 80 ms of the picture")
        h.check(FEATURE, cuts, "with `--compress-idle` the silence between two tones is cut out of both tracks")
