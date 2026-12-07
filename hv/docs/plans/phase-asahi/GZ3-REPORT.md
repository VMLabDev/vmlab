---
slug: phase-asahi-gz3
kind: verification
created: 2026-12-07
card: 1711
---

# GZ3 of phase asahi GS1: channels, work queues and jobs, with a renderer that draws nothing

The verification report of row GZ3 of `GS1-GPU.md` (GP-a steps 4 to 6,
GR8). The codes are those of `GS1-GPU.md` and `DESIGN.md`. Codes `F1` to
`F4` are new and belong to this report. Everything was run on helios on
2026-12-07. No Apple file is in the repo or in CI (C1, C2). The Asahi
fork's driver at `asahi-7.3.4-2` and Mesa at `mesa-26.3.1` were read for
facts (D3), and nothing was copied. No host GPU was opened: the render node
in the description is `renderD129`, and nothing of this card opens it.

## What the card built

- **The job path** (`vmlab-hv-devices` `apple/agx/queue.rs`). A pipe
  doorbell (pipe type in bits 1:0, priority in bits 3:2) makes the
  firmware read its pipe channel. Each `RunWorkQueueMsg` names a work
  queue, which joins the queues with work. The firmware walks each queue
  from its read pointer to the driver's write pointer, and runs the five
  commands the driver queues. A `Barrier` waits until the firmware stamp it
  names reaches its value. `InitBuffer` is taken with no effect (GX3).
  `RunVertex`, `RunFragment` and `RunCompute` each run their
  microsequence through an interpreter of the ten operations of GF9.
  After each command the firmware writes the queue's read pointer and done
  pointer. A queue that waits keeps its place, and the firmware runs the
  other queues and comes back to it.
- **Stamps, timestamps and the event** (GP-a step 6). `Finalize*` writes
  the job's firmware stamp. `RetireStamp` writes the driver's stamp from
  the command's `JobMeta` and marks its slot. `Timestamp` writes host time
  in nanoseconds (GX4) to the kernel's timestamp, the user's, and the
  command time. After a doorbell, the fired slots go out in one `Flag`
  event, then the receive doorbell on endpoint `0x20`. When the event
  channel is full, the slots wait in the firmware's state until the driver
  makes room.
- **The user contexts and flush requests** (GP-a step 5,
  `agx/uat.rs` `UserVm`). A job takes the handoff lock, binds its context
  (`cur_slot`), and walks the context's first table base, bounded to 39
  bits and contexts 1 to 63. Translations are kept in a cache of at most
  16384 pages. The cache is dropped on a change of the bound context or of
  its table base, on `DestroyContext`, and over the range of each flush
  request of the firmware control channel. The firmware answers a request
  with state 2 in the handoff slot, and slot 64 (the kernel's) too.
- **The renderer seam.** A start operation hands the job (pipe, command,
  context, control stream, attachments) to a `Renderer`. GZ3's
  `NullRenderer` draws nothing. It checks that each address maps in the
  job's context. GZ5 brings the renderer that draws.
- **The layouts of G13 at 13.5** (`queue.rs`, `layout` and `op`), ours,
  counted from the order, the types and the version conditions of the
  driver's fields. Pointers and `U64` have alignment 1 in the driver
  (`object.rs`, `fw/types.rs`). The counting was checked with a scratch
  program on helios that is not in the repo.
- **GR8.** Every count has a limit: 256 queues, a ring of at most 0x10000,
  a microsequence of at most 0x4000 bytes, 16 attachments, 128 stamp
  slots. A command, an operation or a pipe message that the driver does
  not emit is refused by name (GD8): the job is taken with no effect and
  one line is logged. The fuzz target `apple_agx` (T10 of
  `docs/reviews/fuzz-coverage.md`) compiles `uat.rs`, `initdata.rs`,
  `queue.rs` and `fuzzing.rs` by their paths. An input is a list of
  patches written over the driver's render job, page tables included. The
  devices tests run the same body 300 times over a seeded mutator.
- **The guest userland** (`hv/scripts/asahi-mesa.sh`). Mesa at the pin of
  GW2 is built for aarch64 in a Debian trixie container: first Mesa's
  host tools (`mesa_clc`, `vtn_bindgen2`, `asahi_clc`), then Mesa with
  `-Dgallium-drivers=asahi`, EGL, GBM and GLES 2, with no LLVM on the
  target. The output is a 25 MiB tree with `gz3-gl` (ours,
  `asahi-mesa/gz3-gl.c`), Mesa's libraries, and glibc. The stage `gz3` of
  `asahi-linux.sh` puts the tree into the initramfs of gz2 and reuses
  gz2's kernel build. `just asahi-gz3` builds everything and runs the
  seam.

## Proofs

- **P3, a render job as a script** (`apple/agx/tests.rs`, 7 new tests, and
  `agx/fuzzing.rs` `Scene`). The script follows the driver: the event
  manager's stamps at `slot << 24` (`event.rs`), the two work queues
  (`WorkQueue::new`), `InitBuffer` and `RunVertex` on the vertex queue,
  `Barrier` and `RunFragment` on the fragment queue, each with the
  microsequence of `queue/render.rs`. The fragment queue is kicked first,
  as `queue/mod.rs` does. Results:
  - after the fragment doorbell, nothing completes: the barrier waits;
  - after the vertex doorbell, both jobs run in order, both stamps and
    firmware stamps hold their values, both done pointers are 2, and one
    `Flag` names slots 3 and 4, followed by the receive doorbell;
  - the timestamps and the bound context are checked;
  - flush requests, a full event channel, refused operations and
    commands, a snapshot between the two kicks, and the layouts.
  `cargo test -p vmlab-hv-devices --lib apple::agx` passed 20 tests.
- **The seam (S1),**
  `a_gl_program_on_mesa_asahi_submits_a_frame_and_its_gl_finish_returns`
  of `s1_apple`, with `just asahi-gz3` on helios. `gz3-gl` prints:

  ```
  gz3-gl: GL_RENDERER Apple M1 (G13G B1)
  gz3-gl: GL_VERSION OpenGL ES 3.2 Mesa 26.3.1 (git-fec8830e9c)
  gz3-gl: the frame is submitted
  gz3-gl: glFinish returned
  gz3-gl: done
  gz3-gl exit 0
  ```

  The kernel log has no line with "timeout" or "timed out". vmlab-hv's GPU
  lines are, in order, `the firmware is in the handoff`, `the init data
  at ...`, `Initialize`, `the first vertex job is done` and `the first
  fragment job is done`. It has no refusal and no warning of the model.
  The run took 5.3 s from the start of the machine, and passed twice, at
  `b4a1971cd` and at `834311b19`.

## Findings

- **F1. The driver kicks the fragment queue before the vertex queue**
  (`queue/mod.rs`: `frag_sub` runs before `vtx_sub`). The fragment job's
  `Barrier` names the vertex job's firmware stamp. A model that runs a
  queue to its end on its own doorbell would block on the first kick of
  every frame. The model keeps the waiting queue and comes back to it after
  every job.
- **F2. Every command moves the done pointer.** That includes the barrier
  and `InitBuffer`. `Job::submit` asserts that the done pointer is not the
  next write position, so a model that moves it only for run commands
  would panic the kernel once the ring wraps.
- **F3. GU5 again: Mesa names the GPU "Apple M1 (G13G B1)".** Mesa ran
  this time, which GZ2 could not show.
- **F4. Mesa reports OpenGL ES 3.2 on this model.** The version comes from
  the driver's features, not from anything the firmware does. GQ1 holds
  that GS1's proof uses GLES 2 render jobs only.

## What this card does not do

- No pixel: the renderer draws nothing (GZ5 and GZ6).
- The error conversation: `Fault`, `ChannelError`, `Timeout`,
  `RecoverChannel`, and `DestroyContext` beyond the cache flush (GZ4). A
  refused job completes no stamp, and the driver's scheduler times it out.
- `GrowTVB` and partial renders (GX3).
- GQ3: a snapshot of a machine with this GPU is still not refused. The
  firmware's queue state is in the snapshot.

## How to run it again

`just asahi-gz3 <dir>` in `hv/`. It needs docker and the network for Mesa,
and the Rust toolchain of GZ2 for the kernel. On helios the work folder was
`/home/vmlab/src/stc/b1711`.
