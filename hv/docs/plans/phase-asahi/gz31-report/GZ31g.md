## GZ31g: the sample, part 3 (card #2087)

Codes `L1` to `L7` and `M1` to `M6` are new and belong to this section. No
model code changed. No Apple file is in the repo or in CI (C2).

- **L1. What ran.** `image`, `synchronization` and `spirv_assembly` at one
  case in 40, as the card asks, in that order: all of the sample of
  `image` (3,395 of 135,790 cases) and of `synchronization` (1,621 of
  64,823), and the first 196 cases of the 1,541 of `spirv_assembly`
  (the list's cases 0 to 7,800 of 61,631).
- **L2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2087`, on the code at `caf8ab87f` (`next` at the
  start of the card), on RADV `renderD129` with RADV's ICD alone, under
  `win3d-gpu-AMD1.lock` and `timeout 1800` per run, by
  `measure/gz28/run.sh <list> <from> 300 40`, slice after slice, by the
  helper `b2087-run.sh` on helios (`b2086-run.sh` of GZ31f). No device was
  lost and no line of any run names one or an Xid.
- **L3. The assets were built, not copied.** No `b<n>/assets` of an earlier
  card was left on helios and no `deqp-vk.img` was under `/home/vmlab`, so
  `run.sh assets` built them in `b2087/assets` (about 15 minutes, from the
  pinned sources). They stay there for the next card.
- **L4. One case of `image` was run again.** In the first slice of
  `image` the kernel line `random: crng init done` was cut into the typed
  command of
  `image.extended_usage_bit_compatibility.image_format_properties.astc_10x5_unorm_block_linear_video_encode_src_bit_khr`,
  so deqp-vk printed its usage and the case gave no result. Its rerun (by
  `GZ28_NAMES`) gave NotSupported (Format not supported), and the tables
  count the rerun. The usage text names
  `--deqp-terminate-on-device-lost`, which the helper's grep for a lost
  device matched and stopped on; the helper now leaves that line out. It
  was no lost device.
- **L5. The lines** of each group are in
  `measure/gz31/gz31g-<group>.txt.gz` (the `@R`, `@T` and `@H` lines, the
  `@H` lines at the level INFO that are not channel errors left out, as
  GZ31 did).
- **L6. `spirv_assembly` is slow at every case.** Its cases take 16.7 to
  22.4 s each, 18.03 s on average, the NotSupported ones too, where `image`
  takes 1.86 s and `synchronization` 1.30 s. As a case that the driver
  refuses does no GPU work, the time is most likely the start of deqp-vk
  in the guest for this group, not the model (not measured further). At
  that rate the sample of 1,541 cases is about 7.7 hours of the GPU, past
  the card's 300 minutes, so the run stopped at a slice's end. Left: its
  cases 7,840 to 61,600 of the list, 1,345 cases of the sample (`b2087-run.sh 40 spirv_assembly` resumes at
  7,840 from `b2087/next-spirv_assembly`).
- **L7. No case was skipped.** The two slices of `spirv_assembly` ended at
  the timeout of 1,800 s, after 98 cases each. The helper resumed the
  first after its last recorded case, and the stop file ended the run
  after the second.

### The time per case

| Group | Cases | Pass | Fail | NotSupported | Time per case | Case time | Wall time |
|---|---|---|---|---|---|---|---|
| image | 3,395 | 1,219 | 159 | 2,017 | 1.86 s | 105 min | 113 min |
| synchronization | 1,621 | 300 | 61 | 1,260 | 1.30 s | 35 min | 38 min |
| spirv_assembly (part) | 196 | 127 | 2 | 67 | 18.03 s | 59 min | 60 min |

The time per case is the host time of `@T`. The wall time is that of the
runs (each also builds and boots once) without the wait for the lock. The
slowest case of `image` was 9.9 s
(`image.host_image_copy.large_images.memory_to_image_r10x6_unorm_pack16_4096_4096`),
of `synchronization` 4.7 s
(`synchronization.op.single_queue.barrier.write_blit_image_read_image_fragment.image_128x128_r16_uint`).

### `image`

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| image.2d_array_compatible | 1 | 0 | 0 | 1 |
| image.astc_decode_mode | 4 | 0 | 0 | 4 |
| image.atomic_operations | 155 | 13 | 0 | 142 |
| image.concurrent_copy | 6 | 4 | 0 | 2 |
| image.depth_stencil_descriptor | 1 | 1 | 0 | 0 |
| image.depth_stencil_separate_access | 2 | 0 | 0 | 2 |
| image.device_scope_access | 9 | 2 | 7 | 0 |
| image.extend_operands_spirv1p4 | 2 | 1 | 1 | 0 |
| image.extended_usage_bit | 5 | 0 | 0 | 5 |
| image.extended_usage_bit_compatibility | 332 | 37 | 0 | 295 |
| image.format_reinterpret | 149 | 26 | 107 | 16 |
| image.host_image_copy | 1833 | 670 | 0 | 1163 |
| image.image_size | 2 | 2 | 0 | 0 |
| image.load_store | 86 | 27 | 33 | 26 |
| image.load_store_lod | 18 | 0 | 0 | 18 |
| image.load_store_multisample | 6 | 0 | 0 | 6 |
| image.mismatched_formats | 8 | 4 | 0 | 4 |
| image.mismatched_write_op | 11 | 9 | 2 | 0 |
| image.mutable | 253 | 248 | 5 | 0 |
| image.nontemporal_operand | 1 | 1 | 0 | 0 |
| image.qualifiers | 1 | 0 | 1 | 0 |
| image.queue_transfer | 49 | 21 | 1 | 27 |
| image.sample_texture | 1 | 1 | 0 | 0 |
| image.store | 75 | 26 | 2 | 47 |
| image.subresource_layout | 88 | 2 | 0 | 86 |
| image.swapchain_mutable | 81 | 4 | 0 | 77 |
| image.texel_view_compatible | 216 | 120 | 0 | 96 |
| **all** | 3395 | 1219 | 159 | 2017 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 70 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 43 | (no line of vmlab-hv) |
| model | Fail | 19 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 18 | apple/agx@N: the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 5 | apple/agx@N: the renderer: the image at X (slot N): no entry at level N |
| model | Fail | 3 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |
| model | Fail | 1 | apple/agx@N: the renderer: draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel |

By group, each line with and without the `channel error` prefix:

| First line of vmlab-hv | Cases | Groups |
|---|---|---|
| the image at X (slot N): two descriptors in one job name it with two layouts or formats | 88 | `format_reinterpret` 73 (all but `buffer`), `load_store` 9, `device_scope_access.comp_comp` 2, `mutable` 4 |
| (no line of vmlab-hv) | 43 | `format_reinterpret` 19, `load_store` 18, `mismatched_write_op` 2, `device_scope_access`, `extend_operands_spirv1p4`, `queue_transfer`, `mutable` 1 each |
| the image at X (slot N): no entry at level N | 24 | `format_reinterpret.buffer` 15, `load_store.with_format` 6, `store.with_format` 2, `qualifiers.restrict` 1 |
| draw N: the fragment shader at X: main offset X: memory_barrier: a memory barrier outside a kernel | 4 | `device_scope_access.comp_draw` 4 |

The 43 failures with no line, by the message of deqp-vk:

| Group | Message | Cases |
|---|---|---|
| image.format_reinterpret | Image comparison failed | 19 |
| image.load_store | Image comparison failed | 18 |
| image.mismatched_write_op | Pixel comparison failed | 2 |
| image.device_scope_access | Image comparison failed | 1 |
| image.extend_operands_spirv1p4 | Image comparison failed | 1 |
| image.mutable | Fail | 1 |
| image.queue_transfer | Transfer queue test | 1 |

### `synchronization`

The groups three levels deep, with the 49 cases of
`synchronization.win32_keyed_mutex` (all NotSupported, one case of each of
49 subgroups) in one line:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| synchronization.basic.binary_semaphore | 1 | 1 | 0 | 0 |
| synchronization.cross_instance.dedicated | 392 | 112 | 15 | 265 |
| synchronization.cross_instance.suballocated | 391 | 110 | 15 | 266 |
| synchronization.global_priority_transition.medium | 1 | 0 | 0 | 1 |
| synchronization.global_priority_transition.preemption | 7 | 0 | 0 | 7 |
| synchronization.global_priority_transition.realtime | 1 | 0 | 0 | 1 |
| synchronization.implicit.binary_semaphore | 6 | 1 | 0 | 5 |
| synchronization.implicit.timeline_semaphore | 6 | 2 | 0 | 4 |
| synchronization.op.multi_queue | 321 | 0 | 0 | 321 |
| synchronization.op.single_queue | 183 | 43 | 21 | 119 |
| synchronization.signal_order.binary_semaphore | 24 | 0 | 0 | 24 |
| synchronization.signal_order.shared_binary_semaphore | 71 | 6 | 3 | 62 |
| synchronization.signal_order.shared_timeline_semaphore | 72 | 1 | 5 | 66 |
| synchronization.signal_order.timeline_semaphore | 24 | 0 | 0 | 24 |
| synchronization.timeline_semaphore.device_host | 24 | 8 | 0 | 16 |
| synchronization.timeline_semaphore.one_to_n | 24 | 8 | 1 | 15 |
| synchronization.timeline_semaphore.wait_before_signal | 24 | 8 | 1 | 15 |
| synchronization.win32_keyed_mutex | 49 | 0 | 0 | 49 |
| **all** | 1621 | 300 | 61 | 1260 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 55 | (no line of vmlab-hv) |
| model | Fail | 4 | apple/agx@N: the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: the image at X (slot N): two descriptors in one job name it with two layouts or formats |

`synchronization` fails only where a compute shader writes or reads a
storage image: each of its 61 failures is a case named
`write_image_compute*` or `read_image_compute*`, and 61 of the 86 such
cases that pass or fail, fail. The 55 with no line all end in "Memory
contents don't match". Every other case that ran passes or is
NotSupported: 115 Pass on buffers and 156 Pass on images without a
compute shader's storage access.

### `spirv_assembly` (the first 196 cases of the sample)

The groups four levels deep:

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| spirv_assembly.instruction.amd_trinary_minmax.max3 | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.amd_trinary_minmax.mid3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.amd_trinary_minmax.min3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.16bit_storage | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.compute.64bit_compare | 2 | 1 | 0 | 1 |
| spirv_assembly.instruction.compute.8bit_storage | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.bool | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.compute_shader_derivatives | 11 | 0 | 0 | 11 |
| spirv_assembly.instruction.compute.convertftos | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.convertftou | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertstof | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertutof | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.float16 | 11 | 11 | 0 | 0 |
| spirv_assembly.instruction.compute.float_controls | 64 | 30 | 0 | 34 |
| spirv_assembly.instruction.compute.float_controls2 | 49 | 36 | 0 | 13 |
| spirv_assembly.instruction.compute.float_controls_extensionless | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.image_sampler | 21 | 21 | 0 | 0 |
| spirv_assembly.instruction.compute.indexing | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.ldexp | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.localsize_id | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.mul_extended | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opatomic_storage_buffer_volatile | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opcompositeinsert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opfma | 5 | 1 | 2 | 2 |
| **all** | 196 | 127 | 2 | 67 |

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 2 | (no line of vmlab-hv) |

The two failures, with no line of vmlab-hv, are
`spirv_assembly.instruction.compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls`
and `...opfma.fp32.vec3.undef.denorm_flush.float_controls`, each "Output
doesn't match with expected": a fused multiply-add under a float control
of denormals.

### The causes for the leader to card

By first line of vmlab-hv, all three groups together, each with and
without the `channel error` prefix:

- **M1. A storage image named by two descriptors of one job with two
  layouts or formats** ("the image at X (slot N): two descriptors in one
  job name it with two layouts or formats", `vulkan_kernels.rs`
  `host_image`): 94, 88 of `image` (73 of them `format_reinterpret`, the
  rest `load_store`, `mutable` and `device_scope_access`) and 6 of
  `synchronization`. New in GZ31: the kernel path keys a storage image by
  its address and level, so a second view of the same memory in another
  format is refused.
- **M2. Wrong results with no line where a storage image is involved**:
  98, 43 of `image` (`format_reinterpret` 19 and `load_store` 18, "Image
  comparison failed") and all 55 of `synchronization` (above). That both
  groups fail only in storage-image cases suggests one cause, not shown.
- **M3. An unmapped image address in a kernel** ("the image at X (slot
  N): no entry at level N", the UAT walk of `uat.rs`): 24 of `image`,
  15 of them `format_reinterpret.buffer` (texel buffers), 6
  `load_store.with_format`, 2 `store.with_format`, 1
  `qualifiers.restrict`.
- **M4. A memory barrier in a fragment shader** ("memory_barrier: a memory
  barrier outside a kernel", `translate/mod.rs`): 4 of `image`, all of
  `device_scope_access.comp_draw` in the sample.
- **M5. A fused multiply-add under a denormal float control**: 2 of
  `spirv_assembly` (`opfma`), with no line.
- **M6. The rest of `spirv_assembly`**: 1,345 cases of its sample, about
  6.7 hours of the GPU at 18 s a case, not run (L6).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (`b2087/assets` is kept):

```
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 300 40
GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 7840 300 40
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31g-image.txt.gz 2
```

Each next slice starts at `<from>` plus 40 times the cases of the slice
before. `b2087-run.sh 40 <group>...` on helios runs the slices one after
the other and resumes from `b2087/next-<group>`.

