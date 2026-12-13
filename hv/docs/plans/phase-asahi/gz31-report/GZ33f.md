## GZ33f: sparse residency on an image load, and sparse memory aliasing (C2 and C6 of GZ33d, card #2225)

Codes `E1` to `E6` belong to this section. Its sources are C2 and C6 of
GZ33d. No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

**Result.** Both causes are fixed, each with a test. The 9 cases of C2
and the 5 of C6 pass, one start of `deqp-vk` a case, and each case of
C6 also passes in a boot of its own. GZ33d's reading of C6 was wrong:
the three cases that passed alone do not depend on the cases before
them. All five fail and pass by chance, from one cause (E3).

- **E1. C2, the cause.** Mesa's Vulkan driver puts a texture descriptor
  in sparse mode only for a level before the mip tail
  (`hk_image_view.c`: "the mip tail is always resident"). The storage
  view of a level in the mip tail names its image directly, so the device
  takes a kernel's load of it as the load of a storage image
  (`Bindings::image_loads`, or by address), not as the fetch of a sampled
  texture through its page table (#1890). That path refused the sparse
  form: `smpi: sparse on a load of a written image`. Every
  `shader_intrinsics.*_sparse_read.*` case has such a level (a view of
  each level is loaded), and the channel error of that launch lost the
  whole command buffer, so the case failed at `mipmap=0`.
- **E2. C2, the fix.** The load of a storage image in the sparse form
  reads its texel as before and writes the residency code 0, resident,
  in the element after the four components (`Tx::put_loaded`,
  `translate/image.rs`). The chip writes a code from a page table only for
  a descriptor in sparse mode, and every page of a mip tail the model
  reads is bound. Such a load takes no residency block
  (`residency_slots` in `translate/mod.rs` leaves out a slot the device
  names by address or as a storage image), because the device has no
  sampled texture to make a block from. A mask other than `xyzw` is
  refused by name, as for a sample. The test
  `kernel_tests::the_sparse_form_of_a_storage_image_load_is_resident`
  runs the fetch of the sparse corpus with `rw` set as a kernel on the
  executor. The element after the texel holds 0 where `ldimm` left
  `0x12345`, the texel is the image's, and the translation has no
  residency block.
- **E3. C6, the cause.** `image_sparse_memory_aliasing` binds one memory
  to two sparse images. In one compute job it copies a buffer into the
  first image, stores into the second through a kernel, and copies the
  first image back. The job holds one host storage image for each view,
  found by its GPU address (`vulkan_kernels.rs`), and GZ31o's check of
  other views (`WrittenImage::aliases`) compares GPU addresses. The two
  views are at two addresses on the same guest pages, so the job held
  both. The wait before the read-back wrote both back to guest memory in
  the order of a `HashMap`, which is random for each process. When the
  copy was written back last, its stale texels replaced the stores, a
  wrong result with no line. Whether a case passes is chance, not the
  cases before it. On the code of E2, with
  `VMLAB_HV_LOG=info,vmlab_hv_devices::apple::agx=trace`, 4 of the 5
  cases failed in one boot, and each of the first two failed in a boot
  of its own.
- **E4. C6, the fix.** A launch with a storage image at another address
  whose bytes are on a guest page of an image the job holds waits and
  forgets the job's images first, as GZ31o's other views do
  (`compute::shares_pages`, `aliases_held`). The pages of each view are
  its bytes from its address through its level, translated page by page
  through the UAT. A page that does not map is left out. A view whose
  layout cannot be read, or past 512 MiB, is taken to share pages (GR8).
  Two sparse images whose unbound pages map one scratch page share it
  too, which costs a wait and nothing else. The test
  `cdm_tests::a_launch_with_an_image_on_the_pages_of_a_held_image_follows_its_write_back`
  maps a second address onto the page of a held image. The launch there
  follows a wait and a forget, and a third image on a page of its own
  needs neither.
- **E5. The reruns.** On helios on 2026-12-14, in
  `/home/vmlab/src/stc/b2225` (the assets copied from `gpu-assets`), on
  lavapipe in its container (`vulkan-swrast` and `mesa` 1:26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), one start of `deqp-vk` a case
  (`GZ28_BATCH=1`). The lines are in `measure/gz33f/`.

| Run | Code | Cases | Pass | Fail | File |
|---|---|---|---|---|---|
| C2 and C6 | E2 only (`d59112fe4`) | 14 | 13 | 1 (`2d.r12x4_unorm_pack16`) | `e2-c2c6.txt.gz` |
| C6, trace log | E2 only | 5 | 1 | 4 | `e2-c6-trace.txt.gz` |
| C6, trace log | E2 and E4 (`930ee4c3d`) | 5 | 5 | 0 | `e4-c6-trace.txt.gz` |
| C2 and C6 | E2 and E4 | 14 | 14 | 0 | `e4-c2c6.txt.gz` |
| Each case of C6 in a boot of its own | E2 and E4 | 5 | 5 | 0 | `e4-c6-alone.txt.gz` |
| `sparse_resources` sample of GZ33d (one in 64, one start) | E2 and E4 | 298 | 95 | 36 | `e4-sample.txt.gz` |

- **E6. The sample.** The 298 cases of GZ33d's `sparse_resources` sample ran
  again on the code of E2 and E4 (`measure/gz33f/alone.sh`, one start of
  `deqp-vk`): 95 Pass, 36 Fail and 167 NotSupported, where GZ33d had 81,
  50 and 167. The 14 cases of C2 and C6 in the sample pass, and no other
  case changed its result. The 36 failures are all
  `image_sparse_residency.mutable.*`, C1 of GZ33d, which card #2224
  works on.

### Commands

On helios, as vmlab, `measure/gz33f/setup.sh` (`b2225-setup.sh`) makes
the work folder, the clone of the branch and the copy of the assets.
Then:

```
b2225-rerun.sh names-c26.txt <tag>        # measure/gz33f/rerun.sh: C2 and C6, one start a case
GZ28_LOG=info,vmlab_hv_devices::apple::agx=trace b2225-rerun.sh names-c6.txt <tag>
b2225-alone.sh                            # measure/gz33f/alone.sh: each case of C6 in its own boot, then the sample
```

`names-c26.txt` is `measure/gz33f/names-c2.txt` and `names-c6.txt` one
after the other.
