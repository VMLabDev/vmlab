---
slug: phase-asahi-gz19e
kind: verification
created: 2026-12-10
card: 1941
---

# GZ19e of phase asahi GS2: the vertex shader's texture in its own set, and the geometry group at 206 of 207

The verification report of card #1941: the 2 `vary_by_texture` cases that
K2 and K3 of `GZ19d-REPORT.md` left, and N1 of the review of #1934. Codes
`L1` to `L5` are new and belong to this report. Mesa's sources were read
for facts (`poly_nir_lower_gs.c`), nothing of them copied (D3). No Apple
file is in the repo or in CI (C2).

Measured on helios on 2026-12-10 in the work folder
`/home/vmlab/src/stc/b1941`, on RADV `renderD129` (`flock
win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest RAM
imported as a udmabuf. The m1n1, Mesa and kernel assets were reflink
copies of `b1921/assets`, checked against their pins by
`measure/gz19/run.sh assets`, which built `deqp-gles31` and the reference.

## What this card built

- **Every binding of a module in its stage's set** (`translate/sample.rs`).
  A texture, a sampler and the sampler heap were decorated with
  `DescriptorSet 0` in every stage. A draw binds a vertex shader's
  uniform buffer, textures and samplers in set 1 (`VERTEX_SET`) and the
  fragment shader's in set 0 (`vulkan.rs`, GZ7c), and the uniform buffer
  of a vertex module was already in set 1. Now all three take
  `descriptor_set(stage)`, as the storage images and the table of computed
  textures did.
- **The tests** (`tests/gs_rast.rs`, the corpus `tests/corpus/gs_rast.jsonl`):
  the rasterization vertex shaders of `basic.output_vary_by_texture` and
  `basic.output_vary_by_uniform`, as vmlab-hv's debug log printed them in
  this run, with their uniforms.
  `the_rasterization_shader_of_a_geometry_shader_emits_the_vertices_of_its_case`
  runs each on the executor over guest memory reached through the address
  table of GD4, four points whose geometry shader input is their index,
  and the case's 4 by 1 texture, and checks the position and the colour of
  every vertex the index buffer names against the GLSL of the case.
  `a_vertex_module_samples_from_its_own_descriptor_set` checks that each
  binding of the two modules is in `VERTEX_SET`; before the fix the
  texture's and the sampler's were in set 0.
- **N1 of #1934**: the doc comment of
  `a_bias_without_a_quad_is_refused_by_name` (`tests/sample.rs`) names the
  kernel beside the vertex shader.

## Findings

- **L1. Mesa runs a geometry shader three ways.** A count kernel and the
  geometry kernel write the index buffer, and a rasterization shader, a
  hardware vertex shader, runs the geometry shader's code again for each
  vertex it emits and keeps the outputs of that vertex
  (`create_gs_rast_shader`). In `vary_by_texture` each of them samples
  the texture. K3 of GZ19d logged the kernels only.
- **L2. The kernels are right.** With a debug log of every sampling
  program, the bytes of each small texture and the whole index buffer of
  each draw (debug commits, reverted by `revert(hv-agx): drop the debug
  logs and runs of GZ19e`), the texture reaches the kernel and the draw
  as the case wrote it (texel `i` 255 in channel `i`), and the index
  buffer that the geometry kernel writes is the same in `vary_by_texture`
  and `vary_by_uniform`, and right: strips of 6, 0, 128 and 10 vertices.
- **L3. The translation is right as the executor reads it.** The
  rasterization shader of both cases, run on the executor with the case's
  texture, emits every vertex where the GLSL puts it, in the test above
  and in a debug run inside vmlab-hv over the guest's own memory, with
  the device's counted form of the loops too.
- **L4. RADV sampled the fragment shader's set.** A debug translation
  that made the vertex shader's texel from its coordinate instead of the
  sample made `vary_by_texture` pass, and its read-back frame equal to
  `vary_by_uniform`'s pixel for pixel. Without it the frame held 173 of
  the 1160 pixels of the blue n-gon in one run, and those and 209 pixels
  of the yellow one in the next: the sample's answer changed from run to
  run. `spirv-dis` of the module shows the uniform buffer in set 1 and
  the texture and the sampler in set 0, which the draw's set layout of
  the fragment shader does not declare when the fragment shader samples
  nothing. The executor finds a binding by its number alone, so it could
  not see this. The fix of this card is the cause: with it both cases
  pass.
- **L5. The geometry group passes 206 of 207**, against 204 in GZ19d. The
  one left is not supported (`basic.output_256`, 2048 output
  components). No case logged a warning or a refusal of vmlab-hv.

A vertex shader that samples a texture its fragment shader also samples at
the same slot read the right one before this card by chance: the
fragment shader's set held a texture at that binding. Other groups whose
vertex or rasterization shaders sample (tessellation evaluation shaders,
GLES 3 vertex texture fetch) were not run again by this card.

## The baseline

The must-pass list `gles31-main`, with `ASAHI_MESA_DEBUG=nocompress`, the
EGL config `rgba8888d24s8ms0` and a pbuffer of 256 by 256, in one machine,
one start of `deqp-gles31` a case. The two `vary_by_texture` cases first
in a run of their own (both pass), then the group in two parts at
`78b8c5579`: basic to layered in 88 s, instanced to
vertex_transform_feedback in 85 s. The results are
`measure/gz19e/baseline.txt.gz`, the table `measure/gz19e/table-gs.md`
(`measure/gz16d/table.py`, the column of GZ19d added by hand).

### geometry_shading (207 cases)

| Group | Cases | Pass, GZ19d | Pass | Fail | NotSupported |
|---|---|---|---|---|---|
| basic | 15 | 13 | 14 | 0 | 1 |
| input | 23 | 23 | 23 | 0 | 0 |
| conversion | 6 | 6 | 6 | 0 | 0 |
| emit | 23 | 23 | 23 | 0 | 0 |
| varying | 5 | 5 | 5 | 0 | 0 |
| layered | 24 | 24 | 24 | 0 | 0 |
| instanced | 26 | 25 | 26 | 0 | 0 |
| negative | 44 | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 12 | 0 | 0 |
| **all** | 207 | 204 | 206 | 0 | 1 |

## What is left

- `basic.output_256` is not supported: Mesa's GL driver for the AGX
  states 1024 output components of a geometry shader, and the case needs
  2048.
- The tessellation group, and the GLES 3 groups whose vertex shaders
  sample, were not run again at this card's code (L5).

## Recipe

On helios as vmlab, as GZ19b's recipe with `GZ19_DIR=/home/vmlab/src/stc/b1941`:

```sh
g=dEQP-GLES31.functional.geometry_shading
GZ19_ASSETS=keep GZ19_OUT=$GZ19_DIR/results/two.txt \
  hv/docs/plans/phase-asahi/measure/gz19/run.sh \
  $g.basic.output_vary_by_texture $g.instanced.invocation_output_vary_by_texture
```

then the geometry group in its two parts into `results/gs.txt` and
`results/gs2.txt`, and:

```sh
cat $GZ19_DIR/results/gs.txt $GZ19_DIR/results/gs2.txt > $GZ19_DIR/results/gs-all.txt
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py \
  $GZ19_DIR/results/gs-all.txt dEQP-GLES31.functional.geometry_shading.
```
