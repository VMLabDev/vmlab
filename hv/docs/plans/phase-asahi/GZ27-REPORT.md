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
