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

from scenarios.legacy import stage_template

TEMPLATE = "x86_64/ubuntu-26.04/26.04.3"
RATE = 48_000
# The most that sound and picture may be apart, in seconds.
APART = 0.080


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
    """(starts of the marks, stretches of sound, breaks inside them), each in
    seconds, from the distance of the upward zero crossings: 109 samples for
    440 Hz, 48 for 1000 Hz."""
    pcm = array.array("h", decoded(video, "-map", "0:a", "-af", "aresample=async=1:first_pts=0", "-ac", "1",
                                   "-ar", str(RATE), "-f", "s16le"))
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


def run(h):
    secs = int(os.environ.get("VMLAB_E2E_SOUND_SECS") or 20)
    stage_template(h, TEMPLATE)
    with h.lab("record-sound-lab") as lab:
        rec = lab / "rec"
        rec.mkdir()

        def ready():
            h.wait_ready(lab, "snd")
            # The clone keeps them, but a snapshot restore can take them away.
            h.vmlab("exec", "snd", "--", "mkdir", "-p", "/opt/tone", cwd=lab)
            h.vmlab("cp", "/audio_alsa.py", "snd:/opt/tone/alsa.py", cwd=lab)
            h.vmlab("cp", str(lab / "guest/tone.py"), "snd:/opt/tone/tone.py", cwd=lab)

        def tone(seconds, every=5):
            out = h.vmlab("exec", "snd", "--timeout", str(seconds + 60), "--", "python3", "/opt/tone/tone.py",
                          str(seconds), str(every), cwd=lab, timeout=seconds + 90).out
            assert "breaks=0" in out, f"the guest itself played with breaks: {out}"
            return len(range(1, seconds, every))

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
            apart = in_step(h, rec / name, count)
            _, stretches, breaks = heard(rec / name)
            assert len(stretches) == 1 and not breaks, f"sound {stretches}, breaks {breaks}"
            length = stretches[0][1] - stretches[0][0]
            assert abs(length - seconds) < 0.05, f"{length:.3f} s of sound, not {seconds}"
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
            said = record("idle.mp4", "--compress-idle")
            tone(2)
            stop()
            assert "audio" not in streams(rec / "idle.mp4"), "--compress-idle left a sound track"
            assert "`snd` has no sound: idle compression" in said, said
            return True

        h.check("record.sound.off", without, "`--no-audio` and `--compress-idle` give a video only, and the second says so")

        def restarts():
            record("restart.mp4")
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
            in_step(h, rec / "restart.mp4", count)
            _, stretches, breaks = heard(rec / "restart.mp4")
            assert len(stretches) == 4 and not breaks, f"sound {stretches}, breaks {breaks}"
            return True

        h.check("record.sound.restart", restarts,
                "one file through a guest reboot, a `vm restart` and a snapshot restore, in step after each")
