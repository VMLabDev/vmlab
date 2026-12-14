## GZ34a: a line wider than the host allows is drawn in parts, not refused (T8 of GZ33t, K6 of GZ33n, card #2268)

Codes `A1` to `A9` are new and belong to this section. No Apple file is
in the repo or in CI (C2). Mesa's sources were read for facts only (D3),
on its main branch: `src/gallium/drivers/llvmpipe/lp_setup_line.c`,
`lp_context.c` and `src/gallium/auxiliary/draw/draw_pipe_validate.c`.
Nothing of them is copied. Software Vulkan ran only in the lavapipe
container (MD15).

**Result.** A draw of Bresenham lines wider than the host's widest line
is drawn in parts, where GZ33t's T5 refused it. On RADV (widest 8) a
line 16 pixels wide is two lines 8 wide, moved 4 pixels to either side
across the minor axis. All 24 Bresenham cases of
`rasterization.primitives.no_stipple` pass on RADV now, the 12 wide ones
included, which failed with T5's refusal before. On lavapipe (widest
255) the model draws every line whole, as before, and the 24 cases pass
there too. The render test of
A6 shows that the parts give the pixels that lavapipe gives for the
whole line. What the parts cannot give exactly is still refused by name
(A4).

### The rule and the parts

- **A1. The pixels of a wide Bresenham line.** Vulkan and GL draw a
  Bresenham line `w` pixels wide as its segment moved `-(w - 1) / 2`
  pixels across its minor axis and drawn one pixel wide, with a run of
  `w` pixels across the minor axis at each of its pixels instead of one:
  a column for an x-major line, a row for a y-major one. Lavapipe draws
  the same thing as a parallelogram whose run at each column (or row) is
  `[c - w / 2, c + w / 2)` around the line, with the ends of the
  diamond-exit rule (`lp_setup_line.c`, every width, since llvmpipe sets
  the draw module's wide-line threshold to 10000).
- **A2. The parts.** A run of `w` pixels is `w / p` runs of `p` side by
  side. So a line `w` wide gives the same pixels as `w / p` lines `p`
  wide, part `k` moved `k * p + (p - w) / 2` pixels across the minor axis
  (`LineParts::offset` in `vmlab-hv-agx/src/translate/lines.rs`). The
  major axis and the ends do not move, so every part starts and ends
  where the whole line does. `p` is the widest divisor of the rounded
  width that the host draws (`LineParts::of`): 16 on RADV is 2 parts of
  8 at -4 and +4, 10 is 2 of 5 at -2.5 and +2.5, and 11 is 11 of 1. No
  part overlaps another, so blending, stencil operations and occlusion
  counts see each pixel once, as they do for the whole line.
- **A3. How the host draws them.** A geometry shader that the model
  makes for the draw (`translate::wide_lines`) runs one invocation a part
  (`Invocations`). Each invocation computes the major axis from the two
  ends in window coordinates (x-major where `|dx| >= |dy|`, Vulkan's
  rule), and writes the line unchanged into viewport `k` for a y-major
  line or `count + k` for an x-major one, with the position, the user
  varyings, the clip distances and the primitive ID passed through. The
  renderer gives the host `2 * count` viewports (`line_views` in
  `vulkan.rs`): the draw's viewport moved along x by part `k`'s offset,
  then moved along y, each with the draw's scissor, and draws each part
  at the part's width. The move is a sum in the viewport's offset, which
  holds whole and half pixels exactly. The pipeline is cached with the
  parts in its key (`HostRaster::lines`).
- **A4. What stays refused.** `host_lines` in `vulkan.rs` refuses by
  name, before anything is recorded: lines that are not Bresenham lines
  (the run across the minor axis is the rule of a Bresenham line only),
  a host without `geometryShader`, a vertex shader that gives out more
  components than the host's geometry shader takes, a host without
  `multiViewport` or with fewer viewports than the parts take (16 pixels
  in parts of 1 needs 32), a vertex shader that writes the layer and the
  viewport (a geometry shader would have to write them), and a draw of
  several viewports. A host without `wideLines` still refuses every line
  wider than one pixel (GZ31k). The refusals start `a draw of lines 16
  pixels wide, past the 8 of <host>'s lineWidthRange` and end with the
  reason and `(GZ34a)`. Stipple is not a state of the model: Mesa's
  Vulkan driver puts it into the guest's fragment shader, which every
  part runs.

### The tests

- **A5. Without a device.** In `vmlab-hv-agx`:
  `a_line_wider_than_the_host_is_cut_into_the_fewest_parts_that_divide_it`
  (the parts, their offsets and viewports),
  `a_wide_bresenham_line_drawn_in_parts_gives_the_pixels_of_the_whole_line`
  (A1's rule as a reference rasterizer: the parts of a line 16 wide on
  a widest of 8, 5 and 4 give the pixels of the whole line, each once,
  for horizontal, vertical, shallow, steep and diagonal lines in both
  directions, ends included) and
  `the_geometry_shader_of_the_parts_is_one_invocation_a_part`
  (`spirv-val` for Vulkan 1.2 where it is installed, as on helios, and
  the execution modes). In `vmlab-hv-devices`:
  `a_bresenham_line_wider_than_the_hosts_widest_is_drawn_in_parts`
  replaces GZ33t's refusal test: 16 pixels on RADV's 8 is 2 parts, 1, 5
  and 8 draw whole, 16 draws whole on lavapipe's 255, each refusal of A4
  by name, and the 4 viewports of the parts. The executor of the
  translator runs no geometry shader, so the pixels are checked on
  lavapipe (A6).
- **A6. On lavapipe.** `a_wide_bresenham_line_drawn_in_parts_is_the_line_the_host_draws_whole`
  in `render_tests.rs` draws 8 lines 16 pixels wide (`Line width` 255,
  the Bresenham bit of the `Cull` word) through the whole job engine:
  once whole on the host's own widest, and again with the renderer's
  widest set to 8 (2 parts) and to 5 (4 parts of 4). Every pixel of the
  framebuffer is the same. It ran in the lavapipe container
  (`measure/gz34a/devlvp.sh`) and passed. Where the host's widest is less
  than 16 the test checks only that the parts draw the line.
- **A7. A tie at an end.** The first form of A3 moved the position in
  clip coordinates instead of the viewport. On lavapipe it differed from
  the whole line in 22 pixels: the last row of two steep lines whose
  ends lay exactly on a pixel's centre (y 3.5) and on a pixel's edge (y
  7.0). Moving the viewport, which is exact, left the same 22 pixels, so
  the parts' moves were not the cause: lavapipe rounds a position behind
  a geometry shader differently from one without it, and an end exactly
  on such a tie lands on the other side of it. This is inferred from the
  two runs, not read in lavapipe's code. The test's lines have no end on
  a pixel's centre or edge, and with them every pixel is the same. A
  guest line whose end is exactly on such a tie can lose or gain its
  last run of pixels on a host that rounds so. No case of this card
  showed it.

### The runs

- **A8. Where.** On helios on 2026-12-14, in the work folder
  `/home/vmlab/src/stc/b2268`, made by `measure/gz34a/setup.sh`, the
  assets a copy of `/home/vmlab/src/stc/gpu-assets` (its image of
  `deqp-vk` has the `rasterization` list). RADV ran on `renderD129` with
  the RADV ICD alone (`RADV RAPHAEL_MENDOCINO`), under
  `win3d-gpu-AMD1.lock` with `timeout 1800` (`measure/gz28/run.sh`), in
  one hold of 68 s. Lavapipe ran in the throwaway archlinux container
  (`vulkan-swrast` and `mesa` 26.3.1-3, `vulkan-icd-loader`
  1.4.363.0-1), also 68 s. Every case ran in a start of `deqp-vk` of its own
  (`GZ28_BATCH=1`), by `measure/gz34a/run.sh`. No device was lost, and no
  log names an Xid. `measure/gz34a/files.txt` names the file of each run,
  and the `.txt.gz` beside it holds its `@R`, `@T` and `@H` lines.

| Run | Code | Host | Cases | Pass | Fail |
|---|---|---|---|---|---|
| GZ33t after | `deb63b888` | RADV | 12 narrow, 12 wide | 12 | 12, T5's refusal |
| after | `ca65ed4e6` | RADV | 12 narrow, 12 wide | 24 | 0 |
| after | `ca65ed4e6` | lavapipe | 12 narrow, 12 wide | 24 | 0 |

- **A9. What is left.** A line that is not a Bresenham line and wider
  than the host's widest, and the other refusals of A4, are refused as
  before. The tie of A7 is a property of the host. GZ33t's note on
  `lineWidthGranularity` stands: no case of this card shows an effect.

### Commands

On helios, as vmlab:

```
b2268/setup.sh                       # measure/gz34a/setup.sh: b2268/src at card-2268, the assets
b2268/devbuild.sh                    # the test binary of vmlab-hv-devices
b2268/devlvp.sh wide_bresenham lines5   # A6 on lavapipe in the container
b2268/run.sh after radv ''           # the 24 cases on renderD129 under the lock
b2268/run.sh after-lvp lvp ''        # the 24 cases on lavapipe in the container
```
