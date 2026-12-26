# Sound of macOS on the M1 machine: from the DMA buffer of the guest into PipeWire (card #3270)

**What is built:** models of the Mac mini's own sound hardware (the audio DMA engine, the I2S blocks, the speaker amplifier, the headphone
codec), so that Apple's own drivers play and no driver of ours is in the guest. A playback path in which PipeWire's callback reads the
DMA buffer of the guest itself.
**Target latency:** a sound of the guest is at the monitor of the PipeWire node after 30 ms (median, quiet host), and after 45 ms while Doom runs.
**Copies:** 1, from guest memory to the buffer of PipeWire. The HDA of the x86 machines makes 3.
**Cards:** 6. The first answers the biggest unknown, a check in Apple's DMA driver that stops the kernel today (section 1.3).
**What a boot showed:** with the sound nodes back in the device tree and scratch models behind them, macOS 13.5 loads all its sound drivers and
offers "Mac mini Speakers" as its default output. The first sound that it plays ends in a kernel panic. No tone has been heard yet.

Card #3270 built nothing. Marks: **[M]** our own measurement for this card, **[D]** taken from a document or from code, with the place,
**[G]** a guess that a build step must test. What was run is in [reports/card-3270.md](reports/card-3270.md).

Public sources: the Linux tree of Asahi (`https://github.com/AsahiLinux/linux`, branch `asahi`) and m1n1 (`https://github.com/AsahiLinux/m1n1`,
commit `1c6e5d891462`). A path without another name below is in one of the two, or in this repository.

## 1. The hardware (point 1)

### 1.1 The direction

| | Way | Driver in the guest | Cost | Use |
|---|---|---|---|---|
| O1 | Emulate the sound hardware of the J274 | Apple's | 6 cards | **Recommended, and what this file designs** |
| O2 | A USB Audio Class device on the xHCI that the machine has for its keyboard | Apple's USB audio driver, which macOS brings **[M: its kext is on the real Mac]** | About 3 cards **[G]**. One isochronous transfer for each ms, so about 1,000 more USB transfers a second on emulated CPUs, and the buffers of the USB driver on top | The fallback when step 1 of section 8 fails |
| O3 | A sound driver of our own | Ours | About 6 cards **[G]**, and one more for each macOS version. It must be signed and allowed in the guest, which changes a security setting of the machine | Only when O1 and O2 both fail, and only by a decision of the operator |

### 1.2 The parts

The device trees of 13.5 and 27.3.1 for the J274 have the same sound nodes, with the same property names and sizes. The one difference is a
property on `/product/audio` that only 27.3.1 has, `supports-audio-mix` **[M]**. So one set of models should serve both. Whether the drivers of
27.3.1 use the hardware in the same way is not measured **[G]**.

| Part | Public source | In the machine today |
|---|---|---|
| Audio DMA engine (ADMAC), `0x2_3820_0000`, 24 channels, AIC line 626 | `drivers/dma/apple-admac.c`, `proxyclient/m1n1/hw/admac.py`, `t8103.dtsi` | **New** |
| I2S clusters `0x2_3840_0000` and their switch `0x2_3830_0000`, AIC lines 619 to 624 | `sound/soc/apple/mca.c`, `hw/mca.py` | **New** |
| Clock generator of the sample rate (NCO), `0x2_3b04_4000` | `drivers/clk/clk-apple-nco.c` | A plain register file (`hv/crates/vmlab-hv-vmm/src/apple.rs:4638`). Enough until a boot shows that the rate must be read from it |
| Speaker amplifier TAS5770L, one, I2C bus 1 address `0x31` | `t8103-j274.dts`, `sound/soc/codecs/tas2770.c`, `experiments/speaker_amp.py` | **New**, a register file |
| Headphone codec CS42L83, I2C bus 2 address `0x48`, interrupt on pin 183 | `t8103-j274.dts`, `sound/soc/codecs/cs42l42.c`, `cs42l83-i2c.c`, `hv/trace_codecs.py` | **New** |
| I2C controllers | | Yes. A chip is an `I2cTarget` (`hv/crates/vmlab-hv-devices/src/apple/i2c.rs:109`) |
| GPIO pins with interrupts, AIC lines | | Yes (`Pinctrl::open_drain`, `Aic::irq_line`) |
| DART of the audio DMA (`dart-sio`, stream 2) | `t8103.dtsi` | Yes. Only stream 1 is on at power-on. Stream 2 must be on too, by `set_streams_enabled_at_power_on` (`apple/dart.rs:317`) |
| Power gates | | Yes, they answer "on" |
| The SIO coprocessor, for sound on the display | `drivers/dma/apple-sio.c` | No, and not needed for the speaker and the headphones |

The ADMAC takes descriptors (address, length, flags) through a ring of 4 for each channel. It gives a report for each finished one, with the time of
the end as a count of a 24 MHz counter **[D: `hw/admac.py`, `apple-admac.c`]**.

### 1.3 What macOS 13.5 did with scratch models behind these parts [M]

- All drivers attach: 3 I2S clusters, the switch, the DMA controller, the amplifier, the codec and its headset button. `coreaudiod` stays alive.
- With the codec nodes and without the speaker nodes, macOS lists no output, and `afplay` ends with an error.
- With both, it lists one: "Mac mini Speakers", 2 channels, 48,000 Hz, the default output.
- The scratch codec said "a headphone is plugged in". The driver ran its detection and read the plug type, and still no headphone output came.
- At the first sound, the DMA driver stops all channels, changes one control register (offset `0x10`, with no public name), and reads the counter
  of the engine 8 times. Then the kernel panics on a check that the driver's clock scale is at least 1. No descriptor was written before that. This is the panic in the
  sound path that card #3002 saw (G363) and that made us take the nodes out.
- The tree of the restore image has only zeros in the clock table that the node of the DMA engine names (`/arm-io` `clock-frequencies`, its entries 77 and 78).
  With 24 MHz in both, the panic is the same. The table must be filled in any case **[G]**, but it is not the whole cause.

### 1.4 Which output first

| | Output | What it needs | Place |
|---|---|---|---|
| O4 | Speaker | The amplifier as a register file. macOS already chooses it **[M]** | **First to play** |
| O5 | Headphone jack | The codec with its registers, its interrupt and a plug that macOS accepts | **Second, and then the default**: true stereo, no speaker filter |
| O6 | Display (HDMI) | The SIO coprocessor as an RTKit model, its DMA protocol, and the sound endpoint of the display coprocessor | Not planned |

The speaker comes first because it needs the fewest unknowns, not because it sounds best. The Mac mini has one speaker, and macOS shapes the sound
for it. The filter values belong to the real speaker. The machine never gets calibration values of a real Mac: the nodes stay as the restore image has
them. Whether macOS plays the speaker with these is tested in step 2 **[G]**. The two outputs share the DMA engine and the I2S blocks, so the second
costs only the codec. When a plug is in, macOS moves the sound to the headphones by itself.

## 2. The path of one sample (point 2)

Today, HDA: guest memory to a `Vec` (`hda/mod.rs:368`), the `Vec` to our ring (`audio/pipewire.rs:318`), the ring to the buffer of PipeWire
(`audio/pipewire.rs:235`). That is 3 copies and a queue of 512 to 2,048 frames.

The M1 machine:

1. The program and `coreaudiod` write the mixed sound into the DMA buffer in guest memory. That is macOS, the same as on a real Mac.
2. The model of the ADMAC keeps, for each running channel, the descriptors and a position in frames. It reads no sound.
3. The callback of PipeWire asks the channel for `n` frames. The channel translates the address through the DART and copies the frames from guest
   memory **into the buffer of PipeWire. This is the one copy.**
4. PipeWire mixes and converts for the sound card of the host. That is outside our process and is the same for each program.

**No ring stands between.** The buffer of the guest does that work. On the real Mac the buffer of the headphone output has 15,840 frames, 330 ms at
48 kHz **[M]**, so what was played stays in memory for a long time after. The callback reads a distance `D` behind the position that the guest sees:

```
guest writes here                       the position the guest sees: L
        |                                             |
 ... [new sound] ...                [n frames read now][ D frames ] L ...
```

| What stands against one copy | Answer |
|---|---|
| Address translation | `Dart::translate` (`apple/dart.rs:538`) for each piece that is contiguous. A page is 16 KiB, 2,048 frames of 8 bytes, so a call of 256 frames has at most 2 pieces for a page border and 1 more for the wrap |
| The wrap of the buffer, and descriptors of any length | The channel keeps the last descriptors and copies piece by piece |
| Sample format | The DMA carries 24 bits in 32-bit words **[M, on the real Mac]**. PipeWire has this format (`S24_32_LE`), so nothing is converted. A 16-bit stream is `S16_LE` |
| Channel layout | Headphones: 2 channels, straight. The speaker of the real MacBook has 4 channels in one frame **[M]**. That of the Mac mini is seen in step 1 **[G]**. Picking the channel is done in the same pass |
| Sample rate | The rate of the I2S block goes to PipeWire as the rate of the stream, and PipeWire converts. macOS offers 48,000 Hz **[M]** |
| Volume | The volume of the codec (registers `0x2301`, `0x2303`) and of the amplifier is a factor in the same pass. It is not set as the volume of the PipeWire node, which belongs to the user |
| A late guest | `D`, see section 3. The callback cannot see that sound is late: it would play what the buffer held 330 ms before |
| A buffer that goes away while the callback reads | One lock for each channel, held for the translation and the copy, some microseconds. The guest's write that stops the channel takes the same lock, so after it the callback reads nothing more |
| A page that the guest took out of the DART | Silence for that piece, and a count in the log. No error in the DART register, because a real engine would have read this address earlier, and an error there can stop the kernel |

What another copy would buy:

- **At a stop** the last `D` frames are copied one time into a small buffer, so that the end of a short sound is not cut and macOS can free its memory at once.
  This is the one exception, and it happens only at a stop.
- **A ring** would protect against a guest that frees or writes over sound less than `D` after its time. macOS does not do that on a real Mac with a buffer of 330 ms.
  If step 4 shows that it clears played frames early, the ring comes back with 1 more copy and the same delay.

**A card of its own:** HDA and virtio-snd can use the same pull and save 2 copies and the ring. Their buffers are shorter and the guest sees the position in
another way, so this is not part of the 6 cards.

## 3. The clock (point 3)

**D1. The clock of the machine moves the DMA position, and the callback of PipeWire corrects its speed.** A pure pull would stop the guest when PipeWire stops, and
macOS would wait. A pure timer drifts against the sound card and must drop or repeat a frame now and then.

- The position is `L(t) = L0 + rate * (t - t0)`, computed from the clock of the machine (`MachineClock`, `hv-vmm/src/virt.rs`). No thread counts frames.
- One timer for each running channel fires at the end of the next descriptor. It writes the report and raises the interrupt.
- The time in the report is the computed end, not the time at which the timer ran. macOS takes the rate of the device from these times, so a late timer or a late
  vCPU does not disturb it.
- Each callback compares the distance to `L` with `D`. A slow filter changes `rate` by at most 200 ppm. This is about the difference between two real clocks, so
  no sample is converted, dropped or repeated.
- The tree has two properties that name the largest drift between the sound clock and the time of the system (`/product/audio`, names only). If macOS rejects
  200 ppm, the limit gets smaller **[G]**.

**D2. The position that the guest sees is `L`**, by the residue register and the reports. The delay `D` is not reported: the guest has no register for it.
The picture of a video in macOS is then 11 ms ahead of its sound at the start value of `D`, and 48 ms at its largest.

**D3. A late guest.** The driver of the real Mac writes at least 114 frames (2.4 ms) before the position **[M]**. With `D` the guest may be `2.4 ms + D` late. `D`
starts at 256 frames (5.3 ms). It grows by 256, up to 2,048 (42.7 ms), as the queue of HDA does today (`audio/pipewire.rs:18-22`). It goes back after 10 minutes without a
late write. To find a late write, the callback keeps a hash of each piece that it played and compares it with the memory 20 ms later. A difference means that
the guest wrote too late. The hash reads the frames that the callback has in its cache already, and a boot tests that it finds each gap **[G]**.

**D4. Stop, pause and reset.** The clock of the machine stands still in a pause, and so does `L`. The node then plays silence. After it, `D` is set again without a jump of `L`.

## 4. Latency (point 4)

From the call of the program to the monitor of the PipeWire node, headphones, quiet host:

| | Stage | ms | Source |
|---|---|---|---|
| L1 | The program waits for the next buffer of macOS: 512 frames, the mean is half | 5.3 | **[G]** 512 is the usual size, step 4 reads it |
| L2 | That buffer is played from its start | 10.7 | **[G]** the same |
| L3 | Distance that the driver keeps to the position | 2.4 | **[M]** 114 frames on the real Mac |
| L4 | `D` at its start value | 5.3 | Ours |
| L5 | One quantum of PipeWire, 256 frames | 5.3 | Ours, asked with `node.latency` |
| | **Sum** | **29.0** | **Target: 30, and 45 while Doom runs** (`D` up to 1,024) |

16 of the 29 ms are the buffer of macOS, which a program can make smaller. With 128 frames the sum is 17 ms.

| Compared with | ms | Source |
|---|---|---|
| Linux guest, HDA, quantum 256 | 13.9 least, 16.9 median | **[D]** commit `58b4cb03f`, `hv/crates/vmlab-hv-tests/tests/audio_latency.rs`. Not measured again here |
| Linux guest, HDA, default quantum | 13.6 least, 18.0 median | The same |
| Target of the HDA | 20 | **[D]** `hv/docs/plans/hv-audio/notes/07-latency.md` |
| Windows guest | No number | Only breaks in the sound were measured (`hv/docs/hda-load-quality.md`) |

The 20 ms of HDA are not the target here: that test plays through ALSA with a small buffer of its own, and macOS puts its mixer with 512 frames before the driver.

**How it is measured.** The method of `audio_latency.rs`: a null sink of its own in PipeWire, the example `monitor_tap` that takes the time of each frame, and a
program in the guest that writes a mark to the serial port of the agent and starts a click. The clocks are set against each other by the time of the shortest round trip.
The report gives the least, the median and the largest of 50 clicks, with the program's buffer at 512 and at 128 frames.

## 5. CPU cost and Doom (point 5)

- **The host side** is one call each 5.3 ms, of 2 KiB, with at most 3 translations, and one timer event for each descriptor. That is under 0.1 % of one CPU **[G]**. PipeWire's
  thread has no real-time priority, because it gave more gaps with it (card #447, comment in `audio/pipewire.rs`).
- **The guest side** costs more: `coreaudiod` runs on emulated CPUs and must fill a buffer each 10.7 ms. Doom at 24.7 pictures a second kept 5.2 of the 32 CPUs of
  helios busy (mean) **[D: `reports/card-3107.md`]**. That build had no sound, so no number says how late the sound threads of macOS run. Step 4 measures it.
- **The risk is a sound thread that waits, not the load.** A mutex in the emulator or a slow translation of new code can hold one vCPU for some ms. The longest wait
  sets the smallest safe `D`.
- **The smallest safe queue** is found and not chosen: the test of step 4 reads the same tone at 0, 2, 5, 10, 20 and 40 ms behind the position in one run and counts the breaks in
  each. The scratch probe of this card has this method already. `D` starts at the smallest one without a break on a quiet host.
- If a break stays at 42.7 ms while Doom runs, the cause is a vCPU that stands still, and a longer queue is the wrong repair. That is then a finding for a speed card.

## 6. The switch, and what stays as it is (point 6)

- **`audio = true` stays the switch.** Today validation refuses it for the J274 (`src/config/hypervisor.rs:707`), and so does vmlab-hv
  (`hv-vmm/src/apple.rs:1948`). Step 2 opens both for the `j274` board with the macOS profiles, with a new `AudioDevice` for the machine. The node keeps its name, `vmlab.<lab>.<machine>`.
- **Without it nothing changes.** The six rows of `REMOVALS` that take the sound nodes out (`apple/macos_tree.rs`, `AUDIO_REASON`) get a condition "a machine without audio".
  No model is made and no clock entry is filled. A test compares the filled tree without audio with the one of today, byte by byte. The Linux machine (`asahi`) stays refused.
- **The display's sound** (`DP_AUDIO_REASON`) stays out in both cases.
- **PulseAudio backend:** the same pull, from its worker thread. It has no clock to follow, so it corrects the speed by the fill level of the server.
- **Null backend**, for a host with neither: the clock runs without a correction, and nobody reads the sound. macOS sees no difference. The same holds when PipeWire ends while the
  machine runs.
- **`vmlab record`** has no sound today for any machine (PRD section 11.1), and this design does not add it. A later recorder can use the same pull with a second reader.
- **Snapshots:** the models save their registers, rings and position like each other device. A restore starts `L` at the time of the restore, and the node plays silence until `D` is
  reached. A machine with the GPU takes no online snapshot today, so this is tested without the GPU.
- **Microphone:** later, not in the 6 cards. The nodes of the input stay, because the codec driver names them, and the input gives silence. `microphone = true` stays refused with a text of its own.
  The way is the same in reverse: an RX channel of the ADMAC, filled by the capture callback.

## 7. Tests (point 7)

| | Test | Apple file | Where |
|---|---|---|---|
| T1 | ADMAC: a small program of ours writes tables, descriptors and a ramp into guest memory. Reports, interrupts, residue, the wrap, a stop in the middle, an unmapped page, 4 descriptors in the ring | No | `just ci::check` |
| T2 | The reader: a ramp through a fake sink with a clock that is 200 ppm fast, and one that stands still for 100 ms. Each frame comes one time. The count of copies is pinned by a sink that hands out its own buffer and sees one write | No | `just ci::check` |
| T3 | The codec and amplifier against the public default registers, and the plug interrupt | No | `just ci::check` |
| T4 | The tree with `audio` and without | No, a made-up tree | `just ci::check` |
| T5 | A tone of 60 s from macOS, taken at the monitor and compared with its source: no break, on a quiet host and while Doom runs | Yes, on helios only | By hand, with a script in `hv/scripts` |
| T6 | Latency of 50 clicks (section 4) | Yes, on helios only | The same script |
| T7 | The operator listens: a system sound, a song of 2 minutes, a video for the lips, Doom with sound, the volume keys. One line for each: good, or what is wrong | Yes | The desktop of the operator |

## 8. The build steps (point 8)

13.5 comes first, 27.3.1 last. Each step is one card.

| | Card | Ends when | Boots | What would show that the direction is wrong |
|---|---|---|---|---|
| B1 | **The audio DMA engine, and the clock check.** The ADMAC model with T1. Find what the driver wants from the control register `0x10`, the counter and the clock table | macOS 13.5 plays a tone of 20 s into nothing: descriptors come, reports go, no panic. The descriptor lengths, the channels and the layout of a frame are written down | 6, each restart after a panic counted | The check still fails after 6 boots, or the driver needs a part with no public source. Then O2 |
| B2 | **The machine with `audio = true`.** I2S blocks, switch, amplifier, clock entries, the tree condition, validation, snapshots, T4 | A lab with `audio = true` shows the speaker, and one without it is the same as before | 3 | macOS wants calibration values before it starts the speaker. Then B5 comes before B4 |
| B3 | **The pull into PipeWire.** The reader, the speed correction, `D`, the stop, the three backends, T2 | T2 passes, and a synthetic guest plays a tone through a real PipeWire with 1 copy | 0 | The correction cannot hold `D` within 128 frames. Then a pure pull |
| B4 | **macOS is heard.** B2 and B3 together, T5 and T6, the smallest safe `D`, Doom | 60 s without a break in both cases, latency at or under the target, T7 by the operator | 5 | Breaks at `D` = 42.7 ms, or macOS clears played frames early |
| B5 | **Headphones.** The codec with its plug, T3 | "External Headphones" is the default, in stereo, and T5 passes there | 5 | The plug is not accepted after 5 boots. Then the speaker stays the output |
| B6 | **27.3.1.** T5 to T7 on it, and what its drivers ask for in addition | The same numbers as 13.5 | 5 | Its drivers use the SIO coprocessor for the speaker |

B3 needs no result of B1 and can be built at the same time. B1 is first because everything else is lost work for O1 when its check cannot be passed.
In B1, three ideas are tried in this order: the control register holds a divider of the counter and must not read as zero; the driver takes its scale from
another entry of the clock table; it measures the counter against the time of the kernel and wants another rate. A trace of the real Mac's accesses to these registers, names and offsets
only, is allowed and settles it if the three ideas fail.

## 9. Risks

| | Risk | What is done |
|---|---|---|
| R1 | The clock check of the DMA driver (section 1.3) | B1, first |
| R2 | A thread of macOS is late on emulated CPUs, by more than `D` | Measured in B4. `D` grows |
| R3 | macOS switches off a speaker without real calibration | B2 shows it. The headphones need none |
| R4 | macOS measures the clock of the device and does not accept its correction | The limit gets smaller, or the correction moves into PipeWire's own rate converter (`pw_stream` rate control), at some CPU cost and no extra copy of ours |
| R5 | The callback reads guest memory while the guest writes there | Harmless for the host. The worst case is a click |
