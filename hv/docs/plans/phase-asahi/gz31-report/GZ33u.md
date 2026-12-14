## GZ33u: the bits of `e5b9g9r9` written or copied by a kernel, and a written linear image with mipmaps (K5 and K3 of GZ33n, card #2259)

Codes `U1` to `U7` are new and belong to this section. No Apple file is
in the repo or in CI (C2).

**Result.** Neither cause is a fault of the model, and the card changes
no model code. K5: the model's encode and decode of `e5b9g9r9` are
right. Where a copy's word differs from its source, the model wrote the
canonical word of the same values (U2, U3). Mesa's own CI lists both
cases as expected failures on the chip (U4). K3: the card's assumption
does not hold. The 24 bytes read as a PBE descriptor are a buffer's
descriptor at a wrong key of GD18's probe, which is K1. They are not a
linear image with mipmaps, and Mesa never writes one (U5). Modelling
one would write an image over a buffer descriptor's target. The refusal
stays. Two tests pin both findings (U6). The 4 cases still fail on
lavapipe, as before, for the reasons below (U7).

- **U1. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2259`, on lavapipe in the container (MD15,
  `vulkan-swrast` and `mesa` 26.3.1-3), one start of `deqp-vk` a case
  (`GZ28_BATCH=1`), with the assets copied from
  `/home/vmlab/src/stc/gpu-assets`. No host GPU was used. The
  measurement patch `measure/gz33u/dump.patch` (not in the product) is
  GZ33a's patch for `R9G9B9E5`. It logs the words of each image of a
  kernel that touches an `e5b9g9r9` image, of each texture of
  `b10g11r11` or `e5b9g9r9` that such a kernel samples, and of the
  written image again as the next job finds it. In `read_table` it also
  logs the 24 bytes at each PBE key of the probe, with the 96 bytes on
  each side and every key of the table. The runs are `dump` on
  `32a6d6083` and `dump2` on `c1553ec12`, which also dumps a sampled
  `e5b9g9r9` texture.
- **U2. The copy** `api.copy_and_blit.core.image_to_image.all_formats.color.2d_to_2d.b10g11r11_ufloat_pack32.e5b9g9r9_ufloat_pack32.optimal_general`.
  Mesa's copy runs four launches, one for each region. Each launch
  samples the source as floats, rebuilds the source word from them
  (`fadd h, -0.0` and `and`), and stores that word through an
  `rgb9e5` tile store. The store takes values, not bits. So the
  destination holds the canonical word of the source word read as
  `e5b9g9r9`: the least shared exponent that holds the largest channel.
  Of the 1,024 texels that the regions write, 1,008 have the bits of a
  source word and 16 have the canonical word of a source word. Each of
  the 16 has the same three values as its source word, with other bits,
  for example `40100a01` to `14028040` (1, 5 and 4 at exponent 0x08
  against 64, 320 and 256 at exponent 0x02). Of the 4,096 source words,
  95 are not canonical. No written texel is anything else
  (`measure/gz33u/e5-lavapipe.txt`, made by `e5.py`).
- **U3. The transfer** `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`.
  dEQP fills a buffer with random words, copies it into the image and
  back, and compares the bytes (R3 of GZ31r). The copy into the image
  loads the buffer with an `rgb9e5` load (values) and stores with an
  `rgb9e5` tile store. The copy back samples the image. All 65,536 words
  of the image as the copy back samples it are canonical. Of 100,000
  random words, 12,133 are not canonical, so about 12 % of the buffer
  comes back with other bits and the same values. The buffer itself is
  not dumped. The source and result bits of U2 show the same step.
- **U4. Mesa's expected failures.** `src/asahi/ci/asahi-agx2-fails.txt`
  at Mesa `fec8830e9` (26.3.1) lists both cases as `Fail`: the copy at
  line 203 (with the other three layouts and the `2d_to_3d` copies of
  the same pair), and the transfer at line 682 (with all 15
  `queue_transfer` cases of `e5b9g9r9`). The model does what the chip
  does. GZ33a's A5 holds: the decode is exact on every IEEE host, and
  the format has no NaN, no infinity and no denormal result, so it needs
  no integer form.
- **U5. K3 is K1.** Both `descriptorset_random` cases
  (`sets4.dynindexed...outimgtexlow.noiub.nouab.frag.ialimitlow.7` and
  `sets4.runtimesize...outimgtexlow.noiub.uab.frag.noia.4`) read, at
  the PBE key that is refused, the words `0`, `0x2ffff6c980` and `4`
  (the first case) and `4`, `0x2ffff6c500` and `4` (the second): a
  buffer's address and its size of 4, among other buffer descriptors of
  the same form. Read as a PBE, bits 100 to 103 of the address are
  `Level` 2 of a linear image, hence "a linear image with mipmaps". In
  the second case, the probe's three PBE keys are 48 bytes apart, and
  the other two hold texel buffers' PBE descriptors (a linear 2D image
  16,384 texels wide, level 0, one level). The refused key is one slot
  of 48 bytes before them. That is an index of -1, which the probe
  computes from a value it loaded as zero (K1 of GZ33n, GD18's probe).
  The first case has one good PBE key in one set and the refused key in
  another. Mesa writes no linear image with mipmaps: `ail_make_miptree`
  asserts one level of a linear layout, and `hk_buffer_view.c` writes
  `Level` 0 and one level. The lines are in
  `measure/gz33u/dump-lavapipe.txt`.
- **U6. Tests.**
  `translate::vertex::tests::a_load_of_rgb9e5_gives_the_values_whose_store_is_the_canonical_word`
  (`vmlab-hv-agx`) loads the least value (2^-24), the largest (65408),
  zero and the four measured source words of U2 through the module on the
  executor and through the model. Both give the same values, and the
  model's store gives the word that the copy wrote on lavapipe.
  `apple::agx::image_tests::a_buffer_descriptor_read_as_a_pbe_is_a_linear_image_with_mipmaps_refused`
  (`vmlab-hv-devices`) decodes the measured buffer descriptor as a PBE,
  which is refused by name with `Level` 2, and the texel buffer's PBE of
  the same draw, which decodes to a linear image of level 0. Both pass on
  helios (`stc run card-2259`, on `b76e7685c`).
- **U7. The rerun.** The 4 cases on `b76e7685c` with no patch, one
  start a case, on lavapipe in the container. The results are in the
  table (`final` of `b2259/reruns.txt`: 138 s, 95 s and 110 s of wall
  time). No case gave NoResult. All 4 fail as in GZ33n: K5's two with no
  line of vmlab-hv but the WARN of the first job's long call,
  K3's two with the same refusal.

| Case | GZ33n (RADV) | This card (lavapipe) | Cause |
|---|---|---|---|
| `api...b10g11r11_ufloat_pack32.e5b9g9r9_ufloat_pack32.optimal_general` | Fail | Fail (`CopiesAndBlitting test`), no line | U2, Mesa's expected failure |
| `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32` | Fail | Fail (`Transfer queue test`), no line | U3, Mesa's expected failure |
| `binding_model...dynindexed...ialimitlow.7` | Fail | Fail (`failures=67`), the refusal | U5, K1 |
| `binding_model...runtimesize...noia.4` | Fail | Fail (`failures=70`), the refusal | U5, K1 |

For the leader: K3 joins K1 and K2 (one look at GD18's probe of a
computed descriptor offset). Its count is then 63 + 2 = 65 cases. K5
has no fix: the chip fails the same way.

### Commands

On helios, as vmlab, `b2259-setup.sh <commit>` (`measure/gz33u/setup.sh`)
puts the commit in `b2259/src` and copies the assets.
`b2259-rerun.sh <commit> <tag> [patch]` (`measure/gz33u/rerun.sh`) runs
the 4 cases of `names-api.txt`, `names-image.txt` and
`names-binding_model.txt` with `GZ28_LAVAPIPE=1 GZ28_BATCH=1
GZ28_PRINT=1`, with `dump.patch` applied when `patch` is given, and adds
a line to `b2259/reruns.txt`. The analysis takes a run's `.txt`:

```
python3 hv/docs/plans/phase-asahi/measure/gz33u/e5.py <work folder>/results/lavapipe-api-0-<time>.txt
python3 hv/docs/plans/phase-asahi/measure/gz33u/e5.py <work folder>/results/lavapipe-image-0-<time>.txt
```
