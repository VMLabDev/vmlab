## GZ31q: the rest of the sample of `spirv_assembly`, on lavapipe (card #2114)

Codes `Q1` to `Q8` and `R1` to `R4` are new and belong to this section.
No model code changed. No Apple file is in the repo or in CI (C2). The
card does M6 of GZ31g.

- **Q1. What ran.** All of `spirv_assembly` at one case in 80: 771 cases
  of its 61,631 (the list's cases 0, 80, ..., 61,600), as three streams
  of `measure/gz28/run.sh spirv_assembly <from> 250 240` at the starts 0,
  80 and 160, each resumed after its last case by the helper
  `b2114-run.sh` on helios. Each stream took two slices; no slice reached
  its timeout of 5,400 s, no case gave no result, no case was skipped and
  no kernel line cut a line of the console (`@C`).
- **Q2. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2114`, on the code at `54bdf2bce` (`next` at the
  start of the card), on lavapipe in the throwaway archlinux container
  (`GZ28_LAVAPIPE=1`: `vulkan-swrast` and `mesa` 26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), with no host GPU, no render node and
  no lock (MD15). The assets are a copy of `b2088/assets`.
- **Q3. The lines** are in
  `measure/gz31/gz31q-spirv_assembly-lavapipe.txt.gz` (the `@R`, `@T` and
  `@H` lines, the `@H` lines at the level INFO that are not channel errors
  left out, as GZ31g did), and those of the rerun of Q6 in
  `measure/gz31/gz31q-spirv_assembly-rerun-lavapipe.txt.gz`.
- **Q4. Lavapipe agrees with RADV where both ran.** 98 of the 771 cases
  are also in the RADV part of GZ31g (its one in 40 of the cases 0 to
  7,800). Each of the 98 has the same result on both: 64 Pass, 33
  NotSupported and 1 Fail (`opfma.fp16.vec3.rte.denorm_preserve`, M5).
- **Q5. NotSupported is the guest driver's, not the host's.** 415 cases,
  54 %, by deqp-vk's reason: `vertexPipelineStoresAndAtomics` 215 (all
  of `type`'s `vert`, `tessc`, `tesse` and `geom` cases and most of
  `instruction.graphics`), `VK_NV_raw_access_chains` 77, `shaderFloat64`
  60, float controls properties 27, `storageInputOutput16` 14,
  `shader64BitIndexing` 7, `VK_KHR_compute_shader_derivatives` 6,
  `VK_KHR_cooperative_matrix` 6, `VK_AMD_shader_trinary_minmax` 2, 64-bit
  floats 1. The 33 shared NotSupported cases of Q4 are NotSupported on
  RADV too. GZ31g's part had fewer (34 %) because its cases are the
  compute groups at the start of the list.
- **Q6. The failures were run again** on lavapipe, the 40 by name
  (`GZ28_NAMES`), with the debug lines of `apple::agx::vulkan` (the
  budget of a render's steps): 39 failed again, and
  `type.vec4.u32.min_frag` passed (R1).
- **Q7. The time per case (L6) is the start of deqp-vk, in the guest's
  CPU.** A case took 17.5 to 25.2 s, 19.10 s on average, NotSupported
  ones too, as on RADV (18.03 s). While the cases ran, one vCPU thread of
  each machine was busy 35 to 40 s of 40 s, and no other thread of
  vmlab-hv took more than 9 s of 40 s (`display-frames`). The model's
  jobs are a small part of a case: in the rerun of Q6 the renders and
  kernels of a case took 0.02 to 0.18 s on the host (3.7 s in the first
  case of the machine, whose first job took 2.2 s), of 17.4 to 21.3 s. In
  deqp-vk's source, `TestHierarchyIterator` leaves out a root group whose
  name `--deqp-case` does not match before it builds it, but
  `SpirVAssembly::createTests` then builds the whole group, its
  instruction and type tests with their data, 61,631 cases, whatever case
  is named. That runs at every start of deqp-vk, one start a case, on one
  emulated CPU. It is not the model: no GPU work, no translation and no
  wait is in it. R4 names what would remove it.
- **Q8. Time.** 771 cases of 19.10 s are 245 minutes of case time; the
  three streams ran side by side in 87 minutes of wall time, plus 13
  minutes for the rerun of Q6.

### The results

| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| spirv_assembly.instruction.amd_trinary_minmax.max3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.amd_trinary_minmax.mid3 | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.16bit_storage | 7 | 7 | 0 | 0 |
| spirv_assembly.instruction.compute.64bit_compare | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.bool | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.compute_shader_derivatives | 6 | 0 | 0 | 6 |
| spirv_assembly.instruction.compute.convertftos | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.convertstof | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.float16 | 6 | 6 | 0 | 0 |
| spirv_assembly.instruction.compute.float_controls | 32 | 15 | 0 | 17 |
| spirv_assembly.instruction.compute.float_controls2 | 24 | 18 | 0 | 6 |
| spirv_assembly.instruction.compute.float_controls_extensionless | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.image_sampler | 10 | 10 | 0 | 0 |
| spirv_assembly.instruction.compute.indexing | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.compute.localsize_id | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opatomic_storage_buffer_volatile | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opfma | 4 | 0 | 1 | 3 |
| spirv_assembly.instruction.compute.opinboundsaccesschain | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opname | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsdotaccsatkhr | 5 | 5 | 0 | 0 |
| spirv_assembly.instruction.compute.opsdotkhr | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsource | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opsudotaccsatkhr | 5 | 5 | 0 | 0 |
| spirv_assembly.instruction.compute.opsudotkhr | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.opudotaccsatkhr | 4 | 4 | 0 | 0 |
| spirv_assembly.instruction.compute.opudotkhr | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.compute.physical_pointers | 4 | 2 | 0 | 2 |
| spirv_assembly.instruction.compute.raw_access_chain | 77 | 0 | 0 | 77 |
| spirv_assembly.instruction.compute.sconvert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.compute.untyped_pointers | 42 | 31 | 0 | 11 |
| spirv_assembly.instruction.compute.variable_pointers | 4 | 2 | 0 | 2 |
| spirv_assembly.instruction.graphics.16bit_storage | 31 | 0 | 0 | 31 |
| spirv_assembly.instruction.graphics.64bit_compare | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.graphics.8bit_storage | 6 | 0 | 0 | 6 |
| spirv_assembly.instruction.graphics.composite_insert | 1 | 0 | 0 | 1 |
| spirv_assembly.instruction.graphics.convertftos | 4 | 0 | 0 | 4 |
| spirv_assembly.instruction.graphics.convertftou | 3 | 0 | 0 | 3 |
| spirv_assembly.instruction.graphics.convertstof | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.convertutof | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.fconvert | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.float16 | 27 | 1 | 0 | 26 |
| spirv_assembly.instruction.graphics.float_controls | 63 | 27 | 1 | 35 |
| spirv_assembly.instruction.graphics.float_controls2 | 49 | 35 | 1 | 13 |
| spirv_assembly.instruction.graphics.image_sampler | 27 | 27 | 0 | 0 |
| spirv_assembly.instruction.graphics.indexing | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.maintenance8 | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opconstantcomposite | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opmembername_abuse | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.opname | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opname_abuse | 3 | 3 | 0 | 0 |
| spirv_assembly.instruction.graphics.opquantize | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.opsource | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.opspecconstantop | 4 | 3 | 0 | 1 |
| spirv_assembly.instruction.graphics.opundef | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.sconvert | 2 | 2 | 0 | 0 |
| spirv_assembly.instruction.graphics.spirv_version | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.graphics.uconvert | 2 | 0 | 0 | 2 |
| spirv_assembly.instruction.graphics.variable_pointers | 10 | 9 | 0 | 1 |
| spirv_assembly.instruction.maint9_vectorization.bit_count | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_insert | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_s_extract | 13 | 13 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_field_u_extract | 12 | 12 | 0 | 0 |
| spirv_assembly.instruction.maint9_vectorization.bit_reverse | 1 | 1 | 0 | 0 |
| spirv_assembly.instruction.spirv1p4.opptrnotequal | 1 | 1 | 0 | 0 |
| spirv_assembly.type.scalar | 58 | 21 | 0 | 37 |
| spirv_assembly.type.vec2 | 58 | 6 | 10 | 42 |
| spirv_assembly.type.vec3 | 57 | 6 | 15 | 36 |
| spirv_assembly.type.vec4 | 58 | 3 | 12 | 43 |
| **all** | 771 | 316 | 40 | 415 |

`type` is shown three levels deep: of its 231 cases only the 70 `frag`
and 3 `comp` cases ran, and every `vert`, `tessc`, `tesse` and `geom`
case (158) is NotSupported for `vertexPipelineStoresAndAtomics`.

The failures, by the first line of vmlab-hv in the case:

| Kind | Result | Cases | First line of vmlab-hv in the case |
|---|---|---|---|
| model | Fail | 35 | apple/agx@N: the renderer: a thread of draw N ran past its N steps of one submission (#N): a draw cannot be split into parts, and the host would run it past its time of a submission |
| model | Fail | 3 | (no line of vmlab-hv) |
| model | Fail | 2 | apple/agx@N: a channel error on pipe N (slot N, value X): the renderer: a thread of draw N ran past its N steps of one submission (#N): a draw cannot be split into parts, and the host would run it past its time of a submission |

The three failures with no line of vmlab-hv:

| Case | Message of deqp-vk | On RADV (GZ31g) |
|---|---|---|
| `instruction.compute.opfma.fp16.vec3.rte.denorm_preserve.float_controls` | Output doesn't match with expected | Fail |
| `instruction.graphics.float_controls.fp32.input_args.denorm_max_denorm_flush_to_zero_vert` | Resource returned doesn't match with expected | not run |
| `instruction.graphics.float_controls2.fp32.input_args.refract_testedWithout_NotNaN_OR_NotInf_arg1_inf_arg2_unused_res_nan_deco_vert` | Resource returned doesn't match with expected | not run |

### The causes for the leader to card

- **R1. The step budget of a draw (#1889) refuses the fragment threads
  of `type`**: 37 cases, all `type.vec2`, `vec3` and `vec4` cases named
  `*_frag` ("Upper left corner mismatch"), 37 of the 70 `frag` cases that
  ran. The fragment shader of these cases loops over the whole input
  array of the test in every fragment (`vktSpvAsmTypeTests.cpp`, the
  `%loop` of its test function), and a draw cannot be split, so each
  thread gets the budget of the render shared by the 65,536 fragments of
  the 256 by 256 target (`cdm::render_thread_budget`). Three cases
  (`vec2.i16.bit_field_s_extract_offset8_count64_frag`,
  `vec2.u32.bit_field_u_extract_offset32_count64_frag` and
  `vec2.u64.bit_field_u_extract_offset16_count16_frag`) were refused at
  65,536 steps a thread in both runs, which is the full budget
  (`MAX_RENDER_STEPS` / 65,536): they fail on any host. Of the other 34,
  `vec4.u32.bit_field_s_extract_offset32_count16_frag` was refused at
  65,536 steps in the run and at 47,373 in the rerun, and 33 were refused
  in the run at 5,766 to 56,572 steps, a budget that earlier refusals had
  sized to lavapipe's rate (`cdm::next_budget`, 100 ms a submission):
  they depend on the host's speed, and
  `type.vec4.u32.min_frag` failed in the run and passed in the rerun of
  Q6. They are the model's rule, not lavapipe's results, but on RADV,
  which is faster, fewer of them may fail; how many is not measured,
  because this card may not use the GPU.
- **R2. A fused multiply-add under a denormal float control** (M5 of
  GZ31g): `opfma.fp16.vec3.rte.denorm_preserve.float_controls` fails on
  lavapipe as on RADV, so it is not lavapipe's (GX5). It is the only
  failure of `opfma` in this sample.
- **R3. Two vertex cases of the float controls, with no line**: a
  denormal flushed to zero (`denorm_max_denorm_flush_to_zero_vert`) and
  a NaN from `refract` of an infinity
  (`refract_testedWithout_NotNaN_OR_NotInf_..._res_nan_deco_vert`). The
  denormal and NaN behaviour of the host's arithmetic is the host
  driver's (GX5), these two did not run on RADV, and the other 62
  `graphics.float_controls` and 48 `graphics.float_controls2` cases that
  ran pass or are NotSupported on lavapipe. So they may be lavapipe's
  own; a run of the two on RADV decides it.
- **R4. The 17 s of each case (Q7)** is deqp-vk building the whole
  `spirv_assembly` group at each of its starts, on one emulated CPU of
  the guest, not the model. It would go if a slice ran its cases in one
  start of deqp-vk (`--deqp-caselist-file`), which is a change of the
  test harness (`deqp_vk_cases_each_give_a_result` of `s1_apple.rs`), not
  of the model; a case that loses the device would then end the cases
  after it in its slice.

No failure of this sample is lavapipe's for certain. R1 is the model's
(three on any host, 34 that depend on the host's speed), R2 the model's,
R3 possibly lavapipe's (GX5).

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets` (a copy is at `/home/vmlab/src/stc/gpu-assets`):

```
GZ28_LAVAPIPE=1 GZ28_TIMEOUT=5400 GZ28_DIR=<work folder> hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly 0 250 240
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<file of the failures> GZ28_LOG=info,vmlab_hv_devices::apple::agx::vulkan=debug hv/docs/plans/phase-asahi/measure/gz28/run.sh spirv_assembly
python3 hv/docs/plans/phase-asahi/measure/gz28/table.py hv/docs/plans/phase-asahi/measure/gz31/gz31q-spirv_assembly-lavapipe.txt.gz 4
```

The other two streams start at 80 and 160; each next slice of a stream
starts at `<from>` plus 240 times the cases of the slice before.
`b2114-run.sh 240 <start> spirv_assembly` on helios runs the slices of
one stream and resumes from `b2114/next-spirv_assembly-<start>`.

