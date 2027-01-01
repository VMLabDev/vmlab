"""Server mode (PRD §23, unfinished): `server_sound` with a Windows 11 guest, whose tone
program is that of `record_sound_windows`. The template is copied from
`VMLAB_E2E_LEGACY_STORE`.
"""

import array
import shutil
import time
import wave

from harness import E2E
from scenarios.record_sound_windows import GUEST, TEMPLATE
from scenarios.server_sound import LAB, Pulse, measure, voice
from scenarios.server_commands import want

FEATURE = "server.sound.windows"
RECORDER = E2E / "labs/record-sound-windows"


class Windows:
    lab, name, machine, template = "server-sound-windows", "e2e-server-sound-windows", "win", TEMPLATE
    features = (FEATURE,) * 3

    def files(self, folder: str) -> None:
        shutil.copytree(RECORDER / "scripts", f"{folder}/scripts")
        for name in ("tone.ps1", "task.ps1"):
            shutil.copy(RECORDER / "guest" / name, f"{folder}/guest/{name}")

    def system(self, a, *words: str, check: bool = True, timeout: int = 180):
        return a.named("exec", "--user", "SYSTEM", f"{self.name}/win", "--", *words, check=check, timeout=timeout)

    def done(self, a, name: str, timeout: int) -> None:
        def result() -> str:
            return self.system(a, "cmd.exe", "/c", "type", rf"{GUEST}\{name}", check=False).out.strip()

        a.h.wait_until(result, timeout=timeout, what=f"the tone program's {name}")
        want(result() == "done", f"the tone program: {result()}")

    def script(self, a, name: str, *words: str) -> None:
        self.system(a, "powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", rf"{GUEST}\{name}", *words)

    def ready(self, a) -> None:
        a.ready("win", timeout=900)
        a.h.wait_until(lambda: "explorer.exe" in self.system(a, "tasklist.exe", "/fi", "imagename eq explorer.exe",
                                                             check=False).out.lower(),
                       timeout=600, interval=3, what="the desktop of the autologon login")
        self.system(a, "cmd.exe", "/c", "mkdir", GUEST)
        for name in ("tone.ps1", "task.ps1", "hear.ps1"):
            a.dana("cp", f"guest/{name}", rf"win:{GUEST}\{name}")
        self.script(a, "task.ps1")
        # Windows holds tasks back for some time after the logon.
        self.done(a, "ready.txt", 900)
        self.count = 0
        self.tone(a, 2, 5)
        time.sleep(10)

    def tone(self, a, seconds: int, every: int) -> None:
        self.count += 1
        result = f"{self.count}.txt"
        # The Start menu opens by itself after the first logon, and covers the white screen.
        a.named("vm", "sendkeys", f"{self.name}/win", "esc")
        time.sleep(1)
        # Renamed in the guest, so that the program reads it whole.
        self.system(a, "cmd.exe", "/c", rf"echo {seconds} {every} {result}> {GUEST}\new& "
                                        rf"ren {GUEST}\new request.txt")
        self.done(a, result, seconds + 60)

    def hear(self, a, seconds: int) -> dict:
        self.count += 1
        file = f"{self.count}.wav"
        self.script(a, "hear.ps1", str(seconds), rf"{GUEST}\{file}")
        a.dana("cp", rf"win:{GUEST}\{file}", f"{LAB}/{file}")
        with wave.open(f"{LAB}/{file}") as heard:
            return voice(array.array("h", heard.readframes(heard.getnframes()))[::2])


def run(h):
    measure(h, Windows(), (Pulse(),))
