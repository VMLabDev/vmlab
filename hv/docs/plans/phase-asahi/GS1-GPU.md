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

The section "GS2: the compute stage" near the end is a later addition (card
#1766, 2026-12-08). It continues every list of codes and says so at its
start.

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
- **The compute stage is designed in "GS2: the compute stage"** (added
  2026-12-08): 8 more cards (GZ13 to GZ20), 20.5 units (*est.*).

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
  driver of Mesa need. Designed and sized again in "GS2: the compute
  stage": 20.5 units in GZ13 to GZ20.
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

## GS2: the compute stage

This section is the design addition of card #1766 (operator decision MD14,
thread 2, posts 400 and 401). It designs the stage that "After GS1" named
first: the CDM stream, compute kernels with atomics, local memory and image
writes, and with them what Mesa needs for geometry shaders, tessellation and
transform feedback. It is a design: it adds no feature code and creates no
card. The rules of GS1 hold (C1, C2, D3). The codes continue those of this
document: `GW6`, `GF20` to `GF31`, `GD9` to `GD16`, `GP-e` to `GP-h`, `GH7`
to `GH11`, `GX10` to `GX14`, `GR10` to `GR16`, `GU7` to `GU13`, `GZ13` to
`GZ20`, `GQ5` to `GQ7`. The marks *measured*, *from memory* and *est.* mean
what they mean above. *Measured* here is counted in the sandbox of card
#1766 on 2026-12-08, at the same two pins as GW1 and GW2. GZ11 runs at the
same time, and nothing here waits for it.

### Summary of the stage

- **Transform feedback already needs compute, and it is GLES 3.0.** Mesa
  layers transform feedback on a geometry shader, and runs a geometry shader
  as a chain of compute kernels (GF27, GF28). So the stage is not only for
  GLES 3.1.
- **Geometry shaders, tessellation and transform feedback need no model of
  their own.** They are kernels that Mesa writes into the CDM stream of a
  render batch, followed by an indirect indexed draw in the VDM stream (GF27
  to GF29). The model runs the kernels as any kernel, and learns the indirect
  draw (GD15). Mesa never emits the GPU's own tessellation words (GF29).
- **Three things are new and were not in the "two L" of GS1.** The kernels
  of Mesa use subgroup instructions on a subgroup of exactly 32 threads,
  which no host promises (GF24, GD13). A kernel can write the memory of a
  texture by address, which GD4's copies do not see (GF25, GD14). And the
  tests of `ci::check` run on our own SPIR-V executor, which has to learn
  threads, barriers and shared memory (GR14).
- **Today a compute job completes and does nothing.** The firmware
  interface runs the job and its stamp (GZ3), and the Vulkan renderer returns
  without work for every pipe but the fragment one (GF31). A guest that
  captures transform feedback today gets a completed job and no data, with
  no error. GD8 asks for an error. GZ14 closes this first.
- **8 cards** (GZ13 to GZ20), 20.5 units (*est.*), against the 12 that
  "After GS1" named. GQ7 asks about the size.

### Sources of the stage

GW1 to GW5 at their pins, of which these files were read again for the
stage. Of GW1: `fw/compute.rs` (120 lines), `queue/compute.rs` (374 lines)
and the compute command of `include/uapi/drm/asahi_drm.h`. Of GW2:
`genxml/cmdbuf.xml`, `isa/AGX2.xml`, `libagx/`, `lib/agx_usc.h`,
`compiler/agx_compile.c`, `compiler/agx_nir_lower_texture.c`, and of the
Gallium driver `agx_state.c`, `agx_batch.c` and `agx_pipe.c`. One source is
new:

- **GW6. Mesa's `src/poly`** at the tag of GW2: the library that lowers
  geometry shaders and tessellation to compute kernels and that Mesa's
  `asahi` driver uses. 5,667 lines in 17 files (*measured*). MIT, except the
  tessellator `cl/tessellator.h` (1,609 lines), which carries Microsoft's
  copyright under the MIT terms. Read for facts under D3. Nothing is copied.
  GF13 names `libagx/` for this code: at the pin most of it is in
  `src/poly`, and `libagx/` holds the kernels that call it.

Of this repo, at `86b6b3b1`: the reports GZ1 to GZ10 of this directory, and
the code of GZ3 to GZ8 in `hv/crates/vmlab-hv-devices/src/apple/agx/`
(`queue.rs`, `vdm.rs`, `cmdbuf_table.rs`, `vulkan.rs`) and
`hv/crates/vmlab-hv-agx/` (`isa.rs`, `translate/`, `exec.rs`).

### What was read: the facts of the stage

- **GF20. The compute job.** The UAPI's `drm_asahi_cmd_compute` carries the
  start and the end of the CDM control stream, the sampler heap and its
  count, a helper program and two timestamps. The kernel copies them into
  the job's parameters with five pointers into a preemption buffer
  (`queue/compute.rs`, `fw/compute.rs`). It does not read the stream. A
  compute command runs on its own subqueue, and a command's header says how
  many earlier commands of each subqueue it waits for. Mesa's GL driver submits the compute command of
  a batch in front of its render command in one call, and the render command
  waits for it (`agx_batch.c`, `agx_batch_submit`).
- **GF21. The CDM stream** has ten structures (*measured*, in
  `cmdbuf.xml`) and five block types: launch, stream link, stream
  terminate, barrier and stream return. A launch is two words (the counts of
  uniform, texture, sampler and preshader registers, a mode, and the address
  of the kernel's USC word list) and then its sizes by mode. `Direct`: a
  global size and a local size, three words each. `Indirect global`: the
  address of three words of global size, and a local size. `Indirect
  local`: the address of six words, the global and the local size. The
  global size is counted in threads, not in groups: the driver writes
  `(groups - 1) * local + last block` for each axis (`agx_launch_grid`).
  Mesa writes a barrier after every launch (`agx_launch_internal`) and, in
  the GL driver, no stream link: it ends the batch when the stream is full.
- **GF22. A kernel's memory is declared in its word list.** The `USC
  Shared` word has a layout, a flag "uses shared memory" and the bytes for
  each thread group in units of 256, where 0 means 65,536
  (`lib/agx_usc.h`, `agx_usc_shared`). A compute kernel uses the layout
  "vertex/compute" with the kernel's local memory size.
- **GF23. A thread knows its place from special registers.**
  `AGX2.xml` names 34 (*measured*): the thread group's position in the
  grid, the threads of a group, the thread's position and index in its
  group, its index in its subgroup, the subgroup's index, the two counts of
  active threads, the core and the VM slot among them. The subgroup has 32
  threads: the Gallium driver states `subgroup_sizes = 32` (`agx_pipe.c`)
  and the Vulkan driver `subgroupSize = 32`.
- **GF24. The instructions that only compute needs.** Memory: `atomic` on
  global memory with eleven operations (add, sub, exchange, compare and
  exchange, the four minima and maxima, and, or, xor), `lload` and `lstore`
  on local memory with a format and a mask, and `latomic` on local memory.
  Neither atomic has a format modifier, so both work on 32 bits (read from
  the description, GZ15 checks). Order: `barrier`, which Mesa names the
  thread group barrier, and twelve named instructions of the group "memory
  barrier" (*measured*), one of them `flush_memory_to_texture`. For a
  memory barrier whose scope is wider than the work group, Mesa writes six
  of them in a fixed order after the first, two of which it names unknown
  (`agx_compile.c`, the case of `nir_intrinsic_barrier`). Subgroups:
  `ballot`, `icmp_ballot` and `fcmp_ballot`, `shuffle` with four modes, and
  the group `quad` and `simd` of subgroup arithmetic with twelve operations
  and a prefix modifier.
- **GF25. Images in a kernel.** A store is `imgw`, through a write
  descriptor in the texture heap. A load is `smpi`. An image atomic is not
  an image instruction: Mesa lowers it to an `atomic` on the address of the
  texel, which a function of `libagx/texture.cl` computes from the layout
  (`agx_nir_lower_texture.c`, `image_texel_address`). So a kernel reads and
  writes the bytes of an image in guest memory, in the GPU's layout. After
  each image atomic Mesa writes barriers and `flush_memory_to_texture`, so
  that a later load of the image in the same kernel sees the atomic
  (`agx_compile.c`, `nir_intrinsic_fence_mem_to_tex_agx`).
- **GF26. Mesa has kernels of its own.** `libagx/` holds 29 (*measured*,
  the `KERNEL` marks of its nine files), compiled when Mesa is built and
  launched with their arguments uploaded as data (`agx_launch_precomp`):
  queries and counters (9), copies and fills (4), the decompression and the
  fast clear of a compressed image (2), indirect draws (3), geometry set-up,
  restart unrolling and the two prefix sums (6), tessellation (4), and the
  helper of GX6. The prefix sums run a group of 1,024 threads and use
  subgroup scans, a broadcast from thread 31, local memory and thread group
  barriers inside a loop (`poly/geometry.h`,
  `poly_work_group_scan_inclusive_add`).
- **GF27. A geometry shader is a chain of launches** in the CDM stream of
  a render batch (`agx_launch_gs_prerast`). In order: for an indirect draw
  a set-up kernel of one thread that writes the grids. The vertex shader as
  a kernel on a grid of vertices by instances with groups of 64, which
  stores its outputs into a buffer. With transform feedback or a query, a
  count kernel. Where the shader needs it, the prefix sum over the counts.
  With transform feedback or a query, the "pre-GS" kernel of one thread,
  which writes the indirect draw and the transform feedback offsets. Then
  the geometry kernel on a grid of primitives by instances, which writes an
  index buffer and the transform feedback data. Memory for it comes from a
  heap in guest memory, by an atomic add on its fill level
  (`poly_heap_alloc_offs`). The picture is then drawn by a vertex shader
  that Mesa makes from the geometry shader, as an indirect indexed draw with
  primitive restart from that heap.
- **GF28. Transform feedback is a geometry shader.** Without one in the
  program, the driver adds a pass-through geometry shader when transform
  feedback is on. It does the same for primitives with adjacency, for
  triangle fans with flat shading of the first vertex, for a primitives
  query on an indirect or tessellated draw, and for edge flags
  (`agx_needs_passthrough_gs`).
- **GF29. Tessellation is a chain too** (`agx_draw_patches`): the vertex
  shader as a kernel, the tessellation control shader as a kernel with one
  group for each patch, the tessellator in a counting mode, a prefix sum,
  the tessellator again with the counts, and then the tessellation
  evaluation shader as the vertex shader of an indirect indexed draw with
  32-bit indices from the heap. The VDM stream has words for a tessellator
  in the GPU (`VDM Tessellate`, `VDM State Tessellation`). In Mesa only the
  decoder names them (*measured*: no other file packs them).
- **GF30. Which API level needs what.** Transform feedback is in GLES 3.0.
  Compute shaders, storage buffers, image load and store, atomic counters
  and indirect draws are in GLES 3.1. Geometry shaders and tessellation are
  in GLES 3.2. The Gallium driver states GLSL 4.60 (`agx_pipe.c`). That it
  offers OpenGL 4.6 and GLES 3.2 is *from memory*.
- **GF31. What exists in this repo.** GZ3 runs `RunCompute` and its
  microsequence, and hands the job with the address of its CDM stream to the
  renderer. The Vulkan renderer returns without work for a job that is not a
  fragment job (`vulkan.rs`, `draw`). The ten CDM structures are in the
  table of GZ7 with a test each, and no walk reads them. The VDM walk
  refuses an indirect draw and the tessellation words by name
  (`GZ7-REPORT.md`). The translator runs `imgwblk` and refuses a call and the
  stack (`GZ8-REPORT.md`, F3). Its decoder's own test names `shuffle` as an
  instruction outside the table. GZ4's guest program submits a compute job
  through the UAPI. The tests of `ci::check` run translated shaders on an
  executor of ours (`exec.rs`), because helios has no software Vulkan
  (`GZ5-REPORT.md`, F3).

### The decisions of the stage

- **GD9. A compute job runs when it starts, launch by launch.** The model
  walks the CDM stream at the start operation of the job. Each launch is one
  host dispatch, and the barrier after it is the end of that dispatch: the
  next launch sees its memory. The job's stamp is written when the host has
  finished the last dispatch, because the guest CPU reads results (a query,
  a mapped buffer) and the render job reads the indirect draw. GD3 stays as
  it is: the render job of the batch starts after the compute job by the
  driver's own barrier (GF20).
- **GD10. One thread is one host invocation.** The host's local size is the
  kernel's. The host's group count is the global size divided by the local
  size and rounded up, and a thread past the global size does nothing
  (GF21). The words of an indirect launch are read from guest memory by the
  walk, after the dispatches before it have finished. The host's own
  indirect dispatch is not used, because the local size of `Indirect local`
  is part of a host pipeline. The special registers of GF23 are computed
  from the host's invocation numbers.
- **GD11. Local memory is the host's work group memory**, of the size that
  `USC Shared` names. `lload` and `lstore` access it in 8, 16 or 32 bits,
  so it is declared with the explicit layout of GH9, where two threads may
  write neighbouring bytes of one word. Without GH9 a kernel that uses one
  width gets an array of that width, and a kernel that mixes widths is
  refused by name.
- **GD12. Atomics map one to one.** The eleven operations of GF24 are the
  eleven atomic instructions of SPIR-V on a 32-bit integer, for `atomic`
  through the address table of GD4 and for `latomic` on the memory of GD11.
- **GD13. The subgroup is emulated, not borrowed.** The subgroup
  instructions of GF24 mean a group of exactly 32 threads in the order of
  the thread index. A host's subgroup has its own size and order, so the
  host's subgroup instructions are not used. The translator gives each
  kernel that has such an instruction a hidden array in work group memory.
  At the instruction every thread writes its operand and whether it is
  active into its slot, all threads pass a barrier, and each thread computes
  the result from the 32 slots of its subgroup. The host needs every thread
  of the group at that barrier. GZ8's form allows it: every run of
  instructions is a selection on "the counter is zero", so the translator
  ends the selection before the exchange and opens it again after. A loop
  that holds an exchange or a thread group barrier runs while any thread of
  the group is active, which is one more exchange. The other way was
  weighed: one host invocation for a subgroup, with 32 register files run
  side by side. It is exact without barriers and is a second code generator
  with no parallelism inside a subgroup. It is the fallback if GU9 says no.
- **GD14. A written image has two copies, and the model reconciles them
  at the end of the job.** GD4 keeps an image as a host copy. In a kernel,
  `imgw` writes the host copy, through a storage binding that the same
  kernel's loads of that image also use. At the end of the job the model
  writes every image that a launch could write back to guest memory in its
  layout, as GD6 does for attachments: the set is known from the write
  descriptors of the launches whose kernels hold `imgw`. The other
  direction is GF25: a `store` or an `atomic` can change the bytes of a
  texture, and the write log of GU2 sees only the guest CPU. So after a job
  whose kernels hold a `store` or an `atomic`, every host copy of that
  context is checked by a hash of its pages at its next use, and converted
  again when the hash differs. GZ1 measured that hash at 2 ms for 64 MiB.
  One case does not wait for the end of the job: a kernel that holds
  `flush_memory_to_texture` writes an image by address and loads it again
  (GF25). In such a kernel the images that the launch can write are not
  copies: the translator loads and stores their texels by address in guest
  memory, with the layout arithmetic of GF16 in the shader. GLSL allows an
  image atomic only on a 32-bit integer of one channel (*from memory*), so
  the texel is one word.
- **GD15. Geometry shaders, tessellation and transform feedback are not
  modelled.** They are the kernels of GF26 to GF29, and they run as kernels.
  What the model adds for them is small: the indirect form of the VDM index
  list, read from guest memory when the fragment job walks the stream, which
  by GD9 is after the kernels wrote it. And 32-bit indices with restart from
  the heap, which is guest memory like any other. The tessellation words of
  the VDM stream stay refused (GX10).
- **GD16. The oracle of GD5, for kernels.** A compute shader goes two
  ways as before: as SPIR-V straight to the host, and through Mesa's
  compiler and our translator, and the memory that both leave is compared.
  For the kernels of GF26 there is no first way, so each gets a reference of
  ours on the host CPU, written from what the kernel is for (a prefix sum is
  a prefix sum). The tessellator is the exception: its reference is the
  picture of the same GLES program on the host's software GL, at the seam,
  within the tolerance of GX5.

### The four parts of the stage

#### GP-e. The CDM stream and the compute job (size M, *est.* 1,500 lines)

This is step 6 of GP-b. The walk of GF21 with the limits of GR8: launch,
barrier, link with and without return, return and terminate, the three
modes, and the word list of a kernel as GP-b reads it for a shader. A
dispatch per launch (GD9, GD10), a pipeline per translated kernel and local
size, cached (GD7). The job fails by name on what the walk or the
translator refuses (GD8), in place of today's silent return (GF31). A fuzz
target for the walk.

Mark: E for the launches that the proof programs and Mesa's chains write. D
for stream links and returns, which the GL driver does not write, until a
test stream reaches them.

#### GP-f. Kernels: the compute half of the translator (size L and M, *est.* 5,000 lines)

This is the compute half of GP-c's slice 5, and one slice that GP-c did not
name.

1. **The kernel as a program**: the entry of a compute shader, the special
   registers (GD10), the guard of the global size, uniforms and the
   pre-shader as for a draw.
2. **Memory**: `atomic` (GD12), local memory and `latomic` (GD11), the
   thread group barrier as the host's control barrier, and the memory and
   image barriers as nothing (GX13).
3. **Subgroups** (GD13): the ballots, `shuffle`, and `quad` and `simd`
   arithmetic with and without prefix, and the registers of active threads.
4. **Calls and the stack**, if the corpus of GU8 reaches them. GZ8 found no
   call in a GL shader. A kernel of `libagx` is compiled by the same
   compiler, which writes no call (`GZ8-REPORT.md`).
5. **The executor** (`exec.rs`): many invocations of one module, work group
   memory, atomics, and a barrier as a point where every thread of a group
   stops and goes on (GR14).

Mark: E by instruction, as in GP-c, with the test that reaches each.

#### GP-g. Images in kernels (size M, *est.* 2,000 lines)

`imgw` for the dimensions and formats that the corpus reaches, the storage
binding, the write-back of written images in the layouts of GF16 with the
conversions that GZ10 wrote in both directions, the hash check of GD14, and
the access by address in a kernel with `flush_memory_to_texture`.
A format that the host cannot bind as a storage image (GH10) is written by
address instead: the translator computes the texel's place as GF25 does and
stores into guest memory, and GD14's check converts the copy again.

Mark: E for the formats and layouts of the proof programs and the dEQP
groups of GZ16. D for the rest of the format table.

#### GP-h. Mesa's emulated stages (size 2 M, *est.* 2,000 lines)

1. The indirect index list of the VDM stream, and what else of GZ7's
   refusals the chains reach.
2. Transform feedback: the chain of GF27 with the pass-through shader of
   GF28, and the query kernels that copy its counters.
3. Geometry shaders and tessellation: the chains of GF27 and GF29 with the
   shaders of a program. No model code is expected here beyond what the
   chains show to be missing. The size is for the tests and for what they
   find.

Mark: E by chain, for the kernels that the seam programs make Mesa write.

### Host Vulkan: what the stage needs

- **GH7.** A work group of 1,024 invocations on one axis and 65,536 bytes
  of work group memory plus the array of GD13. The Vulkan minimum is 128
  invocations and 16,384 bytes (*from memory*).
- **GH8.** Atomic instructions on a pointer made from a device address, and
  on work group memory, both 32 bits (*from memory*: core SPIR-V).
- **GH9.** `VK_KHR_workgroup_memory_explicit_layout` with its 8-bit and
  16-bit access (GD11).
- **GH10.** Storage images: which of the formats of GP-g the host binds as
  a storage image, and reads and writes without a format in the shader.
  GZ6 found that Vulkan does not promise BGRA8.
- **GH11.** A control barrier inside a loop, in a group of 1,024, as GD13
  uses it. Lavapipe runs a barrier by suspending the thread (*from memory*).

GZ13 measured all five on helios's RADV under C2 and on lavapipe
(`GZ13-REPORT.md`). GH8, GH9 and GH11 hold on both. GH7 holds on RADV, and
lavapipe states 32,768 bytes of work group memory. GH10 is a table in the
report. GD11 and GD13 are confirmed there, GD11 with a rule for a kernel
over the host's limit. One fact is new: memory that a kernel reaches by a
device address must be decorated `Coherent`, or RADV shows a thread old
values after a barrier (F1 of the report).

### Where the offload stops, for the stage

- **GX10. The GPU's own tessellator.** The words of GF29 that Mesa never
  writes. Refused by name (GD8).
- **GX11. The helper program and the preemption buffers of a compute job**
  (GF20). The helper is never started (GX6) and the buffers are never
  written (GX2).
- **GX12. The order of threads.** Which thread wins a race, and the order
  in which atomics of different threads land, are the host driver's. A
  kernel with a data race gives a result that no test may expect.
- **GX13. Barriers that order the GPU's caches.** The twelve instructions
  of GF24 become no host code, because a dispatch has ended before the next
  begins (GD9) and a kernel reads an image that it writes through the
  binding or the address it writes (GD14). `flush_memory_to_texture` is
  read by the translator as the mark of GD14 and emits nothing. This
  changes GX6 in one point: the two barriers that Mesa names unknown are
  accepted in the one sequence in which Mesa writes them, and refused
  anywhere else.
- **GX14. What only the Vulkan driver of Mesa writes.** Stream links in
  the CDM stream as a rule, draws that a kernel writes as VDM words
  (`libagx/draws.cl`, `libagx_draw_robust_index`), sparse images. They
  belong to the stage "The Vulkan driver of Mesa" of "After GS1", which
  stays uncarded. OpenCL in the guest is not a target of any stage.

### Risks of the stage

- **GR10. The emulated subgroup hangs or lies.** If one thread of a group
  does not reach the barrier of an exchange, the host waits for ever or
  reads a stale slot. The translator must prove that it hoisted every
  exchange out of every selection and made every loop around one run for
  the whole group. A kernel where it cannot is refused by name, not run.
- **GR11. A stale copy, in either direction** (GD14). A missed write-back
  is a guest that reads old bytes. A missed hash check is a draw with an old
  texture. Both show in a test of exact bytes and may not show to a human
  (GR5 again).
- **GR12. A kernel that does not end.** A guest can submit a kernel with a
  loop that never ends on a grid of any size. A host dispatch cannot be
  taken back. The model answers the guest with `Timeout` (GZ4), but the
  host queue stays busy until the host driver gives the device up, and then
  every cache is made again (GD7). On a shared host GPU that is a fault for
  the other users of it (GR9). Fragment shaders have loops since GZ8, so the
  risk is not new, but a grid makes it larger. The gate runs on the software
  Vulkan, and the manual check on a host GPU runs our own programs only.
- **GR13. Speed.** A draw with transform feedback is five launches and a
  wait of the host before the indirect draw is read. A prefix sum is a
  group of 1,024 threads at barriers, which a software Vulkan runs slowly.
  GZ18 measures a draw and GZ20 a frame (GU12).
- **GR14. The executor grows.** `exec.rs` has to run a group of threads
  to a barrier and on. If that makes it a second implementation of the
  host's compute model that is larger than what it tests, `ci::check` keeps
  the structural checks (the module validates, the instructions are
  counted), and the results run on lavapipe on the CI runner and in the
  container of `measure/gz5/run.sh`. GZ14 decides with a size in hand.
  **Decided in GZ14b (`GZ14b-REPORT.md`): the executor grows.** A grid of
  invocations without barriers took `exec.rs` from 1,313 to 1,574 lines, and
  the barrier, work group memory and atomics of GZ15 are about 550 more
  (*est.*), about 2,100 lines against the 5,000 (*est.*) of GP-f that they
  check. `ci::check` keeps running kernel results on the executor, and
  lavapipe stays at the seam and in `measure/`. The fallback above applies
  when `exec.rs` passes 2,500 lines or a harness takes more than 60 s in
  the debug build of the merge bar.
- **GR15. The pin moves under the kernels.** The kernels of GF26 are part
  of the Mesa that the guest runs (26.2.7 in the pinned Fedora image, GU4),
  and the harness builds Mesa at the pin of GW2 (26.3.1). A chain can differ
  between the two. The harness proves the pin, the seam proves the image,
  and a difference is found only by the seam (GU13).
- **GR16. 20.5 units is an estimate on three unknowns** (GU7, GU9, GU8).
  If GD13 falls back to its other way, GZ17 is L and not M. If the access
  by address of GD14 needs more layouts than the linear and the GPU-tiled
  one of a 2D image, GZ16 is L and not M.

### Unknowns of the stage, and the card that settles each

- **GU7.** GH7 to GH11 on RADV and on lavapipe. GZ13.
- **GU8.** Which instructions, special registers, atomic operations and
  image formats Mesa writes for the compute groups of dEQP and for its own
  29 kernels. The harness counts them, as for GU6. GZ15 and GZ17.
- **GU9.** Whether the exchange of GD13 is correct and fast enough on both
  host drivers: a prefix sum over 1,024 threads written by hand in that
  form, against the sum on the CPU. GZ13.
- **GU10.** Whether Mesa's compiler writes a call or the stack in any
  kernel. GZ15 reads the corpus.
- **GU11.** The cost of GD14's hash check in a program that writes buffers
  in every frame, and whether the uniform words of a launch bound the pages
  that a kernel can write. GZ16.
- **GU12.** The time of a draw with transform feedback, of a tessellated
  frame and of the proof scene, by part. GZ18 and GZ20.
- **GU13.** Whether the chains of the image's Mesa (26.2.7) are those of
  the pin (GR15). GZ18's seam on the P7 initramfs uses the pin, and GZ20's
  manual run uses the image.

### Stages and cards of the stage

GS2 has four steps. Each ends in a guest that computes more (D7).

- **GS2.1 A kernel runs.** A compute shader in the guest fills a buffer,
  and the guest reads the values back.
- **GS2.2 Kernels with shared state.** Atomics, local memory, barriers,
  image writes, and Mesa's own kernels.
- **GS2.3 Mesa's emulated stages.** Transform feedback, then geometry
  shaders and tessellation.
- **GS2.4 The proof.** A scene that uses them, in the gate.

The rules of the GZ table hold: every card ends with `just ci::check` at
exit 0, lists its sources, keeps D1 to D3 and C1, and marks each part E or
D. A card that touches a host GPU carries the lines of GR9. "Seam", "P3"
and "Harness" mean what they mean above, with GD16 for the harness.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ13 | asahi GPU: the host compute facts, a measured spike | GU7 and GU9: a test program of ours on helios's RADV under C2 and on the CI's software Vulkan. The limits of GH7, atomics of GH8, the layout of GH9, the storage formats of GH10, and a prefix sum of 1,024 threads in the form of GD13 with its barrier in a loop (GH11). No feature code. | A report beside this document with each answer, the driver versions and the commands, and GD11 and GD13 confirmed or changed. | S | none | GZ14 |
| GZ14 | asahi GPU: the CDM stream and a kernel that stores | GP-e, and GP-f steps 1 and 5 for a kernel without barriers: the walk with its fuzz target, a dispatch for each launch, the three modes, the special registers, the guard of the global size, completion after the host has finished. The refusal by name in place of the silent return (GF31). The harness of GD16 with compute shaders compiled by Mesa. GR14 decided. | A test per mode of the walk. Harness: generated kernels that write a function of their thread's place into a buffer. Seam: a GLES 3.1 program in the guest dispatches a compute shader that fills a storage buffer, directly and indirectly, and reads the values back. | M | GZ7, GZ8 | GZ13 |
| GZ15 | asahi GPU: atomics, local memory and barriers | GP-f steps 2 and 4: `atomic`, `lload`, `lstore`, `latomic`, `USC Shared`, the thread group barrier, the barriers of GX13, and the executor's barrier. GU8 for the compute groups, GU10. | Harness: a kernel for each atomic operation and each width of local memory, and the kernels of the dEQP GLES 3.1 compute groups, with the count of instructions reached. Seam: the pass rate of those groups in the guest, recorded as the baseline with each failure named. | L | GZ13, GZ14 | GZ16 |
| GZ16 | asahi GPU: image writes and images in kernels | GP-g: `imgw`, the storage binding, the write-back in the layouts of GF16, the hash check of GD14, the access by address for a kernel with an image atomic and for a format without GH10. GU11. | A test per layout for the write-back against GZ10's conversion. Harness for `imgw` by dimension and format. Seam: a guest compute shader writes an image, the next frame draws it as a texture, and the read-back matches. A kernel changes a texture by an image atomic, and the next draw shows it (GR11). The baseline of the dEQP image load and store group. | M | GZ10, GZ14 | GZ15 |
| GZ17 | asahi GPU: subgroup instructions and Mesa's own kernels | GP-f step 3 (GD13), and the 29 kernels of GF26 through the harness, each against a reference of ours (GD16). GU8 for the kernels. | Harness: each ballot, shuffle mode and subgroup operation on generated inputs with threads masked off. Each kernel of GF26 but the tessellator and the helper against its reference, the prefix sums at 1,024 threads. A kernel that GR10 refuses is named. | M | GZ13, GZ15 | GZ16 |
| GZ18 | asahi GPU: indirect draws and transform feedback | GP-h steps 1 and 2 (GD15): the indirect index list, 32-bit indices with restart, the chain of GF27 with the pass-through shader, the counter kernels. GU12 for a draw. | A test for the indirect index list. Seam: a GLES 3.0 program in the guest captures the transform feedback of a triangle, and the buffer and the primitives-written query read back are exact. The picture of the same draw matches. The baseline of the dEQP GLES 3 transform feedback group. | M | GZ9, GZ17 | GZ19 |
| GZ19 | asahi GPU: geometry shaders and tessellation | GP-h step 3: the chains of GF27 and GF29 with a program's own shaders, and what they show to be missing. | Seam: a guest program draws points that a geometry shader turns into quads, and a patch tessellated at fixed levels, and each read-back matches the picture of the same program on the host's software GL within the tolerance of GX5. The baselines of the dEQP geometry and tessellation groups. | M | GZ18 | GZ16 |
| GZ20 | asahi GS2: compute in the proof and the gate | A scene of ours in the P7 initramfs that uses a compute shader, transform feedback and tessellation, in `ci::hv-gate` on the software Vulkan. The same on the pinned Fedora image by hand on a host GPU under C2 (GU13). The e2e scenario of GZ12 gains the scene. The manual and the PRD say what a `gpu {}` of an Apple M1 machine runs. GU12. | Seam: the screenshot of the native frame protocol matches the reference picture within the tolerance. The manual checklist. | S | GZ11, GZ12, GZ16, GZ19 | none |

GZ13 can start today. GZ14 needs GZ7 and GZ8, which are built. The order
after that is GZ15, then GZ16 and GZ17 side by side, then GZ18, GZ19 and
GZ20.

**The size.** GZ13 and GZ20 are S. GZ14, GZ16, GZ17, GZ18 and GZ19 are M.
GZ15 is L. That is 20.5 units (*est.*). By part: GP-e and the first kernel
2.5, GP-f 8.5, GP-g 2.5, GP-h 5, the spike and the proof 2. "After GS1"
named two L, 12 units, for the same words. The 8.5 more are the three things
of the summary and the cards that the 12 did not count: the spike, the
subgroup emulation, the executor, the two copies of an image, and the proof
in the gate. With GS2 the GPU is about 68 units (*est.*), not 60. GZ15 is
the first to split, into atomics and local memory.

**After GS2**, as before: the Vulkan driver of Mesa (GX14), the DCP path,
snapshots, speed. None is carded here.

### Questions of the stage for the operator

Each has a recommendation. The design follows it until the operator answers.

- **GQ5. Does the stage end at Mesa's GL driver?** The Gallium driver
  reaches GLES 3.2 with the eight cards. The Vulkan driver of Mesa needs
  more (GX14), and the pinned image has no Mesa Vulkan driver (GU4).
  Recommended: yes. The Vulkan driver stays a stage of its own.
- **GQ6. Where do the compute results of the tests run?** Helios has no
  software Vulkan, so `ci::check` there runs translated shaders on our
  executor and skips the tests that need a device (`GZ5-REPORT.md`, F3).
  GR14 may leave compute results to lavapipe. Then on helios they run only
  in the container, and in `ci::hv-gate` on RADV with C2's lock.
  Recommended: install a software Vulkan on helios (Arch's
  `vulkan-swrast`), which settles GQ2's open half too. Only the operator
  can do that.
- **GQ7. The size.** The stage is 20.5 units, not the 12 that GS1 named.
  It can stop early with a whole result at two points: after GZ17 (compute
  shaders of GLES 3.1 with images, 14.5 units), or after GZ18 (transform
  feedback as well, 17 units). Recommended: card all eight, and look again
  after GZ13, whose answers move GZ15 and GZ17 the most (GR16).

### How to read the stage again

```sh
# In the clones of "How to read again" below, with src/poly added:
git -C mesa sparse-checkout add src/poly
cd mesa/src
find poly -type f | xargs cat | wc -l                       # GW6: 5667
grep -c '<struct name="CDM' asahi/genxml/cmdbuf.xml          # GF21: 10
grep -n -A4 'grid.count\[d\] =' gallium/drivers/asahi/agx_state.c
grep -n -A12 'agx_usc_shared(struct' asahi/lib/agx_usc.h     # GF22
awk '/<enum kind="sr"/,/<\/enum>/' asahi/isa/AGX2.xml | grep -c '<value'  # GF23: 34
grep -n 'subgroup_sizes\|subgroupSize =' gallium/drivers/asahi/agx_pipe.c \
  asahi/vulkan/hk_physical_device.c
grep -n '<ins name="\(atomic\|latomic\|lload\|lstore\|barrier\|shuffle\|imgw\)"' \
  asahi/isa/AGX2.xml                                         # GF24
grep -n -A30 'SCOPE_QUEUE_FAMILY' asahi/compiler/agx_compile.c | head -40
grep -n 'image_texel_address\|lower_image_atomics' \
  asahi/compiler/agx_nir_lower_texture.c                     # GF25
grep -c 'KERNEL(' asahi/libagx/*.cl                          # GF26: 29 in all
grep -n -A30 'poly_work_group_scan_inclusive_add' poly/geometry.h
grep -n 'agx_launch\|libagx_' gallium/drivers/asahi/agx_state.c | \
  sed -n '/agx_launch_gs_prerast/,$p'                        # GF27, GF29
grep -n -A45 '^agx_needs_passthrough_gs' gallium/drivers/asahi/agx_state.c  # GF28
grep -rl 'VDM_TESSELLATE\|VDM_STATE_TESS' .                  # GF29: decode.c
grep -n -B4 -A30 'if (compute) {' gallium/drivers/asahi/agx_batch.c       # GF20
cd ../../linux
grep -n -A30 '^struct drm_asahi_cmd_compute' include/uapi/drm/asahi_drm.h
grep -n 'preempt\|helper' drivers/gpu/drm/asahi/queue/compute.rs
```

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
