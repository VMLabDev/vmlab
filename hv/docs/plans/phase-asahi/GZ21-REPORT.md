---
slug: phase-asahi-gz21
kind: verification
created: 2026-12-08
card: 1794
---

# GZ21 of phase asahi GS3: the facts of the Vulkan driver, a measured spike

The report of row GZ21 of `GS1-GPU.md`. It answers GU14, GU15 for the
Vulkan tests, and GU16, and it confirms or changes GD18 and GD22. The codes
are those of `GS1-GPU.md`. Codes `F1` to `F10` are new and belong to this
report. Every number is *measured* on helios on 2026-12-08 unless it says
otherwise. The scripts and the probe are in `measure/gz21/`, their output
in `measure/gz21/logs/`. No feature code, no Apple file (C1, C2). Nothing of
Mesa or of the conformance tree is in the repo: the logs hold counts, the
mnemonics of Mesa's disassembler and a few of its lines as examples.

## The answers in short

- **GU14: yes.** Mesa's Vulkan driver at the pin of GW2 starts on Mesa's
  test device in a container with no GPU. `deqp-vk` of GW8 runs the eight
  groups of GZ28 on it, 72,313 cases. The compiler prints every program,
  and the driver's own decoder prints the streams.
- **GD22 is confirmed, with one limit (F4).** The decoder stops at a draw
  that a GPU kernel writes: 86 of the 675 cases of the group `draw`. The
  programs of those cases are still printed.
- **GU15: a texture at an offset that a thread computes is rare.** Of
  128,804 shaders compiled, 18,220 take a texture or an image. 46 of them
  compute the offset of the descriptor in the main part, for each thread.
  All 46 are in one subgroup, `glsl.opaque_type_indexing` (table "Textures
  by descriptor").
- **GD18 is changed (F1).** The Vulkan driver does not leave the descriptor
  to the main part. The preamble of the program copies it from memory into
  a texture state register, and the main part samples `ts<n>` as a program
  of the GL driver does. So rung 1 is "the preamble": its offset is a
  constant in 16,880 handles and a value that the preamble computes in 184.
  A third form is in 1,505 shaders: the main part takes the descriptor from
  memory at an offset that it reads from a uniform register. Rung 2, the
  probe, is left for the 46.
- **GD19 gets a second source of samplers (F2).** A sampler reaches a
  sample instruction as a sampler state register that the preamble fills
  from the descriptor set, or as a heap index in a register.
- **GU15: the instructions.** The eight groups reach 89 of Mesa's mnemonics
  in 498,279 instructions of 8,120 distinct parts. The table of
  `vmlab-hv-agx` decodes 492,369 of them (98.8 %) and prints each as Mesa
  does. The 5,910 that it refuses are of 24 mnemonics, all of them named by
  a card of GS2 or GS3 (table "The instructions against the table").
- **GU16.** GH12, GH13 and GH14 hold on RADV and on both lavapipes, each
  with a draw that is compared on the CPU. GH15 does not hold anywhere:
  no host has an ASTC format (F8). GH16 holds on RADV and on the gate's
  lavapipe, and not on the lavapipe of the CI runner.
- **One fact matters for GZ22 (F3).** The first Vulkan program, a clear, a
  triangle and a read back, is one render command and one compute command.
  The read back is a kernel of the driver whose preamble copies a texture
  descriptor into `ts0`. GZ22 meets rung 1 before GZ23.

## The builds

| What | Version | Where |
|---|---|---|
| Mesa, the Vulkan driver `asahi` and the tool `drm-shim` | `mesa-26.3.1`, commit `fec8830e` (GW2), `debugoptimized` | `archlinux:latest`, `build.sh` |
| The driver as it names itself on the test device | `Honeykrisp`, `Apple M1 (G13G A0)`, Mesa 26.3.1 (git-fec8830e9c), API 1.4.363, conformance 1.4.0.0 | `vulkaninfo --summary` |
| VK-GL-CTS, `deqp-vk` for the surfaceless target | `opengl-es-cts-3.2.14.1`, commit `067e8832` (GW8), `Release` | the same container |
| The container's tools | LLVM and clang 23.1.5, gcc 16.2.1, glslang and SPIRV-Tools 1.4.363.0, `vulkan-icd-loader` 1.4.363.0, libdrm 2.4.134 | `logs/shim/versions-build.txt`, `versions.txt` |

`build.sh` is `hv/scripts/agx-deqp.sh` with `-Dvulkan-drivers=asahi`, no
Gallium driver and `ninja deqp-vk`. Two things were needed beyond that
script. The surfaceless target of the CTS asks for GLES libraries when it
is configured, and `deqp-vk` loads `libGLESv2.so.2` when it starts, so the
container has `libglvnd`. And the driver loads `libSPIRV-Tools.so`. The
driver is 64 MB with its debug data. `deqp-vk` for x86-64 is 97 MB, 83 MB
stripped, and its data directory 17 MB. That is not GU18's answer, which is
for aarch64, and it says that GD24's "several hundred megabytes" is too
high.

## GU14: the driver on the test device

Mesa's `asahi` drm-shim (`libasahi_noop_drm_shim.so`, preloaded) answers
the parameter call as an M1 (G13G) and creates buffers in host memory. The
Vulkan driver needs nothing more to start. Unlike the GL driver in
`agx-deqp.sh`, it needs no preload of ours for fences: the shim's stubs of
the sync object calls return success, and the driver takes that as
"signalled".

`shim.sh` runs `deqp-vk` in a container that is given no device, so no GPU
is opened and no software Vulkan runs on helios (MD15). The must-pass list
`vk-default` of GW8 gives the cases. `shimrun.py` runs them in pieces, 16
at a time, a line of output at a time, and goes on after a case that stops
the program.

| Group of GZ28 | Cases | Not supported by the driver | Ran | Time, 16 wide |
|---|---|---|---|---|
| `api.smoke` | 6 | 0 | 6 | 1 s |
| `draw.dynamic_rendering.primary_cmd_buff.basic_draw`, `indexed_draw`, `indirect_draw` | 675 | 0 | 675 | 11 s |
| `compute.pipeline.basic` | 78 | 5 | 73 | 1 s |
| `glsl` | 23,927 | 3,522 | 20,405 | 151 s |
| `texture` | 28,069 | 17,402 | 10,667 | 657 s |
| `query_pool` | 18,256 | 98 | 18,158 | 1,015 s |
| `geometry` | 199 | 20 | 179 | 3 s |
| `tessellation` | 1,103 | 713 | 390 | 15 s |
| All | 72,313 | 21,760 | 50,553 | |

The case counts equal GF44's. "Not supported" is what the test says after
it read the features that the driver states, so it is the same in the
guest: the baseline of GZ28 has 50,553 cases to run, not 72,313 (F10).

The shim executes nothing, so the pass rate of this run means nothing and
is not a baseline: a case passes here only when it compares nothing that
the GPU wrote. What stops a case on the shim:

- 3,422 cases of `query_pool` end with `VK_ERROR_DEVICE_LOST`: they wait
  for a query result that nothing writes (F5). `deqp-vk` ends its run after
  each, which is why this group takes 1,015 s.
- 4 cases of `query_pool` stop on an assertion of the driver,
  `hk_CreateQueryPool: handles are nonzero`. The shim gives a buffer the
  handle 0 there. It is the shim's, not the driver's.
- No case of the eight groups waits for ever.

## GU15: the programs

With `AGX_MESA_DEBUG=shaders` the compiler prints the NIR and the
disassembly of each shader that it compiles. `count.py` cuts the output
into shaders and into distinct parts (a main part or a preamble, as
`hv/scripts/agx-oracle/deqp.py` does for GZ8's corpus).
`MESA_SHADER_CACHE_DISABLE=true` keeps the disk cache out.

| Group | Shaders compiled | Distinct parts | Of them preambles | Instructions | Mnemonics |
|---|---|---|---|---|---|
| `api.smoke` | 8 | 3 | 0 | 19 | 6 |
| `draw` | 1,525 | 15 | 3 | 386 | 26 |
| `compute.pipeline.basic` | 77 | 76 | 31 | 2,612 | 55 |
| `glsl` | 39,795 | 7,165 | 1,249 | 251,507 | 75 |
| `texture` | 21,336 | 80 | 21 | 1,904 | 41 |
| `query_pool` | 62,335 | 130 | 50 | 3,526 | 35 |
| `geometry` | 911 | 176 | 42 | 8,041 | 47 |
| `tessellation` | 2,817 | 475 | 144 | 230,284 | 46 |
| All | 128,804 | 8,120 | 1,540 | 498,279 | 89 |

The instructions are those of the distinct parts. `glsl` and `tessellation`
hold 97 % of them. `texture` and `query_pool` compile the same few programs
thousands of times. By stage, the shaders are 59,028 vertex, 48,187
fragment, 11,767 compute, 7,896 geometry and 1,926 tessellation control.
The compute shaders of `draw`, `query_pool`, `geometry` and `tessellation`
are the tests' own and the driver's lowering of geometry and tessellation
(GF39), compiled at run time.

### The instructions against the table

`decode.sh` copies `vmlab-hv-agx/src` of this branch into the work folder
and runs `decode.rs` there, the body of `tests/deqp.rs` without its
assertions, over the eight corpora. Nothing is built in the checkout.

| Group | Instructions | Decoded and printed as Mesa prints them | Refused | Parts wholly in the table |
|---|---|---|---|---|
| `api.smoke` | 19 | 19 | 0 | 3 of 3 |
| `draw` | 386 | 385 | 1 | 14 of 15 |
| `compute.pipeline.basic` | 2,612 | 2,479 | 133 | 49 of 76 |
| `glsl` | 251,507 | 245,832 | 5,675 | 6,836 of 7,165 |
| `texture` | 1,904 | 1,863 | 41 | 58 of 80 |
| `query_pool` | 3,526 | 3,525 | 1 | 129 of 130 |
| `geometry` | 8,041 | 7,986 | 55 | 149 of 176 |
| `tessellation` | 230,284 | 230,280 | 4 | 471 of 475 |
| All | 498,279 | 492,369 | 5,910 | 7,709 of 8,120 |

No instruction is decoded and printed in other words than Mesa's. The
5,910 refused, by Mesa's mnemonic and by the card that owns each:

| Refused | Count | What it is | Card |
|---|---|---|---|
| `lload`, `lstore` | 1,465 and 1,467 | local memory of a kernel | GZ15 |
| `load` with `ts<n>` or `ss<n>` as its target | 922 | the state store of a preamble (F1, F2) | GZ23 |
| `stack_store`, `stack_load`, `stack_adjust` | 890, 520, 22 | the spill stack | GZ10 |
| `atomic`, `latomic` | 159 and 36 | atomics | GZ15 |
| `ballot`, `shuffle`, `simd` | 146, 135, 8 | subgroup instructions | GZ17 |
| `barrier` and the 11 memory, device, image and unknown barriers | 37 and 84 | barriers of a kernel | GZ15 |
| `imgw` | 19 | an image write | GZ16 |

Every other form of `load` decodes: the 922 are exactly the state stores
(`logs/shim/*.json`, "copy into a ... state register"). So the eight groups
reach nothing that the design has no card for. Decoding is the check D of
GD5 only. Whether a part translates (T) is for the cards that own the
forms: `smpf` and `smpi` with a texture from memory or a sampler by
register decode today and have no translation (GZ23, GZ24).

`simd` (`simd r1, r1, iadd`, 8 times in `geometry`) is the subgroup
arithmetic that the design gives to GZ17. No corpus of the repo held it
before.

### Textures by descriptor

The Vulkan driver gives each texture and image to the compiler as a handle
`@bindless_image_agx (<offset>) (desc_set=<n>)`: the descriptor is in
memory at the address in uniform register `<n>` plus the offset (GF35).
`count.py` reads each handle in the printed NIR and puts it in one of four
classes, by the function that holds it and by its offset.

| Class | Where the offset comes from | Handles, all groups | What the model must do |
|---|---|---|---|
| A | The preamble, a constant | 16,880 | Read the uniform word of the base, add the constant, read the descriptor. Static. |
| B | The preamble, a value that the preamble computes | 184 | Know what the preamble computed before the draw. |
| C | The main part, a uniform register that the preamble wrote | 1,505 | As B. The offset is the same for every thread. |
| D | The main part, a value that the thread computes | 184 | Rung 2 of GD18, or a refusal. |

No handle of the main part has a constant offset. By group, in shaders as
compiled (a shader is counted in the highest class that one of its handles
has):

| Group | Shaders with a texture or image | A only | B | C | D |
|---|---|---|---|---|---|
| `compute.pipeline.basic` | 10 | 10 | 0 | 0 | 0 |
| `glsl` | 7,516 | 5,919 | 46 | 1,505 | 46 |
| `texture` | 10,668 | 10,668 | 0 | 0 | 0 |
| `geometry` | 26 | 26 | 0 | 0 | 0 |
| `api.smoke`, `draw`, `query_pool`, `tessellation` | 0 | | | | |
| All | 18,220 | 16,623 | 46 | 1,505 | 46 |

As distinct shaders (the same NIR counted once) `glsl` has 1,572 with a
texture, 407 with a handle in the main part and 46 in class D.

- **Class D is 46 cases**, all named
  `glsl.opaque_type_indexing.sampler.dynamically_uniform.*`: an array of
  samplers indexed by a value that the shader computes. That is 0.25 % of
  the shaders with a texture, and 46 of the 50,553 cases that run. Each
  has 4 such handles.
- **Class B is the other 46 shaders of `opaque_type_indexing`** (the
  subgroup `uniform`): the index is a uniform of the program, so the
  compiler moves the whole computation into the preamble.
- **Class C is 1,505 cases of `glsl.texture_functions`** (the functions
  with an explicit level or gradient, and `texelfetch`). Their descriptor
  set's address is in uniform register 36 or 40, where class A has 8 to
  28. The compiler does not move a
  handle into a state register when that register number is 32 or more
  (`agx_nir_opt_preamble.c`, "encoding restriction"), so the main part
  keeps the memory form and reads the offset with `@load_preamble`.

In the disassembly of the distinct parts the same shows as operands:

| Form in Mesa's disassembly | `compute` | `glsl` | `texture` | `geometry` |
|---|---|---|---|---|
| `load ts<n>, du<m>, <constant>` (A) | 8 | 407 | 23 | 10 |
| `load ts<n>, du<m>, r<k>` (B) | 0 | 32 | 0 | 0 |
| `load ss<n>, du<m>, <constant>` | 0 | 387 | 17 | 6 |
| `load ss<n>, du<m>, r<k>` | 0 | 32 | 0 | 0 |
| `smpf` with `ts<n>` and `ss<n>` | 0 | 1,277 | 38 | 6 |
| `smpf` with `ts<n>` and a sampler in a register | 0 | 1,063 | 31 | 6 |
| `smpf` with `du<m>, r<k>` (C, D) and a sampler in a register | 0 | 772 | 0 | 0 |
| `smpi` with `ts<n>` and `ss<n>` | 3 | 75 | 13 | 3 |
| `smpi` with `du<m>, r<k>` (C, D) and `ss<n>` | 0 | 70 | 0 | 0 |
| `imgw` with `ts<n>` | 5 | 10 | 1 | 3 |

Two limits of the compiler bound class A and B (*read*, not measured: no
case of the eight groups reaches them). The preamble has room for 16
texture handles and 16 samplers
(`preamble_storage_size` in `agx_nir_opt_preamble.c`), so the 17th texture
of a program stays in the main part. And the limit of register 32 above.

## GD22: the streams

With `ASAHI_MESA_DEBUG=trace` the driver hands each command that it
submits to Mesa's decoder (`agxdecode_drm_cmdbuf` in `hk_queue.c`), and
`AGXDECODE_DUMP_FILE=stderr` puts the text into the output. The variable is
the device's, not the compiler's `AGX_MESA_DEBUG`. The decoder prints the
stream block by block, the word lists with the disassembly of their
programs and preambles, and the fields of the job. It reads all of it from
the buffers of the shim. `streams.py` counts the blocks.

| Group | Cases with a stream | Render commands | Compute commands | `Stream Link` | `Index List` | Stopped the decoder |
|---|---|---|---|---|---|---|
| `api.smoke` | 4 of 6 | 4 | 4 | 0 | 4 | 0 |
| `draw` | 675 of 675 | 659 | 1,496 | 811 | 697 | 86 |
| `compute.pipeline.basic` | 72 of 78 | 0 | 80 | 14 | 0 | 0 |

- Both streams link (GF32): 811 links in `draw`, 14 in `compute`.
- Every command of these three groups names a stream. The decoder prints
  32 fields of a job, and the sampler heap, the occlusion buffer and the
  helper program are not among them, so GF36 and GF37 are not shown by
  this run.
- **The 86 that stop the decoder are the indexed indirect draws** (12 of
  `basic_draw.draw_indexed_indirect`, 74 of `indirect_draw.indexed*`), and
  no other case. This is GF33 seen from the host: the driver leaves a hole
  in the VDM stream for the kernel `libagx_draw_robust_index` to fill, the
  decoder runs before any kernel, reads words that nothing wrote as a
  stream link to `0x8bffff8c00`, and stops on its assertion (F4).

## GU16: GH12 to GH16 on the hosts

`gz21probe.c` with five shaders, run by `probe.sh`. The six SPIR-V modules
pass `spirv-val --target-env vulkan1.3` (`logs/spirv.log`).

| Name here | Driver | Where |
|---|---|---|
| RADV | Mesa 26.2.6-arch3.1, API 1.4.354, conformance 1.4.5.3 | `renderD129` of helios, the AMD Raphael iGPU, under C2 |
| lavapipe (gate) | Mesa 26.3.1-arch1.3, LLVM 23.1.5, API 1.4.363 | `archlinux:latest` with `vulkan-swrast` 1:26.3.1-3, the container of `measure/gz6/run.sh` |
| lavapipe (CI) | Mesa 25.2.8-0ubuntu0.24.04.5, LLVM 20.1.2, API 1.4.318 | `ubuntu:24.04` with `mesa-vulkan-drivers`, the package of the CI runner (`build/hv-pins.toml`, group `test`) |

| Row | What was asked of the host | RADV | lavapipe (gate) | lavapipe (CI) |
|---|---|---|---|---|
| GH12 | The seven features of descriptor indexing that the test names | all on | all on | all on |
| GH12 | `maxDescriptorSetUpdateAfterBindSamplers`, `...SampledImages`, `...StorageImages`, and the same for one stage | 8,388,606 each | 1,015,808 each | 1,000,000 each |
| GH12 | `maxSamplerAllocationCount` | 65,536 | 32,768 | 32,768 |
| GH12 | The draw below | right, 256 of 256 pixels | right | right |
| GH13 | `occlusionQueryPrecise` | on | on | on |
| GH13 | Counts with 1 sample: 70, 79, 0 and 4,096 | right | right | right |
| GH13 | Counts with 4 samples: 280, 316, 0 and 16,384 | right | right | **315, 364**, 0, 16,384 (F7) |
| GH14 | `maxColorAttachments` | 8 | 8 | 8 |
| GH14 | Eight attachments, the local read of all eight in one draw | right | right | right |
| GH14 | `shaderOutputLayer`, two layers from one draw | on, right | on, right | on, right |
| GH14 | Sample counts of a colour attachment | 1, 2, 4, 8 | 1, 4, 8 (F6) | 1, 4 (F6) |
| GH15 | `textureCompressionASTC_LDR`, the 28 ASTC LDR formats | **off, 0 of 28** | **off, 0 of 28** | **off, 0 of 28** |
| GH16 | `VK_EXT_sample_locations` | yes: 1, 2, 4 and 8 samples, grid 2 by 2, 4 bits | yes: 4 and 8 samples, grid 1 by 1, 4 bits | **no** |

**The draw of GH12.** One descriptor set has an array of 4,000 samplers, an
array of 65,536 storage images and an array of 65,536 sampled images whose
count is given when the set is allocated. The arrays have no size in the
shader. All three are partly bound and updated after bind: 4,000 samplers,
16 textures and 4 storage images are written, spread from index 0 to index
65,535, and half of the image descriptors are written after
`vkCmdBindDescriptorSets`. Each of 256 pixels reads its three indices from
a buffer, so no index is uniform. The texture and the sampler are separate
objects joined in the shader, as GD19 needs: an odd sampler has a white
border and an even one clamps, and the pixel shows which one sampled. The
sizes are those of GH12: 4,000 is what the Vulkan driver states, and 65,536
the model's own limit. Both are far under every host's limit, and the
driver's own limit of 2^20 descriptors (`HK_MAX_DESCRIPTORS`) is under
RADV's and just over lavapipe's (1,015,808 and 1,000,000).

**GH13.** Four queries in one dynamic rendering: one draw under a scissor
of 10 by 7, two draws (10 by 7 and 3 by 3), no draw, and the whole target
of 64 by 64. A fifth query without the precise flag gives 9 on every host,
so no host counts roughly here.

**GH14.** A first draw writes n + 1 into attachment n. A second draw in the
same rendering reads all eight as input attachments in the layout
`RENDERING_LOCAL_READ`, after a barrier inside the rendering, and writes
into attachment n what n and n + 1 held. The bytes read back are 3, 5, 7,
9, 11, 13, 15 and 9 on every host.

Not measured: GH12 from a vertex or a compute shader (the draw indexes in
the fragment shader), sample locations in a draw (only the extension and
its properties), and ASTC on a host that has it, as helios has none.

## GD18 and GD22: confirmed or changed

**GD22 is confirmed.** The Vulkan driver is a second front of the harness
on the host today: 8,120 distinct parts from 72,313 cases in 31 minutes at
16 processes, with no guest. `build.sh`, `shim.sh` and `count.py` are that
front as scripts. Three details for the card that puts a corpus of it into
the harness:

- The corpus is the programs. The streams are a help for a person, and the
  decoder stops at a draw that a kernel writes (F4).
- The corpora are 30 MB as text (`glsl` 15 MB, `tessellation` 13 MB),
  against GZ8's 5,038 parts. A corpus in the repo wants a choice of groups
  or of parts.
- The fallback of GD22 ("the corpus comes from the guest") is not needed,
  so GR23's growth of GZ21 and GZ28 "by a size each" does not happen.

**GD18 is changed.** The three rungs stay, and what each holds moves:

1. **Rung 1 is the preamble, not a constant in the main part.** GD18 says
   "the translator follows the offset register of a sample or an image
   instruction back to its definition". No program of the eight groups has
   that form with a constant. The form that 16,623 of 18,220 shaders have
   is a `load ts<n>, du<m>, <constant>` in the preamble and a plain `ts<n>`
   in the main part. GD18 names it in one sentence ("the same for a
   descriptor that the pre-shader copies into a state register"). It is the
   main case, and it needs no trace: the offset is an immediate of the
   state store.
2. **A new rung between 1 and 2: the model learns what the preamble
   computed.** Class B (the state store's offset is in a register of the
   preamble) and class C (the main part's offset is a uniform register that
   the preamble wrote) are 1,551 shaders, 8.5 % of those with a texture.
   In both the offset is one value for the whole draw, and it is known when
   the preamble has run. A preamble is straight code that reads uniforms
   and memory and writes uniform and state registers. Two options:
   - O1, the recommendation: the model runs the preamble of such a program
     on the host CPU before the draw, reads the offsets from its result,
     and binds the textures as rung 1 does. The translator's own executor
     (`vmlab-hv-agx/src/exec.rs`) runs translated straight code today for
     the harness. It costs one run of a few dozen instructions for a draw,
     and no second draw.
   - O2: send classes B and C to the probe of rung 2. It needs no new
     path, and it costs a second run of every such draw: 1,505 cases of
     `glsl.texture_functions` would take the probe for a texture that a
     constant names.
3. **Rung 2, the probe, is for class D only**: 46 shaders, one subgroup. By
   GR17's own rule the probe is not the common case, so GZ24 stays M and
   GR23's "if rung 2 is the common case, GZ24 is L" does not happen for
   the Vulkan tests. Whether it is worth building before GZ30 has measured
   zink is the leader's call: without it these 46 cases are refused by name
   (GX16), and the table of host images of GH12 is not needed for the
   baseline of GZ28.

GD18's other sentences hold: the descriptor is read from guest memory, the
host copy is keyed by it (GD4), and a scan of a descriptor set is not
sound.

**GD19 is changed in one point (F2).** "A shader names a sampler by the
16-bit index" is one of two ways. See F2.

## Findings beside the questions

- **F1. The preamble copies descriptors into state registers.** The
  detail behind the change of GD18. Mesa's compiler treats a handle as a
  value that it may compute once for a draw: `agx_nir_opt_preamble.c` moves
  `bindless_image_agx` and `bindless_sampler_agx` into the preamble
  whenever their offset does not depend on the thread, and the preamble
  ends in a `tex_state_store` or a `sampler_state_store`
  (`agx_emit_store_preamble` in `agx_compile.c`). Mesa's disassembler
  prints the two as `load ts<n>, du<m>, <offset>` and
  `load ss<n>, du<m>, <offset>`. The table of `vmlab-hv-agx` refuses both
  today (922 in the corpora). The word list of such a program has no
  `USC Texture` word for that register: the model's texture reader has
  nothing to read until the state store is translated.
- **F2. A sampler reaches a sample instruction in two ways.** The preamble
  copies a sampler descriptor from the descriptor set into a sampler state
  register (`load ss<n>`, 442 in the corpora): the bytes are in the set,
  in the field `sampler` of the driver's sampled image descriptor, not in
  the heap. And the main part takes a heap index in a register (`smpf` with
  a register where `ss<n>` stands, 1,872 of the 3,193 `smpf`): the driver
  loads the index from the descriptor as data, for a sampler whose border
  colour it emulates (`lower_tex` in `hk_nir_lower_descriptors.c`). A
  sampled texture of the Vulkan tests is compiled into both, with a `csel`
  on the kind of border between them. So GD19's heap is needed, and beside
  it the model reads a sampler from the address that a state store names.
  Both are in GZ23.
- **F3. The first Vulkan program needs a compute command and rung 1.**
  `dEQP-VK.api.smoke.triangle` clears, draws a triangle and reads back with
  `vkCmdCopyImageToBuffer`, which is what GZ22's `gs3-vk` does. On the shim
  it is one render command and one compute command
  (`logs/shim/smoke.streams.json`). The compute command is the driver's
  copy as a kernel: a grid of 256 by 256 in groups of 32 by 32, a preamble
  with `load ts0, du2, 48`, and a main part of 24 instructions with
  `smpi ... ts0, ss0 ... 2d_array` and a `store` of bytes. So the read back
  of GZ22 needs the CDM walk (GZ14, built), a kernel with `smpi` and
  `store`, and the state store of class A, which the plan gives to GZ23.
  This is an early answer to GU21. Three options for GZ22:
  - O1, the recommendation: GZ22 takes the state store with a constant
    offset (class A) for textures, and GZ23 keeps the samplers, class B and
    C and the heap. Class A is small and every later card needs it.
  - O2: `gs3-vk` reads back without a copy command, from an image that the
    program maps. The driver's image layouts make that a second unknown.
  - O3: GZ22 runs after GZ23.
  The render target of that case is also a compressed image
  (`Compressed: true` in the store program's descriptor). GS1 stores to
  such targets for the GL driver already. It is named here so that GZ22
  does not meet it as a surprise.
- **F4. The decoder stops at a draw that a kernel writes.** See "GD22: the
  streams". It is a limit of the host front, not of the model: the model
  reads the VDM stream after the compute job in front of it has run
  (GD9). It confirms GF33 with a count: 86 of 675 cases of `draw` take the
  hole, every indexed indirect draw and no other.
- **F5. A query that the GPU answers loses the device on the shim.**
  3,422 of 18,256 cases of `query_pool` (3,350 of `statistics_query`, 48 of
  `occlusion_query`). Their programs are compiled before the wait and are
  in the corpus.
- **F6. Lavapipe has no colour attachment of 2 samples.** The gate's
  lavapipe states 1, 4 and 8 samples, the CI's 1 and 4. The Vulkan driver
  states 1, 2 and 4 (`hk_physical_device.c`). A guest target of 2 samples
  has no host target of the same count on the software Vulkan. GP-l (GZ26)
  needs a rule for it: render with 4 samples and write back 2, or refuse a
  2-sample target by name on such a host.
- **F7. The CI's lavapipe counts samples outside a scissor with 4
  samples.** A scissor of 10 by 7 gives 315 samples for 280, and 3 by 3
  gives 49 for 36: two more samples along two edges and one at the corner
  (2 x 10 + 2 x 7 + 1 = 35). The whole target is right (16,384), and 1
  sample is right. The gate's lavapipe (26.3.1) and RADV are right. So a
  test of GZ25 that compares an occlusion count under a scissor with 4
  samples passes in the gate and fails on the CI runner's Mesa 25.2.8.
- **F8. No host has ASTC, and the texture group names it.** RADV on the
  Raphael iGPU and both lavapipes state `textureCompressionASTC_LDR` off
  and no feature for any of the 28 formats. The Vulkan driver states it on.
  3,876 cases of the group `texture` name ASTC, and the driver runs 2,352
  of them. So GH15's "where the host lacks it" is every host that the
  project tests on, and GZ26's choice (a decoder of ours, *est.* 1,500
  lines, or a refusal by name) decides 2,352 cases of GZ28's baseline.
- **F9. The groups of GZ28 name sparse and no sample locations.** 12,407
  of the 72,313 case names hold `sparse` (2,677 in `glsl`, 9,730 in
  `texture`), and Mesa prints the sparse form of a sample for such a
  program (`smpi ... sparse`): they wait for GZ27. No case of the eight
  groups names sample locations (17,399 names of the whole list do). So
  GH16 decides nothing in GZ28's baseline as the row lists it.
- **F10. The baseline of GZ28 is 50,553 cases, not 72,313.** The driver
  does not support 21,760 of them, 17,402 in `texture` alone. On the shim
  the 72,313 take 31 minutes at 16 processes, which is the compile time of
  the driver and the test's own work, not GU18's answer.

## What was not measured

- GU15 for zink's GL programs (GZ30).
- Any case in the guest. A case that passes on the shim says nothing.
- The Vulkan tests outside the eight groups of GZ28, among them
  `binding_model` and `descriptor_indexing`, where class D is the subject
  of the test.
- Whether the model's executor runs a preamble of class B as it is: O1 of
  GD18 above is a recommendation from the form of the code, not a run.
- The kernel log of helios for GPU errors. The accounts of the card cannot
  read it. Every Vulkan call of the probe on `renderD129` returned
  success.

## C2 and MD15

The probe on `renderD129` ran with `VK_DRIVER_FILES` set to RADV's ICD
alone, under `flock win3d-gpu-AMD1.lock` with `timeout 1800`, and held the
lock for under one minute. No sudo for the GPU, no bind, no unload,
`renderD128` not opened. No software Vulkan ran on helios outside a
container. The work folder is `/home/vmlab/src/stc/b1794` (5.9 GB). No VM
and no daemon was started.

## Commands

```sh
# On helios as vmlab. src is a copy of measure/gz21/ of this directory.
b=/home/vmlab/src/stc/b1794

# GU14, GD22: Mesa's Vulkan driver, the drm-shim and deqp-vk, in a container.
bash $b/src/build.sh $b/w

# GU14, GU15: the eight groups on the shim, programs and streams, counted.
JOBS=16 bash $b/src/shim.sh $b/w $b/src
#   for each group: AGX_MESA_DEBUG=shaders shimrun.py ... ; count.py ...
#   for smoke, draw, compute: ASAHI_MESA_DEBUG=trace AGXDECODE_DUMP_FILE=stderr
#     shimrun.py ... ; streams.py ...
#   -> $b/w/shim/<group>.json, <group>.jsonl, <group>.streams.json
# One group again: JOBS=16 bash $b/src/shim.sh $b/w $b/src query_pool

# GU15: the corpora through the table of vmlab-hv-agx. $b/repo holds
# hv/crates/vmlab-hv-agx/src of this branch.
PATH=$HOME/.cargo/bin:$PATH bash $b/src/decode.sh $b/w $b/src $b/repo
#   -> $b/w/shim/decode.txt

# GU16: the probe on renderD129 under the lock and on the two lavapipes.
bash $b/src/probe.sh $b/probe2 $b/src
#   VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
#     flock -w 3600 win3d-gpu-AMD1.lock timeout 1800 \
#     ./gz21probe drm:129 .                               > radv.log
#   docker run --rm archlinux:latest ... gz21probe llvmpipe > lavapipe-arch.log
#   docker run --rm ubuntu:24.04 ... gz21probe llvmpipe     > lavapipe-ubuntu.log

# The driver on the shim, by hand:
docker run --rm -v $b/w:/w:ro archlinux:latest bash -c '
  pacman -Sy --noconfirm vulkan-icd-loader vulkan-tools libdrm spirv-tools
  LD_PRELOAD=/w/inst/lib/libasahi_noop_drm_shim.so \
  VK_DRIVER_FILES=/w/inst/share/vulkan/icd.d/asahi_icd.x86_64.json \
  vulkaninfo --summary'
```

`logs/shim/run.log` is the output of `shim.sh`. Its first two lines for
`query_pool` are of a run in which `shimrun.py` did not go on after a case
that lost the device (11,211 cases not run). The last two lines are the
run that this report counts. The program counts in the log's lines for
`glsl` name "computed in main" what the report splits into class C and D:
`logs/shim/glsl.json` is the count with the split.

## Sources

Read for facts under D3, nothing copied: of Mesa at `fec8830e`,
`src/asahi/drm-shim/asahi_noop.c`, `src/drm-shim/device.c`,
`src/asahi/lib/agx_device.c` and `decode.c` (the debug flags and the dump
file), `src/asahi/compiler/agx_compile.c` and `agx_nir_opt_preamble.c`,
`src/asahi/vulkan/hk_nir_lower_descriptors.c`, `hk_cmd_draw.c`,
`hk_cmd_buffer.h`, `hk_queue.c`, `hk_physical_device.c` and `hk_private.h`.
Of VK-GL-CTS at `067e8832`, the case names of
`external/vulkancts/mustpass/main/vk-default`. Of this repo,
`hv/scripts/agx-deqp.sh`, `hv/scripts/agx-oracle/deqp.py`,
`vmlab-hv-agx/tests/deqp.rs` and `measure/gz13/`.
