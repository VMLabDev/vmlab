"""The sound of a recording (§11.1): a Linux guest plays a tone and marks
moments in sound and picture, and the files are measured.

The guest is Ubuntu, copied from `VMLAB_E2E_LEGACY_STORE` as the legacy guests
are. This container has no sound server, so nothing plays on a real device.
`VMLAB_E2E_SOUND_SECS` sets the length of the tone (20 s): 310 shows that the
sound is in step after five minutes too.
"""

import array
import json
import os
import pathlib
import subprocess
import time

from harness import E2E
from scenarios.legacy import stage_template

TEMPLATE = "x86_64/ubuntu-26.04/26.04.3"
RATE = 48_000
# The most that sound and picture may be apart, in seconds.
APART = 0.080
TONE = E2E / "labs/record-sound-lab/guest/tone.py"


def streams(video: pathlib.Path) -> dict:
    out = subprocess.run(
        ["ffprobe", "-v", "error", "-show_entries",
         "stream=codec_type,codec_name,sample_rate,channels:format=duration", "-of", "json", str(video)],
        capture_output=True, text=True, check=True).stdout
    found = json.loads(out)
    return {"duration": float(found["format"]["duration"]),
            **{s["codec_type"]: s for s in found["streams"]}}


def decoded(video: pathlib.Path, *args: str) -> bytes:
    # The time stamps of the file, not from the start of each stream.
    return subprocess.run(["ffmpeg", "-v", "error", "-copyts", "-i", str(video), *args, "-"],
                          capture_output=True, check=True).stdout


def flashes(video: pathlib.Path) -> list[float]:
    """When the picture turns white."""
    fps = 30
    frames = decoded(video, "-map", "0:v", "-vf", f"fps={fps}:start_time=0,scale=8:8:flags=area,format=gray",
                     "-f", "rawvideo")
    # The guest's screen fills most of the frame, with bars beside it.
    white = [sum(frames[at:at + 64]) / 64 > 128 for at in range(0, len(frames), 64)]
    return [n / fps for n in range(1, len(white)) if white[n] and not white[n - 1]]


def heard(video: pathlib.Path):
    """What [`tones`] finds in the sound of this file."""
    return tones(array.array("h", decoded(video, "-map", "0:a", "-af", "aresample=async=1:first_pts=0", "-ac", "1",
                                          "-ar", str(RATE), "-f", "s16le")))


def tones(pcm: array.array):
    """(starts of the marks, stretches of sound, breaks inside them), each in
    seconds, from the distance of the upward zero crossings: 109 samples for
    440 Hz, 48 for 1000 Hz."""
    ups = [i for i in range(1, len(pcm)) if pcm[i - 1] < 0 <= pcm[i] and max(pcm[i:i + 30]) > 2000]
    marks, stretches, breaks = [], [], []
    start = None
    high = False
    for i in range(1, len(ups)):
        gap = ups[i] - ups[i - 1]
        if gap > RATE // 5:
            if start is not None:
                stretches.append((start / RATE, ups[i - 1] / RATE))
            start = None
            continue
        if start is None:
            start = ups[i - 1]
        now = gap < 60
        # A mark has 300 periods. The end of a sound can ring for a few.
        if now and not high and len(ups) > i + 100 and all(ups[k + 1] - ups[k] < 60 for k in range(i, i + 100)):
            marks.append(ups[i - 1] / RATE)
            high = True
        elif not now and high:
            high = False
        elif not (44 <= gap <= 52 or 105 <= gap <= 113):
            breaks.append(ups[i - 1] / RATE)
    if start is not None:
        stretches.append((start / RATE, ups[-1] / RATE))
    # The codec smears the edges of a sound, where the tone comes from silence.
    breaks = [at for at in breaks if all(abs(at - edge) > 0.02 for s in stretches for edge in s)]
    return marks, stretches, breaks


def in_step(h, video: pathlib.Path, count: int) -> list[float]:
    """How far each mark in the sound is after its flash."""
    seen, (marks, _, _) = flashes(video), heard(video)
    h.log.write(f"[record_sound] {video.name}: flashes {seen}, marks {marks}\n")
    assert len(marks) == count, f"{len(marks)} marks in the sound, not {count}: {marks}"
    apart = [min((mark - flash for flash in seen), key=abs) for mark in marks]
    h.log.write(f"[record_sound] {video.name}: apart in ms {[round(a * 1000) for a in apart]}\n")
    assert all(abs(a) <= APART for a in apart), f"apart in ms: {[round(a * 1000) for a in apart]}"
    return apart


def cuts_in_step(h, video: pathlib.Path, marks: int, tones: list[float]) -> None:
    """A recording with `--compress-idle=2 --timeline`: each tone is whole and
    in step, and the still stretches around them are half a second."""
    in_step(h, video, marks)
    _, stretches, breaks = heard(video)
    h.log.write(f"[record_sound] {video.name}: sound {stretches}, breaks {breaks}\n")
    lengths = [b - a for a, b in stretches]
    assert len(lengths) == len(tones) and not breaks, f"sound {stretches}, breaks {breaks}"
    assert all(abs(got - want) < 0.05 for got, want in zip(lengths, tones)), f"{lengths} s of sound, not {tones}"
    line = json.loads(video.with_name(video.name + ".events.json").read_text())
    h.log.write(f"[record_sound] {video.name}: {line['duration']:.2f} s of video, cuts {line['cuts']}\n")
    gone = [cut["wall_end"] - cut["wall_start"] for cut in line["cuts"]]
    assert max(gone, default=0) > 5, f"no idle stretch was cut: {line['cuts']}"
    sound = len(decoded(video, "-map", "0:a", "-ac", "1", "-ar", str(RATE), "-f", "s16le")) / 2 / RATE
    assert abs(sound - line["duration"]) < 0.1, f"{sound:.2f} s of sound for {line['duration']:.2f} s of video"


def put_tone(h, lab):
    # The clone keeps them, but a snapshot restore can take them away.
    h.vmlab("exec", "snd", "--", "mkdir", "-p", "/opt/tone", cwd=lab)
    h.vmlab("cp", "/audio_alsa.py", "snd:/opt/tone/alsa.py", cwd=lab)
    h.vmlab("cp", str(TONE), "snd:/opt/tone/tone.py", cwd=lab)


def play(h, lab, seconds, every=5):
    """The guest plays the tone. The number of marks in it."""
    out = h.vmlab("exec", "snd", "--timeout", str(seconds + 60), "--", "python3", "/opt/tone/tone.py",
                  str(seconds), str(every), cwd=lab, timeout=seconds + 90).out
    assert "breaks=0" in out, f"the guest itself played with breaks: {out}"
    return len(range(1, seconds, every))


def whole(h, video, count, seconds) -> list[float]:
    """The tone is there once, without a break, and in step."""
    apart = in_step(h, video, count)
    _, stretches, breaks = heard(video)
    assert len(stretches) == 1 and not breaks, f"sound {stretches}, breaks {breaks}"
    length = stretches[0][1] - stretches[0][0]
    assert abs(length - seconds) < 0.05, f"{length:.3f} s of sound, not {seconds}"
    return apart


def run(h):
    secs = int(os.environ.get("VMLAB_E2E_SOUND_SECS") or 20)
    stage_template(h, TEMPLATE)
    with h.lab("record-sound-lab") as lab:
        rec = lab / "rec"
        rec.mkdir()

        def ready():
            h.wait_ready(lab, "snd")
            put_tone(h, lab)

        def tone(seconds, every=5):
            return play(h, lab, seconds, every)

        def record(name, *options):
            return h.vmlab("record", "start", "snd", "-o", str(rec / name), *options, cwd=lab).text

        def stop():
            h.vmlab("record", "stop", "snd", cwd=lab)

        h.vmlab("up", cwd=lab, timeout=600)
        ready()
        # Before the first sound: vmlab-hv does not restore a snapshot of a
        # sound card that the guest has used and closed.
        h.vmlab("snapshot", "create", "--vm", "snd", "ready", cwd=lab, timeout=300)

        def sound(name, seconds, video, audio):
            record(name)
            count = tone(seconds)
            stop()
            info = streams(rec / name)
            assert info["video"]["codec_name"] == video and info["audio"]["codec_name"] == audio, info
            assert info["audio"]["sample_rate"] == str(RATE) and info["audio"]["channels"] == 2, info
            apart = whole(h, rec / name, count, seconds)
            return f"{seconds} s of tone, {apart[0] * 1000:.0f} ms apart at first and {apart[-1] * 1000:.0f} ms at last"

        h.check("record.sound", lambda: sound("tone.mp4", secs, "h264", "aac"),
                f"AAC in .mp4: a tone of {secs} s without a break, within 80 ms of the picture")
        h.check("record.sound", lambda: sound("tone.webm", 7, "vp9", "opus"),
                "Opus in .webm: the same for 7 s")

        def without():
            record("off.mp4", "--no-audio")
            tone(2)
            stop()
            assert "audio" not in streams(rec / "off.mp4"), "--no-audio left a sound track"
            return True

        h.check("record.sound.off", without, "`--no-audio` gives a video only")

        def cuts():
            record("cuts.mp4", "--compress-idle=2", "--timeline")
            # One mark, and then a still picture under a tone that goes on.
            count = tone(6, 10)
            time.sleep(8)
            count += tone(6, 10)
            time.sleep(8)
            stop()
            cuts_in_step(h, rec / "cuts.mp4", count, [6, 6])
            return True

        h.check("record.sound.compress-idle", cuts,
                "the silence between two tones is cut out of both tracks, a tone over a still picture is not")

        def restarts(name, *options):
            record(name, *options)
            count = tone(4)
            # In place, by the guest itself.
            boot = h.vmlab("exec", "snd", "--", "cat", "/proc/sys/kernel/random/boot_id", cwd=lab).out
            h.vmlab("exec", "snd", "--", "systemctl", "reboot", cwd=lab, check=False)
            h.wait_until(
                lambda: h.vmlab("exec", "snd", "--", "cat", "/proc/sys/kernel/random/boot_id",
                                cwd=lab, check=False).out.strip() not in ("", boot.strip()),
                timeout=180, interval=2, what="the guest's reboot")
            ready()
            count += tone(4)
            h.vmlab("vm", "restart", "snd", cwd=lab, timeout=300)
            ready()
            count += tone(4)
            h.vmlab("snapshot", "restore", "--vm", "snd", "ready", cwd=lab, timeout=300)
            ready()
            count += tone(4)
            stop()
            in_step(h, rec / name, count)
            _, stretches, breaks = heard(rec / name)
            assert len(stretches) == 4 and not breaks, f"sound {stretches}, breaks {breaks}"
            return True

        h.check("record.sound.restart", lambda: restarts("restart.mp4"),
                "one file through a guest reboot, a `vm restart` and a snapshot restore, in step after each")
        h.check("record.sound.restart", lambda: restarts("restart-cut.mp4", "--compress-idle=2"),
                "the same with `--compress-idle`")
