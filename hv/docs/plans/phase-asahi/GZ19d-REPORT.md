---
slug: phase-asahi-gz19d
kind: verification
created: 2026-12-10
card: 1934
---

# GZ19d of phase asahi GS2: a sample at an implicit level in a kernel, and the geometry group again

The verification report of card #1934: the 2 `vary_by_texture` cases and
the 8 multisampled layered cases that J4 of `GZ19c-REPORT.md` left, N1 of
the review of #1915 and N1 of the review of #1923. Codes `K1` to `K4` are
new and belong to this report. Nothing of Mesa was copied (D3). No Apple
file is in the repo or in CI (C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1934`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest RAM
imported as a udmabuf. The m1n1, Mesa and kernel assets were reflink
copies of `b1927/assets`, checked against their pins by
`measure/gz19/run.sh assets`, which built `deqp-gles31` and the reference.

## What this card built

- **A kernel's `auto_lod` samples level 0** (`translate/sample.rs`). GZ19c
  did this for a vertex shader. A kernel has no quad either, and Mesa runs
  a geometry shader as a kernel, so the `auto_lod` with a level operand of
  0 of any kernel is an explicit `Lod` of 0, a shadow (`Dref`) sample's
  too. Before, only the compute blit's sample (a kernel with an
  imageblock, not a shadow) took level 0. A bias, a minimum, a sparse
  sample and a gather keep their earlier paths and refusals.
- **The tests** (`tests/sample.rs`):
  `a_sample_at_an_implicit_level_without_a_quad_reads_level_zero` runs
  `tex_2d`'s `smpf` alone as a vertex shader on the executor and as a
  kernel dispatched on one thread, and checks with `spirv-val` where
  present: each asks for one explicit sample at level 0 with no gradients
  and no bias. `a_shadow_sample_at_an_implicit_level_without_a_quad_reads_level_zero`
  does the same with `shadow_2d`'s `mov r2, u4` and `smpf` (N1 of #1915):
  one explicit sample at level 0 whose reference is the uniform's 0.75.
  `a_bias_without_a_quad_is_refused_by_name` keeps the refusal of
  `bias`'s `auto_lod_bias` in both stages. The test of GZ19c that
  expected a kernel's refusal is replaced by the first of these.
- **N1 of #1923**: the doc comment of `Features::depth_bias_float`
  (`vulkan.rs`) says that the integer formula is for any job whose
  `isp_ctl` has `zs::DBIAS_IS_INT`, not for a 16-bit depth buffer.

## Findings

- **K1. The 8 multisampled layered cases pass.** The 6 `layered.*_2d_multisample_array`
  cases and the 2 `instanced.*_2d_multisample_array` cases that GZ19c
  failed pass at this card's code, with no further change: GZ26b2d
  (#1903) modelled the end-of-tile store into a `2d_ms_array` image and
  the sample of a multisampled array texture. Nothing of them is left to
  name by refusal.
- **K2. The `vary_by_texture` cases translate and run, and still fail.**
  `basic.output_vary_by_texture` and
  `instanced.invocation_output_vary_by_texture` no longer log a refusal:
  the geometry kernel samples. dEQP reports `Image comparison failed`,
  and vmlab-hv logs nothing above INFO for either case.
- **K3. What the failing kernel binds is right.** A run of
  `basic.output_vary_by_texture` at debug level, with a log of each
  sampled texture and sampler of a kernel added for the run and not kept
  (`9c8895e8f`, reverted by `bf2bb3282`), shows that the geometry kernel
  (the second launch of its compute job, global `[4, 1, 1]`) binds the
  case's texture: 2D, 4 by 1, `R8G8B8A8_UNORM`, one level, GPU-tiled,
  swizzle `rgba`, with a NEAREST sampler that repeats. Its threads did not
  save themselves into a later submission. A 4 by 1 GPU-tiled level has
  tiles of 1 by 1 (`miptree.rs`), so its layout is linear. The
  `vary_by_uniform` case, whose kernels have the same shape and which
  reads the same counts from a uniform, passes. The cause is not found:
  the fault is in what the kernel does with the sample's result or in
  the texels it reads, and neither was observed directly.
- **K4. The geometry group passes 204 of 207**, against 196 in GZ19c.
  2 fail (K2) and 1 is not supported (`basic.output_256`, 2048 output
  components). No case logged a warning or a refusal of vmlab-hv.

## The baseline

The must-pass list `gles31-main`, with `ASAHI_MESA_DEBUG=nocompress`, the
EGL config `rgba8888d24s8ms0` and a pbuffer of 256 by 256, in one machine,
one start of `deqp-gles31` a case. The first part (basic to layered) ran
at `3f738555d` in 118 s, the second (instanced to
vertex_transform_feedback) at `9c8895e8f`, whose only change is a log at
debug level that this run did not enable, in about 100 s after 17 minutes
of waiting for the lock. The results are `measure/gz19d/baseline.txt.gz`,
the table `measure/gz19d/table-gs.md` (`measure/gz16d/table.py`, the
column of GZ19c added by hand). The tessellation group was not run again.

### geometry_shading (207 cases)

| Group | Cases | Pass, GZ19c | Pass | Fail | NotSupported |
|---|---|---|---|---|---|
| basic | 15 | 13 | 13 | 1 | 1 |
| input | 23 | 23 | 23 | 0 | 0 |
| conversion | 6 | 6 | 6 | 0 | 0 |
| emit | 23 | 23 | 23 | 0 | 0 |
| varying | 5 | 5 | 5 | 0 | 0 |
| layered | 24 | 18 | 24 | 0 | 0 |
| instanced | 26 | 23 | 25 | 1 | 0 |
| negative | 44 | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 12 | 0 | 0 |
| **all** | 207 | 196 | 204 | 2 | 1 |

## What is left

- The 2 `vary_by_texture` cases (K2, K3): an image comparison failure
  with no refusal. A next step is to read back what the geometry kernel's
  threads got from the sample, for example by a test on the executor of
  the kernel's own code with the case's texture.

## Recipe

On helios as vmlab, as GZ19b's recipe with `GZ19_DIR=/home/vmlab/src/stc/b1934`,
the geometry group in its two parts, the results in `results/gs.txt` and
`results/gs2.txt`, then:

```sh
cat $GZ19_DIR/results/gs.txt $GZ19_DIR/results/gs2.txt > $GZ19_DIR/results/gs-all.txt
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/gs-all.txt dEQP-GLES31.functional.geometry_shading.
```
