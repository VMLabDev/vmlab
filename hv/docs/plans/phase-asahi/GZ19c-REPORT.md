---
slug: phase-asahi-gz19c
kind: verification
created: 2026-12-10
card: 1915
---

# GZ19c of phase asahi GS2: the page an access keeps in a loop, and the tessellation baseline again

The verification report of card #1915: H4 and H5 of `GZ19b-REPORT.md`
(the 52 `invariance` cases that `d5ff48956` broke), what was left of H6,
and the sample at an implicit level in a vertex shader of H3. Codes `J1`
to `J5` are new and belong to this report. Nothing of Mesa was copied; its
`tessellator.cl` and `poly/cl/tessellator.h` were read for facts (D3). No
Apple file is in the repo or in CI (C1, C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1915`, on RADV `renderD129` (C2, `flock
win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest RAM
imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz19/run.sh assets` with `GZ19_DIR`). The baselines are at
`7f44ccc71`, whose code is that of this card.

## What this card built

- **The accesses of a module share four places for their kept page**
  (`vmlab-hv-agx`, `translate/vertex.rs`, `device_address`,
  `KEPT_PAGES`). #1882 gave each load, store, atomic and sample in a loop
  two `Private` 64-bit variables of its own: the number of the page it
  found last and that page's device address. Now the n-th access in a loop
  of a module takes the place n modulo `KEPT_PAGES` (4). A key that
  matches gives the right page whichever access wrote it, so the sharing
  changes no result; an access whose place another access took walks the
  table again. A module with at most four accesses in loops translates as
  before, each access with a place of its own: dEQP's `commonPrograms`
  copy has two (its load and its store), so #1882's speed is kept by
  construction. That copy was not run again on RADV for this card. The
  step budget of GZ27d, GZ27e and GZ27g is not touched.
- **A vertex shader's `auto_lod` samples level 0** (`translate/sample.rs`).
  Mesa writes `auto_lod` with a level operand of 0 both for `texture` and
  for `textureLod` at level 0
  (`a_sample_at_level_zero_is_the_code_of_an_implicit_level`). A vertex
  shader has no quad, and outside a fragment shader the implicit level is
  level 0, so the sample is an explicit `Lod` of 0, as the compute blit's
  already was. A bias, a minimum, a sparse sample and a kernel's sample
  outside the blit are still refused by name.
- **The tests**:
  `the_tessellators_keep_their_pages_in_a_few_places` (`tests/libagx.rs`)
  translates `tess_tri`, `tess_quad` and `tess_isoline` of the corpus and
  counts the `Private` variables with an initializer: at most
  `2 * KEPT_PAGES + 1` (the places and the count of the steps). On the code
  before this card it fails: `tess_tri_1` had 107.
  `a_vertex_shaders_sample_at_an_implicit_level_reads_level_zero`
  (`tests/sample.rs`) translates `tex_2d`'s `smpf` alone as a vertex shader,
  checks it with `spirv-val` where present, runs it on the executor and
  gets one explicit sample at level 0; as a kernel it is refused.

## Findings

- **J1. The kept page is right; RADV runs the many places wrong.** On the
  executor, `tess_tri` and `tess_quad` of the corpus (count, prefix sum,
  tessellate, 40 patches, each partitioning, the index buffer and the heap
  across a page boundary) leave the same memory with every access keeping
  its page and with none: 0 of about 24,000 written words differ. On RADV,
  an experiment build chose which accesses keep their page
  (`measure/gz19c/logs/bisect.txt`, five failing cases): the kernels alone
  give all five failures, and no access is wrong by itself. Accesses 3 to
  29, 30 to 54 and 55 to 80 each pass alone, 3 to 39 fail four of the five,
  3 to 54 all five. The failures grow with the number of 64-bit values that
  live through the tessellators' loops (Mesa's triangle and quad
  tessellators have up to 81 accesses in loops). That points at register
  pressure in RADV's compilation of these kernels; the shader statistics
  were not read, so the mechanism below SPIR-V is an inference.
- **J2. Four shared places fix it.** With them the five cases pass, and so
  does the whole group (J3).
- **J3. The tessellation group passes in full.** 406 of 406 (100%),
  against 287 in GZ19b: the 52 `invariance` cases of H4 and all 67 of H6.
  So H6's failures were the same fault as H4's, as GZ19b's sample of nine
  suggested; nothing of the 67 is left to sort by refusal. No case logged a
  warning or a refusal of vmlab-hv.
- **J4. The geometry group is as in GZ19b.** 196 of 207 pass, 10 fail and
  1 is not supported, the same cases. The vertex shader's refusal of H3 is
  gone from `basic.output_vary_by_texture` and
  `instanced.invocation_output_vary_by_texture`; both still fail on the
  kernel's sample at an implicit level (`main offset 0x2e` and `0x32`),
  which is F5's.
- **J5. The times of the holds.** The tessellation holds took 236, 389
  and 216 s, against 247, 174 and 178 s in GZ19b for the same three sets
  of cases. GZ19b's invariance holds had 52 failing cases, which may
  stop at their first wrong result. The per-job times were not logged, so
  this card does not say how much of the difference is the shared places
  (an access whose place another took walks the table again) and how much
  is the work of cases that now run to the end.

## The baselines

The must-pass list `gles31-main`, with `ASAHI_MESA_DEBUG=nocompress`, the
EGL config `rgba8888d24s8ms0` and a pbuffer of 256 by 256, in one machine,
one start of `deqp-gles31` a case, at `7f44ccc71`. The results are
`measure/gz19c/baseline.txt.gz` (`@C`, `@R`, `@Q` and `@H` lines), the
per-case tables `measure/gz19c/table-gs.md` and `table-tess.md`
(`measure/gz16d/table.py`). Geometry ran in two holds of the lock (123 and
109 s), tessellation in three (236, 389 and 216 s). In the two groups
**602 of 613 cases pass (98.2%)**, against 483 in GZ19b.

### tessellation (406 cases)

| Group | Cases | Pass, GZ19b | Pass | Fail |
|---|---|---|---|---|
| winding | 4 | 0 | 4 | 0 |
| shader_input_output | 16 | 3 | 16 | 0 |
| misc_draw | 15 | 3 | 15 | 0 |
| common_edge | 12 | 0 | 12 | 0 |
| fractional_spacing | 2 | 2 | 2 | 0 |
| primitive_discard | 36 | 34 | 36 | 0 |
| tesscoord | 9 | 9 | 9 | 0 |
| invariance | 192 | 140 | 192 | 0 |
| user_defined_io | 83 | 59 | 83 | 0 |
| state_query | 37 | 37 | 37 | 0 |
| **all** | 406 | 287 | 406 | 0 |

### geometry_shading (207 cases)

| Group | Cases | Pass, GZ19b | Pass | Fail | NotSupported |
|---|---|---|---|---|---|
| basic | 15 | 13 | 13 | 1 | 1 |
| input | 23 | 23 | 23 | 0 | 0 |
| conversion | 6 | 6 | 6 | 0 | 0 |
| emit | 23 | 23 | 23 | 0 | 0 |
| varying | 5 | 5 | 5 | 0 | 0 |
| layered | 24 | 18 | 18 | 6 | 0 |
| instanced | 26 | 23 | 23 | 3 | 0 |
| negative | 44 | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 12 | 0 | 0 |
| **all** | 207 | 196 | 196 | 10 | 1 |

| Refusals in the case | Fail |
|---|---|
| the end-of-tile program's `imgwblk` into a `2d_ms_array` image, and a fragment shader's sample of a multisampled array texture | 8 |
| an `smpf` at an implicit level in a kernel (`an implicit level outside a fragment program`) | 2 |

## What is left

All of F5's, none of the tessellation group's:

- the multisampled layered target, its end-of-tile store and its sample
  (H3, 8 cases);
- an implicit level in a kernel outside the blit (2 cases);
- RADV's run of a module with many 64-bit `Private` values in loops (J1):
  not reported upstream, and not reduced to a standalone shader.

## Recipe

On helios as vmlab, in a checkout of the branch, as GZ19b's recipe with
`GZ19_DIR=/home/vmlab/src/stc/b1915`, the results in `results/gs.txt` and
`results/tess.txt`, then:

```sh
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/gs.txt dEQP-GLES31.functional.geometry_shading.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/tess.txt dEQP-GLES31.functional.tessellation.
```

`table.py` writes the header of the group table with an empty fourth
column when no case fails; `table-tess.md` has that header corrected by
hand.
