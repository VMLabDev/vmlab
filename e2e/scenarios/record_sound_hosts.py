"""The sound of a recording (§11.1) on each kind of host: with PipeWire, with
PulseAudio only, and with neither.

Both sound servers run in this container with one null sink, and with no driver
for a real sound card. While the guest plays, the volume of the VM's node goes
down and then its sound is muted. What the sink gets is captured beside the
recording: it follows the volume, and the recording does not.
"""

import array
import json
import os
import pathlib
import subprocess
import threading
import time

from harness import RESULTS, ScenarioFailed
from scenarios.legacy import stage_template
from scenarios.record_sound import RATE, TEMPLATE, decoded, heard, play, put_tone, whole

FEATURE = "record.sound.hosts"
RUN = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/run/user/0"))
SINK = "e2e-null"
NODE = "vmlab.e2e-record-sound.snd"
# Seconds of the tone, and when the volume goes down and the sound is muted.
SECONDS, QUIET, MUTED = 15, 5, 10
PIPEWIRE = """context.objects = [
  { factory = adapter
    args = { factory.name = support.null-audio-sink node.name = %s media.class = Audio/Sink
             audio.position = [ FL FR ] object.linger = true priority.session = 2000 } }
]
""" % SINK
OFF = " ".join(f"{part} = disabled" for part in (
    "hardware.audio", "hardware.bluetooth", "hardware.video-capture", "monitor.alsa", "monitor.alsa-midi",
    "monitor.bluez", "monitor.bluez-midi", "monitor.v4l2", "monitor.libcamera"))


class Server:
    """A sound server for as long as the `with` block runs."""

    def __init__(self, h):
        self.h, self.running = h, []

    def start(self, *argv):
        log = open(RESULTS / f"{argv[0]}.log", "a")
        self.running.append(subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT))

    def __enter__(self):
        RUN.mkdir(mode=0o700, parents=True, exist_ok=True)
        try:
            self.up()
            self.h.wait_until(self.ready, timeout=30, what=f"the null sink of {type(self).__name__}")
        except BaseException:
            self.__exit__()
            raise
        return self

    def __exit__(self, *_):
        for process in reversed(self.running):
            process.terminate()
            process.wait(timeout=20)
        self.running.clear()

    env: dict[str, str] = {}


class PipeWire(Server):
    says = None

    def up(self):
        config = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config"))
        for name, text in (("pipewire/pipewire.conf.d/e2e.conf", PIPEWIRE),
                           ("wireplumber/wireplumber.conf.d/e2e.conf", "wireplumber.profiles = { main = { %s } }\n" % OFF)):
            (config / name).parent.mkdir(parents=True, exist_ok=True)
            (config / name).write_text(text)
        self.start("pipewire")
        self.h.wait_until((RUN / "pipewire-0").exists, timeout=30, what="the socket of PipeWire")
        self.start("wireplumber")

    def nodes(self):
        got = self.h.run(["pw-dump"], check=False)
        found = {}
        for item in json.loads(got.out) if got.code == 0 else []:
            props = (item.get("info") or {}).get("props") or {}
            if "node.name" in props:
                found[props["node.name"]] = str(item["id"])
        return found

    def ready(self):
        return SINK in self.nodes()

    def capture(self, path):
        return ["pw-record", "--target", SINK, "-P", "{ stream.capture.sink=true }", "--rate", str(RATE),
                "--channels", "2", "--format", "s16", str(path)]

    def quiet(self):
        self.h.run(["wpctl", "set-volume", self.nodes()[NODE], "0.3"])

    def mute(self):
        self.h.run(["wpctl", "set-mute", self.nodes()[NODE], "1"])


class PulseAudio(Server):
    env = {"PULSE_SERVER": f"unix:{RUN}/e2e-pulse"}
    says = None

    def up(self):
        # Without `norewinds` the sink takes up to two seconds ahead and then
        # nothing for some 0.4 s when a stream opens, for which Linux ends its
        # stream with an error. A sink of a real sound card does not do that.
        self.start("pulseaudio", "-n", "--daemonize=no", "--exit-idle-time=-1", "--use-pid-file=no",
                   "-L", f"module-null-sink sink_name={SINK} rate={RATE} norewinds=1",
                   "-L", f"module-native-protocol-unix auth-anonymous=1 socket={RUN}/e2e-pulse")

    def pactl(self, *args, check=True):
        return self.h.run(["pactl", *args], env=self.env, check=check).out

    def ready(self):
        return SINK in self.pactl("list", "short", "sinks", check=False)

    def stream(self):
        (stream,) = self.pactl("list", "short", "sink-inputs").split("\n")[:-1]
        return stream.split()[0]

    def capture(self, path):
        return ["parec", f"--device={SINK}.monitor", f"--rate={RATE}", "--channels=2", "--format=s16le",
                "--file-format=wav", str(path)]

    def quiet(self):
        self.pactl("set-sink-input-volume", self.stream(), "30%")

    def mute(self):
        self.pactl("set-sink-input-mute", self.stream(), "1")


class Neither(Server):
    says = "null"

    def up(self):
        pass

    def ready(self):
        return True


def loudness(file: pathlib.Path) -> list[int]:
    """The peak of each tenth of a second."""
    pcm = array.array("h", decoded(file, "-map", "0:a", "-ac", "1", "-ar", str(RATE), "-f", "s16le"))
    return [max(pcm[at:at + RATE // 10]) for at in range(0, len(pcm) - RATE // 10, RATE // 10)]


def record_on(h, lab, server):
    name = type(server).__name__
    with server:
        # The lab daemon gives its environment to vmlab-hv.
        h.run(["vmlab", "daemon", "stop"], check=False)
        os.environ.update(server.env)
        try:
            h.vmlab("up", cwd=lab, timeout=600)
            h.wait_ready(lab, "snd")
            put_tone(h, lab)
            log = next((lab / ".vmlab").rglob("vmlab-hv.log"), None)
            said = log.read_text(errors="replace") if log else ""
            assert ("null backend" in said) == (server.says == "null"), f"the sound backend on this host: {said[-600:]}"
            video, live = lab / f"{name}.mp4", RESULTS / f"record-sound-{name}.wav"
            h.vmlab("record", "start", "snd", "-o", str(video), cwd=lab)
            listen = None
            if server.says is None:
                listen = subprocess.Popen(server.capture(live), env=dict(os.environ))
            count = []
            tone = threading.Thread(target=lambda: count.append(play(h, lab, SECONDS)))
            tone.start()
            if listen:
                h.wait_until(lambda: heard_now(server), timeout=60, interval=0.2, what="the stream of the VM")
                begun = time.monotonic()
                for at, act in ((QUIET, server.quiet), (MUTED, server.mute)):
                    time.sleep(max(0, begun + at - time.monotonic()))
                    act()
            tone.join()
            h.vmlab("record", "stop", "snd", cwd=lab)
            assert count, "the guest did not play the tone"
            if listen:
                listen.send_signal(2)
                listen.wait(timeout=20)
            whole(h, video, count[0], SECONDS)
            # The tone is as loud as the guest plays it to its end.
            loud = [peak for peak in loudness(video) if peak > 1000]
            h.log.write(f"[{h.scenario}] {name}: peaks of the recording {min(loud[2:-2])} to {max(loud)}\n")
            assert min(loud[2:-2]) > 11_000 and len(loud) >= SECONDS * 10 - 2, f"the volume of the recording: {loud}"
            if listen:
                got = loudness(live)
                h.log.write(f"[{h.scenario}] {name}: peaks of the sink {got}\n")
                first = next(i for i, peak in enumerate(got) if peak > 11_000)
                assert max(got[first + 60:first + 90]) < 6_000, f"the volume of the node did not change: {got}"
                assert max(got[first + 110:]) < 100, f"the node was not mute: {got}"
                # What was played before the volume changed.
                breaks = [at for at in heard(live)[2] if at < first / 10 + 4]
                h.log.write(f"[{h.scenario}] {name}: breaks of live playback in the first 4 s: {breaks}\n")
            h.vmlab("down", cwd=lab, timeout=300)
        finally:
            for key in server.env:
                os.environ.pop(key, None)
            h.vmlab("down", "--force", cwd=lab, check=False, timeout=300)
            h.run(["vmlab", "daemon", "stop"], check=False)


def heard_now(server):
    """Whether the guest's stream is there."""
    if isinstance(server, PipeWire):
        return NODE in server.nodes()
    return server.pactl("list", "short", "sink-inputs").strip()


def run(h):
    try:
        stage_template(h, TEMPLATE)
    except ScenarioFailed as error:
        h.ok(FEATURE, False, str(error))
        return
    with h.lab("record-sound-lab") as lab:
        for server in (PipeWire(h), PulseAudio(h), Neither(h)):
            h.check(FEATURE, lambda: record_on(h, lab, server),
                    f"{type(server).__name__}: a whole tone in step, whatever the volume of the host")
