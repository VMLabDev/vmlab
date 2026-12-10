---
slug: phase-asahi-gz26b2e
kind: verification
created: 2026-12-10
card: 1917
---

# GZ26b2e of phase asahi GS3: a multisampled image loaded by a kernel

The verification report of GZ26b2e, the first item of "What is left after
GZ26b4" in `GZ26b3-REPORT.md`. No Apple file is in the repo or in CI
(C2). Mesa (mesa-26.3.1, fec8830e) was read for facts only, nothing of it
is copied (D3): `src/asahi/libagx/compression.cl` (`libagx_decompress`,
`index_metadata`, `decompose_px`, `sample_id`).

## What the kernel is

The seam of `gs3-vk samples32` runs, after the render pass, the kernel at
0x2fffaa4000 on each of the eight 4-sample RGBA32F attachments (100 by 70,
GPU-tiled, compressed). It is `libagx_decompress` of Mesa's Vulkan driver:

- one work group of 32 threads for each 16 by 16 tile of samples
  (13 by 9 here). It reads the tile's metadata word and returns at once
  when the word is the uncompressed one (`u4`, `u5`);
- else each thread loads 8 samples through the compressed texture
  descriptor (state slot 0, dimension 8, `smpi ... rw, 2d_ms_array`), the
  coordinate the pixel (the sample coordinate halved for 4 samples) and a
  third word of the sample in its low 16 bits and the layer in its high 16
  bits;
- and stores them through the uncompressed PBE descriptor (state slot 1),
  which is GZ16e's linear buffer form (2D, 16384 wide, the sample count and
  tile in its software bits): an `imgw ... 2d` at the index the kernel
  computes from that sideband;
- and marks the tile uncompressed.

The model writes every tile of a compressed image marked uncompressed
(GD6), so on the model every work group returns at the first test. The
kernel was refused before it ran: `compute.rs` decoded the multisampled
texture of its `rw` load and refused it ("slot 0: a multisampled
texture"), the channel reported an error, and the queue moved on.

## What was built

- **A sample by address** (`vmlab-hv-agx` `translate/texel.rs`,
  `translate/image.rs`). `TexelLayout` has the samples of a pixel, and
  `sample_offset` places sample `s` after the samples before it in the
  pixel, as `Miptree::sample_offset` does. A load or a store by address of
  dimension `2d_ms` or `2d_ms_array` reads the sample and the layer from
  the coordinate's third word; a sample past the image's loads zero and
  stores nothing. The image's samples and the dimension must agree, or the
  translation is refused by name. A storage image of the host still takes
  no multisampled dimension.
- **The kernel's images by address** (`compute.rs`). A kernel that loads a
  multisampled image reaches every image by address, as a launch with an
  image atomic does. A compressed one is read in the layout of its samples
  side by side, which is what a tile the model marks uncompressed holds.
- **A multisampled PBE descriptor** (`image.rs`, `decode_pbe`): dimension
  4 or 8 with its `Samples`, reached by address only.
- **The log of a refused kernel** (`compute.rs`): in chunks the log keeps
  whole, with the descriptors of its state slots and its uniforms, which
  `measure/gz26b2e/cut.py` cuts into a corpus line. The first log line was
  cut short and held only part of the program.

## Proofs

- `render_tests.rs` on lavapipe (MD15, `measure/gz26b4/run.sh lavapipe`
  in the archlinux container, llvmpipe of mesa 26.3.1):
  `mesas_decompress_kernel_moves_every_sample_of_a_marked_tile_by_address`.
  The kernel of the seam (`tests/corpus/vk_decompress_ms.jsonl`) runs with
  its descriptors, uniforms and grid from the seam, the texture's body and
  metadata and the PBE's buffer moved onto images of their own. Five tiles
  are marked compressed. The reference is the CPU's: every sample of each
  marked tile's pixels is the read image's at `Miptree::sample_offset`,
  every other word of the written image keeps its value, the marked
  tiles' metadata is the uncompressed word, the other metadata and the
  read image do not change. Passed with guest RAM imported (udmabuf) and
  through GD4's copies. All of `apple::agx` on lavapipe at 4ebe180e4:
  350 passed, 0 failed.
- Translator, with no device (`translate/texel_tests.rs`):
  `a_sample_of_a_multisampled_texel_follows_the_samples_before_it`, the
  place of each sample against the arithmetic `gs3-vk samples32` reads the
  memory with, and the refusal of a linear layout of samples.
- `image_tests.rs`: a PBE descriptor of dimension 6 is refused by name
  (dimension 4 is now a multisampled image).
- The seam: see "The seam" below.

## The seam

`measure/gz26b4/run.sh seam samples32` and `debug samples32` on lavapipe
in the container (`render_device = "software"`), at 4ebe180e4:

- `eight_multisampled_rgba32f_attachments_on_mesa_honeykrisp_spill_every_sample`
  passed: `gs3-vk: samples32: 0 of 88 points are wrong`, each of the 4
  samples of each point checked.
- No refusal and no channel error: the guest logged no `GPU channel
  error` (the log of the same seam before this card, at 413f0507f, holds
  two, each with its `Error type: Aborted`).
- The debug run: one compute job of 8 launches, one for each attachment,
  each translated (7.6 ms for all eight) and run.

## Findings

- **F1. Each launch runs alone.** A kernel with an image by address runs
  between two waits (GZ16c). On llvmpipe each of the eight launches took
  about 0.1 s on the device and the first 0.87 s, the job 2.9 s on the
  host, which the renderer warns about (`took ... ns on the host`). On the
  model every work group of these launches returns at its first test,
  because the model marks every tile uncompressed (GD6).
- **F2. A sampled multisampled texture in a kernel is still refused.** The
  kernel of the seam loads its image (`rw`). An `smpf` or an `smpi`
  without `rw` of a multisampled texture in a kernel is refused by name as
  before (`vulkan_kernels.rs`, "a multisampled texture in a kernel"). No
  program of the seams does that.
- **F3. The first debug log of the kernel was cut short.** The refusal
  printed the whole program in one log message, and the log kept its
  first part only. It is now printed in chunks of 24 lines, as a draw's
  program is (`draw::log_program`).

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-agx --lib translate::texel
cargo test -q -p vmlab-hv-devices --lib apple::agx
# GZ26B4_DIR is the work folder, VMLAB_TARGET_ROOT names the virgl cache
bash docs/plans/phase-asahi/measure/gz26b4/run.sh lavapipe
bash docs/plans/phase-asahi/measure/gz26b4/run.sh seam samples32
bash docs/plans/phase-asahi/measure/gz26b4/run.sh debug samples32
python3 docs/plans/phase-asahi/measure/gz26b2e/cut.py <debug log> decompress_ms4_rgba32f <out.jsonl>
```
