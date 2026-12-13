## GZ31r: the sign of a texel buffer, the span of an unreadable view, and the `e5b9g9r9` copies (card #2120)

Codes `R1` to `R6` belong to this section. Its sources are the review note
F3 of #2113 and the review note of #2112. No Apple file is in the repo or
in CI (C2). The card ran on lavapipe only, in the container of MD15: no
host GPU and no lock.

- **R1. The texel buffer is known by its count, not by its width.** GZ31p
  took any linear 2D image of 16,384 elements a row as a texel buffer
  (`WrittenImage::texel_buffer`) and read its unmapped pages as zero, so a
  real image of that width with a page that did not map read zero where
  the fault should be named. Mesa's Vulkan driver keeps a storage
  descriptor as a texture and then a PBE (`hk_storage_image_descriptor`),
  and a buffer view's texture names its count of elements in
  `Buffer size (sw)` (`hk_buffer_view.c`). An image view's texture leaves
  that word zero when it is not extended (`hk_image_view.c`). The PBE of a
  texel buffer and the PBE of a real image of that width are the same
  fields. So `draw::slot_descriptors` now keeps the address that each
  slot's descriptor was read from. For a written image,
  `WrittenImage::buffer_elements` reads the texture descriptor 24 bytes
  before the PBE and takes its count when that texture is a texel buffer's
  (`texture::buffer_elements`, the test of GZ28r's `read_span`) of the same
  address, format, width and height. A loaded image takes its count from
  its own texture. `ImageUse::elements` carries the count, and
  `image_span` reads and writes back that many elements. Every other image
  is read whole, and an unmapped page of it fails the job by name.
  `vulkan::mapped_prefix` is gone.
- **R2. An unreadable view spans to the end of memory.** In
  `WrittenImage::aliases` a view whose layout cannot be read had a span of
  one byte, so it missed a view of the same level that starts later in its
  memory. It now spans from its address to the end of the address space.
  The cost of an alias found by mistake is a wait and a new read. The cost
  of an alias that is missed is a lost write. `from_texture` and
  `decode_written` refuse such a layout first, so no case reaches it.
- **R3. The cause of `image.queue_transfer.2d.16x15x16.e5b9g9r9_ufloat_pack32`.**
  All 15 `queue_transfer` cases of `e5b9g9r9` fail on lavapipe. The
  `b10g11r11` and `r32_uint` cases of each extent pass. dEQP fills the
  buffer with random bytes (`fillRandomNoNaN` has no case for the format),
  copies it into the image and back, and compares the bytes. Mesa copies
  the format through floats (`hk_cmd_meta.c`: `canonical_format_pipe`
  keeps `R9G9B9E5_FLOAT`, "minifloat formats are the unfortunate
  exception"). A word whose largest mantissa lacks its top bit holds values
  that a smaller exponent also holds, and the store writes the smaller
  exponent. The values come back, but the bits do not. Mesa's own CI lists
  all 15 cases as expected failures on the chip
  (`src/asahi/ci/asahi-agx2-fails.txt` at Mesa `fec8830e9`). The model
  does what the chip does, so this is not a fault and has no fix.
- **R4. Tests.** `image_tests::a_texel_buffers_count_is_read_from_the_texture_beside_its_pbe`
  covers the count, a real image of the same width (no count), a count
  that the height does not hold, and the texture of another image.
  `image_tests::a_view_whose_layout_cannot_be_read_aliases_each_view_after_it`
  covers R2. On a device, `render_tests::a_kernel_reads_and_writes_a_texel_buffer_whose_last_row_does_not_map`
  now writes the count in the texture beside the PBE, as Mesa does.
  `render_tests::a_real_image_as_wide_as_a_texel_buffer_is_read_whole` runs
  the same kernel on the same image with no count. The job fails and names
  the image, and no byte of guest memory changes. `vmlab-hv-agx`'s
  `texel_tests::a_shared_exponent_word_comes_back_in_its_canonical_form`
  shows R3's re-encoding. The tests of `apple::agx` on lavapipe in the
  container (`b2120-devlvp.sh apple::agx`, on `12bde221d`): 440 passed, 0
  failed, 1 ignored.
- **R5. The rerun.** On `0070ec27b` (R1, R2 and the test of R3 on
  `next` at `27cef2db6`), on helios on 2026-12-12, in
  `/home/vmlab/src/stc/b2120` (the assets copied from `b2114/assets`), on
  lavapipe (Mesa 26.3.1) in its container. GZ31o's 192 cases
  (`measure/gz31o/cases.txt`): 130 of 131 `image` cases pass, and all 61
  `synchronization` cases pass. The one failure is R3's case, as after
  GZ31o. GZ31p's cases (`measure/gz31p/cases-image.txt` and
  `cases-spirv_assembly.txt`): 29 of 29 and 2 of 2 pass, and no line names
  a refusal. The only warning is the 2.3 s job of the fp16 `opfma` case,
  as in GZ31p. The runs took 337 s, 168 s, 157 s and 79 s. The lines are
  in `measure/gz31r/lavapipe-gz31o-<group>.txt.gz` and
  `lavapipe-gz31p-<group>.txt.gz`.

  ```
  GZ28_DIR=/home/vmlab/src/stc/b2120 GZ28_LAVAPIPE=1 GZ28_NAMES=$PWD/hv/docs/plans/phase-asahi/measure/gz31o/cases.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0
  GZ28_DIR=/home/vmlab/src/stc/b2120 GZ28_LAVAPIPE=1 GZ28_CASES=$PWD/hv/docs/plans/phase-asahi/measure/gz31p/cases-image.txt \
    hv/docs/plans/phase-asahi/measure/gz28/run.sh image 0 100000 1
  ```

  The run of the 45 `queue_transfer` cases of `e5b9g9r9`, `b10g11r11` and
  `r32_uint` in each class and extent (R3) is on `12bde221d`: all 15 of
  `e5b9g9r9` fail, and the 30 others pass.
- **R6. Nothing was measured on a GPU.** This card did not use the host
  GPU.

