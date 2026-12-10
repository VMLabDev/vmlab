---
slug: phase-asahi-gz27
kind: verification
created: 2026-12-08
card: 1819
---

# GZ27 of phase asahi GS3: sparse images, the model's reader

The report of the first part of row GZ27 of `GS1-GPU.md` (section "GS3:
the Vulkan driver of Mesa", part GP-m, decision GD20), built by card #1819.
The row is larger than one run. This card built the reader of the sparse
page table, the conversion of a sparse texture through it and the
residency codes as a value. The sparse forms of the translator, the seam
and the baselines are left to two more cards (the split below). Mesa's
sources were read for facts (D3) at 26.1.0 on helios, where the facts of
GD20 are those of the pin `mesa-26.3.1`. Nothing of Mesa is in the repo.
No Apple file is in the repo or in CI (C2).

## What #1819 built

- **The descriptor.** `texture::decode_texture` takes `Mode` 3 (sparse)
  and marks the texture `sparse`: its address names the entry of the view's
  first layer in a sparse page table, not the image (`hk_image_view.c`).
  The modes 1 and 2, which no driver writes, stay refused by name. A kernel
  that loads a sparse image as a storage image is refused by name
  (`image.rs`).
- **The reader** (`sparse.rs`). `Table::new` gives the table of an image
  from its miptree: the pages of a layer, and the folios of 2,048 bytes
  that map 256 pages each, a layer taking whole folios
  (`ail_initialize_sparse_table`). The entry of page `p` of layer `z` is at
  word `((z * folios + p / 256) * 512) + p % 256`
  (`ail_page_to_sparse_index_el`). `Pages::read` decodes each `Sparse
  block` (an enable bit and the address of one 16K page). Refused by name
  (GD8, GR8): a linear image, an array whose layers are not whole pages, a
  table past `MAX_TABLE_BYTES` (1,024 folios) before it is read, a short
  table, and an entry with bits that no field has.
- **The conversion** (`vulkan.rs`, `sparse_texture`). The table is read at
  the descriptor's address, then each enabled page at its own address
  (`Pages::assemble`), and a page that is not enabled is zero, which is
  strict non-resident reads. The guest ranges of the cached image are the
  table's and the enabled pages', so a bind, which writes the table,
  converts the texture again (GU2). A table that changes between the read
  and the arm gives other ranges at the next lookup, which converts again.
- **The residency** (`Pages::residency`): one code for each tile of each
  level and layer, 0 resident and 1 not, the hardware's code in bit 0
  (`agx_nir_lower_texture.c`). For a GPU-tiled image before its mip tail a
  tile is one page, so the codes follow the binds exactly. Nothing binds
  them to a shader yet (GZ27b).
- **The fuzz target.** T14 (`apple_agx_texture`) compiles `sparse.rs` and
  runs every decoded texture's layout through `Table::new`, `Pages::read`
  of the input, and a table of Mesa's form whose enable bits are the
  input's through `assemble` and `residency`
  (`docs/reviews/fuzz-coverage.md`).

## Proof

`cargo test -p vmlab-hv-devices --lib apple::agx::` on helios: 256 passed,
0 failed, among them the eight tests of `sparse_tests.rs`. The test of the
row's proof is
`half_a_sparse_image_bound_reads_zero_and_not_resident_in_the_rest`: a
256 by 256 image with its first eight pages bound as two 64K blocks of
Vulkan (eight entries, as `hk_flush_bind` writes them) reads the bound
bytes from their memory and zero for the rest, with the top half resident
and the bottom half not; the rest bound gives every byte and every tile
resident; an unbind gives zero again.

## What is left, and the proposed split

- **GZ27b. The sparse forms in the translator and the renderer.** The
  `sparse` flag of `smpf`, `smpi` and the image load writes a residency
  code in the register after the four components (`agx_expand_tex_to`
  with no mask). The translator needs a binding for the residency codes of
  `Pages::residency` and the lookup of the tile that the sample's level and
  coordinate fall in; the renderer uploads the codes beside the host image.
  The write-back of a sparse attachment page by page belongs here too. The
  harness of GZ23 can carry its E check with a corpus program that uses
  `sparseTextureARB`-style residency.
- **GZ27c. The seam and the baselines.** `gs3-vk sparse` (bind half the
  blocks of a sparse 2D image, sample with the residency result, bind the
  rest, sample again, and write a sparse buffer in a compute shader) on
  `renderD129` under C2, and the dEQP baselines of
  `sparse_resources.image_sparse_residency.2d.*` (189) and `buffer.ssbo.*`
  (69). By GZ23's baseline, every case that reads its result back with the
  copy kernel fails on R1 and R2 until GZ26 and the rest of GZ16 land.
  Sparse binding of a buffer needs no model code beyond GP-a step 5 (GD20),
  and this seam is where that is shown.

## GZ27b: the sparse forms (card #1839)

- **The translator** (`vmlab-hv-agx`, `translate/residency.rs`,
  `sample.rs`). `smpf` and `smpi` with `sparse` take a mask of `xyzw` and
  write the residency code in the register element after the four
  components, 0 resident and 1 not. The code comes from a **residency
  block** of 1,024 words for each texture slot sampled in the sparse form,
  placed in the uniform buffer after the uniform registers
  (`Interface::residency`): a header with the view's levels and layers and,
  for each level, its first code, its tiles, its tile and its size in
  texels, then the codes one bit each. GD20 named a small host image; an
  image cannot carry each level's tile size, which the lookup needs, and
  the uniform buffer needs no descriptor of its own. The lookup takes the
  level nearest the sample's level of detail (the explicit level, or the
  one its gradients give at level 0's size with the bias and the minimum,
  level 0 for a gather), the texel that holds the coordinate and the layer,
  each clamped to the view. It does not follow the sampler's filter, bias
  or level clamp. Refused by name: the sparse form on a cube, a 3D or
  multisampled image, a computed texture, a comparison, a mask other than
  `xyzw`, and more than eight sparse slots (GR8). A load of a written image
  in the sparse form stays refused (`image.rs`).
- **The renderer** (`draw.rs`, `append_residency`). Each block is the
  sparse page table read at plan time, `Pages::residency`, and
  `Residency::block` for the view's levels; a texture that is not sparse
  gets a zero block, every code resident. Kernels sample no texture yet, so
  only draws take blocks.
- **The write-back page by page** (`uat.rs`, `UserVm::write_bound`). Each
  page of an attachment is written through its own translation, and a page
  that no table maps is dropped (GD20). Mesa binds an unbound range to
  scratch pages, so the drop matters for a guest that leaves it unmapped.
- **The corpus and the E check.** `SHADERS=vk-sparse
  hv/scripts/agx-vk-oracle.sh` made `tests/corpus/vk_sparse.jsonl` from
  `agx-oracle/vk-sparse/sparse.frag` (`sparseTextureLodARB` and
  `sparseTexelFetchARB`, `shaderResourceResidency` on). The driver's border
  emulation mixes the twin's code as it mixes a component.
  `the_sparse_forms_give_the_residency_of_the_tile_they_read` in
  `tests/vk_sample.rs` checks D, T, V and E: 24 points over the three sets
  of GZ23, with a sparse and a non-sparse block, 6 codes not resident.

## GZ27c: the seam and the baselines (card #1840)

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1840`, on RADV `renderD129` (C2, `flock
win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone), guest RAM
imported as a udmabuf, on the machine of GZ22 (`gs3_machine`). Mesa at
`mesa-26.3.1` and the Asahi kernel at `asahi-7.3.4-2` were read for facts
under D3 (`hk_image.c`, `hk_queue.c`, `hk_image_view.c`; `mmu.rs`).
Nothing of either was copied. No Apple file is in the repo or in CI (C2).
Codes `F1` to `F5` below belong to this section. The raw output is in
`measure/gz27c/logs/`.

**The run stopped on a lost host device.** The host's Vulkan device was
lost twice during the `buffer.ssbo` baseline (F3). The card's rule for a
lost device is to stop and report, so the baseline of
`image_sparse_residency.2d` was stopped at 41 of its 189 cases, and nothing
ran on the GPU after that. The seam passes, and the `buffer.ssbo` baseline
is complete.

### What this part built

- **`gs3-vk sparse`** (`hv/scripts/asahi-mesa/gs3-vk.c`,
  `gs3-vk-pattern.frag`, `gs3-vk-sparse.frag`, `gs3-vk-sparse.comp`). The
  device is created with `sparseBinding`, `sparseResidencyImage2D`,
  `sparseResidencyBuffer` and `shaderResourceResidency`. The program does
  these steps:
  1. It makes an RGBA8 image of 256 by 256 in optimal tiling with sparse
     residency: four blocks of 128 by 128 (64 KiB each, the standard
     shape). Mesa does not compress a sparse image.
  2. Round 1: `vkQueueBindSparse` binds the top two blocks. A render pass
     writes a pattern into the whole image: the column in red, the row in
     green, the round's salt in blue. Mesa sends the writes to the
     unbound half to its scratch pages. A second draw reads every texel
     back into a linear image, the left half by `sparseTexelFetchARB` and
     the right half by `sparseTextureLodARB` at level 0, and writes the
     texel with its residency in alpha.
  3. Round 2: the other two blocks are bound, and the pattern is written
     again with another salt and read back the same way.
  4. A sparse buffer of four 64 KiB blocks is bound half, each buffer
     block to the memory block in reverse order. A compute shader writes
     each bound word as a hash of its index and a salt. Then the rest is
     bound and the shader writes every word. The CPU reads each word
     through the memory behind its block, and checks that round 1 wrote
     no memory of the unbound blocks.
- **The seam test**
  `a_sparse_image_and_a_sparse_buffer_on_mesa_honeykrisp_follow_their_binds`
  (`s1_apple.rs`) and the recipe `just asahi-gz27c`.
- **The baseline test** `the_deqp_vk_sparse_cases_of_gz27c_each_give_a_result`.
  It runs one case list of the image (`VMLAB_HV_TEST_APPLE_GZ27C_LIST`,
  with a first case and a count for a run in parts), one start of
  `deqp-vk` a case. It keeps vmlab-hv's GPU lines with each case and
  appends `@R` and `@H` lines to `VMLAB_HV_TEST_APPLE_GZ27C_OUT`.
  `asahi-deqp-vk.sh` adds the two case lists from the must-pass list
  `vk-default`: 189 and 69 cases, as row GZ27 says.
- **`measure/gz27c/`**: `run.sh` (assets, seam, or a baseline under the
  lock) and `table.py` (the tables, each case that did not pass named by
  its first refusal or fault).
- **The model: the user translations are dropped at each job (F1)**
  (`uat.rs`, `UserVm::begin_job`, called by `queue.rs` at the start of
  each job). Tests: `a_user_translation_changes_at_the_next_job`, and
  `flush_requests_drop_the_translations_of_their_range_and_are_answered`
  changed to match.

### The seam

At `2bb90a540` (`measure/gz27c/logs/seam.log`):

```
gs3-vk: sparse: the block of RGBA8 is 128 by 128, flags 0x1
gs3-vk: sparse: image: 262144 bytes, alignment 65536, 1 sparse requirements, the first of aspect 0x1, mip tail from level 1
gs3-vk: sparse: round 1: 2 of 4 blocks bound
gs3-vk: sparse: round 1: 0 of 65536 pixels are wrong: 32768 resident, 32768 not resident
gs3-vk: sparse: round 2: 4 of 4 blocks bound
gs3-vk: sparse: round 2: 0 of 65536 pixels are wrong: 65536 resident, 0 not resident
gs3-vk: sparse: buffer: 262144 bytes, alignment 16384
gs3-vk: sparse: buffer 1: 0 of 32768 words are wrong, 0 words of unbound memory written
gs3-vk: sparse: buffer 2: 0 of 65536 words are wrong, 0 words of unbound memory written
gs3-vk: sparse: the sparse image and buffer are right
gs3-vk exit 0
test result: ok. 1 passed; 0 failed
```

vmlab-hv logged no refusal and no complaint. The seam passes. So these
work on the hardware path: the sparse page table, the residency codes of
both sparse forms (GZ27b), strict non-resident reads, and the binds of an
image and of a buffer through the guest's GPU page tables. As GD20 says,
a sparse buffer needs no model code beyond GP-a step 5, apart from F1. The
commits after `2bb90a540` change only this report and the files of
`measure/gz27c/`. The seam was not run again because of F3.

The first run, at `f5c974b3d` before F1
(`logs/seam-stale-translations.log`), passed round 1 and both buffer
rounds. In round 2, 28,672 of the 32,768 pixels of the bottom half were
wrong. Each of seven of the eight bottom pages held the content of the
eighth page, written in round 2.

### The `buffer.ssbo` baseline

At `2bb90a540`, 69 cases in one machine, in 92 s. Every case gave a
result, and none crashed (`logs/buffer-ssbo.txt`,
`table-buffer-ssbo.md`).

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| device_group_sparse_residency | 6 | 0 | 0 | 6 |
| read_write | 1 | 0 | 1 | 0 |
| sparse_binding_aliased | 6 | 6 | 0 | 0 |
| sparse_residency | 50 | 43 | 7 | 0 |
| **all** | 69 | 49 | 8 | 12 |

The pass rate is **49 of 69**, and 49 of the 57 cases that run. The 12
`device_group_*` cases need more than one physical device. Each failed
case by its first refusal or fault:

| Case (under `buffer.ssbo.`) | dEQP | First refusal or fault |
|---|---|---|
| `read_write.sparse_residency_non_resident_strict` | Some buffer values were incorrect | `draw 0: the fragment shader ...: store: store outside a kernel` (F4) |
| `sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_1024` | Failed | none (F2) |
| `sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_65536` | Failed | none (F2) |
| `sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_16777216` | Failed | none (F2) |
| `sparse_residency.non_resident_buffer_strict_copy_dest_alloc_partial_65536` | Failed | none (F2) |
| `sparse_residency.non_resident_buffer_strict_copy_dest_alloc_partial_16777216` | Failed | none (F2) |
| `sparse_residency.non_resident_buffer_strict_copy_src_alloc_partial_65536` | Failed | the host lost the Vulkan device (F3) |
| `sparse_residency.non_resident_buffer_strict_copy_src_alloc_partial_16777216` | Failed | a compute job ran past the 2 s timeout of the model (F5) |

### The `image_sparse_residency.2d` baseline: not recorded

The run was stopped after 41 of 189 cases by F3
(`logs/image-2d-stopped-run.log`). All 41 are `NotSupported` ("The image
format does not support sparse operations"): the list starts with the
multiplane formats, which Mesa does not allow with sparse residency. No
case of a format that Mesa does allow was reached.

### Findings

- **F1. The kernel invalidates a user page by `tlbi`, not by a flush
  request.** A `VM_BIND` that unmaps or replaces pages of a user context
  ends with a broadcast `tlbi` of the CPU (`mmu.rs`, `sm_step_unmap` and
  `sm_step_remap`). The firmware's TLB sees the broadcast on the hardware.
  The model sees no instruction of the CPU, and up to now it dropped its
  cached translations only on a flush request, a `DestroyContext` or a
  change of context. Mesa binds its scratch pages over every unbound
  range of a sparse resource (`hk_bind_scratch`), so binding a block
  replaces a mapping. Round 1 of the seam wrote the bottom half through
  the single scratch page and cached those translations. Round 2 then
  wrote and read the newly bound bottom half through the scratch page.
  The fix drops the cache at the start of every job. A job sees the
  tables as the kernel left them, and within a job the cache works as
  before. The buffer rounds passed before the fix only because round 1
  touched no page of the blocks that round 2 bound.
- **F2. Strict non-resident reads of a buffer that a copy wrote.** The
  five `strict_copy_dest` cases fail with no refusal: the model took every
  job. The test copies into a sparse buffer with unbound blocks and checks
  that those blocks read as zero. Mesa maps one scratch page, readable and
  writable, over the unbound range (`DRM_ASAHI_BIND_SINGLE_PAGE`), so a
  copy's write to the unbound range lands in that page and later reads
  see it. Whether the hardware discards such writes, or Mesa fails these
  cases on the hardware too, was not determined. It needs a harness case,
  or a comparison with Mesa's results on hardware.
- **F3. The host lost its Vulkan device twice.** In
  `sparse_residency.non_resident_buffer_copy_src_alloc_none_65536`, which
  passed, and in `non_resident_buffer_strict_copy_src_alloc_partial_65536`,
  `vkQueueSubmit` of a compute job of pipe 2 returned
  `VK_ERROR_DEVICE_LOST` about 7 ms into the job. vmlab-hv reopened the
  device at the next job, and the run went on. The cause was not traced:
  per the card's rule the run stopped there. The host kernel log cannot be
  read as vmlab, so it is not known whether the amdgpu driver reset a
  queue or logged a fault. Both cases copy from a sparse buffer whose
  blocks are partly bound or not bound at all. The next step is to run
  these two cases on lavapipe (MD15) and see whether the model hands the
  host an out-of-range read.
- **F4. A fragment shader that stores to a buffer is refused.** `store
  outside a kernel`: the translator takes a store to memory only in a
  compute kernel. This is a refusal by name and not a sparse matter.
- **F5. A 16 MiB copy takes longer than the model's 2 s job timeout.**
  In five cases with a 16 MiB buffer (`buffer_size_2_24` and four
  `*copy_src*_16777216` cases), a compute job ran past `JOB_TIMEOUT_NS` on
  the host, and the firmware halted on it with `Timeout`. Four of the five
  still passed. One failed: `strict_copy_src_alloc_partial_16777216`. The
  two jobs of F3 end in the same halt.

### What is left

- The `image_sparse_residency.2d` baseline (189 cases), after F3 is
  understood. `run.sh baseline sparse_resources.image_sparse_residency.2d`
  runs it. It can be run in parts with a first case and a count.
- F2 and F3 traced, and F5 if the 16 MiB cases matter.

### Recipe

On helios as vmlab, in a checkout of the branch:

```sh
hv/docs/plans/phase-asahi/measure/gz27c/run.sh assets
hv/docs/plans/phase-asahi/measure/gz27c/run.sh seam
hv/docs/plans/phase-asahi/measure/gz27c/run.sh baseline sparse_resources.buffer.ssbo
hv/docs/plans/phase-asahi/measure/gz27c/run.sh baseline sparse_resources.image_sparse_residency.2d [from count]
python3 hv/docs/plans/phase-asahi/measure/gz27c/table.py <b1840>/results/<list>.txt
```

or `just asahi-gz27c [list=...]` from `hv/`.

## GZ27d: F3 traced, and the device lost again (card #1882)

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1882`, the assets of `measure/gz27c/run.sh` built
again there (the folder of #1840 was gone). Lavapipe ran in a throwaway
`archlinux:latest` container (MD15: `vulkan-swrast 1:26.3.1-3`, Mesa
26.3.1). The GPU ran once, on RADV `renderD129` under `flock
win3d-gpu-AMD1.lock`. Mesa `mesa-26.3.1` was read for facts under D3
(`hk_cmd_meta.c`, `hk_cmd_dispatch.c`); nothing of it was copied. No Apple
file is in the repo or in CI (C2). Codes `G1` to `G4` belong to this
section. The raw output is in `measure/gz27c/logs/gz27d-*`.

**The device was lost again on the GPU check.** The cause of F3 is
narrowed, and part of it is fixed, but the part that remains still runs
past the host's limit. By the card's rule nothing more ran on the GPU, so
the `image_sparse_residency.2d` baseline is not run.

### What this part built

- **`run.sh lavapipe <list> [from n]`** (`measure/gz27c/run.sh`): the
  baseline test in the container on lavapipe, through `render_device =
  "software"` in `gs3_machine` (`s1_apple.rs`), with no host GPU and no
  lock. `GZ27C_VALIDATE=1` adds the Khronos validation layer with
  GPU-assisted checks, and `GZ27C_LOG` sets vmlab-hv's log filter on
  either side. The baseline test now also keeps vmlab-hv's lines that name
  `amdgpu` or `radv`, so it keeps RADV's own reason for a lost device.
- **A trace at debug level** (`vulkan_kernels.rs`): each launch with its
  SPIR-V size, grid and thread groups, and each submission with its host
  time.
- **A launch of many groups runs in parts** (`cdm.rs`: `part`,
  `next_part`, `FIRST_PART_GROUPS`, `PART_TARGET_NS`; `vulkan_kernels.rs`).
  A launch of more than 1,024 groups is split into boxes of whole planes,
  whole rows or runs of a row. Each box is recorded with
  `vkCmdDispatchBase` and runs as a submission of its own. The first part
  has 1,024 groups. Each later part has as many groups as 250 ms holds at
  the rate of the part before it, at most eight times that part. Kernel
  pipelines are made with `DISPATCH_BASE`. Tests:
  `the_16_mib_copy_of_non_resident_buffer_copy_src_runs_in_parts_below_the_host_limit`,
  `the_parts_of_a_grid_are_planes_rows_or_runs_and_cover_it_once` and
  `the_next_part_follows_the_rate_of_the_last` (`cdm_tests.rs`), and on a
  device
  `a_launch_of_many_groups_runs_in_parts_that_each_start_at_their_own_group`
  (`render_tests.rs`).

### The trace on lavapipe

- `buffer.ssbo` cases 25 to 30 (the six `copy_src` cases) at `2a37618fc`:
  all pass, and vmlab-hv reports no complaint.
- The same cases at `8b7e1bdcd` with validation and GPU-assisted checks
  (`gz27d-lavapipe-validation.txt`): no address outside a buffer, no
  missing binding and no hang. The layer reports two other things: the
  8 GiB import of guest RAM exceeds lavapipe's `maxMemoryAllocationSize`
  of 2 GiB, and the translator declares `Int16` while the device does not
  enable `shaderInt16`. Neither of these can stop a queue.
- Cases 26 and 27 at `be1da7f9a` with the trace: the copy of the 16 MiB
  case is Mesa's `libagx_copy_uint4`, `agx_1d(size / 16)`
  (`hk_cmd_copy`). That is one launch, global `[1048576, 1, 1]`, local
  `[32, 1, 1]`, 32,768 groups. A one-thread launch (global `[1, 1, 1]`,
  7,167 SPIR-V words) is recorded before it in the same job.
- Cases 25 to 49 at `203885598`, with the parts: all 25 give a result. 20
  pass and the five `strict_copy_dest` cases fail (F2). In the 16 MiB
  `copy_src` cases the copy runs in parts of 1,024, 8,192 and 23,552
  groups. The submission that holds the one-thread launch and the first
  part takes 79 ms. The 8,192-group part takes 0.2 ms to 0.3 ms
  (`gz27d-lavapipe-buffer-ssbo.txt`).
- The `apple::agx` unit tests on lavapipe at `203885598`: 306 passed, 0
  failed.

### The check on RADV

At `203885598`, cases 26 and 27 (`copy_src_alloc_none_16777216`, then
`copy_src_alloc_none_65536`), one machine, one run under the lock
(`gz27d-radv-cases-26-27.txt`):

```
apple/agx: the launch at 0x2ffcf30000: 3335 SPIR-V words, global [1048576, 1, 1], local [32, 1, 1], 32768 thread groups
apple/agx: a submission of 2 dispatches took 2402182 us on the host
radv/amdgpu: The CS has been cancelled because the context is lost. This context is guilty of a hard recovery.
apple/agx: the host lost the Vulkan device: vkQueueSubmit: ...; the next job opens it again
```

Both cases still pass. The device was lost in the 16 MiB case itself, at
the submission of the second part. The renderer opened a new device for
the 64 KiB case, whose first submission (the one-thread launch and 128
groups) took 388 ms.

### Findings

- **G1. The cause of F3: one submission runs longer than amdgpu allows.**
  amdgpu on helios resets a queue after a `lockup_timeout` of 2,000 ms
  (GZ8c's B4). The context of that submission is then guilty, and RADV
  fails the next submission with `VK_ERROR_DEVICE_LOST`. RADV says so in
  the words above. In #1840's run, the job before each loss took 2.04 s
  and 2.02 s on the host. The model sends no address outside its buffers
  and no endless loop (lavapipe, GPU-assisted validation). F3 is time
  alone.
- **G2. The long part is the one-thread launch, not the copy.** On RADV
  the submission that holds the one-thread launch and only 1,024 of the
  copy's groups took 2.40 s, more than the whole job of #1840 (2.04 s).
  On lavapipe the same submission took 79 ms in the 16 MiB case and under
  0.6 ms in the 64 KiB case, while 8,192 groups of the copy took 0.3 ms.
  So the one thread's work grows with the size of the buffer: one thread
  walks it. Every memory access of a translated kernel reads two levels of
  the address table before it reads the word (GD4), one after the other.
  A single thread therefore waits on three dependent reads of system
  memory per word on the iGPU. Which program this launch is (Mesa's or
  dEQP's) is not known. The parts of G3 cannot split it: it is one group.
- **G3. The split of a launch into parts holds, and does not fix F3.** It
  bounds the host time of a launch of many groups, which a large guest
  copy, fill or clear is. It is kept, with its tests. A launch of few
  groups that runs long, such as G2's, still reaches the host as one
  submission.
- **G4. What the host can still be given.** Any guest kernel whose groups
  run longer than 2 s in total on the host loses the device. GZ8c already
  noted this for an endless loop. G2 shows that a finite loop of one
  thread can do it too.

### What is left

- G2: name the one-thread launch (its program, which the trace can dump)
  and make one thread's accesses cheaper on the host. For example, the
  translated kernel could keep the device address of the last page it
  translated and skip the table when the next access is in the same page.
  Then run cases 26 and 27, and 48 and 49, once on `renderD129`.
- The `image_sparse_residency.2d` baseline (189 cases), after G2. Run it
  with `run.sh baseline sparse_resources.image_sparse_residency.2d [from
  count]`, in runs of at most 30 minutes. `run.sh lavapipe` with the same
  arguments runs it on lavapipe with no lock.
- F2 and F5 as #1840 left them.

## GZ27e: the loop of one thread bounded, and the `image_sparse_residency.2d` baseline (card #1882, round 2)

Measured on helios on 2026-12-09 in `/home/vmlab/src/stc/b1882`, at
`14cddf4e0`, in the same way as GZ27d: lavapipe in a throwaway
`archlinux:latest` container (MD15), then RADV `renderD129` under `flock
win3d-gpu-AMD1.lock`, every run shorter than 2 minutes. The CTS source of
the image (`067e883`) was read for facts, nothing of it copied. No Apple
file is in the repo or in CI (C2). The codes go on from G4. The output is
in `measure/gz27c/logs/gz27e-*`.

**No device was lost.** The four cases that lost or nearly lost the device
ran once on RADV with no `radv/amdgpu` line. The longest submission took
513 ms, against 2.40 s before.

### G5. The one-thread launch is dEQP's

The launch of G2 (global `[1, 1, 1]`, local `[1, 1, 1]`) is the program of
`commonPrograms` in `vktSparseResourcesBufferSparseResidency.cpp`, which
`BufferSparseResidencyNonResidentCase::initPrograms` takes for every
`copy_src` case. The program is `for (int i = 0; i < bufferSize / 4; ++i)
sb_out.result[i] = sb_in.data[i];`. It copies the input buffer into the
sparse buffer with one invocation (`vkCmdDispatch(1, 1, 1)`). At 16 MiB it
makes 4,194,304 passes, each a load and a store through the address table.
None of Mesa's own one-thread launches (`agx_1d(1)` in `hk_cmd_*.c`) loops
over a buffer.

### What this part built

- **Each access in a loop keeps its page** (`vertex.rs`,
  `device_address`). Inside a loop, each load, store, atomic and sample
  keeps the 16K page that it found last, in two `Private` variables of its
  own (`Module::variable_init`), and reads the two levels of the table
  again only when it reaches another page. A page that does not map is kept
  as 0. dEQP's copy then walks the table once a page per buffer. The table
  does not change within a submission. A store and a load in the same pass
  have a variable each, so they do not evict each other. The executor reads
  a variable's initializer (`exec.rs`).
- **A budget of steps for each thread** (`kernel.rs`, `count_steps`;
  `flow.rs`, `steps`). At the end of each pass through a loop, a thread of
  a kernel adds the pass's steps to its count: one for each instruction,
  and `MEMORY_STEPS` (32) for each load, store, atomic or sample. The
  count includes the loops it holds, and each of those loops counts its
  own passes. When the count passes the budget in the push constants
  (`PUSH_BUDGET`, `KERNEL_PUSH_BYTES` now 56), the thread sets `r0l` to
  `0x4000` and clears its flag. It then leaves every loop and writes
  nothing more. It also sets the word at `PUSH_STATUS`, which no thread
  writes when the address is 0.
- **The refusal by name, and the budget from the rate**
  (`vulkan_kernels.rs`, `steps_checked`; `cdm.rs`, `next_budget`). After
  each submission the renderer reads the status word. When it is set, the
  renderer refuses the job: "a thread of the launch at ... ran past its N
  steps of one submission (#1882)". The guest sees a channel error. The
  budget starts at `MAX_THREAD_STEPS` (2^25 steps). After a refusal it is
  set to what `SUBMISSION_BOUND_NS` (100 ms) holds at the rate of that
  submission, never above the maximum. A submission without a refusal leaves
  the budget unchanged.
- Tests:
  `the_one_thread_loop_of_non_resident_buffer_copy_src_stops_at_its_budget_of_steps`
  (`vmlab-hv-agx/tests/cs.rs`) runs the corpus's `loop` kernel on the
  executor. With no step allowed, every thread stops at the end of its
  first pass, writes nothing and sets the status word. With an unbounded
  budget it computes what its GLSL computes.
  `the_budget_of_a_thread_in_non_resident_buffer_copy_src_follows_the_rate_of_a_refusal`
  (`cdm_tests.rs`) checks the rate. Every kernel of the `cs` and `sg`
  corpora now runs with a page kept in its loops and passes `spirv-val`.

### Measurements

- **The check of the translator on helios at `d5ff48956`:** `cargo test -p
  vmlab-hv-agx --lib --test cs`, 83 and 3 passed, 0 failed. The `apple::agx`
  tests on lavapipe at `1e3ddc030`: 307 passed, 0 failed.
- **Lavapipe at `1e3ddc030`, where the budget could still grow:** a fast
  refusal grew the budget eight times, to 536,870,912 steps. At that budget
  the whole 16 MiB loop ran in 106 ms (case 45) and 110 ms (case 48), past
  the leader's 100 ms gate. A pass takes about 26 ns and 73 steps there.
  This is why the budget now has a fixed maximum.
- **Lavapipe at `14cddf4e0`, cases 25 to 49 in one run**
  (`gz27e-lavapipe-cases-25-49.txt`): every submission of cases 26, 27,
  48 and 49 is under 100 ms: 12.0 ms, 0.65 ms, 11.5 ms and 0.58 ms. The
  thread of each 16 MiB `copy_src` case (26, 29, 45, 48) is refused at
  33,554,432 steps. The first submission of the run, in case 25, took
  196 ms for 256 passes. That is the cost of a first submission on lavapipe:
  case 26 took 217 ms when it was first. Result: 17 Pass and 8 Fail, which
  are the five `strict_copy_dest` failures of F2 and three refusals.
  Case 26 still passes, because its sparse buffer has nothing resident.
- **RADV `renderD129` at `14cddf4e0`, one run of cases 26 and 27 and one
  of 48 and 49** (`gz27e-radv-cases-26-27-48-49.txt`): no device lost.
  26: refused, 467 ms, Pass. 27: 6.5 ms, Pass. 48: refused, 513 ms, Fail.
  49: 6.5 ms, Pass. Each refused submission was the first on its device,
  and earlier first submissions there took 388 ms for 16,384 passes (GZ27d).
  So most of the 467 ms is not the loop. The budget fell to about 7 million
  steps after each refusal.

### The `image_sparse_residency.2d` baseline

All 189 cases ran on RADV `renderD129` at `14cddf4e0`, in four runs of 1
to 93 s (cases 0, 1 to 60, 61 to 100 and 101 to 188). No device was lost
(`gz27e-image-2d.txt`). The case is the format and then the size.

| Result | Cases | Formats |
| --- | --- | --- |
| NotSupported | 87 | 56 of the 24 multiplane formats ("does not support sparse operations": 4:2:0 and 4:2:2 at two sizes, 4:4:4 at three), 28 of the eight packed 4:2:2 formats (two sizes each), `r10x6g10x6b10x6a10x6_unorm_4pack16`, `r12x4g12x4b12x4a12x4_unorm_4pack16`, `r64i` and `r64ui` (three sizes each, "no storage images"), and 3 of `a8_unorm` ("no writes without a format") |
| Fail | 102 | `r8`, `rg8` and `rgba8` in `unorm`, `snorm`, `ui` and `i`, the same at 16 bits, `r32`, `rg32` and `rgba32` in `ui` and `i`, `r10x6_unorm_pack16`, `r10x6g10x6_unorm_2pack16`, `r12x4_unorm_pack16`, `r12x4g12x4_unorm_2pack16`: 34 formats, at each of 1024x128, 11x137 and 512x256 |
| Pass | 0 | |

- **G6. Every Fail is one refusal.** In each failing case the renderer
  refuses a compute job with "the kernel of the launch at ...: no texture
  word names state slot 0": the kernel reads texture state slot 0, and no
  texture word of its launch names that slot, which the model refuses by
  name (GD8). Which program the kernel is (Mesa's or dEQP's) was not
  traced. It is for a later card.
- **G7. The 16 MiB `copy_src` cases are refused, not run.** Four
  `buffer.ssbo` cases need about 300 million steps from one thread, and
  the maximum budget is 2^25. Three of them now fail by name on lavapipe,
  and the fourth passes only because its buffer is empty. Allowing them
  would mean a submission of about a second on RADV, which the leader's
  bound excludes. The four cases, under
  `dEQP-VK.sparse_resources.buffer.ssbo.sparse_residency.`, are listed in
  GZ27f (N2), so that a baseline reads their result as a refusal.
- **G8. What remains possible.** A thread now runs at most 2^25 steps in
  one submission. A step that walks the table cold costs about 9 ns on
  RADV (G2), so one such thread stops within about 300 ms. A launch of
  many threads that each loop up to their budget is split into parts by
  groups (G3), but the first part of 1,024 groups is sized before any rate
  is known. Fragment and vertex shaders count no steps.

### What is left

- G6: the texture state slot of the kernel of the sparse image check.
- F2 and F5 as #1840 left them.
- G8: a bound on the steps of fragment and vertex shaders, and a first
  part sized from the budget.

## GZ27f: the host-time bound for draws, and a budget that recovers (card #1889)

Written on 2026-12-09 from the tree of `next` after #1882. The reviewer
notes of #1882 are N1 to N3. The codes go on from G8. No Apple file is in
the repo or in CI (C2). Mesa and the CTS were not read for this part.

### N2. The cases that are refused by name

Since GZ27e, four cases of
`dEQP-VK.sparse_resources.buffer.ssbo.sparse_residency.` are refused by
name: the job of their one-thread copy loop (G5) fails with "a thread of
the launch at ... ran past its N steps of one submission (#1882)", and
the guest sees a channel error. dEQP then reports the case's own result,
which is not the result of the copy. A baseline must read these four as
refusals, not as passes or failures of the model.

| Case | Index in `buffer.ssbo` runs 25 to 49 | dEQP's result on lavapipe at `14cddf4e0` |
| --- | --- | --- |
| `non_resident_buffer_copy_src_alloc_none_16777216` | 26 | Pass (its sparse buffer has nothing resident, so nothing is compared) |
| `non_resident_buffer_copy_src_alloc_partial_16777216` | 29 | Fail |
| `non_resident_buffer_strict_copy_src_alloc_none_16777216` | 45 | Fail |
| `non_resident_buffer_strict_copy_src_alloc_partial_16777216` | 48 | Fail |

The same cases at 1,024 and 65,536 bytes run and are not refused
(`measure/gz27c/logs/gz27e-lavapipe-cases-25-49.txt`). The table
`measure/gz27c/table-buffer-ssbo.md` is #1840's baseline, from before the
refusal: its results for these four cases do not hold after GZ27e.

### What this part built

- **G9. Vertex and fragment shaders of a draw count their steps**
  (`translate/kernel.rs`, `count_steps`; `translate/flow.rs`, `has_loop`;
  `Bindings::count_steps`). A draw's shader with a loop counts the steps
  of each pass as a kernel's thread does (#1882), against a budget in its
  push constants. Its push constants are then `STEPS_PUSH_BYTES` (48): the
  address table and the zero bytes, the two words of a computed texture
  (unread by a module without one), the budget at `PUSH_DRAW_BUDGET` (32)
  and the address of the status word at `PUSH_DRAW_STATUS` (40). A thread
  past its budget leaves every loop, writes nothing more and sets the
  status word. A background or end-of-tile program does not count, and a
  draw's shader without a loop keeps the push constants it had.
- **G10. The refusal of a draw by name** (`vulkan.rs`,
  `render_steps_checked`). After the render's submission the renderer
  reads the status word. When it is set, the job is refused: "a thread of
  draw N ran past its S steps of one submission (#1889)". As for a kernel,
  the bound acts on the GPU inside the submission and the refusal comes
  after the wait. A draw cannot be checked before it is submitted, because
  the steps a loop takes depend on the data. A device without
  `vertexPipelineStoresAndAtomics` or `fragmentStoresAndAtomics` cannot
  write the status word from that stage. A draw with a loop in that stage
  is then refused by name before it is submitted. `fragmentStoresAndAtomics`
  is now enabled whenever the device has it, not only with the features of
  a computed texture. Lavapipe and RADV have both features.
- **G11. The budget of a render** (`cdm.rs`, `MAX_RENDER_STEPS`,
  `render_thread_budget`; `draw.rs`, `Plan::counted_invocations`). A draw
  cannot be split into parts as a launch is, and its threads run side by
  side. So the budget is for all the threads of the render: 2^32 steps at
  first, shared equally among the invocations of the counting shaders. A
  vertex shader has its vertices times its instances, and a fragment
  shader has the pixels of the render area times its layers. Each thread
  gets at most 2^25 steps (`MAX_THREAD_STEPS`) and at least one. A
  full-screen draw at 1920x1080 gives each pixel 2,071 steps. The estimate
  does not count overdraw. A fragment shader runs once a pixel for each
  primitive that covers it, so a draw of many layers of primitives can
  take more steps than the estimate. The rate of a refusal then sizes the
  next budget.
- **G12. N1: the budget recovers** (`cdm.rs`, `next_budget`). The rule is
  now the same for a kernel thread's budget and a render's budget, each
  with its own most:
  - A refused submission sets the budget to what `SUBMISSION_BOUND_NS`
    (100 ms) holds at its rate, as before.
  - A submission with no refusal in at most half the bound doubles the
    budget, up to the most. After the 513 ms refusal of case 48 on RADV
    (GZ27e), the budget fell to 6,540,824 steps. Three fast submissions
    after it bring it back to 2^25.
  - The first submission of a device does not size the budget, refused or
    not (`Gpu::submitted`). In GZ27e, most of the 467 ms and 513 ms of the
    refused first submissions on RADV was the device's start-up.
  - A submission with no refusal that took longer than half the bound
    leaves the budget.
- **G13. The first part of a split launch from a safe start** (`cdm.rs`,
  `FIRST_PART_THREADS`, `first_part`). The first part of a launch holds
  2,048 threads, at least one group. Before, it held 1,024 groups. That
  is no more threads than a GPU runs at one time, so the part takes about
  the time of one thread, which the budget of its steps bounds. The later
  parts follow `next_part` as before. The 16 MiB copy of G2 (32,768
  groups of 32 threads) now starts with 64 groups, then 512, then parts of
  4,015 at RADV's rate of #1840, 11 parts in all.
- Tests: `a_vertex_shader_of_a_draw_stops_its_loop_at_its_budget_of_steps`,
  `a_fragment_shader_of_a_draw_stops_its_loop_at_its_budget_of_steps` and
  `only_a_draw_shader_with_a_loop_counts_its_steps`
  (`translate/kernel_tests.rs`) run the 101-pass loop of dEQP-GLES2's
  `for_constant_iterations.101_iterations_fragment` on the executor, as a
  vertex and as a fragment shader, and check each module with `spirv-val`
  where the tool is installed. With a budget of every step the vertex
  shader stores 101 and sets no status word. With one step less, or none,
  it stores nothing and sets the status word.
  `the_budget_grows_back_after_fast_submissions`,
  `the_first_submission_of_a_device_does_not_size_the_budget`,
  `a_thread_of_a_draw_takes_its_share_of_the_budget_of_the_render` and
  `the_first_part_of_a_launch_is_sized_from_a_safe_start`
  (`cdm_tests.rs`) check the rules of G11 to G13.
- `a_draw_whose_fragment_shader_loops_past_its_budget_is_refused_by_name`
  (`render_tests.rs`) puts that loop ahead of Mesa's fragment shader of
  the uniform colour in the triangle scene. On a device the triangle is
  drawn in its colour under the first budget. Under a budget of 500 steps
  a pixel the job is refused by name.

### Measurements

- **The translator on helios** at `12c71dad6`: `cargo test -p
  vmlab-hv-agx --lib draw`, 5 passed, 0 failed. `spirv-val` (SPIRV-Tools
  v2026.4) accepted the vertex and the fragment module.
- **The `apple::agx` tests on lavapipe** at `46143772d`, in a throwaway
  `archlinux:latest` container (MD15: `vulkan-swrast 1:26.3.1-3`,
  `vulkan-icd-loader 1.4.363.0-1`), work folder
  `/home/vmlab/src/stc/b1889`: 321 passed, 0 failed, the looping draw's
  test among them.
- **No RADV check ran.** The card allows one only when every submission
  there is under 100 ms, and this run measured no submission times: the
  test binary logs nothing at debug level. No host GPU was used.

### The review of #1889

- F1: a draw whose shader samples a texture at a computed offset and also
  loops takes 48 bytes of push constants, and the renderer first told a
  computed draw by its 32 bytes. Such a draw then got no probe buffer and
  no table of keys, and a host without the computed features did not
  refuse it. The renderer now tells a computed draw by its shaders
  (`Plan::computed`). Test:
  `a_draw_with_a_computed_texture_and_a_loop_is_still_a_computed_draw`
  (`probe_set_tests.rs`).
- N3: the share of a render's budget shrinks as the render area grows,
  about 517 steps a pixel at 4K. It counts steps, not time, so a long but
  fast fragment loop can be refused. A later card checks it against RADV
  timings.

### What is left

- G11: overdraw is not in the estimate of a render's invocations. A draw
  of many layers of primitives whose fragment shader loops up to its share
  is bounded only by the rate of its refusal.
- A RADV check of the looping draw's test and of cases 26, 27, 48 and 49,
  with the submission times traced, under the lock.
- G6, F2 and F5 as GZ27e left them.

## GZ27g: the state slots of a kernel's images, and F2 and F5 (card #1890)

Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1890`, the
assets of `measure/gz27c/run.sh` built again there, at `cf12518ee`:
lavapipe in a throwaway `archlinux:latest` container (MD15), then RADV
`renderD129` under `flock win3d-gpu-AMD1.lock`, each run shorter than
3 minutes. Mesa `mesa-26.3.1` (`fec8830e`) was read for facts under D3
(`hk_image_view.c`, `hk_queue.c`, `hk_buffer.c`, `hk_descriptor_set.c`,
`hk_cmd_meta.c`, `src/asahi/ci/asahi-agx2-fails.txt`), and the CTS at
`067e883` (`vktSparseResourcesImageSparseResidency.cpp`,
`vktSparseResourcesBufferSparseResidency.cpp`). Nothing of either was
copied. No Apple file is in the repo or in CI (C2). The codes are `H1` to
`H5`. The output is in `measure/gz27c/logs/gz27g-*`.
The card's commits name this part GZ27f. #1889 merged its own GZ27f
first, so this part is GZ27g here. Its measurements are from before
#1889: G12 and G13 of GZ27f change the budget of a kernel's steps and the
first part of a launch, so H5 holds at `cf12518ee` and was not run again
after them.

**The `image_sparse_residency.2d` baseline passes: 102 Pass, 87
NotSupported, 0 Fail on RADV**, against 0 Pass and 102 Fail in GZ27e. No
device was lost, and vmlab-hv logged no refusal.

### What this part built

- **A kernel's images from the state stores of its preamble**
  (`compute.rs`, `descriptor`). The descriptor of the slot that an `imgw`
  writes or an `smpi ... rw` loads is now read where
  `draw::slot_descriptors` finds it: a state store of the preamble, else a
  USC texture word. A slot that neither names is refused by name ("no
  texture word and no state store names state slot N").
- **The level of an image load in a uniform** (`translate/image.rs`,
  `Interface::zero_levels`; `background::zero_levels`). The translator
  takes the level of an image load from a uniform half that no
  instruction writes, and lists the half. The renderer reads the uniforms
  before the module runs and refuses any level but 0 by name, in a kernel
  and in a draw.
- **A kernel samples a texture in sparse mode** (`vulkan_kernels.rs`,
  `texture`; `compute.rs`). The host copy is assembled from the page table
  as a draw's is (GZ27): each enabled page by its own address, every other
  page zero. The residency block of each texture sampled in the sparse
  form follows the uniforms (`draw::append_residency`, GZ27b). The refusal
  "samples the sparse texture ..., which a kernel does not yet" is gone. A
  sparse image that a kernel loads by `smpi ... rw` is such a fetch, not a
  storage image. The kernel writes no image of it, because a PBE
  descriptor in sparse mode stays refused.
- **Two storage kernels in the Vulkan kernel corpus**
  (`hv/scripts/agx-oracle/vk_kernel.c`, `vkc/kload_image.comp`,
  `vkc/ksparse_load.comp`, `tests/corpus/vk_kernel.jsonl`). The oracle's
  set layout gains two storage images after the others, and the device
  turns on sparse residency where it has it (the drm-shim does). The eight
  programs that were in the corpus came out byte for byte the same.
- Tests: `a_kernel_loads_and_stores_the_storage_images_its_state_stores_name`
  (`cdm_tests.rs`) runs both corpus kernels as launches: the loaded image
  at slot 0 and the stored one at slot 1, the level in `u6l` checked, the
  sparse load a sampled texture with its residency block, and a slot that
  nobody names refused. `kernels_that_sample_bind_by_descriptor_and_translate`
  (`vk_kernel.rs`) checks the disassembly and the two state stores of each.

### Findings

- **H1. The cause of G6.** Mesa's Vulkan driver binds no USC texture word
  for a storage image. Its preamble copies the descriptor from the set
  into a state slot (`load ts0, du2, 8512` and `load ts1, du2, 8584` in
  `kload_image`), as it does for a sampled texture (GZ23). The renderer
  read the slots of `imgw` and `smpi ... rw` from the texture words only.
  The kernel of the refusal was not dumped. dEQP's kernel of this test
  stores into the sparse image at binding 0, which is slot 0 by the form
  above.
- **H2. What stood behind G6.** In this test, the driver's read-back
  kernel (`vkCmdCopyImageToBuffer`, `hk_cmd_meta.c`) samples the sparse
  image, which a kernel did not do before. For a kernel that loads a
  storage image (`kload_image` of the oracle) the level of the load is
  `u6l`, which the word list fills with 0. Both
  are taken now (the level of a load in a uniform, and a kernel that
  samples a texture in sparse mode, above).
- **H3. A store into a sparse image needs nothing sparse.** Mesa's PBE
  descriptor of a sparse image names the image's own address and never
  the sparse mode (`pack_pbe` in `hk_image_view.c`). Only the texture
  descriptor names the page table (`AGX_IMAGE_MODE_SPARSE`). The GPU page
  tables map each unbound range to the shared scratch page, readable and
  writable (`hk_queue.c`). So the kernel's store goes through the UAT as
  any other store, and the read-back reads the page table, where an
  unbound page reads as zero. That is what `residencyNonResidentStrict`
  asks for.
- **H4 (F2). Mesa fails the five `strict_copy_dest` cases on the
  hardware too.** Its CI list `asahi-agx2-fails.txt` names all five, and
  `read_write.sparse_residency_non_resident_strict` (F4). It names no
  `image_sparse_residency.2d` case. The facts give the cause. An unbound
  range is mapped twice: the RW address to the scratch page, whose bytes
  are `0xCA`, and its read-only shadow (`addr + sparse_ro_offset`) to the
  zero page. A copy reads its source through the shadow
  (`hk_buffer_address_ro`), so a copy from a sparse buffer reads zero.
  But a storage buffer descriptor holds the RW address
  (`hk_descriptor_set.c` asks for the shadow only for a uniform buffer).
  So the verification shader of `strict_copy_dest` reads the scratch page
  that the copy wrote, which is not zero. The model does what the mappings
  say. F2 needs no change in the model.
- **H5 (F5). No job runs past the 2 s timeout now.** `buffer.ssbo` on
  RADV, one run of 83 s: no `Timeout` halt and no device lost. Of the
  five cases of F5, `copy_src_alloc_none_16777216` passes. The other four
  (`sparse_residency.buffer_size_2_24`, `copy_src_alloc_partial_16777216`,
  `strict_copy_src_alloc_none_16777216` and
  `strict_copy_src_alloc_partial_16777216`) are refused by name at the step
  budget of GZ27e (G7). GZ27c passed three of them in jobs of more than
  2 s, which lost the device in F3.

### The `image_sparse_residency.2d` baseline

All 189 cases in one run of 173 s on RADV `renderD129` at `cf12518ee`
(`gz27g-radv-image-2d.txt`). Lavapipe at the same commit gives the same
counts in 150 s (`gz27g-lavapipe-image-2d.txt`).

| Result | Cases | Formats |
| --- | --- | --- |
| Pass | 102 | the 34 formats that failed in GZ27e, each at 1024x128, 11x137 and 512x256 |
| NotSupported | 87 | the same 87 cases as GZ27e, with the same messages |
| Fail | 0 | |

### The `buffer.ssbo` baseline

All 69 cases in one run of 83 s on RADV at `cf12518ee`
(`gz27g-radv-buffer-ssbo.txt`).

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| device_group_sparse_residency | 6 | 0 | 0 | 6 |
| read_write | 1 | 0 | 1 | 0 |
| sparse_binding_aliased | 6 | 6 | 0 | 0 |
| sparse_residency | 50 | 41 | 9 | 0 |
| **all** | 69 | 47 | 10 | 12 |

The ten failures are F4 (one), the five `strict_copy_dest` cases (H4) and
the four refusals of H5. Against GZ27c's 49 passes,
`copy_src_alloc_partial_65536` now passes (F3 is gone), and three of the
16 MiB cases fail by name instead of passing after a job of more than 2 s.

### What is left

- H5 and G7: the four 16 MiB `copy_src` cases need a thread whose loop
  goes on in the next submission, its registers kept in memory, so that
  each submission stays under `SUBMISSION_BOUND_NS`.
- F4: a store from a fragment shader. Mesa's CI also fails that case on
  the hardware.
- G8 as GZ27f left it.

### Recipe

As in GZ27c, with `GZ27C_DIR` naming the work folder:

```sh
GZ27C_DIR=/home/vmlab/src/stc/b1890 hv/docs/plans/phase-asahi/measure/gz27c/run.sh lavapipe sparse_resources.image_sparse_residency.2d
GZ27C_DIR=/home/vmlab/src/stc/b1890 hv/docs/plans/phase-asahi/measure/gz27c/run.sh baseline sparse_resources.image_sparse_residency.2d
GZ27C_DIR=/home/vmlab/src/stc/b1890 hv/docs/plans/phase-asahi/measure/gz27c/run.sh baseline sparse_resources.buffer.ssbo
hv/scripts/agx-vk-kernel-oracle.sh <work> hv/crates/vmlab-hv-agx/tests/corpus/vk_kernel.jsonl
```

## GZ27h: the steps of a render counted once, and the RADV check (card #1908)

Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1908`, the
assets of `measure/gz27c/run.sh` copied from #1890's folder and checked
there. Lavapipe ran in a throwaway `archlinux:latest` container (MD15:
`vulkan-swrast 1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`). The GPU ran
once, on RADV `renderD129` (`vulkan-radeon 3:26.2.6-1`) under `flock
win3d-gpu-AMD1.lock`, held for 43 s after a wait of 29 min. Mesa and the
CTS were not read for this part. No Apple file is in the repo or in CI
(C2). The codes go on from G13. The output is in
`measure/gz27c/logs/gz27h-*`.

**No device was lost.** The longest submission on RADV took 612 ms,
against amdgpu's `lockup_timeout` of 2,000 ms.

### G14. Overdraw: the render's steps are counted once

The share of G11 gives each pixel of a render an equal part of its budget,
and counts a fragment shader once a pixel for each draw. A draw whose
primitives cover the same pixels many times runs its fragment shader once
for each of them, and each of those invocations could take its whole
share. The host cannot count these invocations before the render: they
depend on the geometry. So the render now counts its steps where they are
taken.

- **The count** (`translate/kernel.rs`, `render_over`,
  `RENDER_CHUNK_SHIFT`, `DRAW_STATUS_COUNT`, `DRAW_STATUS_LIMIT`). At the
  end of each pass through a loop, a thread of a vertex or fragment shader
  of a draw adds its steps to its own count, as before. When that count
  reaches a new chunk of 256 steps, the thread also adds the chunks it
  reached to one 32-bit count of the whole render, with one atomic in
  device scope, at byte 4 of the status word's buffer. When the sum passes
  the limit at byte 8, the thread stops as one past its own budget does: it
  leaves every loop, writes nothing more and sets the status word. A
  kernel's thread does not count here: a launch is split into parts (G3).
  A status address of 0 has no count either.
- **The limit** (`cdm.rs`, `render_chunk_limit`; `vulkan.rs`,
  `draw_buffers`). The host writes the render's budget in chunks, at least
  one, before the submission. The share of G11 stays as the first bound of
  each thread. The steps a thread takes past its last whole chunk are not
  counted: at most 255 steps an invocation, the cost of a short shader
  without a loop. One atomic per chunk keeps the contention low: at most
  2^24 atomics a render under the first budget.
- **The refusal by name** (`vulkan.rs`, `render_steps_checked`). When the
  render's count is past its limit, the job is refused with "the threads of
  draw N ran past the S steps of their render in one submission (#1908)".
  Otherwise the words of #1889 stay. The rate of the refusal sizes the
  next budget as before (G12): the count makes the steps of a refused
  render equal to its budget, which that rule assumes.

### G15. High resolutions let no longer render through the share

The share of a pixel falls as the render area grows: 2,071 steps at
1920x1080, 517 at 3840x2160. The steps of the whole render do not grow
with it. Each thread's share times the invocations stays within the
budget at every size where a pixel gets at least one step. Two cases went
past the budget before this card, and the count of G14 now bounds both:

- A render of more invocations than its budget has steps (for example
  16384x16384 with 64 layers, or 7680x4320 after refusals made the budget
  small) gives each thread the floor of one step. The render then took one
  step for each invocation, more than its budget.
- Overdraw (G14).

What stays unbounded is not a loop: every thread finishes the pass in which
it passes its budget, so a render takes at least one pass for each
invocation. A pass is straight-line code, as a shader without a loop is,
and its length is bounded by the size of the program.

N3 of #1889 stays: the bound counts steps, not time, so a long but fast
loop at a high resolution can be refused, and the rate of the refusal
then sizes the next budget.

### Tests

- `overdraw_of_a_looping_fragment_shader_stops_at_the_steps_of_the_render`
  (`translate/kernel_tests.rs`) runs the loop of 101 passes (909 steps,
  three chunks) as a fragment shader on the executor, as invocations that
  share one status buffer, under a thread budget with no bound. Under a
  limit of ten chunks the first three invocations run whole. The fourth
  stops at the end of the pass that reaches the eleventh chunk and sets the
  status word, and so does the fifth. Under a limit of 15 chunks five
  invocations run whole. `spirv-val` accepts the module.
- `a_draw_without_a_status_word_counts_no_render_steps` (same file).
- `a_render_at_a_high_resolution_takes_no_more_steps_than_its_budget`
  (`cdm_tests.rs`) checks G15 at six sizes from 1920x1080 to 16384x16384
  with 64 layers, under three budgets, and the limit in chunks.
- `overdraw_of_a_looping_draw_is_refused_by_the_steps_of_its_render`
  (`render_tests.rs`) draws the looping triangle of #1889 on a device
  under a render budget of 1,000 steps a pixel, which no thread's share
  stops. One layer in one draw is drawn in its colour. Sixteen layers over
  the same pixels in one draw are refused by the render's count.
- The looping tests print the host time of each job. They assert no time.

### Measurements

- **The translator on helios** at `3f114f245`: `cargo test -p
  vmlab-hv-agx --lib -- draw`, 7 passed, 0 failed, with `spirv-val`
  installed.
- **The `apple::agx` tests on lavapipe** at `ed773262e`: 330 passed, 0
  failed (`gz27h-lavapipe-agx-tests.txt`). The looping draw's jobs took
  30.7 ms and 2.9 ms (refused). The overdraw test's jobs took 10.5 ms (one
  layer) and 13.8 ms (sixteen layers, refused). These are whole jobs, so
  each render submission in them is shorter.
- **`buffer.ssbo` cases 25 to 49 on lavapipe** at `ba3c51d1c`, one run,
  vmlab-hv at `warn,vmlab_hv_devices::apple::agx=debug`
  (`gz27h-lavapipe-cases-25-49.txt`): 53 submissions. The first of the run,
  in case 25, took 172 ms for 256 passes. It holds the device's start-up,
  as in GZ27e (196 ms). Every other submission took at most 22.5 ms. The
  four 16 MiB `copy_src` cases of N2 are refused by name, as in GZ27e, at
  11.3 ms to 11.7 ms. Results as in GZ27e: 17 Pass, 8 Fail.
  The card asked for every submission under 100 ms before the RADV check.
  This run counts the start-up submission as start-up, as GZ27e did; the
  check went ahead on that reading.
- **RADV `renderD129`**, one check under the lock
  (`gz27h-radv-cases-26-27-48-49.txt`), with no `radv/amdgpu` line and no
  lost device:

  | Case or test | Longest submission or job | Result |
  | --- | --- | --- |
  | 26 `copy_src_alloc_none_16777216` | 612 ms, refused at 2^25 steps, the device's first | Pass |
  | 27 `copy_src_alloc_none_65536` | 7.1 ms | Pass |
  | 48 `strict_copy_src_alloc_partial_16777216` | 491 ms, refused at 2^25 steps, the device's first | Fail |
  | 49 `strict_copy_src_alloc_partial_65536` | 7.1 ms | Pass |
  | the looping draw (#1889) | job 13.4 ms, refused job 2.4 ms | ok |
  | overdraw (G14) | job 14.1 ms, sixteen layers refused 3.7 ms | ok |

  The longest submission, 612 ms, is 31 % of amdgpu's 2,000 ms. GZ27e
  measured 467 ms and 513 ms for the same two refused first submissions.
  Each holds the device's start-up and one thread's loop up to the most
  budget, 2^25 steps (G8: about 300 ms when every step walks the table
  cold).

### What is left

- The first submission of a device runs a thread up to `MAX_THREAD_STEPS`
  on top of the device's start-up: 612 ms on RADV here. It is under
  amdgpu's limit, not under `SUBMISSION_BOUND_NS`.
- vmlab-hv's trace of a render's host time (`a render of N draws took ...`)
  is in place. No dEQP case of this run draws, so only the test jobs of
  the render tests measured renders.
- G6, F2 and F5 as GZ27g left them.

## GZ27i: the first submission past the host-time bound, and a render count that cannot wrap (card #1916)

Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1916`, the
assets of `measure/gz27c/run.sh` copied from #1846's folder and checked
there. Lavapipe ran in a throwaway `archlinux:latest` container (MD15:
`vulkan-swrast 1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`). The GPU ran
once, on RADV `renderD129` (`vulkan-radeon 3:26.2.6-1`) under `flock
win3d-gpu-AMD1.lock`, held for 46 s after a wait of 0 s. Mesa and the CTS
were not read for this part. No Apple file is in the repo or in CI (C2).
The codes go on from G15. The output is in `measure/gz27c/logs/gz27i-*`.

**No device was lost.** The longest job on the device took 35.3 ms, and
the longest submission 376 ms on the host, against amdgpu's
`lockup_timeout` of 2,000 ms.

### G16. The first submission: the start-up is outside the job, the job was past the bound

- **The trace** (`vulkan_kernels.rs`, `submit_and_wait`; `vulkan.rs`,
  `Gpu::timestamps`). Each submission of kernels now writes a timestamp at
  the top of its command buffer and one at its end, where the queue has
  timestamps, and the debug line gives both times: "a submission of N
  dispatches took H us on the host, D us on the device". The device's time
  is the job. The rest of the host's time is what the driver does before
  and after the job, which no lockup timer of the job counts.
- **RADV.** The refused first submission of case 26 took 376 ms on the
  host and 35.3 ms on the device, case 48's 283 ms and 35.2 ms. So
  about 340 ms and 250 ms of the first submission are start-up outside any
  GPU job. RADV compiles a kernel when its pipeline is made, before the
  submission is timed, so this is not a shader compile. The most likely
  part is the driver's first mapping of the imported guest RAM (8 GiB) for
  the GPU at the first submission that uses it. That is an assumption: the
  trace does not split the host time further.
- **The job of the first submission was past the bound.** A refused first
  submission runs one thread to its whole budget. 2^23 steps took 35 ms on
  the device, about 4.2 ns a step, so the 2^25 steps of GZ27h took about
  140 ms of its 612 ms, past `SUBMISSION_BOUND_NS`. No rate sizes the
  budget before the first submission, and the first submission's host time
  holds the start-up and cannot size it either (`next_budget`, `first`).
- **The fix** (`cdm.rs`, `MAX_THREAD_STEPS`). The most steps of a thread
  is now 2^23: about 79 ms at G2's rate of a step that walks the address
  table cold (9 ns), 35 ms at the rate measured here. The first
  submission's job is under the bound at both rates, and so is every later
  submission's, because the budget never grows past the most. A draw's
  thread has the same most (`render_thread_budget`). dEQP's copy of 16 MiB
  needs about 300 million steps and is refused as before. No case of this
  run needs more than 2^23 and fewer than 2^25 steps in one thread.
- **Lavapipe.** The first submission of the run (case 25, a 1 KiB copy)
  took 176.1 ms on the host and 176.0 ms on the device. The same job in
  later cases takes 0.8 ms. Lavapipe's start-up is in its device time,
  most likely its shader compile at the first dispatch. Lavapipe has no
  lockup timer.

### G17. The render's count of steps cannot wrap

The count of G14 was one 32-bit word. A render of 2^32 chunks or more (for
example 16384x16384 with 64 layers, 2^34 invocations of at least one chunk
each) wrapped it, and the thread whose add wrapped it, and every thread
after it, saw a sum under the limit and went on. The host's check `count >
limit` missed the overrun.

- **The carry** (`translate/kernel.rs`, `render_over`,
  `DRAW_STATUS_CARRY`). A thread whose add carries the count past
  `u32::MAX` adds one to the word at byte 12 of the status buffer, so that
  the two words are one 64-bit count, and is past. A thread that finds the
  carry set after its own add is past too. Both stop as one past the limit
  does. The count needs no 64-bit atomic.
- **The host** (`cdm.rs`, `render_count`; `vulkan.rs`,
  `render_steps_checked`) reads the two words as one count and compares it
  with the limit.

### Tests

- `a_render_count_that_would_wrap_carries_and_stops_the_render`
  (`translate/kernel_tests.rs`): a count two chunks short of 2^32 under
  the highest limit. The loop of 101 passes reaches its first chunk at
  `u32::MAX` and goes on, and its second wraps the count. The thread stops
  at the end of that pass, sets the status word and the carry. The next
  invocation stops at its first chunk on the carry. Without a count near
  the wrap the same invocation runs whole. `spirv-val` accepts the module.
- `a_render_count_with_its_carry_is_past_its_limit_after_a_wrap`
  (`cdm_tests.rs`): 2^34 chunks wrap the low word to 0, under every limit,
  and the count with its carry is past the highest.
- `the_budget_grows_back_after_fast_submissions` now starts from the most
  of 2^23: a refusal of 513 ms makes it about 1.6 million steps, and three
  fast submissions bring it back.

### Measurements

- **The `apple::agx` tests on lavapipe** at `240d97a8e`: 339 passed, 0
  failed (`gz27i-lavapipe-agx-tests.txt`). The looping draw's jobs took
  26.0 ms and 2.5 ms (refused), the overdraw test's 10.4 ms (one layer)
  and 12.7 ms (sixteen layers, refused).
- **`buffer.ssbo` cases 25 to 49 on lavapipe** at `73331720e` (the code of
  `240d97a8e` before a format change), one run, vmlab-hv at
  `warn,vmlab_hv_devices::apple::agx=debug`
  (`gz27i-lavapipe-cases-25-49.txt`): 53 submissions, 17 Pass and 8 Fail
  as in GZ27h. The first took 176.1 ms (G16). Every other took at most
  20.9 ms on the host. The four 16 MiB `copy_src` cases are refused by
  name at 2^23 steps, in 3.1 ms to 3.3 ms.
- **RADV `renderD129`**, one check under the lock at `240d97a8e`
  (`gz27i-radv-cases-26-27-48-49.txt`), with no `radv/amdgpu` line and no
  lost device:

  | Case or test | Longest submission or job, host | Device | Result |
  | --- | --- | --- | --- |
  | 26 `copy_src_alloc_none_16777216` | 376 ms, refused at 2^23 steps, the device's first | 35.3 ms | Pass |
  | 27 `copy_src_alloc_none_65536` | 7.1 ms | 5.6 ms | Pass |
  | 48 `strict_copy_src_alloc_partial_16777216` | 283 ms, refused at 2^23 steps, the device's first | 35.2 ms | Fail |
  | 49 `strict_copy_src_alloc_partial_65536` | 7.2 ms | 5.6 ms | Pass |
  | the looping draw (#1889) | job 20.0 ms, refused job 2.5 ms | | ok |
  | overdraw (G14) | job 4.3 ms, sixteen layers refused 4.0 ms | | ok |

  Results as in GZ27h. The longest job on the device, 35.3 ms, is 35 % of
  `SUBMISSION_BOUND_NS` and 1.8 % of amdgpu's 2,000 ms.

### What is left

- The budget's rate is still the host's time of a submission
  (`next_budget`). The device's time is now in the trace and could size it
  instead, and the first submission would then need no rule of its own.
- Renders are timed on the host only: the timestamps bracket submissions
  of kernels.
- N3 of the card: to-do item 9288 of #1908 is not named in this report,
  and this card's worker may not change #1908's to-do items. It is left to
  the board.
- H5, G7 and G8, and G6, F2 and F5, as GZ27h left them.

## GZ27h2: a one-thread loop that goes on in the next submission (card #1912)

The card names this part GZ27h. #1908 merged its own GZ27h first and
#1916 its GZ27i, so this part is GZ27h2 here. Measured on helios on 2026-12-10 in
`/home/vmlab/src/stc/b1912`, at `566665953`, the assets of
`measure/gz27c/run.sh` copied from #1916's folder and built again there.
Lavapipe ran in a throwaway `archlinux:latest` container (MD15:
`vulkan-swrast 1:26.3.1-3`, `vulkan-icd-loader 1.4.363.0-1`). The GPU ran
once, on RADV `renderD129` (`vulkan-radeon 3:26.2.6-1`) under `flock
win3d-gpu-AMD1.lock` and `timeout 1800`, a run of 98 s. Mesa and the CTS
were not read for this part. No Apple file is in the repo or in CI (C2).
The codes go on from G17 of GZ27i. The output is in `measure/gz27c/logs/gz27h2-*`.

**No device was lost.** No `radv` or `amdgpu` complaint was logged. The
longest submission took 357 ms, against amdgpu's `lockup_timeout` of
2,000 ms.

### G18. The two `buffer.ssbo` cases lost since GZ27c

GZ27g's 47 Pass against GZ27c's 49 is a net count. By case
(`logs/buffer-ssbo.txt` against `logs/gz27g-radv-buffer-ssbo.txt`), three
cases went from Pass to Fail and one from Fail to Pass:

| Case (under `buffer.ssbo.sparse_residency.`) | GZ27c | GZ27g | Cause |
| --- | --- | --- | --- |
| `buffer_size_2_24` | Pass | Fail | refused by name at the step budget of GZ27e (#1882) |
| `non_resident_buffer_copy_src_alloc_partial_16777216` | Pass | Fail | the same |
| `non_resident_buffer_strict_copy_src_alloc_none_16777216` | Pass | Fail | the same |
| `non_resident_buffer_strict_copy_src_alloc_partial_65536` | Fail | Pass | F3 gone: no device lost |

The three were not a fault of the model: each is a launch whose one thread
loops past 2^25 steps, which GZ27e refuses by name (G7), and which GZ27c
passed only in jobs of more than 2 s that lost the device (F3, F5). G19
takes them, so all three pass again.

### G19. A thread past its budget saves itself and goes on

- **The translation** (`translate/resume.rs`, `kernel.rs`, `flow.rs`). A
  kernel whose threads are independent (no thread group barrier, no
  exchange of GD13, no barrier of GD25) and whose main part loops gets
  three more push words: the save area of the launch (`PUSH_SAVE`) and the
  word that says a submission resumes (`PUSH_RESUME`); `KERNEL_PUSH_BYTES`
  is now 72. At the end of a pass through a loop of the main part, a thread
  past its budget that is still active writes its record: `SAVED`, the
  loop by its order in the main part, its 256 register halves and its
  uniform registers, two halves a word, at its place in the grid. It then
  sets the word at `STATUS_SAVED` of the status buffer and stops as a
  refused thread does. A thread that is inactive at the end of the pass
  leaves the loop anyway, and the loop around it saves it. A thread with no
  save area is refused as before.
- **The resumption.** In a submission with `PUSH_RESUME` set, a thread
  whose record is not `SAVED` returns at once. A saved thread clears its
  record, runs the preamble, which writes only uniform registers, and then
  runs no node of the main part that is not a loop. It enters only the
  loops that hold its loop. At the start of that loop's pass it takes its
  registers back, sets its flag and runs on with a budget of its own. The
  saved point is the end of a pass in which the thread was active, where
  `r0l` is 0, so the restored pass is the one the latch would have started.
- **What gets no save area.** A kernel with local memory or an imageblock,
  whose work group memory a later submission does not see as the group
  left it, names no record size (`Interface::resume_bytes` 0), and its
  threads are refused as before.
- **The renderer** (`vulkan_kernels.rs`, `cdm.rs`). A launch whose kernel
  names a record size gets a zeroed save area, at most `MAX_SAVE_BYTES`
  (64 MiB, GR8), else none. Each part of such a launch is submitted at
  once. While a thread of the part saved itself, the part is recorded again
  with `PUSH_RESUME` set, after a barrier, under the budget the last
  submission sized, and submitted. A saved submission sizes the next
  budget as a refused one does (G12), so each resumed submission takes
  about `SUBMISSION_BOUND_NS`. After `MAX_RESUMES` (4,096) resumed
  submissions the job is refused by name.
- Tests: `a_one_thread_loop_past_its_budget_goes_on_in_the_next_submission`
  (`vmlab-hv-agx/tests/cs.rs`) runs the corpus's `loop` kernel on the
  executor as the renderer runs it. Under a budget of no step each thread
  makes one pass a submission and thread 15 goes on over 16 submissions;
  under 20 steps, 6; with no bound, 1. Every thread computes what its GLSL
  computes, none is refused, no record is left saved, and `spirv-val`
  accepts the module. `a_loop_past_its_budget_of_steps_goes_on_in_the_next_submission`
  (`render_tests.rs`) runs the same kernel on a device under a budget of 9
  steps that does not grow (`set_step_budget`): seven submissions resume,
  and each of the 50 places holds what the loop computes.

### Measurements

- **`just ci::check`** at `566665953`: exit 0. The libtest reports count
  6,869 passed, 0 failed, 395 ignored.
- **The `apple::agx` tests on lavapipe** at `566665953`: 339 passed, 0
  failed (`gz27h2-lavapipe-agx-tests.txt`). The new device test's job took
  81 ms, with 7 resumed submissions.
- **`buffer.ssbo` on lavapipe** at `566665953`, one run of 80 s
  (`gz27h2-lavapipe-buffer-ssbo.txt`): 51 Pass, 6 Fail, 12 NotSupported. The
  five 16 MiB one-thread launches each went on in 9 more submissions, each
  at most 19 ms.
- **`buffer.ssbo` on RADV** at `566665953`, one run of 98 s under the lock
  (`gz27h2-radv-buffer-ssbo.txt`; `@S` lines: the submissions of each case,
  the longest in microseconds, and the resumed ones):

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| device_group_sparse_residency | 6 | 0 | 0 | 6 |
| read_write | 1 | 0 | 1 | 0 |
| sparse_binding_aliased | 6 | 6 | 0 | 0 |
| sparse_residency | 50 | 45 | 5 | 0 |
| **all** | 69 | 51 | 6 | 12 |

  The six failures are F4 (`read_write.sparse_residency_non_resident_strict`,
  a fragment shader's store) and the five `strict_copy_dest` cases of H4,
  which Mesa's CI also fails on the hardware. Against GZ27g's 47, the four
  16 MiB cases of N2 pass, and so does `buffer_size_2_24`, which held the
  same loop. Against GZ27c's 49 the two more passes are
  `strict_copy_src_alloc_partial_65536` (F3 gone) and
  `strict_copy_src_alloc_partial_16777216`, which GZ27c failed.

  Each of the five looping launches went on in 30 more submissions. The
  first took 356 ms: it ran at the budget that fast submissions before it
  had grown back to 2^25 steps (G12). It sized the budget to about 9.4
  million steps, and each resumed submission then took 99.6 ms to
  100.4 ms. The other long submissions are not loops: 299 ms for the
  device's first submission (its start-up), and 241 ms and 207 ms for
  parts of split launches, which aim at `PART_TARGET_NS` (250 ms).

### What is left

- The first submission of a loop runs at the budget the submissions before
  it grew, up to 2^25 steps: 356 ms on RADV here. It is under amdgpu's
  limit, not under `SUBMISSION_BOUND_NS`. #1916 (GZ27i, G16) merged before
  this part and lowered that most to 2^23 steps, about 79 ms at G2's rate.
  The measurements above were taken at `566665953`, before the merge. With
  the merge, a thread that reaches 2^23 steps saves itself where GZ27i
  refused it by name, so the 16 MiB cases GZ27i lists as refused at 2^23
  steps go on in resumed submissions. `buffer.ssbo` was not run again on
  RADV after the merge. The device tests were, at `37d2bce22`
  (`gz27h2-merge-agx-tests.txt`): `apple::agx` on lavapipe 342 passed and
  0 failed, `apple::agx::render_tests` on RADV `renderD129` under the lock
  59 passed and 0 failed, the loop test resumed in 7 submissions on both,
  and no device was lost.
- F4 and H4 as GZ27g left them. A draw's thread does not save itself: its
  render cannot be resumed in part, and it is refused by name as in GZ27f.

### Recipe

As in GZ27g, with `GZ27C_DIR=/home/vmlab/src/stc/b1912` and
`GZ27C_LOG='warn,vmlab_hv_devices::apple::agx=debug'`:

```sh
hv/docs/plans/phase-asahi/measure/gz27c/run.sh lavapipe sparse_resources.buffer.ssbo
hv/docs/plans/phase-asahi/measure/gz27c/run.sh baseline sparse_resources.buffer.ssbo
```

## GZ27j: the budget of steps sized from the device's time (card #1928)

Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1928`, at
`3e675886b`, the assets of `measure/gz27c/run.sh` copied from #1927's
folder (`m1n1`, `mesa`, `linux-gz22` and `deqp-vk.img`). Lavapipe ran in a
throwaway `archlinux:latest` container (MD15: `vulkan-swrast 1:26.3.1-3`,
`vulkan-icd-loader 1.4.363.0-1`). The GPU ran once, on RADV `renderD129`
(`vulkan-radeon 3:26.2.6-1`) under `flock win3d-gpu-AMD1.lock`, held for
108 s after a wait of 0 s. Mesa and the CTS were not read for this part.
No Apple file is in the repo or in CI (C2). The codes go on from G19 of
GZ27h2. The output is in `measure/gz27c/logs/gz27j-*`.

**No device was lost.** No `radv` or `amdgpu` line was logged. The longest
submission took 328 ms on the host and 9 us on the device (the device's
first, G21). The longest job on the device took 240 ms, a part of a split
launch (G22).

### G20. The device's time sizes the budget

- **The time of a submission** (`cdm.rs`, `SubmissionTime`, `device_ns`).
  Every submission of kernels and, new here, every render writes a
  timestamp at the top of its command buffer and one at its end
  (`vulkan.rs`, `Gpu::time_from`, `time_to`, `timed`; a pool of four
  queries, two for kernels and two for renders). The debug line of a
  render now gives both times too: "a render of N draws took H us on the
  host, D us on the device".
- **The budget** (`cdm::next_budget`). The time that sizes the next budget
  of a kernel thread's steps and of a render's steps is the device's
  (`SubmissionTime::budget_ns`), and the host's only where the queue
  writes no timestamps. The rules are as in G12, and `SUBMISSION_BOUND_NS`
  now bounds the job on the device.
- **The first submission has no rule of its own.** The `first` argument of
  `next_budget` and the `submitted` flag of the device are gone. The
  host's time of a first submission holds the driver's start-up, which is
  outside the job; the device's time of it is its job's, as every other
  submission's is.
- **F2 of #1916's review.** The ticks of the two timestamps are masked to
  the queue's `timestampValidBits` before their difference, which is taken
  modulo 2 to the power of those bits (`cdm::device_ns`).
- **F1 of #1916's review and N2 of #1912's.** The doc comment of
  `MAX_THREAD_STEPS` now says what G16 measured: 2^25 steps took about
  140 ms of the 612 ms of GZ27h's first submission, not 300 ms. It no
  longer says that dEQP's copy of 16 MiB is refused: its thread saves
  itself and goes on (G19).
- **F3 of #1916's review.** The read of the render count's carry
  (`translate/kernel.rs`, `render_over`) stays a volatile read, not an
  acquire. The carry publishes no other write: a thread that finds it set
  only stops, and reads nothing after it that the carrying thread wrote.
  The volatile read takes the word from memory at each chunk, so a carry
  one read misses is seen at the thread's next chunk. The comment at the
  read gives this reason.

### G21. The device's first submission

On RADV the first submission of the run (case 12, `read_write`, one
dispatch) took 327.7 ms on the host and 9 us on the device. All of its
host time is start-up outside the job, as G16 assumed. Its device time
does not move the budget. On lavapipe the same submission took 1,174 ms on
the host and 1,174 ms on the device (176 ms in GZ27i; this run shared the
machine with the `just ci::check` of the branch). Lavapipe counts its
start-up as device time (G16). The submission was not refused, so its
time left the budget at the most. Neither run changed the budget of a
thread's steps: no "the budget of a thread is now" line in either trace.

### G22. N2 of #1912: the first submission of a looping launch

GZ27h2 measured 356 ms on the host for the first submission of each of the
five looping launches of `buffer.ssbo` on RADV, at a budget that fast
submissions had grown back to 2^25 steps. Now the most is 2^23 steps
(#1916) and the budget is sized from the device:

| Case (under `buffer.ssbo.sparse_residency.`) | Submissions | Longest, host | Longest, device |
| --- | --- | --- | --- |
| `buffer_size_2_24` | 41 | 90.0 ms | 89.1 ms |
| `non_resident_buffer_copy_src_alloc_none_16777216` | 41 | 90.7 ms | 89.3 ms |
| `non_resident_buffer_copy_src_alloc_partial_16777216` | 41 | 90.8 ms | 89.1 ms |
| `non_resident_buffer_strict_copy_src_alloc_none_16777216` | 41 | 90.3 ms | 88.9 ms |
| `non_resident_buffer_strict_copy_src_alloc_partial_16777216` | 41 | 90.8 ms | 89.1 ms |

The first submission of each launch is its longest on the host. Each
submission of these loops ran 2^23 steps in about 89 ms on the device,
about 10.6 ns a step, under the bound of 100 ms. The budget stayed at the
most because 89 ms holds 2^23 steps under the bound. On a device slower
than about 12 ns a step the first submission of a loop would pass the
bound, and its device time would then size the next one to the bound
(`a_looping_launch_holds_the_bound_on_the_device_from_its_first_submission`).
On lavapipe the same submissions took at most 5.6 ms.

The other long jobs on RADV are not loops: the parts of a split launch in
`sparse_binding_aliased.buffer_size_2_24` took up to 240 ms on the device.
They aim at `PART_TARGET_NS` (250 ms), as in GZ27h2, and `cdm::next_part`
still sizes them from the host's time.

### N3 of #1912: the `buffer.ssbo` table at this card's budget

`buffer.ssbo` on RADV, at `3e675886b`, one run of 93 s under the lock
(`gz27j-radv-buffer-ssbo.txt`):

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| device_group_sparse_residency | 6 | 0 | 0 | 6 |
| read_write | 1 | 0 | 1 | 0 |
| sparse_binding_aliased | 6 | 6 | 0 | 0 |
| sparse_residency | 50 | 45 | 5 | 0 |
| **all** | 69 | 51 | 6 | 12 |

Every case has the result it had in GZ27h2's table, and the lavapipe run
(`gz27j-lavapipe-buffer-ssbo.txt`, 1,399 kernel submissions) has the same
result for every case as RADV. The six failures are F4 and the five
`strict_copy_dest` cases of H4.

### Tests

- `the_time_of_a_submission_on_the_device_sizes_the_budget`
  (`cdm_tests.rs`): RADV's refused first submission of 376 ms on the host
  and 35.3 ms on the device (G16) leaves the budget at the most. Without
  timestamps its host time cuts it to about 2.2 million steps.
- `the_ticks_of_two_timestamps_are_masked_to_their_valid_bits`: bits above
  36 valid bits give no time, and a 36-bit counter that wraps between the
  two timestamps gives the ticks between them.
- `a_looping_launch_holds_the_bound_on_the_device_from_its_first_submission`:
  the 300 million steps of dEQP's copy of 16 MiB as one thread that saves
  itself, at 4.2, 9, 30 and 120 ns a step, with 340 ms of start-up on the
  host in the first submission. At 4.2 and 9 ns every submission holds the
  bound on the device and the budget stays at the most. At 30 and 120 ns
  every submission after the first holds it.
- `the_first_submission_of_a_device_does_not_size_the_budget` is removed
  with the rule it tested.

### Measurements

- **`just ci::check`** at `3e675886b`: exit 0.
- **The `apple::agx` tests on lavapipe** at `3e675886b`: 354 passed, 0
  failed (`gz27j-lavapipe-agx-tests.txt`). The looping draw's jobs took
  29.3 ms and 3.4 ms (refused), the overdraw test's 10.1 ms (one layer)
  and 13.4 ms (sixteen layers, refused), and the resumed loop's job
  73.9 ms with 7 resumed submissions.
- **The same three render tests on RADV `renderD129`** under the lock
  (end of `gz27j-radv-buffer-ssbo.txt`): 3 passed. The looping draw's jobs
  took 7.7 ms and 2.6 ms (refused), the overdraw test's 7.5 ms and
  15.4 ms, and the resumed loop's job 9.2 ms with 7 resumed submissions.

### What is left

- `cdm::next_part` sizes the parts of a split launch from the host's time,
  to 250 ms. It could take the device's time as the budget now does.
- F4 and H4 as GZ27g left them.

### Recipe

The scripts are in the work folder `/home/vmlab/src/stc/b1928` on
helios, run as vmlab (#1937 moved them there from `/home/vmlab/src/stc`,
N2 of #1928's review, and `b1928-pack.sh` now finds `b1928-sum.py`
there): `b1928-setup.sh` (the checkout and the assets), `b1928-prebuild.sh`,
`b1928-lvp.sh` (`buffer.ssbo` on lavapipe, as `run.sh lavapipe`),
`b1928-lvp-unit.sh` (through `stc run card-1928`), `b1928-radv.sh` (the
whole list and the three render tests under the lock), `b1928-sum.py`
and `b1928-pack.sh` (the short logs).

## GZ27k: the parts of a split launch sized from the device's time (card #1937)

Measured on helios on 2026-12-10 in `/home/vmlab/src/stc/b1937`, at
`3c35d2008`, the assets of `measure/gz27c/run.sh` copied from #1921's
folder (`m1n1`, `mesa`, `linux-gz22` and `deqp`). Lavapipe ran in a
throwaway `archlinux:latest` container (MD15: `vulkan-swrast 1:26.3.1-3`,
`vulkan-icd-loader 1.4.363.0-1`). The GPU ran once, on RADV `renderD129`
(`vulkan-radeon 3:26.2.6-1`) under `flock win3d-gpu-AMD1.lock`, held for
97 s after a wait of 317 s. The CTS source was read for the facts of
G24 (D3). No Apple file is in the repo or in CI (C2). The codes go on
from G22 of GZ27j. The output is in `measure/gz27c/logs/gz27k-*`.

**No device was lost.** No `radv` or `amdgpu` complaint was logged. The
longest job on the device took 89.1 ms, under `SUBMISSION_BOUND_NS`
(100 ms): a submission of a looping launch (G22). The longest part of a
split launch took 50.0 ms on the device, where GZ27j measured 240 ms. The
longest submission on the host took 277 ms, the device's first, whose
job took 8 us (G21).

### G23. N1 of #1928: the parts of a split launch

- **The rate** (`cdm::next_part`). The next part of a split launch is
  sized from the time of the part before it on the device
  (`SubmissionTime::budget_ns`), as the budget of steps is (G20), and from
  the host's time only where the queue writes no timestamps.
  `submit_part` (`vulkan_kernels.rs`) now hands back the
  `SubmissionTime` of `submit_and_wait`, not a time of its own on the
  host.
- **The target** (`cdm::PART_TARGET_NS`). A part aims at half of
  `SUBMISSION_BOUND_NS`, 50 ms on the device, where #1882 aimed at
  250 ms on the host. Half the bound leaves room for a part whose groups
  run up to twice as slow as those of the part that sized it.
- **Tests** (`cdm_tests.rs`).
  `the_parts_of_a_split_launch_are_sized_from_the_device_under_the_bound`:
  after GZ27j's part of 240 ms on the device the next part holds a fifth
  of its groups, 50 ms at that rate. RADV's first submission, 340 ms of
  start-up on the host around 4 ms on the device, grows the next part to
  the cap of eight times, where its host time would cut 64 groups to 9.
  A launch whose groups cost twice as much every second part, up to eight
  times the first, holds the bound on the device in every part after the
  first, at 10 us, 62 us, 1 ms and 5 ms a group.
  `the_16_mib_copy_of_non_resident_buffer_copy_src_runs_in_parts_below_the_host_limit`
  now runs 43 parts of at most 803 groups (11 parts of up to 4,015 groups
  before), with 340 ms of start-up on the host in the first.
  `the_next_part_follows_the_rate_of_the_last` takes a `SubmissionTime`.
- **On RADV.** `sparse_binding_aliased.buffer_size_2_24` is a launch of
  4,194,240 groups (`[8388480, 64, 1]` threads in groups of 128). It ran
  in 24 submissions, 11 in GZ27j. The parts are whole rows of 65,535
  groups, about 10 ms each, so a part of the 50 ms target took 40.0 ms or
  50.0 ms on the device. On lavapipe the same launch took 13
  submissions; one part took 58.6 ms, its groups slower than those of
  the part before, under the bound.

### G24. F4: `read_write.sparse_residency_non_resident_strict`

The draw is no longer refused: since GZ26b2d (#1903) the fragment
shader's stores translate, and the render runs (one render, 190 us on
RADV's device). The case still fails with "Some buffer values were
incorrect", on RADV and on lavapipe alike. The cause is H4's, and it is
not a fault of the model.

- What the case checks (the CTS, D3): a fragment shader reads, writes
  and reads again `ivec4`s of a storage buffer whose second chunk is
  not bound. In that chunk it wants zero from both reads; a pixel whose
  checks fail is red.
- What the mappings give (H3, H4): Mesa's driver maps an unbound range
  at its RW address to the shared scratch page, readable and writable,
  whose bytes are `0xCA`. A storage buffer descriptor holds the RW
  address. So the first read gives `0xCACACACA` and the second the value
  the shader just stored, and the check fails as the hardware's does.
- Mesa's CI fails this case on the hardware (`asahi-agx2-fails.txt`, H4).
  The model does what the mappings say, and F4 needs no change in it.
  F4 is closed as named, with the five `strict_copy_dest` cases of H4.

### N3 of #1912 after #1912 and #1916: the `buffer.ssbo` table

`buffer.ssbo` on RADV, at `3c35d2008`, one run of 97 s under the lock
(`gz27k-radv-buffer-ssbo.txt`), the first on RADV since the merges of
#1912 and #1916:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| device_group_sparse_residency | 6 | 0 | 0 | 6 |
| read_write | 1 | 0 | 1 | 0 |
| sparse_binding_aliased | 6 | 6 | 0 | 0 |
| sparse_residency | 50 | 45 | 5 | 0 |
| **all** | 69 | 51 | 6 | 12 |

Every case has the result it had in GZ27j, and lavapipe
(`gz27k-lavapipe-buffer-ssbo.txt`, a run of 128 s) has the same result
for every case. The six failures are F4 (G24) and the five
`strict_copy_dest` cases of H4. The longest submissions on RADV:

| Submission | Host | Device |
| --- | --- | --- |
| the device's first (`read_write`) | 277 ms | 8 us |
| a looping launch (five 16 MiB cases, 41 submissions each) | 90.6 ms | 89.1 ms |
| a part of a split launch (`sparse_binding_aliased.buffer_size_2_24`) | 50.2 ms | 50.0 ms |

### Measurements

- **`just ci::check`** at `3c35d2008`: exit 0.
- **The `apple::agx` tests on lavapipe** at `3c35d2008`: 357 passed, 0
  failed (`gz27k-lavapipe-agx-tests.txt`).
- **Four render tests on RADV `renderD129`** under the lock (end of
  `gz27k-radv-buffer-ssbo.txt`): the looping draw, the overdraw, the
  resumed loop (7 resumed submissions) and the launch in parts, 4 passed.

### What is left

- The parts of a launch are whole rows or planes when one fits, so a part
  can come out below the target by up to a row's time (40 ms of 50 ms in
  G23). Nothing needs it smaller.
- H4 and F4 stay failed as Mesa's CI fails them on the hardware.

### Recipe

The scripts are in `/home/vmlab/src/stc/b1937` on helios, run as vmlab:
`b1937-setup.sh` (the checkout and the assets from b1921),
`b1937-prebuild.sh`, `b1937-lvp.sh` (`buffer.ssbo` on lavapipe, as
`run.sh lavapipe`), `b1937-lvp-unit.sh` (through `stc run card-1937`),
`b1937-radv.sh` (the whole list and four render tests under the lock),
`b1937-sum.py` and `b1937-pack.sh` (the short logs).
