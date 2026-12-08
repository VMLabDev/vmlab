---
slug: phase-asahi-gz13
kind: verification
created: 2026-12-08
card: 1780
---

# GZ13 of phase asahi GS2: the host compute facts, a measured spike

The report of row GZ13 of `GS1-GPU.md`. It answers GU7 (GH7 to GH11) and
GU9 with a test program of ours, `measure/gz13/gz13probe.c`, and its
kernels, run on helios on 2026-12-08 on the host GPU and on two software
Vulkans. The codes are those of `GS1-GPU.md`. Codes `F1` to `F7` are new
and belong to this report. Every number is *measured* unless it says
otherwise. The raw output is in `measure/gz13/logs/`. No feature code, no
Apple file (C1, C2).

## The answers in short

- **GH7 holds on RADV and not on lavapipe.** Both run 1,024 threads on one
  axis. RADV states 65,536 bytes of work group memory, lavapipe 32,768 (F2).
- **GH8 holds.** The eleven atomic operations are right by a device address
  and on work group memory, on all three drivers.
- **GH9 holds.** All three drivers have the explicit layout with 8-bit and
  16-bit access, and it is right where threads write neighbouring bytes.
- **GH10.** Lavapipe binds 41 of the 57 formats tried as a storage image,
  RADV 49. Each of them loads and stores without a format in the shader.
  BGRA8 is among them on both.
- **GH11 and GU9 hold.** The prefix sum in the form of GD13 equals the sum
  on the CPU in every run, on all three drivers. One work group costs 0.03
  to 0.08 ms on RADV and 0.17 to 0.35 ms on lavapipe.
- **GD11 is confirmed with two changes** (F2, F3) **and GD13 is confirmed
  with its details fixed** (F3, F4). The fallback of GD13 is not needed.
- **One fact is new and matters more than the rest (F1):** memory that a
  kernel reaches by a device address must be declared `coherent`. Without
  it, RADV gives a thread values from before another thread's store, after
  a barrier.

## The drivers

| Name here | Driver | Where |
|---|---|---|
| RADV | Mesa 26.2.6-arch3.1, API 1.4.354, conformance 1.4.5.3 | `renderD129` of helios, the AMD Raphael iGPU, under C2 |
| lavapipe (Arch) | Mesa 26.3.1-arch1.3, LLVM 23.1.5, API 1.4.363 | `archlinux:latest` with `vulkan-swrast` 1:26.3.1-3, the container of `measure/gz6/run.sh` |
| lavapipe (CI) | Mesa 25.2.8-0ubuntu0.24.04.5, LLVM 20.1.2, API 1.4.318 | `ubuntu:24.04` with `mesa-vulkan-drivers`, the package of the CI runner (`build/hv-pins.toml`, group `test`) |

The card names the container of `measure/gz6/run.sh` for the software side.
The row names the software Vulkan of the CI, which is the Ubuntu package
(`GZ1-REPORT.md`, F2). The two differ by a Mesa version, so the probe ran on
both. Every answer is the same on both.

Helios: kernel `7.3.1-1-cachyos`, `vulkan-icd-loader` 1.4.363.0, glslang
16.6.0, SPIRV-Tools v2026.4, AMD Ryzen 9 9950X. Each of the 44 SPIR-V
modules passes `spirv-val --target-env vulkan1.3` (`logs/spirv.log`).

## GH7: the limits

| Limit | RADV | lavapipe (both) | GH7 needs |
|---|---|---|---|
| `maxComputeWorkGroupInvocations` | 1,024 | 1,024 | 1,024 |
| `maxComputeWorkGroupSize` x | 1,024 | 1,024 | 1,024 |
| `maxComputeSharedMemorySize` | 65,536 | 32,768 | 65,536 plus the array of GD13 |
| `subgroupSize` (minimum, maximum) | 64 (32, 64) | 8 (8, 8) | none: GD13 does not use it |

`limits-32k.spv` and `limits.spv` run 8 work groups of 1,024 threads with
32,768 and 65,536 bytes of work group memory. Every thread writes one word
in each 1,024 and, after a barrier, reads words that other threads wrote.
No word is wrong on any driver. On lavapipe the 65,536 bytes are over the
stated limit, and the kernel still runs right (F2).

The subgroup sizes confirm the reason for GD13: neither host has a subgroup
of 32.

## GH8: atomics

`atomics.comp` runs the operations of GF24 on 32-bit words: add, subtract,
exchange, compare and exchange, the unsigned and the signed minimum and
maximum, and, or, xor. GLSL has no atomic subtraction, so `run.sh` changes
one `OpAtomicIAdd` of the assembly into `OpAtomicISub`. The module holds
all eleven instructions (`logs/atomics.txt`).

| Memory | Threads | RADV | lavapipe (both) |
|---|---|---|---|
| 16 words by a device address | 65,536 on the same words | all 11 right | all 11 right |
| 16 words of work group memory | 64 groups of 1,024 | all 11 right in 64 groups | all 11 right in 64 groups |

The compare and exchange is a loop that counts up by one. It reached the
count of the threads and no thread gave up. So GD12 stands as written.
The 65,536 threads on 16 words took 125 ms on RADV and 47 to 60 ms on
lavapipe: a kernel that contends on one word is slow, as expected.

## GH9: the explicit layout

All three drivers have `VK_KHR_workgroup_memory_explicit_layout` with the
features `workgroupMemoryExplicitLayout`, `...ScalarBlockLayout`,
`...8BitAccess` and `...16BitAccess`.

`layout.comp` declares local memory as three blocks that alias: bytes,
16-bit values and words. In each step the neighbours of one word come from
different threads:

1. Thread t writes the bytes t, t + 1,024, and so on. After a barrier
   other threads read them as words and as 16-bit values.
2. The same with 16-bit stores, read as bytes and as words.
3. An atomic add of every thread on one word (the `latomic` of GD12), read
   as bytes and as 16 bits.

| Form | RADV | lavapipe (both) |
|---|---|---|
| Work group memory, 32,768 bytes | right, 5 runs | right, 5 runs |
| Work group memory, 65,536 bytes | right, 5 runs | right, 5 runs, over the limit (F2) |
| A slice of a buffer by address, 65,536 bytes for each group, `coherent` | right, 5 runs | right, 5 runs |
| The same without `coherent` | **wrong** in 11,634 of 40,960 threads (F1) | right, 5 runs |

## GH10: storage images

`image.comp` loads a texel of one storage image and stores it into another
of the same format, with no format in the shader
(`shaderStorageImageReadWithoutFormat` and `...WriteWithoutFormat`, on in
all three drivers). The probe compares the bytes of the two images, for two
byte patterns. A format that is a storage image has both "without format"
bits in every case.

| Formats | RADV | lavapipe (both) |
|---|---|---|
| R8, RG8, RGBA8: UNORM, SNORM, UINT, SINT | storage, same bytes | storage, same bytes |
| BGRA8 UNORM, A8B8G8R8 UNORM (packed) | storage, same bytes | storage, same bytes |
| R16, RG16, RGBA16: UNORM, SNORM, UINT, SINT, SFLOAT | storage, same bytes | storage, same bytes |
| R32, RG32, RGBA32: UINT, SINT, SFLOAT | storage, same bytes | storage, same bytes |
| A2B10G10R10 UNORM and UINT | storage, same bytes | storage, same bytes |
| B10G11R11 UFLOAT | storage, same bytes | storage, same bytes for normal numbers (below) |
| A2R10G10B10 UNORM | storage, same bytes | **not storage** |
| R5G6B5, B5G6R5, A1R5G5B5, R5G5B5A1, R4G4B4A4, B4G4R4A4 | storage, same bytes | **not storage** |
| E5B9G9R9 UFLOAT | storage (below) | **not storage** |
| RGBA8 sRGB, BGRA8 sRGB | **not storage** | **not storage** |
| RGB8 UNORM (three bytes) | not storage, not sampled | not storage, not sampled |
| D16, D32F, D24S8, D32FS8, S8 | not storage | not storage |
| Total of 57 | 49 storage | 41 storage |

- The atomic bit (`STORAGE_IMAGE_ATOMIC`) is set for R32 UINT, R32 SINT
  and R32 SFLOAT only, on all three drivers. This fits GD14: an image
  atomic is on one 32-bit channel.
- B10G11R11 on lavapipe: with the second pattern, which holds numbers
  whose exponent field is 0, 104 of 1,024 bytes differ after the load and
  the store. With normal numbers the bytes are the same. RADV gives the
  same bytes for both patterns.
- E5B9G9R9 on RADV: the first pattern gives the same bytes, the second
  differs in 204 of 1,024 bytes. That format has more than one encoding of
  a value, so a load and a store need not give the bytes back.

For GP-g this means: on the gate's lavapipe, the GLES 3.1 image formats
(*from memory*: RGBA32F, RGBA16F, R32F, the RGBA and R32 integer formats,
RGBA8, RGBA8 SNORM) are all storage formats, and BGRA8 is too. The formats
that go by address on lavapipe (GP-g, last sentence) are sRGB, the 16-bit
packed ones, A2R10G10B10 and E5B9G9R9. GZ6's worry about BGRA8 does not
happen on these two hosts.

## GH11 and GU9: the prefix sum in the form of GD13

`prefix.comp` is a prefix sum over a work group of 1,024 threads, written
from the description of GF26 and not from Mesa's source:

1. A subgroup inclusive scan of the input: an exchange.
2. A broadcast of the subgroup's total from lane 31: an exchange.
3. Lane 31 stores the total into local memory. A thread group barrier.
4. A loop while any thread is active. The first 32 threads scan the 32
   totals in local memory, one doubling step and one barrier in each turn.
5. The result is the scan of step 1 plus the total before the subgroup.

An exchange is what GD13 says: every thread writes its operand and whether
it is active into its slot of a hidden array, all threads pass a barrier,
and each thread reads the slots of its subgroup of 32. A thread past the
global size (GF21) is not active and still passes every barrier. A thread
passes 14 or 16 barriers, 11 of them in the loop.

The probe compares every word of the output with the sum on the CPU, for 1,
64 and 1,024 work groups, each with a full last group and with a last group
cut at 524 threads, 5 runs each. It also checks that a thread past the
global size stored nothing.

| Form of the hidden array | RADV | lavapipe (Arch) | lavapipe (CI) |
|---|---|---|---|
| Work group memory, two arrays in turn | right, 30 runs | right, 30 runs | right, 30 runs |
| Work group memory, one array | right, 30 runs | right, 30 runs | right, 30 runs |
| Buffer slice by address, `coherent`, two arrays | right, 30 runs | right, 30 runs | right, 30 runs |
| Buffer slice by address, `coherent`, one array | right, 30 runs | right, 30 runs | right, 30 runs |
| Buffer slice by address, not `coherent` | right, 30 runs (see F1) | right, 30 runs | right, 30 runs |

The time from the submit to the fence, the median of 5 runs, in ms:

| Kernel | Groups | RADV | lavapipe (Arch) | lavapipe (CI) |
|---|---|---|---|---|
| `plain.spv`: one load and one store, no barrier | 1 | 0.024 | 0.050 | 0.098 |
| | 1,024 | 0.23 | 0.22 | 0.28 |
| Prefix sum, work group memory, one array | 1 | 0.053 | 0.19 | 0.35 |
| | 64 | 1.17 | 0.77 | 1.10 |
| | 1,024 | 2.86 | 10.4 | 15.3 |
| Prefix sum, work group memory, two arrays | 1 | 0.033 | 0.17 | 0.32 |
| | 1,024 | 2.90 | 10.3 | 14.7 |
| Prefix sum, by address, `coherent`, one array | 1 | 0.079 | 0.18 | 0.35 |
| | 1,024 | 5.11 | 10.4 | 13.5 |
| Prefix sum, by address, not `coherent` | 1,024 | 4.57 | 10.7 | 12.3 |

So the exchange is correct and fast enough (GU9). A draw with transform
feedback has one prefix sum of one or a few groups (GF27): that is under
0.1 ms on RADV and under 0.4 ms on lavapipe. On lavapipe the first dispatch
of a pipeline costs 29 to 39 ms more, once (F6). 1,024 groups are one
million threads at 14 barriers each: 3 ms on RADV and 10 to 15 ms on
lavapipe. GR13 does not come from the barriers.

## GD11 and GD13: confirmed or changed

**GD11 is confirmed, with two changes.**

- Confirmed: local memory is work group memory with the explicit layout of
  GH9. Bytes, 16-bit values and words alias, neighbours from different
  threads are right, and `latomic` works on the same memory.
- Change 1 (F2): the size. The gate's lavapipe states 32,768 bytes and
  `USC Shared` can name 65,536. GD11 gets a rule for a kernel whose local
  memory and hidden array together pass the host's limit. Three options:
  - O1, the recommendation: such a kernel keeps its local memory in a slice
    of a buffer of the model for each work group, reached by address and
    declared `coherent`. Measured right on all three drivers in 8, 16 and
    32 bits. It costs 65,536 bytes for each work group of a dispatch, so
    the model splits a large launch into several dispatches.
  - O2: refuse such a kernel by name. Right if GU8 finds no such kernel.
  - O3: use work group memory over the limit on lavapipe. It ran right on
    both lavapipe versions. It is outside what the driver states, so it can
    stop working without notice.
- Change 2 (F3): the fallback of GD11 without GH9 ("an array of that
  width") is not needed on these hosts. All three have GH9 with both small
  widths.

**GD13 is confirmed. Its fallback (32 register files in one invocation) is
not needed.** The details that the measurement fixes:

- The hidden array is in the same memory as the kernel's local memory (F3):
  one block, the array behind the kernel's bytes. It counts against
  `maxComputeSharedMemorySize`.
- One array and a second barrier after the reads, or two arrays in turn and
  one barrier: both are right and the times do not differ. Recommended: one
  array. It is 8,208 bytes (a word of value and a word of "active" for each
  of 1,024 threads, and four words for the loop), against 16,400. With it a
  kernel's own local memory can be up to 57,328 bytes on RADV and 24,560 on
  lavapipe before the rule of change 1 applies.
- "A loop runs while any thread of the group is active" (F4) is one atomic
  OR and one barrier, not 1,024 loads.
- When the array is reached by address and not in work group memory, it
  must be `coherent` (F1).

## Findings beside the questions

- **F1. Memory reached by a device address must be `coherent` (the SPIR-V
  decoration `Coherent`), or RADV shows a thread old values after a
  barrier.** Seen in two kernels, both with `memoryBarrierBuffer()` and
  `barrier()` between the store and the load:
  - `layout-address.spv`: threads read the 16-bit values that other threads
    stored, as bytes and as words. 11,634 of 40,960 threads in 5 runs saw a
    wrong value. In the last run every one of the 2,215 wrong values was
    the bytes from before the store. The CPU found every value right in the
    buffer afterwards. So no store was lost: the load did not see it.
  - `order-*.spv`: a thread stores cells of one width, and before that the
    kernel stored and loaded the same bytes in cells of another width. Of
    the nine pairs of widths, four are wrong without `coherent`: 8 bits
    after 16 (62,675 of 2,621,440 loads), 8 after 32 (3,038), 16 after 8
    (4,160), 16 after 32 (1,864). The pairs of one width and every pair
    that ends in 32 bits are right. The same four were wrong in the run
    before (`run2`), with other counts.

  With `coherent` on the blocks, every one of these is right: 0 wrong in 5
  runs of each. Lavapipe is right with and without. The fact behind it, read
  in Mesa 26.2.6 (`src/amd/common/ac_shader_util.c`,
  `ac_get_hw_cache_flags`): on this GPU generation a load has "device
  scope" only when the access is coherent or volatile, and "CU scope"
  otherwise. Why it shows only with two widths was not found. A kernel of
  one width is not proven safe by this: `prefix-address-plain.spv` passed
  30 runs without `coherent`, which is the absence of a failure and nothing
  more. Not measured: whether a thread's own store can be missed, and
  whether a draw's fragment shader is affected.

  What follows: the translator decorates every block that a kernel reaches
  by address as `Coherent`. This is the address table of GD4 in a kernel,
  the hidden array of GD13 where it is in a buffer, and the texels of GD14.
  The cost on RADV is 5.1 ms against 4.6 ms for 1,024 groups of the prefix
  sum (about 12 %), and nothing measurable at 1 and 64 groups. GZ14 is the
  first card that needs it. GLSL's rule is the same (*from memory*: a
  barrier makes the writes of other invocations visible only through
  `coherent` variables), so this is not a driver bug.
- **F2. Lavapipe states 32,768 bytes of work group memory and runs
  65,536.** Both versions. `limits.spv` and `layout-workgroup.spv` are right
  at 65,536 bytes there. The validation layers were not run, and they would
  refuse such a module.
- **F3. With the explicit layout, every block of work group memory starts
  at the same place.** The extension allows either no block or only blocks
  in work group memory, and blocks alias. So the translator cannot add the
  hidden array of GD13 as a variable of its own beside the kernel's local
  memory. `prefix.comp` declares it as a second block whose first member
  covers the kernel's bytes. That form is right on all three drivers.
- **F4. "Any thread is active" for a loop: three words used in turn.** In
  turn k every active thread does an atomic OR into word k mod 3, all pass
  the barrier that the loop has anyway, every thread reads that word, and
  thread 0 clears word (k + 2) mod 3. Two words are not enough: a fast
  thread of the next turn would set the word that a slow thread still
  clears. The words must be zero before the first barrier. The probe lets
  thread 0 clear them before the barrier of the first exchange. All three
  drivers also have `VK_KHR_zero_initialize_workgroup_memory`, which the
  probe does not use.
- **F5. A buffer of the host GPU is slow to read from the CPU.** The sum
  on the CPU over 1,048,576 words took 129 ms when the words were in the
  probe's mapped buffer on RADV, and 0.65 ms on lavapipe. The probe takes
  the first memory type that is host-visible and host-coherent, and did not
  print which. The likely cause is a write-combined mapping (not measured).
  Guest RAM is not such a buffer (GD4, udmabuf). It matters for a buffer of
  the model that the model reads back, such as the slices of O1.
- **F6. Lavapipe compiles a kernel at its first dispatch.** The first of 5
  runs of a prefix sum pipeline took 29 to 39 ms, the others 0.2 to 0.4 ms.
  Pipeline creation itself is at most 5 ms on lavapipe and at most 15 ms
  on RADV. GD7's cache covers both.
- **F7. The probe stayed inside C2.** RADV ran with `VK_DRIVER_FILES` set
  to RADV's ICD alone, on `renderD129`, under `flock win3d-gpu-AMD1.lock`
  with `timeout 1800`. The lock was free at the first run. Nine runs on the GPU,
  each a few seconds of GPU work. No sudo for the GPU, no bind, no unload.
  Every Vulkan call returned success and every run ended with `done = yes`.
  The kernel log is not readable by the account (`GZ1-REPORT.md`, F4), so
  it was not checked for GPU errors. One `vulkaninfo` before the probe ran
  with the same `VK_DRIVER_FILES`. Helios had 364 GB free. The work folder
  is `/home/vmlab/src/stc/b1780`. No VM and no daemon was started.

## Commands

```sh
# On helios as vmlab, in a checkout of the branch. The probe and its
# kernels are measure/gz13/ of this directory. The logs of this report are
# of run3, at the probe of commit 42fa1d1c4.
bash hv/docs/plans/phase-asahi/measure/gz13/run.sh \
    /home/vmlab/src/stc/b1780/run3 hv/docs/plans/phase-asahi/measure/gz13
#   builds the 44 modules (glslangValidator -V --target-env vulkan1.3,
#   spirv-dis, sed and spirv-as for OpAtomicISub, spirv-val) and gz13probe
#   (gcc -O2 -lvulkan), then:
#   VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
#     flock -w 3600 win3d-gpu-AMD1.lock timeout 1800 \
#     ./gz13probe drm:129 .                               > radv.log
#   docker run --rm archlinux:latest ...  pacman -Sy vulkan-swrast \
#     gz13probe llvmpipe                                  > lavapipe-arch.log
#   docker run --rm ubuntu:24.04 ...  apt-get install mesa-vulkan-drivers \
#     gz13probe llvmpipe                                  > lavapipe-ubuntu.log
# GZ13_GROUPS=1,64,1024 is the default list of work group counts.
# GZ13_SKIP_RADV=1 leaves the host GPU out.

# F1: the Mesa source of the host's driver version, read for the fact.
curl -sfLO https://gitlab.freedesktop.org/mesa/mesa/-/raw/mesa-26.2.6/src/amd/common/ac_shader_util.c
```

The logs: `radv.log`, `lavapipe-arch.log` and `lavapipe-ubuntu.log` (the
probe's output), `versions.txt`, `versions-arch.txt` and
`versions-ubuntu.txt`, `spirv.log` (the validator and the counts of
barriers and atomics of each module) and `atomics.txt`.

## Left open

- GU8 decides between O1 and O2 of GD11: whether any kernel of the corpus
  names more local memory than the gate's lavapipe states.
- F1 is measured for kernels only. GZ14 should run its first kernel that
  stores and loads by address across a barrier on RADV with and without the
  decoration, in the harness.
- GQ6 is unchanged: helios has no software Vulkan, so the lavapipe side of
  this report ran in containers.
