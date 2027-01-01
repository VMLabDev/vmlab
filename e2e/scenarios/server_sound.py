"""Server mode (PRD §23, unfinished): a machine on a server plays at the client, and
hears the microphone of the client when its user has turned it on in the window.

The accounts are as in `server_client`. The user of the client has a sound server of
their own with virtual devices only: PulseAudio, as WSLg has it, and then PipeWire.
The guest is Ubuntu, copied from `VMLAB_E2E_LEGACY_STORE`, and Windows 11 in the scenario
`server_sound_windows`.

`VMLAB_E2E_SOUND_SECS` sets the length of the long tone (20 s), and
`VMLAB_E2E_SOUND_LINK` the connection, as `tc netem` takes it ("delay 5ms rate 50mbit").
"""

import array
import concurrent.futures
import glob
import json
import math
import os
import pathlib
import shutil
import statistics
import struct
import subprocess
import time
import wave

from harness import E2E, RESULTS
from scenarios.apps_windows import DISPLAY, geometry, host_env, start_x, stop, x
from scenarios.legacy import stage_template
from scenarios.record_sound import RATE, TEMPLATE, TONE, in_step, tones, whole
from scenarios.record_sound_hosts import OFF, PIPEWIRE, SINK
from scenarios.server_commands import Accounts, as_user, want

FEATURES = ["server.sound", "server.sound.cut", "server.sound.microphone"]
LAB = "/home/dana/lab"
STORE = "/home/alice/.local/share/vmlab/templates"
SOUND = "/home/dana/sound"
LISTEN = str(E2E / "labs/server-sound/listen.py")
# The most that the sound of the window may be behind the sound card of the guest, and
# apart from the picture of the window, in seconds. The bars are for a busy host.
BEHIND, APART = 0.150, 0.200
VOICE = pathlib.Path("/tmp/voice.wav")


class Pulse:
    env = {"PULSE_SERVER": f"unix:{SOUND}/pulse", "PULSE_RUNTIME_PATH": f"{SOUND}/run"}

    def start(self, a: Accounts) -> list[subprocess.Popen]:
        null = "module-null-sink sink_name={} rate={} norewinds=1"
        server = a.h.background(as_user(
            "dana", "env", *settings(self), "pulseaudio", "-n", "--daemonize=no", "--exit-idle-time=-1",
            "--use-pid-file=no", "-L", null.format("mic", RATE), "-L", null.format(SINK, RATE),
            "-L", f"module-native-protocol-unix auth-anonymous=1 socket={SOUND}/pulse"))
        a.h.wait_until(lambda: SINK in self.pactl(a, "list", "short", "sinks"), timeout=30, what="PulseAudio")
        self.pactl(a, "set-default-sink", SINK)
        self.pactl(a, "set-default-source", "mic.monitor")
        return [server]

    def pactl(self, a: Accounts, *words: str) -> str:
        return a.h.run(["pactl", *words], env=self.env, check=False).out

    def capture(self, sink: str) -> list[str]:
        return ["parec", "--raw", "--latency-msec=5", f"--device={sink}.monitor", f"--rate={RATE}", "--channels=2",
                "--format=s16le"]

    def play(self) -> list[str]:
        return ["paplay", "--device=mic", str(VOICE)]

    def recorders(self, a: Accounts) -> int:
        """How many programs have the microphone of the client."""
        return len(self.pactl(a, "list", "short", "source-outputs").splitlines())


class PipeWire:
    """Its socket is in the runtime folder of a session, which vmlab does not get here
    because its own sockets would move there. So a script stands for the viewer."""

    env = {"PIPEWIRE_RUNTIME_DIR": SOUND}

    def start(self, a: Accounts) -> list[subprocess.Popen]:
        microphone = PIPEWIRE.replace(SINK, "mic").replace("Audio/Sink", "Audio/Source/Virtual")
        config = pathlib.Path("/home/dana/.config")
        for name, text in (("pipewire/pipewire.conf.d/speaker.conf", PIPEWIRE),
                           ("pipewire/pipewire.conf.d/microphone.conf", microphone),
                           ("wireplumber/wireplumber.conf.d/e2e.conf", "wireplumber.profiles = { main = { %s } }\n" % OFF)):
            (config / name).parent.mkdir(parents=True, exist_ok=True)
            (config / name).write_text(text)
        servers = []
        for name in ("pipewire", "wireplumber"):
            servers.append(a.h.background(as_user("dana", "env", *settings(self), name)))
            a.h.wait_until(lambda: os.path.exists(f"{SOUND}/pipewire-0"), timeout=30, what="the socket of PipeWire")
        a.h.wait_until(lambda: {SINK, "mic"} <= set(self.nodes(a)), timeout=30, what="the devices of PipeWire")
        viewer = pathlib.Path(f"{SOUND}/vmlab-hv-viewer")
        viewer.write_text(f'#!/bin/sh\nXDG_RUNTIME_DIR={SOUND} exec /usr/local/bin/vmlab-hv-viewer "$@"\n')
        viewer.chmod(0o755)
        (config / "vmlab/config.wcl").write_text(
            f'import <vmlab-host.wcl>\n\nhost {{\n  vmlab_hv_viewer = "{viewer}"\n}}\n')
        return servers

    def nodes(self, a: Accounts) -> dict[str, dict]:
        got = a.h.run(["pw-dump"], env=self.env, check=False)
        nodes = [(item.get("info") or {}).get("props") or {} for item in (json.loads(got.out) if got.code == 0 else [])]
        return {props["node.name"]: props for props in nodes if "node.name" in props}

    def capture(self, sink: str) -> list[str]:
        monitor = [] if sink == "mic" else ["-P", "{ stream.capture.sink=true }"]
        return ["pw-record", "--raw", "--target", sink, *monitor, "--latency", "256", "--rate", str(RATE),
                "--channels", "2", "--format", "s16", "-"]

    def play(self) -> list[str]:
        # No session manager connects a player to a source. The file begins with a second of silence.
        link = "; ".join(f"pw-link pw-play:output_{side} mic:input_{side}" for side in ("FL", "FR"))
        return ["sh", "-c", f"pw-play --target 0 {VOICE} & sleep 0.5; {link}; wait"]

    def recorders(self, a: Accounts) -> int:
        return sum(props.get("media.class") == "Stream/Input/Audio" and name.startswith("vmlab")
                   for name, props in self.nodes(a).items())


def settings(server) -> list[str]:
    return [f"{key}={value}" for key, value in server.env.items()]


# ---- The guest --------------------------------------------------------------


def silence_and_tone() -> bytes:
    """A second of silence and two of 1000 Hz, for the microphone."""
    tone = array.array("h", (value for n in range(2 * RATE)
                             for value in [round(12_000 * math.sin(math.tau * 1000 * n / RATE))] * 2))
    return bytes(4 * RATE) + tone.tobytes()


def voice(pcm: array.array) -> dict:
    """As `hear.py` in the Ubuntu guest says it."""
    loud = [n for n, sample in enumerate(pcm) if abs(sample) > 3_000]
    part = pcm[loud[0]:loud[-1]] if loud else []
    ups = [n for n in range(1, len(part)) if part[n - 1] < 0 <= part[n]]
    return {"peak": max(map(abs, pcm), default=0), "loud": len(loud), "first": None,
            "gaps": sorted(b - a for a, b in zip(ups, ups[1:]))}


class Ubuntu:
    lab, name, machine, template = "server-sound", "e2e-server-sound", "snd", TEMPLATE
    # For the sound, the microphone and the cut.
    features = ("server.sound", "server.sound.microphone", "server.sound.cut")

    def files(self, folder: str) -> None:
        """What the lab folder of the client has in addition."""
        shutil.copy("/audio_alsa.py", f"{folder}/guest/alsa.py")
        shutil.copy(TONE, f"{folder}/guest/tone.py")

    def ready(self, a: Accounts) -> None:
        a.ready(self.machine, timeout=300)
        a.dana("exec", "snd", "--", "mkdir", "-p", "/opt/sound")
        for name in ("alsa.py", "tone.py", "hear.py"):
            a.dana("cp", f"guest/{name}", f"snd:/opt/sound/{name}")

    def tone(self, a: Accounts, seconds: int, every: int) -> None:
        """Comes back at the end of the tone. It goes past the client, which can be cut off."""
        said = a.named("exec", f"{self.name}/snd", "--timeout", str(seconds + 60), "--", "python3", "/opt/sound/tone.py",
                       str(seconds), str(every), timeout=seconds + 90).out
        want("breaks=0" in said, f"the guest itself played with breaks: {said}")

    def hear(self, a: Accounts, seconds: int) -> dict:
        return json.loads(a.named("exec", f"{self.name}/snd", "--", "python3", "/opt/sound/hear.py", str(seconds)).out)


# ---- What was heard ---------------------------------------------------------


class Heard:
    """A file of `listen.py` with sound: its left side, and the time of each sample."""

    def __init__(self, path: str, is_arrival: bool):
        data = pathlib.Path(path).read_bytes()
        self.pcm, self.pieces, at = array.array("h"), [], 0
        while at + 12 <= len(data):
            when, size = struct.unpack_from("<QI", data, at)
            at += 12
            if at + size > len(data):
                break
            first = len(self.pcm)
            self.pcm.extend(array.array("h", data[at:at + size])[::2])
            at += size
            # A piece arrives when its last sample is there.
            length = (len(self.pcm) - first) * 1_000_000_000 // RATE
            self.pieces.append((first, when - length if is_arrival else when))
        self.is_arrival = is_arrival

    def time(self, sample: int) -> float:
        """In seconds. A piece that arrives can only be late, so the earliest one of those
        around it says when the sample was there."""
        low, high = 0, len(self.pieces)
        while high - low > 1:
            middle = (low + high) // 2
            low, high = (middle, high) if self.pieces[middle][0] <= sample else (low, middle)
        near = self.pieces[max(0, low - 200):low + 200] if self.is_arrival else self.pieces[low:low + 1]
        return min(when + (sample - first) * 1e9 / RATE for first, when in near) / 1e9

    def marks(self) -> list[float]:
        return [self.time(round(mark * RATE)) for mark in tones(self.pcm)[0]]

    def worst(self) -> int:
        """The largest step that no tone of 440 Hz has, in units of a sample. The amplitude
        is 12,000, so a click that somebody hears is far above 200."""
        twice = 2 * math.cos(math.tau * 440 / RATE)
        marks, stretches, _ = tones(self.pcm)
        most = 0
        for begin, end in stretches:
            # Without the ends and the marks.
            edges = [begin] + [at for mark in marks if begin < mark < end for at in (mark, mark + 0.3)] + [end]
            for a, b in zip(edges[::2], edges[1::2]):
                pcm = self.pcm[int((a + 0.02) * RATE):int((b - 0.02) * RATE)]
                steps = (abs(one + three - twice * two) for one, two, three in zip(pcm, pcm[1:], pcm[2:]))
                most = max(most, max(steps, default=0))
        return round(most)


def whites(path: str) -> list[float]:
    """When the place in the middle of the window turned white."""
    found, was = [], True
    data, at = pathlib.Path(path).read_bytes(), 0
    while at + 12 <= len(data):
        when, size = struct.unpack_from("<QI", data, at)
        frame = data[at + 12:at + 12 + size]
        at += 12 + size
        is_white = sum(frame) > 128 * max(1, len(frame))
        if is_white and not was:
            found.append(when / 1e9)
        was = is_white
    return found


def near(times: list[float], others: list[float]) -> list[float]:
    """How far each of them is after the nearest one of the others, in seconds."""
    return [min((one - other for other in others), key=abs) for one in times]


def ms(values: list[float]) -> str:
    """The first, the median, the largest and the last one."""
    first, middle, most, last = values[0], statistics.median(values), max(values, key=abs), values[-1]
    return f"{first * 1000:.0f} / {middle * 1000:.0f} / {most * 1000:.0f} / {last * 1000:.0f} ms"


class Listeners:
    """What the guest plays, what the client hears and what its window shows, at one clock."""

    def __init__(self, a: Accounts, guest, server, wid: str, name: str):
        # In memory: vmlab-hv leaves out the sound that a listener does not take while it waits for a disk.
        self.files = {part: f"/dev/shm/{name}-{part}" for part in ("guest", "client", "window")}
        display = glob.glob(f"/tmp/vmlab-*/**/{guest.name}/**/{guest.machine}/display.sock", recursive=True)
        want(len(display) == 1, f"the display socket of the machine: {display}")
        left, top, width, height = geometry(a.h, wid)
        grab = ["ffmpeg", "-loglevel", "error", "-f", "x11grab", "-draw_mouse", "0", "-framerate", "60", "-video_size",
                "32x32", "-i", f"{DISPLAY}+{left + width // 2},{top + height // 2}", "-f", "rawvideo", "-pix_fmt", "gray",
                "-flush_packets", "1", "-"]
        env = dict(host_env(), **server.env)
        listen = ["python3", LISTEN]
        self.running = [subprocess.Popen(words, env=env) for words in (
            [*listen, "tap", display[0], self.files["guest"]],
            [*listen, "pipe", "960", self.files["client"], *server.capture(SINK)],
            [*listen, "pipe", "1024", self.files["window"], *grab])]
        a.h.wait_until(lambda: all(os.path.exists(self.files[part]) and os.path.getsize(self.files[part]) > 0
                                   for part in ("client", "window")), timeout=30, interval=0.1, what="the listeners")

    def end(self) -> None:
        time.sleep(0.5)
        for listener in self.running:
            listener.terminate()
            listener.wait(timeout=20)


# ---- The client -------------------------------------------------------------


def prepare(a: Accounts, guest) -> None:
    h = a.h
    a.set_up("dana")
    stage_template(h, guest.template)
    os.makedirs(os.path.dirname(STORE))
    shutil.move(os.path.expanduser("~/.local/share/vmlab/templates"), STORE)
    h.run(["chown", "-R", "alice:alice", "/home/alice/.local"])
    shutil.copytree(a.lab, LAB)
    guest.files(LAB)
    h.run(["chown", "-R", "dana:dana", LAB])
    h.run(["sync", "-f", STORE], timeout=1200)
    a.pair("dana", "laptop")
    a.dana("server", "use", "home")
    h.wait_until(lambda: a.dana("status", check=False).code == 0, timeout=30, what="the server")
    a.dana("up", timeout=3600)
    guest.ready(a)
    with wave.open(str(VOICE), "wb") as file:
        file.setparams((2, 2, RATE, 0, "NONE", ""))
        file.writeframes(silence_and_tone())
    VOICE.chmod(0o644)


def window(a: Accounts, title: str) -> str | None:
    found = x(a.h, "xdotool", "search", "--name", title, check=False).out.split()
    return found[0] if found else None


def open_window(a: Accounts, guest, server) -> str:
    x(a.h, *as_user("dana", "env", *settings(server), "vmlab", "console", guest.machine, cwd=LAB))
    return a.h.wait_until(lambda: window(a, f"^{guest.machine} - click to grab"), timeout=60, what="the window")


def close_window(a: Accounts, wid: str) -> None:
    x(a.h, "xdotool", "windowkill", wid)
    a.h.wait_until(lambda: a.h.run(["pgrep", "-u", "dana", "-f", "__vncbridge|vmlab-hv-viewer"], check=False).code,
                   timeout=20, what="the end of the helper after its window")


def sound(a: Accounts, guest, server, wid: str) -> str:
    """A tone with marks, while the server records the machine for the client too."""
    name, seconds = type(server).__name__, int(os.environ.get("VMLAB_E2E_SOUND_SECS") or 20)
    video = pathlib.Path(f"{LAB}/{name}.mp4")
    a.dana("record", "start", guest.machine, "-o", str(video))
    listeners = Listeners(a, guest, server, wid, name)
    try:
        guest.tone(a, seconds, 5)
    finally:
        listeners.end()
        a.dana("record", "stop", guest.machine)
    count = len(range(1, seconds, 5))
    there = Heard(listeners.files["guest"], False)
    client = Heard(listeners.files["client"], True)
    white = whites(listeners.files["window"])
    played, came = there.marks(), client.marks()
    _, stretches, breaks = tones(client.pcm)
    clicks = client.worst()
    lost = tones(there.pcm)[2]
    a.h.log.write(f"[server_sound] {name}: {len(stretches)} stretches, {len(breaks)} breaks (guest {len(lost)}), largest "
                  f"step {clicks} (guest {there.worst()}), {len(white)} flashes\n")
    want(not lost, f"the guest itself played with {len(lost)} breaks, as on a busy host")
    want(len(played) == len(came) == count, f"{len(played)} marks in the guest, {len(came)} at the client, not {count}")
    want(len(stretches) == 1 and not breaks, f"the sound of the client: {stretches}, {len(breaks)} breaks: {breaks[:9]}")
    want(clicks < 200, f"a click: a step of {clicks}")
    want(white, "the window never turned white")
    behind, apart = near(came, played), near(came, white)
    recorded = whole(a.h, video, count, seconds)
    # The viewer opens the sound server at the first sound, and what that takes too long is not heard.
    (begin, end), (first, last) = tones(there.pcm)[1][0], stretches[0]
    missing = (end - begin) - (last - first)
    result = (f"{guest.machine}, {name}: {seconds} s. First / median / largest / last: client after guest {ms(behind)}, sound after "
              f"picture {ms(apart)}, in the recording {ms(recorded)}. Not heard at the start: {max(0, missing) * 1000:.0f} ms")
    a.h.log.write(f"[server_sound] {result}\n")
    want(0 < min(behind) and max(behind) < BEHIND, result)
    want(max(map(abs, apart)) < APART, result)
    (RESULTS / f"server-sound-{guest.machine}-{name}.txt").write_text(result + "\n")
    return result


def cut(a: Accounts, guest, server, wid: str) -> None:
    """The connection goes away while the guest plays, and the sound comes back by itself."""
    listeners = Listeners(a, guest, server, wid, "cut")
    try:
        with concurrent.futures.ThreadPoolExecutor() as pool:
            tone = pool.submit(guest.tone, a, 20, 2)
            time.sleep(5)
            a.stop_service()
            time.sleep(3)
            a.start_service()
            tone.result()
    finally:
        listeners.end()
    played, came = Heard(listeners.files["guest"], False).marks(), Heard(listeners.files["client"], True).marks()
    a.h.log.write(f"[server_sound] cut: marks {played} in the guest, {came} at the client\n")
    want(len(played) == 10 and 5 <= len(came) < 10, f"{len(came)} marks at the client of {len(played)} in the guest")
    behind = near(came[-2:], played)
    want(0 < min(behind) and max(behind) < BEHIND, f"after the cut the sound is {ms(behind)} behind")
    a.h.wait_until(lambda: window(a, f"{guest.machine} - click"), timeout=30, what="the window after the cut")


def hear(a: Accounts, guest, server) -> tuple[dict, float]:
    """What the guest records while somebody speaks at the client, and when that began."""
    file = "/dev/shm/voice-there"
    listener = subprocess.Popen(["python3", LISTEN, "pipe", "960", file, *server.capture("mic")],
                                env=dict(os.environ, **server.env))
    try:
        with concurrent.futures.ThreadPoolExecutor() as pool:
            heard = pool.submit(guest.hear, a, 8)
            time.sleep(2)
            a.h.run(server.play(), env=server.env)
            got = heard.result()
    finally:
        listener.terminate()
        listener.wait(timeout=20)
    there = Heard(file, True)
    first = next((n for n, sample in enumerate(there.pcm) if abs(sample) > 3_000), None)
    want(first is not None, "the test itself is silent at the client")
    return got, there.time(first)


def choose_microphone(a: Accounts, wid: str) -> None:
    """The last entry of the menu."""
    x(a.h, "xdotool", "windowfocus", "--sync", wid)
    x(a.h, "xdotool", "mousemove", "--window", wid, "300", "200")
    x(a.h, "xdotool", "keydown", "Control_L", "keydown", "Alt_L", "click", "3", "keyup", "Alt_L", "keyup", "Control_L")
    time.sleep(0.5)
    x(a.h, "xdotool", "mousemove", "--window", wid, "340", str(200 + 5 * 26 + 13))
    time.sleep(0.5)
    left, top, width, height = geometry(a.h, wid)
    x(a.h, "ffmpeg", "-loglevel", "error", "-y", "-f", "x11grab", "-video_size", f"{width}x{height}", "-i",
      f"{DISPLAY}+{left},{top}", "-frames:v", "1", str(RESULTS / "server-sound-menu.png"))
    x(a.h, "xdotool", "click", "1")


def microphone(a: Accounts, guest, server, wid: str) -> str:
    def is_silent(when: str) -> None:
        got, _ = hear(a, guest, server)
        want(got["peak"] < 100, f"the guest hears the client {when}: {got['peak']}")
        want(server.recorders(a) == 0, f"something records at the client {when}")

    is_silent("before the microphone is on")
    want(window(a, "microphone") is None, "the window says that the microphone is on")
    choose_microphone(a, wid)
    a.h.wait_until(lambda: window(a, rf"^\[microphone on\] {guest.machine} - "), timeout=10, what="the title with the microphone")
    want(server.recorders(a) == 0, "the client records while the guest does not")
    offset = time.time_ns() / 1e9 - time.monotonic_ns() / 1e9
    got, spoken = hear(a, guest, server)
    gaps = got["gaps"]
    want(got["peak"] > 5_000, f"the guest heard almost nothing: {got['peak']}")
    # How much of a whole tone is loud. Windows records it at half of its height.
    whole_tone = 2 * RATE * (1 - math.asin(3_000 / got["peak"]) * 2 / math.pi)
    want(abs(got["loud"] - whole_tone) < RATE * 0.05, f"the guest heard {got['loud']} of {whole_tone:.0f} "
         f"loud samples, the largest {got['peak']}")
    want(gaps[0] >= 46 and gaps[-1] <= 50, f"the voice has breaks: {gaps[:5]} {gaps[-5:]}")
    late = f"{(got['first'] / 1e9 - offset - spoken) * 1000:.0f} ms" if got["first"] else "an unknown time"
    result = f"{guest.machine}, {type(server).__name__}: the guest hears the client after {late}"
    a.h.log.write(f"[server_sound] {result}\n")
    choose_microphone(a, wid)
    a.h.wait_until(lambda: window(a, f"^{guest.machine} - "), timeout=10, what="the title without the microphone")
    is_silent("after the microphone was turned off")

    # The user has forbidden it for this server.
    file = "/home/dana/.config/vmlab/servers/home/server.json"
    before = pathlib.Path(file).read_text()
    pathlib.Path(file).write_text(json.dumps(json.loads(before) | {"microphone": False}))
    choose_microphone(a, wid)
    a.h.wait_until(lambda: window(a, r"^\[microphone on, not connected\] "), timeout=10, what="the title that says so")
    is_silent("when the microphone is off for the server")
    choose_microphone(a, wid)
    pathlib.Path(file).write_text(before)
    return result


def measure(h, guest, servers) -> None:
    with h.lab(guest.lab) as lab:
        a = Accounts(h, lab, LAB)
        link = os.environ.get("VMLAB_E2E_SOUND_LINK")
        screen = None
        try:
            prepare(a, guest)
            screen = start_x(h, DISPLAY, "-ac")
            if link:
                h.run(["tc", "qdisc", "add", "dev", "lo", "root", "netem", *link.split()])
            for server in servers:
                h.run(["install", "-d", "-o", "dana", "-g", "dana", "-m", "755", SOUND, f"{SOUND}/run"])
                running = []
                try:
                    running = server.start(a)
                    wid = open_window(a, guest, server)
                    name = f"{guest.machine}, {type(server).__name__}"
                    h.check(guest.features[0], lambda: sound(a, guest, server, wid),
                            f"{name}: a whole tone without a click, in step with the picture, beside a recording")
                    h.check(guest.features[1], lambda: microphone(a, guest, server, wid),
                            f"{name}: off at first, on from the menu, shown in the title, off again, and refused")
                    h.check(guest.features[2], lambda: cut(a, guest, server, wid), f"{name}: the sound comes back")
                    close_window(a, window(a, f"{guest.machine} - ") or wid)
                finally:
                    h.run(["pkill", "-u", "dana", "-f", "__vncbridge"], check=False)
                    for process in reversed(running):
                        stop(process)
                    shutil.rmtree(SOUND)
        finally:
            if link:
                h.run(["tc", "qdisc", "del", "dev", "lo", "root"], check=False)
            if screen:
                stop(screen)
            a.dana("destroy", "--discard-guest-changes", check=False)
            a.tear_down()


def run(h):
    measure(h, Ubuntu(), (Pulse(), PipeWire()))
