## GZ32s: batch diagnostics and the ten api cases of N6 (card #2192)

**BS1. Why lines moved.** `shell_watched` reads the console every 100 ms.
When it saw several new headers in one read, the runner stamped all of
them with the same count of GPU lines. Even one header could arrive in
the same read as its result, after its diagnostics had gone to the
previous case. The `@S` and `@R` records are summaries written after the
start. The boundary in the guest is the `Test case` line, in test tree
order (X8).

**BS2. The fix.** After reading the case list, the batch runner enables
`apple_uart0_lines` at trace level. UART0 logs the serial file offset at
each newline alongside the device diagnostics, without logging console
text. The runner matches the offsets of case headers to those records
and splits the `@H` lines there. A missing boundary fails the run. Polling
still estimates time. The regression test covers three cases in one read,
including a case with no GPU line.

**BS3. The comparison.** On helios in `b2192` with a copy of `gpu-assets`,
I took the ten `@R` names with result Pass in
`measure/gz32n/rerun-api.txt.gz` as `GZ28_NAMES`. I ran
`measure/gz28/run.sh api` with `GZ28_LAVAPIPE=1` in the Arch container
(Mesa and vulkan-swrast 26.3.1-3, vulkan-icd-loader 1.4.363.0-1).
No host GPU was used. All ten passed alone (`GZ28_BATCH=1`, `646694ab4`).
Eight passed together (`GZ28_BATCH=0`, `9fe8b0e5a`). The 19 channel errors
matched by case in both runs. In the table, names follow `dEQP-VK.api.`
and the row order is the order of the ten together.

| Case | Errors alone and in ten | In ten | GZ32n start | Replay | Replay errors |
|---|---:|---|---:|---|---:|
| `copy_and_blit.core.depth_stencil_msaa_copy.whole.s8_uint_optimal_optimal_S_2_bit` | 3 | Pass | 2 | Pass | 3 |
| `copy_and_blit.core.depth_stencil_msaa_copy.whole.d32_sfloat_optimal_general_D_2_bit` | 3 | Pass | 3 | Pass | 3 |
| `copy_and_blit.core.depth_stencil_msaa_copy.partial.d32_sfloat_D_2_bit` | 4 | Pass | 3 | Pass | 4 |
| `copy_and_blit.core.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit` | 3 | Pass | 4 | Fail | 3 |
| `copy_and_blit.dedicated_allocation.blit_image.simple_tests.mirror_xy.linear` | 0 | Pass | 7 | Fail | 2 |
| `copy_and_blit.dedicated_allocation.depth_stencil_msaa_copy.array_to_array.s8_uint_S_2_bit` | 3 | Pass | 8 | Fail | 3 |
| `image_clearing.core.clear_color_attachment.single_layer.r8g8_srgb_64x11_clamp_input` | 1 | Fail | 9 | Fail | 1 |
| `image_clearing.dedicated_allocation.clear_color_image.2d.optimal.multiple_layers.r16g16_uint_33x128` | 0 | Pass | 8 | Fail | 1 |
| `image_clearing.dedicated_allocation.clear_color_image.2d.optimal.multiple_layers.r16g16_sfloat_33x128` | 0 | Pass | 10 | Fail | 1 |
| `image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2` | 2 | Fail | 9 | Fail | 2 |

**BS4. The original groups.** For each start above (counting `@S` from 1 in
`measure/gz32n/api.txt.gz`), I used its 1,000 `@R` names as `GZ28_NAMES`
in a fresh run with batch size 0 at `9fe8b0e5a`. All seven runs exited 0
with the same name order as GZ32n, 7,000 results and no cut lines. Seven
of the ten failures reproduced.

The five depth/stencil copies and the two attachment clears had the
same refusals in all three settings. The core attachment uses
`R8G8_SRGB`, the other six need two samples. As in X6 and X7, a refused
render leaves memory unwritten. A pass depends on what the case finds
there. Even the original order did not reproduce three of those failures.

The other three had no channel error alone or in ten. In start 7,
`mirror_xy.linear` had two errors on the same compressed image at
`0x2ffff88000`. The copies of solid tile (3, 0) on layer 0 differed
and the texture read refused its eight colours (GD6). In starts 8 and
10 each `r16g16` clear had one error, differing copies of solid tile
(0, 0) on layer 2. These errors belong to the failing cases. The runs
do not identify which earlier write left the differing copies.
