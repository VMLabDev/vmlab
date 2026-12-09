---
slug: phase-asahi-gz16d
kind: verification
created: 2026-12-09
card: 1816
---

# GZ16d of phase asahi GS2: the image seam and the dEQP image load and store baseline

The verification report of GZ16d, the part of row GZ16 of `GS1-GPU.md`
that `GZ16-REPORT.md` named GZ16c and `GZ16b-REPORT.md` renamed: the seam
and the baseline. The codes are those of `GS1-GPU.md`. Codes `F1` to `F5`
are new and belong to this report. Mesa at `mesa-26.3.1` (commit
`fec8830e`) ran in the guest as built by `asahi-mesa.sh`. No Mesa source
was read for this part, and nothing of Mesa was copied. No Apple file is in
the repo or in CI (C1, C2).

Measured on helios on 2026-12-09 in the work folder
`/home/vmlab/src/stc/b1816`, on RADV `renderD129` (C2,
`flock win3d-gpu-AMD1.lock`, `timeout 1800`, RADV's ICD alone) with guest
RAM imported as a udmabuf. The assets were built from their pins in that
folder (`measure/gz15b/run.sh assets`).

## What this part built

- **The program** (`hv/scripts/asahi-mesa/gz16-img.c`, ours, built into
  the P7 tree by `asahi-mesa.sh`). A GLES 3.1 context on the surfaceless
  platform. Two cases, each of two rounds. A round is a compute dispatch,
  a `glMemoryBarrier` with `GL_TEXTURE_FETCH_BARRIER_BIT`, and a frame
  that draws the image with `texelFetch` into an RGBA8 renderbuffer of 64
  by 64, read back with `glReadPixels` and compared at every pixel.
  - `store`: an RGBA8 image of 64 by 64, every texel written by
    `imageStore` (Mesa's `imgw`, GZ16), with a salt that the second round
    changes.
  - `atomic`: an R32UI image of 32 by 32 set by `glTexSubImage2D`, to which
    a grid of 64 by 64 threads adds by `imageAtomicAdd`, four threads a
    texel (an image atomic, which Mesa makes a store by address, GZ16b and
    GZ16c). The second round adds again.

  The second frame of each case matches only if the renderer dropped the
  texture it had converted for the first frame (GD14's hash check).
  GLES 3.1 has image atomics only through `OES_shader_image_atomic`, which
  the kernel asks for.
- **The seam test**
  `a_compute_shader_writes_an_image_on_mesa_asahi_and_the_next_frame_draws_it`
  (`s1_apple.rs`) and the recipe `just asahi-gz16d`. It boots the stage
  gz22 (the 16K fork kernel of GZ15b's baseline), runs `gz16-img` and
  asserts the four read-backs, the exit status and no complaint of
  vmlab-hv. The guest's `ASAHI_MESA_DEBUG` is
  `VMLAB_HV_TEST_APPLE_GZ16D_DEBUG`, else `nocompress` (F1).
- **The baseline's Mesa setting.** The GZ15b test
  `the_deqp_gles31_cases_run_on_mesa_asahi_in_the_guest` takes
  `VMLAB_HV_TEST_APPLE_GZ15B_DEBUG` as the guest's `ASAHI_MESA_DEBUG`, and
  `measure/gz15b/run.sh` passes `GZ15B_DEBUG` to it. Unset, nothing
  changes.
- **The measure scripts** (`measure/gz16d/`). `seam.sh` builds the assets
  and runs the seam under the lock. `table.py` makes the tables of the
  baseline from the results of `measure/gz15b/run.sh`. It names each
  failed case by the first refusal of the renderer in it, read from the
  line `a channel error on pipe N (slot S, value V): <refusal>`, which
  vmlab-hv logs for each failed job. That line is not logged once per
  process, as the warning is (F9 of GZ15b), so no case needs a machine of
  its own.

## The seam

At `fff3b96d8`, with `ASAHI_MESA_DEBUG=nocompress`
(`measure/gz16d/logs/seam-nocompress.txt`):

```
gz16-img: GL_RENDERER Apple M1 (G13G B1)
gz16-img: store 1: 0 of 4096 pixels are wrong
gz16-img: store 2: 0 of 4096 pixels are wrong
gz16-img: atomic 1: 0 of 4096 pixels are wrong
gz16-img: atomic 2: 0 of 4096 pixels are wrong
gz16-img: done
gz16-img exit 0
test result: ok. 1 passed; 0 failed
```

vmlab-hv logged no warning. The seam passes. The rerun at the last commit
is in the card's result.

With Mesa's default, which compresses the images, every pixel of all four
frames is wrong (`measure/gz16d/logs/seam-default.txt`). Each of the six
compute jobs fails on `the kernel of the launch at ... samples the texture
of state slot 0, which a kernel does not yet`, and the guest recovers the
channel (F10 of GZ15b). See F1.

## The baseline

`dEQP-GLES31.functional.image_load_store.` of the must-pass list
`gles31-main`: 747 cases, run in one machine, one start of `deqp-gles31`
a case. Every case got a result, none crashed.

- Mesa's default: at `d00160c20`, 458 s
  (`logs/baseline-default.txt.gz`, `table-default.md`).
- `ASAHI_MESA_DEBUG=nocompress`: at `a8e7e4410`, 419 s
  (`logs/baseline-nocompress.txt.gz`, `table-nocompress.md`).

Both runs give the same 61 passes:

| Group | Cases | Pass | Fail |
|---|---|---|---|
| 2d | 133 | 8 | 125 |
| cube | 159 | 10 | 149 |
| 3d | 159 | 10 | 149 |
| 2d_array | 159 | 10 | 149 |
| buffer | 125 | 23 | 102 |
| early_fragment_tests | 12 | 0 | 12 |
| **all** | 747 | 61 | 686 |

The pass rate is **61 of 747 (8.2%)**. The passes: `store` of `rgba32ui`
and `rgba32i` in every dimension but `buffer`, six `format_reinterpret`
cases in each dimension (each a 32-bit or 16-bit integer format read as
float), and in `buffer` the 17 `atomic.*_result` cases.

Each failed case by its first refusal:

| First refusal of the failed case | Default | nocompress | Card |
|---|---|---|---|
| a kernel samples the texture of state slot 0 | 550 | 261 | none (R2 of GZ23) |
| `smpi`: a load of a written image at a level not known to be 0 | 73 | 236 | none (F3) |
| `smpi`: no binding for ts256 | 12 | 136 | none (F4) |
| no refusal | 17 | 17 | none (F5) |
| `smpf`: an implicit level outside a fragment program | 10 | 12 | none (R2 of GZ23) |
| the image at ... (slot 1): no entry at level 0 | 12 | 12 | none |
| draw 0: the fragment shader: `mfsr`: only `thread_in_grid_x` and `_y` | 10 | 10 | none |
| draw 0: no fragment shader in the PPP state | 2 | 2 | none |

Every failed case with its dEQP message and its first refusal is in
`measure/gz16d/table-default.md` and `table-nocompress.md`. The 12
`early_fragment_tests` cases are the two draw refusals and the image with
no entry at level 0.

## Findings

- **F1. With Mesa's default, an image that a kernel writes is decompressed
  by a kernel that samples it.** Mesa compresses a texture losslessly
  unless `ASAHI_MESA_DEBUG=nocompress`. With compression, each compute
  job of the seam holds a launch whose kernel samples the texture of state
  slot 0, and `compute.rs` refuses a kernel that samples a texture (R2 of
  `GZ23-REPORT.md`). With `nocompress` that launch is gone and the seam
  passes, so the launch is Mesa's decompression of the image before it is
  bound for a store (an inference from the two runs, not from Mesa's
  source). Every compute job of the seam that holds such a
  launch fails, so with the default no image write reaches the guest. The
  seam therefore runs with `nocompress`, as GZ10d's texture program does.
  The renderer needs that kernel (a sampled texture in a kernel) before an
  image write works under Mesa's default. No card of the GZ16 split takes
  it.
- **F2. Most failures of the baseline are refusals by name, not wrong
  results.** 669 of the 686 failed cases have a refusal of the renderer.
  With `nocompress` the sampling kernel of F1 drops from 550 cases to 261.
  The 261 left are other kernels that sample a texture. Which program's
  kernels they are was not determined. `store.rgba32f` stops on one, and
  `store.rgba32ui` passes.
- **F3. A load of a written image needs its level known.** 236 cases with
  `nocompress` (73 by default) stop on `smpi: a load of a written image at
  a level not known to be 0`: the load's level is a register, not the
  immediate 0 (GZ16's translator takes only level 0).
- **F4. A bindless image load (`ts256`) is not taken.** 136 cases with
  `nocompress` stop on an `smpi` of texture state 256, the heap's form of
  an image load (F1 of `GZ16-REPORT.md`: an image size query and an array
  or cube load are lowered to bindless). GZ16c takes the heap only for an
  image by address.
- **F5. 17 cases fail with no refusal: the return value of an atomic on a
  buffer image.** Every `buffer.atomic.*_return_value` case fails with
  `Image verification failed`, while each matching `*_result` case passes.
  The renderer took every job of these cases, so the value that the
  atomic returns, or its store into the second image, is wrong. This is
  the one wrong result of the group. It needs a harness case of a buffer
  image atomic that stores its return value.

## What is left

The seam passes, and the baseline is recorded with each failure named.
What the baseline shows as missing, none of it in a card of the GZ16
split:

- a kernel that samples a texture (F1, F2; R2 of GZ23), which Mesa's
  default compression needs for every image write;
- an image load at a level from a register (F3);
- a bindless image load through the texture heap (F4);
- the return value of an atomic on a buffer image (F5);
- the three refusals of `early_fragment_tests`.

The store into an sRGB image by address on lavapipe, which `GZ16c-REPORT.md`
put with this part, was not run: GLES 3.1 has no sRGB image format, so the
guest program cannot make one, and the device test belongs on lavapipe
(`measure/gz16/run.sh`).

## Recipe

On helios as vmlab, in a checkout of the branch:

```sh
hv/docs/plans/phase-asahi/measure/gz16d/seam.sh                 # the seam, nocompress
GZ16D_DEBUG= hv/docs/plans/phase-asahi/measure/gz16d/seam.sh    # Mesa's default
GZ15B_DIR=/home/vmlab/src/stc/b1816 GZ15B_OUT=$PWD/baseline.txt [GZ15B_DEBUG=nocompress] \
  hv/docs/plans/phase-asahi/measure/gz15b/run.sh dEQP-GLES31.functional.image_load_store.
python3 hv/docs/plans/phase-asahi/measure/gz16d/table.py baseline.txt
```

or `just asahi-gz16d dir=<dir>` from `hv/`.
