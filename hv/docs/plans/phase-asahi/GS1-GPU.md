---
slug: phase-asahi-gs1-gpu
kind: design
created: 2026-12-06
card: 1683
---

# Asahi GS1: a GPU model of the M1 that renders through host Vulkan

This document is an addition to `DESIGN.md` of this directory. It designs a
model of the M1's GPU (AGX, the G13G of T8103) for the machine `apple-m1`. The
model takes the work that the open Asahi kernel driver queues, and renders it
with Vulkan on the host. It is a design: it adds no feature code and creates no
card. It needs no Apple file (C1).

The codes of `DESIGN.md` keep their meaning here (`D1` to `D7`, `W1` to `W9`,
`N`, `Z`, `X`, `P`, `V`, `R`, `U`, `I`). The codes of this document are new and
stable: `GW` a source, `GF` a fact that was read, `GD` a decision, `GP-a` to
`GP-d` the four parts as the card names them, `GH` a host Vulkan requirement,
`GX` a line where the offload stops, `GR` a risk, `GU` an unknown, `GZ` a
card, `GQ` a question for the operator. `C1` and `C2` are the
two rules of card #1683: no Apple file in the repo or in CI, and the rules of
the GPU on helios.

A number marked *measured* was counted in the sources at the commits of
"What was read", in the sandbox of the card on 2026-12-06. "How to read
again" is at the end. A fact marked *from memory* is what the author remembers
of a public text, and the card that builds the part checks it first. A number
marked *est.* is an estimate. Sizes are those of `DESIGN.md`: S is one card
(1 unit), M is 2.5 units, L is 6 units, XL is a phase of its own.

## The request and the decision it changes

The operator asked (thread 2, post 303) to offload as much of the GPU as
possible to Vulkan on the host. Post 305 named the scope GS1.

`DESIGN.md` row X4 says that a model of the GPU "would have to be that
firmware" and designs none. GS1 replaces X4. The model is not the firmware. It
is a program of ours that answers the conversation of the open driver (X2) and
does the rendering on the host GPU. What the firmware does beyond that
conversation stays outside (GX1 to GX9).

## Summary

- **The firmware version is 13.5.** The open kernel driver accepts two
  firmware versions on the M1: 12.3 and 13.5 (GF1). 13.5 is the version that
  U5 chose for the display coprocessor, and m1n1 gives both coprocessors the
  same version from one string. So GS1 needs Z23.
- **GP-a** is the firmware interface: an ASC with two RTKit endpoints, a
  shared lock, nine message rings, work queues, and jobs that are small
  programs of ten operations (GF3 to GF9). Size L.
- **GP-b** is the command stream: 84 structures in three streams (GF11).
  Size two L.
- **GP-c** is the shader translator. On this GPU the vertex fetch, the
  blending, the clear, the load and the store of a render target are all
  shader code (GF13). So no picture exists without GP-c, and its first slice
  comes before the first triangle. The whole of it is XL: 136 instructions,
  about 15,000 lines (*est.*), of which GS1 builds about 13 units and a later
  stage the rest.
- **GP-d** is the frame path. Today a picture reaches the screen when the
  guest copies it into the boot framebuffer (N23). So the model writes each
  finished render target back into guest RAM. With the DCP (Z26) a swapped
  surface that the GPU model owns goes to the frame source without the copy.
  Size S now, M later.
- **The proof of GS1** is a known picture, rendered in the guest by Mesa's
  `asahi` driver on the Asahi kernel, copied to the boot framebuffer, and
  compared with a reference at the native frame protocol. It runs on a
  software Vulkan in `ci::hv-gate` and on a host GPU by hand.
- **12 cards** (GZ1 to GZ12), 36 units (*est.*). That is four fifths of the
  whole faithful model to the end of G2 (45 units). Each card from GZ2 on ends
  in a guest that renders more (D7).
- **Two assumptions of the card are not exact.** "The AGX machine code to
  SPIR-V" is not the whole of GP-c: the translator also has to give the shader
  the guest's memory, because shaders read their vertex data and uniforms by
  address (GF14, GD4). And "the boot framebuffer now" is not a path the GPU
  has: the GPU never scans out, so GP-d now is a write-back to guest RAM and a
  copy by the guest (GD6).

## Sources: what was read

- **GW1. The open kernel driver**, in the Asahi fork (W5) at tag
  `asahi-7.3.4-2` (commit `201be96d`, 2026-11-16, the tag of Z19):
  `drivers/gpu/drm/asahi/`, 20,580 lines of Rust in 44 files (*measured*), its
  `Kconfig`, `include/uapi/drm/asahi_drm.h` (1,194 lines), and
  `arch/arm64/boot/dts/apple/t8103.dtsi` and `t8103-pmgr.dtsi`. The licence of
  the driver files is `GPL-2.0-only OR MIT` (their SPDX lines). Read for facts
  under D3. Nothing is copied.
- **GW2. Mesa** at tag `mesa-26.3.1` (commit `fec8830e`, 2026-11-18):
  `src/asahi/` and `src/gallium/drivers/asahi/`, and `docs/drivers/asahi.rst`.
  MIT (the SPDX lines of the files that were read). *Measured* sizes in
  lines: `compiler/` 19,524, `vulkan/` 21,511, the Gallium driver 13,239,
  `lib/` 9,209, `isa/` 2,803, `libagx/` 2,053, `genxml/` 1,960, `layout/`
  1,861. Read for facts under D3, as the card asks. Nothing is copied: the
  tables of GP-b and GP-c are written by us from what the files say.
- **GW3. m1n1 v1.9.9** (W2, the pin of P7): `src/kboot_gpu.c` (787 lines) and
  the call of `dt_set_gpu` in `src/kboot.c`.
- **GW4. The tree of this repo** at `c1287c1f`: `src/qemu/hostgpu.rs`,
  `hv/crates/vmlab-hv-proto/src/machine.rs`,
  `hv/crates/vmlab-hv-devices/src/virtio/gpu/`, and
  `hv/crates/vmlab-hv-vmm/src/apple.rs`.
- **GW5. Standards**: the Vulkan and SPIR-V specifications (W8's kind).

Mesa is also a **running program** in this design: its shader compiler is the
oracle of GP-c (GD5), as QEMU is the oracle of the CPU core.

## What was read: the facts

### The kernel side

- **GF1. The firmware versions.** The driver reads `apple,firmware-compat`
  from its node and picks a firmware interface by GPU generation, variant and
  version (`driver.rs`, the `match` in `probe`). It has five: G13 with 12.3.0,
  G14G with 12.4.0, G13 with 13.5.0, G14G with 13.5.0, G14X with 13.5.0. Any
  other combination is "Unsupported GPU/firmware combination" and the driver
  does not bind. The M1 is `apple,agx-t8103`, G13 variant G. So **the M1 has
  12.3.0 and 13.5.0, and no other**. m1n1 writes the property (`dt_set_gpu`)
  from the same OS firmware version as the DCP's (I1): 12.3.1 becomes 12.3,
  13.5 beta 4 and 13.6.1 become 13.5, every other version stays itself.
  Today's ADT string names 12.1 (I2), which the driver refuses.
- **GF2. What m1n1 needs in the ADT.** With a `gpu` alias in the Linux tree,
  `dt_set_gpu` needs the node `/arm-io/sgx` with `perf-state-count`,
  `perf-state-table-count`, `perf-states` and `perf-states-sram`, and reads
  the core mask at `sgx` + `0xd01500`. It writes the
  operating points into the Linux tree. It turns the ADT regions
  `gfx-handoff`, `gfx-shared-region` and `gpu-region` of `sgx` into the
  reserved memory `uat-handoff`, `uat-pagetables` and `uat-ttbs`. It fills
  three blocks at the top of RAM (`hw-cal-a`, `hw-cal-b`, `globals`) from the
  perf states and names them in reserved memory. A missing `sgx` node stops
  the Linux tree (Z2's finding). All of these values are ours (V3). None is
  measured on a chip.
- **GF3. The device.** The node `gpu@206400000` has two regions: `asc` at
  `0x2_0640_0000` (`CPU_CONTROL`, as Z8's ASC) and `sgx` at `0x2_0400_0000`,
  16 MiB. Its mailbox is `0x2_0640_8000` with AIC IRQs 575 to 578. Its power
  domain is `ps_gfx`. The driver reads nine registers of `sgx` and writes
  none: the six ID registers at `0xd04000` to `0xd0401c`, the two core masks
  at `0xd01500` and `0xd01514`, and the fault information at `0x17030` after
  a fault (`regs.rs`). It checks the ID against its table of T8103:
  generation 4, variant 2, one cluster, at most 8 cores. The firmware reaches
  other blocks of the SoC through a list of I/O mappings that the driver hands
  over in the init data: 20 slots, 10 of them filled for T8103
  (`hw/t8103.rs`). The model uses none of them.
- **GF4. The UAT.** The GPU's MMU uses the page table format of ARM64 with
  16K pages (`mmu.rs`, `pgtable.rs`). The TTBAT in `uat-ttbs` has 64 contexts,
  each a pair of table bases. The upper half (`0xffff_ffa0_0000_0000` to
  `0xffff_ffb0_0000_0000`) is the kernel's and holds the firmware structures.
  The lower half of a context is the address space of one client of Mesa.
- **GF5. The handoff.** `uat-handoff` holds a structure that the driver and
  the firmware share: two magic numbers, a two-party lock (`lock_ap`,
  `lock_fw`, `turn`), the current context, and 65 flush slots. At probe the
  driver starts the ASC's CPU and then waits up to 1 s for the firmware's
  magic number. So the model writes its magic number when `RUN` is set,
  before RTKit boots.
- **GF6. The endpoints and the init.** After the RTKit boot (Z8) the driver
  starts endpoint `0x20` (firmware) and `0x21` (doorbell). It sends one init
  message on `0x20` with the GPU address of the init data. Every later
  message from the driver is a doorbell on `0x21`: a pipe channel by type and
  index, the device control channel, a kick, or the firmware control
  channel. The only message the driver accepts from the firmware is the
  receive doorbell on `0x20` (`gpu.rs`).
- **GF7. The channels.** The init data names ring buffers in shared memory,
  each with a read and a write pointer: three pipe channels to the firmware
  (vertex, fragment, compute), device control, and firmware control, and
  from the firmware: events, the firmware log (six sub-rings), a trace ring
  and statistics (`channel.rs`, `fw/channels.rs`). Device control has 27
  message types in 13.5, of which the driver sends four: `Initialize`,
  `DestroyContext` (also used alone as a cache flush), `GrowTVBAck` and
  `RecoverChannel`. It defines `IdlePowerOff` and never sends it. The event
  ring has five messages that the driver acts on: `Flag` (stamps fired),
  `Fault`, `Timeout`, `GrowTVB` and `ChannelError`.
- **GF8. Work queues.** A pipe channel message names a work queue: a ring of
  pointers to commands, with a ring state that both sides update
  (`fw/workqueue.rs`). There are six command types. The driver queues five:
  `RunVertex`, `RunFragment`, `RunCompute`, `Barrier` and `InitBuffer`. It
  never queues `RunBlitter`.
- **GF9. A job is a small program.** A run command carries a microsequence:
  a list of operations that the firmware interprets (`fw/microseq.rs`). The
  driver defines ten: start and finalize for each of vertex, fragment and
  compute, two waits for idle, `Timestamp` and `RetireStamp`. The start
  operation points to the parameters of the job. Completion is a stamp: a
  counter in shared memory that the firmware sets, followed by a `Flag`
  event with the bit of the stamp's slot (`event.rs`, 128 slots).
- **GF10. What a render job carries** (`fw/vertex.rs`, `fw/fragment.rs`, and
  the UAPI's `drm_asahi_cmd_render`). The vertex half: the address of the VDM
  control stream, and the tiler's buffers. The fragment half: the size, the
  layer and sample counts, the depth and stencil buffers with their load and
  store addresses, the scissor and depth bias arrays, the sampler heap, and
  four programs with their resource words: background, end of tile, and the
  two of a partial render. The kernel copies these from the user's command
  with checks. It does not read the control stream or a shader.
- **GF10a. The tiler's memory is the firmware's business.** The driver gives
  the firmware a buffer manager with free pages. The firmware asks for more
  with `GrowTVB`. Only the firmware and the GPU read what is in them.

### The Mesa side

- **GF11. The command stream** is described in `genxml/cmdbuf.xml`: 84
  structures (*measured*). Three streams are chains of words with links and a
  terminator: VDM (vertex: state, the vertex shader words, the outputs, index
  lists, tessellation), CDM (compute: launch words, sizes, indirect), and
  the PPP state that a VDM state names (viewport, scissor and depth bias
  index, face and stencil, cull, the fragment shader words, the output
  selection). A shader word names a USC word list: uniforms from memory,
  textures, samplers, the shared registers, the shader address and the
  pre-shader. Mesa has a decoder of all of it (`lib/decode.c`, 1,119 lines),
  which is the size of a first reader.
- **GF12. The instruction set** is described in `isa/AGX2.xml`: 136
  instructions (*measured*). By kind, counted by name: 55 of immediates,
  integer, bit, float, conversion and select arithmetic in 16 and 32 bits,
  13 functions (rounding, reciprocal, square root, sine, logarithm,
  exponent, and the two derivatives), 22 of control flow, 13 of memory,
  stack, atomics and stores of uniform and texture state, 17 barriers and
  the like, and 16 that are the GPU's own: `st_var`, `no_var`, `ld_tile`,
  `st_tile`, `sample_mask`, `zs_emit`, `iter`, `iterproj`, `ldcf`, `smpf`,
  `smpi`, `imgw`, `imgwblk`, `pixwait`, `pixrel`, `wait`. Control flow works
  on a nesting counter in register `r0l` (`compiler/README.md`): an
  instruction runs while the counter is zero, `if`, `else` and `while`
  compare and change it, `pop_exec` lowers it, and Mesa's compiler writes it
  directly for a `break` (`compiler/agx_lower_pseudo.c`). That an
  instruction runs only at zero is *from memory*.
- **GF13. Much of the pipeline is shader code.** There is no fixed vertex
  fetch: the vertex shader loads each attribute from memory, from base
  addresses in its uniforms (`lib/agx_nir_lower_vbo.c`, `agx_abi.h`). `r5`
  and `r6` hold the vertex and instance numbers. There is no blend state: a
  fragment shader reads the tile with `ld_tile`, blends and writes with
  `st_tile` (`lib/agx_nir_lower_tilebuffer.c`). The clear, the load and the
  store of a render target are the background and end-of-tile programs,
  compiled by the same compiler (`lib/agx_bg_eot.c`). Geometry shaders,
  tessellation and transform feedback are compute kernels of Mesa
  (`libagx/`).
- **GF14. Shaders read memory by address.** `load`, `store`, `atomic` and
  the uniform words take 40-bit GPU addresses of the client's context. Mesa
  also relies on a zero page at a fixed address (`AGX_ZERO_PAGE_ADDRESS`).
- **GF15. Varyings.** A vertex shader writes numbered outputs with `st_var`.
  The fragment shader names coefficient registers, bound to those outputs by
  a table, and interpolates with `iter`, or reads the raw plane coefficients
  with `ldcf` (`docs/drivers/asahi.rst`).
- **GF16. Images** have three layouts: strided linear, GPU-tiled (tiles of
  one page in raster order, Morton order inside) and twiddled, each with
  mipmaps, layers, cubes and 3D, and a sparse form with a page table
  (`asahi.rst`, `layout/`). A fourth property is lossless compression of a
  non-linear image. Mesa never decodes a compressed image on the CPU: it
  decompresses with a compute kernel that reads the image through the GPU
  (`libagx/compression.cl`, `agx_decompress` in the Gallium driver). The
  driver's format table names block-compressed formats of the BC and ETC
  families.
- **GF17. Mesa has a second transport**, virtio-gpu "native context"
  (`lib/agx_device_virtio.c`): the same UAPI carried to a host that has the
  AGX kernel driver. Our host has no AGX GPU, so it is of no use here.

### The host side, in this repo

- **GF18. The pick of the host GPU exists.** `src/qemu/hostgpu.rs` (`pick`)
  resolves a `gpu {}` of a VM to a host GPU and its render node, and the
  description carries it as `Display.render_node`.
  `virtio/gpu/modifiers.rs` already finds the Vulkan physical device of a
  render node by the render minor of `VK_EXT_physical_device_drm`, with
  `ash` 0.38, which `vmlab-hv-devices` already depends on. The Vulkan filter
  layer of the Venus path is for a guest that sees the host's devices, and
  this model shows the guest none.
- **GF19. The apple machine refuses a GPU today.** `validate_display` of
  `apple.rs` accepts only `apple-boot-fb` with no `gpu` and no
  `render_node`. `GpuMode` has `virgl` and `venus`.

## The decisions

- **GD1. Model below the unchanged open driver.** The guest runs the Asahi
  kernel driver and Mesa as they are. The model is the ASC, the UAT and the
  rest of GF3 to GF10. Two other ways were weighed. A virtio-gpu with Venus
  beside the Apple devices is small (the device exists, and Z7 built the
  transport), but it is not the M1's GPU and it exercises none of the Asahi
  GPU drivers, so by D4 it is a shortcut at most, and the card asks for the
  other thing. An interpreter of the shaders on the host CPU needs no host
  GPU, but it is the opposite of post 303.
- **GD2. One firmware interface: G13 at 13.5.** For the reasons of GF1 and
  U5. 12.3 would be a second table of layouts, by X5 only on request.
- **GD3. Immediate rendering.** The model does not tile. When a fragment job
  starts, it walks the VDM stream of the matching vertex job and issues the
  draws in order into one Vulkan render pass. The vertex job alone only
  completes its stamp. So the tiler's memory is never used (GX3).
- **GD4. Guest memory reaches the shader two ways.** Buffers that a shader
  reads by address (GF14) are not copied: the guest RAM is imported into
  host Vulkan as buffers, and the translated shader turns a GPU address into
  an offset through a table that the model derives from the UAT page tables
  of the context. Images are copied: the model converts a texture from its
  layout (GF16) into a host image, keyed by its descriptor, and converts it
  again when its pages change. Which import the host driver allows for the
  backing of guest RAM is GU1, and GZ1 measured it (`GZ1-REPORT.md`): a
  udmabuf of the RAM's memfd, imported as a dma-buf, on RADV and on
  lavapipe. The shader reaches it by device address, in windows of at most
  4 GiB, because lavapipe's storage buffer range is 128 MiB. The fallback,
  not needed on helios, is to copy the ranges that a job names, found from
  the uniform words and attachments, which is exact for Mesa's GL driver
  and loses the generality.
- **GD5. Mesa's compiler is the oracle of GP-c, as a running program.** A
  test shader goes two ways: straight to the host Vulkan as SPIR-V, and
  through Mesa's AGX compiler (built on the x86 host, which Mesa supports
  with its `drm-shim`) and then through our translator. Both run on the same
  Vulkan, and the results are compared. No Apple hardware and no host GPU is
  needed: a software Vulkan does. What this cannot show is GR2.
- **GD6. GP-d now is a write-back.** At the end of a fragment job the model
  writes every stored attachment back to guest RAM in its guest layout, as
  the end-of-tile program names it. The guest's CPU can then read it, which
  is how a compositor without a display driver puts it into the
  `simple-framebuffer` of N23. A compressed attachment is the exception: no
  guest CPU reads it (GF16), so the model may keep the host image and write
  a form of its own.
- **GD7. Vulkan objects are caches.** The truth of the GPU's state is guest
  memory and the small state of GP-a (ring positions, stamps, the lock).
  Host images, pipelines and translated shaders can be dropped and made
  again. This is what makes reset simple. Snapshots are GQ3.
- **GD8. The line of GX holds by error, not by silence.** A message, a
  command, a stream word or an instruction that the open driver never emits
  ends the job with the error of the protocol (`ChannelError` or a fault
  event) and one log line that names it, as X2 says.

## The four parts

### GP-a. The firmware interface (size L, *est.* 4,500 lines)

What the model does, in the order of a boot:

1. The boot stage reserves the three UAT regions and the `sgx` node of GF2
   in the ADT. The `sgx` MMIO region answers the nine registers of GF3 with
   values of ours inside the driver's table, and logs every other access
   (`3d:G3f`).
2. When Linux sets `RUN`, the model writes its magic number into the
   handoff, and then serves Z8's RTKit boot.
3. On the init message it reads the init data through the kernel half of
   the UAT and finds the channels. It reads only the fields it needs: the
   ring addresses and sizes, the stamp and timestamp areas, and the buffer
   manager control pointers. It reads none of the power and thermal tables
   (GX1).
4. On a doorbell it reads the named ring. For a pipe message it walks the
   work queue, and runs each command's microsequence with an interpreter of
   the ten operations of GF9.
5. It takes the handoff lock from the firmware's side whenever it reads a
   context's tables, and it answers a flush request of the driver by
   dropping its cached translations of the range.
6. It completes a job by writing the stamps, the timestamps (host time) and
   the ring state, and sending `Flag` and the receive doorbell.
7. It answers the error conversation: a GPU address that does not map gives
   the fault information register and a `Fault` event, a job that the model
   refuses gives `ChannelError`, and `RecoverChannel` and `DestroyContext`
   have their effects on the model's state. A host job that runs too long
   gives `Timeout`.

The structures have versions inside the driver (the `versions` macro: fields
that exist from 13.0 beta 4, 13.2, 13.3). The model has one table of offsets
for G13 at 13.5, written by us, with a unit test that pins each structure's
size against the sizes that the driver asserts.

Mark: E for the path of a render and a compute job. D for the error
messages that no test guest triggers on its own, until GZ4's test program
triggers them.

### GP-b. The command stream to Vulkan draws (size 2 L, *est.* 7,000 lines)

1. A reader of the 84 structures of GF11, written by us as a table with a
   test per structure.
2. The render pass: the attachments of the fragment job (size, layers,
   samples, formats from the end-of-tile program's resource words), the
   depth and stencil buffers and their load addresses. The background
   program runs as a first full-screen draw and the end-of-tile program as a
   last one, both through GP-c. The model does not recognise them by
   pattern.
3. The walk of the VDM stream: state words update a current state, and an
   index list is one `vkCmdDrawIndexed` or `vkCmdDraw`. The index buffer is
   guest memory (GD4). PPP state becomes dynamic state: viewport, scissor,
   depth bias, cull and front face, depth compare and write, stencil. There
   is no blend state to translate (GF13).
4. A pipeline per pair of translated shaders and fixed state, cached.
5. Textures and samplers: the descriptors that the USC words name, the
   three layouts with mipmaps, layers, cubes and 3D, the format table,
   border colours. Each texture is a host image made by conversion (GD4).
6. Later, outside GS1: the CDM stream as compute dispatches, tessellation
   words, the sparse page tables, image writes.

Mark: E for what the proof programs draw, by stage. D for the rest of a
table until a guest program reaches it.

### GP-c. The shaders: AGX machine code to SPIR-V (size XL)

This is a compiler from back to front. Its front end reads what Mesa's back
end writes. The honest comparison is Mesa's own compiler: 19,524 lines for
the forward direction and 2,803 for the instruction set. The reverse
direction has no register allocator and no optimiser, but it has a decoder,
a recovery of structure, a second emitter and the memory problem of GD4.
*Est.* 15,000 lines of Rust with tests, in five slices:

1. **Decode and a typed form** (M): the 136 instructions as a table of
   ours, operands with their 16-bit and 32-bit halves, immediates and
   uniform registers. The register file becomes SPIR-V variables of 16 bits
   that pairs view as 32, so the halves alias as they do on the chip.
2. **Control flow** (M): the translator keeps the nesting counter of GF12
   as a variable, which is exact for a direct write such as a `break`. A
   run of instructions between two changes of the counter becomes one
   selection on "the counter is zero", and a backward jump becomes a loop,
   so the SPIR-V is structured. Calls, the stack and returns become
   functions and an array. A jump that fits neither form is outside (GX6).
   The exact rule of each control instruction is the first thing GZ6 takes
   from the instruction set description.
3. **Arithmetic** (L): the integer, bit, conversion and float operations,
   in both widths, with half floats, and the functions of GF12. The
   exact rounding of the chip is not known to any source (GR2).
4. **The GPU's own instructions** (L): `st_var` to output variables in the
   order of GF15. `iter` and `iterproj` to inputs with the interpolation
   that the coefficient binding names. `ldcf` to plane coefficients computed
   from the per-vertex values (GH4). `ld_tile` and `st_tile` to a read and a
   write of the colour attachment in the shader (GH3), with the tile
   buffer's raw formats. `sample_mask` and `zs_emit` to the sample mask,
   discard, depth and stencil outputs (GH5). `smpf` and `smpi` to sampling
   with their modes: bias, explicit level, gradients, shadow compare,
   gather, offsets, and texel fetch.
5. **Memory** (L): `load` and `store` through the address table of GD4,
   uniform words, the pre-shader that fills uniform registers once for a
   draw, atomics, the local memory and barriers of compute kernels, image
   writes. The compute half of this slice is outside GS1.

A translated shader is cached by a hash of its code and of the words that
change its meaning. Translation runs on the host CPU (GX7).

Mark: E by slice, for the instructions that the proof programs and the
corpus of GD5 reach. The table marks each instruction with the test that
reaches it. An instruction with none is D.

### GP-d. The frame path (size S now, M with the DCP)

- **Now (N23).** GD6: the write-back to guest RAM at the end of each
  fragment job. The guest copies the picture into the `simple-framebuffer`,
  and the frame source of N23 shows it. The cost is one read-back of each
  stored attachment for each frame: 8 MiB for 1920 by 1080 in four bytes.
- **Later (Z26).** The DCP model reads swapped surfaces through
  `disp0_dart` (I9). When the pages of a surface are the store target of the
  GPU model's last job, the DCP model takes the host image and the
  write-back is skipped until a guest CPU reads the pages. This needs a way
  to learn of that read, which is the page tracking of GU2. Without it the
  DCP path works unchanged with the write-back, only slower.

## Host Vulkan: what the model needs

The host GPU and its render node come from the existing pick (GF18). The
description gains one value, `GpuMode::Agx`, and the apple machine accepts it
with a `render_node` (GF19). This changes a shared type of `vmlab-hv-proto`.
Without a `gpu`, the machine has no `sgx` node and behaves as today.

- **GH1.** Vulkan 1.3 with dynamic rendering.
- **GH2.** Guest RAM as buffer memory: a udmabuf of the memfd that backs
  the RAM, imported with `VK_EXT_external_memory_dma_buf`, and
  `bufferDeviceAddress`. RADV refuses `VK_EXT_external_memory_host` on that
  shared mapping. Lavapipe takes both. GU1.
- **GH3.** A fragment shader that reads the colour attachment it writes:
  `VK_KHR_dynamic_rendering_local_read`. Without it, blending needs a copy
  of the attachment before each such draw.
- **GH4.** `VK_KHR_fragment_shader_barycentric`, for `ldcf` on a varying
  that is not flat. Mesa uses `ldcf` for flat shading, where a flat input is
  enough, and for interpolation at an offset. Lavapipe does not have it
  (`GZ1-REPORT.md`): GZ9 chooses a geometry stage that hands the three
  vertices' values over, or a test of those shaders on the host GPU only.
- **GH5.** `VK_EXT_shader_stencil_export`, 16-bit integers and floats in
  shaders, `shaderInt64`, sample-rate shading.
- **GH6.** The block-compressed formats of GF16 that the host lacks are
  decoded on the host CPU at upload.

GZ1 *measured* GH1 to GH6 on helios's RADV (Mesa 26.2.6, `renderD129`,
the AMD iGPU) and on the CI's lavapipe (Mesa 25.2.8 of Ubuntu 24.04): both
have GH1, GH3 and GH5, GH2 by the udmabuf of GU1, and no ETC2 (GH6).
Lavapipe lacks GH4. Helios has no `renderD130` and no lavapipe installed
(`GZ1-REPORT.md`, F1 and F2).

## Where the offload stops

The card asks what cannot be offloaded and how the cards stop there. Each
row is a line that a card does not cross without a new decision.

- **GX1. Power, thermal and performance control.** The init data holds
  tables for the firmware's control loops, and the statistics ring reports
  power and temperature. The model reads none and sends none. The driver
  works without statistics messages (it only logs them).
- **GX2. Scheduling.** Priorities, preemption and the context store exist
  in the structures. The model runs jobs in the order of the doorbells.
- **GX3. The tiler.** No tile vertex buffer, no `GrowTVB`, no partial
  render. The two partial programs of a job never run. A guest that measures
  the tiler's memory sees none used.
- **GX4. Time.** Timestamps are host time. The model has no GPU speed of its
  own.
- **GX5. Exact pixels.** Coverage, interpolation, filtering and the
  rounding of the mathematics functions are the host driver's. The proof
  pictures are chosen to be the same under any conforming rasteriser, and
  comparisons of real scenes use a tolerance.
- **GX6. Code that Mesa does not emit.** Instructions whose meaning Mesa
  itself does not know (it names them `unknown_barrier_1`,
  `uniform_store_unk`, `doorbell`, `map`, `unmap`), control flow that is not
  in the form of GP-c's slice 2, and the helper program that Mesa hands
  over for the firmware to start when a shader core needs scratch memory
  (`libagx/helper.cl`): the model gives a translated shader its stack as a
  local array and never starts the helper. GD8 applies.
- **GX7. What stays on the host CPU.** The firmware conversation, the walk
  of the streams, the translation of shaders, the conversion of image
  layouts and the write-back. They are not rendering, and post 303 does not
  ask to move them. The conversion of layouts can move to a compute shader
  later if GU3 says it matters.
- **GX8. A second firmware version, other chips, the firmware log and
  trace rings.** Not built (X5's rule).
- **GX9. The behaviour of the real firmware on wrong input.** A real
  firmware can crash, and RTKit reports it. The model never crashes its ASC
  on its own. Z8's crash path stays for tests.

By D6 the same limit holds as for the rest of the phase: the model is
compared with our reading of the open driver and with Mesa as a program, not
with a chip.

## Risks

- **GR1. The memory import fails on the host driver** (GU1). GZ1 found an
  import that works on RADV and lavapipe, so this is a risk for other host
  drivers only. Then GD4 falls back to copying, which is correct for the GL driver's uses that were read
  and unknown for the rest. GZ1 is first for this reason.
- **GR2. The oracle and the model agree and both differ from the chip.**
  GD5 proves that the translator inverts Mesa's compiler. It cannot prove
  what an instruction does on silicon. This is R2 again, and Q4 (a reference
  machine) is the only full answer.
- **GR3. Derivatives.** Implicit texture levels and `dfdx` need the
  fragment's neighbours. SPIR-V gives them only in control flow that is
  uniform across the quad. Where Mesa's code samples inside a branch, the
  translator must move the derivative of the coordinates out of the branch
  or prove the branch uniform. GZ9 measures how often the corpus does it.
- **GR4. Speed.** Each draw may translate a shader and build a pipeline,
  and the emulator is slow already (R6). The first frame of a program can
  take seconds. The proof sets its time limits from a measured run.
- **GR5. Changed pages.** A texture is converted again only when its pages
  change, so the model must learn of guest writes (GU2). A missed change is
  a stale picture, which a test of exact pixels shows and a human may not.
- **GR6. The Rust kernel driver.** `DRM_ASAHI` depends on `RUST`. The P7
  build of the fork kernel needs a Rust toolchain for the kernel in the
  build image, pinned (GZ2).
- **GR7. The driver changes.** The pins are the tag of GW1 and the Mesa of
  the guest image. A moved pin runs every stage again (R3). The UAPI is
  stable since it went upstream (*from memory*), the firmware structures are
  private to the fork.
- **GR8. A hostile guest.** The streams and shaders are guest input to code
  that drives the host GPU. Every address goes through the UAT walker with
  bounds, every count has a limit, and the readers of GP-a to GP-c get fuzz
  targets with the first card that parses each (the rule of
  `docs/reviews/fuzz-coverage.md`).
- **GR9. The host GPU is shared.** C2: on helios only `renderD129` or
  `renderD130`, never `renderD128`, no bind or unbind of a host device, no
  driver unload, no sudo for the GPU, the lock `win3d-gpu-AMD1.lock` for at
  most 30 minutes, and an Xid in the host log means stop and report. Every
  card below that touches a host GPU carries these lines.

## Unknowns, and the card that settles each

- **GU1.** Which import of guest RAM the host Vulkan driver takes, for the
  backing that vmlab-hv gives the RAM of an apple machine. GZ1. Settled in
  `GZ1-REPORT.md`: a udmabuf of the memfd as a dma-buf, measured to 8 GiB
  on both drivers, with device addresses.
- **GU2.** How the model learns that the guest wrote a page: a write log of
  the emulator's memory path, or a hash of the pages at each use. GZ1
  measures the cost of both on a 64 MiB texture set. Settled in
  `GZ1-REPORT.md`: a write log on the emulator's per-page watch words,
  which every store already reads (0.064 ms to arm 64 MiB, 30 to 50 ns for
  each armed page written), against 2 ms for each use of a hash.
- **GU3.** The time of a frame by part (translation, conversion, draws,
  write-back). GZ7 measures the first, GZ11 the whole.
- **GU4.** Whether the pinned Fedora Asahi image (U7) has a kernel with the
  GPU driver and a Mesa with `asahi` that match the tag of GW1 in UAPI. GZ1
  reads the packages. If not, the proof uses the P7 kernel and a Mesa built
  for the guest from the pin of GW2. Settled in `GZ1-REPORT.md`: yes. Kernel
  7.3.4-401.asahi.fc44 with `DRM_ASAHI` as a module, and Mesa 26.2.7 with
  `asahi_dri.so`, whose UAPI header is the same file as that of the tag. The
  image has no Mesa Vulkan driver.
- **GU5.** Which ID register values the driver and Mesa need beyond the
  checks of GF3 (Mesa prints a renderer name from them). GZ2.
- **GU6.** How many of the 136 instructions the GL driver emits for the
  proof programs and for the dEQP groups of GZ8. The harness of GD5 counts
  them, and the count decides what stays D.

## Stages and cards

GS1 has four steps. Each ends in a guest that renders more (D7).

- **GS1.1 The driver binds.** Linux prints the GPU's information and
  `renderD128` exists. Mesa names the GPU.
- **GS1.2 A frame completes and a clear arrives.** A GL program's clear
  colour is in the pixels it reads back.
- **GS1.3 Triangles, then textures and blending.**
- **GS1.4 The proof.** A known picture on the screen of the machine.

Every card ends with `just ci::check` at exit 0, lists the sources that it
read, keeps D1 to D3 and C1, and marks each part E or D with the guest that
exercises it. "Seam" is a test at the control socket of `vmlab-hv`. P3 is a
device test with the conversation as a script, as in `DESIGN.md`. "Harness"
is the comparison of GD5.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ1 | asahi GPU: the host Vulkan facts, a measured spike | GU1, GU2, GU4 and the *from memory* marks of GH2 to GH5: a test program of ours on helios under C2 and on the CI's software Vulkan. Read the pinned Fedora packages. No feature code. | A report beside this document with each answer, the driver versions and the commands. | S | none | GZ2, GZ3 |
| GZ2 | asahi GPU: the `sgx` node, the UAT regions and the ASC, to a bound driver | GP-a steps 1 to 3 and GF2: the ADT node with perf states of ours, the three regions, the `sgx` registers, the ASC and its mailbox on the map, the handoff, endpoints `0x20` and `0x21`, the init data reader, `Initialize`. The P7 stage of the fork kernel gains `DRM_ASAHI` and its Rust toolchain (GR6). `GpuMode::Agx` in the description, refused by every other machine. GU5. | P3 for the handoff lock and the init. Seam: m1n1 writes the GPU node with `apple,firmware-compat = 13.5.0`, Linux prints the GPU information lines and creates `renderD128`, and the boots of G1 pass unchanged without a `gpu`. RTKit shutdown and restart (R5). | M | Z8, Z23 | GZ1, GZ6 |
| GZ3 | asahi GPU: channels, work queues and jobs, with a renderer that draws nothing | GP-a steps 4 to 6: the rings, the UAT walker for user contexts, the five commands, the microsequence interpreter, stamps, timestamps, flush requests. Fuzz targets for the readers (GR8). | P3 with a render job as a script, its order taken from the driver. Seam: a GL program of the P7 initramfs, on Mesa's `asahi`, submits a frame and its `glFinish` returns with no timeout in the kernel log. | M | GZ2 | GZ6 |
| GZ4 | asahi GPU: faults, errors, recovery and power | GP-a step 7: the fault register and event, `ChannelError`, `Timeout`, `RecoverChannel`, `DestroyContext`, and the power domain `ps_gfx` going off and on under the driver. | P3. Seam: a test program submits a job with an unmapped address through the UAPI, the kernel reports the fault, and the next job of another context completes. The driver unbinds and binds again. | S | GZ3 | GZ5 to GZ10 |
| GZ5 | asahi GPU: the host renderer and guest memory | GD3, GD4, GD7 and GH1, GH2: the Vulkan device on the picked render node (GF18), the import of guest RAM or the fallback by GZ1's answer, the address table from the UAT, the render pass of a fragment job with its attachments, and the write-back of GD6. | P3 against the software Vulkan: an attachment filled by a fixed test shader arrives in guest RAM in the linear and the GPU-tiled layout. | M | GZ1, GZ3 | GZ6 |
| GZ6 | asahi GPU: the shader translator, first slice, to a clear | GP-c slices 1 and 2 for straight code, the instructions that the background and end-of-tile programs use, `st_tile`, uniform words. The harness of GD5 with Mesa's compiler built on the host from the pin of GW2. | Harness: the background and end-of-tile programs of every render target format that Mesa's GL driver makes. Seam: `glClear` and `glReadPixels` in the guest return the colour, on both layouts. | M | GZ5 for the seam, none for the harness | GZ2 to GZ5 |
| GZ7 | asahi GPU: the VDM stream and a triangle | GP-b steps 1 to 4, and of GP-c: `load` through the address table, `st_var` for the position, the pre-shader, viewport and scissor. GU3. | A test per structure of GF11. Seam: the guest draws one triangle of one colour, and the pixels read back are that colour inside and the clear colour outside, at points away from the edges (GX5). | L | GZ6 | GZ8 |
| GZ8 | asahi GPU: the translator's arithmetic and control flow | GP-c slices 2 and 3 in full. GU6. | Harness: a corpus of generated shaders and of the shaders of the GLES 2 conformance suite's shader groups, with the count of instructions reached. Seam: the pass rate of those dEQP groups in the guest, recorded as the baseline with each failure named. | L | GZ6 | GZ7, GZ9 |
| GZ9 | asahi GPU: varyings, depth, stencil, blending and multisampling | GP-c slice 4 less sampling, GF15, GH3 to GH5, the depth and stencil state and buffers, the scissor and depth bias arrays. GR3 measured. | Harness for `iter`, `ldcf`, `ld_tile`, `sample_mask` and `zs_emit`. Seam: a guest program draws overlapping blended, depth-tested triangles with smooth colours, and the read-back matches a reference within the tolerance of GX5. | M | GZ7, GZ8 | GZ10 |
| GZ10 | asahi GPU: textures | GP-b step 5, `smpf` and `smpi` with their modes, the conversion of the layouts of GF16, the compressed form of GD6, the changed-page tracking of GU2, GH6. | A test per layout against a conversion written twice (forward and back). Harness for the sampling modes. Seam: a guest program draws a textured, mipmapped quad and a cube, and a texture that the guest changes shows the change in the next frame (GR5). | L | GZ7, GZ8 | GZ9 |
| GZ11 | asahi GS1: the known picture on the screen | GP-d now. A GLES 2 program of ours in the P7 initramfs renders a fixed scene with Mesa's `asahi` and copies it to the framebuffer device of N23. The `ci::hv-gate` recipe, on the software Vulkan. The same on the pinned Fedora image with a compositor, by hand on a host GPU under C2. GU3. | Seam: the screenshot of the native frame protocol matches the reference picture, which the same program renders on the host's software Vulkan, within the tolerance. The manual checklist with a desktop screenshot. | S | GZ9, GZ10, Z17 | GZ12 |
| GZ12 | vmlab: a `gpu {}` on an Apple M1 machine | The vmlab side: declare, validate, the host pick of GF18 into the description, the refusals, the `asahi` profile, the manual and the PRD. | An e2e scenario: a lab with the machine and a `gpu {}` reaches agent ready, and `vmlab exec` of the proof program gives the picture in `vmlab screenshot`. | M | GZ11, Z15 | none |

GZ1 can start today. GZ6's harness half can start today as well, because it
needs only Mesa's compiler and a software Vulkan. GZ2 waits for Z23, which
gives the 13.5 string and the fork kernel.

**The size.** GZ1, GZ4 and GZ11 are S. GZ2, GZ3, GZ5, GZ6, GZ9 and GZ12 are
M. GZ7, GZ8 and GZ10 are L. That is 36 units (*est.*). By part: GP-a 6,
GP-b about 10, GP-c about 13, GP-d 1, the host renderer and its spike 3.5,
the vmlab side 2.5. GZ7, GZ8 and GZ10 are the first to split.

**After GS1, named and not carded.** Each needs its own decision.

- Compute: the CDM stream, compute kernels with atomics, local memory and
  image writes, and with them Mesa's geometry shaders, tessellation and
  transform feedback (GF13). Two L. It is what GLES 3.1 and the Vulkan
  driver of Mesa need.
- The Vulkan driver of Mesa (`src/asahi/vulkan`): sparse images and what
  else it emits that the GL driver does not. L, after compute.
- The DCP path of GP-d. M, after Z26.
- Snapshots with a GPU (GQ3). M.
- Speed: a pipeline cache on disk, layout conversion on the host GPU. M,
  after GU3.

With these, the GPU is about 60 units (*est.*), as much as the rest of the
phase to the end of G3 (45 units to the end of G2 and 15.5 for N25).

## Questions for the operator

Each has a recommendation. The design follows it until the operator answers.

- **GQ1. Is the GL driver enough for GS1's proof?** The Gallium `asahi`
  driver needs only render jobs for GLES 2. The Vulkan driver and GLES 3.1
  need compute. Recommended: yes. Compute is the first stage after GS1.
- **GQ2. Is a software Vulkan the gate, and a host GPU the manual check?**
  CI has no GPU that a test may take (C2 gives rules for helios by hand).
  Recommended: yes. Every seam test runs on the software Vulkan in
  `ci::hv-gate`, and GZ11's checklist runs on `renderD129` or `renderD130`.
  Helios has only `renderD129` and no software Vulkan yet (GZ1-REPORT.md,
  F1 and F2).
- **GQ3. Snapshots of a machine with this GPU.** HV D9 refuses a snapshot
  of a VM with a GPU. GD7 makes the model's state small, so an online
  snapshot between jobs is possible. Recommended: refuse as HV D9 in GS1,
  and decide after GZ11.
- **GQ4. The version.** GD2 follows U5. If the operator wants 12.3 for the
  GPU, the DCP must change with it, because m1n1 derives both from one
  string. Recommended: 13.5.

## How to read again

```sh
# Each into an empty directory. Nothing of them is committed.
git clone --filter=blob:none --sparse --depth 1 --branch asahi-7.3.4-2 \
  https://github.com/AsahiLinux/linux.git linux          # 201be96d
git -C linux sparse-checkout set drivers/gpu/drm/asahi include/uapi/drm \
  arch/arm64/boot/dts/apple
git clone --filter=blob:none --sparse --depth 1 --branch mesa-26.3.1 \
  https://gitlab.freedesktop.org/mesa/mesa.git mesa      # fec8830e
git -C mesa sparse-checkout set src/asahi src/gallium/drivers/asahi docs/drivers
curl -sfLO https://raw.githubusercontent.com/AsahiLinux/m1n1/v1.9.9/src/kboot_gpu.c

# GW1: the size, and GF1: the versions
cd linux/drivers/gpu/drm/asahi
wc -l *.rs fw/*.rs hw/*.rs queue/*.rs vm/*.rs | tail -1   # 20580
grep -n 'GpuManagerG1' driver.rs
grep -rho 'DeviceControlMsg::ver::[A-Za-z]*' . | sort | uniq -c
# GF3, GF6, GF8, GF9
grep -n 'const .*: usize = 0x' regs.rs
grep -n 'const EP_\|const MSG_\|const DOORBELL_' gpu.rs
grep -n -A8 'enum CommandType' fw/workqueue.rs
grep -n -A12 'enum OpCode' fw/microseq.rs
# GF2
grep -n '"/arm-io/sgx"\|adt_getprop(adt, sgx\|dt_set_region\|dt_set_resvmem' kboot_gpu.c
# GF11, GF12
grep -c '<struct ' mesa/src/asahi/genxml/cmdbuf.xml      # 84
grep -c '<ins ' mesa/src/asahi/isa/AGX2.xml              # 136
# GW2: the sizes
for d in compiler vulkan lib isa libagx genxml layout; do
  find mesa/src/asahi/$d -name '*.[ch]' -o -name '*.py' -o -name '*.xml' \
    -o -name '*.cl' -o -name '*.cpp' | xargs cat | wc -l
done
```
