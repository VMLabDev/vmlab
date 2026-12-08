---
slug: phase-asahi-gz22
kind: verification
created: 2026-12-08
card: 1795
---

# GZ22 of phase asahi GS3: the Vulkan driver of Mesa in the guest, to a triangle

The verification report of row GZ22 of `GS1-GPU.md` (section "GS3: the
Vulkan driver of Mesa", part GP-i). The codes are those of `GS1-GPU.md`
and `DESIGN.md`. Codes `F1` to `F4` are new and belong to this report.
Mesa at `mesa-26.3.1` (commit `fec8830e`) and VK-GL-CTS at
`opengl-es-cts-3.2.14.1` (commit `067e8832`, GW8) were built from their
pins and read for facts (D3). Nothing of either is in the repo. No Apple
file is in the repo or in CI (C2). Measured on helios on 2026-12-08 in the
work folder `/home/vmlab/src/stc/b1795`. The raw output is in
`measure/gz22/logs/`.

## What the card built

- **The guest userland** (`hv/scripts/asahi-mesa.sh`). The cross build of
  Mesa now has `-Dvulkan-drivers=asahi` and `-Dgallium-drivers=asahi,zink`
  (GF43). The options are kept beside the build directory, so a directory
  set up with other options is set up again. The tree gains
  `/usr/lib/libvulkan_asahi.so`, its ICD file under the fixed name
  `/usr/share/vulkan/icd.d/asahi_icd.json` (Mesa names it after the `cpu` of
  the cross file, and the script checks that it names
  `/usr/lib/libvulkan_asahi.so`), and the Vulkan loader of the distribution
  (`libvulkan.so.1` of Debian's `libvulkan1` for arm64), which reaches
  `/lib` through the program's `DT_NEEDED`. The tree is 43 MB.
- **The Vulkan program** `hv/scripts/asahi-mesa/gs3-vk.c` (ours), with its
  two shaders `gs3-vk.vert` and `gs3-vk.frag` compiled to SPIR-V by
  `glslangValidator` in the build container. It creates an instance and the
  device on the one physical device and requires the driver ID
  `VK_DRIVER_ID_MESA_HONEYKRISP`. It makes an RGBA8 image of 100 by 70 in
  linear tiling, in host-visible memory. One command buffer clears the image
  in a render pass of dynamic rendering, draws one triangle from a vertex
  buffer in a colour that a push constant gives, and makes the image
  readable by the host. The program checks 11 points away from the edges
  (GX5).
- **`deqp-vk` and its image** (`hv/scripts/asahi-deqp-vk.sh`, GD24). The
  script cross-builds `deqp-vk` of GW8 for aarch64 in the same Debian
  container. It packs the program, its data, the libraries that glibc does
  not provide (`libstdc++`, `libgcc_s`), and the case lists of GZ28 (one
  file per group, taken from the must-pass list `vk-default`) into an ext4
  image with blocks of 4096 bytes and no partition table.
- **The stage `gz22`** (`hv/scripts/asahi-linux.sh`,
  `tests/asahi/linux-gz22.config`). It is gz3 with the ANS2's driver of Z11
  and ext4 added, so that the guest mounts the image from `/dev/nvme0n1`.
  It builds in a directory of its own. The kernel of gz2 is not changed, so
  the seams of GS1 and `ci::hv-gate` keep their kernel.
- **The cache** (`hv/scripts/asahi-gs3.sh`). It builds the userland and the
  image into `<cache>/<key>`. The key is a hash of the two scripts, the
  sources of the programs and the container image, and the pins are in the
  scripts. A changed pin or script builds into a new directory. A complete
  directory builds nothing. The recipe `just asahi-gz22` uses
  `.ci-cache/asahi-gs3`, beside the `asahi-g1` of `ci::hv-gate`.
- **The seam test**
  `a_vulkan_triangle_on_mesa_honeykrisp_is_drawn_and_deqp_vk_creates_a_shader`
  (`vmlab-hv-tests` `s1_apple.rs`), with the recipe `just asahi-gz22` and
  `measure/gz22/seam.sh`.

## Proofs

- **Seam.** The run was on RADV (`renderD129` under C2,
  `flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone), with guest
  RAM imported as a udmabuf. The test passed (1 passed, 0 failed). `gs3-vk`
  printed `device Apple M1 (G13G B1), API 1.4.363`,
  `driver Honeykrisp (id 26), Mesa 26.3.1 (git-fec8830e9c)`,
  `linear: 0 of 11 points are wrong, 1680 pixels are the triangle's colour`
  and `gs3-vk exit 0`. The guest then mounted the image read-only from the
  ANS2, and `deqp-vk` printed
  `Test case 'dEQP-VK.api.smoke.create_shader'.. Pass (Creating shader module succeeded)`,
  `Passed: 1/1 (100.0%)` and `deqp-vk exit 0`. The run was at `62f051de` (`logs/seam.log`),
  and again at `4788b568` through `measure/gz22/seam.sh`, with the same
  lines. That run built the userland and the image into an empty cache in
  12 min 35 s with the kernel of gz22. A second `asahi-gs3.sh` on the
  complete key built nothing and took 0.004 s.
- **GS1 still passes on the new userland** (GD17). The stage gz3 was built
  again with the userland of this card, which now has the Vulkan driver and
  zink. The GL seams `a_gl_clear_on_mesa_asahi` (GZ6),
  `a_gl_triangle_on_mesa_asahi` (GZ7c) and
  `a_gl_textured_quad_and_cube_on_mesa_asahi` (GZ10d) passed on the same
  node, 1 passed and 0 failed each.

## GU21: what the first program makes the driver write

The model refused nothing. The vmlab-hv log of the seam has no refusal and
no warning of the GPU. It has vertex and fragment jobs and no compute job
(F2), and the triangle is read back. The clear, the vertex fetch from a buffer address
and the push constant reach the model in forms that GZ6, GZ7 and GZ9
already read (F2). No item is named for a later card.

## GU18: the size

`deqp-vk` for aarch64, stripped, is 63 MB. Its data (`vulkan/`) is 17 MB,
the two libraries are 3.1 MB, and the case lists of GZ28 are 6.8 MB
(72,313 names in 10 files). The image is 128 MiB (133,783,552 bytes,
with a quarter more room than the files take). The build in the container
took 6 min 20 s at 8 jobs, after the sources were fetched. GD24's
estimate of "several hundred megabytes" was high. The P7 initramfs could
hold the program, but the decision stands, because a disk does not grow
the boot payload. GZ28 measures the time of a case.

## Findings

- **F1. The default target of VK-GL-CTS has no Vulkan platform without a
  window system.** With no X11, XCB or Wayland found, `deqp-vk` of the
  target `default` stops with `FATAL ERROR: Vulkan is not supported at
  tcuPlatform.cpp:54`. The target `vulkan_headless` (`DEQP_USE_HEADLESS`)
  gives the platform of `lnx` with the headless WSI only. The script uses
  that target, and not the surfaceless one that GP-i named, which needs EGL.
- **F2. The first Vulkan frame needs no compute job.** The device creation
  and the frame submit no CDM job: the model logs the first job of each
  pipe (`agx.rs`), and the log has the first vertex and the first fragment
  job and no compute job. So the Vulkan driver's triangle needs
  nothing of GS2, as the design said.
- **F3. The cross build of Mesa needed no new package** beyond the
  loader. This holds GF43: the host tools of the build are unchanged, and
  the Vulkan driver and zink are built from them.
- **F4. Rendering into linear tiling avoids the meta copy.** A read-back
  through `vkCmdCopyImageToBuffer` from an image in optimal tiling is a
  copy that the driver records as its own work, which this card did not
  try. The program renders into a linear image that the
  CPU maps, as GZ7 read a linear buffer. The tiled layout through Vulkan is
  left to the textures of GZ23, and the copy to the compute cards of GS2.

## What this card did not do

- **`ci::hv-gate` does not build the cache or run the seam.** By MD15 a
  device test runs in the lavapipe container, and a host GPU on helios is
  for manual checks only. So no test of the gate can use the userland or
  the image yet. Building them nightly would cost about 20 minutes and
  prove nothing. `asahi-gs3.sh` writes to the place the gate's cache uses,
  so the card that first runs a Vulkan test in the gate (GZ28 or GZ29)
  adds one line to `ci::hv-gate`.
- **Zink is built, not run** (GZ30).
- **The Fedora image** has no Vulkan driver (GU20, GZ29).
