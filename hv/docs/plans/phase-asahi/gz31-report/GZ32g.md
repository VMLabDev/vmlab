## GZ32g: a load at a computed offset of an image the same program writes, by address (B8 of GZ32b, N1 of GZ31t, card #2152)

Codes `G1` to `G6` belong to this section. `B7` and `B8` are those of
GZ32b, `Z5` and `Z8` those of GZ31z. No Apple file is in the repo or in CI
(C2). The card ran on lavapipe only, in the container of MD15: no host
GPU and no lock.

- **G1. The cases.** The 2 of B7 that stop at N1 of GZ31t and the 2 of
  Z5 (`measure/gz32g/cases-binding_model.txt`). The rung-3 cases (U1 of
  GZ31t, GX16) are left as they are.
- **G2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2152`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`, `mesa 1:26.3.1-3`,
  `vulkan-icd-loader 1.4.363.0-1`), at `78290f9c1` (the `next` the card
  started from, `0bd8bee1b`, and the case list), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied: all 4 fail with the refusal of
  Z5, "a load at a computed offset of the image at X, which the program
  also writes" (`measure/gz32g/lavapipe-before-binding_model.txt.gz`).
- **G3. The fix.** A texture of a draw's table whose image holds an
  address the fragment program writes by address (`draw::written_images`)
  is now also an image by address, at a slot from
  `translate::COMPUTED_LOAD_SLOT` (`draw::computed_loads`), and the key of
  that texture goes to the translation with its slot
  (`Bindings::computed_loads`). The table keeps the key of each texture
  (`Table::keys`). In the real draw a load (`rw`) at a computed offset
  fetches the table's element as before, and then, a selection on the key
  for each key of its tag that is named by address, reads the texel from
  guest memory (`Tx::load_computed_by_address`, through the read of
  GZ28e, `Tx::texel_by_address`), so it sees what the program wrote
  before it. A sample of such an image still reads the table's copy.
  `draw::table_parts` refuses by name, as before, a load of a written
  image whose key has no image by address: a texture that is no image by
  address (`WrittenImage::from_texture` or `address_image` refuses it), or
  one past `translate::MAX_COMPUTED_LOADS` (64). A kernel keeps T5 of
  GZ31t. Tests:
  `computed::tests::a_computed_load_of_an_image_the_program_writes_reads_the_written_texel`
  (a fragment program writes 7 by an `imgw` at a computed offset, loads
  the texel at a computed offset and writes it again: the table's copy,
  0x55, without the key by address, and 7 with it; a key of the table
  that is not named reads the copy) and
  `probe_set_tests::a_computed_load_of_an_image_the_program_writes_reads_it_by_address`
  (the slot and the key of the written texture only, no refusal with it,
  the refusal without it, and the limit of 64).
- **G4. After.** At `5f8f0be20`, in the same container: 3 of the 4 pass
  (`measure/gz32g/lavapipe-binding_model.txt.gz`). The fourth,
  `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimitlow.5`,
  now passes the load and stops later, at "computed texture 2: a Texture
  whose Channels is 0x30": a `runtimesize` case whose descriptor offsets
  come from what the program loads, the line Z9 of GZ31z takes to be rung
  3. In the run of G5 the same case stops at "a Texture whose Swizzle G
  is 0x6" of the same computed texture 2: the bytes at that key differ
  from run to run, as those of a key that names no descriptor do. 22.7 s of case time; the slowest case 17.4 s,
  `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.*`, one job
  of 16.8 s on the host (it failed at once before), with helios under a
  load average of about 30.

| Case (`descriptorset_random.`) | Before | After |
|---|---|---|
| `sets4.runtimesize.ubolimitlow.sbolimitlow.nosampledimg.lowimgsingletex.noiub.nouab.frag.ialimitlow.5` (Z5) | Fail: Z5 | Fail: "a Texture whose Channels is 0x30" (rung 3) |
| `sets8.unifindexed.ubolimitlow.sbolimitlow.nosampledimg.outimgtexlow.noiub.uab.frag.ialimithigh.0` (Z5) | Fail: Z5 | Pass |
| `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` (B7) | Fail: Z5 | Pass |
| `sets8.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` (B7) | Fail: Z5 | Pass |

- **G5. The 50 cases of Z8**, at `5f8f0be20`, in the same container, in
  one start of `deqp-vk`: 22 pass and 28 fail, where Z8 had 21 and 29
  (`measure/gz32g/lavapipe-gz31z-binding_model.txt.gz`). The one change
  is the Z5 case of G4 that passes; no case that passed fails. 37.1 s of
  case time, the slowest case 3.1 s (U4's). No case was without a result
  and no line was cut by the kernel.

| First line of vmlab-hv of a failure | Z8 | G5 |
|---|---|---|
| draw N: the descriptor of a texture at a computed offset at X: no entry at level N (U1 of GZ31t) | 18 | 18 |
| the kernel or draw N: the PBE descriptor at a computed offset at X: no entry at level N | 4 | 4 |
| the kernel or draw N, computed texture N: a Texture whose Channels or Swizzle is X, or with bits of byte 8 that no field has | 3 | 4 |
| draw N, computed texture N: a load at a computed offset of the image at X, which the program also writes (Z5) | 2 | 0 |
| draw N: the PBE descriptor at a computed offset at X: a written image: a linear image with mipmaps | 1 | 1 |
| GX16: draw N took 64 sample(s) of textures at computed offsets its probe did not see | 1 | 1 |
| **all** | 29 | 28 |

- **G6. What is left.** No case of the 54 stops at Z5 now. The 28
  failures are all rung 3 (GX16, U1 of GZ31t, Z9 of GZ31z), which the card
  leaves as they are.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2152/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2152 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32g/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

and the same with `GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz31z/cases-binding_model.txt`
for G5. `b2152-run.sh <log filter>` on helios brings `b2152/src` to the
newest `card-2152` and runs the 4 cases, `b2152-lvp.sh <cases> <list>`
runs a case list, and `b2152-sum.py` gives the first line of each case.

