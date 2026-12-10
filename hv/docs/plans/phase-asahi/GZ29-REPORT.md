---
slug: phase-asahi-gz29
kind: verification
created: 2026-12-10
card: 1922
---

# GZ29 of phase asahi GS3: the known picture through Vulkan

The verification report of row GZ29 of `GS1-GPU.md` (the proof of GS3)
and of GU20. The codes are those of `GS1-GPU.md`. Codes `F1` to `F3` are
new and belong to this report. No Apple file is in the repo or in CI (C1,
C2). Nothing of Mesa was read or copied for this card (D3). The work
folder on helios is `b1922`.

## What this card built

- **The program** `gz29-scene` (`hv/scripts/asahi-mesa/gz29-scene.c` and
  its shaders `gz29-scene.vert`, `.frag` and `.comp`, ours). Vulkan 1.3
  with dynamic rendering, one fixed scene of 256 by 192 pixels in an
  RGBA8 image in optimal tiling with a 16-bit depth buffer. Each frame is
  one command buffer: a compute shader fills an RGBA8 image of 32 by 24
  texels by `imageStore`; a render pass clears and draws a quad that
  samples that image (nearest, four pixels a texel), a yellow quad behind
  it inside a precise occlusion query (5,120 of its 6,144 samples pass the
  depth test, its edges on pixel boundaries), and a cyan quad at half
  alpha, blended; `vkCmdCopyQueryPoolResults` writes the count into a
  uniform buffer; a second render pass loads colour and depth and draws
  the indicator, whose colours the count decides (green when it is
  5,120, red when not, and the count's 16 bits); the image is copied
  into a buffer the CPU reads. In the guest it renders five frames,
  checks each against the first and the query by
  `vkGetQueryPoolResults`, and copies the last into the middle of
  `/dev/fb0` (N23). `--reference <file>` writes the picture as a PPM.
  `asahi-mesa.sh` builds it beside `gs3-vk`, so the initramfs of the
  stage gz11 has it.
- **The reference** `hv/scripts/asahi-gz29-reference.sh`: the same source
  built for the host and run on lavapipe in an Ubuntu 24.04 container
  (Mesa 25.2.8, the driver `llvmpipe`), as GZ11's reference is
  (`measure/gz29/reference.png`).
- **The seam test**
  `the_vulkan_picture_of_honeykrisp_reaches_the_screen_and_matches_the_reference`
  of `s1_apple.rs`: GZ11's `SceneSeam` with a Vulkan program (the device
  Apple M1, the driver Honeykrisp, the query line), GZ11's comparison
  (GX5: 4 a channel, edges at most 2 %), and a compute job and a frame in
  vmlab-hv's log.
- **The gate.** `asahi-g1.sh` builds the reference into the inputs, and
  `asahi-gz11-lavapipe.sh` runs the GZ29 seam after GZ11's and GZ20's, so
  `ci::hv-gate-gz11` (and with it `ci::hv-gate`) runs it on lavapipe in
  the archlinux container (MD15). `just asahi-gz29` runs it on a host
  render node.
- **The manual and the PRD** (`reference/lab-file-vm`, §22.9) say that a
  `gpu {}` of an Apple M1 machine runs Vulkan through Mesa's honeykrisp.

## The seam in the gate, on lavapipe

`measure/gz29/run.sh` (the stage `ci::hv-gate-gz11` alone, cold cache) at
`375247f9e`, exit 0 after 1550 s (`measure/gz29/logs/seam.log.gz`, the
container's packages in `logs/versions.txt`: lavapipe of Mesa 26.3.1):

```
gz29-scene: device Apple M1 (G13G B1), API 1.4.363
gz29-scene: driver Honeykrisp (id 26), Mesa 26.3.1 (git-fec8830e9c)
gz29-scene: frame 5: 9154 us from the submit to the fence, the query 5120 samples, 0 bytes unlike frame 1
gz29-scene: the picture is at (384, 288) of /dev/fb0, 256 by 192, copied in 1322 us
GZ11: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
GZ20: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
GZ29: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
test result: ok. 3 passed; 0 failed
```

The picture on the screen (`measure/gz29/screen.png`) is within 4 a
channel of the reference in every pixel; 45,504 of 49,152 are identical,
the rest are the blended pixels, 1 off. Each frame is, in vmlab-hv's
log: a compute job of 2 launches (the fill among them), a frame of 3 draws, a compute job of 2 launches, a frame of
1 draw (the indicator), and a compute job of 1 launch (the copy of the
image into the buffer). Frames 2 to 5 take 9 to 32 ms from the submit to
the fence on lavapipe.

## GU20 and the manual checklist on the pinned Fedora image

By hand on helios on 2026-12-10, the branch `card-1922` at `25de32409`,
with the machine and steps of GZ11c (`measure/gz11c/run.sh` and
`step.sh`, `GZ11C_WORK=b1922`) on `fedora-gpu.macho` made by
`measure/gz29/macho.sh` from the gate's m1n1 and U-Boot and the gz11
tree. The host GPU was `renderD129` through RADV's ICD alone, under
`win3d-gpu-AMD1.lock`, held for 4 minutes (13:19 to 13:23).

**GU20, answered.** The pinned image (Fedora Asahi Remix 44 minimal,
Mesa 26.2.7-1.fc44) has neither `mesa-vulkan-drivers` nor the Vulkan
loader (F1). Fedora packages the driver: `mesa-vulkan-drivers` holds
`asahi_icd.aarch64.json`. The repositories carry 26.2.8 only, whose
dependencies replace the image's Mesa, so `measure/gz29/rpms.sh` takes
`mesa-vulkan-drivers-26.2.7-1.fc44` from Fedora's build system (Koji),
and resolves the loader, glslang, gcc and the driver's libraries against
the image's RPM database in a `fedora:44` container. The guest has no
network: the test copies the packages into the disk's overlay with
guestfish, and `rpm -Uvh --replacepkgs` installs them (F2).

| Item | Result |
|---|---|
| Fedora boots with the AGX on `renderD129` to agent ready | Yes, at 103 s. |
| Fedora's Vulkan driver of the image's Mesa installs offline | Yes: 21 packages, `mesa-vulkan-drivers-26.2.7-1.fc44`, `vulkan-loader-1.4.341.0`. |
| `vulkaninfo --summary` names the M1 | `Apple M1 (G13G B1)`, `Honeykrisp`, `Mesa 26.2.7`, API 1.4.354, conformance 1.4.0.0, beside lavapipe. |
| `gz29-scene` built in the guest against Fedora's loader | Yes (`measure/gz29/scene.sh`, gcc 16.2.1, glslang 16.2.0). |
| The scene on honeykrisp | `gz29-scene --reference`: 5 frames, the query 5,120 in each, every frame like the first, 39 to 75 ms a frame after the first. |
| The picture against the reference | 0 of 49,152 pixels off by more than 4 a channel, 42,752 identical (`measure/gz29/fedora.png`). |
| Aborted or refused GPU jobs | None in vmlab-hv's log. |

## Findings

- **F1. The pinned Fedora image has no Vulkan.** No loader and no ICD.
  A Vulkan program on it needs the packages of GU20.
- **F2. The repositories' Mesa is newer than the image's.** Resolving
  `mesa-vulkan-drivers` pulls 26.2.8 with five Mesa packages that replace
  the image's (the guard of `gz11c/rpms.sh` refuses it). Koji keeps the
  build of the image's version.
- **F3. Fedora has no `/dev/fb0`.** The fork's Fedora kernel drives the
  screen through `appledrm` with no fbdev device, so `gz29-scene`'s
  framebuffer mode fails there, and the Fedora check compares the PPM of
  `--reference` instead. A desktop picture through Vulkan on Fedora needs
  a Wayland swapchain under a compositor, which this card did not build.
