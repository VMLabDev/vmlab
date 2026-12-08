---
slug: phase-asahi-gz14c
kind: verification
created: 2026-12-08
card: 1789
---

# GZ14 of phase asahi GS2, third part: the compute dispatch and the seam

The verification report of S3 of `GZ14-REPORT.md` (GZ14c). The codes are
those of `GS1-GPU.md`. Codes `F1` to `F3` are new and belong to this
report. Mesa at `mesa-26.3.1` (commit `fec8830e`) ran in the guest as a
program. Nothing of it was copied. No Apple file is in the repo or in CI
(C1, C2). The raw output is in `measure/gz14c/logs/`.

## What this card built

- **The launches as dispatches** (`vmlab-hv-devices`, `apple/agx/compute.rs`).
  `run` walks the job's stream and takes the launches in order. For each
  launch with threads it reads the grid and the kernel, translates the
  kernel as `Stage::Kernel` for the launch's local size (GZ14b), reads the
  uniforms that the kernel's USC words fill, and gives the result to a
  `Dispatcher` as a `Dispatch`. Before an indirect launch, when dispatches
  are pending, `run` asks the dispatcher to wait, and only then reads the
  indirect words from guest memory (GD10). The job ends with a wait, so the
  stamp that the queue writes when `run` returns comes after the last
  dispatch (GD9). Refused by name (GD8): a kernel whose USC words name
  textures, and a kernel that samples or writes an image (GZ16), in addition
  to what the walk, the grid and the translation refuse. The job fails by
  name where GZ14a made it fail with "kernels are not run yet".
- **The dispatches on the device** (`apple/agx/vulkan_kernels.rs`, a child
  module of `vulkan.rs`):
  - A compute pipeline per translated kernel, cached by its SPIR-V, which
    holds the local size (GD7). At most 64 pipelines are kept. At the limit
    the cache is dropped, after the dispatches recorded so far have
    finished (GR8).
  - The layout: the uniform buffer at set 0, binding 0, and the 40 bytes of
    push constants of a kernel: the address table, eight zero bytes, and the
    global size (`KERNEL_PUSH_BYTES`).
  - One `vkCmdDispatch` per launch. The group count is the global size
    divided by the local size, rounded up, and the kernel's guard stops the
    threads past the global size (GD10). The dispatches of a job go into
    one command buffer, with a compute-to-compute memory barrier between
    each two (GD9).
  - A wait adds a compute-to-host barrier, submits, and waits for the
    fence with no limit of time, as a fragment job does.
  - A local size past the device's `maxComputeWorkGroupSize` or
    `maxComputeWorkGroupInvocations` is refused by name (GH7).
  - The renderer's queue family must now support graphics and compute.
- **The stores reach guest RAM** (GD4). With the import, the kernels store
  into guest RAM by device address. For a region that is not imported,
  every page of the context that is not imported is copied at the first
  dispatch, at most 4,096 pages (64 MiB, GR8). At each wait, each byte of a
  copy that a dispatch changed is written back to its page, and the other
  bytes of the page are left as they are (F2). So the words of an indirect
  launch are in guest memory when they are read, in both ways.
- **The address table helper** (`Gpu::table`) now takes a predicate for
  the pages it copies and a limit, and returns the copied pages with the
  table. The two callers that existed (the test shader and the draws) keep
  their behaviour.
- **The guest program** `hv/scripts/asahi-mesa/gz14-cs.c` (ours), built by
  `asahi-mesa.sh` beside `gz7-tri`. It makes a GLES 3.1 context. Its
  compute shader of 8 by 4 threads writes `i * 3 + salt + (local index <<
  20)` at the thread's place `i`, counted from `gl_NumWorkGroups`, into a
  storage buffer of 1,024 words that is filled with a pattern first. It has
  three cases:
  - direct: `glDispatchCompute(4, 3, 2)`;
  - indirect: `glDispatchComputeIndirect` from counts the CPU wrote, 2 by 5
    by 1;
  - indirect from a kernel: a first compute shader writes the counts 3, 2, 1
    into the indirect buffer, then `glMemoryBarrier(GL_COMMAND_BARRIER_BIT)`
    and `glDispatchComputeIndirect` from that buffer.

  After each case it maps the buffer and checks every word: the shader's
  value inside the grid, the pattern past it.
- **The seam test**
  `a_gles_compute_shader_on_mesa_asahi_fills_a_storage_buffer_directly_and_indirectly`
  (`vmlab-hv-tests`, `s1_apple.rs`), the recipe `just asahi-gz14c`, and
  `measure/gz14c/seam.sh` and `run.sh` for helios.

## Proofs

- **Seam.** On RADV `renderD129` under C2 (`flock win3d-gpu-AMD1.lock`,
  `timeout 1800`, RADV's ICD alone), guest RAM imported as a udmabuf, at
  `d7191e8bd` (`measure/gz14c/logs/seam.log`):
  - `GL_RENDERER Apple M1 (G13G B1)`, `GL_VERSION OpenGL ES 3.2 Mesa 26.3.1`;
  - `direct: 0 of 1024 words are wrong, 768 threads`;
  - `indirect: 0 of 1024 words are wrong, 320 threads`;
  - `indirect-from-kernel: 0 of 1024 words are wrong, 192 threads`;
  - `gz14-cs exit 0`. The test passed (1 passed, 0 failed), with no
    complaint in vmlab-hv's log.

  The assets are those of `just asahi-gz3`, built from their pins in the
  work folder `/home/vmlab/src/stc/b1789/assets`. The commits after
  `d7191e8bd` change only formatting, documentation and this report.
- **On the host, through the renderer** (`apple/agx/render_tests.rs`), with
  Mesa's kernels of the corpus of GZ14b (`two_stores`, `single`, `linear`)
  and the buffer `OUT` mapped on two pages of RAM in reverse order:
  - a direct launch of `two_stores` (40 threads in groups of 8), its
    barrier, and an indirect launch of `single` whose counts are `OUT[1..4]`,
    the first launch's stores (1, 2, 3). The second launch runs only if it
    read its words after the first dispatch, and its stores land over the
    first's only if it ran after it. Every word of the two pages is checked.
    The test runs in each import mode (udmabuf, host pointer, copies), and
    a second run of the job takes both pipelines from the cache;
  - a ragged direct launch of `linear` (200 threads in groups of 64): the
    56 threads past the global size store nothing;
  - the cache of kernel pipelines at its limit: one kernel of 70 local
    sizes, never more than 64 pipelines, each job still right.

  `measure/gz14c/run.sh` ran the tests of `apple::agx` at `f3b6cad76`: on
  lavapipe (Arch `vulkan-swrast`), 213 passed, 0 failed; on RADV
  `renderD129` under C2, the render tests passed, 27 passed, 0 failed. In
  `ci::check` the render tests print `SKIP`, because helios has no software
  Vulkan (`GZ5-REPORT.md`).
- **Without a device** (`apple/agx/cdm_tests.rs`), a dispatcher that records:
  a stream with nothing to run dispatches nothing and does not wait;
  launches come in stream order, each with its kernel for its local size
  and its global size; there is a wait before an indirect launch, whose
  words that wait writes, and a wait at the end; without those words the
  indirect launch is no dispatch; a word list that maps nothing, a kernel
  that names textures and a stream that the walk refuses each fail by
  name. This test runs in `ci::check`.

## Findings

- **F1. Mesa's GL compute path needed nothing more from the translator.**
  GZ14b's kernel half took Mesa's kernels of the seam as they are,
  `gl_NumWorkGroups` and a uniform included, in all three cases. The first
  run of the seam passed.
- **F2. A write-back of a whole copied page would undo the guest CPU.**
  The copies of GD4's fallback are of whole pages, and a kernel changes
  only some words of a page. Writing a copy back whole would also write
  back the old bytes of the page around those words. So each copy keeps
  the bytes it had at the last wait, and only the bytes that differ from
  them are written back. On helios both devices import guest RAM, so this
  path runs in the tests only (`ImportMode::Copy`).
- **F3. The renderer's queue family needs compute too.** The renderer took
  the first family with graphics. Vulkan requires a family with both
  graphics and compute when a family has graphics, but not that it is the
  first one with graphics. The renderer now picks a family with both, which
  RADV and lavapipe have.

## What this card did not show

- Whether Mesa put both launches of the case "indirect from a kernel" in
  one compute job. If it put them in two jobs, the first job's stamp comes
  after its last dispatch, so the second still reads the counts after the
  first wrote them. The host test shows the wait between two launches of
  one job.
- Barriers, shared memory, atomics and subgroups in a kernel (GZ15, GZ17),
  images in a kernel (GZ16), and a kernel of Mesa's own (the geometry,
  tessellation and prefix-sum kernels of GF26 to GF29).
- `Indirect local`, which the GL driver writes only for its own kernels
  (GF27). The host path is the same as `Indirect global`: the local size
  and the global size are read after a wait, and the pipeline is made for
  that local size.
