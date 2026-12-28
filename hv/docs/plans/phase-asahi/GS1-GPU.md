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
start. The section "GS3: the Vulkan driver of Mesa" after it is the addition
of card #1784 (2026-12-08), and does the same. Its subsection "The step
budget of a draw that loops in every fragment" is the addition of card
#2129 (2026-12-12).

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
- **The Vulkan driver of Mesa is designed in "GS3: the Vulkan driver of
  Mesa"** (added 2026-12-08): 10 more cards (GZ21 to GZ30), 25.5 units
  (*est.*).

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
  else it emits that the GL driver does not. L, after compute. Designed and
  sized again in "GS3: the Vulkan driver of Mesa": 25.5 units in GZ21 to
  GZ30.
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
  The last half of that sentence is not exact, and GF32 corrects it.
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
- **GD25. The memory order of a SIMD group is given by barriers, in a
  kernel of 2 to 32 threads** (GZ17d, #1849, from F8 and P4 of
  `GZ17c-REPORT.md`; the code continues the list of GS3). The 32 threads
  of an AGX SIMD group run each instruction together, so a thread's access
  comes after every access of the group's earlier instructions. Mesa's
  kernels of one SIMD group lean on that and write no barrier:
  `libagx_decompress` loads a tile's metadata in every thread and thread 0
  marks it at the end (`compression.cl`: "Matching the warp size
  eliminates cross-warp barriers"). One thread is one host invocation
  (GD10), and neither a host's work group nor our executor runs the threads
  of a group in step. The translator puts a thread group barrier before an
  access to memory when, since the group's last barrier, the same memory was
  accessed and one of the two writes it. The memories are device memory by
  address (`load`, `store`, `atomic`) and local memory (`lload`, `lstore`,
  `latomic`); an atomic writes. A barrier of the kernel starts both again,
  an exchange of GD13 only local memory (its semantics name work group
  memory alone). A loop's body is entered with what came before and what
  the body accesses, and a loop that holds such a barrier repeats while any
  thread of the group is active, as for an exchange. The barrier is cut out
  of the run of instructions as GD13 cuts an exchange, and the guard of the
  global size becomes a flag (GZ15). The places are a value computed before
  the translation (`translate/order.rs`, ADR-0003), and
  `Interface::order_barriers` counts them.
  - *Why not P4 as written* (a barrier before each `store` and `atomic`):
    it orders a load before a later store, the case of F8, but not a store
    before a later load of another thread, which the SIMD group orders too;
    and it puts a barrier before the first write of a kernel, which has
    nothing to order. *Why not one host invocation for a SIMD group* (the
    fallback of GD13): a second code generator for one kernel's sake.
    *Why not images*: a kernel reaches them through host copies (GD14), and
    no kernel of the corpora reads a texel that another thread of its group
    writes; `decompress` reads and writes each texel in one thread.
  - *Which groups*: a group of one thread has no other thread, and a group
    past 32 threads is several SIMD groups, which Mesa's kernels order with
    their own barriers (`unroll_restart`, `prefix_sum_*` of 1,024 threads
    write them). The probe form of GZ24 writes nothing and takes none.
    *Amended by GZ33g (#2226)*: a group past 32 threads takes the order
    too where its program has an exchange of GD13. Such a kernel reads the
    other threads of its SIMD group and can lean on their order: dEQP's
    `memory_model.write_after_read` at subgroup scope, in groups of 961
    threads, orders a thread and the one at its lane XOR 31 by a barrier
    of subgroup scope, which Mesa writes as nothing ("Nothing to do for
    subgroup barriers", `agx_compile.c`). The host's barrier orders the
    whole group, which is more than needed and costs only time.
  - *What the host promises*: `OpControlBarrier` in work group scope with
    `AcquireRelease | UniformMemory | WorkgroupMemory` (the barrier of
    GZ15) makes every invocation of the group wait and makes the
    `Volatile` accesses by address before it visible to those after it
    (GZ13's F1). That is the whole order a SIMD group gives between two
    instructions. The order of two threads' accesses inside one instruction
    is not given, and the GPU gives none either.
  - *Cost, measured on the corpora* (`cargo test -p vmlab-hv-agx`):
    of the 61 variants of `libagx` that translate, the 31 of 2 to 32
    threads take 268 barriers, from 0 (`fill_uint4`) to 35 (`fast_clear`
    at its widest), the other 30 none; the 48 kernels of
    `tests/corpus/cs.jsonl` take 3 (`atomic_cmpxchg`, `branch`,
    `two_stores`), the 17 of `sg.jsonl` and the image corpus none, and
    the GL compute parts of `deqp31` are translated at 64 threads and take
    none. The libagx harness ran in 41.7 s against 41.2 s before, in
    release on helios. With it `decompress` at one sample computes what
    its reference computes; the multisampled variants wait for GZ16e.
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
  stays uncarded. OpenCL in the guest is not a target of any stage. That
  stage is now "GS3: the Vulkan driver of Mesa", and its list is longer
  than these three (GF32 to GF40).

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
snapshots, speed. None is carded here. The first is designed in "GS3: the
Vulkan driver of Mesa".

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

## GS3: the Vulkan driver of Mesa

This section is the design addition of card #1784 (operator decision MD17,
GQ5 option O2, thread 2, posts 429 and 430). After the compute stage, the
Vulkan driver of Mesa (`src/asahi/vulkan`, named `hk` in its files and
"honeykrisp" in Vulkan's driver ID) is the planned target of the GPU model.
This section designs that stage. It is a design: it adds no feature code and
creates no card. The rules of GS1 hold (C1, C2, D3), with MD15: no software
Vulkan on helios, device tests in the lavapipe container of
`measure/gz6/run.sh`, a host GPU on helios for manual checks only. The codes
continue those of this document: `GW7` and `GW8`, `GF32` to `GF45`, `GD17`
to `GD24`, `GP-i` to `GP-m`, `GH12` to `GH16`, `GX15` to `GX19`, `GR17` to
`GR23`, `GU14` to `GU21`, `GZ21` to `GZ30`, `GQ8` to `GQ12`. *Measured* here
is counted or run in the sandbox of card #1784 and on helios (work folder
`/home/vmlab/src/stc/b1784`) on 2026-12-08, at the pins of GW1 and GW2.

Post 428 of thread 2 could not be read from the sandbox of this card. The
card gives its statement: GL programs can run through the Vulkan driver with
the GL-on-Vulkan layer of Mesa. GF42 checks that statement in the sources.

### Summary of GS3

- **The Vulkan driver is one more client of the same model.** It uses the
  same compiler, the same kernels of `libagx` and the same lowering of
  geometry shaders and tessellation as the GL driver (GF39). No part of the
  model is for Vulkan alone.
- **The three items of GX14 are smaller than GX14 assumed.** Both drivers
  write stream links, and the walks of GZ7 and GZ14 already follow them
  (GF32). A draw that a kernel writes is VDM words in a hole of the stream,
  which GD3 and GD9 already read at the right time (GF33). Sparse images are
  new and are 2.5 units (GF34, GD20).
- **The largest new item is not in GX14: textures by descriptor in memory.**
  The Vulkan driver binds no texture in the word list of a shader. The shader
  takes the 24 bytes of a texture descriptor from guest memory, at a base
  address plus an offset that it may compute (GF35). The model reads
  textures only from word lists today. This is GD18 and two cards.
- **Occlusion queries are missing in the model for both drivers.** The GPU
  counts visible samples into a buffer that the job names (GF37). Neither
  GS1 nor GS2 designs it, and the renderer has no code for it (*measured*).
  GLES 3.0 needs it as well. GZ25.
- **The guest side is small.** The script that builds Mesa for the guest
  exists and turns the Vulkan driver off with one option. With that option
  set to `asahi`, and `zink` added, the build passes in the same container
  with no new package, in 79 s (*measured*, GF43). The pinned conformance
  tree already holds the Vulkan tests (GF44).
- **Transform feedback is not a GL-only tail.** The card asks whether GZ18
  is kept or dropped as GL-only. The Vulkan driver states
  `VK_EXT_transform_feedback` and builds it on the same chain of kernels,
  and the GL-on-Vulkan layer needs it for OpenGL 3.0 (GF39, GF42). So every
  card of GS2 stays (GD23).
- **One stack is possible by the sources, and not proven.** The
  GL-on-Vulkan layer of Mesa (`zink`) names this driver in its own code, and
  the driver states all but two of the items that zink's document lists up
  to OpenGL 3.3 (GF42). Which GL version results, and whether it draws
  without a window system, is measured in the guest by GZ30. The model adds
  nothing for zink: the model sees only what the Vulkan driver writes.
- **10 cards** (GZ21 to GZ30), 25.5 units (*est.*), against the L (6 units)
  that "After GS1" named. GQ12 asks about the size. With GS3 the GPU is
  about 94 units (*est.*).

### Sources of GS3

GW1 to GW6 at their pins. Of GW2, read for this stage: `src/asahi/vulkan/`
(21,699 lines in 48 files, *measured* with its build files),
`libagx/draws.cl`, `libagx/query.cl`, `libagx/libagx_dgc.h`,
`genxml/cmdbuf.xml`, `layout/`, `drm-shim/`, `docs/drivers/asahi.rst`, and
of the Gallium driver `agx_state.c`, `agx_uniforms.c` and
`agx_nir_lower_bindings.c`. Two sources are new:

- **GW7. Mesa's `src/gallium/drivers/zink`** at the tag of GW2, and
  `docs/drivers/zink.rst`: the GL-on-Vulkan layer. MIT. Read for facts under
  D3: `zink_screen.c`, `zink_query.c`, `zink_state.c`. Nothing is copied.
- **GW8. VK-GL-CTS** at the tag `opengl-es-cts-3.2.14.1` (commit
  `067e8832`), the pin of GZ8's corpus (`hv/scripts/agx-deqp.sh`): its
  `external/vulkancts/mustpass/main/`. Apache-2.0. Only the lists of case
  names were read, and their lines counted.

Of this repo, at `d0d1df60`: `hv/scripts/asahi-mesa.sh`,
`hv/scripts/agx-deqp.sh`, `GZ13-REPORT.md`, `GZ1-REPORT.md`, and of the
model `vdm.rs`, `cdm.rs`, `texture.rs` and `vulkan.rs` of
`hv/crates/vmlab-hv-devices/src/apple/agx/` and `hv/crates/vmlab-hv-agx/`.

### What was read: the facts of GS3

- **GF32. Stream links: both drivers write them, and the model follows
  them.** One function of the same form in each driver gives a stream a new
  block of 65,536 bytes and writes a link to it when the stream is full
  (`agx_ensure_cmdbuf_has_space` in `agx_state.c`, `hk_ensure_cs_has_space`
  in `hk_cmd_buffer.c`), for the VDM and for the CDM stream. So the sentence
  of GF21, that the GL driver writes no stream link, is not exact. The
  Vulkan driver has one more use: at the end of a command buffer it joins
  compute streams that follow each other with a link, and writes the CDM
  terminate after that (`hk_cs_merge_cdm`, `hk_EndCommandBuffer`). A link
  with a return (a call) and the CDM return have helpers in
  `libagx/libagx_dgc.h`, and no file of either driver calls them
  (*measured*). In this repo the walks of GZ7 and GZ14 follow a link, a
  call and a return with limits (`vdm.rs`, `cdm.rs`). Two details matter.
  For a linked CDM stream the Vulkan driver gives the kernel an end address
  of start plus 65,536, with the comment "XXX" (`hk_queue.c`), so the end
  of the job is not the end of the stream, and the walk must end at the
  terminate, as it does. And the VDM block of a render pass can start with
  a barrier that asks for a cache flush (`hk_cs_init_graphics`), which the
  walk reads and does nothing for.
- **GF33. A draw that a kernel writes.** For an indexed draw under robust
  buffer access whose index range may pass the end of the index buffer, the
  driver leaves a hole of fixed size in the VDM stream
  (`hk_cs_alloc_for_indirect`) and launches the kernel
  `libagx_draw_robust_index` in front of the render job. The kernel runs a
  grid of 32 threads. It copies the indices into a padded buffer that it
  takes from the heap of GF27, uses the subgroup's broadcast for the
  address, and thread 0 writes the index list words of the draw into the
  hole (`libagx/draws.cl`, `hk_cmd_draw.c`). Two more kernels write draw
  parameters and no stream words: `libagx_predicate_indirect` copies up to
  `maxDrawCount` indirect commands and zeroes those past the count that a
  buffer holds, for `drawIndirectCount`, and `libagx_draw_without_adj`
  rewrites an indirect draw with adjacency. The driver states
  `maxDrawIndirectCount` 65,535 and writes one indirect index list for each
  possible draw. All three are launched with "barrier all" and a mark that
  puts them in the compute stream in front of the render pass.
- **GF34. Sparse.** The driver states `sparseBinding`,
  `sparseResidencyBuffer`, `sparseResidencyImage2D` and
  `sparseResidencyAliased`, with strict non-resident reads, a sparse
  address space of 2^39 bytes, and no sparse 3D or multisampled image
  (`hk_physical_device.c`). There are two mechanisms. Sparse binding of a
  buffer or of an image is a change of the GPU's page tables through the
  kernel's bind call, and an unbound range is bound to scratch pages so that
  no gap is left (`hk_queue.c`, `hk_flush_bind`). An image with sparse
  residency has, beside that, a **sparse page table** in guest memory that
  the driver writes from the CPU: the texture descriptor is in sparse mode
  and its address names the table, not the image. The table is an array of
  folios, each with 4-byte "sparse block" entries that hold an enable bit
  and the GPU address of one 16K page, one table for each layer
  (`docs/drivers/asahi.rst`, `hk_queue.c`). The standard block of Vulkan is
  64K, so one bind writes four entries. In a shader, a sample or an image
  load has a sparse form that also gives a residency code
  (`agx_nir_lower_texture.c`, `agx_pack.c`). The Gallium driver has no
  sparse image. The model refuses a texture in sparse mode by name
  (`texture.rs`).
- **GF35. Textures by descriptor in memory (bindless).** The hardware takes
  a texture either from a numbered texture state register, which the word
  list of a shader fills from a `USC Texture` word, or from memory at a
  64-bit base in a uniform register plus a 32-bit offset in a register
  (`agx_translate_bindless_handle` in `agx_compile.c`). The Vulkan driver
  uses the second form for every texture and image of a program: the base
  is the address of a descriptor set, which the word list loads as a uniform
  from the root table of the draw (`hk_upload_usc_words`), and the offset is
  the binding's offset plus the array index times the stride
  (`hk_nir_lower_descriptors.c`, `load_image_handle`). For a binding
  without an array the offset is a constant in the code. For an array it is
  computed, and with descriptor indexing the driver states arrays of up to
  2^20 descriptors. A sampled image descriptor is 64 bytes: the 24 bytes of
  the texture, the sampler, a 16-bit sampler index, a second index for a
  border colour, and the level bias as a half float, which the shader loads
  as data. The pre-shader can also copy a descriptor into a texture or
  sampler state register (`tex_state_store`, `sampler_state_store` in
  `agx_emit_store_preamble`). The GL driver uses the same memory form when
  a texture index is not a constant or the count passes the registers
  (`agx_nir_lower_bindings.c`), so GL programs with texture arrays indexed
  by a variable need it as well. The model's translator and texture reader
  have no code for it (*measured*: no match for the words in
  `vmlab-hv-agx` and `apple/agx`).
- **GF36. Samplers come from a heap.** A job names a sampler heap and a
  count (`sampler_heap`, `sampler_count` of GF10 and GF20). The Vulkan
  driver has one heap for the device, states at most 4,000 samplers, and
  fills the fields of a job only when a stream uses the heap. A shader
  names a sampler by the 16-bit index that it loads from the descriptor.
- **GF37. Queries.** An occlusion query is the GPU's work. The render job
  names a buffer of 64-bit results (`isp_oclqry_base` in `hk_queue.c`). The
  PPP state of a draw holds a visibility mode and an index into that buffer
  (`Fragment occlusion query`, 15 bits of index, in `cmdbuf.xml`), and the
  GPU counts into the slot. Both drivers use it. The model reads the two
  PPP words (`vdm.rs`) and counts nothing: the renderer has no occlusion
  code (*measured*). Every other query of the Vulkan driver is memory that
  kernels and shaders write: pipeline statistics, transform feedback
  counters, the copy of results with their availability, the reset, and
  timestamps, which the firmware interface writes (GP-a step 6) and a
  kernel copies (`libagx/query.cl`, `hk_query_pool.c`).
- **GF38. Which kernels only the Vulkan driver launches.** Of the 29
  kernels of GF26, 11 are launched by the Vulkan driver and not by the GL
  driver (*measured* by name): `fast_clear`, `predicate_indirect`,
  `draw_without_adj`, `draw_robust_index`, `copy_query`, `reset_query`,
  `copy_xfb_counters`, `increment_statistic`, `write_u32`, `write_u32s` and
  `copy_timestamp`. One is launched by the GL driver only
  (`copy_query_gl`). So GF26's "the fast clear of a compressed image" is a
  kernel that the GL driver never launches.
- **GF39. What is the same as in the GL driver.** Geometry shaders,
  tessellation and transform feedback are the chains of GF27 to GF29, from
  the same library (`hk_launch_gs_prerast`, `hk_launch_tess`, and
  `hk_shader.c`: "Transform feedback is layered on top of geometry
  shaders"). The clear, the load and the store are the background and
  end-of-tile programs of GF13. Vertex fetch is by address. Blending is
  shader code.
- **GF40. What a render pass of the Vulkan driver uses that the proofs of
  GS1 do not.** Eight colour attachments, of which those that do not fit
  the tile buffer are "spilled" and written as images (`agx_tilebuffer.h`,
  `hk_usc_upload_spilled_rt_descs`). Layered rendering, and multiview as a
  copy of each draw for each view with the layer set from the view index
  (`hk_lower_multiview`). A render pass that continues in a second control
  stream: the driver puts the "partial" background and end-of-tile programs
  into the main slots of that job (`hk_cs_init_graphics`), so the second
  job loads what the first one stored, for every format and for
  multisampled targets. Sample locations set by the program. Subgroup
  instructions in every stage, with a subgroup of 32 (`subgroupSize`,
  `subgroupSupportedStages`). `maxComputeSharedMemorySize` is 32,768
  (`HK_MAX_SHARED_SIZE`), which is the limit that the gate's lavapipe
  states (`GZ13-REPORT.md`, F2). The driver states the block-compressed
  formats of BC, ETC2 and ASTC LDR.
- **GF41. The submit.** One call of the Vulkan driver can carry many
  compute and render commands with their barriers, and the driver cuts a
  long list into calls of at most 64 commands and corrects the barriers
  (`queue_submit_looped`). A compute command can name the helper program of
  GX6 when a kernel needs scratch memory.
- **GF42. One stack: zink on this driver, checked in the sources.** zink
  knows the driver: `zink_screen.c` lists `VK_DRIVER_ID_MESA_HONEYKRISP`
  among the drivers for which it tracks render passes. `zink.rst` lists
  what zink needs for each OpenGL version. Checked against
  `hk_physical_device.c` up to OpenGL 3.3 (*measured* by name): every
  feature and extension is stated but two. `VK_EXT_conditional_rendering`
  is off in the driver. zink states the capability anyway and leaves the
  Vulkan call out when the extension is absent (`zink_query.c`). Of the
  six line features the driver states `bresenhamLines` only, and zink's
  document says that these are not all validated. For OpenGL 4.2 the
  document lists `vertexPipelineStoresAndAtomics`, which the driver states
  only under a configuration option that is off by default
  (`hk_drirc_gen.py`). Without it zink gives the vertex stages no storage
  buffer. What OpenGL and GLES versions zink states on this driver is not
  computed from the sources here (GU19). So the statement of post 428 holds
  as far as the sources go: nothing in them stops GL programs from running
  through the Vulkan driver, and the pin says nothing about how well. The
  Gallium driver `asahi` is still in Mesa at the pin, so the GL driver is
  not replaced by Mesa itself.
- **GF43. The guest side today, and a measured build.** The pinned Fedora
  image has no Mesa Vulkan driver (GU4). The proofs of GZ3 to GZ6 run on
  the P7 initramfs with a Mesa that `hv/scripts/asahi-mesa.sh` builds for
  aarch64 at the pin of GW2 in a Debian container: first Mesa's host tools
  that compile the kernels of `libagx`, then the cross build. The script
  passes `-Dvulkan-drivers=` (none) and `-Dgallium-drivers=asahi`. With
  `-Dvulkan-drivers=asahi` and `-Dgallium-drivers=asahi,zink` and nothing
  else changed, the same steps pass on helios (*measured*): 23 s for the
  host tools and 56 s for the cross build at 8 cores, 1,214 build steps.
  The result has `libvulkan_asahi.so` (15.3 MB, 14.4 MB stripped), its ICD
  file with API version 1.4.363, and zink inside `libgallium-26.3.1.so`
  (24.2 MB). The driver needs `libdrm`, `libz`, `libstdc++`, `libm`,
  `libgcc_s` and `libc` at run time, which the script already copies. The
  build makes no Vulkan loader: a program needs `libvulkan.so.1` of the
  distribution (Debian's `libvulkan1` for arm64), and zink opens it too.
  The ICD file is named after the `cpu` of the cross file
  (`asahi_icd.cortex-a72.json`).
- **GF44. The Vulkan tests are in the pinned tree.** VK-GL-CTS at the tag
  of GW8 holds the Vulkan test program (`deqp-vk`) and its must-pass list
  `vk-default`: 98 files, 2,937,575 cases (*measured*). By group, in
  cases: `api` 322,243 (of which `api.smoke` 6 and `api.copy_and_blit`
  259,961), `binding_model` 146,471, `compute` 60,806 (of which
  `compute.pipeline.basic` 78), `draw` 30,740 (of which
  `draw.dynamic_rendering.primary_cmd_buff.basic_draw` 163,
  `indexed_draw` 160 and `indirect_draw` 352), `glsl` 23,927, `query_pool`
  18,256, `sparse_resources` 19,042, `subgroups` 39,299,
  `transform_feedback` 133,681, `texture` 28,069, `tessellation` 1,103,
  `geometry` 199. The tag is of the GLES conformance suite, not a release
  of the Vulkan one. The newest Vulkan release tag is `vulkan-cts-1.4.7.1`
  (*measured* in the list of tags). The driver states conformance version
  1.4.0.0.
- **GF45. Mesa's test device runs the GL driver without a GPU.** GZ8's
  corpus comes from the GLES tests run on the host on Mesa's `drm-shim` for
  this GPU, where the compiler prints every program (`agx-deqp.sh`). The
  shim answers the parameter call and creates buffers, and does nothing
  for the calls of memory binding, queues and submits (`drm-shim/`).
  Whether the Vulkan driver starts on it is GU14.

### The decisions of GS3

- **GD17. No Vulkan path in the model.** Each thing that the Vulkan driver
  writes and the GL driver does not is added to the part that already reads
  that kind of thing: the walks, the texture reader, the translator, the
  renderer. A test of GS3 that passes must not make a test of GS1 or GS2
  fail, and the harness of GD5 and GD16 stays the same program with one
  more front (GD22).
- **GD18. A texture by descriptor is found in three rungs.** The model
  keeps textures as host copies keyed by their descriptor (GD4), so it must
  know the descriptor before the host draw.
  1. **Constant.** The translator follows the offset register of a sample
     or an image instruction back to its definition. When it is a constant,
     the model reads the uniform word of the base from the word list, adds
     the offset, reads the 24 bytes, and binds the host copy as it does for
     a `USC Texture` word. The same for a descriptor that the pre-shader
     copies into a state register.
  2. **Computed.** The translated shader has one array of host images and
     a table in a host buffer from the address of a descriptor's image to
     the index in that array. It reads the descriptor from guest memory
     through the address table of GD4, looks the address up, and samples
     the image at that index. The table holds the textures that the context
     has in the cache. To fill it, the model runs the draw or the launch a
     first time as a **probe**: the same program with every store, atomic,
     tile write and image write left out, which writes the addresses of the
     descriptors that it reaches into a list. The model reads the list,
     makes the missing copies, and runs the real draw.
  3. **Refused.** A miss in the real draw after a probe (a program whose
     texture choice depends on its own stores) samples zero and is counted
     and logged by name (GX16).

  Rung 1 is exact and has no cost at run time. Rung 2 costs a second run of
  the vertex and fragment work of such a draw. GU15 measures how many
  programs of the first test groups and of zink need rung 2. The other way
  was weighed: scan the memory of a descriptor set for descriptors. It is
  not sound, because a set holds buffer addresses and data between the
  descriptors and the stream does not give its layout.
- **GD19. The sampler heap is read whole.** At the start of a job that
  names a heap, the model reads `sampler_count` entries (at most 4,000 by
  GR8's limit, the count that the driver states) and makes a host sampler
  for each distinct one, cached by content. The translated shader has an
  array of host samplers and indexes it with the 16-bit index, with a
  bound. A sampler and a texture are separate host objects, as they are on
  the chip.
- **GD20. Sparse images are emulated in the copy, not with host sparse.**
  For a texture in sparse mode the conversion of GD4 reads the sparse page
  table and then each enabled page by its own address, and writes zero for
  a page that is not enabled, which is what strict non-resident reads
  state. The residency code of a sparse sample comes from a small host
  image of one texel for each 16K page and level, which the same pass
  fills. The write log of GU2 watches the table's pages with the image's,
  so a bind converts the image again. A write to a page that is not enabled
  is dropped. Sparse binding without residency needs no model code beyond
  GP-a step 5: the kernel changes the page tables and asks for a flush, and
  the address table of GD4 is derived again. The host needs no sparse
  feature. This keeps GD7: the sparse state is guest memory.
- **GD21. Occlusion queries are host occlusion queries.** The renderer
  opens a host query for each run of draws with one visibility mode and
  index, and at the end of the fragment job writes the results into the
  64-bit slots of the job's buffer in guest memory. Whether the GPU adds to
  a slot or sets it, and what it writes for the boolean mode, is not stated
  in what was read (GU17). GZ25 reads both drivers for it first.
- **GD22. The harness gets the Vulkan driver as a second front.** GD5's
  oracle compiles a shader with Mesa's compiler through the GL driver. For
  GS3 the same shaders reach the compiler through the Vulkan driver on the
  host, on Mesa's test device (GF45, GU14), with the Vulkan tests as the
  corpus: the compiler prints the programs, and the driver's own decoder
  prints the streams. This gives the count of instructions and of computed
  texture offsets before any guest runs (GU15). If the Vulkan driver does
  not start on the test device, the corpus comes from the guest at the
  seam, which is slower and later.
- **GD23. The cards of GS2 stay as they are.** The Vulkan driver needs all
  of them (the table in "The effect on the compute stage"). Their seams
  stay GL programs, because the GL driver runs in the guest today and the
  Vulkan driver does not before GZ22.
- **GD24. The Vulkan tests run from the machine's disk, not from the
  initramfs.** `deqp-vk` and its data are large (*est.* several hundred
  megabytes, GU18). The P7 initramfs keeps the proof program. The tests are
  an ext4 image that the guest mounts from the NVMe namespace of the
  machine, built once and kept in the cache of the gate.

### The five parts of GS3

#### GP-i. The guest side (size M)

`hv/scripts/asahi-mesa.sh` gains the two options of GF43, the Vulkan loader
of the distribution, the ICD file under a fixed name, and a Vulkan program
of ours (`gs3-vk.c`: an instance, the device, a render to an image, a read
back) built against Mesa's Vulkan headers. A second script cross-builds
`deqp-vk` from the tree of GW8 for the surfaceless target, as `agx-deqp.sh`
builds `deqp-gles2` for the host, and packs it with the case lists of GZ28
into the image of GD24. Both results are kept under `.ci-cache` of
`ci::hv-gate` beside `asahi-g1`, in a directory named by a hash of the two
pins, the container image and the scripts, so a changed pin builds again and
an unchanged one costs nothing. Nothing of Mesa or of the tests enters the
repo. The pinned Fedora image is used by hand only (GZ29): its Vulkan driver
comes from Fedora's package of the image's Mesa version, if there is one
(GU20).

Mark: E for the build in the gate. D for the Fedora path until GZ29.

#### GP-j. Textures and samplers by descriptor (size 2 M, *est.* 3,000 lines)

GD18 and GD19. In the translator: the trace of an offset register to a
constant, the memory form of `smpf`, `smpi`, `imgw` and the image load, the
two state stores of the pre-shader, the table lookup, and the probe form of
a program. In the renderer: the arrays of host images and samplers with
GH12, the table, the probe run and its list. Fuzz targets for the table and
the heap reader (GR21).

Mark: E for rung 1 with GZ23's program. E for rung 2 with GZ24's. The count
of GX16 is in the log of every seam.

#### GP-k. Queries and draws that kernels write (size M, *est.* 1,500 lines)

GD21. The 11 kernels of GF38 through the harness of GD16, each against a
reference of ours. The hole of GF33 needs no code of its own, and needs two
proofs: that the VDM walk of a fragment job runs after the compute job in
front of it has finished on the host (GD9), and that no parsed stream is
kept across jobs by its address (GD7). `libagx_draw_robust_index` uses the
subgroup broadcast, so it needs GZ17. The indirect index lists of a
multi-draw are GZ18's indirect draw, up to 65,535 times in one stream, which
sets the walk's limit of draws.

Mark: E for the occlusion query, the robust index draw and
`drawIndirectCount` with GZ25's program. D for the query kernels that no
seam program reaches, until the baseline of GZ28 does.

#### GP-l. The render pass of the Vulkan driver (size M, *est.* 2,000 lines)

GF40: spilled colour attachments as image writes (GZ16's `imgw`), eight
attachments with the local read of GH3, layers and the layer output, the
second control stream of a render pass with exact load after store for
every attachment format and for multisampled targets (GD6's write-back in
the guest layout, sample by sample), sample locations by GH16 or refused by
name, and ASTC by GH15. Multiview needs nothing: the driver writes it as
more draws and a layer.

Mark: E by item with the test that reaches it. D for formats that no test
names.

#### GP-m. Sparse (size M, *est.* 1,500 lines)

GD20: the reader of the sparse page table with limits and a fuzz target,
the conversion through it, the residency image, the sparse forms of the
sample and the image load in the translator, the write-back of a sparse
attachment page by page.

Mark: E for a 2D image with GZ27's program. D for arrays and mip tails
until the baseline reaches them.

### Host Vulkan: what GS3 needs

Beyond GH1 to GH11:

- **GH12.** Descriptor indexing: arrays of sampled images, storage images
  and samplers of a size set at run time, indexed by a value that is not
  uniform, partly bound, updated after bind. The sizes that the model asks
  for: 4,000 samplers, and images up to a limit of ours (*est.* 65,536).
  Core in Vulkan 1.2 as a feature set (*from memory*). The limits of RADV
  and lavapipe are *from memory* large enough, and GZ21 measures them.
- **GH13.** Precise occlusion queries inside dynamic rendering
  (`occlusionQueryPrecise`).
- **GH14.** Eight colour attachments with the local read of GH3 on all of
  them, and the layer output of a vertex shader (`shaderOutputLayer`).
- **GH15.** ASTC LDR. Where the host lacks it, it is decoded on the host
  CPU at upload, as GH6 does for ETC2. That is a decoder of ours of *est.*
  1,500 lines, and GZ26 may leave ASTC refused by name if no test group of
  GZ28 names it.
  GZ28s built it (`agx/astc.rs`, about 800 lines): it decodes on every
  host, because no measured host samples ASTC (`GZ28-REPORT.md`, GZ28s).
- **GH16.** `VK_EXT_sample_locations`. Lavapipe lacks it (*from memory*).
  Without it a program that sets sample locations is refused by name
  (GX18).

Not needed on the host: sparse resources (GD20), transform feedback,
geometry and tessellation shaders (GD15), multiview, and the host's
subgroup instructions (GD13).

### Where the offload stops, for GS3

- **GX15. Subgroup instructions outside a kernel.** The driver states
  subgroup operations in every stage (GF40). GD13 needs a barrier, which
  only a compute shader has, so GD13 is not used outside a kernel. As
  first written, GX15 refused every vertex or fragment program with a
  subgroup instruction by name (GD8). Card #1996 narrows it ("GX15
  narrowed" below, GD26 and GD27): what stays refused is
  `simdgroup_index_in_threadgroup` outside a kernel, which has no thread
  group to index, and a fragment program with an instruction of the quad
  (MD18: GQ13 O1). Card #2049 (GZ28x2) built the rest of GD26. The group `subgroups` of the Vulkan tests is
  not in any baseline of GS3.
- **GX16. A texture that the probe did not see** (GD18, rung 3): zero, a
  count and a log line.
- **GX17. The window system.** The machine has no display driver before
  Z26, so a Vulkan swapchain has nothing to present to. Proof programs
  render to an image and copy it to the boot framebuffer, as GZ11's does.
  The group `wsi` is not run.
- **GX18. Sample locations without GH16, and line modes that the driver
  does not state.**
- **GX19. Conformance.** A baseline of the Vulkan tests is a list of what
  passes on the model. It is not a conformance submission, and GX5 holds
  for every picture test in it.

### GX15 narrowed: subgroup instructions in the programs of a draw

This subsection is the design addition of card #1996. It is a design: it
adds no model code and creates no card. The codes continue those of this
document: `GF46` to `GF49`, `GD26` and `GD27`, `GH17`, `GR24`, `GU22` and
`GU23`, `GZ28r` and `GZ28s`, `GQ13`. Read for facts under D3, nothing
copied: of GW2, `agx_compile.c`, `agx_nir_lower_subgroups.c`,
`agx_opcodes.py` and `agx_validate.c` of `src/asahi/compiler`,
`agx_nir_prolog_epilog.c` and `agx_nir_lower_sample_intrinsics.c` of
`src/asahi/lib`, `hk_physical_device.c`, and of Mesa's common compiler
`nir_opt_uniform_atomics.c` and `nir_opt_uniform_subgroup.c`
(`src/compiler/nir`, MIT). Of GW8, two test sources beside the lists:
`vktShaderRenderDerivateTests.cpp`, `vktDrawIndexedTest.cpp` and the
shader `data/vulkan/draw/VertexFetchCount.frag` (Apache-2.0). *Measured*
here is counted from the logs of `measure/gz28` on 2026-12-11. Nothing
was run on a device for this card, so every count of cases that a card
"clears" below is *est.* from the sources.

**The cases.** The card names 99 cases. They are 90 distinct cases: the 9
`query_pool` cases of GZ28's baseline are among the 66 of GZ28p
(*measured*). All 90 are fragment programs. No vertex program of any log
of `measure/gz28` reaches GX15. By the first line of vmlab-hv
(*measured*):

| Kind | Cases | First register refused | Test group |
|---|---|---|---|
| K1 | 66 | `active_thread_index_in_simdgroup` | `query_pool`: the statistic of fragment shader invocations |
| K2 | 16 | `total_active_threads_in_simdgroup` | `draw.dynamic_rendering.primary_cmd_buff`, the cases with `nulldescriptor` |
| K3 | 8 | `thread_index_in_simdgroup` | `glsl.derivate`: 6 `dynamic_if`, `dynamic_loop` and `dynamic_switch` cases, and `dfdxsubgroup` and `dfdysubgroup` |

The translator stops at the first instruction that it refuses, so what
follows that register in each program was not seen. It is known from the
sources only (GF46 to GF48).

**The facts.**

- **GF46. Mesa writes subgroup instructions into programs whose source
  has none.** `agx_optimize_nir` runs `nir_opt_uniform_atomics` on every
  stage. That pass rewrites an atomic whose address is the same in every
  thread into one atomic for a subgroup: the operand becomes a reduction
  over the subgroup, and the atomic runs under `elect`. Then
  `nir_opt_uniform_subgroup` turns the reduction of a uniform operand into
  the operand times the count of a ballot of `true`, and
  `agx_nir_lower_subgroups` turns that count into the register
  `total_active_threads_in_simdgroup` and `elect` into
  `active_thread_index_in_simdgroup == 0`. An operand that differs by
  thread stays a `simd` reduction. When the result of the atomic is used,
  the pass adds a read of the first invocation and an exclusive scan.
  Whatever the subgroups are, the sum that reaches memory is the same:
  each active thread is counted one time in one subgroup. The driver
  relies on nothing else here.
- **GF47. K1 and K2 are that rewrite.** K2: the fragment shader of the
  test is `atomicAdd(ssbo.counter, 1)` (`VertexFetchCount.frag`). K1: the
  fragment prolog of the driver adds the count of covered samples to the
  statistic with one atomic, under "not a helper"
  (`agx_nir_lower_stats_fs`). 82 of the 90 cases have no subgroup
  operation in any source that a person wrote.
- **GF48. K3 is the test's own subgroup code.** The three `dynamic_*`
  forms compute `subgroupBallot(non_uniform)` and compare it with the
  four bits of the thread's quad, `0xf << (gl_SubgroupInvocationID &
  0x1c)`. Both branches of the test give the same picture, so either
  answer passes. `dfdxsubgroup` and `dfdysubgroup` build a derivative from
  `subgroupQuadBroadcast` of the four lanes and need the values of the
  other three threads of the quad.
- **GF49. Which registers and instructions exist, and what "active"
  means.** Mesa reads four subgroup registers: `thread_index_in_simdgroup`
  (`gl_SubgroupInvocationID` and the masks made from it),
  `simdgroup_index_in_threadgroup` (`gl_SubgroupID`, which Vulkan has in
  compute only), and the two of GF46, which it reads in the coverage form
  of `get_sr` (`agx_validate.c`), as it reads `is_active_thread`. It
  writes no read of the two quad registers (56 and 57). The instructions
  are those of GZ17: `ballot` with its two compare forms, `shuffle`,
  `simd` and `quad`, and the quad forms of the ballots and of `shuffle`.
  The driver states `subgroupSize` 32, every graphics stage, and
  `subgroupQuadOperationsInAllStages`. It states
  `fragmentStoresAndAtomics`, and `vertexPipelineStoresAndAtomics` only
  under a driver option, so the rewrite of GF46 is rare in a vertex
  program.

**The decisions.** The translator picks one of two groups for a program
before it translates (a value, ADR-0003). No host subgroup instruction is
used in either, as in GD13: GZ13 measured a subgroup of 64 on RADV and of
8 on lavapipe, in an order that no host states.

- **GD26. The thread alone.** In a vertex program, and in a fragment
  program without an instruction of the quad, the SIMD group of a thread
  is that thread, at lane 0. Every value is then computed from the
  thread's own registers, with no barrier and no host feature. This is
  exact for GF46: each thread does its own atomic with its own operand,
  which is the program before Mesa's rewrite. For a ballot that the guest
  program wrote, the value says that no other thread is in the subgroup.
  Vulkan lets a subgroup of a graphics stage hold fewer invocations than
  `subgroupSize`, and a program cannot name the other members except
  through its quad (GQ13).
- **GD27. The quad, read through derivatives.** In a fragment program
  with an instruction of the quad, the SIMD group of a thread is its 2x2
  quad: four lanes, lane = x + 2y inside the quad, which is the order of
  Vulkan's quad operations and of the GPU's (`quad_swap_horizontal` is
  the lane XOR 1). A thread reads the value of another lane without a
  barrier, through the host's fine derivative: a value `w` of at most 16
  bits is converted to a float, and the neighbour's is `w + dPdxFine(w)`
  for the left thread and `w - dPdxFine(w)` for the right one. The same
  holds for y, and the diagonal is the y step of the x result. A 32-bit
  value goes as two halves. Which thread is the left one comes from the
  derivative of the parity of its own x, so no alignment of the host's
  quads is assumed. The transport is taken where the whole quad runs, as
  a derivative is today (`translate/flow.rs`), and a loop that holds one
  repeats while any thread of the quad is active, which is one more
  transport. A helper invocation of the host is a lane that is not
  active.

Each register and instruction under the two groups. "Active" for an
instruction is the execution flag, as in GZ17. For the two coverage
registers it is the execution flag and `is_active_thread` as GZ28 built
it (GU22).

| Item | Mesa writes it for | GD26, the thread alone | GD27, the quad |
|---|---|---|---|
| `thread_index_in_simdgroup` (52) | `gl_SubgroupInvocationID`, the subgroup masks | 0 | the lane, 0 to 3, no transport |
| `simdgroup_index_in_threadgroup` (53) | `gl_SubgroupID`, compute only | refused by name: no thread group | refused by name |
| `active_thread_index_in_simdgroup` (58), `..._quadgroup` (56) | `elect`, the first invocation | 0 | the count of active lanes below the thread's |
| `total_active_threads_in_simdgroup` (59), `..._quadgroup` (57) | the count of a ballot of `true` | 1 for an active thread, else 0 | the count of active lanes |
| `ballot`, `icmp_ballot`, `fcmp_ballot` | ballots, votes | bit 0 is the condition | bits 0 to 3, a lane that is not active gives 0 |
| `simd` and `quad` without `prefix` | reductions | the operand | the fold over the active lanes, in lane order |
| `simd` and `quad` with `prefix` | exclusive scans | the identity of the operation | the fold over the active lanes below the thread's |
| `shuffle` | a read of another invocation, a broadcast | the operand: no other lane is active, and Vulkan leaves a read of one undefined | the operand of the chosen lane, by GZ17's rule for the lane |
| the quad forms of the ballots and of `shuffle` | quad votes, `subgroupQuadBroadcast`, the quad swaps | in a vertex program bit 0 is the condition, and the operand is the thread's own. A fragment program with one takes GD27 | bits 0 to 3, and the operand of the chosen lane |

**What it costs.**

- GD26: *est.* 250 lines in `translate/` with tests, and nothing on the
  host. A program of GF46 runs one atomic for each fragment, not one for
  each 32 fragments, which is what the same program costs without Mesa's
  pass. No new host feature (GH17).
- GD27: *est.* 700 lines with tests. A read of one lane is one or two
  derivative instructions for each 16 bits, and the three other lanes
  together are three, so a `quad` fold of a 32-bit value is six
  derivatives. It stands on GU23.
- **GH17.** GD27 needs `OpDPdxFine` and `OpDPdyFine`, the SPIR-V
  capability `DerivativeControl`, which Vulkan asks of every
  implementation (*from memory*). The translator uses `OpDPdx` and
  `OpDPdy` only today. GD26 needs nothing.
- **GR24. A ballot under GD26 is not the quad's.** A fragment program
  that the guest wrote with a ballot and no quad instruction sees itself
  alone, where the GPU would show the other threads. The test forms of
  GF48 take either answer. A program that draws a wrong picture from it
  would have to rely on which fragments share a subgroup, which Vulkan
  does not promise beyond the quad. GQ13 asks.

**The unknowns.**

- **GU22.** Whether `is_active_thread`, as GZ28 built it (the host's
  `HelperInvocation` negated), is also clear for a thread whose samples
  `sample_mask` killed earlier in the program, which the model keeps in a
  private mask (`translate/frag.rs`). The statistic of K1 runs at the
  start of the program, so the 82 cases do not depend on it. GZ28r reads
  the programs of K1 and K2 from the driver's dump and settles it.
- **GU23.** Whether the fine derivative of lavapipe and of RADV is the
  exact difference of the two values of the quad for every 16-bit integer
  as a float, also where three of the four are helper invocations, and
  with one invocation for each sample. GZ28s measures it first, in the
  lavapipe container and by hand on `renderD129`. If it is not exact on
  one host, GD27 falls and the quad instructions stay refused.

**The cards**, in the form of the GZ table. The rules of the GZ table
hold, with the lines of GR9 and MD15.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ28r | asahi GPU: the subgroup registers of a draw's programs, the thread alone | GD26: the choice of the group as a value before translation, the four registers and `ballot`, `shuffle`, `simd` and `quad` in a vertex program, or a fragment program without a quad instruction, each by the table of "GX15 narrowed". `simdgroup_index_in_threadgroup` and a fragment program with a quad instruction stay refused by name. GU22 from the dumped programs of K1 and K2. `table.py` counts a refused quad instruction as GX15 still. | Harness: a fragment and a vertex program for each row of the table, compiled by Mesa's compiler, against a reference of ours, and the two programs of GF47 with the sum of the atomic checked. The 82 cases of K1 and K2 and the 6 `dynamic_*` cases of K3 run again in the lavapipe container, each pass or its new first line named. | S | GZ28p | none |
| GZ28s | asahi GPU: the quad of a fragment program through derivatives | Only if GQ13 says so. GU23 first, as a measured spike with a test program of ours. Then GD27: the lane, the transport of 16 bits, the fold and the ballot of four lanes, the loop rule. | The report of GU23 for both hosts. Harness: each quad row of the table against a reference. `dEQP-VK.glsl.derivate.dfdxsubgroup.*` and `dfdysubgroup.*` (2 cases of the baseline) and the quad cases of `dEQP-VK.subgroups.*` for the fragment stage, counted. | M | GZ28r | none |

**Recommendation.** Card GZ28r now. It is small, needs no host feature
and no measurement before it starts, is exact for the 82 cases that come
from Mesa's own rewrite (GF46), and by GF48 should clear 6 more: 88 of
the 90 (*est.*). Do not card GZ28s yet: it is M, rests on an unmeasured
property of the host (GU23), and clears 2 cases of the baselines.

- **GQ13. May a fragment program see its thread alone in a ballot?**
  O1: yes, GD26 as written, and the quad instructions stay refused until
  someone needs them. O2: GD26 for now, and GZ28s carded after GZ28r, so
  that the two quad cases pass. If GU23 says yes, every fragment program
  with a subgroup instruction can then move to the quad, which ends GR24.
  O3: no, a fragment program with a ballot that the guest wrote stays
  refused, and GD26 is limited to the two registers of GF46. That clears
  the 82 cases and leaves the 8 of K3. The translator cannot tell a count
  that Mesa's rewrite made from one that the guest wrote, so O3 still
  gives the guest's own count the value 1. Recommended: O1. Only the
  operator can weigh a small risk of a wrong ballot (GR24) against a
  refused program.

  **Answered (MD18: GQ13 O1).** The operator, 2026-12-11: O1, GD26 as
  written, and the quad instructions stay refused. GZ28s is not carded.
  Card #2049 (GZ28x2) builds the rest of row GZ28r.

### The step budget of a draw that loops in every fragment

This subsection is the design addition of card #2129, for R1 of GZ31q
([the report](gz31-report/GZ31q.md)). It is a design: it adds no model code and creates no
card. The codes continue those of this document: `GF50` to `GF55`, `GD28`
to `GD31`, `GR25` to `GR27`, `GU24` to `GU28`, `GZ31s` and `GZ31t`, `GQ14`
to `GQ16`. `O1` to `O6` are the options of this subsection only. Read for
facts under D3, nothing copied: of GW8 at `067e8832`,
`vktSpvAsmTypeTests.cpp` and `vktSpvAsmGraphicsShaderTestUtil.cpp`
(Apache-2.0). Of this repo: `cdm.rs`, `draw.rs` and `vulkan.rs` of
`apple/agx`, `translate/kernel.rs`, `flow.rs` and `memory.rs`, and
GZ27f to GZ27k of `GZ27-REPORT.md`. *Measured* here is read from
`measure/gz31/gz31q-spirv_assembly-rerun-lavapipe.txt.gz`, the rerun of
GZ31q. Nothing was run on a device for this card, so every count of cases
that an option "clears" is *est.* from the sources.

**One assumption of the card is not exact.** R1 says that the budget of
the render is shared by 65,536 fragments. The share divides by the 65,536
pixels of the render area, but the draw of these cases covers about an
eighth of them (GF51). So most of the 37 are refused by the division, not
by the steps their render takes (GF53). That gives an option the card
does not list (O6), and it is the cheapest.

**The facts.**

- **GF50. The loop stores in every pass.** The test function of
  `type.*_frag` loops over the output array, and each pass loads one
  element of each input buffer and stores one result to the output
  buffer (`createStageTests`, `%loop`, `OpStore %output_loc`). The test
  asks for `fragmentStoresAndAtomics`. So every one of the 37 draws
  writes shared memory, and every fragment writes the same values. The
  passes are a constant of the shader (`num_elements`). At most, by the
  `combine` functions (a filter removes some for `div`, `mod` and
  `clamp`), with 10 values for each component (`TEST_DATASET_SIZE`):

  | Kind | Of the 37 (vec2, vec3, vec4) | Buffers loaded | Passes: vec2, vec3, vec4 |
  |---|---|---|---|
  | two operands (`div`, `mod`, `sub`, `min`, the shifts, the compares, `bitwise_and`) | 10 (0, 6, 4) | 2 | 200, 300, 400 |
  | `bit_field_s_extract`, `bit_field_u_extract` | 18 (7, 8, 3) | 3 | 640, 1,440, 2,560 |
  | `bit_field_insert` | 8 (2, 1, 5) | 4 | 640, 2,160, 5,120 |
  | `clamp` | 1 (1, 0, 0) | 3 | 4,000 |

- **GF51. The draw is four corner triangles.** The render target is 256
  by 256. The draw is 12 vertices: one right triangle in each corner,
  its two short sides a quarter of the target, 64 pixels
  (`vertexData`, `vertexCount` without `renderFullSquare`). That is
  2,048 pixels a triangle and about 8,200 fragments in all (*est.*, the
  exact count follows the fill rule), an eighth of 65,536.
  `Plan::counted_invocations` counts the 65,536 pixels of the render
  area, because the host cannot know the coverage before the render.
- **GF52. What the model does with this draw today.** A fragment program
  that stores sets `Interface::stores`, so the draw is issued one
  primitive at a time, each in a rendering of its own (`Plan::split`,
  GZ26b4): four renderings in one submission. Each thread gets
  2^32 / 65,536 = 65,536 steps (`cdm::render_thread_budget`). The count
  of the render (G14 of GZ27h, G17 of GZ27i) adds the steps of all the
  threads and stops every thread when the sum passes the budget of the
  render, whatever the invocations are. A load or a store is 32 steps
  (`MEMORY_STEPS`), so a pass of these loops is at least 96 steps with
  two buffers, 128 with three and 160 with four.
- **GF53. The steps a fragment needs** (*est.*: the passes of GF50 times
  the memory steps of GF52 plus 10 to 40 instructions a pass).
  *Measured* brackets: `vec4.u32.min_frag` passed under a share of 44,750
  steps, so its 400 passes took fewer than 112 steps each. The three
  `vec2` extract cases that GZ31q names were refused at 65,536 steps, so
  their 640 passes took more than 102 each.

  | Kind | vec2 | vec3 | vec4 |
  |---|---|---|---|
  | two operands | none of the 37 | 29,000 to 41,000 | 38,000 to 54,000 |
  | extract | 82,000 to 108,000 | 184,000 to 242,000 | 328,000 to 430,000 |
  | insert | 102,000 to 128,000 | 346,000 to 432,000 | 819,000 to 1,024,000 |
  | `clamp` | at most 512,000 to 672,000 | none of the 37 | none of the 37 |

  Against the share of 65,536: the 10 cases of two operands fit, and the
  27 others do not, on any host. GZ31q measured three of the 27 at the
  full budget in both runs and a fourth in one. Against the whole budget
  of the render, 2^32 steps over about 8,200 fragments, 524,000 steps
  each: all fit but the 5 `vec4` insert cases, with `clamp` at the edge.
  The heaviest render, a `vec4` insert, takes about 8.4 thousand million
  steps, twice the budget. No fragment needs more than
  `MAX_THREAD_STEPS` (2^23).
- **GF54. Why the budget shrank on lavapipe** (*measured*). The 36
  refused renders of the rerun took 16.1 to 180.8 ms on the device under
  budgets of 0.50 to 4.29 thousand million steps, and the time does not
  follow the budget: 82.7 ms and 165.4 ms at 2^32 steps, 113.0 ms at an
  eighth of it. The passing render of `min_frag` took 102.2 ms, and the
  two vertex cases of R3, which have no loop of this size, 46.9 ms and
  19.8 ms. Two causes. First, a thread refused at its share has taken
  about 8,200 times its share, an eighth of the budget, but
  `cdm::next_budget` takes a refused render to have run its whole budget,
  so it reads the rate eight times too low. Second, lavapipe counts its
  start-up in the device time (G16 of GZ27i, most likely its shader
  compile), and each case brings a new shader. So the 34 cases that
  "depend on the host's speed" depend on these two, not on the speed of
  the loop. RADV compiles before the submission is timed (G16), so there
  the second cause is absent. That is not measured for a render.
- **GF55. The order that the hardware gives.** The GPU of the M1 renders
  tile by tile (*from memory*): the background program, the fragments of
  every draw and the end-of-tile program (GF13) run for one tile, then
  for the next. So on the hardware the stores of fragment programs come
  in the order of the tiles, not of the draws. Vulkan promises the order
  of primitives within one pixel and no order between the fragments of
  different pixels (*from memory*). A render run region by region keeps
  both. GZ31t checks the two facts before it builds on them.

**What bounds the time of a submission** (GZ27f to GZ27k). Two numbers,
and neither is the share. One thread runs its steps one after another:
`MAX_THREAD_STEPS` (2^23) took 35 to 89 ms on RADV's device for a kernel
thread (G16, G22). All threads together take the steps of the render
divided among the threads the GPU runs at one time: `MAX_RENDER_STEPS`
(2^32), which a refusal sizes down to 100 ms at the measured rate
(`next_budget`, `SUBMISSION_BOUND_NS`). The count of GF52 enforces the
second for any coverage and any overdraw. The share by pixels was the
first bound (#1889) and came before the count (#1908). Since the count,
the share bounds no submission that the count does not bound: with every
pixel covered, share times pixels is the same 2^32.

**The options.** The device-loss risk is that of amdgpu's job timeout
(2,000 ms). Since #1937 the longest job on RADV's device was 89.1 ms.

| Option | What it is | Cost | Risk of device loss | Clears of the 37 (*est.*) |
|---|---|---|---|---|
| O1 | Split a render by screen regions into several submissions (GD29 to GD31) | M: *est.* 900 lines in `vulkan.rs`, `draw.rs` and `cdm.rs` with tests. Each part records the draws again and runs the vertex stage again | As today for each submission: every part runs under the count and the budget. More submissions back to back, which amdgpu times one by one | 37, on any host, with O6 |
| O2 | Split a draw by primitive ranges into several submissions | S to M: the draws of these cases are already four renderings (GF52) | As today for each submission | With O6: 37 at the full budget, because each triangle is 2,048 pixels. Without O6: none. It bounds nothing for a primitive that covers the target, so it is a part of what O1 does |
| O3 | A fragment thread saves itself and goes on in a later submission, as #1912 does for a kernel | L and not exact: a fragment has no place of its own in a save area (overdraw, samples), the later draws of the same pixel must wait for it in every program of the render, and a record of about 1 KiB a fragment is 64 MiB at 256 by 256 and 2 GiB at 1920 by 1080 (`MAX_SAVE_BYTES` is 64 MiB) | As today for each submission | 37 if built. Not recommended |
| O4 | A larger budget for draws that write no shared memory | S | Higher: the budget is the only bound of the job's time, and what a draw writes does not change that time | 0: all 37 store (GF50) |
| O5 | Keep the refusal | none | none | 0. About 2,960 cases of the 61,631 of `spirv_assembly` at one in 80 (*est.*) |
| O6 | The count of the render alone bounds the steps of a draw: a thread's budget is `MAX_THREAD_STEPS`, not a share by pixels (GD28) | S: *est.* 150 lines, most of them tests | As today in steps: the same 2^32 for the render and the same 2^23 for a thread, which a render of 512 pixels may already take. New in practice: few threads that each run long (GU25) | 31 or 32 at the full budget: all but the 5 `vec4` insert cases, `clamp` at the edge. Fewer on a host whose budget shrank (GF54) |

O4 rests on a wrong reason. What a draw writes matters for running it a
second time, which GD30 uses, not for how long it may run.

**The decisions.**

- **GD28. The count bounds the render, and the share by pixels goes**
  (O6). `render_thread_budget` gives each counting thread
  `MAX_THREAD_STEPS`, for vertex and fragment programs alike. The render
  is refused when its count passes its limit (the words of #1908) or
  when one thread passes 2^23 steps (the words of #1889). A refusal by
  the count has taken the whole budget, which `next_budget` assumes, so
  the first cause of GF54 goes with the share. `MAX_RENDER_STEPS`,
  `MAX_THREAD_STEPS`, `SUBMISSION_BOUND_NS` and `next_budget` do not
  change. The debug line of a render gains its count of steps, which
  settles GU24.
- **GD29. A render past its budget runs in parts by screen regions**
  (O1). A part is a rectangle of the render area: whole rows when a row
  fits, else a run within one row, as `cdm::part` cuts a launch. Each
  part is the job's renderings as they are today, with the render area
  and every scissor cut to the rectangle. In this design each part was one
  submission. Since G2120 (card #3561) up to 128 parts share one on a
  device with `VK_EXT_conditional_rendering`. The host
  images of the attachments stay between the parts. The background
  program runs in each part for its rectangle, as the hardware runs it
  for each tile (GF55), and the write-back to guest RAM runs once, after
  the last part. Every fragment of the render runs in exactly one part,
  and the draws of one pixel keep their order. Each submission runs under
  the count and the budget of GD28, and its device time sizes the next
  budget as any render's does. The host's queries of a render are taken
  for each part and added. At most `MAX_RENDER_PARTS` submissions of
  parts a job (GQ14, G2211), then the refusal by name.
- **GD30. When a render is split, and how its parts are sized.** The
  steps a render needs are not known before it runs, and a fragment that
  has stored cannot run again. So there are two cases, told by
  `Interface::stores` of the fragment programs.
  - No fragment program of the render stores: the render runs whole
    first, as today. When the count refuses it, nothing of it has
    reached guest RAM, because the write-back has not run. It then runs
    again in parts. A render that passes today costs nothing more.
  - A fragment program stores (the 37): the render runs in parts from
    the start and no part runs twice. The first part is as many pixels
    as the budget holds at `MAX_THREAD_STEPS` each (512 at the full
    budget), so the count cannot refuse it without overdraw.
  - In both cases each next part is sized from a new word of the status
    buffer, the most steps one thread of the render has taken so far (an
    atomic maximum beside the add of the count, once a chunk): as many
    pixels as the budget holds at twice that, and at most eight times
    the pixels of the part before, as `cdm::next_part` grows a launch.
    For the heaviest of the 37 that is 512 pixels, then about 2,000
    pixels a part: about 33 submissions (*est.*).
  - A part that the count still refuses ends the job with the refusal by
    name, as today (GR26).
- **GD31. What is not split.** A render with a vertex program that
  stores (GZ18b, `Plan::resumes_before`): its vertex stage would store
  once for each part. A render whose only counting programs are vertex
  programs: regions do not divide vertex work. A thread past
  `MAX_THREAD_STEPS`: no fragment thread goes on in a later submission
  (O3). Each keeps the refusal by name. O2 is not built: GD29 covers it.
  A bound read from the program, the constant passes of GF50, would size
  the parts with no first part and no guess. It needs an analysis of
  loops in the machine code that the translator does not have, and is
  left out until a case needs it.

**The risks.**

- **GR25. Few threads that run long** (GD28). Under the share, a render
  of many pixels gave each thread a short run. Under GD28 a draw of a
  few thousand fragments may run each to 2^23 steps. The steps are
  within both bounds, but the time of such a render on RADV is not
  measured (GU25). The rate rule answers it after the first refusal,
  not before.
- **GR26. A split render that ends refused has stored in part** (GD30).
  The parts before the refused one have run their stores, and no
  attachment is written back. Today's refusal is the same: the threads
  that finished have stored. It happens when the heavy fragments lie in
  a region that a part reaches after it grew on light ones. No render
  that passes whole under GD28 can fail this way, because a part is
  never given fewer steps than the whole render had.
- **GR27. A region is not a tile of the host.** The picture must be the
  same as the whole render's at the edges of a part: derivatives of a
  quad that the edge cuts, multisampling, wide lines and points
  (GU26). And one guest job holds the vCPU thread and the host GPU for
  the sum of its parts (GU27, GQ14).

**The unknowns.**

- **GU24.** The steps and the fragments of each of the 37, which GF51
  and GF53 estimate. GZ31s prints the count and records them.
- **GU25.** The device time on RADV of a render that takes its whole
  budget in about 8,000 threads, and of one thread of a draw at 2^23
  steps. GZ31s measures both, on lavapipe first and then once on
  `renderD129` under the lock, if GQ15 allows it.
  Card #2161 measured a thread of a draw whose steps are loads through
  the address table (section GZ32j of [the report](gz31-report/GZ32j.md)): 85.7 ms at
  2^23 steps on RADV's device, the rate of the integer loop of GZ32i
  because `MEMORY_STEPS` weighs each access, so the bound holds and no
  budget changed. On RADV most renders of a fragment loop with a live
  load ended at once with their pixel 0 (L5 there), which is open.
- **GU26.** Whether a render in parts gives the same bytes as the whole
  render on lavapipe and on RADV. GZ31t tests it first.
- **GU27.** How long the guest's driver waits for a render job. The
  looping launches of GZ27j ran 41 submissions of about 90 ms each in
  one job, 3.7 s, and passed. GZ31t reads the kernel driver for the
  limit (D3).
- **GU28.** How the parts combine with what a job already repeats: the
  probe of a computed texture (GZ24), the draws issued one primitive at
  a time (`MAX_SPLIT_PRIMITIVES`) and the renderings that resume
  (GZ30a). GD29 repeats each inside its part. GZ31t names what it
  cannot repeat and leaves it refused.
  Card #3648 (G2511): a probe over more than 65,536 pixels runs in parts too.
  Its parts add their keys to one set.

**The cards**, in the form of the GZ table. The rules of the GZ table
hold, with the lines of GR9 and MD15. No test asserts a time.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ31s | asahi GPU: the count of a render alone bounds the steps of its draws | GD28: the thread budget, the two refusals, the count in the debug line. GU24 and GU25. The 37 cases run again by name in the lavapipe container with the debug lines. One check on `renderD129` under the lock if GQ15 says so: the looping draw's tests and the cases that GU25 names, with the device time of each render. | Tests: a draw of few fragments whose loop passes the old share and fits the render is drawn, and one past the count is refused by name, on the executor and on a device. `cdm_tests.rs` for the budget. A table of the 37: fragments, steps, device time, result, with the number that passes at the full budget beside the 31 or 32 of this design. | S | none | none |
| GZ31t | asahi GPU: a render past its budget runs in parts by screen regions | Only if GQ16 says so. GF55 and GU26 first, then GD29 to GD31: the parts as values before the submission (`cdm.rs`), the word of the most steps of a thread, the two cases of GD30, the queries added, `MAX_RENDER_PARTS`. GU27 and GU28. | Tests: the parts of a render cover each pixel once at every size and budget. A render in parts gives the bytes of the whole render for a scene with a cut quad, a multisampled target and a wide line. A storing fragment loop past the budget stores each element once. The 37 again in the lavapipe container, each pass or its first line named, at the full budget and at a budget a tenth of it (`set_step_budget`). | M | GZ31s | none |

**Recommendation.** Card GZ31s now: O6 is small, changes no bound of a
submission, removes the cause that makes 34 cases depend on the host
(GF54), and by GF53 clears 31 or 32 of the 37 at the full budget. Card
GZ31t after GZ31s has measured GU24 and GU25, for the cases whose render
is past the budget and for hosts whose budget shrank. Do not build O2,
O3 or O4.

- **GQ14. How long may one guest job hold the host GPU?** A split render
  takes up to 100 ms on the device for each part. O1: at most 4,096
  parts, as `MAX_RESUMES` of #1912 allows a kernel, about seven minutes.
  O2: at most 1,024 parts, under two minutes. O3: at most 64 parts,
  about six seconds, which still holds the 37 at the full budget.
  Recommended: O2. Only the operator can weigh a guest that holds the
  GPU against a refused job.
  **Answered by the operator (2026-12-13, via the overseer) for card
  #2165: O1, `MAX_RENDER_PARTS` = 4,096**, about seven minutes of the
  host GPU for one guest job at most. GU27 of section "GZ32l (design row
  GZ31t)" of [the report](gz31-report/GZ32l.md) notes that the guest's wait and the model's
  own `JOB_TIMEOUT_NS` end a job long before that.
  Card #2172 (GZ32m): the seven minutes do not exist under any limit,
  and the answer is asked again as a time in GQ17 and GQ18 of the
  subsection "The time of a job that runs in parts, and a part the
  count refuses".
- **GQ15. May GZ31s use the GPU of helios once?** The rules of this card
  allow the GPU only where a card says so, and the time of a render at
  its whole budget on RADV was never measured (GU25, R1 of GZ31q).
  O1: yes, one check on `renderD129` under the lock, after lavapipe, as
  #1908 did. O2: no, lavapipe only, and GR25 stays open. Recommended:
  O1.
  **Decided by the board lead for card #2135 (GZ31y, design row GZ31s):
  O1.** The check was not run: the card allowed it only once every
  render stayed under `SUBMISSION_BOUND_NS` on lavapipe, and none of the
  37 did (108 ms to 1,432 ms, Y7 and Y8 of the section "GZ31y (design row
  GZ31s)" of [the report](gz31-report/GZ31y.md)). No case ran on the host GPU, so GU25 on
  RADV is still open.
  Card #2142 ran the 37 on `renderD129` (section GZ32a of
  [the report](gz31-report/GZ32a.md)): a render at its whole budget took 54.5 ms to 75.3 ms
  on RADV's device, 30 pass and 7 are refused by the count, and GU25's
  second half, one thread at 2^23 steps, is still not measured.
  Card #2157 measured it (section GZ32i of [the report](gz31-report/GZ32i.md)): one
  thread of a draw at 2^23 steps of integer arithmetic took 86 ms to
  89 ms on RADV's device, under `SUBMISSION_BOUND_NS`.
- **GQ16. Is GZ31t built?** O1: yes, after GZ31s. O2: no, the refusal
  stays for a render past its budget: 5 or 6 of the 37, about 400 to 480
  cases of the list (*est.*), and more on a host whose budget shrank.
  O3: decide on the table of GZ31s. Recommended: O3.
  **Decided by the board lead for card #2165: O1, GZ31t is built.** The
  board calls the row GZ32l, because it used GZ31t for #2126: section
  "GZ32l (design row GZ31t)" of [the report](gz31-report/GZ32l.md).

### The time of a job that runs in parts, and a part the count refuses

This subsection is the design of card #2172 (the board's row GZ32m), for
P11 and P12 of section "GZ32l (design row GZ31t)" of [the report](gz31-report/GZ32l.md). It
is a design: it adds no model code and creates no card. The codes
continue those of this document: `GF56` to `GF61`, `GD32` to `GD34`,
`GR28` and `GR29`, `GU29` to `GU31`, `GZ32n` and `GZ32o`, `GQ17` and
`GQ18`. `A1` to `A5` and `B1` to `B4` are the options of this subsection
only. Read for facts under D3, nothing copied: of AsahiLinux/linux,
branch `asahi` at `201be96df565`, `drivers/gpu/drm/asahi/queue/mod.rs`,
`gpu.rs` and `workqueue.rs`. Of this repo: `queue.rs`, `cdm.rs`,
`vulkan.rs` and `vulkan_kernels.rs` of `apple/agx`, `apple/agx.rs`, and
`apple.rs` of the VMM. Nothing was run for this card. *Measured* here is
read from the tables of GZ32l, which that card measured. *Read* is read
from the source named, on this card. *From memory* is neither.

**Three assumptions of the card are not exact.**

- The card asks what each limit means "for a guest that holds the shared
  GPU". `JOB_TIMEOUT_NS` holds nothing back. The model reads the clock
  after the renderer has returned (GF56), so a job past the limit has
  already run whole on the host. The limit decides only which answer a
  finished job gets. No value of it, 2 s or 100 s, shortens the time a
  guest job runs on the host GPU by one part. Only a check between the
  submissions can do that, and the model has none (A5, GD32).
- The card lists "count device time only" as a way out for the 7 jobs of
  P11. It clears none of them: their device time alone is 2.08 s to
  3.23 s (GF59).
- The card asks to state that 4,096 parts cannot fit any of the limits.
  That holds for parts of the length that GQ14 assumed, and not for
  every part: 4,096 parts fit 100 s when a part takes under 24.4 ms on
  the host, and measured parts are 2.9 ms to 67 ms on average (GF60).
  What cannot happen under any limit is the "about seven minutes" of
  GQ14's answer.

**The facts.**

- **GF56. `JOB_TIMEOUT_NS` is checked after the job** (*read*,
  `queue.rs`). `Engine` reads its clock, calls `Renderer::run`, reads
  the clock again, and answers `Timeout` when the renderer gave `Ok` and
  the difference is past 2 s. The clock is the host's monotonic time
  (`apple/agx.rs`, `host_clock`). The time holds everything the renderer
  does for the job: the translation of its programs, the host driver's
  pipelines, every submission and the write-back. The write-back to
  guest RAM has run when the answer is chosen. The constant's own
  comment marks it *est.*: "longer than any job of GS1's proof". The
  only other source of `Timeout` is a lost host device
  (`RenderError::Lost`).
- **GF57. What `Timeout` does in the guest** (*read*, `gpu.rs` and
  `workqueue.rs`). `handle_timeout` prints an error block to the kernel
  log, marks the pending events failed with `WorkError::Timeout`, which
  the job reports as `ETIMEDOUT`, and calls `recover`, which resumes the
  halted firmware. The job then retires with that error (the model's
  side: GZ4, the header of `queue.rs`). What Mesa does with a job that
  ended in `ETIMEDOUT` was not read. *Measured*: the 7 jobs of P7 that
  got `Timeout` passed their case, and four of the five of F5 of
  `GZ27-REPORT.md` did. One of F5 failed, and its cause is not traced.
- **GF58. The guest's own limit is 100 s, and its clock is the host's**
  (*read*). `queue/mod.rs` makes each queue's DRM scheduler with a
  timeout of 100,000 ms. `timed_out` logs that "things will probably
  break", carries the comment "FIXME: Handle timeouts properly" and
  returns `NoDevice`. The guest's counter follows host time
  (`apple.rs`, `Clock::host`), so the 100 s run while the model works on
  the job. The model runs a job inside the doorbell message of the
  guest (`apple/agx.rs`, `receive`), on the vCPU thread that sent it
  (GR27), so that vCPU runs no guest code for the whole job. Linux
  warns of a CPU that does not schedule after about 20 s (the soft
  lockup watchdog and the RCU stall warning, *from memory*, and both
  depend on the guest kernel's configuration). Whether the other vCPUs
  run during a job was not read (GU30).
- **GF59. The 7 jobs of P11 by device time** (*measured*, the lavapipe
  table of GZ32l). At the full budget 3 jobs passed 2 s on the host
  (2.08 s to 2.43 s): their parts took 2,076.9 ms, 2,206.9 ms and
  2,331.2 ms on the device. At a tenth of the budget 4 did (2.37 s to
  3.29 s): 2,292.6 ms, 2,924.3 ms, 3,093.6 ms and 3,231.4 ms. On
  lavapipe the device time is the job. On RADV the two differ in one
  job only: the first case's render pass took 1,528.1 ms on the host
  for 308.0 ms on the device, the start-up of the host driver (A5 of
  GZ32a). No job passed 2 s on RADV, the heaviest at 1.87 s.
- **GF60. The length of a part** (*measured*, the same tables). The mean
  device time of a part, the job's device time over its parts: on
  lavapipe at the full budget 19 ms to 67 ms for the 7 (66.9 ms:
  2,206.9 ms in 33 parts), at a tenth 2.9 ms to 6.3 ms (2.9 ms:
  1,482.6 ms in 512 parts). On RADV at the full budget 9 ms to 28 ms
  (P9). The longest part on lavapipe took 256.8 ms, and 239.1 ms among
  the 7: `SUBMISSION_BOUND_NS` (100 ms) is what `next_budget` aims at
  after a refusal, and nothing holds a part to it. The longest on RADV
  took 56.1 ms.
- **GF61. What the limits allow, in parts.** The arithmetic of GF58 to
  GF60:

  | Limit | Parts of 100 ms (GQ14's part) | Mean part that lets 4,096 fit | 4,096 parts at the measured means |
  |---|---|---|---|
  | 2 s (`JOB_TIMEOUT_NS`) | 20 | 0.49 ms | never: 11.9 s at 2.9 ms |
  | 20 s (a vCPU that does not schedule, *from memory*) | 200 | 4.9 ms | only the shortest parts, lavapipe at a tenth of the budget: 11.9 s to 25.9 s |
  | 100 s (the guest's scheduler) | 1,000 | 24.4 ms | 11.9 s to 25.9 s at a tenth, 37 s to 115 s on RADV, 78 s to 274 s on lavapipe at the full budget |
  | none (4,096 parts of 100 ms) | 4,096 | 100 ms | 409.6 s |

  The most parts a measured job took is 768 (P5), in 2.29 s of device
  time. A render of 4,096 parts at the full budget would count about
  4,096 times 2^31 steps (*est.*, the parts being sized to half the
  budget): 8.8 million million steps, 560 times the heaviest of the 37.

**What bounds a job today.** In order of the time at which each ends it:

1. One submission: the count and the budget (GD28), which aim at 100 ms
   on the device and reached 256.8 ms on lavapipe (GF60).
2. 2 s on the host: nothing ends. The job gets `Timeout` when it is
   done (GF56).
3. About 20 s: the guest may warn of a stalled CPU (GF58, *from
   memory*).
4. 100 s: the guest's scheduler gives the job up while the model still
   runs it (GF58). The model then answers a job that the driver no
   longer waits for. This is the last limit under which the guest still
   works, and no part of the model knows of it.
5. `MAX_RENDER_PARTS` (4,096 submissions of parts, one part in each
   when this was measured) and `MAX_RESUMES` (4,096
   submissions of one part of a launch): the only bounds that stop a
   job on the host. In time they are 12 s to 980 s for a render (2.9 ms
   to 239 ms a part), so they bound no time.

**So the real cap, stated plainly:** today a guest job may run on the
host until its 4,096 parts are done, however long they take, and the
guest's driver has given the job up after 100 s. The operator's answer
to GQ14 (O1, 4,096 parts) was given for "about seven minutes of the host
GPU for one guest job at most". That bound does not exist: at the part
of 100 ms that GQ14 assumed, the guest gives up at part 1,000, and
`Timeout` is answered from part 20 on. A job that is to end well must
end within 100 s of host time, less the guest's own time, and within
about 20 s if the guest is to stay silent.

**The options for `JOB_TIMEOUT_NS`** (the question (a) of the card).

| Option | What it is | For a guest that holds the shared GPU | For GQ14's 4,096 parts | The 7 of P11 |
|---|---|---|---|---|
| A1 | Keep 2 s, checked after the job | No effect: the job has run (GF56) | `Timeout` from about part 20 of 100 ms on. The count stays the only stop | 7 get `Timeout` with right bytes, as today |
| A2 | Raise it toward the guest's 100 s, checked after the job | No effect | `Timeout` only for a job that the guest has almost given up | 0 get `Timeout` |
| A3 | Count device time only, 2 s | No effect | As A1 | 7 get `Timeout`: their device time is past 2 s (GF59). It would spare a job whose time is the host driver's start-up, which is one job of RADV's table, under 2 s already |
| A4 | Tie it to the count: `MAX_RENDER_PARTS` times `SUBMISSION_BOUND_NS`, 409.6 s | No effect | Never `Timeout`. Past the guest's 100 s (GF58), so the limit could never be reached by a guest that works | 0 get `Timeout` |
| A5 | A deadline of the job, checked between its submissions (GD32) | The first bound in time that the model has: a job past the deadline stops, at most one submission late | The count stays as the second bound. A job is stopped by the deadline first unless its parts are short (GF61) | 0 get `Timeout` at a deadline of 10 s: the longest job took 3.29 s |

A1 to A4 move the same number, and none of them bounds anything on the
host. A2 alone would remove what P11 reports, and would leave the guest
with no answer before its own 100 s. A5 is the only option under which
the answer to GQ14 means a time.

**The options for GR26** (the question (b) of the card). GR26: a part
sized on light pixels reaches heavy or overdrawn ones, the count refuses
it, and the job ends refused with the stores of the parts before it
made. *Measured*: no render of the 37 was refused in a part, at the full
budget or at a tenth (P5). Two tests of overdraw show it, sixteen layers
over the same pixels (P4). How many cases of the test tree meet it is
not known (GU29).

| Option | What it is | Cost | What it leaves |
|---|---|---|---|
| B1 | Accept the refusal by name, as today | none | GR26 as it stands |
| B2 | A render that no fragment program stores (`AfterRefusal`) runs again from the start in smaller parts when a part is refused (GD33) | S: *est.* 150 lines with tests. The reload of the targets and the host images exists, for the refusal of the whole render | A render whose fragment programs store. More time for the same job, which the deadline of GD32 bounds |
| B3 | A render that stores (`FromTheStart`) grows its parts more slowly while the parts so far counted few steps: at most twice the part before, not eight times | S: *est.* 60 lines with tests | Lowers the chance and removes no case: a heavy region after a light one is still refused, later. More parts for every render with an empty region. No measured case needs it |
| B4 | A copy of each part's region before the part, so that a refused part alone runs again | M, and the copy is paid by every part of every render in parts | Nothing more than B2 for a render that does not store. It cannot help one that stores: a fragment that has stored cannot run again (GD30), and no thread goes on in a later submission (O3 of GD31) |

**The decisions.**

- **GD32. A job has a deadline in host time, and it is checked between
  submissions** (A5). `JOB_DEADLINE_NS` replaces `JOB_TIMEOUT_NS`. The
  renderer notes the time at the start of `run`. Before each submission
  after the first of a job, the next part of a render (GD29) and the
  next submission of a launch (its parts and its resumes, #1912), it
  compares the time. Past the deadline it runs no further submission
  and returns a new `RenderError::Late`, which `queue.rs` answers with
  `Timeout`, the firmware's answer to a job that runs too long (the
  words of `RenderError::Lost`). No write-back has run, as for a
  refusal. For a render that stores, the parts before have stored: that
  is GR26's state, with the same reason (GR28). A job that returns `Ok`
  is answered `Ok`, whatever it took: the check after the job goes, with
  one line in the log when the job ended past the deadline. That can
  happen only for one submission, the first or the last, which nothing
  can stop. So the deadline is exact to one submission, and `Timeout`
  is never the answer to a job whose bytes are in guest RAM.
  `MAX_RENDER_PARTS` and `MAX_RESUMES` do not change (GQ18).
  `SUBMISSION_BOUND_NS`, `next_budget` and the sizes of the parts do
  not change. The value of the deadline is GQ17, recommended 10 s.
- **GD33. A render that stores nothing runs again when one of its parts
  is refused** (B2). Today `again` allows one new start, from whole to
  parts. With GD33 a refusal in a part starts the render again too: the
  targets, the depth and stencil and the host images are loaded again,
  which the first new start already does, and the parts are sized from
  the most steps of one thread so far, which the refused part has
  raised, at a divisor that doubles with each start (twice the most,
  then four, eight and sixteen times), the first part divided the same
  way. At most `MAX_RENDER_STARTS` = 4 starts in parts, which holds the
  sixteen layers of the tests, then the refusal by name. Nothing of a
  refused start reaches guest RAM, and the host's queries are reset
  with each start. The deadline of GD32 runs over all the starts.
- **GD34. A render that stores keeps the refusal** (B1). Its line gains
  the parts that ran and stored before the refused one. B3 and B4 are
  not built. B3 is left until GU29 names a case.

**The risks.**

- **GR28. A job stopped by the deadline has stored in part.** As GR26,
  for a render or a launch that stores. The guest sees `Timeout` and
  memory that part of the job wrote. On the hardware a job the firmware
  stops for its time leaves the same (*from memory*, not measured).
- **GR29. A deadline below a job that used to pass.** A job that today
  takes longer than the deadline and passes with `Timeout` (GF57) is
  stopped and fails. At 10 s no measured job is near: 3.29 s on
  lavapipe, 1.87 s on RADV, and the 41 submissions of GZ27j 3.7 s. The
  jobs of F5 are known only as "past 2 s" (GU31).

**The unknowns.**

- **GU29.** Which cases of the test tree end with a part refused by the
  count (GR26). None of the 37. GZ32o counts the refusals in the lists
  it runs.
  Card #2195 (GZ32v, design row GZ32o) ran the 37 only, at the full
  budget and at a tenth: none was refused in a part (I5 of section
  "GZ32v (design row GZ32o)" of [the report](gz31-report/GZ32v.md)).
- **GU30.** Whether the guest's other vCPUs run while one is held in a
  job, and at what length of a job the guest warns of a stalled CPU.
  GZ32n reads the first from the VMM and measures the second on
  lavapipe with a pinned small budget, by the kernel log of the guest.
  Card #2194 (GZ32u) answers both: GF62 and GF65 of the subsection
  "The thread a job runs on, and the vCPU it holds". The other vCPUs
  run, and the guest's kernel prints a stall at 21 s.
- **GU31.** The host time of the five jobs of F5 (a copy of 16 MiB).
  GZ32n measures them on lavapipe before the deadline is fixed.

**The cards**, in the form of the GZ table. The rules of the GZ table
hold, with the lines of GR9 and MD15. No test asserts a time: the tests
of the deadline pin it, as `set_step_budget` pins a budget.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ32n | asahi GPU: a job has a deadline that is checked between its submissions | GD32: `JOB_DEADLINE_NS` in `queue.rs`, `RenderError::Late`, the check before each part of a render (`vulkan.rs`) and before each submission of a launch (`vulkan_kernels.rs`), the check after the job removed, a setter that pins the deadline for tests. GU30 and GU31. *Est.* 250 lines with tests. | Tests: at the engine, a job whose renderer returns `Ok` after 3 s of the test's clock retires with no `Timeout` (the test of `tests.rs` that expects `Timeout` today, turned), and one whose renderer returns `Late` gets `Timeout` and retires after the resume. On a device, with the deadline pinned to zero: a render in parts stops after its first part with `Late` and nothing of it is in guest RAM, and a launch that resumes stops after its first submission. The 37 again in the lavapipe container at the full budget and at a tenth: 37 pass and no line says `Timeout`. The five cases of F5 with their host times. | S | none | none |
| GZ32o | asahi GPU: a render that stores nothing runs again when a part is refused | GD33 and GD34: the new starts in `vulkan.rs`, the divisor and `MAX_RENDER_STARTS` as values in `cdm.rs`, the line of GD34. GU29. *Est.* 200 lines with tests. | Tests: `cdm_tests.rs` for the sizes of each start. On a device: a looping draw under sixteen layers of overdraw that stores nothing, refused in a part today, is drawn with the bytes of the whole budget; the storing loop under the same overdraw keeps the refusal, and its line names the parts that stored. The two tests of overdraw of P4 change with it. The 37 again on lavapipe: 37 pass. | S | GZ32n | none |

**Recommendation.** Card GZ32n now, with the deadline that GQ17 gives.
It removes what P11 reports, gives the model its first bound in time for
a job, and makes the answer to GQ14 mean what the operator was told.
Card GZ32o after it: it is small and exact for the renders that store
nothing, and no measured case needs it, so it may wait behind any row
that clears cases. Do not build A3, A4, B3 or B4.

- **GQ17. How long may one guest job run on the host before the model
  stops it?** This is GQ14 asked again with the facts of GF56 to GF61:
  the answer in parts gave no time. O1: 2 s, today's number, now a
  stop: 3 of the 37 fail on lavapipe at the full budget and 4 at a
  tenth, and the heaviest on RADV is 0.13 s under it. O2: 10 s: three
  times the longest measured job, half of what a guest tolerates of a
  held CPU (GF58, *from memory*), 100 parts of 100 ms. O3: 30 s: 300
  parts of 100 ms, past the guest's warnings if GU30 confirms them.
  O4: 90 s, the guest's 100 s less a margin: the most that any guest
  can use, 900 parts of 100 ms, with the host GPU and one vCPU held
  for a minute and a half by one job. Recommended: O2. Only the
  operator can weigh a guest that holds the GPU against a stopped job.
  **Decided by the operator (2026-12-13, for card #2196): O2, 10 s.**
  `JOB_DEADLINE_NS` in `queue.rs` is 10,000,000,000. The board calls
  the row GZ32w, because it used GZ32n for #2174: section "GZ32w
  (design row GZ32n)" of [the report](gz31-report/GZ32w.md).
- **GQ18. Does `MAX_RENDER_PARTS` stay 4,096 under the deadline?** The
  operator's answer to GQ14 stands as given, and its reason, seven
  minutes, does not (GF61). O1: keep 4,096 and `MAX_RESUMES` as second
  bounds: no code changes, and under a deadline of 10 s they end a job
  first only when its parts average under 2.4 ms. O2: lower both to
  what the deadline holds at 100 ms a part (100 at 10 s): a second
  bound close to the first, which would refuse the jobs of 257 to 768
  short parts that pass today at a tenth of the budget (P5).
  Recommended: O1, a confirmation only.
  **Decided by the board lead for card #2196: O1.** `MAX_RENDER_PARTS`
  and `MAX_RESUMES` stay 4,096, a second bound under the deadline.

### The thread a job runs on, and the vCPU it holds

This subsection is the design of card #2194 (the board's row GZ32u), for
Q5 of section GZ32o of [the report](gz31-report/GZ32o.md) and for GU30. It is a design: it
adds no model code and creates no card. The codes continue those of this
document: `GF62` to `GF69`, `GD35` and `GD36`, `GR30` to `GR32`, `GU32`
and `GU33`, `GZ32x` and `GZ32y`, `GQ19`. `C1` to `C5` are the options of
this subsection only. The board calls the row of GD32 GZ32w (#2196) and
that of GD33 GZ32v (#2195), and the operator answered GQ17 with O2: the
deadline of a job is 10 s (2026-12-13, on card #2196). Read for facts
under D3, nothing copied: of AsahiLinux/linux at the tag `asahi-7.3.4-2`,
`drivers/gpu/drm/asahi/mmu.rs`, `channel.rs`, `gpu.rs` and
`queue/mod.rs`. Of this repo: `apple/agx.rs`, `apple/agx/queue.rs`,
`apple/agx/uat.rs`, `apple/asc.rs` and `apple/mailbox.rs` of the devices,
and `apple.rs`, `apple/cpu.rs`, `bus.rs`, `vm.rs`, `vcpu.rs` and
`vcpu/emulated.rs` of the VMM. *Measured* here is read on this card from
the kept logs of card #2175 on helios (`b2175/results`, 36 files, the
run of section GZ32o) and from the configuration of the guest kernel
that run booted. Nothing was run for this card. *Read* is read from the
source named, on this card. *From memory* is neither.

**Three statements of the card are not exact.**

- "The guest logged 63 GPU timeouts" is listed as an effect of the held
  vCPU. It is not one. Each of them is the model's own answer `Timeout`
  to a job that took more than 2 s (GF56): the logs hold 64 lines "took
  N ns on the host" and 63 "GPU timeout" blocks (*measured*). GD32
  removes them on any thread. Of Q5 only the RCU stall comes from the
  held vCPU, and it happened once.
- "Binding_model's slowest, 17 to 32 s" are times of cases, not of jobs.
  The jobs (*measured*): the longest took 26.83 s, the next 15.78 s and
  12.03 s, and no other passed 10 s. Seven passed 5 s.
- "The renderer runs on the thread of the vCPU that rang the doorbell"
  holds for every measured job (64 of 64 lines name a vCPU thread, five
  different ones) and not by construction (GF63). And what the vCPU is
  held for is one call into the firmware, which can run more than one
  job (GF64).

**The facts.**

- **GF62. GU30: the other vCPUs run during a job** (*read* and
  *measured*). Each vCPU is a host thread of its own (`vcpu.rs`,
  `vcpu-N`), and the emulator runs the cores side by side
  (`vcpu/emulated.rs`, `vcpu/guest_bus.rs`). The bus looks a device up
  under its region lock and calls it outside that lock, and each device
  has a mutex of its own (`bus.rs`). So a job blocks only who needs the
  mutex of the GPU's ASC. *Measured*: during the job of 26.83 s on
  `vcpu-4`, CPU 7 of the guest found the stall of CPU 4 and printed it,
  5.8 s before the job ended.
- **GF63. Where a job runs** (*read*). The doorbell is a message in the
  ASC's mailbox. The write of the mailbox register calls `Asc::pump`
  under the ASC's mutex, which calls `Firmware::receive`, which runs the
  job engine (`Engine::run`), which calls `Renderer::run` inside the
  start operation of the job's microsequence (`queue.rs`, `start`). All
  of it is on the thread that made the write. `Firmware::poll` runs the
  engine too, when a queue waits: after the driver's `resume`, behind a
  barrier, or when the handoff lock was not to be had. `poll` is called
  by every access of a mailbox register and by the machine's poll, on
  the thread `machine-events`, every millisecond (`apple.rs`, `poll`).
  So a job can also run on `machine-events` or on a vCPU that only read
  the mailbox.
- **GF64. One call runs every job that is ready** (*read*, `queue.rs`,
  `Engine::run`). It walks every queue with work until none moves. A
  vertex job and its fragment job, or the jobs of two contexts, run in
  the same call. The deadline of GD32 is of one job. So the time one
  mailbox write holds its vCPU has no bound in the model, also with
  GD32: it is 10 s and one submission for each job the call runs.
- **GF65. The held vCPU takes no interrupt** (*measured* and *read*).
  The backtrace of CPU 4 is in the scheduler's work item
  (`drm_sched_run_job_work`, `run_job` of `gpu.rs`,
  `apple_rtkit_send_message`, `apple_mbox_send`), at the first
  instruction after `_raw_spin_unlock_irqrestore`: the driver writes the
  mailbox under a spinlock with interrupts off. The vCPU is inside the
  device for the whole call, so it runs no instruction and takes no
  interrupt, and the guest's RCU waits for it. The guest's kernel has
  `CONFIG_RCU_CPU_STALL_TIMEOUT=21` and `CONFIG_HZ=250`: the stall was
  printed at 5,252 ticks, 21.0 s. The kernel has no soft lockup
  detector configured, and the logs hold no such line and no line of
  the scheduler's 100 s (GF58). So the guest is silent while one call
  stays under 21 s, and GF58's "about 20 s" is now a measured 21 s for
  this kernel.
- **GF66. The machine's poll waits for the job** (*read*, `apple.rs`,
  `poll`). `machine-events` takes the ASC's mutex each millisecond
  (`poll_firmware`). During a job it waits there. Until the job ends
  nothing of that loop runs: the bytes of the serial console and of the
  agent's serial port in both directions, the deferred fast IPIs
  (`apple/cpu.rs`, `Cores::poll`), the watchdog, the xHCI's waiting
  transfers, the SMC's actions, the DCP's vertical blank and the start
  of a CPU. A vCPU that reads or writes a register of the GPU's ASC
  waits the same way: a second doorbell, a device control message, the
  interrupt handler of the mailbox.
- **GF67. The handoff lock is the firmware's for the whole job** (*read*,
  `queue.rs`, `job`, and `mmu.rs`). The model takes the firmware's side
  of the lock before the microsequence and gives it back after it, so
  through the renderer. The driver takes its side when it unmaps a
  mapping of a context that has a slot, when it binds a context to a
  slot and when it drops one (`mmu.rs`). Its `lock` is a loop with no
  sleep and no limit, under the mutex of the UAT. So a guest thread
  that does one of these during a job spins on its CPU until the job
  ends, and every other user of that mutex waits behind it. That thread
  can be preempted (`CONFIG_PREEMPT_LAZY=y`, *measured*), so it is not a
  stall. No log line shows this case. What the firmware of the hardware
  does with the lock during a render is not known.
- **GF68. How completion reaches the guest** (*read*). After the
  microsequence the engine writes the job's stamps and timestamps
  (`apply`) and notes the event slot. `with_engine` then writes one
  `Flag` message into the event channel (`send_events`), `receive` puts
  the receive doorbell on endpoint 0x20 (`rtkit.send_app`), and `pump`
  moves it into the mailbox, whose line raises the interrupt at the AIC
  (`mailbox.rs`, `set_irqs`). All of that is done when the doorbell
  write returns. The write returns no value. The driver does not use
  the return as a completion: `run_job` sends the message and returns,
  and the job's fence is signalled from the event (`gpu.rs`).
- **GF69. The driver waits one second for a control message** (*read*,
  `channel.rs` and `gpu.rs`). After a device control message
  (`Initialize`, `DestroyContext`, `RecoverChannel`) and after a flush
  request the driver polls the
  channel's read pointer for at most 1,000 ms and then fails with
  `ETIMEDOUT`. Today the model takes such a message inside the write
  that rings its doorbell, so the wait never runs out, whatever the
  write took. A model that queues the message behind a job of more than
  a second would break that.

**What a held vCPU costs today, and after GD32 at 10 s.**

| | Today | With GD32 at 10 s (GZ32w) |
|---|---|---|
| One job | no bound in time (GF61); 26.83 s *measured* | 10 s and one submission; the three jobs past 10 s end with `Timeout` |
| One doorbell write | no bound | no bound: 10 s for each job of the call (GF64) |
| RCU stall of the guest (21 s) | 1 in the run of GZ32o | none from one job; from two long jobs in one call |
| `machine-events` | waits for the job (GF66) | the same, up to 10 s a job |
| The driver's 100 s | not reached | not reached |

**The options.**

| Option | Where a job runs | What the doorbell write does | How completion reaches the guest | Cost | What it leaves |
|---|---|---|---|---|---|
| C1 | Where it runs today, bounded by GD32 | Returns after every ready job | As today (GF68), before the write returns | none | A vCPU held 10 s a job with interrupts off, GF64, GF66 |
| C2 | On `machine-events`: the write notes the doorbell, the machine's poll runs the engine | Returns at once | From the poll, as GF68 | S: *est.* 40 lines | The vCPU is free. `machine-events` is held instead, as it is today (GF66), and the ASC's mutex with it |
| C3 | The whole firmware on a thread of its own for each GPU: the write queues the message | Returns at once | The thread takes the ASC's mutex for the mailbox only | M: *est.* 500 lines with tests | A control message waits behind the job, past the driver's second (GF69) |
| C4 | The renderer on a thread of its own for each GPU; the engine stays in the ASC and keeps one job in flight (GD36) | Returns when the job is handed over, before it has run | The thread wakes the ASC, whose `poll` finishes the job as GF68 | M: *est.* 600 lines with tests | The handoff lock, held for the job as today (GF67) |
| C5 | More than one job at a time: a thread for each queue or job | Returns at once | As C4, for each job | L | Not possible as the model stands: the handoff names one current context, the barriers order the queues, and the renderer has one host device |

C2 moves the wait and removes none of it. C3 is C4 with a fault that C4
does not have. C5 solves what nobody measured. That leaves C1 and C4.

**The decisions.**

- **GD35. The machine's poll does not wait for the GPU, and a long call
  is named.** Two small changes that hold under C1 and under C4.
  `Peripherals::poll` takes the ASC's mutex with `try_lock` and skips the
  GPU when a call is inside it: the call that holds the mutex polls the
  firmware itself before it returns (`pump`), so nothing is lost
  (GF66). And `Firmware::receive` and `Firmware::poll` note the host
  time of a call that ran a job: past one second, one line at WARN
  gives the time, the count of jobs and the thread. That line is the
  measurement of GF64 in every later rerun, at no cost (GU32).
- **GD36. If the renderer moves, it moves as C4.** The parts, so that a
  card can be written from them:
  1. *The thread.* `Firmware` owns a thread `agx-render` behind a small
     seam with two forms: the thread, which the machine uses, and the
     call in place, which the tests of the devices keep. The renderer
     lives on the thread (`Renderer` is `Send` already). The host
     device then opens and works on one thread, where today it is used
     from whichever thread rang (five vCPU threads in GZ32o).
  2. *The job in flight.* At the start operation the engine hands the
     `Job` and the `UserVm` to the thread, keeps where it stands (the
     queue, the command, the place in the microsequence, the retire
     data) and returns. `Engine::run` starts no job while one is in
     flight, as it starts none while the firmware is halted. So jobs
     keep today's order, one at a time, and the handoff lock and the
     current slot stay the firmware's for the job, as today.
  3. *The doorbell write* returns when the job is handed over. A pipe
     doorbell during a flight records its queue and starts nothing. A
     device control message is taken at once: `DestroyContext` drops
     the queues of its context and moves the read pointer, inside the
     driver's second (GF69); its drop of the cached translations waits
     for the `UserVm` to come back, which the start of the next job
     does anyway. `RecoverChannel` retires its job at once, and the
     queue it frees runs after the flight. A flush request of the
     kernel's half is answered at
     once, one of a user context when the job is back (GR31).
  4. *Completion.* The thread puts the result and the `UserVm` into a
     slot it shares with the firmware and calls a waker that the
     machine gave: it takes the ASC's mutex and calls `poll_firmware`.
     `Firmware::poll` finds the result, runs the rest of the
     microsequence, writes the stamps, gives the handoff lock back,
     sends `Flag` and the receive doorbell and raises the interrupt:
     GF68's path, in GF68's order, from another thread. An interrupt
     line may be set from any thread (`vcpu/emulated.rs`). The
     machine's poll is the second way to the same call, a millisecond
     later at most.
  5. *The deadline.* GD32 does not change: the renderer notes its time
     at the start of `run` and checks it between submissions, on
     whichever thread it runs. The value stays GQ17's 10 s. Its reason
     changes: off the vCPU thread it bounds the host GPU and the
     guest's 100 s, and no longer a held vCPU.
  6. *Stopping a flight.* The place that checks the deadline also reads
     a flag. A stop of the ASC's CPU, a reset of the machine and the
     power domain going off set it, wait for the thread (at most one
     submission) and drop the result. A snapshot does not stop a job:
     `save` waits for the flight to end, so that a saved state never
     holds one and guest RAM is not written under the save (GU33).

**The risks.**

- **GR30. Two long jobs in one call pass 21 s under C1.** Each is
  inside its deadline and the guest prints a stall, which fails a run
  as T8 did. Whether a measured call ran two long jobs is not known:
  the log has the time of a job and not of a call. GD35's line gives
  the time of a call from then on.
- **GR31. C4 makes the guest's memory move under a job more often.**
  Today seven of eight vCPUs run during a job, and with C4 all eight.
  It is no new kind of input: every address and count the renderer
  reads has its bound (GR8). A flush request of a user context during
  a flight waits for the job's end, which can pass the driver's second
  (GF69). The driver sends none for the context of a running job
  before it has the handoff lock, which the firmware holds (GF67), so
  only a guest that does not behave as the driver read here meets it.
- **GR32. C4 changes the order of what a test sees.** A test at the
  device seam that expects the stamps when the doorbell write returns
  must wait for the event. The form of the seam that calls in place
  keeps the device tests as they are, and the tests at S1 already wait
  for the guest.

**The unknowns.**

- **GU32.** The longest time one call holds a vCPU once GD32 is in, and
  how many jobs it ran. GD35's line gives it in the next rerun of the
  sample on lavapipe, and on RADV at the next run there.
- **GU33.** Where a snapshot of the `apple` machine saves guest RAM
  relative to the devices. GZ32y reads it before it writes the wait of
  GD36 part 6.

**The cards**, in the form of the GZ table. The rules of the GZ table
hold, with the lines of GR9 and MD15. No test asserts a time.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ32x | asahi GPU: the machine's poll does not wait for a job, and a long call is named | GD35: `try_lock` on the GPU's ASC in `Peripherals::poll` (`apple.rs`), the time and the job count of a call in `Firmware::receive` and `poll` (`apple/agx.rs`) with the line past one second. GU32. *Est.* 60 lines with tests. | Tests: at the ASC, with a test renderer that waits for a channel: while a doorbell write is inside it on one thread, the machine's GPU step on another returns, and after the release the job's `Flag` is in the event channel. With the test's clock, a call that runs two jobs of 3 s gives one line that names 6 s and two jobs, and a call of 0.5 s gives none. | S | none | GZ32w |
| GZ32y | asahi GPU: the renderer runs on a thread of its own | Only if GQ19 says so. GD36, parts 1 to 6: the seam and the thread (`apple/agx.rs`), the job in flight and the messages during it (`queue.rs`), the waker (`apple/asc.rs`, `apple.rs` of the VMM), the flag beside GD32's check (`vulkan.rs`, `vulkan_kernels.rs`), the wait of `save`. GU33. *Est.* 600 lines with tests. | Tests: at the engine, with a renderer that waits: when the doorbell write has returned, no stamp is written, no `Flag` is sent and the handoff names the job's context; a second pipe doorbell starts nothing; a `DestroyContext` of another context moves the read pointer during the flight; after the release and one poll the stamps, the `Flag` and the receive doorbell are there and the second job starts. A stop of the ASC's CPU during a flight leaves no stamp and no event. `save` during a flight returns a state with no job in flight. At S1 the tests of the Apple GPU pass unchanged, and the line of a job names `agx-render`. The 37 again in the lavapipe container: 37 pass, and no line of GD35 names a vCPU. | M | GZ32w, GZ32x | none |

**Recommendation.** Card GZ32x now: it is small, it frees the serial
ports, the agent's channel and the rest of the machine's poll from the
GPU, and it measures what is left. Keep C1 for the renderer until that
measurement or a goal asks for C4. With the deadline at 10 s the one
failure that the held vCPU caused cannot come from one job, the other
seven vCPUs run (GF62), and on RADV no job of the 37 passed 1.87 s. C4
is right in kind and costs a size M in the files that most GPU cards
change, with a job in flight, a stop and a wait in the snapshot to keep
correct from then on. It is worth that when a call is measured past
15 s (three quarters of the guest's 21 s) in a rerun, or when a guest
desktop that stays smooth under a slow job becomes a goal. Do not build
C2, C3 or C5.

- **GQ19. Is GZ32y built?** O1: yes, after GZ32w and GZ32x: no vCPU is
  held by a job again, for a size M now. O2: when GZ32x's line shows a
  call past 15 s in a rerun, or when the operator names the smooth
  desktop as a goal: until then C1 with the deadline. O3: no, C1 for
  good, and GR30 is accepted. Recommended: O2. Only the operator can
  weigh a size M against a failure that the deadline has made rare.
  **Answered on 2026-12-25 by card #3182**, which orders the thread for the
  desktop of macOS (O2's second case). It is built as GD36, and
  `hv/docs/plans/phase-macos-m1/reports/card-3182.md` names what differs.

### Rung 3 of GD18: a descriptor offset computed from a loaded value

This subsection is the design of card #2260 (the board's row GZ33v), for
K1 and K2 of section GZ33n of [the report](gz31-report/GZ33n.md), with
O1 to O6 of [GZ32t](gz31-report/GZ32t.md) and Z9 of GZ31z. It is a
design: it adds no model code and creates no card. The codes continue
those of this document: `GF70` to `GF78`, `GD37` and `GD38`, `GR33` to
`GR36`, `GU34` to `GU36`, `GZ33w` to `GZ33y`, `GQ20` and `GQ21`. `R1` to
`R6` are the options of this subsection only. Read for facts under D3,
nothing copied: of GW2 (Mesa 26.3.1), `hk_descriptor_set.h`,
`hk_descriptor_set.c`, `hk_nir_lower_descriptors.c` and `hk_device.h` of
`src/asahi/vulkan`. Of the pinned test tree of GW8,
`vktBindingDescriptorSetRandomTests.cpp`. Of this repo:
`translate/computed.rs`, `translate/sample.rs`, `translate/bindless.rs`
and `translate/mod.rs` of `vmlab-hv-agx` with its `exec.rs`, and
`apple/agx/draw.rs`, `compute.rs`, `probe_set.rs` and `vulkan.rs` of the
devices. *Measured* here is counted on this card from the kept lines of
card #2244 (`measure/gz33n`, the RADV run of section GZ33n) with
`measure/gz33v/count.py`. Nothing was run for this card. *Read* is read
from the source named, on this card. *From memory* and *est.* are
neither.

**Two statements of the card are not exact.**

- "63 of the 72 failures" are K1 and K2. The 2 cases of K3 are in the
  same group and of the same index kinds, and O5 of GZ32t found their
  cause to be the same on lavapipe: a key in the set at the wrong
  element, where the bytes are the PBE descriptor of another binding.
  So the group is 67 of the 72 (*measured* for the names and index
  kinds, O5 for the cause).
- "The probe loads zero where the real draw loads a descriptor's value."
  The probe's loads from guest memory are real. What gives zero is a
  sample or an image load whose descriptor is at a computed offset
  (`sample.rs`, `zero_texel`), and the old value of an atomic
  (`translate/mod.rs`). A sample of a descriptor that rung 1 found
  gives its real texel in the probe (*read*). So only a program that
  takes **two** descriptors at computed offsets, the second chosen by a
  texel of the first, reaches this.

**The facts.**

- **GF70. The counts** (*measured*). The sample of
  `binding_model.descriptorset_random` is 878 cases. 85 of its
  `dynindexed` and `runtimesize` cases are supported: 67 fail and 18
  pass. Every other kind passes or is not supported (`unifindexed` 54
  pass, `constant` 6, `noarray` 7). By the first line of a failure in a
  start of its own: 59 name a key below zero (K1, 7 of them kernels), 2
  are GX16's count of misses (K1, 64 and 128 samples that gave zero), 4
  are a texture descriptor that does not decode (K2, 2 of them kernels)
  and 2 a written image that is linear with mipmaps (K3). 58 are
  fragment cases and 9 compute cases. Every line of a draw names draw 0.
  The sample is one case in 40, so the whole group has about 2,700 such
  cases (*est.*).
- **GF71. Which cases pass** (*measured*). No passing `dynindexed` or
  `runtimesize` case has an input attachment (18 of 18 are `noia`), and
  17 of 18 are `nosampledimg`. 43 of the 67 failures have input
  attachments, and 51 have sampled images. 31 failures have a high
  limit of a texture kind (`sampledimghigh`, `storageimghigh`,
  `ialimithigh`), and no pass has one.
- **GF72. The test makes one chain of all its reads** (*read*, the test
  source). Each checked element is read as `temp = <read>(x[accum +
  i])` and then `accum |= temp - d`, where `d` is the number the
  descriptor holds. So the index of every read depends on every read
  before it. The reads through a texture kind are `texelFetch` of a
  uniform texel buffer, `imageLoad` of a storage texel buffer or a
  storage image, and `subpassLoad` of an input attachment. A case has
  at most 128 bindings over its sets and at most 32 elements a binding,
  under the limit of each kind (sampled images 16 or 4,096, storage
  images 1 to 4 or 2,048, input attachments 4 or 64). Half of the
  storage elements are written, not read. The target is 8 by 8 pixels.
  The number of links of a case, the reads through a texture kind in
  one stage, is not measured (GU34). From the limits it is some tens
  for a low limit and can be hundreds for a high one (*est.*).
- **GF73. The Vulkan driver has no heap of texture descriptors**
  (*read*). The 24 bytes of a texture are inside the set: a sampled
  image descriptor is 64 bytes and a storage image descriptor 48 bytes
  with the texture and the PBE descriptor (`hk_descriptor_set.h`), and
  the lowered program takes them by an offset into the set
  (`hk_nir_lower_descriptors.c`). The device keeps a heap of samplers
  and a table of occlusion queries only (`hk_device.h`). So there is no
  list that the model could read whole, as GD19 reads the sampler heap.
- **GF74. What the model has today** (*read*). One probe a draw or a
  launch. `draw::read_table` refuses a set of keys with one below zero
  before it reads a descriptor (O2 of GZ32t). A key in the set at a
  wrong element is read, and refused when its bytes do not decode (K2,
  K3). A wrong key whose bytes do decode is bound, and the real draw
  then counts its misses and draws zero (GX16, 2 cases). No dataflow is
  traced, so the model cannot say before the probe that a program is of
  this kind.
- **GF75. The time of a draw with one probe** (*measured*). The 54
  passing `unifindexed` cases run one probe and the real draw: the case
  time is 0.4 s at the median and 15.9 s at the most, and the three
  longest calls of the GZ32x line in the group took 15.4 s, 6.8 s and
  4.3 s (H6 of GZ33n). The deadline of a job is 10 s (GD32, GQ17). The
  time of one probe pass by part is not measured (GU35).
- **GF76. The model has an executor of translated programs on the CPU**
  (*read*, `exec.rs`). It is the harness of GD5: one invocation at a
  time, the instructions the translator emits, a step limit, and a
  grid for a kernel. It has no rasterizer and no texture reader.
- **GF77. Real programs** (*measured* by GZ21 and GZ30, see GU15). 46 of
  18,220 shaders with a texture in the eight groups of GZ28 compute a
  descriptor's offset for each thread. No draw of zink's 29,672 took the
  probe. A program of this kind needs a texture at a computed offset
  whose texel picks a second such texture. An engine that keeps every
  texture in one indexed array and reads a material number from one of
  them does that, with two or three links (*from memory*, no program of
  this kind was run).
- **GF78. A probe with real loads is a probe after another probe**
  (*read*). A sample gives a real texel only from a host copy, and the
  model makes a copy only for a descriptor it has read (GD4). In the
  first probe no copy of a texture at a computed offset exists: each
  test case is a new device and its first draw (*measured*: draw 0).
  So "run the probe with real loads" and "a second probe pass" of the
  card are one option, R2.

**The options.** The column "clears" is of the 67, with what is not
measured marked.

| | Option | Cost | Clears | Against |
|---|---|---|---|---|
| R1 | Keep the refusal as it is. | none | 0 | 8 of the 67 are not refused by this name: 6 stop at a garbage descriptor and 2 draw zero with a count (GF74). |
| R2 | A second probe pass: the probe form again, with the table of the first pass, whose hits give real texels. | M: *est.* 500 lines with tests | Only a chain of two links. Of the 67 not measured (GU34), few by GF72 (*est.*). | Each pass finds one more link (GF72). A fixed count of two stops where R3 goes on, for the same code. |
| R3 | The probe repeated until a pass finds no new key, under a bound of passes and GD32's deadline (GD37). | M and S: *est.* 1,000 lines with tests, in GZ33x and GZ33y, after the trace of GZ33w | The cases whose chain is below the bound and whose passes fit the deadline. Not measured (GU34, GU35). All 67 only with a bound in the hundreds, which the deadline does not allow (*est.*, GF75). | One pass a link. A translation and a host pipeline for each pass (GR33). |
| R4 | Trap the computed load in the real draw. On the host GPU a program cannot stop and wait for the host, and a real draw cannot run again after its stores. What is left is the program on the CPU with a call out at each such load (GF76). | L for kernels: *est.* 2,000 lines, a texel reader and the executor made fit for guest input. XL with a rasterizer for draws. | At most the 9 compute cases (*est.*). | A test tool becomes a path of guest input (GR8). 58 of the 67 are draws. |
| R5 | No probe: the real program reads the 24 bytes of its descriptor from guest memory and finds the host copy by content. The candidates come from a scan of the buffer that holds the set, each window of 24 bytes that decodes (GF73). | L to XL: *est.* 2,500 lines. It replaces rung 2: the keys by content, the class of a sample chosen in the program and not by tag, the scan and its bounds. | All 67, and a choice that depends on the program's own stores (*est.*, nothing built). | GD18 weighed the scan and refused it: the stream gives no layout and no size of a set. A pool holds stale descriptors, and each that decodes costs a host copy of what it points at, up to `MAX_TABLE_IMAGES`. It changes the path of the 46 programs and the 85 passing cases of the group for 0.2 % of the sample. |
| R6 | The trace only (GD38): the translator says which computed keys depend on a computed sample, and the renderer names every failure of such a program as rung 3, with the length of its chain. | S: *est.* 250 lines with tests | 0. 8 of the 67 change their line to the name of rung 3. | It is the first third of R3 and measures GU34 and GU35. |

**The decisions**, if GQ20 says so.

- **GD37. Rung 3 is found by repeated probe passes, and what a draw's
  own stores change stays refused.** This changes GD18: its rung 3
  becomes two. *Rung 3*: a descriptor offset computed from a texel that
  the same program took at a computed offset. *Rung 4, refused*: a
  choice that depends on the program's own stores or atomics, which
  samples zero and is counted (GX16), as rung 3 was.
  1. The first pass is today's probe. A program that GD38 calls not
     dependent takes the path of today unchanged: one probe, the strict
     read of the table, the real draw.
  2. For a dependent program the table of a pass is read **tolerant**:
     a key below zero, at an address the context does not map, or at
     bytes that do not decode is left out and remembered, not refused.
  3. Each later pass is the **verify form** of the program, a third
     value of `Computed`: the stores, atomics, tile writes and image
     writes left out as in the probe, and each computed sample looked up
     in the table of the pass before. A hit gives the real texel. A miss
     puts its key into the set, gives zero and marks its thread, and a
     marked thread puts no key after that. So every key of a verify pass
     comes from real values only, and is a key of the real draw.
  4. The passes end when one puts no key: every thread then saw real
     texels at every sample, so the table holds every key of the real
     draw, and the real draw runs with it. They also end, with a refusal
     by name, when a pass adds no key that could be bound (the chain
     stands on a descriptor the model refuses, named by the strict read
     of that key), at `MAX_PROBE_PASSES` (GQ21), and at the deadline of
     GD32, which is checked between passes with `deadline_checked`. The
     refusal names rung 3, the passes run and the keys found.
  5. The same loop for a kernel (`compute.rs`), for the PBE descriptor
     of an `imgw` and for the state slots a preamble fills.
- **GD38. The translator traces which computed keys are dependent.**
  Beside `bindless::find`: the results of the computed samples and
  image loads are the sources, and a register that an instruction
  computes from a marked register is marked, to a fixed point over the
  program. A uniform that the preamble writes from a marked register
  marks its reads in the main part. A branch on a marked register marks
  every key after it. The program is dependent when the offset of a
  computed sample, `imgw` or state store is marked, and the count of
  such places is the upper bound of its chain. The result of an atomic
  is a source of its own kind, which no pass makes real (rung 4). The
  trace decides the cost and the name of a refusal and never a picture:
  a program wrongly called dependent runs one verify pass more, and one
  wrongly called not dependent is drawn as today.

**The risks.**

- **GR33. GR17 again: R3 is slow by construction.** A chain of n links
  costs n + 1 passes, each with a translation and a host pipeline. A
  program that is refused in milliseconds today can run to the deadline
  and end as a timeout of the guest. The bound of passes and the
  refusal by name between passes limit it, and GU35 gives the number
  before GZ33x is carded.
- **GR34. The tolerant read hides a fault.** A key left out in step 2
  that the real draw does take would draw zero. Step 4 closes it: such
  a key is a miss of every verify pass, the pass adds nothing, and the
  strict read names it. A test of GZ33x asserts both sides.
- **GR35. More work on the host for one guest draw** (GR8, GR21). The
  passes are bounded by a constant and by the deadline, the set by
  `PROBE_SLOTS` and the table by `MAX_TABLE_IMAGES`, as today. The fuzz
  target of the probe's set takes the marked keys of a verify pass.
- **GR36. A verify pass is not the real draw.** Depth and colour writes
  are off, so it takes the keys of fragments that the real draw kills,
  which costs copies and no error. What the draws before it in the
  render pass wrote to the tile is not there (the probed draws run
  first, `Plan::probe_plan`), so a chain through an input attachment of
  the pass's own target can differ. How such an attachment reaches the
  model is GU36.

**The unknowns.**

- **GU34.** The number of links of each of the 67, and of a real
  program if one is found. GZ33w's line gives the upper bound of GD38
  in a rerun of `measure/gz33n/names-fail.txt` in the lavapipe
  container.
- **GU35.** The time of one probe pass by part: translation, host
  pipeline, run, read-back. GZ33w adds the parts to the frame's line
  and reads them in the same rerun.
- **GU36.** What the driver emits for `subpassLoad` of an input
  attachment at a computed offset: a sample of the attachment's texture
  or a load of the tile. GZ33w reads `hk_nir_lower_descriptors.c` and
  the programs of two `ialimitlow` cases.

**The cards**, in the form of the GZ table. The rules of the GZ table
hold, with the lines of GR9 and MD15. No test asserts a time.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ33w | asahi GPU: the trace of a dependent descriptor offset, and rung 3 by name | GD38 in `translate/bindless.rs` with `translate::dependent_keys`. In `draw.rs` and `compute.rs`: for a dependent program every refusal of the table (`read_table`) and the miss count of GX16 carry the name of rung 3 and the count of dependent places. The parts of a probe's time in the frame's line. GU34, GU35, GU36. *Est.* 250 lines with tests. | Tests at the translator: two independent computed samples are not dependent. A sample whose texel is added to the offset of the next is dependent with 2 places. So is one through a uniform the preamble writes, and one behind a branch on the texel. An atomic's result marks rung 4. A test at the renderer: a table of a dependent program with a key that does not decode is refused as rung 3 and names the places. The 67 again in the lavapipe container: 67 fail, each by the name of rung 3, and the report has the table of chain lengths and of the time of a pass. No case of the group goes back from Pass. | S | none | none |
| GZ33x | asahi GPU: rung 3 for a draw, by repeated probe passes | Only if GQ20 says so. GD37 parts 1 to 4: the verify form (`translate/computed.rs`, `sample.rs`, `mod.rs`), the tolerant read and the loop (`draw.rs`, `vulkan.rs`), `MAX_PROBE_PASSES`, the deadline between passes, the fuzz target (GR35). GD18's text and the module comment of `computed.rs` say rung 3 and rung 4. *Est.* 700 lines with tests. | Harness: a program that picks texture B by a texel of texture A, which it picks by a value from a buffer, against the host: equal, in 3 passes. A chain longer than the bound is refused as rung 3 and names the passes. A key at bytes that do not decode which the chain does not reach is left out and the draw is equal. One that the chain reaches is refused by its name (GR34). A program that is not dependent runs one probe, counted. Seam: `gz24-pick` in the guest with a dependent pick. The 67 again in the lavapipe container and on `renderD129` by hand: the count that passes, each other by name, none back from Pass in `binding_model`. | M | GZ33w | none |
| GZ33y | asahi GPU: rung 3 for a kernel | Only with GZ33x. GD37 part 5: the loop in `compute.rs` and `vulkan_kernels.rs`, the `imgw` of a PBE descriptor and the state slots of a preamble in the verify form. *Est.* 300 lines with tests. | Harness: a kernel with the dependent pick of GZ33x, and one that writes an image whose PBE descriptor a texel picks, each against the host. The 9 compute cases of the 67 again in the lavapipe container. | S | GZ33x | none |

**Recommendation.** Card GZ33w now and decide GZ33x and GZ33y by its
numbers. The 67 are 0.2 % of the sample, in one test group that is
written so that every read depends on every read before it (GF72), and
no measured real program is of this kind (GF77). R3 is the only option
that is sound, keeps today's path for every program that works, and
costs sizes M and S. Its cost at run time is one pass a link, and
whether that fits the deadline for more than a few of the 67 is not
known before GU34 and GU35. GZ33w is small and is needed by R3 in any
case, it makes the 8 failures that are not named today a refusal by
name, and its rerun gives both numbers. Build GZ33x when they show that
a bound of 8 passes clears half of the 67 or more inside the deadline,
or when a real program of GF77's kind is found. Do not build R2, R4 or
R5.

- **GQ20. Is rung 3 built?** O1: no. R1 for good, and K1, K2 and K3 are
  a known refusal as K4 is. O2: GZ33w now, and GZ33x with GZ33y when
  its numbers show half of the 67 or more inside a bound of 8 passes
  and the deadline, or when a real program needs it. O3: all three
  cards now. O4: R5, the table by content with no probe, for all 67 at
  a size L to XL and the risk of GD18's scan. Recommended: O2. Only the
  operator can say what 0.2 % of one sample in one test group is worth.
- **GQ21. The bound of passes, if GZ33x is built.** O1: 8, which holds a
  real chain of GF77 with room and costs at most 9 times a probe. O2:
  what the deadline allows, no constant. O3: the number that GU34 shows
  to clear the 67. Recommended: O1, a confirmation only. A bound in
  host time alone (O2) makes the result of a case depend on the load of
  the host.

To make the counts again:

```sh
python3 hv/docs/plans/phase-asahi/measure/gz33v/count.py hv/docs/plans/phase-asahi/measure
```

### Risks of GS3

- **GR17. The probe is wrong or slow** (GD18). It is wrong where a texture
  choice depends on a store of the same draw, which GX16 counts. It is slow
  where a heavy fragment program runs twice. If GU15 finds that most
  programs of zink need rung 2, the cost of one stack is a second run of
  most draws, and GQ8 is answered by that number.
- **GR18. The Vulkan tests are too many for the emulator.** 2.9 million
  cases at R6's speed is not a gate. The baseline of GZ28 is a list of
  groups chosen for what they reach, with a measured time (GU18), and the
  gate runs a fixed sample of it.
- **GR19. Two Mesa versions again** (GR15). The gate runs the pin (26.3.1).
  The Fedora image has 26.2.7 and no Vulkan driver, and what the manual
  check can install is GU20.
- **GR20. One stack hides whose fault a failure is.** A wrong picture of a
  GL program through zink can be zink's, the Vulkan driver's or the
  model's. The GL driver gives a second path to the same picture. GZ30
  keeps both and compares them, and that is one reason for GQ8's
  recommendation.
- **GR21. More guest input reaches the host GPU.** A descriptor table, a
  sampler heap and a sparse page table are three more structures of guest
  indices and addresses. GR8's rules hold: every index has a bound and each
  reader a fuzz target with the card that writes it.
- **GR22. The model reads its own write-back.** With the second control
  stream of a render pass (GF40), the bytes that GD6 stores are loaded by
  the next job of the same render pass, not only read by the guest CPU. A
  multisampled or depth target that the model stores with any loss comes
  back wrong. GS1's proofs do not reach this.
- **GR23. 25.5 units is an estimate on four unknowns** (GU14, GU15, GU17,
  GU18). Without the test device (GU14) the corpus comes from the guest,
  and GZ21 and GZ28 grow by a size each. If rung 2 is the common case, GZ24
  is L.

### Unknowns of GS3, and the card that settles each

- **GU14.** Whether the Vulkan driver starts on Mesa's test device on the
  host and prints its programs and streams there (GD22). GZ21.
- **GU15.** For the first test groups of GZ28 and for zink's GL programs:
  the instructions reached (as GU6 and GU8), and how many programs take a
  texture at a computed offset. GZ21 for the Vulkan tests, GZ30 for zink.
  For zink answered in part by `GZ30-REPORT.md`: no draw of the dEQP
  GLES 2 shader groups or of the proof scenes took the probe (0 of
  29,672). The instructions reached are counted by GZ30c (the section
  GZ30c of `GZ30-REPORT.md`): zink's programs for the 10,101 cases are
  189,804 instructions in 5,195 distinct parts and 54 mnemonics, and the
  table of `vmlab-hv-agx` decodes every one as Mesa prints it, none
  refused. No texture handle has an offset that the thread computes.
- **GU16.** GH12 to GH16 on helios's RADV under C2 and on lavapipe in the
  container. GZ21.
- **GU17.** What the GPU writes into an occlusion slot: added or set, a
  sample count or a flag, by mode. GZ25 reads `hk_query_pool.c`,
  `agx_query.c` and `asahi.rst`. If no source says, the model does what
  makes both drivers' query tests pass, and marks it D6.
- **GU18.** The size of `deqp-vk` with its data for aarch64, and the time
  of a test case in the guest, by group. GZ22 for the size, GZ28 for the
  time. The size is answered by `GZ22-REPORT.md`: 90 MB of files, an image
  of 128 MiB.
- **GU19.** Which OpenGL and GLES versions zink states on the Vulkan driver
  in the guest, and whether a surfaceless EGL context of zink draws without
  a swapchain (GX17). GZ30. Answered by `GZ30-REPORT.md`: OpenGL ES 3.2,
  OpenGL 4.6 core and compatibility, the same as the GL driver, and a
  surfaceless context with no surface draws.
- **GU20.** Whether Fedora has a package of the Vulkan driver for the
  image's Mesa, and how the manual check gets it into the image without a
  network in the guest. GZ29. Answered by `GZ29-REPORT.md`: the image has no Vulkan;
  `mesa-vulkan-drivers` of its Mesa (26.2.7) comes from Koji, and the
  packages reach the disk's overlay through guestfish.
- **GU21.** Whether the first seam program of GZ22 (a clear and a triangle
  through Vulkan) makes the driver write anything that GZ7 and GZ9 refuse.
  GZ22 finds it by running, and names each refusal. Answered by `GZ22-REPORT.md`: the model refused nothing.

GZ21 measured GU14, GU15 for the Vulkan tests, and GU16
(`GZ21-REPORT.md`). GU14: the driver starts on the test device and prints
its programs and streams, so GD22 is confirmed. The decoder of the streams
stops at a draw that a kernel writes (GF33). GU15: of 18,220 shaders with a
texture in the eight groups of GZ28, 46 compute the descriptor's offset for
each thread. In the others the preamble copies the descriptor into a
texture state register, or the offset is a uniform register that the
preamble wrote. So GD18 is changed there: rung 1 is the state store of the
preamble, a rung for what the preamble computes is new, and the probe is
left for the 46. The groups reach nothing that has no card. GU16: GH12 to
GH14 hold on RADV and on lavapipe, no host has ASTC (GH15), and GH16 holds
on RADV and on the gate's lavapipe. The first Vulkan program reads back
through a kernel whose preamble has such a state store, which GZ22 meets
before GZ23 (F3 of the report).

### The effect on the compute stage

Which cards of GS2 the Vulkan driver needs:

| Card | Needed by the Vulkan driver | Why |
|---|---|---|
| GZ13 | yes, done | The host facts hold for both drivers. `HK_MAX_SHARED_SIZE` is 32,768, so a kernel of a Vulkan program never passes lavapipe's limit (F2 of the report). Mesa's own kernels can. |
| GZ14 | yes, built | The CDM walk and the first kernel. The joined compute streams of GF32 are links, which the walk follows. |
| GZ15 | yes | Compute shaders, and every kernel of GF38. |
| GZ16 | yes | Image writes in kernels, and the spilled attachments of GF40. |
| GZ17 | yes | `draw_robust_index` uses a subgroup broadcast (GF33), and the geometry and tessellation chains use the prefix sums. |
| GZ18 | yes | Indirect draws are in every Vulkan program that uses them and in GF33. Transform feedback is `VK_EXT_transform_feedback` by the same chain (GF39), and zink needs that extension for OpenGL 3.0 (GF42). |
| GZ19 | yes | `geometryShader` and `tessellationShader` are stated, by the same chains. |
| GZ20 | no | It is the proof of GS2 with a GL scene. It stays as the gate of GS2. |

So nothing of GS2 is a GL-only tail. The only GL-only piece is the kernel
`copy_query_gl` and the GL seam programs. GZ18 is kept. What changes in GS2
is one sentence of scope: where a card of GS2 reads a texture in a kernel,
it reads it from a `USC Texture` word, and the memory form waits for GZ23.

The order between the stages: GZ21 and GZ22 need nothing of GS2. GZ23 needs
GZ10. GZ24 to GZ27 need the GS2 cards that their rows name. So GS3 can start
beside GS2, and its first picture (a triangle through Vulkan) does not wait
for compute.

### Stages and cards of GS3

GS3 has four steps. Each ends in a guest that does more through Vulkan (D7).

- **GS3.1 The driver runs.** A Vulkan program in the guest creates the
  device, clears and draws a triangle, and reads it back.
- **GS3.2 Textures and queries.** Textures by descriptor, the sampler heap,
  occlusion queries, draws that kernels write.
- **GS3.3 The rest of the render pass, and sparse.**
- **GS3.4 The proof.** The baseline of the Vulkan tests, the known picture
  through Vulkan in the gate, and GL through zink beside the GL driver.

The rules of the GZ table hold: every card ends with `just ci::check` at
exit 0, lists its sources, keeps D1 to D3 and C1, and marks each part E or
D. A card that touches a host GPU carries the lines of GR9 and MD15: device
tests in the lavapipe container, `renderD129` by hand under the lock.

| Card | Title | What to do | Proof | Size | After | With |
|---|---|---|---|---|---|---|
| GZ21 | asahi GPU: the Vulkan driver's facts, a measured spike | GU14, GU15 for the Vulkan tests, GU16. The Vulkan driver of the pin built on the host and run on Mesa's test device with `deqp-vk` of GW8 for the groups of GZ28, the programs and streams printed (GD22). A probe of ours for GH12 to GH16 on RADV under C2 and on lavapipe in the container. No feature code. | A report beside this document with each answer, the counts of instructions and of computed texture offsets by group, the driver versions and the commands. GD18 and GD22 confirmed or changed. | S | none | GZ22 |
| GZ22 | asahi GPU: the Vulkan driver in the guest, to a triangle | GP-i: the two options and the loader in `asahi-mesa.sh`, `gs3-vk`, the `deqp-vk` build and its image (GD24), the cache of the gate. What the first program makes the driver write that the model refuses (GU21), each fixed or named. GU18 for the size. | Seam: `gs3-vk` in the guest creates the device on Mesa's Vulkan driver, clears, draws one triangle of one colour and reads the pixels back, as GZ7's seam does through GL. `dEQP-VK.api.smoke.create_shader` passes in the guest from the image. | M | GZ7, GZ9 | GZ21 |
| GZ23 | asahi GPU: textures by descriptor, the constant case | GP-j, rung 1 of GD18, GD19: the trace of the offset, the memory form of the sample and image instructions, the state stores of the pre-shader, the sampler heap and the host arrays (GH12). | Harness: sampling programs compiled through the Vulkan driver's front, each against the same SPIR-V on the host. Seam: `gs3-vk` draws a textured, mipmapped quad with two samplers, and the read-back matches. `dEQP-VK.api.smoke.triangle` and `dEQP-VK.draw.dynamic_rendering.primary_cmd_buff.basic_draw.*` (163) as a baseline. | M | GZ10, GZ22 | GZ24 |
| GZ24 | asahi GPU: textures at a computed offset | GP-j, rungs 2 and 3: the table, the probe form of a program, the probe run, the count of GX16. | Harness: a program that picks one of 64 textures by a value from a buffer, against the host. Seam: the same in the guest with `VK_EXT_descriptor_indexing`, and a GL program with an array of samplers indexed by a uniform on the GL driver. The baseline of `dEQP-VK.descriptor_indexing.*` (110). The time of a draw with and without the probe. | M | GZ23 | GZ25 |
| GZ25 | asahi GPU: occlusion queries and draws that kernels write | GP-k: GD21 and GU17, the 11 kernels of GF38 against references, the two proofs of GF33, the limit of draws in one stream. | Harness for the kernels. Seam: `gs3-vk` reads an exact occlusion count of a half-covered quad, draws with `drawIndexedIndirectCount`, and draws an indexed draw under robust buffer access whose indices pass the buffer's end. A GLES 3.0 occlusion query on the GL driver. The baseline of `dEQP-VK.query_pool.occlusion_query.*` (432). | M | GZ17, GZ18, GZ22 | GZ26 |
| GZ26 | asahi GPU: the render pass of the Vulkan driver | GP-l: spilled attachments, eight attachments, layers, load after store across two control streams for every format and for multisampled targets (GR22), sample locations, ASTC by GH15 or refused. | A test per attachment format of store then load, exact. Seam: `gs3-vk` renders to eight attachments, to a layered image, and suspends and resumes a multisampled render pass, each read back. The baselines of `dEQP-VK.renderpass.suballocation.simple.*` (9) and `dEQP-VK.multiview.masks.*` (8). | M | GZ16, GZ23 | GZ27 |
| GZ27 | asahi GPU: sparse images and sparse binding | GP-m (GD20). | A test of the page table reader. Seam: `gs3-vk` binds half the blocks of a sparse 2D image, samples it with the residency result, binds the rest and samples again, and writes a sparse buffer in a compute shader. The baseline of `dEQP-VK.sparse_resources.image_sparse_residency.2d.*` (189) and `buffer.ssbo.*` (69). | M | GZ15, GZ23 | GZ26 |
| GZ28 | asahi GPU: the baseline of the Vulkan tests | The first group in the guest, in this order: `api.smoke` (6), `draw.dynamic_rendering.primary_cmd_buff.basic_draw`, `indexed_draw` and `indirect_draw` (675), `compute.pipeline.basic` (78), `glsl` (23,927), then `texture`, `query_pool`, `geometry` and `tessellation` as GU18's time allows. Each failure named and sorted: the model's (fixed here or carded by the leader), the host driver's (GX5), refused by a GX. A fixed sample of the passing cases for the gate. | The baseline file with the pass count of each group and every failure by name and kind, recorded as GZ8's is. The harness count of instructions for the same groups. The gate's sample passes on lavapipe in the container and on `renderD129` by hand. | L | GZ19, GZ25, GZ26 | GZ30 |
| GZ29 | asahi GS3: the known picture through Vulkan | A Vulkan scene of ours in the P7 initramfs: textured and blended geometry, a compute shader that fills a texture, an occlusion query that the scene's colour depends on, copied to the framebuffer device of N23. In `ci::hv-gate` by the rule of MD15. The same on the pinned Fedora image by hand on `renderD129` under C2 (GU20). The manual and the PRD say that a `gpu {}` of an Apple M1 machine runs Vulkan. | Seam: the screenshot of the native frame protocol matches the reference picture, which the same program renders on the host's Vulkan, within the tolerance of GX5. The manual checklist. | S | GZ11, GZ25, GZ26 | GZ28 |
| GZ30 | asahi GPU: GL through the Vulkan driver, measured | GU19 and GU15 for zink. The guest runs the GL proof programs of GZ11 and GZ20 and the dEQP GLES 2 shader groups of GZ8 a second time with `MESA_LOADER_DRIVER_OVERRIDE=zink`. No model code is expected. What the run shows to be missing is fixed here or named. | A report: the versions that zink states, the pass rate of the groups through zink beside the rate on the GL driver, each difference named with its side (GR20), the share of draws that took the probe, and the time of the proof scene both ways. The numbers that GQ8 needs. | M | GZ20, GZ24, GZ28 | GZ29 |

GZ21 can start today. GZ22 can start when GZ9 is in `next`, which it is.
The order after that is GZ23, then GZ24 and GZ25, then GZ26 and GZ27 side
by side, then GZ28, GZ29 and GZ30.

**The size.** GZ21 and GZ29 are S. GZ22 to GZ27 and GZ30 are M. GZ28 is L.
That is 25.5 units (*est.*). By part: the spike 1, GP-i 2.5, GP-j 5, GP-k
2.5, GP-l 2.5, GP-m 2.5, the baseline 6, the proof 1, zink 2.5. "After
GS1" named L, 6 units, for "sparse images and what else it emits". The
19.5 more are: textures by descriptor (5), which GX14 did not list.
Occlusion queries, which no stage had. The guest side and the baseline,
which are the proof that the card asks for (8.5). The render pass items
(2.5). And the measurement of one stack (2.5). GZ28 is the first to split,
by test group.

**After GS3**, as before: the DCP path, snapshots, speed. And new: a
Vulkan swapchain on the DCP (GX17), the quad instructions of a fragment
program (GX15 as narrowed, GZ28s), and the Vulkan conformance tests at a
release tag.

### Questions of GS3 for the operator

Each has a recommendation. The design follows it until the operator answers.

- **GQ8. One stack in the guest, or two?** O1: keep both drivers as
  targets, the GL driver for GL programs and the Vulkan driver for Vulkan
  programs. O2: the Vulkan driver only, with GL through zink, and the GL
  driver's seams retired. O3: decide after GZ30. By the sources O2 is
  possible (GF42). It is not measured, zink costs a second layer in every
  failure (GR20), and rung 2 of GD18 may make it slow (GR17). The model
  work is the same in all three. Recommended: O3, with both kept until
  then. This follows the question of post 428 and does not change MD17.
- **GQ9. Is GZ18 kept?** The card asks whether transform feedback is a
  GL-only tail. It is not (GF39, GF42). Recommended: keep GZ15 to GZ20 as
  they are carded.
- **GQ10. May GS3 start beside GS2?** MD17 puts the Vulkan driver after
  the compute stage. GZ21 to GZ23 need nothing of GS2, and they are the
  cards that settle the largest unknowns (GU14, GU15). Recommended: card
  GZ21 and GZ22 now, GZ23 with them, and the rest when their GS2 cards are
  accepted.
- **GQ11. Which test tree?** O1: the pinned tree of GW8, which already
  builds for GZ8 and holds the Vulkan tests. O2: a second pin at a Vulkan
  release tag (`vulkan-cts-1.4.7.1` today). The baseline is not a
  conformance claim in either case (GX19). Recommended: O1, one pin.
- **GQ12. The size.** 25.5 units, not 6. It can stop with a whole result
  at three points: after GZ23 (a textured picture through Vulkan, 6
  units), after GZ26 and GZ29 without sparse and without the baseline
  (14.5 units), or after GZ29 with all of GP-j to GP-m and no zink run
  (23 units). Recommended: card GZ21 and GZ22, and look again after GZ21,
  whose answers move GZ24 and GZ28 the most (GR23).

GQ6 is answered by MD15 for this stage as well: device tests run in the
lavapipe container, and helios gets no software Vulkan.

### How to read GS3 again

```sh
# In the clones of "How to read again" below, with zink added:
git -C mesa sparse-checkout add src/gallium/drivers/zink
cd mesa/src
find asahi/vulkan -type f | xargs cat | wc -l                   # GW2: 21699
# GF32: both drivers link, nobody calls or returns
grep -n 'agx_cs_jump\|agx_cdm_jump' asahi/vulkan/*.[ch] gallium/drivers/asahi/*.c
grep -rn 'agx_[cv]dm_call\|agx_cdm_return' asahi gallium/drivers/asahi | \
  grep -v libagx_dgc.h                                          # nothing
grep -n 'stream_linked' asahi/vulkan/hk_queue.c
# GF33
grep -n -A12 'needs_idx_robust) {' asahi/vulkan/hk_cmd_draw.c
grep -n -B2 -A8 '^libagx_draw_robust_index\|^libagx_predicate_indirect' \
  asahi/libagx/draws.cl
# GF34
grep -n 'sparse' asahi/vulkan/hk_physical_device.c
grep -n -A40 '^hk_flush_bind' asahi/vulkan/hk_queue.c
grep -n -A14 'Sparse page tables' ../docs/drivers/asahi.rst
# GF35, GF36
grep -n -B4 -A10 '^agx_translate_bindless_handle' asahi/compiler/agx_compile.c
grep -n -A22 '^load_image_handle' asahi/vulkan/hk_nir_lower_descriptors.c
grep -n -A25 'struct hk_sampled_image_descriptor {' asahi/vulkan/hk_descriptor_set.h
grep -n 'uses_sampler_heap\|maxSamplerAllocationCount' asahi/vulkan/*.c
# GF37
grep -n 'isp_oclqry_base' asahi/vulkan/hk_queue.c
grep -n -A3 'struct name="Fragment occlusion query"' asahi/genxml/cmdbuf.xml
# GF38: the kernels by driver
grep -h -A1 '^KERNEL' asahi/libagx/*.cl | grep -o '^libagx_[a-z_0-9]*' | \
  while read k; do
    printf '%s gl=%s vk=%s\n' "$k" \
      "$(cat gallium/drivers/asahi/*.[ch] | grep -c "\b$k")" \
      "$(cat asahi/vulkan/*.[ch] | grep -c "\b$k")"
  done
# GF40
grep -n 'bg.partial\|eot.partial' asahi/vulkan/hk_cmd_buffer.c
grep -n 'subgroupSize\|HK_MAX_SHARED_SIZE\|HK_MAX_RTS' asahi/vulkan/*.[ch]
# GF42
grep -n 'HONEYKRISP' gallium/drivers/zink/zink_screen.c
grep -n 'EXT_conditional_rendering\|Lines =\|vertexPipelineStores' \
  asahi/vulkan/hk_physical_device.c
grep -n 'have_EXT_conditional_rendering' gallium/drivers/zink/zink_query.c
# GF46 to GF49 (GX15 narrowed), with src/compiler/nir added to the
# sparse checkout
grep -n 'nir_opt_uniform_atomics\|nir_opt_uniform_subgroup' \
  asahi/compiler/agx_compile.c
grep -n -A8 'nir_def \*cond = nir_elect' compiler/nir/nir_opt_uniform_atomics.c
grep -n -A12 'case nir_intrinsic_elect\|case nir_intrinsic_ballot: {' \
  asahi/compiler/agx_nir_lower_subgroups.c
grep -n -A16 '^agx_nir_lower_stats_fs' asahi/lib/agx_nir_prolog_epilog.c
grep -n -B1 -A2 'IN_SUBGROUP\|IN_QUAD' asahi/compiler/agx_compile.c \
  asahi/compiler/agx_validate.c
grep -n 'subgroupQuadOperationsInAllStages\|StoresAndAtomics' \
  asahi/vulkan/hk_physical_device.c
cd ../..

# GF44: the lists of the pinned test tree, by blob, without a checkout
git init -q cts && cd cts
git fetch -q --depth 1 --filter=blob:none \
  https://github.com/KhronosGroup/VK-GL-CTS.git tag opengl-es-cts-3.2.14.1
d=external/vulkancts/mustpass/main/vk-default
for f in $(git ls-tree -r --name-only FETCH_HEAD $d); do
  git cat-file -p FETCH_HEAD:$f | wc -l
done | paste -sd+ | bc                                          # 2937575
git cat-file -p FETCH_HEAD:$d/api.txt | grep -c '^dEQP-VK\.api\.smoke\.'  # 6
git ls-remote --tags https://github.com/KhronosGroup/VK-GL-CTS.git \
  'refs/tags/vulkan-cts-1.4.*'
cd ..

# GF43: the measured build, on helios as vmlab. A copy of
# hv/scripts/asahi-mesa.sh's container steps with, in the cross build,
#   -Dvulkan-drivers=asahi -Dgallium-drivers=asahi,zink
# and nothing else changed (the host tools keep -Dvulkan-drivers=).
# Work folder /home/vmlab/src/stc/b1784/work, docker 29.9.3, debian:trixie,
# docker run --cpus 8, ninja -j8. Read from the result:
ls -l install/usr/lib/libvulkan_asahi.so install/usr/lib/libgallium-26.3.1.so
aarch64-linux-gnu-readelf -d install/usr/lib/libvulkan_asahi.so | grep NEEDED
cat install/usr/share/vulkan/icd.d/*.json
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
