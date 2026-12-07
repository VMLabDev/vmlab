---
slug: phase-asahi-gz5
kind: verification
created: 2026-12-07
card: 1713
---

# GZ5 of phase asahi GS1: the host renderer and guest memory

The verification report of row GZ5 of `GS1-GPU.md`: GD3, GD4, GD6, GD7
with GH1 and GH2. The codes are those of `GS1-GPU.md` and `DESIGN.md`.
Codes `F1` to `F5` are new and belong to this report. Everything was run on
helios on 2026-12-07. No Apple file is in the repo or in CI (C1, C2). The
Asahi fork's driver at `asahi-7.3.4-2` and Mesa at `mesa-26.3.1` were read
for facts (D3), and nothing was copied. The raw output is in
`measure/gz5/logs/`.

## What the card built

- **The Vulkan device** (`vmlab-hv-devices` `apple/agx/vulkan.rs`,
  `Gpu`). The physical device of the description's render node, found by
  its render minor (`VK_EXT_physical_device_drm`), as
  `virtio/gpu/modifiers.rs` finds it (GF18), or the first device of type
  CPU for the tests. It must have Vulkan 1.3 with `dynamicRendering` (GH1),
  `bufferDeviceAddress` and `shaderInt64` (GH2, GD4); else it does not
  open, and each job completes with nothing drawn and one line. The apple
  machine with `gpu = "agx"` now gives the firmware a `VulkanRenderer` on
  its `render_node` (`vmlab-hv-vmm` `apple.rs`). The device opens at the
  first fragment job, not at the start of the machine.
- **Guest RAM as buffer memory** (GD4, GU1). Each region of RAM is
  imported in the order of `GZ1-REPORT.md`: a udmabuf of the RAM's memfd
  (the memfd gains `F_SEAL_SHRINK`), imported as a dma-buf; else the host
  pointer of its mapping; else nothing, and the region is
  `Imported::Copy`. An import is bound as buffers of at most
  `maxBufferSize` and 4 GiB each, the windows of GZ1, each with its device
  address. The fallback of GD4 copies the pages that a job names into a
  host-visible buffer.
- **The address table from the UAT** (GD4). `UserVm::pages` walks the
  three levels of a user context and lists every page that maps, bounded
  to 2^20 pages (GR8). The table has a first level of 16,384 entries, one
  for each 32 MiB of the 39-bit VA, the span of one last-level table of the
  UAT. Each entry is 0 or the device address of a second level of 2,048
  entries, each 0 or the device address of a page. It lives in a
  host-visible buffer that the shader reads by device address. It is made
  again for each job that needs it (GD7).
- **The render targets of a fragment job** (`apple/agx/target.rs`).
  `RunFragment`'s start operation names both parameter blocks. From
  `JobParameters1` the engine reads the framebuffer's size (`aux_fb_info`,
  at +0x38 and +0x3c) and `usc_exec_base_isp` (+0x140). From
  `JobParameters2` it reads `eot_usc` (+0x04). These go to the renderer as
  `Job::fragment`. The renderer reads the end-of-tile program's USC words
  (F1). Each `Texture` word names the PBE of a stored render target. The
  PBE gives the target's layout, format, size, address and, for a linear
  one, its stride. GZ5 takes the forms of Mesa's GL render targets: 2D, one
  level, one layer, one sample, not compressed. The layouts are linear and
  GPU-tiled. The formats are R8, RG8, RGBA8 and BGRA8 (both with sRGB),
  RGB10A2, R32F, R32UI, RGBA16F and RGBA32F. Anything else is refused by
  name (GD8). Twiddled is GZ10's, and compressed is GD6's exception.
  The bytes are bounded (GR8): a target whose span in guest RAM or whose
  packed rows pass 256 MiB is refused by name, and so is a job whose targets
  together pass 512 MiB, before anything is allocated. A PBE names its
  stride and size, so without the bound a guest program could ask for about
  34 GB per target (the review of this card, F1).
- **The render pass of a fragment job** (GD3). One Vulkan render pass with
  dynamic rendering, one colour attachment for each stored render target.
  Each attachment is first loaded from guest RAM in its layout, as a
  background program that loads would do. Until the shader translator
  (GZ6), the pass runs a fixed program (`Program`). `Preserve`, the default,
  draws nothing, so the guest sees its pixels unchanged. `Test` is the
  fixed test shader of the proof (`shaders/test.vert`, `test.frag`, with
  their SPIR-V). It draws over the whole framebuffer: red is the column and
  green the row, both modulo 256, and blue and alpha are bytes 2 and 3 of a
  word that the shader reads by its GPU address through the address table.
- **The write-back** (GD6). At the end of the job each attachment is read
  back and written into guest RAM in its guest layout, page by page
  through the UAT. Only the bytes of pixels move: a linear row's stride
  padding and the pixels of a partial tile outside the image keep what
  they held. The GPU-tiled layout is Mesa's `ail` layout: tiles of one page
  in raster order, Morton order inside with x in the even bits, and for an
  image narrower or lower than one page tile, a square tile of the power of
  two of its smaller side.
- **The Vulkan objects are caches** (GD7). The device, the import and the
  pipelines live as long as the renderer. The images, the staging buffer,
  the table and the copies live only for one job. A job waits for its fence
  with no time limit, so a job is done when the call returns, as
  `queue.rs` asks. Nothing of the renderer is in a snapshot.

## Proofs

- **P3 against the software Vulkan**,
  `p3_an_attachment_filled_by_the_test_shader_arrives_in_guest_ram_in_both_layouts`
  (`apple/agx/render_tests.rs`). The driver's render job of GZ3's `Scene`,
  in RAM from a memfd that allows sealing, as the apple machine's RAM, runs
  through the job engine: the fragment queue's kick, then the vertex
  queue's. The job has a framebuffer of 100 by 70 and an end-of-tile
  program in Mesa's form that stores two render targets. Render target 0
  is RGBA8, linear, with a stride of 512. Render target 1 is BGRA8 and
  GPU-tiled, so it has partial tiles on the right and at the bottom. The
  job's eight pages are mapped in reverse order, so each write-back goes
  page by page. Every pixel of both targets is where its layout puts it,
  with the value of the test shader, and no byte of padding is written.
  This holds for each import: udmabuf, host pointer, and the copy of
  GD4's fallback.
  - On lavapipe (Arch `vulkan-swrast` 26.3.1, LLVM 23.1.5, in an
    `archlinux:latest` container with `/dev/udmabuf`, F3), the tests of
    `apple::agx` pass: 34 passed, 0 failed, at `dee1c8167`. `Auto` used
    the udmabuf, `HostPointer` the host pointer, and `Copy` the copies.
  - On RADV, `renderD129` under C2 (`VK_DRIVER_FILES` with RADV's ICD alone,
    `flock win3d-gpu-AMD1.lock`, `timeout 1800`), the render tests pass:
    14 passed, 0 failed. `Auto` used the udmabuf. In `HostPointer` mode
    RADV refused the host pointer, as GZ1 found, and the region was
    copied (F2).
- **Beside P3**: `the_default_program_writes_every_attachment_back_unchanged`
  (the load and the store of `Preserve` are exact on both layouts),
  `each_layout_alone_arrives_in_guest_ram`, and
  `a_twiddled_render_target_is_refused_and_nothing_is_written` (the refusal
  is named, and after the merge with GZ4 the fragment queue takes a channel
  error; guest RAM is untouched), and
  `a_render_target_with_a_huge_stride_is_refused_and_nothing_is_written`
  and `a_target_or_a_job_past_the_byte_limits_is_refused_by_name` (GR8). These tests need no device:
  the GPU-tiled offsets against a reference written from the description
  of the layout, for six formats and both tile sizes; store and load as
  inverse, with the padding kept; the PBE and the USC words decoded and
  refused by name; the address table and its lookup; the walk of a context;
  and the offsets of the parameter blocks counted from the driver's names.

## Findings

- **F1. The stored render targets are named by the end-of-tile program's
  USC words, not by the job.** `eot_usc` is an offset from
  `usc_exec_base_isp`, with Mesa's flag bits ORed into its low bits
  (`| 4`, `agx_pipe.c`). The words are allocated 64-aligned, so the model
  masks the low six bits. Mesa's `agx_build_bg_eot` packs one `Texture`
  word for each stored target, `start` the target's index and `count` 1,
  naming a PBE. The start operation's attachment list carries only
  addresses and sizes, with no format.
- **F2. RADV still refuses the host pointer on the memfd mapping.** This is
  GZ1's GU1 again. `Auto` does not need it on helios, because the udmabuf
  imports.
- **F3. Helios still has no software Vulkan.** In `just ci::check` on helios
  the three tests that need a device print `SKIP` and pass. The P3 run above
  is `measure/gz5/run.sh`, which runs the same test binary in a container.
  On the CI runner, which installs Ubuntu's `mesa-vulkan-drivers`, they run
  on lavapipe. With `VMLAB_HV_TEST_REQUIRE_VULKAN` set, a missing device
  fails the tests.
- **F4. The machine now opens the host GPU.** An apple machine with
  `gpu = "agx"` opens its `render_node` at the first fragment job.
  `s1_apple`'s GZ3 seam names `renderD129`, so in `ci::hv-gate` on helios
  that seam now runs a render pass on RADV. It runs under the program
  `Preserve`, which leaves the guest's pixels as they were. Whoever runs the
  gate should take C2's lock for it, or give the seam another render node.
- **F5. `JobParameters1` is 0x348 bytes for G13 at 13.5.** The count from
  the driver's field order agrees with the names. `usc_exec_base_isp` is
  named `unk_108 + 6 × 8` before `AuxFBInfo::unk3` came in. The second
  block's address in the scene's start operation, `RUN_FRAGMENT + 0x3c8`, is
  `JOB_PARAMS1 + 0x348`.

## What this card does not do

- No translated shader (GZ6): the render pass loads and stores, or draws
  the fixed test shader. The VDM stream is not walked yet.
- No depth or stencil attachment (`zls_ctrl` and the ZLS buffers), no
  multisampling, no layered, mipmapped, twiddled or compressed render
  target. Each is refused by name.
- Stores by address of a shader into guest RAM in copy mode would need the
  copies written back. The test shader only reads, and the fallback is not
  needed on helios.
- The address table is made again for each job that needs it, and not
  kept between jobs with the flush requests as its invalidation. That is a
  cost and not a correctness question (GU3).

## How to run it again

`bash hv/docs/plans/phase-asahi/measure/gz5/run.sh <work dir>` from the
root of a checkout, as the account vmlab on helios, after
`just ci::hv-lint` built the virgl cache. It builds the test binary of
`vmlab-hv-devices` with the flags of `ci::hv-test`, runs the tests of
`apple::agx` on lavapipe in `archlinux:latest`, then the render tests on
RADV `renderD129` under C2. On helios the work folder was
`/home/vmlab/src/stc/b1713/run3`.
