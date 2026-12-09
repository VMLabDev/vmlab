---
slug: phase-asahi-gz25b
kind: verification
created: 2026-12-09
card: 1880
---

# GZ25b of phase asahi GS3: the occlusion query seam, the GLES 3.0 query and the occlusion baseline

The verification report of S2 of `GZ25-REPORT.md`, the second part of row
GZ25 of `GS1-GPU.md` (section "GS3: the Vulkan driver of Mesa", part
GP-k). The codes are those of `GS1-GPU.md` and `GZ25-REPORT.md`. Codes
`F1` to `F4` and `R1` are new and belong to this report. Mesa at
`mesa-26.3.1` (commit `fec8830e`) and VK-GL-CTS at
`opengl-es-cts-3.2.14.1` (commit `067e8832`) were built from their pins
and read for facts (D3): `asahi/vulkan/hk_cmd_draw.c`
(`hk_needs_index_robustness`, `hk_draw_indirect_count`),
`asahi/libagx/draws.cl` (`libagx_draw_robust_index`) and
`external/vulkancts/modules/vulkan/query_pool/vktQueryPoolOcclusionTests.cpp`.
Nothing of either is in the repo. No Apple file is in the repo or in CI
(C2). Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1880`, on `renderD129` (RADV's ICD alone, guest RAM
as a udmabuf) under C2's lock. The trimmed output is in
`measure/gz25b/logs/`.

## The result in short

- **Vulkan seam: passes.** `gs3-vk oq` reads a precise occlusion query of
  a half-covered quad back exact (3,500 samples), both by the CPU and
  through the driver's copy kernel; draws two of four draws by
  `vkCmdDrawIndexedIndirectCount` with a count of 2 (5,250 samples); and
  draws an indexed draw that reads twelve indices past the end of its
  index buffer as the robust index kernel rewrote it (3,500 samples). No
  pixel of the three frames is wrong.
- **GL seam: passes.** `gz25-oq` reads five boolean queries right in each
  of two frames, one of them across two fragment jobs, and no pixel is
  wrong, with the renderbuffers uncompressed (F2).
- **Baseline: recorded.** `dEQP-VK.query_pool.occlusion_query.*`: 432
  cases, 49 pass, 383 fail, none crashed. All 383 failures have one cause
  (R1): the tests render into attachments they do not store, and the
  renderer runs no draw of a fragment job that stores no render target,
  so no query counts a sample. The copy kernel of the query results
  (`libagx_copy_query`) is not among the causes (F3).

## What this card built

- **`gs3-vk oq`** (`hv/scripts/asahi-mesa/gs3-vk.c`). Four quads of an
  image of 100 by 70 in linear tiling, each two triangles whose edges are
  on pixel edges: the left half, the top right quarter, the bottom right
  quarter, and one wholly right of the frame. Three frames, each a clear
  and draws in one colour inside a precise query, the query's result read
  by `vkGetQueryPoolResults` and copied by `vkCmdCopyQueryPoolResults`,
  and every pixel checked:
  - *query*, on a device with `occlusionQueryPrecise`,
    `multiDrawIndirect` and `drawIndirectCount`: the left half (3,500
    samples), the quad outside the frame (0), and the left half again
    without the precise bit (any nonzero value).
  - *count*, on the same device: `vkCmdDrawIndexedIndirectCount` of four
    draws (the left half, the top right quarter, the bottom right quarter
    twice) with a count of 2 in a buffer and a `maxDrawCount` of 4, so
    `libagx_predicate_indirect` zeroes draws 2 and 3 (5,250 samples).
  - *robust*, on a second device with `robustBufferAccess` and
    `robustBufferAccess2` of `VK_EXT_robustness2`: an indexed draw of 18
    indices from an index buffer of 6 at the start of a page of its own
    memory, whose 12 words past the buffer's end are the indices of the
    two right quarters. The driver finds that the draw reads past the
    buffer (`hk_needs_index_robustness`) and launches
    `libagx_draw_robust_index`, which writes the draw into the hole of
    GF33 with its indices copied and the rest zero. Only the left half is
    drawn (3,500 samples); an index read from the memory past the end
    would draw the right half.
  `sparse_pipeline` and the helpers of the sparse frames take the size of
  the frame now, and the occlusion frames reuse them.
- **`gz25-oq`** (`hv/scripts/asahi-mesa/gz25-oq.c`), GLES 3.0 on Mesa's GL
  driver, in the style of `gz18-xfb`. GLES 3.0 has the boolean targets
  only, so `GL_SAMPLES_PASSED` is left out (S2 of `GZ25-REPORT.md` allows
  it). In two frames over the same query objects: `GL_ANY_SAMPLES_PASSED`
  around the left half (true), `GL_ANY_SAMPLES_PASSED_CONSERVATIVE` around
  it (true), `GL_ANY_SAMPLES_PASSED` around the quad outside the frame
  (false), and two queries that span two framebuffers, so two fragment
  jobs name one slot: the outside quad in the first and the left half in
  the second (true), and the outside quad in both (false). Every pixel of
  both renderbuffers of 100 by 70 is read back.
- **The case list** `query_pool.occlusion_query` in the image of
  `scripts/asahi-deqp-vk.sh`, from the must-pass list `vk-default` (432
  cases).
- **The tests** (`vmlab-hv-tests`, `s1_apple.rs`):
  `occlusion_queries_and_draws_that_kernels_write_on_mesa_honeykrisp_are_exact`,
  `gles3_occlusion_queries_on_mesa_asahi_are_read_back` and
  `the_deqp_vk_occlusion_query_cases_of_gz25b_each_give_a_result`. The
  last runs one start of `deqp-vk` a case through
  `deqp_vk_cases_each_give_a_result`, the body of GZ27c's baseline test
  made a helper with the row's inputs (`_FROM`, `_COUNT`, `_OUT`), and a
  new `_PRINT` that prints each case's output and the end of its `.qpa`
  log.
- **The script** `measure/gz25b/seam.sh`: builds the assets of GS3 into
  `b1880` and runs each test under C2's lock for at most 30 minutes.

## Proofs

At `d04843781` (`logs/seam-vk.log`, `logs/seam-gl.log`,
`logs/baseline-run.log`), each test a run of its own:

- **Vulkan seam**: 1 passed, in 19 s. `gs3-vk oq` printed
  `query 0: 3500 samples read, 3500 copied`, `query 1: 0 samples read, 0
  copied`, `query 2: 1 samples read, 1 copied` (the query without the
  precise bit is boolean, and the model sets a boolean slot to 1, GU17),
  `count: query 0: 5250 samples read, 5250 copied`, `robust: an index
  buffer of 24 bytes in 4096 bytes of memory, the 12 indices of the right
  half past its end`, `robust: query 0: 3500 samples read, 3500 copied`,
  and `0 of 7000 pixels are wrong` for each frame. vmlab-hv logged no
  refusal and no GPU warning (`logs/seam-agx-lines.txt`).
- **The kernels, in the debug log** (`logs/seam-vk-debug-agx.txt`, a run
  of the same test with `vmlab_hv_devices::apple::agx=debug`): the count
  frame's four indirect draws were read after the predicate kernel, the
  first two with their words and the last two with `count 0, instances
  0`; the robust frame's draw is `a draw of 18 indices` from a buffer at
  another address than the guest's index buffer, which holds the six
  indices and then zeros: the kernel's copy.
- **GL seam**: 1 passed, in 19 s. Both frames printed `0 of 5 queries are
  wrong, 0 of 14000 pixels are wrong`.
- The first Vulkan seam run, at `88d06ad68`, passed as well. Its robust
  index buffer had 32 bytes of memory, so only 2 indices of the right half
  were past the end; `d04843781` gave it a page.

## The dEQP baseline

`the_deqp_vk_occlusion_query_cases_of_gz25b_each_give_a_result` at
`d04843781`, one start of `deqp-vk` a case, all 432 in one machine in
283 s (`logs/baseline.txt`: an `@R` line for each case, and the `@H`
lines vmlab-hv logged about the GPU). Every case gave a result and none
crashed.

| Group (`occlusion_query.` and) | Cases | Pass | Fail |
|---|---|---|---|
| `basic_conservative`, `basic_precise` | 2 | 0 | 2 |
| `clear_attachments_only` | 1 | 1 | 0 |
| `clear_attachments_with_draw` | 1 | 0 | 1 |
| `copy_reset_results_*` | 48 | 48 | 0 |
| `copy_results_*` | 104 | 0 | 104 |
| `get_create_reset_results_*` | 48 | 0 | 48 |
| `get_reset_results_*` | 76 | 0 | 76 |
| `get_results_*` | 148 | 0 | 148 |
| `no_attachments_multisample`, `no_attachments_single_sample` | 2 | 0 | 2 |
| `stride_max`, `stride_zero` | 2 | 0 | 2 |
| **all** | 432 | 49 | 383 |

381 failures are `Query result verification failed` and two
(`no_attachments_*`) `Unexpected occlusion query results: found 0 but
expected 8` and `... expected 2`. The 49 that pass are the cases whose
right answer is zero: the 48 `copy_reset_results_*` (reset after the
draws, then copied) and `clear_attachments_only` (no draw).

- **R1. The draws of a fragment job that stores no render target do not
  run.** Every case's render pass has a colour attachment and a depth
  attachment with `storeOp` `DONT_CARE`, or no attachment at all
  (`vktQueryPoolOcclusionTests.cpp` holds no `STORE_OP_STORE`). Mesa's
  end-of-tile program then stores no render target, and the renderer
  takes its targets from that program's stores (`vulkan.rs`, `targets`):
  with none, the job returns before the plan of its draws
  (`if targets.is_empty() { return Ok(()); }`). No draw runs, no host
  query is opened, and the slot keeps the zero of the reset. The case
  `basic_precise` run alone with the debug log (`logs/basic-precise-debug.log`)
  shows it: `vkGetQueryPoolResults returned wrong value of query for index
  1, expected 3, got 0`, and vmlab-hv logged no frame, no draw and no
  refusal for the case, where the seam logs `a frame of N draw(s)` for
  each job. The fix belongs to the renderer, not to GZ25: a job with no
  stored target still runs its draws when one of them has an occlusion
  query (or writes memory), into a host render pass of the job's size
  with no colour attachment. It is not made here.

## Findings

- **F1. The predicate and robust index kernels write what the walk
  reads.** On the hardware's driver, the draws of
  `vkCmdDrawIndexedIndirectCount` past the count reached the walk as draws
  of no instances, and the robust draw as an index list in a buffer the
  kernel filled. The model needed nothing for either (F5 of
  `GZ25-REPORT.md`).
- **F2. The GL driver's read-back of a compressed renderbuffer runs a
  kernel that the model refuses.** Without `ASAHI_MESA_DEBUG=nocompress`
  every query of `gz25-oq` was right and every pixel read back as zero:
  each `glReadPixels` ran a compute launch that vmlab-hv refused as `a USC
  Shared word of layout 0x2f, not the Vertex/compute of a kernel`
  (`logs/seam-gl-compressed.log`), likely the driver's decompress kernel,
  the one of GZ17c's 25 without a reference (its F8, P4). The seam runs
  uncompressed, as `gz18-xfb` does.
- **F3. The copy kernel of query results is right.** Every copied result
  of the seam equals the CPU's read, and the 48 `copy_reset_results_*`
  cases pass. No case of the group reads an image back, so R2 of
  `GZ23-REPORT.md` (the copy of an image to a buffer) does not touch this
  baseline.
- **F4. GU17 holds where it was reached.** A counting slot of the Vulkan
  driver read the exact count; a boolean one read 1; a boolean GL query
  across two fragment jobs read true when only the second job had samples
  and false when neither did. What the hardware does in the boolean mode
  beyond nonzero is still not known, and the baseline cannot say more
  until R1 is gone.

## What this card did not do

- **R1 is not fixed.** The baseline passes only the cases whose answer is
  zero until a fragment job that stores no target runs its draws.
- **`GL_SAMPLES_PASSED`** is not on GLES 3.0 and is not checked on the GL
  driver.
- **`ci::hv-gate` does not run the seams.** By MD15 a host GPU on helios
  is for manual checks.

## Commands

```sh
# the seams, as vmlab from the checkout of the branch (builds the userland,
# the image and the kernel of gz22 into b1880, then runs each test under
# C2's lock)
hv/docs/plans/phase-asahi/measure/gz25b/seam.sh
# one test, or the baseline from case 1 for 1 case with its log printed
GZ25B_PRINT=1 hv/docs/plans/phase-asahi/measure/gz25b/seam.sh the_deqp_vk_occlusion_query_cases_of_gz25b 1 1
```
