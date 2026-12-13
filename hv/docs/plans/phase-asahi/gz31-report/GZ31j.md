## GZ31j: normalised vertex loads and a vertex shader's image load (K1 and K7's `smpi`, card #2099)

Codes `J1` to `J4` are new and belong to this section. No Apple file is
in the repo or in CI (C2).

- **J1. The normalised formats of a `load`.** `TexelFormat::isa_norm`
  (`texel.rs`) gives `u8norm`, `s8norm`, `u16norm` and `s16norm` as the
  format of one component: an element of 1 or 2 bytes whose one channel
  is a unorm or snorm of 8 or 16 bits. A `load` (`vertex.rs`) reads each
  component of the mask from the next element, as it does for `i8` and
  `i16`, and converts it with the conversion images by address already
  had (`decode_texel`): a unorm channel over its largest value, a snorm
  channel over its largest positive value and at least -1, Vulkan's
  rules. A 16-bit register takes the half float, as for the packed
  formats of GZ28r and GZ31c. `f16` and the other formats that convert
  are still refused by name. Test:
  `a_load_of_a_normalised_format_converts_each_element`
  (`vertex_tests.rs`), the four formats over four vertices with the
  largest, smallest, middle and most negative values, against
  Vulkan's conversions written out in the test, the translated module
  and the model (`TexelFormat::decode`).
- **J2. A vertex shader's storage image load.** The vertex shader of
  `memory.pipeline_barrier.all.8192_vertex_buffer_stride_4` loads a
  storage image through a state slot (an `smpi` marked `rw`). As GZ28e
  did for a fragment shader, the draw now names each storage image of a
  vertex shader's state slots by address (`draw::storage_images`, the
  former `fragment_storage_images`), and the translation reads the texel
  from guest memory (`sample.rs`, and `texel.rs`, whose read by address
  refused every stage but a kernel and a fragment program). A vertex
  shader's `imgw` stays refused by name. Test:
  `a_vertex_shader_loads_a_storage_image_by_address` (`spill_tests.rs`),
  the refusal without the image by address and each vertex's texel with
  it.
- **J3. The assets.** Copied from `b2087/assets`, which card #2087 built
  with `run.sh assets` on 2026-12-12.
- **J4. The rerun.** The 15 cases of the two causes in GZ31f (14 of K1 in
  `pipeline.monolithic.vertex_input`, the `smpi` case of K7 in `memory`)
  were rerun on helios on 2026-12-12 in the work folder
  `/home/vmlab/src/stc/b2099`, on lavapipe in the archlinux container
  (`GZ28_LAVAPIPE=1`, Mesa 26.3.1, MD15), at `452a61824`. No host GPU and
  no lock. All 15 pass. No case logs a line of vmlab-hv at the level WARN.
  84.6 s of case time, the slowest case 7.7 s. The lines are in
  `measure/gz31/gz31j-pipeline.monolithic.txt.gz` and
  `measure/gz31/gz31j-memory.txt.gz`.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| memory.pipeline_barrier | 1 | 1 | 0 |
| pipeline.monolithic.vertex_input | 14 | 14 | 0 |
| **all** | 15 | 15 | 0 |

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 14 names> measure/gz28/run.sh pipeline.monolithic
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 1 name> measure/gz28/run.sh memory
python3 measure/gz28/table.py measure/gz31/gz31j-pipeline.monolithic.txt.gz 3
```

