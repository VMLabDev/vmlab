## GZ31k: user clip distances, and the rasterization state behind the failures with no line (card #2100)

Codes `M1` to `M9` belong to this section. No Apple file is in the repo or
in CI (C2). Asahi and Mesa sources were read for facts only (D3), at
`mesa-26.1` (`src/asahi/lib/agx_nir_lower_uvs.c`, `agx_uvs.h`,
`agx_helpers.h`, `src/asahi/vulkan/hk_cmd_draw.c`,
`hk_physical_device.c`, `src/asahi/compiler/agx_nir_lower_cull_distance.c`).
The card is on lavapipe only: every case below ran in the lavapipe
container (MD15), none on the host GPU.

- **M1. User clip distances (13 of the 14 `clipping` failures).** Mesa
  puts the clip distances last in the UVS (`enum uvs_group`: position,
  varyings, point size, layer and viewport, clip distances), one index a
  plane, and names planes 0 to the count less one in the Output Select
  (`clip_distance_plane_N = sizes[UVS_CLIP_DIST] > N`). The renderer now
  reads the count from the Output Select (`draw::clip_planes`; a set of
  planes that is not 0 to n less one is refused by name, as where its
  distances sit is not known), places the layer word and the point size
  before them, and gives the translation the first index and the count
  (`Bindings::uvs_clip`). The vertex module writes each to its element of
  the host's `ClipDistance` (capability `ClipDistance`, each 0 until the
  program writes it, also through a `st_var` whose index is in a
  register). A draw needs `shaderClipDistance` and as many
  `maxClipDistances`, refused by name otherwise. Cull distances need
  nothing more: Mesa's Vulkan driver lowers them to varyings and a
  discard in the fragment prolog (`agx_nir_lower_cull_distance`), which
  the model already runs, and the `clip_cull_distance` cases pass.
- **M2. `clip_volume.depth_clip.triangle_list_with_adjacency`: the depth
  clip and the depth clamp of the `Cull` word.** The case draws across the
  near and far planes with `depthClipEnable` false and depth clamp off.
  Mesa's Vulkan driver writes `Depth clip` from `depthClipEnable` and
  `Depth clamp` as its opposite; the renderer ignored both and the host
  always clipped. Now `draw::raster` reads them and the host pipeline takes
  `depthClampEnable` and, where the two are not opposites,
  `VK_EXT_depth_clip_enable`'s `depthClipEnable`. A word of neither, which
  no driver writes, clips. The host clamps to the viewport's depth range,
  as Mesa's Vulkan driver gives the scissor's `Min Z` and `Max Z` of a
  draw that clamps.
- **M3. `rasterization.culling.back_triangles_reverse_point` and
  `front_triangles_line`: the polygon mode.** The `Polygon mode` of the
  front `Fragment face` word is `VkPolygonMode` (`translate_polygon_mode`);
  the host pipeline was always `FILL`. It now takes the draw's mode for a
  draw of triangles (`fillModeNonSolid`, refused by name without it), in
  the pipeline's key.
- **M4. `rasterization.primitives.no_stipple.bresenham_lines_with_adjacency_wide`:
  the line width and Bresenham lines.** The `Line width` of that word is a
  4:4 fixed point width less one sixteenth (`agx_pack_line_width`); the
  host drew every line one pixel wide. It is now dynamic state of every
  draw (`wideLines`, at most the host's widest). With the width alone the
  case still failed: the host drew wide lines as rectangles. Mesa's Vulkan
  driver sets the `Cull` word's `Primitive MSAA` for the lines of
  `VK_LINE_RASTERIZATION_MODE_BRESENHAM` alone, so a draw of lines with
  that bit is drawn with `VK_EXT_line_rasterization`'s Bresenham mode.
- **M5. Tests.** In the translator (`vertex_tests.rs`):
  `st_var_of_a_clip_distance_writes_its_plane_of_clip_distance`,
  `st_var_with_its_index_in_a_register_writes_the_clip_distance_of_that_index`,
  through the SPIR-V interpreter, which now reports `ClipDistance`. In
  the renderer (`draw_bindings_tests.rs`):
  `the_clip_planes_of_an_output_select_are_0_to_a_count`,
  `the_fragment_face_names_the_polygon_mode_and_the_line_width`,
  `the_cull_word_names_the_depth_clip_and_the_depth_clamp`,
  `primitive_msaa_names_the_bresenham_lines_of_a_draw_of_lines`. Against
  the host (`render_tests.rs`, on lavapipe in the container, MD15):
  `a_user_clip_distance_clips_the_triangle_where_it_is_negative`,
  `a_draw_in_the_polygon_mode_line_draws_the_edges_of_its_triangles` and
  `a_draw_that_clamps_its_depth_draws_what_a_depth_clip_removes`. The
  merge bar has no host GPU, so the last three run there only as far as
  they find no device.
- **M6. Where.** On helios on 2026-12-12, in the work folder
  `/home/vmlab/src/stc/b2100`, lavapipe (Mesa 26.3.1, llvmpipe) in its
  container, by `measure/gz28/run.sh` with `GZ28_LAVAPIPE=1`. The assets
  were copied from `b2087/assets` once card #2087 had built them. No Xid
  and no lost device. The lines are in `measure/gz31k/` (the `@R`, `@T`
  and `@H` lines, the `@H` lines at the level INFO that are not channel
  errors left out, as GZ31 did).
- **M7. The cases of the causes, before and after.** The 16 cases of
  GZ31f's `clipping` sample and its 3 failing `rasterization` cases, at
  `next` (`caf8ab87f`) and on the card's code (`1a692f663`; the later
  commits change tests only):

| Run | Code | Cases | Pass | Fail | Case time |
|---|---|---|---|---|---|
| `clipping`, before | `caf8ab87f` | 16 | 2 | 14 | 23.7 s |
| `clipping`, after | `1a692f663` | 16 | 16 | 0 | 27.4 s |
| the 3 of `rasterization`, before | `caf8ab87f` | 3 | 0 | 3 | 6.5 s |
| the 3 of `rasterization`, after | `1a692f663` | 3 | 3 | 0 | 5.2 s |

Before, the failures are the ones GZ31f found on RADV, on lavapipe too:
13 with the line of M1 (here each also as a channel error) and the four
with no line of vmlab-hv. The commit `0d406a8e2` (M1 to M3, before M4) passed
the 16 and two of the three, and failed `bresenham_lines_with_adjacency_wide`
with no line, which M4's Bresenham mode then fixed.

- **M8. The regression rerun.** The changes reach every draw's pipeline
  (its polygon mode, depth clip and clamp, line width and line mode), so
  the cases of GZ31f's samples that were not NotSupported ran again on
  the card's code: all of `rasterization` (158, of which GZ31f passed 155
  on RADV) and of `pipeline.monolithic` at one in 200 (648 of 1,491).

| Group | Cases | Pass | Fail | Case time |
|---|---|---|---|---|
| rasterization | 158 | 158 | 0 | 173.0 s |
| pipeline.monolithic (one in 200) | 648 | 608 | 40 | 3,197.7 s |

No case of `rasterization` fails. Of `pipeline.monolithic`, against
GZ31f on RADV: 593 pass on both, 19 fail on both (on the lines of C6
and the other causes GZ31f lists: converting vertex formats, sample
locations, a compressed stencil buffer, and one multisample case with no
line, as in GZ31f), and 15 that failed in GZ31f pass now. Those are of
the formats and masks of GZ31i's write mask and its
`A2B10G10R10_SINT` upload (#2093, merged after GZ31f's code), most
likely fixed there, none of them a case of clip, polygon, line or depth
state. The 21 that passed in GZ31f and fail here are lavapipe's
refusals by name, none of this card: 17 of `R8_SRGB` and `R8G8_SRGB`,
which llvmpipe neither samples nor renders to, and 4 render passes of 2
samples, which it does not give every colour framebuffer. The slowest
case took 21.6 s.

- **M9. Commands.**

```
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-clipping.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh clipping 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-rasterization.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 hv/docs/plans/phase-asahi/measure/gz28/run.sh clipping 0 100000 20
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-rast-all.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh rasterization 0 100000 1
GZ28_DIR=/home/vmlab/src/stc/b2100 GZ28_LAVAPIPE=1 GZ28_TIMEOUT=7200 GZ28_CASES=/home/vmlab/src/stc/b2100/b2100-pm.txt hv/docs/plans/phase-asahi/measure/gz28/run.sh pipeline.monolithic 0 1000000 1
```

`b2100-clipping.txt` names the 16 cases of `measure/gz31/gz31f-clipping.txt.gz`,
`b2100-rasterization.txt` its 3 failing cases of
`gz31f-rasterization.txt.gz`, `b2100-rast-all.txt` the 158 cases of that
file and `b2100-pm.txt` the 648 of `gz31f-pipeline.monolithic.txt.gz`,
each whose result is not NotSupported. The host tests ran by the helper
`b2100-devlvp.sh` on helios (the lavapipe container of `b2085-lvp.sh`).

