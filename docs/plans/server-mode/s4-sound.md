# Server mode S4: sound and microphone, measured

What a machine on the server plays is heard at the client, and the microphone of the client
reaches the machine when its user turns it on. This is how long that takes and what it costs,
with the real code. The way is in section 6a of [DESIGN.md](DESIGN.md), rules I14 to I19, and
[t2-console.md](t2-console.md) has the first test.

## Verdict

- **Sound works for Linux, Windows and macOS guests**, 35 to 60 ms after the sound card of the guest
  on a local connection or one with 50 Mbit/s, and about 85 ms after it on one like Wi-Fi. A recording
  can run at the same time. The sound is 20 to 90 ms earlier than the picture.
- **No codec.** 1.5 Mbit/s is little, and a codec adds delay. The licence decides nothing.
- **The delay does not grow** when the clocks of the two computers differ.
- **Clicks:** the different clocks make none. But no real run of 30 minutes was without a pause: on the
  busy test computer there were 2 to 10 short ones in each. What made them is below.
- **The microphone is off until the user turns it on** in the window, and a voice then needs 10 to 21 ms,
  or 62 ms on a connection like Wi-Fi.
- **WSL works** in both directions through WSLg, with a longer delay: 0.13 to 0.27 s.

## How it was measured

The scenarios `server_sound` and `server_sound_windows` of the e2e suite did it. The server, the
client, the machine, the sound server of the client and the viewer were in one container on a
computer with 32 threads. Much other work ran there at the same time, 20 to 60 threads that
wanted to run. The sound servers had virtual devices only.

- The guest plays 440 Hz. Each 5 s comes a mark: 0.3 s of 1000 Hz, and the screen is white while the
  sound card of the guest plays it.
- At one clock a program keeps what the sound card of the guest plays (from
  `display.sock`), what the output of the client's sound server gets, and the middle of the window,
  60 times per second.
- "Client after guest" is the time from a mark at the sound card of the guest to the same mark
  at the output of the client's sound server. A real sound card adds its own buffer, often 5 to 20 ms.
- "Sound after picture" is the time from the white window to the mark in the sound. Less than
  zero means that the sound came first.
- "Largest step" finds a click: how far a sample is from where a tone of 440 Hz would have it.
  The tone goes up to 12,000, and 200 is the limit of the test.
- Each triple is the first mark, the median and the one that is the most away.

## Delay, and picture against sound

A Linux guest and a tone of 20 s. Each line is a run without a break and without a click:

| Connection | Sound server of the client | Client after guest | Sound after picture | In a recording |
|---|---|---|---|---|
| local | PulseAudio | 50 / 36 / 50 ms | -17 / -26 / -34 ms | 7 / 7 / 7 ms |
| local | PipeWire | 50 / 38 / 50 ms | -22 / -43 / -53 ms | 0 / -17 / -34 ms |
| 50 Mbit/s, 10 ms there and back | PulseAudio | 45 / 45 / 45 ms | -27 / -28 / -28 ms | -8 / -8 / -8 ms |
| 50 Mbit/s, 10 ms there and back | PipeWire | 55 / 51 / 55 ms | -57 / -51 / -61 ms | -17 / -17 / -17 ms |
| like Wi-Fi: 20 Mbit/s, 30 ms there and back, each way 8 ms more or less | PulseAudio | 86 / 81 / 86 ms | -42 / -63 / -64 ms | -4 / -4 / -4 ms |
| like Wi-Fi | PipeWire | 84 / 83 / 84 ms | -51 / -43 / -52 ms | -7 / -7 / -7 ms |

These runs began when the load of the computer was below 24 on its 32 threads, and a run that failed was
done again. The two local runs and no other passed at the first try. Three of the four others needed a
second try and the last one a third, because of one to three pauses or one click in 20 s. At a load of
about 50, the delay was 40 to 62 ms and the sound came 65 to 87 ms before the picture.
Up to 23 ms at the start of a sound were not heard.

The picture is the later part here because this viewer drew with the processor and
on a virtual screen, and the program that looks at the window adds up to one picture. Nothing
holds the sound back to wait for the picture, because that would make the delay of both larger.

## Clocks that drift

In a unit test of the buffer, a source plays for 30 minutes at a clock that is 300 ppm slower, 40 ppm slower,
the same and 300 ppm faster. There is no break, and the delay stays the same.

The real way ran for 30 minutes, two times with each sign. The clock of the client's PulseAudio was 300 ppm
wrong, which is more than two real sound cards differ. Nothing done about it would be 540 ms at the end.

| Clock of the client | Delay: first / median / last | Pauses in 30 minutes | All pauses together |
|---|---|---|---|
| 300 ppm fast | 38 / 65 / 72 ms | 9 | 123 ms |
| 300 ppm fast | 50 / 55 / 80 ms | 10 | 132 ms |
| 300 ppm slow | 45 / 46 / 33 ms | 2 | 69 ms |
| 300 ppm slow | 64 / 55 / 48 ms | 8 | 62 ms |

The delay moved up at a pause, by 6 to 44 ms, and by 3 ms each time that a piece came nearly too late: in the
third run from 43 to 55 ms in 17 minutes. It went down again slowly after 5 minutes without one. After a
few of the pauses it was 120 to 160 ms for up to 5 s, until the client left out what was too much.

**What made the pauses.** The load was 20 to 57 on 32 threads in these runs. In two more runs of 15 minutes, a program
looked each 10 ms at how long each thread had waited for a processor. There were six pauses:

- The longest one (59 ms) came from the machine: vmlab-hv itself gave out its sound 88 ms late. The
  same was true of the longest pause (185 ms) of a later run.
- In four, threads of the way had waited 6 to 16 ms, and the client held 10 ms back.
- One (18 ms) is not explained.

In a later pair of runs, two containers had a pause at the same instant. In one of them, the virtual sound device
had waited 50 ms for a processor then.

A client that holds 20 ms back in place of 10 ms had as many pauses as the other in 20 minutes at the same time, two
each. So it stays at 10 ms. It holds more by itself after the first piece that is late.

## What stays open

- **Short pauses.** No real run of 30 minutes was without one: there were 2 to 10 in each. Only the unit test
  of the buffer shows 30 minutes without a click. The delay did not grow with the difference of the clocks.
- **Their causes are not all known.** Of the six pauses in the two runs of 15 minutes, four came together with threads
  that waited for a processor, one came from the machine, and one is not explained.
- **vmlab-hv sometimes gives out its sound 90 to 200 ms late** on a busy computer. This is not repaired.

These tests also found that an online snapshot could not be restored when the guest had closed its sound
stream before it. To see it on a version without the repair: start a Linux guest with `audio = true`, play a tone in it and let it end,
then `vmlab snapshot create --vm <vm> after-tone` and `vmlab snapshot restore --vm <vm> after-tone`. The HDA
refused the format 0 that Linux writes when it closes the stream. It is repaired, and
`snapshot_after_guest_closes_sound_stream` and the scenario `record_sound` test it.

## A codec or none

30 s of sound in pieces of 5 ms, as a guest plays them. Without a codec they are 1536 kbit/s.

| | Silence | Tone | Noise | Like music | Delay that it adds | Processor time for 30 s |
|---|---|---|---|---|---|---|
| None, and zstd when it helps | 64 | 1453 | 1418 | 1493 | 0 | 0.04 s |
| FLAC, 5 ms | 28 | 188 | 633 | 378 | one piece | 0.05 s |
| Opus, 5 ms at 128 kbit/s | 6 | 162 | 94 | 158 | 5 ms and 2.5 ms | 0.07 to 0.22 s |
| Opus, 20 ms at 96 kbit/s | 1 | 119 | 63 | 118 | 20 ms and 2.5 ms | 0.07 to 0.22 s |

The sizes are in kbit/s. All three libraries have a BSD licence, so the licence decides nothing:
zstd is in vmlab already, and FLAC or Opus would be a new C library.

**There is no codec.** The sound of a machine is 3 % of a connection with 50 Mbit/s, and less than
1 % of what a video in the same window takes. A codec would save that and cost delay, and Opus
changes the sound. An idle machine sends nothing or silence, and zstd makes silence 24 times
smaller. A later version can add a codec as one more kind of message.

## The microphone

The guest hears nothing before the user has turned the microphone on in the menu of the window,
and then the title begins with `[microphone on]`. The sound server of the client records only
while the guest does. After it is off again, or when `"microphone": false` is in the
`server.json`, the guest hears silence and nothing at the client records. The tests look at each of these.

| Sound server of the client | From the speaker to the program in the guest |
|---|---|
| PulseAudio | 17 to 21 ms, 62 ms like Wi-Fi |
| PipeWire | 10 to 18 ms |

## Guests

| Guest | Sound card | Sound at the client | Microphone |
|---|---|---|---|
| Linux (Ubuntu 26.04) | Intel HDA | 36 to 50 ms later, see above | works |
| Windows 11 (24H2) | Intel HDA | 47 / 36 / 47 ms later, 27 / 40 / 56 ms before the picture, no break | works. Windows records it at half of its height, its default level |
| macOS 13.5 on the M1 machine | USB | as it leaves the guest, 35 to 39 ms later with PulseAudio and 53 to 57 ms with PipeWire | vmlab gives this guest none |

The M1 machine is emulated, and its guest made pauses of its own in the tone: 0.2 s in 20 s, and much more
in the last run. Every jump in the sound at the client was one of the guest, in all four runs (31
of 31, 53 of 53, 210 of 213 and 1,783 of 1,787), so the way to the client added none. macOS was tested by hand, because its
disk is not in the e2e suite. The picture was not compared with the sound there.

A recording of the machine with `vmlab record` ran at the same time in the tests with Linux and Windows,
and had the whole sound too.

## WSL

Tested with the real parts: a Windows 11 guest (24H2) of vmlab with nested virtualization, WSL 3.0.5,
WSLg 1.0.79 and no graphics card. The client and its window ran in WSL. The sound was taken at the
sound card of this Windows, so the numbers have all of WSLg and Windows in them.

| | Result |
|---|---|
| Sound | works, 130 ms after the guest at first. After a disturbance it was 266 ms, and `paplay` in the same WSL had such disturbances too |
| Gaps | some in the first 0.8 s of the first sound of a window, until the client knows how much the sound server takes at once. Then none for 18 s, and 0.2 s in all at one place of a tone of 60 s |
| Microphone | works. It is off at first, the menu turns it on, and a voice reaches the guest about 0.2 s later. In three tries 1,988 to 1,999 of its 2,000 periods arrived. Turned off again, the guest hears exact silence |
| Not tested | a real Windows computer with its own sound card, Bluetooth, and WSL 1 |

The sound server of WSLg is PulseAudio with a sink that takes about 50 ms at once. The first version of the client
could never have more than 21 ms there, and had 750 gaps in 15 s and a delay of 390 ms. So the client now doubles what it
keeps in the server each time that the server ran out of sound, up to 250 ms. It begins with 21 ms,
which is enough for a normal PulseAudio.

## To do it again

```sh
VMLAB_E2E_LEGACY_STORE=<templates> just e2e::run --only server_sound server_sound_windows
VMLAB_E2E_SOUND_SECS=1800 VMLAB_E2E_LEGACY_STORE=<templates> just e2e::run --only server_sound
VMLAB_E2E_SOUND_LINK="delay 5ms rate 50mbit" VMLAB_E2E_LEGACY_STORE=<templates> just e2e::run --only server_sound
VMLAB_SOUND_FILES=<folder> cargo test --release sound_sizes -- --ignored --nocapture
```
