# Sound of macOS on the M1 machine: from the DMA buffer of the guest into PipeWire (card #3270)

**The plan since card #3409 is a USB sound device of our own (section 10).** macOS 13.5 plays a tone of 20 s through it with its own USB driver, and it arrives whole in PipeWire.
**The way through Apple's own sound hardware (sections 1 to 9) stands still** at the FIFO of the I2S switch. Its models stay in the tree, and no machine has them.
The rest of this file up to section 9 is the design of that way. The latency target and the decisions of the operator hold for both.

**What that way builds:** models of the Mac mini's own sound hardware for the headphone jack (the audio DMA engine, the I2S blocks, the headphone codec),
so that Apple's own drivers play and no driver of ours is in the guest. PipeWire's callback reads the DMA buffer of the guest itself.
**Target latency:** a sound of the guest is at the monitor of the PipeWire node after 30 ms (median, quiet host), and after 45 ms while Doom runs.
**Copies:** 1, from guest memory to the buffer of PipeWire. The HDA of the x86 machines makes 3.
**Cards:** 6. The first two answer the two unknowns that can stop the plan: a clock check in Apple's DMA driver, and a plug that macOS accepts.
**Decided by the operator:** the headphones are the only output, a USB sound device is the fallback, and the latency target is the one above (section 1.5).
**What the boots showed:** with models behind the sound nodes, macOS 13.5 loads its sound drivers. With the codec model of step B2 (card #3284) it lists the headphones as its
default output, without the speaker. When the speaker was there too, as a probe, macOS chose it, and the first sound ended in a kernel panic. No tone has been heard yet.
**Step B1 FAILED after 6 boots (card #3283) and 3 more (card #3335).** The clock check passes now: the driver wanted a second clock, which has a model. The driver then sets up the engine and the headphone path,
and stops at a FIFO in the I2S switch that has no model (section 1.3). [reports/card-3283.md](reports/card-3283.md), [reports/card-3335.md](reports/card-3335.md)

Card #3270 built nothing. Marks: **[M]** our own measurement for this card (or for card #3283 where it is named), **[D]** taken from a document or from code, with the place,
**[G]** a guess that a build step must test. What was run is in [reports/card-3270.md](reports/card-3270.md).

Public sources: the Linux tree of Asahi (`https://github.com/AsahiLinux/linux`, branch `asahi`) and m1n1 (`https://github.com/AsahiLinux/m1n1`,
commit `1c6e5d891462`). A path without another name below is in one of the two, or in this repository.

## 1. The hardware (point 1)

### 1.1 The direction

| | Way | Driver in the guest | Cost | Use |
|---|---|---|---|---|
| O1 | Emulate the sound hardware of the J274 | Apple's | 6 cards | **Stands still** since cards #3283 and #3335. Sections 1 to 9 design it |
| O2 | A USB Audio Class device on the xHCI that the machine has for its keyboard | Apple's USB audio driver, which macOS brings **[M: its kext is on the real Mac]** | About 3 cards **[G]**. One isochronous transfer for each ms, so about 1,000 more USB transfers a second on emulated CPUs, and the buffers of the USB driver on top | **The plan**, chosen by the operator as the way when step B1 or B2 of section 8 fails. Section 10 |
| O3 | A sound driver of our own | Ours | About 6 cards **[G]**, and one more for each macOS version. It must be signed and allowed in the guest, which changes a security setting of the machine | Only when O1 and O2 both fail, and only by a decision of the operator |

### 1.2 The parts

The device trees of 13.5 and 27.3.1 for the J274 have the same sound nodes, with the same property names and sizes. The one difference is a
property on `/product/audio` that only 27.3.1 has, `supports-audio-mix` **[M]**. So one set of models should serve both. Whether the drivers of
27.3.1 use the hardware in the same way is not measured **[G]**.

| Part | Public source | In the machine today |
|---|---|---|
| Audio DMA engine (ADMAC), `0x2_3820_0000`, 12 pairs of channels (24), AIC line 626 | `drivers/dma/apple-admac.c`, `proxyclient/m1n1/hw/admac.py`, `t8103.dtsi` | The model is there (`apple/admac.rs`, card #3283), and so is its second clock (`apple/admac_clock.rs`, card #3335). No machine has them yet |
| I2S clusters `0x2_3840_0000` and their switch `0x2_3830_0000`, AIC lines 619 to 624 | `sound/soc/apple/mca.c`, `hw/mca.py` | **New** |
| Clock generator of the sample rate (NCO), `0x2_3b04_4000` | `drivers/clk/clk-apple-nco.c` | A plain register file (`hv/crates/vmlab-hv-vmm/src/apple.rs:4807`). Enough until a boot shows that the rate must be read from it |
| Speaker amplifier TAS5770L, one, I2C bus 1 address `0x31` | `t8103-j274.dts`, `sound/soc/codecs/tas2770.c`, `experiments/speaker_amp.py` | Not built. A scratch model of it is used in step B1 only |
| Headphone codec CS42L83, I2C bus 2 address `0x48`, interrupt on pin 183 | `t8103-j274.dts`, `sound/soc/codecs/cs42l42.c`, `cs42l83-i2c.c`, and the data sheet of the CS42L42 (DS1083F8) | The model is built (`apple/cs42l83.rs`, card #3284). No machine has it until step B3 |
| I2C controllers | | Yes. A chip is an `I2cTarget` (`hv/crates/vmlab-hv-devices/src/apple/i2c.rs:109`) |
| GPIO pins with interrupts, AIC lines | | Yes (`Pinctrl::open_drain`, `Aic::irq_line`) |
| DART of the audio DMA (`dart-sio`, stream 2) | `t8103.dtsi` | Yes. Only stream 1 is on at power-on. Stream 2 must be on too, by `set_streams_enabled_at_power_on` (`apple/dart.rs:317`) |
| Power gates | | Yes, they answer "on" |
| The SIO coprocessor, for sound on the display | `drivers/dma/apple-sio.c` | No, and not needed for the headphones |

The ADMAC takes descriptors (address, length, flags) through a ring of 4 for each channel. It gives a report for each finished one, with the time of
the end as a count of a 24 MHz counter **[D: `hw/admac.py`, `apple-admac.c`]**.

**24 channels or 56.** The driver of macOS showed 56 channels in the probe boot, and the public source has 24. Both are right: there are two controllers. The node `admac-sio`
has 12 pairs (24 channels), and `admac-aop-audio`, the engine of the always-on processor, has 16 pairs (32) **[M: the property `#dma-channels` in the trees of 13.5 and 27.3.1, and the
channel names in the boot]**. The I2S blocks use the first. **The model has 24 channels.** The second controller gets no model: its driver attached without one, and nothing of the headphones uses it.

### 1.3 What macOS 13.5 did with scratch models behind these parts [M]

- All drivers attach: 3 I2S clusters, the switch, the two DMA controllers, the amplifier, the codec and its headset button. `coreaudiod` stays alive.
- With the codec nodes and without the speaker nodes, macOS lists no output, and `afplay` ends with an error.
- With the speaker nodes too, it lists one: "Mac mini Speakers", 2 channels, 48,000 Hz, the default output.
- The scratch codec said "a headphone is plugged in". The driver ran its detection and read the plug type, and still no headphone output came. **Answered by card #3284:** after the plug type the driver
  starts a measurement at `0x1b74` and waits for its end at `0x1b7c`. The scratch codec never reported that end. With it, macOS lists "External Headphones" (section 8, B2).
- At the first sound, the DMA driver stops all channels, changes one control register (offset `0x10`, with no public name), and reads the counter
  of the engine 8 times. Then the kernel panics on a check that the driver's clock scale is at least 1. No descriptor was written before that. This is the panic in the
  sound path that card #3002 saw (G363) and that made us take the nodes out.
- The tree of the restore image has only zeros in the clock table that the node of the DMA engine names (`/arm-io` `clock-frequencies`, its entries 77 and 78).
  The panic does not depend on them (card #3283). Whether another driver needs them is open **[G]**.
- **What the check reads [M, card #3283].** Each of the 8 samples reads the counter of the engine (`0x74`, `0x70`) and then two more words, at `+0x4` and `+0x0` of
  another register page. In our machine both words are 0 in all 8 samples. The register `0x10` has no part in it: the driver clears its bit 0 and the field of
  bits 4 to 6, whatever it reads.
- **The cause [M, card #3335].** The node `admac-sio` has two `reg` ranges. The second has 8 bytes and is a 64-bit clock, low word first. The driver compares it with the counter of the engine. With a clock at
  24 MHz there, the check passes. The nodes `aop` and `admac-aop-audio` name the same 8 bytes. The rate is ours: 24 MHz works, and the real one is not measured.
- **What comes after the check [M, card #3335].** The driver stops each channel and waits until bit 16 of its control register is set. The I2S driver takes the depth of its transmit FIFO from bits 24 to 30 of the DMA adapter
  word in the I2S switch, once, when it loads. Then it fills that FIFO with zeros: it writes a word to `+0xc` of the adapter and wants a change at `+0x8`. The scratch register file has no FIFO, and the kernel panics there. This is the stop now.

### 1.4 The output: the headphone jack

| | Output | What it needs | Place |
|---|---|---|---|
| O4 | Headphone jack | The codec with its registers, its interrupt, and a plug that macOS accepts | **The only output.** The machine has a headphone plugged in at all times |
| O5 | Speaker | The amplifier as a register file | Not built. Its nodes stay out of the tree. A scratch model serves step B1 as a probe |
| O6 | Display (HDMI) | The SIO coprocessor as an RTKit model, its DMA protocol, and the sound endpoint of the display coprocessor | Not planned |

The headphones give true stereo with no filter for a speaker, and they need no calibration values. The one unknown was the plug, and step B2 has answered it: macOS 13.5
lists the headphones as its default output, with 2 channels and without the speaker nodes **[M, card #3284]**.

**Why the speaker is still in step B1.** The clock check is reached only when macOS has an output. Today only the speaker nodes give it one. So B1 boots with the scratch amplifier and the speaker nodes of this
card's probe. Both stay on helios and go into no commit. B1 commits the model of the DMA engine only, which the headphones use in the same way. In B1 and B2 the I2S blocks
are the register files of the probe too, until B3 builds them. A boot of the probe ends at the first panic, so that macOS does not start again by itself.

### 1.5 Decisions of the operator (card #3270, 2026-12-26)

| | Question | Answer |
|---|---|---|
| 55 | Which output | Headphones only |
| 56 | What comes when Apple's drivers cannot be made to play on emulated hardware | A USB sound device, which macOS drives with its own driver (O2) |
| 57 | The latency target | 30 ms (median, quiet host), and 45 ms while Doom runs |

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
| Channel layout | 2 channels on the headphone output of the real Mac **[M]**, so they are copied straight. Step B3 checks the layout on the machine |
| Sample rate | The rate of the I2S block goes to PipeWire as the rate of the stream, and PipeWire converts. macOS offers 48,000 Hz **[M]** |
| Volume | The volume of the codec (registers `0x2301`, `0x2303`) is a factor in the same pass. It is not set as the volume of the PipeWire node, which belongs to the user |
| A late guest | `D`, see section 3. The callback cannot see that sound is late: it would play what the buffer held 330 ms before |
| A buffer that goes away while the callback reads | One lock for each channel, held for the translation and the copy, some microseconds. The guest's write that stops the channel takes the same lock, so after it the callback reads nothing more |
| A page that the guest took out of the DART | Silence for that piece, and a count in the log. No error in the DART register, because a real engine would have read this address earlier, and an error there can stop the kernel |

What another copy would buy:

- **At a stop** the last `D` frames are copied one time into a small buffer, so that the end of a short sound is not cut and macOS can free its memory at once.
  This is the one exception, and it happens only at a stop.
- **A ring** would protect against a guest that frees or writes over sound less than `D` after its time. macOS does not do that on a real Mac with a buffer of 330 ms.
  If step B5 shows that it clears played frames early, the ring comes back with 1 more copy and the same delay.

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
| L1 | The program waits for the next buffer of macOS: 512 frames, the mean is half | 5.3 | **[G]** 512 is the usual size, step B5 reads it |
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

**Built in card #3523:** the program is `hv/scripts/macos-m1-click/click.c`, and `hv/scripts/click-latency.py` drives it and gives the numbers. `audio_click.rs` (`vmlab-hv-tests`) tests the tool without macOS: it finds made-up delays of 12, 27 and 43 ms within 0.1 ms.
The time of a frame is the start of the cycle in which the null sink takes it, and its place in that cycle. A sound card adds its own buffer after that. The numbers of the USB sound device are in section 10.4.

## 5. CPU cost and Doom (point 5)

- **The host side** is one call each 5.3 ms, of 2 KiB, with at most 3 translations, and one timer event for each descriptor. That is under 0.1 % of one CPU **[G]**. The
  callback runs on our own thread of PipeWire's main loop, as for HDA, and that thread has no real-time priority. **Real-time priority was never tested.** Card #447 moved the callback to PipeWire's
  data thread on a host where that thread had no such priority either, and got more silent quanta (22 against 1 in 60 s) **[D: `hv/crates/vmlab-hv-devices/src/audio/DESIGN.md`]**.
  In this design the callback does the whole copy, so a late callback is a gap at once. Step B4 therefore measures three forms under load: our thread as it is, the data thread, and the data
  thread with real-time priority on a host that gives it.
- **The guest side** costs more: `coreaudiod` runs on emulated CPUs and must fill a buffer each 10.7 ms. Doom at 24.7 pictures a second kept 5.2 of the 32 CPUs of
  helios busy (mean) **[D: `reports/card-3107.md`]**. That build had no sound, so no number says how late the sound threads of macOS run. Step B5 measures it.
- **The risk is a sound thread that waits, not the load.** A mutex in the emulator or a slow translation of new code can hold one vCPU for some ms. The longest wait
  sets the smallest safe `D`.
- **The smallest safe queue** is found and not chosen: the test of step B5 reads the same tone at 0, 2, 5, 10, 20 and 40 ms behind the position in one run and counts the breaks in
  each. The scratch probe of this card has this method already. `D` starts at the smallest one without a break on a quiet host.
- If a break stays at 42.7 ms while Doom runs, the cause is a vCPU that stands still, and a longer queue is the wrong repair. That is then a finding for a speed card.

## 6. The switch, and what stays as it is (point 6)

- **`audio = true` stays the switch.** Card #3429 opened it for the USB sound device of section 10. For the way of Apple's hardware, step B3 was to open validation and vmlab-hv for the `j274` board with the macOS profiles, with a new `AudioDevice` for the machine. The node keeps its name, `vmlab.<lab>.<machine>`.
- **Without it nothing changes.** The six rows of `REMOVALS` that take the sound nodes out (`apple/macos_tree.rs`, `AUDIO_REASON`) split in two. The two rows of the
  speaker (under `/arm-io/i2c1` and `/arm-io/mca1/mca1a`) stay on every machine, with a reason of their own: the machine has no speaker. The four others (the codec's control node under `/arm-io/i2c2`, the loopback
  under `mca0a`, the codec output under `mca3a`, the codec input under `mca3b`) get the condition "a machine without audio". No model is made and no clock entry is filled. A test compares the filled tree without audio with the one of today, byte by byte. The Linux machine (`asahi`) stays refused.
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
| T3 | The codec against the public default registers, and the plug interrupt | No | `just ci::check` |
| T4 | The tree with `audio` (the four nodes of the codec and the loopback, and no speaker) and without | No, a made-up tree | `just ci::check` |
| T5 | A tone of 60 s from macOS, taken at the monitor and compared with its source: no break, on a quiet host and while Doom runs | Yes, on helios only | By hand, with a script in `hv/scripts` |
| T6 | Latency of 50 clicks (section 4) | Yes, on helios only | The same script |
| T7 | The operator listens: a system sound, a song of 2 minutes, a video for the lips, Doom with sound, the volume keys. One line for each: good, or what is wrong | Yes | The desktop of the operator |

## 8. The build steps (point 8)

**These steps stand still.** The cards that come next are in section 10.6.

13.5 comes first, 27.3.1 last. Each step is one card.

| | Card | Ends when | Boots | What would show that the direction is wrong |
|---|---|---|---|---|
| B1 | **The audio DMA engine, and the clock check.** The model of the ADMAC with T1. Find what the driver wants from the control register `0x10`, the counter and the clock table. The output is the speaker as a scratch probe, in no commit (section 1.4) | macOS 13.5 plays a tone of 20 s into nothing: descriptors come, reports go, no panic. The descriptor lengths are written down | 6, each restart after a panic counted, and 3 more by a decision of the operator. **All used: FAILED** (cards #3283 and #3335) | The check still fails after 6 boots, or the driver needs a part with no public source. **Then O2, the USB sound device** |
| B2 | **The plug.** The model of the codec with T3. Find which answers of the codec make macOS list the headphones | macOS 13.5, without the speaker nodes, lists the headphones as its default output, with 2 channels | 6 | The headphones are not listed after 6 boots. **Then O2, the USB sound device** |
| B3 | **The machine with `audio = true`.** I2S blocks, switch, clock entries, the tree conditions, validation, snapshots, T4 | A lab with `audio = true` plays a tone through the headphones into the null backend, and one without it is the same as before. The layout of a frame is written down | 3 | The headphone path asks for something that the speaker of B1 did not |
| B4 | **The pull into PipeWire.** The reader, the speed correction, `D`, the stop, the thread of the callback, the three backends, T2 | T2 passes, and a synthetic guest plays a tone through a real PipeWire with 1 copy | 0 | The correction cannot hold `D` within 128 frames. Then a pure pull |
| B5 | **macOS is heard.** B3 and B4 together, T5 and T6, the smallest safe `D`, Doom | 60 s without a break in both cases, latency at or under the target, T7 by the operator | 5 | Breaks at `D` = 42.7 ms, or macOS clears played frames early |
| B6 | **27.3.1.** T5 to T7 on it, and what its drivers ask for in addition | The same numbers as 13.5 | 5 | Its drivers use the SIO coprocessor for the headphones |

**Order.** B1 and B2 come first, because each can end O1 alone. They do not need each other and can run at the same time. If only one can start, it is B1: its register has no public description, and
all that comes after it (descriptors, reports, the position) is unseen, while the codec has a public driver and a public trace script. B3 starts only when both have passed. B4 needs no boot and no result of B1 or B2, but it is
of no use for O2 if both fail, so it starts after B1.

**In B1** (card #3283) the three ideas of this plan failed: the control register `0x10`, the clock table, and another rate of the counter. So did the frequencies of the CPU node and
a companion of the clock table. The last boot recorded what the driver reads, and card #3335 tested the idea that it gave, a clock at the second `reg` range of `admac-sio`. It was right. 3 more boots
got the driver as far as the FIFO of the I2S switch. By this plan O2 comes now. To go on with O1, the DMA adapter of the switch needs a model, and the bits of its `+0x8` must be found in a boot.

**B2 has passed (card #3284, 2 of 6 boots).** The order that decided it, in register numbers of the public driver (`0x1b7b` and `0x1b7c` are the second place of its `0x1309` and `0x130a`):
the tip sense (level in `0x1b77`, event in `0x1b7b`), the automatic detection (`0x1120`, its end in `0x1308`, the type in `0x1124`), then the bias and the short detector (`0x1b74`), and the end of the measurement
that follows (`0x1b7c`, with the level in `0x1b78`). The last step has no public description. The ring sense (`0x130f`) is reported too, but macOS lists the headphones without it.
The model needs a call of `poll` at its `deadline` for the debounce of the ring sense, and a reset by pin 11 of `pinctrl_nub`: step B3 wires both.

The ideas of B2 were, in this order: the scratch codec raised its interrupts in a simple way, and the driver waits for the plug event of the public order (tip sense, then the end of the detection); the driver reads the registers
for the headset button (`0x1b70` to `0x1b7c`) after the plug type, and the default values there mean "no plug"; `coreaudiod` offers the headphones only after some other node is there. A last test puts the
speaker nodes back as a probe. If macOS lists the headphones only with them, the choice "headphones only" cannot hold as it is, and the operator gets that question before B3.

## 9. Risks

| | Risk | What is done |
|---|---|---|
| R1 | The clock check of the DMA driver (section 1.3). Passed since card #3335. **B1 still failed**, at the FIFO of the I2S switch | O2, or a model of the DMA adapter with more boots, by a decision of the operator |
| R2 | A thread of macOS is late on emulated CPUs, by more than `D` | Measured in B5. `D` grows |
| R3 | macOS does not accept the plug, so it has no output at all | Closed for 13.5 by B2 (card #3284). Open for 27.3.1 until B6. O2 stays the way out |
| R4 | macOS measures the clock of the device and does not accept its correction | The limit gets smaller, or the correction moves into PipeWire's own rate converter (`pw_stream` rate control), at some CPU cost and no extra copy of ours |
| R5 | The callback reads guest memory while the guest writes there | Harmless for the host. The worst case is a click |

## 10. The USB sound device (cards #3409, #3430, #3489 and #3523)

`UsbAudio` (`hv/crates/vmlab-hv-devices/src/usb/audio.rs`) is a USB sound device with one output. It sits on the xHCI of the machine, and the driver of macOS serves it. Since card #3429
`audio = true` on a `macos-m1` VM attaches it, on port 4 of the hub of the keyboard and the tablet. How the two clocks go together is in [reports/card-3489.md](reports/card-3489.md), and the latency is in [reports/card-3523.md](reports/card-3523.md). How the device was found is in [reports/card-3409.md](reports/card-3409.md) and [reports/card-3430.md](reports/card-3430.md), and the switch is in [reports/card-3429.md](reports/card-3429.md).

### 10.1 What the device is, and why

| | Choice | Reason |
|---|---|---|
| Class | USB Audio Class 2.0, high speed | The hub of the built-in keyboard is a high-speed hub. A device of class 1.0 at full speed behind it would need split transactions, which our hub does not have |
| Format | 2 channels, 48,000 Hz, 16 bits (`S16_LE`) | The PipeWire backend carries it as it is, so nothing is converted |
| Packets | One each millisecond, 48 frames, 192 bytes, and 49 frames at most | At 0.125 ms the emulated CPUs would serve 8,000 packets a second. Longer packets add delay, and macOS keeps 1.5 packets more distance (section 10.4) |
| Speed | Adaptive, with no feedback endpoint (card #3430; it was asynchronous with one) | macOS did not follow the feedback, and it restarted the whole stream when it was late with the feedback packets (section 10.5, G1943). The frame clock of USB and the clock of the sound card are two clocks, and the sink brings them together (section 10.2, card #3489) |
| Volume | None in the device | macOS then uses its own |
| Name | "vmlab USB Audio", with the numbers of the built-in tablet and keyboard | The project has no USB vendor number |

Sources: "Universal Serial Bus Device Class Definition for Audio Devices" 2.0, its "Audio Data Formats" and "Terminal Types", and USB 2.0, all of USB-IF.

### 10.2 The way of a sample

1. macOS writes the mixed sound into buffers in guest memory and queues them on the isochronous ring of the controller.
2. The controller serves each packet at its time (`Xhci::iso_time`, `usb/xhci.rs`). The device has the sink read the packet from guest memory into its queue (`iso_out`, `usb/audio.rs`; `write_period_with`,
   `audio/pipewire.rs`; `push_with`, `audio/ring.rs`). **This is copy 1.**
3. The callback of PipeWire takes the frames from the queue into the buffer of PipeWire (`pop_max`, `audio/ring.rs`). **This is copy 2.**

**The two clocks (card #3489).** Packets come by the frame clock of our controller, and callbacks by the clock of the sound card. At each callback the sink compares the fill of the queue with its aim and tells the resampler of its own PipeWire stream to read a little faster or slower (`Follow`, `audio/follow.rs`; `RateMatch`, `audio/pipewire.rs`).
There is no resampler of ours and no further copy. The device asks for it with `HostAudio::open_following`. The HDA does not, and its way is unchanged.

**The callback runs inside the cycle that plays it (card #3523).** The stream has PipeWire's flag `RT_PROCESS`, so the callback runs on the data loop of PipeWire. Without the flag PipeWire makes a stream asynchronous and plays each buffer one cycle after the callback that filled it: 5.3 ms for nothing. The stream of the HDA has no such flag, as before.

| | Value | Reason |
|---|---|---|
| Aim | One callback and 192 frames (4 ms): 448 frames before a callback of 256, 192 after it. It was 240 (5 ms) until card #3523 | Of 1,374 s of packets of card #3430 at a load of 9 to 21, the latest came 4.7 ms late and 2 came over 3.3 ms late. At loads up to 42 and above, 47 of 1,532 s came over 5 ms late, some over 50 ms, and no small queue holds them |
| The aim grows | By 2 ms when a callback leaves less than 1.5 ms, up to 15 ms. After 30 s without that it shrinks by 0.25 ms a second, down to 4 ms. Each sound starts at 4 ms | Fewer breaks than a fixed aim of 5 ms on all recorded packets (section 10.4), with a shorter queue on a quiet host |
| Largest change of the rate | 2,000 millionths (3.5 cents) | Sound cards differ by some hundred |
| Speed of the control | Critically damped, 0.2 radians a second, behind a filter of 0.5 s | At 100 millionths the fill moves by about 10 frames, at 1,000 by about 90. It settles in 4 s and in 9 to 22 s |
| Fill before a callback, measured with macOS | 448 frames (median, 9.3 ms). It was 496 | Section 10.4 |
| Start | The first callback with more than the reserve begins in its middle | The fill is right from the first frame on |
| Empty queue | The reserve is filled again before the next frame | One gap and not many small ones |
| Sink that stands still | At twice the aim packets are left out until the queue is at its aim | The control would need ten seconds for that |

The rate is never exactly 1: the resampler has another path for that, and the sound moves by one frame when it leaves it.

There is no thread of ours between the two. The packet is served by the thread that serves the controller already, which waits for the time of each packet (`VmShared::wait_for_events`, `vmlab-hv-vmm/src/vm.rs`; `XhciController::iso_due`). Copy 2 runs in the callback.

**Why the second copy.** A packet is done for macOS when the controller says so, and macOS may then use its buffer again. The callback of PipeWire comes each 5.3 ms or later, so the frames must stay somewhere until
then. **One copy is possible** when the callback reads the queued packets from guest memory itself and the controller reports them done after that. macOS queues 29 to 64 packets ahead and its data is final 12 ms before the packet
is due (median, 4.4 ms at least), so there is time for it. The cost: the clock that macOS sees then hangs on the callback. The copy itself is 192 KB a second, so it is not worth that for its CPU time. It can be worth it for the queue of 13 ms.

### 10.3 What was changed around it

- **The xHCI** serves the timed endpoints of a built-in device by the frame clock, reports the wrap of its frame index (without it macOS restarted the stream each 2.048 s), and serves the packets that are due before it stops an endpoint.
- **The emulated CPU** runs the vector operations `FADD`, `FSUB`, `FMUL`, `FMLA` and `FMLS` on the FMA unit of the host, where result and flags are the same as those of SoftFloat. The sound thread of macOS filters each frame with them.
  It took 12 to 15 ms for a buffer of 10.67 ms, so most of the sound was lost. It takes 5.8 ms now (median, 8.2 ms at most of 249).

### 10.4 Numbers [M]

macOS 13.5, no GPU, 8 CPUs, on helios with a load of 17 to 30 on 32 CPUs. Spotlight of the guest was working all the time.

| | |
|---|---|
| Packets | 1,000.0 a second, 192 bytes each, one TRB each, an interrupt asked for each |
| How far ahead macOS queues | 64 packets (median), 60 to 64 on a quiet host. With the feedback endpoint it was 46, and 16 ms of feedback |
| How late a packet is completed | 57 to 63 us (median), 70 to 125 us (99 %). Before card #3430 350 us and 1,036 us |
| When the data of a packet is final | 12.3 ms before its time (median), 4.4 ms at least |
| Buffer of a program | 512 frames, called 11.2 to 11.5 ms (mean) before the time of its first frame |
| Distance that macOS keeps to the device | 1.5 packets and one frame: 73 frames for packets of 0.125 to 1 ms, 145 for 2 ms, 289 for 4 ms. The kind of clocking and the lock delay change nothing |
| Queue of the sink | 640 frames (median), 13.3 ms |
| CPU of the host | 3.89 CPUs without sound, 4.36 with it (two windows of 25 s each): **0.5 CPU for sound**, nearly all of it on the emulated CPUs. The thread of the controller took 0.036 without and 0.049 with sound, the callback 0.004 |

**Latency, measured with clicks (card #3523).** 50 clicks each, from the call of the program to the frame in PipeWire, ms. All in one boot, by turns, at a load of 9 to 14. The clocks are wrong by 0.6 ms at most.

| Sink | 512 frames: least / median / largest | 128 frames: least / median / largest |
|---|---|---|
| Before card #3523 | 28.4 / **32.7** / 38.9 | 20.6 / 21.8 / 23.5 |
| The same, 5 minutes later | 28.3 / **33.4** / 39.1 | 20.7 / 21.7 / 23.4 |
| Callback inside the cycle, aim 5 ms | 23.2 / 29.0 / 33.5 | 15.2 / 16.4 / 18.0 |
| **As it is now:** aim 4 ms that grows | 21.4 / **25.9** / 32.7 | 14.7 / 16.1 / 17.2 |
| The same, 4 minutes later | 22.2 / **27.6** / 32.9 | 14.4 / 15.5 / 17.2 |
| Aim 3 ms that grows (not taken) | 21.4 / 25.7 / 31.8 | 13.6 / 15.1 / 16.4 |
| As it is now, with a quantum of 128 (not taken) | 19.7 / 24.1 / 30.2 | 11.9 / 13.5 / 14.5 |

**The parts**, medians of the two sets of 512 frames each. Medians of parts do not add up to the median of the sum.

| Stage | Before, ms | Now, ms | Whose |
|---|---|---|---|
| The program waits for its next buffer (0 to 10.9) | 4.2 and 5.0 | 3.7 and 5.3 | macOS |
| From the callback of the program to the time that macOS gives the frame | 11.5 and 11.6 | 11.6 and 11.7 | macOS |
| From that time to the packet with it | 0.6 and 0.5 | 0.4 and 0.5 | Ours |
| From the packet to its frame in PipeWire: the queue and the cycle | 16.1 and 16.0 | **10.1 and 9.8** | Ours |

16 to 17 of the 27 ms are the buffer of macOS now. A quantum of 128 would save 2 ms more. It is not taken: the goal is met without it, and on the recorded packets it has more breaks.

**Breaks.** The packets of all recordings against the control of the sink, in callbacks with an empty queue:

| Recording | Seconds | Aim fixed at 5 ms | Aim of 4 ms that grows |
|---|---|---|---|
| #3430, start 1 | 1,436 | 5 | 5 |
| #3430, start 2 | 1,169 | 114 | 59 |
| #3430, start 4 | 448 | 36 | 20 |
| #3489, start 1 (with G2100) | 1,224 | 1,341 | 522 |
| #3489, start 2 | 614 | 18 | 10 |
| #3523, four tones of 10 minutes | 2,377 | 912 | 336 |

### 10.5 What is open

- **A tone is not whole on a loaded host** (card #3430). At a load under 15 on 32 CPUs 16 of 16 tones of 20 s are whole, at 15 to 25 12 of 25, above that 5 of 21. The host does not run a virtual CPU for 4 ms or more, and the sound thread of macOS misses a cycle of 10.7 ms (G1947). Packets of 4 ms, a thread of its own for the packets
  and a shorter scheduler slice did not help.
- **The restarts of the stream** came from the feedback endpoint (G1943). macOS queues 16 ms of feedback packets at any interval, and when they run out its driver starts the stream again. The endpoint is gone. 3 restarts in 1,360 s of tones are left, at a load of up to 42.
- **The counts of breaks of card #3409 are too low** (G1920): they leave out silent blocks. Counted with them, a tone that is not whole lost 39 to 1,540 of its 2,000 blocks in start 6, most of them silence. See [reports/card-3429.md](reports/card-3429.md).
- **A tone hung once,** in start 6 of #3409. It did not come back in 122 tones and about 980 short plays of card #3430, and a test with random starts and stops finds no lost completion. The cause is open.
- **macOS can fall into a state with one hole of 1 to 4 packets in each 64 ms** (G2100, the G1944 of card #3430), and stays in it for the rest of the sound. Most likely it queues the next batch of 64 packets only when the last one has ended, so that the ring is dry for 2 to 3 ms each time **[G]**.
  Card #3489 saw it begin at one spike of load and last for 250 s. The next sound was free of it. 3 % of the sound is lost in it, and no control of the rate can help. An idea for card U6: a packet that comes some ms after a dry ring is served at once until the stream is at its old times again.
- **A queue of 4 to 15 ms loses what comes later than that.** The aim grows with the lateness (section 10.2), so the first late packet of a sound can still make a gap. In 10 minutes at a load of 9 to 15 the queue was empty in one callback, for a packet that came 7.8 ms late (card #3523).
- **macOS restarted a stream once** in 40 minutes of tones (G2150, card #3523). In the second before it the packets came with gaps of 3 to 8 ms, so the cause is before the sink. After it macOS sent mostly silence for the last 35 s of the tone. The load was 13 then, and up to 35 earlier in that tone.
- **The HDA has two clocks too.** Its queue waits when the sound card is slower. When the card is faster, the queue runs empty: a stream without the control had its first break after 81 s at 100 millionths and 144 in 10 minutes (private PipeWire, no guest). Windows would gain from the control. Nothing is changed there.
- **Doom with sound runs on 13.5 and on 27.3.1**, through this device (card #3605, [reports/card-3605.md](reports/card-3605.md), with its breaks).
- Not tested: a real sound card (the wrong clock of the tests was that of a private PipeWire), a pause, sleep, and an online snapshot, which `vmlab` refuses for this machine. Save and restore of a running stream have unit tests. An offline snapshot is tested with macOS.

### 10.6 The cards that follow

| | Card | Ends when | Boots |
|---|---|---|---|
| U2 | **Done (card #3429). The switch.** `audio = true` for the `j274` board with the macOS profiles: validation, vmlab-hv, the device on the hub, the name of the node, snapshots. Without it the machine is the same as before | A lab with `audio = true` plays a tone into PipeWire, and a test compares the machine without it with the one of today | 2 |
| U3 | **Breaks.** Done in card #3430, its goal not reached: 16 tones in a row on a quiet host, fewer on a loaded one | 20 tones of 20 s in a row whole, from the first minute after a boot | 4 of 5 used |
| U4 | **The two clocks. Done (card #3489), its goal reached.** PipeWire corrects the rate (section 10.2). The feedback endpoint is gone, because macOS did not follow it and restarted the stream for it | 10 minutes with a clock that is 100 millionths off, without a break that comes from the clocks | 2 of 3 used |
| U5 | **Latency. Done (card #3523), its goal reached.** The click test, the callback inside the cycle, and an aim that grows with late packets. The second copy stays: its time cannot be seen in the numbers | 30 ms (median, quiet host): 25.9 and 27.6 ms | 2 of 3 used |
| U6 | **Breaks under load.** Doom with sound, 60 s. First the waits of the virtual CPUs for the host (G1947), then the priority of the thread that serves the controller | 60 s without a break and 45 ms while Doom runs. The queue can take 11 ms more than on a quiet host, so about 38 ms are expected when the sound thread keeps its cycles | 5 |
| U7 | **27.3.1**, and the operator listens (T7) | The same numbers as 13.5 | 3 |

U2 to U5 are done. Details of U4 are in [reports/card-3489.md](reports/card-3489.md), and those of U5 in [reports/card-3523.md](reports/card-3523.md).
