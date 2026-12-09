---
slug: phase-asahi-gz16e
kind: verification
created: 2026-12-09
card: 1844
---

# GZ16e of phase asahi GS2: the multisampled image store

The verification report of GZ16e, the split at the end of
`GZ16c-REPORT.md`. The codes are those of `GS1-GPU.md`. Codes `F1` to `F3`
are new and belong to this report. Mesa at `mesa-26.3.1` (commit
`fec8830e`) is the oracle as a running program through the committed
corpus. Mesa's `layout/layout.c`, `layout/layout.h`, `libagx/texture.cl`,
`compiler/agx_nir_lower_texture.c`, `gallium/drivers/asahi/agx_state.c` and
`agx_nir_lower_bindings.c` were read for facts (D3). Nothing of Mesa was
copied. No Apple file is in the repo or in CI (C1, C2).

## What Mesa does

The GL driver lowers a multisampled store in three steps:

- `agx_nir_lower_texture_early` adds a bounds check. It reads the image's
  size and sample count from its texture descriptor, and it moves a store
  past either to the coordinate 0xFFF0.
- `agx_nir_lower_bindings` makes the store bindless. The size and sample
  queries become bindless too (`agx_nir_needs_texture_crawl`).
- `agx_nir_lower_multisampled_image_store` computes the sample's index
  from the PBE descriptor's sideband (`libagx_image_texel_address`): the
  pixel's place in the tiles of the aligned width, plus the layers'
  pixels, shifted left by the log2 of the samples, plus the sample. The
  store then goes into the image that `agx_batch_upload_pbe` binds for it,
  a linear 2D image 16,384 samples wide over the image from the view's
  level, at (index mod 16,384, index / 16,384).

`ail` lays out a multisampled image as an image of pixels. The element of
a pixel holds all of its samples side by side (`ail_get_block_size_B`).
`ail` has no linear multisampled layout.

## What this part built

- **The oracle** (`agx-oracle/cs.c`, `agx-oracle.sh`). `cs.c` runs
  `agx_nir_lower_texture_early` before it binds the images. It makes a
  multisampled store, and the size and sample queries, bindless through the
  texture table's uniform, as GZ16b did for atomics. It runs
  `agx_nir_lower_multisampled_image_store` after `agx_preprocess_nir`, as
  the driver does when it compiles a variant. The new corpus
  `agx-oracle/imgms/` has six kernels: rgba8, r32ui, rgba16f and rgba32f
  into an `image2DMS`, r32ui into an `image2DMSArray`, and a store at
  binding 1 beside a plain store at binding 0. The sample comes from z.
  The output is `imgms.jsonl`. Mesa took all six. The other corpora that
  the oracle makes again are unchanged by the new passes (F2).
- **The layout** (`miptree.rs`). `Shape::samples` (1, 2 or 4). A pixel's
  element is all of its samples (`Shape::pixel_bytes`).
  `Miptree::sample_offset` gives the place of one sample. A multisampled
  image that is linear, of a block format, or compressed is refused by
  name. The metadata of a compressed multisampled render target stays in
  `target.rs`. `Target::tree` now gives `Miptree` its sample count, and
  the layout it gets is the same as before.
- **The translator** (`bindless.rs`, `image.rs`). An `imgw` whose PBE
  descriptor is from the heap has a uniform pair as its base and a register
  as its offset. The preamble fills that register with a constant. The
  trace of GZ23 follows the constant (`mov r0, u9`, with u9 set by the
  preamble). `heap_images` gives each distinct base and offset a slot
  from `HEAP_IMAGE_SLOT`. The `imgw` stores by address into the
  `AddressImage` of that slot. Without one it is refused by name. The
  bounds check and the index arithmetic are loads and arithmetic, and
  they translate as before.
- **The device** (`compute.rs`). For each heap image, the device reads the
  64-bit base from the uniforms of the word list and reads the descriptor
  at the base plus the offset. `decode_pbe` reads the descriptor, a
  linear 2D image, and `address_image` makes its image by address. Such a
  launch runs alone between two waits, as a launch with an image atomic
  does.
- **The executor** (`exec.rs`). `DeviceMemory::write_sample` passes the
  sample of an `OpImageWrite` to the device. The default takes sample 0
  only, through `write_texel`.

## Proofs

Every test below ran on helios and is part of `just ci::check`.

- **The harness of multisampled stores** (`image_ms_tests.rs`,
  `a_multisampled_store_puts_each_sample_at_its_miptree_sample_offset`).
  The test runs each kernel of `imgms.jsonl` with its texture table
  (`ms_texture`, `ms_pbe`, written as the driver writes them) in up to
  five layouts. The layouts are GPU-tiled and twiddled, in 4 and 2
  samples, across more than one tile, and two layers of an array, one of
  them page-aligned. The first way runs the GLSL's SPIR-V with each
  sample at `Miptree::sample_offset`. A store past the image's samples is
  dropped there, as Mesa's bounds check drops it. In a 2-sample image,
  samples 2 and 3 of the GLSL are such stores. The second way plays the
  device's part: it reads the descriptor at the offset that
  `heap_images` traces, decodes it with `decode_pbe`, and runs the
  translation. The two ways leave guest memory equal word for word. Each
  word that the translation changed holds a sample that the GLSL wrote.
  Six places of each layout are also checked directly: the index from the
  descriptor's sideband, computed as `libagx_image_texel_address` computes
  it, against `Miptree::sample_offset`. The test also checks that
  without the image by address the translation is refused by name.
  1 passed.
- **The layout** (`image_ms_tests.rs`,
  `a_multisampled_layout_is_the_layout_of_its_pixels_with_the_samples_side_by_side`).
  A multisampled image has the size and the layer stride of the image of
  its pixels. Sample `s` is `s` sample sizes after its pixel. 3 samples
  and a linear multisampled image are refused. 1 passed.

`cargo test -p vmlab-hv-agx`: every test passed (72 unit tests).
`cargo test -p vmlab-hv-devices --lib apple::agx`: 270 passed.
`cargo clippy -p vmlab-hv-devices -p vmlab-hv-agx --all-targets -D
warnings` and `cargo fmt --check` passed. The `just ci::check` run is in
the card's result.

No device run was made. The path is the address table of GD4, which
GZ16b and GZ16c already run.

## Findings

- **F1. The device sees no sample count.** The descriptor that the store
  names is the linear view. The kernel computes the sample's place from
  the sideband of that same descriptor. So the device needs nothing of
  the samples to translate the store. `Shape::samples` is for the proof,
  and for a later texture of samples.
- **F2. The committed `cs.jsonl` is older than the oracle.** The oracle
  run of this card makes eight buffer-atomic kernels of `cs.jsonl`
  (`atomic_add` and the others) with another register allocation than
  the committed corpus. The old `cs.c` of `next`, built against the same
  Mesa build, gives output byte for byte equal to the new `cs.c`, so the
  new passes do not cause the difference. `img.jsonl` differs only by the
  `local_bytes` key, which GZ15 added. Neither corpus was changed here.
- **F3. Robustness through the index.** A sample past the image's count
  becomes y = 0xFFF0 before the index is computed. That index lands past
  the linear view's rows for the images of the harness. For an image
  thousands of pixels wide the 32-bit index could wrap. This is Mesa's
  arithmetic, and the model keeps it.
