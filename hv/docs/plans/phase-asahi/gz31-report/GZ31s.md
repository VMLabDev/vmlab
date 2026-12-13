## GZ31s: a descriptor offset that the preamble computes in `smpi` and `smpf` (S1 of GZ31h, card #2125)

Codes `U1` to `U5` belong to this section; `S1` to `S8` are those of
GZ31h. No Apple file is in the repo or in CI (C2).

- **U1. The cause.** Mesa's Vulkan driver hoists a sample whose descriptor
  index is uniform into the preamble: the preamble computes the offset into
  the descriptor set from a uniform and samples in the memory form there
  (`smpi` of a texel buffer, `smpf` of a texture), with the base in a
  uniform pair. `bindless::find` took a computed offset of the memory form
  in the main part only (rung 2, GZ24) and a computed state store (GZ28v),
  and refused a sample of the preamble by the line of S1.
- **U2. The fix.** The translated preamble runs in each thread of the
  module, as GZ28v's state stores do, so such a sample takes rung 2 as one
  of the main part does. `Found::computed` is keyed by the part and the
  offset and keeps the instruction; `sample.rs` takes the key of a sample
  of either part from the base and the offset register, the probe puts it
  into its set, and the real draw or launch samples or fetches the element
  of the table that holds it. A refusal without a probe names the
  instruction and its part ("a texture at an offset that the preamble
  computes, and the draw ran no probe"). Vertex and fragment shaders and
  kernels take the same path.
- **U3. The tests** (`computed_tests.rs`):
  `a_sample_of_the_preamble_at_an_offset_the_preamble_computes_takes_the_probe`
  (`smpf` and `smpi`, the refusal in all three stages and the keys of the
  probe), `the_real_draw_takes_the_texture_of_a_preamble_sample_from_its_table`
  (a sample and a fetch take their table element, a key the probe did not
  see counts a miss) and
  `a_kernel_takes_a_preamble_sample_at_an_offset_the_preamble_computes`.
  `bindless_tests.rs`'s refusal of such a sample became
  `a_sample_in_memory_at_an_offset_the_preamble_computes_takes_the_probe`.
- **U4. The rerun.** The 184 cases whose first line in GZ31h was S1's
  (183 of `binding_model`, 1 of `robustness`) were rerun on lavapipe in the
  container (MD15) on helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2125`, on the code at `79c3f4519` (the fix; the
  later commits only format and rename tests), with the assets of
  `/home/vmlab/src/stc/gpu-assets` copied, by
  `GZ28_LAVAPIPE=1 GZ28_NAMES=<the names> measure/gz28/run.sh <group>`
  (lavapipe of `vulkan-swrast 1:26.3.1-3`). 91 Pass and 93 Fail; no case
  logs S1's line now, none was without a result and no line was cut by
  the kernel. Case time 346 s, the slowest case 5.8 s
  (`shader_access.primary_cmd_buf.bind.uniform_texel_buffer.tess_eval.multiple_descriptor_sets.multiple_contiguous_descriptors.offset_zero`).
  The lines are in `measure/gz31/gz31s-lavapipe.txt.gz` (the `@H` lines
  at the level INFO that are not channel errors left out, as GZ31 did).
- **U5. What the 93 failures stop at now.** Each is a later cause that S1
  hid, all of them causes GZ31h named already or limits of rung 2's one
  table (below). None is a wrong result without a line.

| Group | Cases | Pass | Fail |
|---|---|---|---|
| binding_model.descriptorset_random | 91 | 13 | 78 |
| binding_model.mutable_descriptor | 57 | 42 | 15 |
| binding_model.shader_access | 35 | 35 | 0 |
| robustness.buffer_access | 1 | 1 | 0 |
| **all** | 184 | 91 | 93 |

| First line of vmlab-hv (with or without the `channel error` prefix) | Cases | Groups |
|---|---|---|
| draw N: the fragment shader at X: preamble offset X: smpi: rw outside a fetch of a kernel (S2) | 29 | `descriptorset_random` 29 |
| draw N: the fragment shader at X: a storage image of state slot N, which no state store fills (S6) | 22 | `descriptorset_random` 22 |
| the kernel of the launch at X: no texture word and no state store names state slot N (S6) | 19 | `mutable_descriptor` 15, `descriptorset_random` 4 |
| draw N: the fragment shader at X: main offset X: smpi: rw outside a fetch of a kernel (S2) | 6 | `descriptorset_random` 6 |
| draw N or the kernel of the launch at X: the descriptor of a texture at a computed offset at X: no entry at level N (S6) | 9 | `descriptorset_random` 9 |
| the kernel of the launch at X: textures at computed offsets of two classes, Sint and Float (or Float and Sint), which one table of one image type does not hold | 3 | `descriptorset_random` 3 |
| draw N: the fragment shader at X: main offset X: smpi: the table of computed textures sampled as two kinds of image | 2 | `descriptorset_random` 2 |
| draw N or the kernel of the launch at X: main offset X: imgw: a PBE descriptor from the heap with no image by address | 3 | `descriptorset_random` 3 |

The last three are new to the sample: rung 2 keeps one table of one image
type and one class per module (GZ24), and a `descriptorset_random` shader
that indexes sampled images of two classes or two types by computed
offsets is refused by name. A PBE descriptor from the heap at an offset no
trace knows (GZ16e) is refused by the `imgw`.

```
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 183 names> measure/gz28/run.sh binding_model
GZ28_LAVAPIPE=1 GZ28_DIR=<work folder> GZ28_NAMES=<the 1 name> measure/gz28/run.sh robustness
```

The names are the cases of `gz31h-binding_model.txt.gz` and
`gz31h-robustness.txt.gz` whose first `@H` line holds "a descriptor
offset that the preamble computes".

