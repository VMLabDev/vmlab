---
slug: phase-asahi-gz25
kind: verification
created: 2026-12-09
card: 1861
---

# GZ25 of phase asahi GS3: occlusion queries and draws that kernels write, first part

The verification report of the first part of row GZ25 of `GS1-GPU.md`
(section "GS3: the Vulkan driver of Mesa", part GP-k). The codes are those
of `GS1-GPU.md`. Codes `F1` to `F5` and `S1` to `S2` are new and belong to
this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) was read for facts
under D3: `asahi/vulkan/hk_query_pool.c`, `hk_queue.c`, `hk_cmd_draw.c`
(`hk_draw`, `hk_draw_indirect_count`, the PPP update of a draw),
`asahi/libagx/query.cl`, `query.h`, `gallium/drivers/asahi/agx_query.c` and
`agx_state.c`, and `docs/drivers/asahi.rst`. The Asahi kernel at
`asahi-7.3.4-2` was read for the place of `isp_oclqry_base`
(`fw/fragment.rs`, `queue/render.rs`, `include/uapi/drm/asahi_drm.h`).
Nothing of either was copied. No Apple file is in the repo or in CI (C2).

## The split

- **S1, this card: the model and its host proofs.** GU17 from the sources,
  GD21 in the renderer, the 11 kernels of GF38 against references (already
  merged, F1), the two proofs of GF33 on the host, and the walk's limit of
  draws, each with a test.
- **S2 (GZ25b): the guest seam and the baseline.** Done by #1880, in
  `GZ25b-REPORT.md`. Not started here, because no
  guest assets of GS3 exist on helios at this point (the work folders of
  GZ22 and GZ23 are gone), and building Mesa with `gs3-vk`, `deqp-vk` and
  the kernel of stage `gz22` again is a run of its own. What it needs:
  - `gs3-vk oq`, a new mode of `scripts/asahi-mesa/gs3-vk.c`: a precise
    occlusion query of a quad over half of the frame, read back exact
    (the count is the half's samples); the same quad drawn by
    `vkCmdDrawIndexedIndirectCount` with a count buffer smaller than
    `maxDrawCount`, so `libagx_predicate_indirect` zeroes the rest; and an
    indexed draw on a device with `robustBufferAccess` whose index range
    passes the end of the bound buffer, so the driver launches
    `libagx_draw_robust_index` into the hole of GF33. The picture of each
    checked as the seams of GZ22 and GZ23 check theirs.
  - A GLES 3.0 `GL_ANY_SAMPLES_PASSED` and a `GL_SAMPLES_PASSED` (GLES 3.0
    has only the boolean targets, so the second is through
    `EXT_occlusion_query_boolean` or left out) on the GL driver, in the
    style of `gz18-xfb`.
  - The baseline of `dEQP-VK.query_pool.occlusion_query.*` (432), recorded
    as GZ23's is, with every case that reads its result back through the
    copy kernel named under R2 of `GZ23-REPORT.md` (#1843) if that still
    fails.
  - The tests in `vmlab-hv-tests/tests/s1_apple.rs`, beside
    `a_textured_mipmapped_quad_with_two_samplers_on_mesa_honeykrisp_is_read_back`,
    on `renderD129` under C2's lock.

## GU17: what the GPU writes into an occlusion slot

No source that was read states it. The two drivers constrain it:

- **F2. A counting slot is added to across fragment jobs.** The Vulkan
  driver zeroes a slot only when the pool is reset (`libagx_reset_query`,
  with the comment "XXX: is this supposed to happen on the begin?"), and
  begins a query by setting the visibility mode and the slot in the PPP
  state of the next draw (`hk_cmd_begin_end_query`). The GL driver zeroes
  the slot at `begin_query` from the CPU, and a query stays active across
  batches, each of which is a fragment job that names the same heap
  (`agx_get_occlusion_heap`). For either driver to read the count of a
  query that spans two render passes, the GPU must add to the slot, not
  set it.
- **F3. A boolean slot is read as nonzero or zero.** The GL driver reads a
  boolean query as its low 32 bits not zero (`QUERY_COPY_BOOL32` in
  `agx_get_query_result`, `bool_size == 4` in `libagx_copy_query_gl`). The
  Vulkan driver copies the slot as it is (`libagx_copy_query`), which a
  query without `VK_QUERY_CONTROL_PRECISE_BIT` allows: any nonzero value
  for samples that passed.
- **The model (D6, `draw::Occlusion::apply`).** A counting query adds the
  samples that passed to the 64-bit slot, wrapping. A boolean query sets
  the slot to 1 when any sample passed and leaves it as it was when none
  did. Both drivers' reads hold under it. What the hardware does in the
  boolean mode beyond nonzero is not known; the dEQP baseline of S2 and
  GLES 3.0's query tests are what can contradict it.

## What this card built

- **The result buffer** (`queue.rs`). `isp_oclqry_base` is at 0x50 of
  `JobParameters1`, after `aux_fb_info` (0x18 bytes from 13.0B4) and
  `isp_zls_pixels` (`fw/fragment.rs`), and the kernel copies it from the
  user's command (`queue/render.rs`). `Fragment::oclqry_base` holds it.
- **The query of a draw** (`draw.rs`, `occlusion`). The `Visibility mode`
  of `Fragment control` (0 none, 2 counting, 3 boolean) and the 15-bit
  `Index` of `Fragment occlusion query`, each as the PPP state holds it at
  the draw. Both drivers write the mode into the first fragment control
  word only (`agx_state.c`, `hk_cmd_draw.c`), so `Fragment control 2` is
  not read for it. Refused by name (GD8): a mode with no slot word, any
  other mode value, and an occlusion query in a job whose
  `isp_oclqry_base` is 0. `Draw::occlusion` holds it, and `Plan` the base.
- **GD21 in the renderer** (`vulkan.rs`). A job with any such draw gets one
  host pool of `VK_QUERY_TYPE_OCCLUSION` with a query for each of those
  draws, reset at the start of the command buffer, outside the render pass.
  Each draw is recorded between `vkCmdBeginQuery` and `vkCmdEndQuery`,
  with `VK_QUERY_CONTROL_PRECISE_BIT` for a counting query, so a draw
  issued one primitive at a time (a fragment shader that reads the tile)
  is still one query. After the fence, the results are read with
  `VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT`, applied in the order
  of the draws to each slot's value read from guest memory, and each slot
  written back once. A query per draw is the run of GD21 at its shortest:
  it needs no rule for a run across a split draw, and the count of queries
  is at most the job's draws. A probe pass of GZ24 opens no query.
  `occlusionQueryPrecise` is enabled when the host has it, and a counting
  query on a host without it is refused by name.
- **F4. The limit of draws** (`vdm.rs`). For `drawIndirectCount` the
  Vulkan driver writes one indirect index list for each of `maxDrawCount`
  possible draws (`hk_draw_indirect_count`, `hk_draw_indirect_inner`), up
  to its `maxDrawIndirectCount` of 65,535, each behind the VDM state of
  the vertex shader's words that `hk_flush_dynamic_state` writes again for
  a new draw. `MAX_DRAWS` is now 2^17, two such multi-draws, and
  `MAX_BLOCKS` four blocks a draw. The walk shares one PPP state between
  the draws of a run that no PPP record interrupts (`Arc<PppState>`), so a
  stream of 131,072 draws does not copy the state 131,072 times. The draws
  past the count have no instances and are dropped before translation
  (F3 of `GZ18-REPORT.md`).

## F1. The 11 kernels of GF38 were already against references

`fast_clear`, `predicate_indirect`, `draw_without_adj`,
`draw_robust_index`, `copy_query`, `reset_query`, `copy_xfb_counters`,
`increment_statistic`, `write_u32`, `write_u32s` and `copy_timestamp` each
have a reference of ours in `vmlab-hv-agx/tests/libagx.rs` (`ref_*`), run by
`kernels_compute_what_their_references_compute` since GZ17b (#1824) and
GZ17c (#1832). This card added no kernel test. GZ17c's 24 of 25 kernels
holds, with `decompress` the one left (its F8, P4).

## Proofs

On helios, in the checkout of the branch:

- `cargo test -p vmlab-hv-devices --lib apple::agx::vdm`: 13 passed. New:
  - `two_multi_draws_of_the_most_indirect_draws_walk`: 131,070 indirect
    index lists, each behind a VDM state, in the form of the Vulkan
    driver's multi-draw; each draw reads its own five words, three of each
    65,535 have instances, and all share one PPP state.
  - `the_occlusion_query_of_a_draw_is_its_mode_and_slot`: the mode and the
    slot kept in the PPP state across records, the refusal of a mode with
    no slot, and what each mode writes.
  - `the_walk_has_limits` checks the new limits.
- On lavapipe in the container of `measure/gz6/run.sh`
  (`measure/gz25/run.sh`): see "The run on lavapipe".
  - `an_occlusion_query_counts_the_samples_of_a_half_covered_quad_exactly`
    (GD21, GU17): a quad over the left half of 100 by 70 as two triangles
    adds exactly 3,500 to a counting slot that held 1,000; the same quad
    sets a boolean slot to 1; drawn again with the mode `None` it counts
    nothing; a triangle outside the frame leaves its counting slot at 77;
    the four slots no draw names keep their bytes.
  - `an_occlusion_query_with_no_result_buffer_is_refused_by_name`.
  - `a_draw_that_a_kernel_writes_is_read_after_the_kernel_and_never_kept_by_its_address`
    (GF33's two proofs). GD9: Mesa's `two_stores` kernel in a compute job
    writes `OUT[i] = i`, and the render job's indirect index list names
    `OUT[3..7]`, which held `0xdeadbeef` before the kernel. The right
    triangle (3 vertices from vertex 5, 4 instances) is drawn and the left
    one is not, so the walk read the words after the compute job's stores
    reached guest RAM. GD7: the words then changed, as a later kernel
    writes them, to a draw from vertex 0, and the same stream at the same
    address run again draws the left triangle and not the right one.

## The run on lavapipe

`measure/gz25/run.sh` on helios at `fedc9f881`, llvmpipe (LLVM 23.1.5),
guest RAM imported as a udmabuf, VMLAB_HV_TEST_REQUIRE_VULKAN set:
`apple::agx` 296 passed, 0 failed, `exit 0`. The three tests above ran on
the device: the counting slot held exactly 4,500, the boolean slot 1, the
other six slots their bytes; the kernel's draw was drawn after the kernel,
and the changed words were drawn at the second run. The tests ran on
lavapipe only, not on `renderD129` (MD15: the host GPU is for the seam of
S2).

## Findings

- **F1** to **F4** above.
- **F5. The hole of GF33 needs nothing of the walk.** The draw that
  `libagx_draw_robust_index` writes is an index list in the hole, read
  when the fragment job walks the stream, which is after the compute job
  of the batch (GD9). The renderer keeps nothing parsed by the stream's
  address (GD7): `streams` holds addresses until the fragment job, and the
  caches of translated programs are keyed by their code. The two tests
  above hold both. The reference of the kernel's six words is GZ17c's.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::vdm
cargo test -q -p vmlab-hv-devices --lib apple::agx
# from the root of the checkout, as vmlab: the render tests on lavapipe
hv/docs/plans/phase-asahi/measure/gz25/run.sh
```
