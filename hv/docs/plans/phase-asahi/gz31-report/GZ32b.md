## GZ32b: an image write and an image load through a state slot that a state store fills at a computed offset (V10 of GZ31v, card #2143)

Codes `B1` to `B8` belong to this section. `V9` and `V10` are those of
GZ31v. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

- **B1. The cases.** The 9 cases of V9 whose line was "a storage image of
  state slot N, which no state store fills" (8 fragment shaders) or "no
  texture word and no state store names state slot N" (1 kernel), in
  `measure/gz32b/cases-binding_model.txt`.
- **B2. Before.** On helios on 2026-12-13, in the work folder
  `/home/vmlab/src/stc/b2143`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, `vulkan-swrast 1:26.3.1-3`), at `20eba270c` (the
  `next` the card started from, `4c5c91f7e`, and the case list), with the
  assets of `/home/vmlab/src/stc/gpu-assets` copied: all 9 fail, each with
  its line of V9 (`measure/gz32b/lavapipe-before-binding_model.txt.gz`).
- **B3. The cause, from the debug log of the kernel.** The preamble of
  `sets4.unifindexed...comp.noia.8` loads an index (`load r0, du0, 61`),
  computes an offset from it (`imul r0, r0, 48`, `iadd r1, r0, 120`) and
  copies the PBE descriptor there into a state slot (`load ts0, du2, r1`);
  the next state store does the same at `r0 + 24` into `ts1`. The main
  part writes both slots by `imgw`, beside two slots at constant offsets.
  `bindless::find` took such a store as GZ28v's (the slot keeps its key),
  but only a sample of the slot read that key. The device then looked for
  the slot's descriptor among those read before the draw
  (`compute::image_slots`, `draw::storage_images`), where it is not.
- **B4. The fix.** An `imgw` through such a slot takes the path of an
  `imgw` whose PBE descriptor is at a computed offset (GZ31z):
  `imgw_computed` takes the key from `KeyFrom::Slot`, the key the store
  kept, so the probe puts it with the tag of the `imgw` and the PBE bit,
  and the real draw or launch writes the image by address of that key,
  counting a miss where no key is the thread's (GX16). The probe form
  keeps such an `imgw` (`Found::imgw_computed`), and a fragment program
  takes it as it takes a spilled render target. An image load (`rw`)
  through such a slot in a fragment program fetches the table's host copy
  of its key, as a load in the memory form at a computed offset does
  (GZ31t). `translate::computed_state_slots` names the slots, and
  `compute::image_slots` leaves them out, so neither a kernel nor
  `draw::storage_images` looks for their descriptors. Tests:
  `computed_tests::an_imgw_through_a_slot_filled_at_a_computed_offset_takes_the_probe_and_its_image`,
  `computed_tests::an_image_load_through_a_slot_filled_at_a_computed_offset_fetches_from_the_table`
  and
  `spill_tests::a_storage_image_through_a_slot_filled_at_a_computed_offset_is_the_probes`.
- **B5. The tag of a key.** After B4 one case stopped at "a sample at a
  computed offset at byte 8208 of its part, past the 8192 a key's tag
  holds". A key's tag now starts at bit 40, not 48, with 13 bits of the
  offset in half words: a part of 16 KiB. A GPU address of the guest's
  user space has 39 bits (`uat::VA_BITS`). The tests of `computed_tests`
  that build tagged keys take the new place.
- **B6. After.** At `c85497dea`, in
  `measure/gz32b/lavapipe-binding_model.txt.gz`: 5 pass and 4 fail. The
  device tests of `apple::agx` on lavapipe (`b2143-unit.sh apple::agx::`)
  at `c85497dea`: 449 passed, 0 failed, 1 ignored; the tests of
  `vmlab-hv-agx`: every binary passed.

| Case (`descriptorset_random.`) | Before | After |
|---|---|---|
| `sets4.unifindexed.noubo.nosbo.nosampledimg.outimgtexlow.noiub.uab.frag.noia.0` | Fail | Pass |
| `sets4.unifindexed.noubo.nosbo.nosampledimg.lowimgnotex.noiub.nouab.comp.noia.8` | Fail | Pass |
| `sets4.unifindexed.ubolimitlow.sbolimitlow.nosampledimg.lowimgnotex.noiub.uab.frag.ialimitlow.2` | Fail | Pass |
| `sets4.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.lowimgnotex.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Pass |
| `sets4.runtimesize.noubo.nosbo.nosampledimg.lowimgnotex.iublimitlow.nouab.frag.noia.0` | Fail | Pass |
| `sets4.runtimesize.ubolimitlow.sbolimitlow.sampledimglow.storageimghigh.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Fail: "the descriptor of a texture at a computed offset at 0x30ff691490: no entry at level 1" |
| `sets8.dynindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` | Fail | Fail: "the descriptor of a texture at a computed offset at 0x30ffb21700: no entry at level 1" |
| `sets8.unifindexed.noubo.nosbo.nosampledimg.storageimghigh.iublimithigh.uab.frag.noia.0` | Fail | Fail: "computed texture 0: a load at a computed offset of the image at 0x2fff390040, which the program also writes (at 0x2fff390080)" |
| `sets8.unifindexed.ubolimitlow.sbolimithigh.nosampledimg.outimgtexlow.iublimithigh.nouab.frag.ialimitlow.0` | Fail | Fail: "computed texture 0: a load at a computed offset of the image at 0x2fff42c900, which the program also writes (at 0x2fff435300)" |

- **B7. The 4 that fail.** Two stop at "no entry at level 1": a computed
  offset that comes from what the program loads, rung 3 of GD18 (U1 of
  GZ31t, GX16), left by design. Two stop at N1 of GZ31t: an image load at
  a computed offset of an image that the same program writes, which the
  table's host copy, made before the draw, cannot serve. A count of the
  bytes the loaded image's elements take, in place of its padded size
  (`c38370d89`, reverted in `c85497dea`), did not change either line: the
  written address is inside the elements of the loaded image, not in the
  padding before a neighbour in the set's memory.
- **B8. The cause for the leader to card.** An image load (`rw`) at a
  computed offset of an image the program also writes (N1 of GZ31t, the 2
  cases of B7): the load by address of each key, as GZ28e loads a slot
  the draw names, in place of the table's host copy.

### Commands

On helios, as vmlab, with the assets at `/home/vmlab/src/stc/b2143/assets`:

```
GZ28_DIR=/home/vmlab/src/stc/b2143 GZ28_LAVAPIPE=1 GZ28_CASES=hv/docs/plans/phase-asahi/measure/gz32b/cases-binding_model.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh binding_model 0 100000 1
```

`b2143-run.sh <log filter>` on helios brings `b2143/src` to the newest
`card-2143` and runs the list; `b2143-unit.sh apple::agx::` runs the
tests of `vmlab-hv-agx` and the device tests of that filter on lavapipe.

