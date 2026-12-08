---
slug: phase-asahi-gz16
kind: verification
created: 2026-12-08
card: 1783
---

# GZ16 of phase asahi GS2: image writes and images in kernels, first part

The verification report of the first part of GZ16 (GP-g of `GS1-GPU.md`).
The codes are those of `GS1-GPU.md`. Codes `F1` to `F5` are new and belong
to this report. Mesa at `mesa-26.3.1` (commit `fec8830e`) ran as a program
(its AGX compiler under the asahi drm-shim, as in GZ14b). Nothing of it was
copied. No Apple file is in the repo or in CI (C1, C2).

The card is larger than one run. This part builds `imgw`, the storage
binding, the write-back in the layouts of GF16 and the hash check of GD14,
with the harness and the tests of the card's proof for them. The access by
address of GD14, the seam and the dEQP baseline are not built. The split
is at the end.

## What this part built

- **The corpus** (`hv/scripts/agx-oracle.sh`, `agx-oracle/img/`,
  `tests/corpus/img.jsonl`). 23 GLSL kernels, compiled by glslang and by
  Mesa's compiler, with each image bound as Mesa's GL driver binds it: image
  `n` is the texture descriptor at state slot `2n` for loads and its PBE
  descriptor at `2n + 1` for stores (`agx-oracle/cs.c`, `bind_images`), and
  with the driver's texture lowering (`agx_nir_lower_texture`) before Mesa's
  preprocessing. The kernels: a store into a 2D image of each of the 13
  image formats of GLES 3.1; a store into a 1D, 1D array, 2D array, 3D,
  cube and cube array image of rgba8, and a 3D image of r32ui; a store
  through image binding 2 (slot 5); a load of one image and a store into
  another (`load_store`); a load and a store of one image (`read_write`).
  `cs.jsonl` is unchanged by the new passes.
- **The decoder** (`vmlab-hv-agx`, `isa.rs`): `imgw` with its `pbesource`
  value, and the four `image_barrier_*` and `flush_memory_to_texture` of the
  group "memory barrier". Each line of the corpus disassembles as Mesa's
  disassembler prints it.
- **The translator** (`translate/image.rs`). `imgw` in a kernel is an
  `OpImageWrite` to a storage image at the binding of its PBE slot
  (`TEXTURE_BINDING + ts`), with no format in the shader (GH10), of the
  class that `Bindings::images` gives. 2D, 2D array and 3D are taken. Mesa
  writes 1D as 2D and cubes as 2D arrays (F2). An `smpi` marked `rw` is the
  load of an image (F3). When its slot is one of `Bindings::image_loads`,
  it reads the storage image of the written image with `OpImageRead`
  (GD14). Otherwise it is a texel fetch. The image barriers emit nothing
  (GX13). `flush_memory_to_texture` is refused by name, because GD14's
  access by address is not built. Also refused: a descriptor from the heap,
  `rtz`, a level other than 0, and a multisampled image.
- **The executor** (`exec.rs`). The `DeviceMemory` of a dispatch can hold
  images (`texel`, `write_texel`, both with a default). A kernel's loads
  and stores reach them at every component of the coordinate. Added:
  `OpVectorShuffle`, a 1D store's scalar coordinate, and the
  `SignExtend`/`ZeroExtend` image operands that glslang writes.
- **The written image** (`vmlab-hv-devices`, `apple/agx/image.rs`). A PBE
  descriptor is read into the `Shape` and `Miptree` of GZ10: the layout,
  levels, layers, the linear stride (written less 4) and the linear layer
  stride. The view is one level, with every layer from the address on. The
  host copy is that level in the packed form of `Miptree::to_host`. The
  write-back converts the image's span to the host form, puts the level in,
  and converts it back with `Miptree::to_guest`. The other levels and the
  padding keep their bytes. The host format comes from `sampling::host_format`.
  sRGB, block formats and swizzles other than identity and BGRA are refused
  (GH10). An `rw` load of a texture descriptor is the same kind of image
  (`WrittenImage::from_texture`).
- **The images of a launch** (`compute.rs`). The kernel's `imgw` slots and
  `rw` load slots are read from its program. The descriptors come from the
  kernel's texture words. A load slot whose texture descriptor has the
  address and level of a written image reads that image. Any other load
  slot is a storage image of its own, not written. A kernel that samples a
  texture is refused by name. `Dispatch` carries the images, and whether
  the kernel holds a `store` or an `atomic` (GZ15's global atomic). The refusal of GZ14c, "a kernel that names
  textures", is gone. A kernel whose words name textures that it does not
  use binds nothing.
- **The storage images on the device** (`vulkan_kernels.rs`). One host image
  serves each view for the whole job, found by its address and level, so a
  later launch reads what an earlier launch wrote. At its first use the
  view is read from guest memory and copied into the image ahead of the
  dispatch. At each wait, every image written since the last wait is copied
  out and written back in its layout. Only the bytes that differ from guest
  memory are written, in runs (F2 of GZ14c). The renderer then drops every
  cached texture on those pages (`TextureCache::invalidate`). Limits: at
  most 512 MiB of images a job (GR8). A format that the host does not bind
  as a storage image is refused by name (GH10). The device enables
  `shaderStorageImageReadWithoutFormat` and `...WriteWithoutFormat` where it
  has them, and refuses an image where it does not.
- **The hash check of GD14** (`texcache.rs`). A texture converted for a draw
  keeps a hash of its guest bytes, range by range. After a compute job with
  a `store` or an `atomic`, every texture of that address space is marked
  (`TextureCache::suspect`). The next draw of the space hashes each marked
  texture again (`TextureCache::check`). It drops the texture when the hash
  differs or none is known. A texture that is not marked is never hashed.

## Proofs

Every test below ran on helios. The ones in `vmlab-hv-agx` and the tests of
`apple::agx` that need no device are in `just ci::check`.

- **Harness for `imgw` by dimension and format**
  (`vmlab-hv-agx/tests/imgw.rs`,
  `image_kernels_write_what_their_glsl_writes`). For each of the 23
  kernels: D, each line equals Mesa's disassembly. T, the kernel
  translates. V, `spirv-val --target-env vulkan1.2` accepts it: 23 of 23 on
  helios. E, the executor runs the GLSL's SPIR-V and the translation over
  the same images, and the texels are the same. Each component goes through
  its format first: unorm and snorm rounding, half floats, and the integer
  widths. The table covers dimensions `2d`, `2d_array` and `3d` of `imgw`,
  and all 13 GLES 3.1 formats. 1 passed.
- **A test per layout for the write-back against GZ10's conversion**
  (`apple/agx/image_tests.rs`, 9 tests). Each test builds the PBE and the
  texture descriptor of one image, as Mesa puts them side by side, and
  checks:
  - the two descriptors give the same `Shape` and `Miptree`;
  - the uploaded view is the level that GZ10's conversion reads;
  - after the write-back of a view in which every byte differs, GZ10's
    conversion reads that view at its level and every other level
    unchanged;
  - exactly the bytes of the view changed in guest memory.

  Layouts: linear with a padded stride, linear array, GPU-tiled 2D at levels
  0, 1, 4 and 8, a GPU-tiled cube as a 2D array of page-aligned layers at
  level 2, a GPU-tiled R8 array, GPU-tiled 3D, and twiddled 2D at levels 0,
  2 and 5 and as an array. Two more tests cover the storage formats of the
  13 GLES formats, BGRA, sRGB and swizzles, and the extent of a view. One
  covers the refusals.
- **The images of a launch, without a device**
  (`cdm_tests.rs`,
  `the_images_of_a_kernel_are_its_pbe_and_texture_descriptors`). This test
  runs Mesa's own kernels from the corpus behind a texture word:
  - `read_write` binds one written image, which its load reads;
  - `load_store` binds the loaded image, not written, and the stored one;
  - an sRGB PBE is refused by name and slot.
- **The hash check** (`texcache_tests.rs`). After a store, the next check
  drops the texture whose bytes changed and the one that has no hash. It
  keeps the unchanged one, reads nothing of the texture without a hash, and
  does not check another address space. A second check reads nothing. A
  write-back drops exactly the textures on its pages.
- **On a device** (`render_tests.rs`,
  `a_kernel_writes_an_image_back_in_its_layout`). A compute job runs Mesa's
  `read_write` over a 16 by 8 rgba32f image in guest memory. It runs once
  GPU-tiled with guest RAM imported, and once linear through GD4's copies.
  Every texel comes back as twice what the guest wrote plus (x, y, 0.5, 1),
  read through GZ10's conversion, and no byte of the page past the image
  changes. The lavapipe run is `measure/gz16/run.sh`, in the container of
  `measure/gz6/run.sh`. Its result is in the section "The lavapipe run"
  below. In `ci::check` this test prints `SKIP`, because helios has no
  software Vulkan (MD15).

## GU11

- **The cost.** `the_cost_of_the_hash_of_gd14` hashed 64 MiB in 8.5 ms
  (7.9 GB/s) in the release build on helios. That is the same order as
  GZ1's 2 ms for 64 MiB. The check runs only after a job with a `store` or an `atomic`,
  and only over the textures of that address space. The cost per frame is
  therefore the size of the textures a draw of that space has cached. A
  program that writes buffers in every frame and samples 64 MiB of
  textures pays about 8.5 ms a frame on this CPU, or less when a texture
  is not used again.
- **The uniform words do not bound the pages that a kernel writes** (F5).
  A kernel stores through addresses that it computes. The base can come
  from a uniform word, but it can also be loaded from memory: Mesa's
  geometry kernels take a heap pointer from a buffer and add an atomic
  offset to it (GF27). So the check stays a check of every cached texture
  of the space, and no page set is derived from the uniforms.

## Findings

- **F1. The GL driver's binding of images is reproducible without the
  driver.** Image `n` is the descriptor pair at slots `2n` and `2n + 1`
  after the kernel's textures. Mesa's compiler writes a constant index as
  an immediate state slot. With that and `agx_nir_lower_texture`, the
  kernels compile under the drm-shim exactly as the driver would compile
  them. An image atomic, an image size query and an array or cube load are
  lowered to bindless instead (`agx_nir_needs_texture_crawl`). They need
  the texture heap's uniform, which the oracle does not lower, so the
  corpus holds none.
- **F2. Mesa writes three `imgw` dimensions only.** A 1D image is a `2d`
  store with y zero. A 1D array is `2d_array` with the layer third. A cube
  and a cube array are `2d_array` with the face in the layer, and the
  driver's PBE says 2D array for them (`agx_batch_upload_pbe`). The value is
  always four 32-bit registers in the corpus, and the level is always the
  immediate 0.
- **F3. An image load is an `smpi` with `rw`.** Mesa marks the texel fetch
  of an image load with `rw`. A load of an image that the same kernel
  writes is followed by nothing special. A store that a later load in the
  same kernel must see is followed by the four image barriers (`read_write`
  ends with them).
- **F4. The executor needed no barrier to show GD14's load.** `read_write`
  loads the texel that the same thread stores, so the order of the threads
  does not matter (GX12). A kernel that loads another thread's texel needs
  the barriers of GZ15.
- **F5.** See GU11.

## The lavapipe run

`measure/gz16/run.sh` on helios, commit `3ed09c147`, in `archlinux:latest`
with `vulkan-swrast 1:26.3.1-3` (llvmpipe, LLVM 23.1.5) and
`vulkan-icd-loader 1.4.363.0-1`: `devices-tests apple::agx` gave 239
passed and 0 failed, exit 0. `a_kernel_writes_an_image_back_in_its_layout`
passed with both kinds of guest RAM:

- GPU-tiled, guest RAM by udmabuf (Auto): 816 bytes written back.
- Linear, guest RAM by copy (Copy): 816 bytes written back.

The first run failed in this test and in the `cdm_tests` test of the
images. The container lacked the checkout, from which the tests read
`img.jsonl`. The script now mounts the checkout at its own path.

## What this part did not build, and the proposed split

The rest of the card's row is two cards:

- **GZ16b: the access by address of GD14.** A kernel that holds
  `flush_memory_to_texture`, which is what an image atomic gives (GF25),
  and a store into an image whose format the host does not bind (GH10:
  sRGB, the packed 16-bit formats, E5B9G9R9 on lavapipe) or into a
  multisampled image, load and store their texels in guest memory. The
  translator computes the texel's place with the layout arithmetic of
  GF16 from the descriptor, using the same functions as `Miptree::offset`.
  It needs the bindless form of the texture heap (F1) in the oracle and in
  the translator. Then `flush_memory_to_texture` is no longer refused, and
  GD14's check sees the store, because the kernel holds `atomic` or
  `store`. Proof: the harness for image atomics, each layout's address
  against `Miptree::offset`, and GR11 at the device: a kernel changes a
  texture by an image atomic and the next draw shows it. Size M.
- **GZ16c: the seam and the dEQP baseline.** A guest GLES 3.1 program on
  the P7 initramfs: a compute shader writes an image, the next frame draws
  it as a texture, and the read-back matches. The same with an image
  atomic after GZ16b. The baseline of the dEQP GLES 3.1 image load and
  store group, recorded with each failure named. Size S, after GZ16b.
