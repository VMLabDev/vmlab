---
slug: phase-asahi-gz16b
kind: verification
created: 2026-12-08
card: 1815
---

# GZ16b of phase asahi GS2: image atomics, first part

The verification report of the first part of GZ16b (GP-g of `GS1-GPU.md`,
the split at the end of `GZ16-REPORT.md`). The codes are those of
`GS1-GPU.md`. Codes `F1` to `F6` are new and belong to this report. Mesa
at `mesa-26.3.1` (commit `fec8830e`) ran as a program, its AGX compiler
under the asahi drm-shim, as in GZ16. Its sources were read for facts
under D3. Nothing of it was copied. No Apple file is in the repo or in CI
(C1, C2).

The card is larger than one run. This part builds the image atomic: the
bindless form of the texture table in the oracle, the kernels Mesa makes of
an image atomic in the translator and on the device, and the card's three
proofs for them. The access by address of a store or a load through a state
slot, in a kernel with an image atomic, in a format without GH10 or in a
multisampled image, is not built. The split is at the end.

## What this part built

- **The corpus** (`hv/scripts/agx-oracle.sh`, `agx-oracle/imga/`,
  `tests/corpus/imga.jsonl`). 13 GLSL kernels with image atomics: add on
  2D, 2D array, 3D and cube images of r32ui, add through image binding 1,
  and, or and xor, signed and unsigned min and max, exchange (its returned
  value added back), compare and swap, every thread of a grid adding into
  four texels, an atomic followed by a load of the same image, and an
  atomic beside a store into another image. As the GL driver does
  (`agx_nir_lower_bindings`, `agx_nir_lower_sysvals`), the oracle makes
  each atomic bindless: its handle is the byte offset of its PBE
  descriptor (state slot `2n + 1`, 24 bytes a slot) from the texture
  table's 64-bit address in the uniforms `u0` to `u3`, which the oracle
  reserves (`reserved_preamble`). A line names that uniform
  (`heap_uniform`). A kernel without a bindless image is compiled as
  before.
- **The decoder** (`program.rs`). A `stop` followed by a control flow
  instruction that closes or flips its selection (`pop_exec`, `else`,
  `while`, `jmp_exec_any`) does not end its part (F2).
- **The translator.** `flush_memory_to_texture` is accepted in a kernel and
  emits nothing (GX13). It marks the kernel as one whose images are guest
  memory: there an `imgw`, or an `smpi` load of a written image, through a
  state slot is refused by name, because its storage image would be a
  host copy that the atomics do not see (GD14, `translate/image.rs`). A
  `stop` under control flow ends the thread: its `r0l` is set to `0x8000`,
  past any pop, so it runs nothing more and stays for the exchanges and
  barriers of its group (GR10, `translate/mod.rs`, `flow.rs`). `intl` is
  NIR's `interleave` (F3, `translate/alu.rs`).
- **The executor** (`exec.rs`). `OpImageTexelPointer` and the atomics on
  the texel it names, through the dispatch's `texel` and `write_texel`, for
  the GLSL side of the harness.
- **The PBE sideband** (`image.rs`, `encode_pbe`). The descriptor of a
  non-linear image carries what `agx_batch_upload_pbe` writes for image
  atomics: the level's offset, its tile and the layer stride
  (`Level offset (sw)`, `Tile width (sw)`, `Tile height (sw)`,
  `Layer stride (sw)` of the genxml), from `Miptree`.
- **The device** (`compute.rs`, `vulkan_kernels.rs`). A launch whose kernel
  holds `flush_memory_to_texture` (`Dispatch::by_address`) runs alone: the
  job waits before it, which writes back every image the launches before it
  wrote, and drops every host copy, GD4's copies of guest memory among
  them (`Dispatcher::forget_images`). After it the job waits and drops them
  again, so a later launch reads its images from guest memory with the
  atomics in it. The kernel holds an `atomic`, so GD14's hash check follows
  the job, as for GZ15's global atomic.

## Proofs

Every test below ran on helios. The ones that need no device are in
`just ci::check`.

- **The harness for image atomics**
  (`apple/agx/image_atomic_tests.rs`,
  `image_atomics_land_where_their_glsl_puts_them_in_every_layout`). For
  each of the 13 kernels: D, each line equals Mesa's disassembly; the code
  holds a global `atomic` and `flush_memory_to_texture`. T, the kernel
  translates. E, for each layout of the image, the executor runs the GLSL's
  SPIR-V with the image as a storage image whose texel `(x, y, layer)` is
  the word at `Miptree::offset` of the view's level, and runs the
  translation over the same guest memory reached by address, with the
  texture table and the PBE in it. The two leave guest memory equal word
  for word, and every word the translation changed is a texel the GLSL
  wrote. Layouts: 2D twiddled 32x8 and 40x8, twiddled 128x32 at level 2,
  GPU-tiled 32x8, 160x72 and 65x65, GPU-tiled 256x64 at levels 1 and 3;
  2D array twiddled 16x8x3, GPU-tiled 70x8x3 with page-aligned layers and
  64x32x3 at level 1; 3D twiddled and GPU-tiled 8x8x4; cube twiddled and
  GPU-tiled with page-aligned faces. `atomic_add_2d_r32ui` runs every
  layout, over the whole of the GPU-tiled 65x65 (two by two page tiles,
  4,225 texels); the kernels of the other operations run in two (F5).
  `atomic_load_2d_r32ui` and `atomic_store_2d_r32ui` are refused by name.
  1 passed, 41.5 s in the debug build.
- **The address of each layout against `Miptree::offset`.** Mesa's code
  computes the texel's address from the PBE sideband
  (`libagx_image_texel_address`, F1), so the harness above is this proof:
  a texel that Mesa's arithmetic put anywhere but at `Miptree::offset`
  would make the two ways differ.
- **The order of a launch with an image atomic, without a device**
  (`cdm_tests.rs`,
  `a_launch_with_an_image_atomic_runs_alone_and_the_copies_are_made_again_after_it`).
  A job of Mesa's `store_2d_r32ui`, `atomic_add_2d_r32ui` and
  `store_2d_r32ui` gives: dispatch, wait, forget, dispatch, wait, forget,
  dispatch, wait. The atomic's dispatch binds no storage image, holds an
  `atomic`, and has the table's address in its uniforms.
- **GR11 on a device** (`render_tests.rs`,
  `a_kernel_changes_an_image_by_an_image_atomic_after_a_store`). A compute
  job runs Mesa's `store_2d_r32ui` through the PBE slot (a host copy,
  written back) and then Mesa's `atomic_add_2d_r32ui` by address, over one
  GPU-tiled 16x16 r32ui image in guest RAM. Every texel of the 16x8 they
  cover comes back as `x + 3x + y + 1`, read through GZ10's conversion,
  and the rest of the page keeps its bytes: a stale copy in either
  direction loses the store or the atomic. It runs with guest RAM imported
  and through GD4's copies. In `ci::check` it prints `SKIP` (MD15). The
  lavapipe run is below.

What the card's GR11 names as "the next draw shows it" is GD14's hash check
after a job that holds an `atomic`: the dispatch says so (the test of the
order above), and `texcache_tests.rs` shows that the check drops a texture
whose bytes changed. A draw that samples the changed texture on a device is
the seam of GZ16d.

## Findings

- **F1. An image atomic needs no layout arithmetic of the model.** Mesa
  lowers it (`agx_nir_lower_texture.c`, `image_texel_address`) to a load of
  the PBE descriptor from the texture table, the arithmetic of
  `libagx_image_texel_address` over the descriptor's sideband, and a global
  `atomic` at the texel's address. The sideband is written by the GL driver
  for every writable non-linear image whose descriptor is not extended. So
  the guest code computes the address, and what the model owes it is guest
  memory that is current: the order of the device above. The address agrees
  with `Miptree::offset` in every layout of the harness.
- **F2. Mesa's atomic kernels hold a `stop` under an `if`.** The preamble
  computes a flag from the tile sizes of the descriptor, and the main part
  tests it first. Under it are an `atomic` and stores at the fixed address
  `0x10_0000_0000` and a `stop`, then `pop_exec`. A valid descriptor never
  sets the flag. GZ8's decoder ended a part at its first `stop` and refused
  the code after it.
- **F3. `intl` reaches the corpus.** It is the offset inside a tile, a
  Morton code of the two 16-bit coordinates. Its meaning is NIR's
  `interleave` (`nir_opcodes.py`), which `agx_compile.c` writes as `intl`.
  Before this card it was refused as having no source of its meaning.
- **F4. The oracle drifts with its container.** `archlinux:latest` today
  regenerates the eight atomic kernels of `cs.jsonl` with another register
  allocation, and `img.jsonl` with the `local_bytes` key that GZ15 added
  after GZ16's corpus was made. Mesa is the same commit; glslang and
  spirv-opt are newer. The committed `cs.jsonl` and `img.jsonl` are kept.
  Only `imga.jsonl` is new. The other corpora came out byte for byte the
  same.
- **F5. A twiddled image has one row or one column of tiles.** Its tile is
  the square of the smaller padded side. So libagx's aligned width and
  `Miptree`'s row of tiles agree for any width, and a twiddled layout needs
  no run over several rows of tiles. A GPU-tiled one does, which is why the
  65x65 layout runs whole.
- **F6. A cube's atomic is layered.** Mesa passes the face as the layer
  (`is_layered` for a cube), over the layer stride of the sideband, as for
  a 2D array. The driver's PBE names a cube as a 2D array (F2 of GZ16).

## The lavapipe run

`measure/gz16b/run.sh` on helios, in `archlinux:latest` with
`vulkan-swrast 1:26.3.1-3` (llvmpipe, LLVM 23.1.5) and
`vulkan-icd-loader 1.4.363.0-1`: `devices-tests apple::agx` at commit `1176dec23` gave 248 passed and 0
failed, exit 0. `a_kernel_changes_an_image_by_an_image_atomic_after_a_store`
passed with guest RAM by udmabuf (Auto) and by copy (Copy).

The first run, at `f2c4ec988`, failed this test in Copy: texel (0, 0) was
240, not 1. The job waited and wrote the stored image back before the
atomic, but GD4's copies had been taken before the store, so the atomic
read stale bytes. The fix drops the copies before the atomic's launch too
(`compute::run`), which the test of the order now names.

## What this part did not build, and the proposed split

The rest of GZ16b, and GZ16c of `GZ16-REPORT.md`, are two cards:

- **GZ16c: images by address in the translator.** In a kernel with an
  image atomic, an `imgw` and an `smpi` load of an image through a state
  slot load and store their texels in guest memory, with the format's
  conversion in the shader. So does a store into an image whose format the
  host does not bind (GH10: sRGB, the packed 16-bit formats, E5B9G9R9 on
  lavapipe). The texel's place: the arithmetic of F1 over the sideband,
  which the device can hand the translator from the descriptor it reads,
  or `Miptree::offset`'s own terms as push constants, checked against
  `Miptree::offset` as here. A multisampled store is a crawl and a linear
  2D image 16,384 texels wide in the driver (`agx_batch_upload_pbe`,
  `agx_nir_lower_texture`'s robustness), which the oracle then needs
  `agx_nir_lower_texture_early` for. `atomic_load_2d_r32ui` and
  `atomic_store_2d_r32ui` of this corpus become its first proofs. Size M.
- **GZ16d: the seam and the dEQP baseline**, as GZ16c of `GZ16-REPORT.md`
  wrote it, with the image atomic's draw. Size S, after GZ16c.

Note of #1828 (GZ16c): neither GZ16c nor GZ16d removes R2 of
`GZ23-REPORT.md`, a driver kernel that samples a texture. GZ16c builds
images loaded and stored by address (`GZ16c-REPORT.md`), and a sampled
texture in a kernel stays refused.
