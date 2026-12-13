## GZ32p: the cases only RADV can judge after the GZ32n and GZ32o reruns (B1, B5, B7, Q1, card #2189)

Codes `P1` to `P6` and `E1` to `E3` belong to this section. No model code
changed. No Apple file is in the repo or in CI (C2).

**Went back from Pass on RADV: no case.** All 216 cases pass on RADV: the
7 copies of B1, the 112 cases back from Pass by the host's refusals of
B5 and B7 (GZ32n), and the 97 of Q1 (GZ32o). 6 of Q1 that failed in their
last RADV record (GZ31h) pass now. B1 is a fault of the host, not of the model (P5).

| Cases | Count | lavapipe, run / alone | Last RADV | RADV now |
|---|---|---|---|---|
| B1: `api.copy_and_blit.*.image_to_image` into `b10g11r11_ufloat_pack32` | 7 | 7 Fail / 7 Fail | 7 Pass (GZ31e, `gz31/c6-rerun.txt.gz`) | 7 Pass |
| B5, B7: `api`, `R8_SRGB` and `R8G8_SRGB` targets and images, render passes of 2 samples | 112 | 112 Fail / 112 Fail | 112 Pass (73 GZ31, 34 GZ31b, 5 GZ31e) | 112 Pass |
| Q1: `renderpasses` | 38 | 38 Fail / 10 Fail, 1 Pass, 27 not run | 36 Pass, 2 Fail (GZ31h) | 38 Pass |
| Q1: `renderpasses.dynamic_rendering` | 58 | 58 Fail / 5 Fail, 1 Pass, 52 not run | 54 Pass, 4 Fail (GZ31h) | 58 Pass |
| Q1: `rasterization` | 1 | 1 Fail / 1 Pass | 1 Pass (GZ31f) | 1 Pass |
| **all** | 216 | 216 Fail | 210 Pass, 6 Fail | 216 Pass |

"lavapipe, run" is the result in GZ32n's or GZ32o's run of the slice,
"alone" the result in a start of `deqp-vk` of its own (GZ32n's N5, GZ32o's
T6), where the case had one. Each case's row is in
`measure/gz32p/table-<list>.md`.

The 6 of Q1 that last failed on RADV and pass now, all 2-sample
`multisample_resolve` cases of 4-component 32-bit formats, which GZ31h
counted under S4 (GZ31u fixed S4):

- `renderpasses.renderpass1.suballocation.multisample_resolve.r32g32b32a32_sint.samples_2_resolve_level_4`
- `renderpasses.renderpass1.suballocation.multisample_resolve.layers_3.r32g32b32a32_uint.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.complete_secondary_cmd_buff.suballocation.multisample_resolve.layers_3.r32g32b32a32_uint.samples_2_baseLayer1`
- `renderpasses.dynamic_rendering.partial_secondary_cmd_buff.suballocation.multisample_resolve.r32g32b32a32_sfloat.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.r32g32b32a32_sint.samples_2_resolve_level_2`
- `renderpasses.dynamic_rendering.primary_cmd_buff.suballocation.multisample_resolve.layers_6.r32g32b32a32_sint.samples_2_resolve_level_3`

- **P1. What ran.** The case lists `measure/gz32p/names-b1-api.txt` (7),
  `names-b5-api.txt` (the 112 of `measure/gz32n/back-from-pass.txt` that
  fail alone with a refusal of llvmpipe), and `names-q1-<list>.txt` (the
  failures of GZ32o's runs of `renderpasses` 38,
  `renderpasses.dynamic_rendering` 58 and `rasterization` 1; the one case
  of Q4, a layered render with a depth or stencil buffer, left out). Each
  list ran in one start of `deqp-vk` (`GZ28_BATCH=0`, the batch mode of
  GZ31x), and B1 also one start a case with `GZ28_PRINT=1`.
- **P2. Where.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2189`, on the code at `49115ecdd` (`next` at
  `52edde54e` and this card's case lists), RADV `renderD129`
  (RAPHAEL_MENDOCINO) under `win3d-gpu-AMD1.lock`, `timeout 1800` a run.
  Six holds of the lock, each 25 to 114 s with the boot. The assets are a
  copy of `/home/vmlab/src/stc/gpu-assets`. No line names a lost device
  or an Xid, no case gave NoResult, and no `@N` or `@C` line was written;
  the `@K` lines are the guest's boot lines only. No line of vmlab-hv at
  the level WARN or as a channel error came in any case.
- **P3. Time.** Case time (`@T`): B1 2.6 s in the batch and 6.2 s one
  start a case, B5 41.4 s, Q1 36.0 s.
- **P4. The lines** are in `measure/gz32p/radv-<list>.txt.gz` (`@R`, `@T`,
  `@K` and `@H`, the `@H` lines at the level INFO that are not channel
  errors left out), and the logs of the runs with `GZ28_PRINT=1` in
  `radv-b1-api-print.log.gz` and `lavapipe-b1-api-print.log.gz`.
- **P5. B1 is the host's.** On RADV the 7 copies pass in a batch and one
  start a case, with no line of vmlab-hv. The same code on lavapipe in the
  container (MD15, `vulkan-swrast` and `mesa` 26.3.1-3, at `49115ecdd` and
  again at `0a656219d` with the images, one start a case) fails all 7 with
  no line. `GZ28_PRINT=1` shows only "Image comparison failed: Pixels with
  different values were found when bitwise precision is expected", because
  the runner turns off dEQP's images. So this card passes
  `VMLAB_HV_TEST_APPLE_GZ28_IMAGES` into the lavapipe container too
  (`measure/gz28/run.sh`). `measure/gz32p/masks.py` decodes the
  logged images (`lavapipe-b1-api-images.txt.gz`). 4 to 18 texels of 4,096
  differ per case. In the 8-bit normalised images, which dEQP logs, the result and
  the reference of each differing texel are equal, and every differing
  texel has a channel at 255, the top of the normalisation. Of the other
  texels 3 to 27 % have one. The difference is in the low bits of large or
  non-finite values of the 11- and 10-bit floats, which the 8-bit images
  cannot show.
- **P6. Why lavapipe differs, a first guess.** Mesa copies the format
  through floats (`hk_cmd_meta.c`, the minifloat exception of R3 of
  GZ31r). The model's kernel encodes `rg11b10f` bit for bit with integer
  operations (`TexelFormat::encode`, GZ31e). It decodes the source through
  the host's `UnpackHalf2x16` (`texel.rs`, `unhalf`). Vulkan does not fix
  what that instruction does to a NaN's bits. llvmpipe can quiet a
  signalling NaN (its top mantissa bit set on the way), and RADV keeps it.
  The texels that differ all hold a saturated channel, which agrees with
  this but does not prove it: the bits of the differing texels were not
  read.

### The causes for the leader to card

- **E1. B1: the decode of `rg11b10f` in a kernel goes through the host's
  half conversion** (P5, P6). It is a fault of the host and not a regression of
  the model: RADV passes all 7, and the guest's commands are the same on
  both hosts. A result that is bit for bit on every host needs the decode
  done in integer operations, as the encode is. That is a small card for
  the model, of low priority, and it first needs a read of the differing
  texels' bits (a dump of the destination image in the guest) to confirm
  P6.
- **E2. B5, B7 and Q1 need no card.** Every one of the 209 cases passes on
  RADV. The refusals of GZ32n's B5 and GZ32o's Q1 are of llvmpipe only, as
  those sections said.
- **E3. S4's 2-sample resolves of 4-component 32-bit formats pass on
  RADV** (the 6 above), which GZ31u could check on lavapipe only for 4
  samples. S4 needs no more work.

### Commands

On helios, as vmlab, from a checkout of the branch, with the assets at
`<work folder>/assets`:

```
GZ28_BATCH=0 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b5-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
GZ28_BATCH=1 GZ28_PRINT=1 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b1-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_PRINT=1 VMLAB_HV_TEST_APPLE_GZ28_IMAGES=1 GZ28_TIMEOUT=3600 GZ28_DIR=<work folder> GZ28_NAMES=<absolute path of measure/gz32p/names-b1-api.txt> hv/docs/plans/phase-asahi/measure/gz28/run.sh api 0 '' 1
python3 hv/docs/plans/phase-asahi/measure/gz32p/compare.py hv/docs/plans/phase-asahi/measure hv/docs/plans/phase-asahi/measure/gz32p/names-b5-api.txt hv/docs/plans/phase-asahi/measure/gz32p/radv-b5-api.txt.gz
python3 hv/docs/plans/phase-asahi/measure/gz32p/masks.py hv/docs/plans/phase-asahi/measure/gz32p/lavapipe-b1-api-images.txt.gz
```

On helios `b2189/b2189-run.sh <list> <names file> [<batch>] [<print>]`
runs one list on RADV, `b2189/b2189-all.sh` the six runs of P1 one after
the other, and `b2189/b2189-lvp.sh <list> <names file>` one start a case on
lavapipe with `GZ28_PRINT=1`.

