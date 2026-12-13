## GZ33e: one image in two formats in a launch (C1 of GZ33d, card #2224)

Codes `E1` to `E6` belong to this section. Its source is C1 of GZ33d
(#2217). No Apple file is in the repo or in CI (C2). The card ran on
lavapipe only, in the container of MD15: no host GPU and no lock.

**Result.** The 36 cases of C1, all
`sparse_resources.image_sparse_residency.mutable.*`, pass on lavapipe,
in one start of `deqp-vk` and again one start a case. In GZ33d all 36
failed, in one start and alone.

- **E1. The cause.** A kernel of these cases reaches one mutable-format
  image through descriptors of two formats of one texel size (for
  example `r16g16_sint` and `r32_uint`). The renderer held one host
  storage image a view, with one format, and refused the second
  descriptor: "two descriptors of one launch name it with two layouts or
  formats" (`vulkan_kernels.rs`). A load of such an image had a second
  fault before it reached the renderer: `compute::translate` served a
  load from the written descriptor of the same address and level, so the
  load converted its texels in the written view's format.
- **E2. One host image, a view a format.** Two image uses of one launch
  name the same texels when their address, level, dimension and layout
  are equal (`WrittenImage::same_texels`). The layout holds the bytes of
  a texel, so the two formats have one texel size, and Vulkan calls such
  uncompressed formats compatible. When the uses of a dispatch name the
  same texels in two storage formats, the host image is made with
  `VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT`, and each format gets its own
  view of it (`HostImage::views`), checked for `STORAGE_IMAGE` first
  (GH10). The upload, the download and the write-back copy bytes and do
  not change. Two uses that differ in anything but the format are still
  refused by name ("two descriptors of one launch name it with two
  layouts"). An image held from an earlier launch in one format is still
  written back and dropped before a launch that names it in another
  (GZ31o), so the image made then is mutable from the start.
- **E3. A load keeps its format.** A load is served from the written
  descriptor of its address and level only when both have the same
  storage format. Otherwise the load is an image use of its own, which
  E2 serves from the same host image.
- **E4. Tests.**
  `render_tests::a_kernel_reads_and_writes_one_image_through_views_of_two_formats`
  runs Mesa's `load_store` kernel with texture slot 0 as `r16g16_uint`
  and PBE slot 3 as `r32_uint`, both at one 16 by 16 GPU-tiled image,
  imported and through GD4's copies. Each texel comes back as the low
  half of the guest's word, read in the load's format, and no byte past
  the image changes. By the code, without E3 the load would read the
  whole word through the written view, and with E3 but not E2 the
  renderer would refuse the launch. Neither was run.
  `image_tests::views_of_two_formats_of_one_texel_size_name_the_same_texels`
  checks `same_texels` for `r32_uint` and `r16g16_snorm` and against
  another level, address, dimension and layout. Both pass on lavapipe in
  the container (`measure/gz33e/devlvp.sh`), with the 481 device tests of
  `apple::agx` (0 failed).
- **E5. The rerun.** The 36 cases (`measure/gz33e/names-c1.txt`) ran on
  helios on 2026-12-13, in `/home/vmlab/src/stc/b2224`, on lavapipe in
  its container (`vulkan-swrast` and `mesa` 1:26.3.1-3,
  `vulkan-icd-loader` 1.4.363.0-1), the code at `8c59b3ea5`. The assets
  are a copy of `gpu-assets` with the image of `deqp-vk` of GZ33d
  (`b2217/assets/deqp`), whose case lists name the group
  `sparse_resources`. One start of `deqp-vk` (`GZ28_BATCH=0`): 36 Pass, in
  114 s of wall time. One start a case (`GZ28_BATCH=1`): 36 Pass, in
  153 s. No case lost its result and no line was cut. The only line of
  vmlab-hv past the start's own is one call of 1.8 s on a vCPU thread,
  the first build of a kernel. The lines are in
  `measure/gz33e/gz33e-batch0.txt.gz` and `gz33e-batch1.txt.gz`.

| Cases | GZ33d, one start | GZ33d, alone | GZ33e, one start | GZ33e, one start a case |
|---|---|---|---|---|
| `image_sparse_residency.mutable.*` (36) | 36 Fail | 36 Fail | 36 Pass | 36 Pass |

- **E6. What stays.** The other 19 `mutable` cases of the GZ33d sample
  were NotSupported and did not run again. C2 to C10 of GZ33d are not
  changed. The case lists of GZ33d's image are in the commit
  `3f8f51871` of #2217, which is not in `next` yet. This card did not
  rebuild the image: it used GZ33d's.

### Commands

```
GZ28_LAVAPIPE=1 GZ28_BATCH=<0|1> GZ28_TIMEOUT=3600 GZ28_DIR=/home/vmlab/src/stc/b2224 \
  GZ28_NAMES=<checkout>/hv/docs/plans/phase-asahi/measure/gz33e/names-c1.txt \
  hv/docs/plans/phase-asahi/measure/gz28/run.sh sparse_resources 0 '' 1
```

On helios, `b2224-setup.sh` makes the work folder, the clone of the
branch and the copy of the assets. `b2224-rerun.sh <batch> <tag>`
(`measure/gz33e/rerun.sh`) runs the command above. `b2224-devbuild.sh`
builds the test binary of `vmlab-hv-devices`, and `b2224-devlvp.sh
<filter> <tag>` (`measure/gz33e/devlvp.sh`) runs its tests on lavapipe.
