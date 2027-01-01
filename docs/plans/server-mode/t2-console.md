# Server mode T2: the viewer in WSL and the compression of the picture

In step S4 the native viewer runs on the client, the machine runs on the server, and
the picture travels over the connection. This document says if the viewer works in WSL,
which encoders a Linux server has, how a way without a video codec compares, and what
S4 should build.

Codes: `V` rule for S4, `L` limit, `Q` question that only a real Windows computer can
answer.

## Recommendation

**S4 sends the changed blocks of the picture, compressed without loss, and uses a video
codec only for an area that changes all the time.**

1. **The base is lossless.** The server cuts the picture into blocks of 64x64 pixels,
   compares each one with the last picture that it sent, and sends the changed ones with
   zstd at level 1. Text stays exact. It needs no graphics card, no licence and no
   decoder of the client. At 1920x1080 and 60 pictures per second, typing needs 1 Mbit/s,
   a moving window 84 Mbit/s and scrolling text 256 Mbit/s.
2. **A video area goes through VP9 in 4:4:4, with libvpx.** When an area changes in many
   pictures one after the other and its blocks are larger than the connection carries,
   the server sends this area as VP9. When it is still again, the server sends it once
   without loss. libvpx has a BSD licence, encodes and decodes, needs no hardware, and
   keeps the full colour of text. The other way would be 1.25 Gbit/s for a video in
   44 % of the screen, more than the home network has.
3. **H.264 on the server's graphics card comes later, and only if the measured load
   needs it.** It takes the work off the processor (1 to 2 ms instead of 19 to 33 ms of
   processor time for each picture at 1920x1080), but not every server has it, most
   units encode only 4:2:0, and the client needs a second decoder. Vulkan Video is the
   way to it: it needs no library that vmlab does not have, and AMD and NVIDIA offer it.
4. **The viewer gets a second way to draw, without Vulkan,** through the shared memory
   of X11. In WSL it is used when Vulkan has only a software driver, together with X11
   instead of Wayland (sections 1 and 2).

The parts are independent. Part 1 with part 4 is a console that is good for desktop
work on the home network. Part 2 makes video good, and it is what S6 needs for a slow
connection.

## How it was tested

- **Viewer:** a Windows 11 guest (24H2) of vmlab with nested virtualization and 8
  processors, WSL 3.0.5, WSLg 1.0.79, Ubuntu 24.04. A test program spoke the display
  protocol of vmlab-hv to the native viewer of release 0.52.0 and painted moving
  pictures.
- **L1. This guest has no graphics card.** WSLg then draws with its software renderer,
  and Vulkan is the software driver of Mesa. The speeds of section 2, the crash of
  Wayland and the missing hardware decoder hold only for this case. The same is true
  for a Windows computer whose driver does not support WSL. The rest (keyboard,
  clipboard, protocols of Wayland) depends on WSLg and not on the graphics card.
- **Encoders:** a desktop processor with 32 threads (AMD Ryzen 9 9950X) and its built-in
  graphics unit, FFmpeg 9.0.2, Mesa 26.2.6. Other work ran at the same time: the load
  average was 15 to 18 at 1920x1080, 18 to 21 at 3840x2160 with the encoders, and 14 to 18
  with the blocks. An idle computer is faster.
- **Pictures:** four rendered scenes of 120 pictures, sent at 60 pictures per second to
  the encoders: typing in an editor, scrolling the editor by more than one line for each
  picture (60 % of the width), dragging a window over a photo, and a video in 44 % of the
  screen. They are not recordings of real work.
- **L2.** A graphics card of NVIDIA was only asked for its list of encoders. Nothing
  was encoded on it. Cards of Intel were not there.

## 1. The viewer in WSL

| Question | Result in the guest without a graphics card |
|---|---|
| Vulkan drivers in Ubuntu 24.04 | Only the software driver of Mesa (`llvmpipe`, Vulkan 1.4). Mesa's driver on top of Direct3D 12 (`dzn`) is not in the package. It comes with a package source of a third party, and then it found no device here |
| What the viewer needs | Vulkan 1.1, `VK_KHR_swapchain`, the surface extension of X11 or Wayland, and a queue that draws and shows. The software driver has all of it. The extensions for dma-buf are optional |
| Window | Shown, with the right picture. The viewer notices WSLg and takes pictures through shared memory |
| Wayland, the default | 10 to 15 pictures per second, then the compositor of WSLg crashed after some seconds, in both runs. The viewer ends with it. The crash is in its software renderer |
| X11 | Stable |
| Keyboard | Normal keys, function keys and Ctrl+C arrive. **Alt+Tab and the Windows key go to Windows**, also while the title says that the keyboard is grabbed |
| Mouse | Clicks and drags work. From a click to the changed picture: 172 ms (median), 109 to 266 ms, at 10 pictures per second |
| Clipboard | Text works in both directions, also with other scripts. Tested with a small program that uses the same library and settings as the viewer |
| Sound | Works through the PulseAudio server of WSLg. The delay up to the sound output of Windows was 30 to 140 ms |
| Microphone | The device is there and delivers data. The guest had no microphone, so this is not proven |

- **L3. The keyboard grab cannot work in WSLg.** On Wayland it does not offer the
  protocol `zwp_keyboard_shortcuts_inhibit_manager_v1`, and on X11 Windows takes the keys
  before WSLg sees them. The viewer needs a menu or a key of its own that sends Alt+Tab,
  the Windows key and Ctrl+Alt+Del.
- **L4.** When pictures come faster than the viewer draws them, clicks and keys wait
  until the pictures stop. On X11 the window library (winit 0.30.13) handles all
  messages of the program before the next input, and each picture is such a message.
  12 of 12 clicks were late this way. A fast graphics card was not tested.

## 2. Pictures per second in WSL

| Way to draw, without a graphics card | Window | Pictures per second |
|---|---|---|
| Viewer, Vulkan, X11 | 1024x720 | about 34 |
| Viewer, Vulkan, X11 | 1100x865 | about 21 |
| Viewer, Vulkan, X11 | 1920x1080 | 17 to 20, with 1.5 processors |
| X11 shared memory without Vulkan (`ffplay`) | 1920x1080 | at least 27, the limit of the test |

At 1920x1080 a picture is on the screen 140 to 180 ms after it was sent, because three
pictures wait for the slow drawing. With 10 pictures per second it is about 38 ms.

So WSLg is not the limit here, but Vulkan in software is. A copy into the shared memory
of X11 needs no drawing at all.

With a graphics card, Vulkan in WSL depends on `dzn`. Mesa calls it not conformant,
Ubuntu does not ship it, and users report a crash of it on NVIDIA. So S4 must not need
Vulkan in WSL, also on a computer with a graphics card.

## 3. Encoders of a Linux server

### Which there are

| Way | Codecs and colour | Licence, and how vmlab can use it |
|---|---|---|
| **Vulkan Video** | AMD, built in, tested: H.264 and H.265, 4:2:0. NVIDIA, listed: H.264 and H.265 in 4:2:0 and 4:4:4, AV1 in 4:2:0 | Part of the driver. vmlab-hv uses Vulkan already, so no new library |
| **VA-API** | AMD, built in, tested: H.264 and H.265, 4:2:0. The driver for NVIDIA only decodes | libva: MIT, linked or loaded at run time |
| **NVENC** | NVIDIA only. H.264 and H.265 in 4:2:0 and 4:4:4, AV1 in 4:2:0 | The header is MIT, the library comes with the driver and is loaded at run time. Consumer cards allow 12 encodings at a time |
| **x264, x265** | H.264, H.265, 4:2:0 and 4:4:4 | GPL. vmlab has the MIT licence, so it cannot link them without making the whole program GPL. Only as a program of its own, as `ffmpeg` is for recordings |
| **OpenH264** | H.264, 4:2:0 | BSD. Cisco pays the patent fees only for its own binary |
| **libvpx** | VP9, 4:2:0 and 4:4:4 | BSD, can be linked |
| **SVT-AV1** | AV1, 4:2:0 | BSD with the patent licence of AOM, can be linked |
| **libaom** | AV1, 4:2:0 and 4:4:4 | BSD with the patent licence of AOM, can be linked |

4:4:4 keeps the colour of each pixel. 4:2:0 keeps one colour for four pixels, and small
coloured text on a dark ground gets blurred edges. H.264 and H.265 have patent pools.
This document does not judge what they ask of vmlab.

H.265 through Vulkan failed on the AMD unit with this version of FFmpeg and Mesa. The
same unit encodes it through VA-API.

### 1920x1080

Milliseconds for one picture, median and in brackets the value that 95 % of the pictures
stay below. "Processor" is the processor time for one picture over all threads. At 60
pictures per second, 16.7 ms are one full thread. PSNR is the likeness to the original
in RGB: a higher number is better, and above 45 dB a difference is hard to see. The
software encoders had 8 threads and at most 30 Mbit/s. No encoder held a picture back.

| Encoder | Typing | Scroll | Drag | Video | Processor | PSNR, four scenes |
|---|---|---|---|---|---|---|
| H.264, VA-API, 4:2:0 | 4.0 (4.2) | 4.2 (4.6) | 4.2 (4.5) | 4.0 (4.3) | 1.2–1.5 | 37 / 37 / 39 / 37 |
| H.265, VA-API, 4:2:0 | 4.0 (4.2) | 4.1 (4.6) | 3.8 (4.1) | 4.1 (4.4) | 1.1–1.5 | 37 / 37 / 39 / 37 |
| H.264, Vulkan, 4:2:0 | 4.1 (4.2) | 4.5 (5.1) | 4.2 (4.4) | 4.2 (4.4) | 1.3–2.3 | 37 / 37 / 39 / 37 |
| x264 ultrafast, 4:2:0 | 1.4 (1.9) | 1.4 (2.4) | 1.6 (2.4) | 1.4 (1.6) | 6–8 | 37 / 37 / 39 / 34 |
| x264 ultrafast, 4:4:4 | 2.0 (2.5) | 2.3 (2.9) | 2.4 (2.9) | 2.0 (2.2) | 9–11 | 48 / 40 / 46 / 34 |
| x264 superfast, 4:4:4 | 3.4 (4.2) | 4.1 (5.1) | 3.5 (3.9) | 3.6 (4.0) | 15–18 | 47 / 43 / 47 / 38 |
| x265, 4:2:0 | 5.2 (10.7) | 9.3 (11.1) | 8.2 (13.9) | 8.1 (9.0) | 33–47 | 37 / 35 / 37 / 35 |
| x265, 4:4:4 | 7.8 (12.5) | 12.7 (16.0) | 10.3 (14.1) | 10.0 (11.2) | 48–60 | 42 / 37 / 40 / 36 |
| OpenH264, 4:2:0 | 9.4 (10.4) | 11.6 (14.3) | 12.1 (15.7) | 3.1 (3.4) | 9–21 | 33 / 33 / 34 / 33 |
| **VP9 (libvpx), 4:4:4** | 4.0 (6.0) | 7.2 (9.1) | 6.7 (8.9) | 5.4 (9.1) | 19–33 | 44 / 44 / 44 / 39 |
| SVT-AV1, 4:2:0 | 1.7 (2.7) | 5.0 (11.7) | 3.2 (7.4) | 1.6 (9.6) | 6–18 | 37 / 35 / 37 / 35 |
| libaom, 4:2:0 | 4.1 (6.1) | 8.9 (11.9) | 7.4 (10.6) | 8.8 (9.7) | 29–53 | 37 / 37 / 38 / 37 |
| libaom, 4:4:4 | 5.6 (9.4) | 12.9 (19.2) | 9.3 (12.8) | 9.2 (11.9) | 32–64 | 46 / 35 / 45 / 40 |

The conversion from RGB takes 0.6 to 1.0 ms more on one thread. The hardware encoders
used their unit for about 3 ms for each picture. VP9 needed 4, 16, 7 and 22 Mbit/s for the
four scenes, and the hardware encoders always the full 30 Mbit/s, as they were set.

### 3840x2160

At most 80 Mbit/s, otherwise as above. The conversion from RGB takes 2.5 to 6 ms more. The
hardware encoders used their unit for about 10.5 ms for each picture, so they reach about
90 pictures per second, for all machines together.

| Encoder | Typing | Scroll | Drag | Video | Processor | PSNR, four scenes |
|---|---|---|---|---|---|---|
| H.264, VA-API, 4:2:0 | 12.8 (13.7) | 13.1 (13.9) | 12.8 (13.4) | 12.8 (13.4) | 4.2–4.7 | 37 / 37 / 39 / 37 |
| H.265, VA-API, 4:2:0 | 12.6 (13.3) | 12.9 (13.5) | 12.6 (13.3) | 13.3 (14.1) | 4.3–4.7 | 37 / 37 / 39 / 37 |
| H.264, Vulkan, 4:2:0 | 12.7 (13.1) | 12.9 (13.3) | 12.9 (13.5) | 12.9 (13.2) | 4.4–4.7 | 37 / 37 / 39 / 37 |
| x264 ultrafast, 4:2:0 | 7.4 (9.2) | 5.0 (6.5) | 4.7 (5.8) | 5.6 (6.6) | 24–36 | 37 / 36 / 38 / 35 |
| x264 ultrafast, 4:4:4 | 10.7 (13.6) | 7.8 (10.0) | 7.4 (8.2) | 7.6 (8.4) | 38–54 | 43 / 39 / 43 / 34 |
| x264 superfast, 4:4:4 | 17.4 (21.0) | 13.2 (14.8) | 12.1 (13.4) | 12.9 (14.2) | 63–88 | 45 / 41 / 46 / 38 |
| x265, 4:2:0 | 23.3 (37.7) | 22.8 (27.1) | 21.2 (29.9) | 25.5 (28.2) | 111–151 | 35 / 34 / 36 / 36 |
| x265, 4:4:4 | 25.9 (37.3) | 30.6 (35.4) | 24.6 (33.2) | 31.8 (34.6) | 144–189 | 38 / 35 / 38 / 36 |
| OpenH264, 4:2:0 | 33.4 (38.9) | 36.5 (40.5) | 34.1 (36.1) | 13.0 (14.7) | 43–56 | 33 / 33 / 35 / 34 |
| **VP9 (libvpx), 4:4:4** | 12.4 (23.6) | 19.1 (29.0) | 13.8 (20.9) | 16.9 (28.0) | 79–122 | 48 / 46 / 48 / 41 |
| SVT-AV1, 4:2:0 | 5.1 (7.9) | 10.6 (23.8) | 6.5 (13.0) | 5.9 (30.6) | 23–51 | 36 / 35 / 37 / 35 |
| libaom, 4:2:0 | 9.5 (16.4) | 20.3 (28.0) | 15.0 (20.7) | 24.0 (26.4) | 72–150 | 36 / 36 / 38 / 37 |
| libaom, 4:4:4 | 13.5 (30.0) | 33.8 (44.0) | 21.4 (29.5) | 28.0 (31.9) | 95–209 | 44 / 38 / 45 / 41 |

- **L5.** At 3840x2160 VP9 for the whole screen does not reach 60 pictures per second.
  It gives about 30. An area of the size of a 1920x1080 video does reach it.
- NVIDIA's own table gives about 1,000 pictures per second at 1920x1080 for one encoder
  of its newest cards ([NVENC application
  note](https://docs.nvidia.com/video-technologies/video-codec-sdk/13.1/nvenc-application-note/index.html)).
  That is a number for many pictures. It does not publish the delay of one.

### Decoders of a WSL client

| Decoder | State |
|---|---|
| Software: H.264, H.265, VP9 (FFmpeg), VP9 (libvpx), AV1 (dav1d, libaom) | Works everywhere. On the test processor VP9 in 4:4:4 took 2.5 to 3.7 ms at 1920x1080 and 11 to 13 ms at 3840x2160, H.264 in software 0.3 to 1.6 ms and up to 3.6 ms |
| VA-API on Direct3D 12 (Mesa) | Needs a graphics card with a WSL driver. By its documentation H.264 and H.265, and AV1 on newer cards. It found no device in the guest |
| NVDEC through CUDA | NVIDIA only. Not tested |
| Vulkan Video | The software driver has none |

## 4. Without a video codec: only changed blocks

Blocks of 64x64 pixels, compared with the last picture, one thread. The unpacked
pictures were the same as the originals in all 32 runs. "First" is a whole new picture.

| Scene | Changed | zstd: pack, 95 % | unpack | Mbit/s at 60 | LZ4: pack, 95 % | Mbit/s at 60 |
|---|---|---|---|---|---|---|
| 1920x1080 typing | 1 % | 1.0 (1.8) ms | 0.0 ms | 1 | 0.7 (1.2) ms | 2 |
| 1920x1080 scroll | 52 % | 4.2 (4.7) ms | 1.9 ms | 256 | 2.3 (2.7) ms | 340 |
| 1920x1080 drag | 25 % | 2.1 (2.4) ms | 0.7 ms | 84 | 1.3 (1.7) ms | 121 |
| 1920x1080 video | 51 % | 8.2 (9.1) ms | 3.4 ms | 1,254 | 4.5 (4.9) ms | 1,662 |
| 3840x2160 typing | 1 % | 3.9 (5.3) ms | 0.0 ms | 1 | 3.8 (4.8) ms | 2 |
| 3840x2160 scroll | 53 % | 17.2 (18.0) ms | 8.5 ms | 996 | 10.0 (10.8) ms | 1,322 |
| 3840x2160 drag | 20 % | 9.0 (10.2) ms | 2.9 ms | 280 | 6.3 (7.6) ms | 409 |
| 3840x2160 video | 47 % | 36.1 (41.0) ms | 14.2 ms | 4,543 | 20.7 (21.4) ms | 6,065 |

- With four threads zstd needs 1.1 ms for the scroll at 1920x1080 and 4.8 ms at
  3840x2160, for about the same processor time.
- A first picture has 1.4 MB at 1920x1080 and 4.5 MB at 3840x2160 with a desktop, and
  3.6 MB and 12 MB with much video. At 1 Gbit/s, 1.4 MB takes 12 ms and 4.5 MB 37 ms.
- The processor time with one thread is the time to pack. At 1920x1080 it is 1 to 8 ms for
  each picture. VP9, the best 4:4:4 encoder that vmlab can link, needs 19 to 33 ms and
  loses a little.
- **L6.** Fast scrolling at 3840x2160 fills a home network of 1 Gbit/s at 60 pictures
  per second. V2 then lowers the number of pictures. A wireless network carries less.

**So the way without a codec is enough for desktop work on the home network, and not for
video or a slow connection.** A block that only moved could be sent as "copy from there".
Scrolling and dragging would then need far less. That is not measured, and S4 can add it
without a change of the rest.

## 5. What S4 must respect

- **V1. Blocks without loss are the base**, and they work without a codec. A codec is
  something that both sides offer, not something that they need.
- **V2. No queue of pictures.** The server makes the next picture only when the client
  has shown one of the last two. Blocks that changed in between are sent once, in their
  newest state. The speed of the slowest part then sets the number of pictures, and no
  delay builds up.
- **V3.** The viewer keeps only the newest picture that waits, and handles input before
  it draws (L4).
- **V4.** One message holds many blocks and has at most 1 MiB, the limit of the
  connection. A large picture takes several messages. The last one has a mark, and the
  viewer shows the picture then.
- **V5.** `picture`, `input` and `sound` are channels of their own, all *interactive*
  (C18). Channels of a class take turns for each frame, so a large picture does not hold
  up a key or the sound.
- **V6.** The server changes an area to VP9 when it changes in most pictures of about
  half a second, and sends it without loss when it is still for about a quarter of a
  second. S4 measures and sets the times.
- **V7.** In WSL the viewer uses X11 and shared memory when Vulkan offers only a
  processor as its device. When Vulkan fails, it does the same instead of ending.
  For that its window in WSL is one of X11 also while Vulkan draws, because a window of
  Wayland cannot change to X11. Built and measured in [s4-wsl.md](s4-wsl.md).
- **V8.** The viewer has a menu for the keys that Windows takes (L3), and does not say
  that the keyboard is grabbed when it is not.
- **V9.** Text of the clipboard works in WSL. As today, the viewer shares it only while
  it has the focus and only when the user asked for it (`vmlab console --clipboard`).
- **V10.** The microphone is off until the user turns it on for this window, and the
  window shows that it is on.
- **V11.** Sound can go without compression: 48 kHz in stereo with 16 bits is
  1.5 Mbit/s. A codec for it is a question of S6.
- **V12.** The viewer checks the place and the unpacked size of each block before it
  unpacks it, and limits the size of an area for VP9. The reader of these messages gets a
  fuzz target, as the other readers of foreign data have.

## 6. A short check on a real Windows computer

Only a computer with a graphics card can answer these questions:

- **Q1.** Does `dzn` run, how fast does it draw, and does the viewer work with it?
- **Q2.** Does Wayland stay up when WSLg draws with the graphics card?
- **Q3.** Does a decoder of the graphics card appear?
- **Q4.** Does the keyboard behave as in the guest?

**This check is meant for S4, when the new viewer exists. It adds a package source of a
third party (`ppa:kisak/kisak-mesa`) to the Ubuntu in WSL.**

In Ubuntu 24.04 in WSL, with vmlab installed and a lab with a VM `win` that runs. Note
the output of each command.

```sh
sudo apt install -y vulkan-tools vainfo mesa-va-drivers wayland-utils
vulkaninfo --summary | grep -E 'deviceName|driverName'
sudo add-apt-repository -y ppa:kisak/kisak-mesa && sudo apt install -y --only-upgrade mesa-vulkan-drivers mesa-va-drivers
vulkaninfo --summary | grep -E 'deviceName|driverName'
LIBVA_DRIVER_NAME=d3d12 vainfo --display drm --device /dev/dri/renderD128
wayland-info | grep shortcuts_inhibit
time vkcube-wayland --c 600 --present_mode 1 --width 1920 --height 1080
time vkcube --c 600 --present_mode 1 --width 1920 --height 1080
vmlab console win
env -u WAYLAND_DISPLAY vmlab console win
```

- Command 2 shows the drivers that Ubuntu ships. Command 3 takes Mesa's drivers for
  Vulkan and VA-API, and the libraries that they need, from the added package source,
  which has `dzn`. It updates no other package. All commands after it use this Mesa.
  `sudo ppa-purge ppa:kisak/kisak-mesa` from the package `ppa-purge` takes it back.
- Commands 4 and 7 to 10 answer Q1. In command 4, a line with the name of the graphics
  card is `dzn`, and `llvmpipe` is software. Commands 7 and 8 print the device that they
  use. When it is `llvmpipe`, their numbers and the viewer say nothing about `dzn`.
- 600 divided by the seconds of command 7 or 8 is the number of pictures per second. The
  guest had 75 with Wayland and 44 with X11, in software. `vkcube` draws only a simple
  cube, so its number is an upper guide for the viewer and not the speed of the viewer.
- Commands 9 (Wayland) and 10 (X11) answer Q2 and Q4, and show if the viewer works with
  `dzn`: play a video in the VM for two minutes, drag a window, press Alt+Tab and the
  Windows key. Note if the video is smooth, if the window stays open, and the error when
  it does not.
- Command 5 answers Q3. No line in command 6 means that the grab cannot work (L3).

If `dzn` is missing, slow or makes the viewer end, part 4 of the recommendation changes
from "when Vulkan has only a software driver" to "always in WSL". The parts 1 to 3 do
not change.
