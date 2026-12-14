## GZ34d: wide lines in parts: odd widths, ends on a pixel centre, several viewports and the layer (open points of GZ34a, card #2274)

Codes `D1` to `D9` are new and belong to this section. They answer N2
and N3 of the review of #2268 and the two refusals of GZ34a's A4 for a
draw of several viewports and a vertex shader that writes the layer. No
Apple file is in the repo or in CI (C2). Mesa's sources were read for
facts only (D3), on its main branch: `src/gallium/auxiliary/draw/draw_llvm.c`
(`generate_viewport`, the `bypass_viewport` of the vertex program) and
`draw_cliptest_tmp.h` (the viewport mapping behind a geometry shader).
Nothing of them is copied. Software Vulkan ran only in the lavapipe
container (MD15).

The branch starts on `card-2268` (GZ34a, PR #1928), which was not in
`next` when this card started: its commits ride on this branch.

**Result.** A line in parts now moves each part by whole pixels wherever
the width allows, because a half-pixel move changed lavapipe's ends (D1,
D2). An end exactly on a pixel's centre or edge gives the whole line's
pixels in parts (D3). An end a rounding away from such a tie can land on
the other side of it on lavapipe, a property of lavapipe's arithmetic
that vmlab cannot reach (D4). A draw of several viewports and a vertex
shader that writes the layer and the viewport are drawn in parts now,
where GZ34a refused them (D5, D6). What the host cannot give stays
refused by name (D7).

### N2: odd part widths

- **D1. What differed.** GZ34a cut a line `w` wide into the widest
  divisor `p` of `w` that the host draws. Where `w` is even and `p` odd
  (10 on RADV's 8 is two parts of 5), each part moves `k * p + (p - w) / 2`
  pixels, a whole and a half. Vulkan's rule for a wide Bresenham line
  moves the line by `-(w - 1) / 2` before it takes the ends, so the parts
  take their ends on the same fraction of a pixel as the whole line, and
  the reference rasterizer of `lines_tests.rs` gives the same pixels for
  10, 14 and 6 in odd parts as for the whole line
  (`a_wide_line_in_parts_of_an_odd_width_gives_the_pixels_of_the_whole_line`,
  also for 15 and 9, which move by whole pixels). Lavapipe takes the ends
  of every width on the line's own centre (GZ34a A1). A part moved by a
  half pixel has its centre on another fraction across the minor axis,
  and the diamond-exit rule there gains or loses the end pixel: on
  lavapipe a horizontal line 6 wide in two parts of 3 differed from the
  whole line in 12 pixels, the end column of each part (first run of
  `a_wide_line_in_parts_of_an_odd_width_is_the_line_the_host_draws_whole`
  at `f70e9f598`). A move by whole pixels keeps every fraction.
- **D2. The fix.** `LineParts::of` takes the widest divisor `p` of `w`
  that the host draws with `w - p` even, so every part moves by whole
  pixels, and falls back to the widest divisor only where no such part
  fits (an even width on a widest of 1). An odd width has odd parts,
  which move by whole pixels already. On RADV's 8: 16 is two parts of 8
  as before, 12 two of 6, 10 five of 2, 14 seven of 2, 15 three of 5.
  More parts take more viewports: 14 on 8 takes 14 of RADV's 16. The test
  `a_line_wider_than_the_host_is_cut_into_the_fewest_parts_that_divide_it`
  checks the choice for every width from 2 to 16 on every widest below
  it. The render test above draws 6 on a widest of 4 and 5 (three parts
  of 2 now), 10 and 14 on 8 and 9 on 4, and compares each with the line
  the host draws whole wherever its widest allows: all on lavapipe,
  6 on RADV.

### N3 and A7: an end on a pixel's centre or edge

- **D3. An end exactly on a tie.** In clip coordinates that a float
  holds exactly, in the test's viewport of 100 by 70 pixels (an x of
  0.25 is the centre 62.5, a y of 0.5 the centre 52.5, 0 the edges 50
  and 35), seven lines with ends on centres and edges give the whole
  line's pixels in parts: 16 wide on a widest of 8 and 5, 8 on 4 and 6
  on 4
  (`a_wide_line_in_parts_with_its_ends_on_a_pixel_centre_or_edge_is_the_whole_line`).
  The parts' move is a sum in the viewport's offset (GZ34a A3), exact
  for whole pixels, so an exact end stays exact in every part.
- **D4. An end a rounding from a tie.** GZ34a's 22 pixels came from
  ends at -0.9 and -0.8 of 70 rows, 3.5 and 7.0, which a float does not
  hold: the end is a rounding from the tie, and which side it falls on
  depends on how the host maps the position to the window. Lavapipe maps
  it in two ways. Without a geometry shader the vertex program does it
  (`generate_viewport` in `draw_llvm.c`): `x * (1 / w)` and then
  `lp_build_fmuladd` with the scale and the translation, one rounding
  where LLVM fuses it. Behind a geometry shader (`bypass_viewport` is set
  when `has_gs_or_tes`), the C of `draw_cliptest_tmp.h` does
  `position * w * scale + trans`, a multiply and an add, two roundings.
  So the whole line and its parts disagree by one rounding on such an
  end, and the last run of pixels lands on the other side. The test
  `a_wide_line_in_parts_with_its_ends_near_a_tie_differs_at_most_at_an_end`
  draws GZ34a's lines again: on lavapipe the parts differ only in the run
  at the end (16 pixels for 16 wide, 8 for 8 wide, on the two steep lines
  with an end at 3.5 and 7.0; 0 on the other two), and the test checks
  that every differing pixel lies within a pixel of an end along the
  major axis; on any other host it checks that nothing differs. vmlab
  cannot make lavapipe round the same way behind a geometry shader, and
  lavapipe never draws a guest line in parts (its widest is 255, the
  guest's 16). This is the limit, named.
  RADV maps the position in its fixed function with or without a
  geometry shader: there the same test, 8 wide on a widest of 4, found
  no pixel that differs on any of the four lines.

### Several viewports and the layer

- **D5. Several viewports.** A vertex shader that writes no viewport
  puts every line in the draw's first viewport, so the parts take that
  viewport's scale and moves, as for a draw of one: GZ34a refused this
  for nothing.
- **D6. A vertex shader that writes the layer and the viewport.** A
  geometry shader cannot read `Layer` or `ViewportIndex`, and the last
  stage before the rasterizer must write them. The vertex shader now
  writes the two again as one float, `layer * 16 + viewport`, at the UVS
  place of their word, which no other output takes
  (`Interface::layer_varying`, `vertex.rs`): the layer is below 65536 and
  the viewport below 16 (GZ28l makes one past 16 viewport 0), so the
  float holds the sum exactly. Without a geometry shader nothing reads
  it. The geometry shader of the parts (`LineStage::layer`) reads it from
  the first vertex, writes `Layer`, takes a viewport past the draw's
  count as its first (GZ28l), computes the major axis with that
  viewport's scale (`LineParts::scales`, one for each of the draw's
  viewports, chosen by `OpSelect`), and writes viewport
  `view * 2 * parts + k`, or `+ parts` for an x-major line. The renderer
  gives the host `2 * parts` moved copies of each of the draw's viewports
  with its scissor (`line_views`). On RADV a draw of 16 pixel wide lines
  takes 4 host viewports for each of its own, so up to 4 of them.
  `a_draw_of_two_viewports_draws_its_wide_lines_in_parts` draws two wide
  lines in the two-viewport scene of GZ28d: with no word (the first
  viewport), with the word of viewport 0 and of viewport 1 (the right
  half, scissored to its top), 16 pixels on a widest of 8 and 5 and 8 on
  4, and checks that they land in the half the word names and match the
  lines the host draws whole. A layer past 0 is checked by the SPIR-V
  of the geometry shader (`the_geometry_shader_of_the_parts_carries_the_layer_and_the_viewport`,
  `spirv-val` for Vulkan 1.2) and not drawn into a layered target by a
  test of this card.
- **D7. What stays refused.** `host_lines` refuses by name: lines that
  are not Bresenham lines, a host without `geometryShader`, a vertex
  shader whose outputs (now with the float of D6) are more than the
  host's geometry shader takes, a host without `multiViewport` or with
  fewer viewports than the parts take in all the draw's viewports (on
  RADV, 5 viewports of a draw of lines 16 wide that the vertex shader
  picks among take 20: `needs multiViewport and 20 viewports, 4 for each
  of 5 of the draw's`), and a vertex shader that writes the layer at a
  UVS place past the host's 32 locations, where it has no float of D6.

### The runs

- **D8. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2274`, made by `measure/gz34d/setup.sh`, the
  assets a copy of `/home/vmlab/src/stc/gpu-assets`. RADV ran on
  `renderD129` with the RADV ICD alone (`RADV RAPHAEL_MENDOCINO`), under
  `win3d-gpu-AMD1.lock`: the device tests (`measure/gz34d/devradv.sh`,
  `timeout 1500`) in two holds of under 5 s after a wait of about 10
  minutes behind another card's run, and the 24 cases
  (`measure/gz34d/run.sh`, through `measure/gz28/run.sh`, `timeout 1800`)
  in one hold of 74 s. Lavapipe ran in the throwaway archlinux container
  (`vulkan-swrast` and `mesa` 26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1). Every case ran in a start of `deqp-vk` of its own
  (`GZ28_BATCH=1`). No device was lost, and no log names an Xid. The
  code was `29ccd66f5`; the commits after it are rustfmt and documents.
  `measure/gz34d/files.txt` names the file of each run, and the
  `.txt.gz` beside it holds its `@R`, `@T` and `@H` lines.

| Run | Host | What | Pass | Fail |
|---|---|---|---|---|
| render tests D1 to D4, `agx::render_tests::a_wide` (4 tests, GZ34a's A6 among them) | lavapipe | pixels of parts against the whole line | 4 | 0 |
| the same | RADV | the same, where RADV draws the width whole | 4 | 0 |
| render tests of D6, `two_viewport` (2 tests) | lavapipe | | 2 | 0 |
| the same | RADV | | 2 | 0 |
| `rasterization.primitives.no_stipple`, 12 narrow and 12 wide Bresenham cases | RADV | | 24 | 0 |
| the same | lavapipe | | 24 | 0 |
| `vmlab-hv-agx` `lines` tests (5, `spirv-val` installed) | helios, no device | | 5 | 0 |

- **D9. What is left.** A layer past 0 drawn into a layered target in
  parts is checked only by the shader's SPIR-V, not by a render test.
  A draw of more viewports than the host has for its parts, and lines
  that are not Bresenham lines, are refused as before (D7). The rounding
  of D4 is lavapipe's.

### Commands

On helios, as vmlab:

```
b2274/setup.sh                       # measure/gz34d/setup.sh: b2274/src at card-2274, the assets
b2274/devbuild.sh                    # the test binary of vmlab-hv-devices
b2274/devlvp.sh agx::render_tests::a_wide lvp1     # D1 to D4 on lavapipe in the container
b2274/devlvp.sh two_viewport lvp2                  # D6 on lavapipe
b2274/devradv.sh agx::render_tests::a_wide radv1   # the same on renderD129 under the lock
b2274/devradv.sh two_viewport radv2
b2274/run.sh after radv ''           # the 24 Bresenham no_stipple cases on renderD129 under the lock
b2274/run.sh after-lvp lvp ''        # the 24 cases on lavapipe in the container
```
