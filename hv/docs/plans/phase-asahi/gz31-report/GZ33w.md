## GZ33w: the trace of a dependent descriptor offset, rung 3 by name, and the chain lengths (card #2265)

Design row GZ33w of the subsection "Rung 3 of GD18: a descriptor offset
computed from a loaded value" of `GS1-GPU.md` (card #2260): GD38, GU34
to GU36, and the rule of its Recommendation. Codes `W1` to `W9` are new
and belong to this section. No Apple file is in the repo or in CI (C2).
Every run was on lavapipe in the container (MD15). The host GPU was not
used.

**Result.** All 67 cases of the group fail again, and the first line of
vmlab-hv of each names rung 3 by GD38 with its count of dependent places,
the 8 that GZ33n left without that name too. None of the 85 cases of
`descriptorset_random` that passed in the sample went back from Pass. The
chains are long: the upper bound of the links is 2 to 89 places, 14 at the
median, and no place is in a loop. One probe pass takes 0.42 s at the
median and 4.45 s at the most. **By the rule of the Recommendation, 16 of
the 67 lie inside 8 passes and the 10 s deadline, fewer than half (34).**
So the numbers do not call for GZ33x and GZ33y. That 16 is by the upper
bound of each chain: the real chains can only be shorter (W7).

### What changed

- **W1. GD38, `translate::dependent_keys`** (`translate/bindless.rs`). A
  forward trace of marks over the halves of the program, as GD38 says.
  The sources are the texels of the samples and image loads at a computed
  offset, directly or through a state slot that a store at a computed
  offset filled, and the result of an atomic (`atomic`, `latomic`), a mark
  of its own. A write takes the marks of what it reads. A load from memory
  takes the marks of every store before it in the order of the program
  (one set for device, local and stack memory). A branch on a marked half
  marks every write and key after it in its part. A uniform the preamble
  writes carries its marks into the main part. Straight code before the
  first control flow of a part without a loop replaces the marks of a
  half. After it, and in a part with a loop, marks are only added, and a
  part with a loop is traced again until nothing changes (at most 64
  passes). The result, `Dependence`, is the count of places on a chain
  (each place whose offset a texel feeds, and each place whose texel feeds
  one), the count of places an atomic's result feeds (rung 4), and whether
  a place of the chain is in a part with a loop, where one place can be
  many links.
- **W2. The name in the renderer.** For a draw or a launch whose program
  is dependent, every refusal of its table names the rung and the places
  first: `draw::resolve` (the strict read `read_table` and the translation
  of the real form with the table, which holds K2's and K3's refusals),
  the host copies of the table's textures (`vulkan.rs`), and the same for
  a kernel (`compute.rs`). So do the lines of GX16: the keys a probe lost,
  and the misses of a real draw or launch. A program that is not dependent
  keeps the words of today. The words are
  `rung 3 of GD18 (GD38: a descriptor offset computed from a texel taken
  at a computed offset, N dependent place(s)[, in a loop])`, and `rung 4
  of GD18 (GD38: ... an atomic's result, N place(s))`.
- **W3. A probe pass by part** (GU35). The frame's line has the parts of
  its probe, and a line of its own, `a probe pass of N draw(s)` or `a
  probe pass of the launch at X`, gives them also where the table is
  refused, which ends the job before the frame's line: the translation of
  the job (of a kernel: of its probe form), the setup of the probe's
  render, its host pipelines, its run, the read-back of its sets, the
  table and the translation of the real form, and the conversion of the
  table's textures. A kernel's host pipeline is inside its run.
- **W4. Tests.** At the translator (`bindless_tests.rs`): two independent
  computed samples are not dependent; a sample whose texel is added to
  the offset of the next is dependent with 2 places, and a third link
  makes 3; a texel overwritten before the offset is not dependent; a texel
  through a uniform the preamble writes, and a sample behind a branch on a
  texel, are dependent with 2 places; an atomic's result marks rung 4; a
  chain in a loop is one place, marked as in a loop. The new encodings are
  checked against Mesa's text. At the renderer (`probe_set_tests.rs`): a
  table with a texture descriptor that does not decode is refused as
  `computed texture 0`, and for a draw whose two programs are dependent
  (1 place each) the refusal begins with the name of rung 3 and 2 places;
  for a draw that is not dependent it is as before. No test asserts a time.

### How it ran

- **W5. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2265`, a copy of `gpu-assets`, on lavapipe in the
  archlinux container of `measure/gz28/run.sh` (`GZ28_LAVAPIPE=1`), with
  `measure/gz33w/setup.sh` and `measure/gz33w/rerun.sh`. The 67 are the
  `binding_model` names of `measure/gz33n/names-fail.txt`, one start of
  `deqp-vk` a case. Three runs of the 67: r1 at `1eb19f195` (the names),
  r2 at `2d627b599` (the pass line), r3 at `ef85c54f0` (the pass line with
  the translation). Each gave the same result and the same places for
  every case. The tables below are r3's (`measure/gz33w/rerun-67.txt.gz`).
  The 85 passing cases (`measure/gz33w/names-pass.txt`, every
  `descriptorset_random` case with Pass in GZ33n's sample: 54
  `unifindexed`, 18 `dynindexed` or `runtimesize`, 7 `noarray`, 6
  `constant`) ran at `ef85c54f0` in one start
  (`measure/gz33w/rerun-pass.txt.gz`). No case gave no result.

### The 67 by name

67 of 67 Fail. The first line of vmlab-hv (the WARN of a long call left
out) names rung 3 by GD38 in 67 of 67. Under the name, the cause of the
line is as in GZ33n: a key below zero 59 (K1), a texture descriptor that
does not decode 4 (K2), GX16's misses of a real draw 2 (K1) and a written
image linear with mipmaps 2 (K3). The 8 of K1's misses, K2 and K3 named
no rung before. No first line names rung 4: no key of the 67 depends on
an atomic.

### GU34: the chain lengths

- **W6. The places.** The places of a case are the upper bound of the
  links of its chain (GD38). No place of the 67 is in a part with a loop,
  so the bound holds for every case. 2 to 89, 14 at the median. The 9
  compute cases have 2 to 29 (2, 5, 5, 6, 8, 8, 11, 28, 29). The 31 cases
  with a high limit of a texture kind (`sampledimghigh`,
  `storageimghigh`, `ialimithigh`) have 17 to 89, 29 at the median. The
  36 others have 2 to 17, 8 at the median.

  | Places | Cases |
  |---|---|
  | 2 to 7 | 16 |
  | 8 to 15 | 18 |
  | 16 to 31 | 20 |
  | 32 to 63 | 11 |
  | 64 and more | 2 |

- **W7. What the bound is.** Each place is one instruction of the program
  at a computed offset that is on some chain. Where no place is in a loop
  a chain passes each place at most once, so it has at most that many
  links. It has fewer where places are side by side on one link: an image
  write whose offset a read feeds counts as a place and is the end of its
  chain. The real count is only known by running the passes (GZ33x).

### GU35: the time of one probe pass

`a probe pass` lines of r3, one a case (58 draws, 9 launches), in us:

| Part | Draw median | Draw most | Launch median | Launch most |
|---|---|---|---|---|
| Translation (of the job; of a kernel, its probe form) | 2,988 | 8,312 | 1,972 | 4,300 |
| Setup of the probe's render | 320 | 441 | - | - |
| Host pipelines | 109,468 | 3,692,906 | in the run | in the run |
| Run | 266,060 | 1,068,244 | 292,887 | 1,015,054 |
| Read-back of the sets | 12 | 94 | - | - |
| Table and translation of the real form | 9 | 2,868 | 15 | 4,469 |
| Conversion of the table's textures | 0 | 53 | - | - |
| **Whole pass** | **422,215** | **4,454,002** | **294,871** | **1,023,823** |

The table and the translation of the real form are small here because
the strict read refuses before it translates: a verify pass of GZ33x
translates a form as large as the probe form, so its translation is the
first row's. The host pipeline of a lavapipe draw (llvmpipe compiling the
pass's shaders) and the run dominate. On RADV the run is shorter and the
pipeline is not measured here.

### GU36: an input attachment at a computed offset

*Read* (Mesa 26.3.1, `hk_shader.c`, `hk_nir_lower_descriptors.c`): the
Vulkan driver lowers a fragment shader's `subpassLoad` with
`nir_lower_input_attachments` into a texel fetch of the attachment's
image, its sampler dimension `SUBPASS` made `2D`, and `lower_tex` then
takes that image's descriptor from the set as it takes any sampled
image's (the texture offset of the array index is in the deref). So an
input attachment at a computed offset is a sample in the memory form at a
computed offset, a source of GD38 and a key of the probe like any other,
and not a load of the tile. *Measured*: of the 43 cases with input
attachments, 38 name a sample in the first line and 1 an `imgw` (for
example `sets4.dynindexed...lowimgnotex.noiub.nouab.frag.ialimitlow.7`:
the sample at byte 600 of the main part, 10 places). The other 4 are 2
that do not decode, 1 linear with mipmaps and 1 of GX16's misses, which
name no instruction. None names a load of the tile. The programs
themselves were not printed. So GR36's second half (a chain through the tile of the
pass's own target) does not arise in this driver: what the draws before
it wrote reaches such a fetch through guest memory, as for any texture.

### The rule of the Recommendation

- **W8. 16 of 67 inside 8 passes and the deadline.** A chain of n links
  costs n + 1 passes. By the upper bound, a case lies inside a bound of 8
  passes when it has at most 7 places, and inside the deadline when n + 1
  times its own pass of r3 is at most 10 s. 16 cases have at most 7
  places, and each of them fits the deadline (the longest, 7 places, is
  8 passes of 0.92 s, 7.4 s). By the deadline alone, with no bound of passes, 44 of 67 fit.
  With a bound of 16 passes, 33; of 32 or more, 44. The 16 are all of the
  36 cases with no high limit of a texture kind; none of the 31 with one
  fits.
- **W9. The answer.** Half of the 67 is 34. 16 is below it, and below 34
  with any bound of passes up to 16. So by the rule of GZ33v's
  Recommendation GZ33x and GZ33y are not built on these numbers. They
  wait for GQ20 and for a real program of GF77's kind. Two facts may
  change the count and are not measured: the real chains can be shorter
  than the places (W7), and RADV's passes are faster than lavapipe's.

| Case | Stage | Result | First line | Places | Loop | Pass (ms) |
|---|---|---|---|---|---|---|
| `sets4.dynindexed.noubo.nosbo.nosampledimg.lowimgsingletex.noiub.nouab.comp.noia.4` | comp | Fail | below zero | 2 | no | 30.5 |
| `sets4.dynindexed.noubo.nosbo.nosampledimg.outimgtexlow.noiub.uab.frag.noia.4` | frag | Fail | GX16 misses | 2 | no | 34.2 |
| `sets4.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.nouab.frag.noia.0` | frag | Fail | below zero | 37 | no | 561.1 |
| `sets4.dynindexed.noubo.nosbo.sampledimghigh.outimgonly.noiub.nouab.frag.noia.0` | frag | Fail | below zero | 19 | no | 370.4 |
| `sets4.dynindexed.noubo.sbolimitlow.sampledimglow.lowimgnotex.noiub.nouab.frag.ialimitlow.7` | frag | Fail | below zero | 10 | no | 202.5 |
| `sets4.dynindexed.noubo.sbolimitlow.sampledimglow.lowimgsingletex.noiub.uab.frag.ialimitlow.6` | frag | Fail | below zero | 16 | no | 358.1 |
| `sets4.dynindexed.ubolimithigh.nosbo.sampledimglow.lowimgsingletex.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 14 | no | 442.5 |
| `sets4.dynindexed.ubolimithigh.sbolimitlow.sampledimglow.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 13 | no | 478.7 |
| `sets4.dynindexed.ubolimithigh.sbolimitlow.sampledimglow.outimgtexlow.iublimitlow.uab.frag.noia.0` | frag | Fail | below zero | 13 | no | 481.4 |
| `sets4.dynindexed.ubolimitlow.nosbo.sampledimglow.lowimgnotex.noiub.uab.frag.ialimitlow.0` | frag | Fail | below zero | 9 | no | 158.6 |
| `sets4.dynindexed.ubolimitlow.nosbo.sampledimglow.outimgtexlow.iublimithigh.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 25 | no | 380.8 |
| `sets4.dynindexed.ubolimitlow.sbolimithigh.nosampledimg.lowimgnotex.noiub.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 7 | no | 923.9 |
| `sets4.dynindexed.ubolimitlow.sbolimithigh.sampledimglow.lowimgsingletex.noiub.uab.comp.noia.0` | comp | Fail | below zero | 5 | no | 395.0 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.nosampledimg.lowimgnotex.noiub.uab.frag.ialimitlow.6` | frag | Fail | below zero | 3 | no | 94.7 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.nosampledimg.outimgtexlow.iublimitlow.uab.frag.ialimithigh.0` | frag | Fail | below zero | 25 | no | 304.5 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.lowimgnotex.noiub.nouab.comp.noia.4` | comp | Fail | below zero | 11 | no | 266.3 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.lowimgsingletex.noiub.nouab.comp.noia.6` | comp | Fail | does not decode | 8 | no | 186.9 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.outimgonly.noiub.nouab.frag.ialimitlow.5` | frag | Fail | below zero | 11 | no | 319.7 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.outimgtexlow.noiub.nouab.frag.ialimitlow.7` | frag | Fail | linear with mipmaps | 12 | no | 274.7 |
| `sets4.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.outimgtexlow.noiub.uab.comp.noia.7` | comp | Fail | below zero | 8 | no | 294.9 |
| `sets4.runtimesize.noubo.nosbo.nosampledimg.outimgonly.noiub.uab.frag.ialimitlow.8` | frag | Fail | GX16 misses | 3 | no | 36.7 |
| `sets4.runtimesize.noubo.nosbo.sampledimglow.outimgonly.noiub.nouab.comp.noia.0` | comp | Fail | below zero | 5 | no | 107.9 |
| `sets4.runtimesize.noubo.sbolimitlow.sampledimghigh.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 41 | no | 1060.3 |
| `sets4.runtimesize.noubo.sbolimitlow.sampledimglow.lowimgsingletex.iublimitlow.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 26 | no | 420.0 |
| `sets4.runtimesize.noubo.sbolimitlow.sampledimglow.outimgtexlow.noiub.nouab.frag.ialimitlow.5` | frag | Fail | below zero | 10 | no | 237.7 |
| `sets4.runtimesize.ubolimithigh.sbolimitlow.nosampledimg.lowimgnotex.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 5 | no | 358.5 |
| `sets4.runtimesize.ubolimitlow.nosbo.sampledimghigh.outimgtexlow.noiub.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 44 | no | 1031.1 |
| `sets4.runtimesize.ubolimitlow.nosbo.sampledimglow.lowimgsingletex.noiub.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 20 | no | 324.4 |
| `sets4.runtimesize.ubolimitlow.nosbo.sampledimglow.outimgtexlow.noiub.nouab.frag.ialimitlow.9` | frag | Fail | below zero | 17 | no | 424.4 |
| `sets4.runtimesize.ubolimitlow.sbolimithigh.sampledimglow.lowimgnotex.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 12 | no | 721.4 |
| `sets4.runtimesize.ubolimitlow.sbolimithigh.sampledimglow.lowimgnotex.iublimitlow.uab.frag.noia.0` | frag | Fail | below zero | 13 | no | 745.3 |
| `sets4.runtimesize.ubolimitlow.sbolimithigh.sampledimglow.outimgtexlow.iublimitlow.uab.comp.noia.0` | comp | Fail | below zero | 6 | no | 856.5 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgnotex.iublimitlow.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 18 | no | 238.0 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimitlow.5` | frag | Fail | does not decode | 4 | no | 105.6 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.outimgtexlow.noiub.uab.frag.ialimitlow.4` | frag | Fail | below zero | 6 | no | 150.4 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.lowimgnotex.noiub.uab.comp.noia.0` | comp | Fail | does not decode | 29 | no | 1023.8 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.lowimgsingletex.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 29 | no | 942.0 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.lowimgsingletex.noiub.uab.frag.noia.0` | frag | Fail | below zero | 43 | no | 1425.8 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.lowimgnotex.noiub.nouab.frag.noia.1` | frag | Fail | below zero | 11 | no | 291.1 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.lowimgnotex.noiub.uab.frag.ialimitlow.0` | frag | Fail | does not decode | 12 | no | 307.3 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.lowimgsingletex.noiub.nouab.frag.noia.3` | frag | Fail | below zero | 6 | no | 109.9 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.lowimgsingletex.noiub.uab.frag.ialimitlow.2` | frag | Fail | below zero | 8 | no | 184.9 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.outimgtexlow.noiub.uab.frag.noia.4` | frag | Fail | linear with mipmaps | 6 | no | 161.6 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.storageimghigh.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 89 | no | 2191.2 |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.storageimghigh.iublimitlow.uab.frag.noia.0` | frag | Fail | below zero | 80 | no | 4454.0 |
| `sets8.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` | frag | Fail | below zero | 47 | no | 1865.7 |
| `sets8.dynindexed.noubo.nosbo.sampledimghigh.outimgonly.noiub.uab.frag.noia.0` | frag | Fail | below zero | 47 | no | 1199.7 |
| `sets8.dynindexed.noubo.sbolimithigh.sampledimglow.lowimgsingletex.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 13 | no | 461.0 |
| `sets8.dynindexed.noubo.sbolimitlow.sampledimglow.lowimgsingletex.noiub.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 30 | no | 549.8 |
| `sets8.dynindexed.ubolimithigh.sbolimitlow.nosampledimg.lowimgnotex.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 7 | no | 210.8 |
| `sets8.dynindexed.ubolimitlow.nosbo.sampledimglow.lowimgsingletex.iublimithigh.uab.frag.ialimithigh.0` | frag | Fail | below zero | 25 | no | 512.1 |
| `sets8.dynindexed.ubolimitlow.sbolimithigh.nosampledimg.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 2 | no | 518.1 |
| `sets8.dynindexed.ubolimitlow.sbolimitlow.nosampledimg.outimgtexlow.noiub.uab.frag.ialimithigh.0` | frag | Fail | below zero | 17 | no | 186.3 |
| `sets8.dynindexed.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.iublimitlow.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 27 | no | 794.7 |
| `sets8.dynindexed.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.noiub.uab.frag.noia.0` | frag | Fail | below zero | 35 | no | 1152.1 |
| `sets8.dynindexed.ubolimitlow.sbolimitlow.sampledimglow.lowimgnotex.iublimitlow.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 38 | no | 827.0 |
| `sets8.runtimesize.noubo.sbolimitlow.sampledimglow.lowimgnotex.iublimitlow.uab.frag.ialimithigh.0` | frag | Fail | below zero | 20 | no | 353.2 |
| `sets8.runtimesize.ubolimithigh.nosbo.sampledimglow.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 9 | no | 375.7 |
| `sets8.runtimesize.ubolimitlow.nosbo.sampledimglow.lowimgnotex.iublimithigh.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 21 | no | 504.5 |
| `sets8.runtimesize.ubolimitlow.nosbo.sampledimglow.storageimghigh.noiub.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 50 | no | 1631.1 |
| `sets8.runtimesize.ubolimitlow.sbolimithigh.sampledimglow.outimgtexlow.iublimithigh.uab.frag.noia.0` | frag | Fail | below zero | 6 | no | 385.3 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimithigh.0` | frag | Fail | below zero | 20 | no | 211.9 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.lowimgnotex.iublimithigh.uab.frag.noia.0` | frag | Fail | below zero | 39 | no | 1521.3 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.iublimithigh.uab.comp.noia.0` | comp | Fail | below zero | 28 | no | 974.1 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.sampledimghigh.outimgtexlow.noiub.nouab.frag.ialimitlow.0` | frag | Fail | below zero | 31 | no | 1046.5 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.lowimgnotex.iublimithigh.uab.frag.ialimithigh.0` | frag | Fail | below zero | 40 | no | 799.9 |
| `sets8.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.outimgonly.noiub.uab.frag.ialimithigh.0` | frag | Fail | below zero | 18 | no | 473.7 |

To make the counts again:

```sh
python3 hv/docs/plans/phase-asahi/measure/gz33w/count.py hv/docs/plans/phase-asahi/measure/gz33w/rerun-67.txt.gz
```

To run again, as vmlab on helios: `setup.sh`, then `rerun.sh names-67.txt
<tag>` and `rerun.sh names-pass.txt <tag> 0` of `measure/gz33w` from the
work folder (`setup.sh` writes `names-67.txt`; copy `names-pass.txt`
there).
