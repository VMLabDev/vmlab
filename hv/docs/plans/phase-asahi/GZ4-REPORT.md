---
slug: phase-asahi-gz4
kind: verification
created: 2026-12-07
card: 1721
---

# GZ4 of phase asahi GS1: faults, errors, recovery and power

The verification report of row GZ4 of `GS1-GPU.md` (GP-a step 7). The codes
are those of `GS1-GPU.md` and `DESIGN.md`. Codes `F1` to `F5` are new and
belong to this report. Everything was run on helios on 2026-12-07. No Apple
file is in the repo or in CI (C1, C2). The Asahi fork's driver at
`asahi-7.3.4-2` (`gpu.rs`, `channel.rs`, `event.rs`, `workqueue.rs`,
`regs.rs`, `mmu.rs`, `file.rs`, `driver.rs`, `fw/channels.rs`,
`fw/initdata.rs`, `fw/workqueue.rs`, `include/uapi/drm/asahi_drm.h`) and
Linux's `drivers/soc/apple/rtkit.c` and `mailbox.c` were read for facts
(D3), and nothing was copied. No host GPU was opened: the render node in
the description is `renderD129`, and nothing of this card opens it.

## What the card built

- **The fault** (`vmlab-hv-devices` `apple/agx/queue.rs`). A job whose
  address does not map in its context makes the firmware write the fault
  information register of `sgx` at 0x17030 (`queue::fault_info`, in the
  fields that `get_fault_info` decodes: valid, reason, read, level, unit,
  context, address), put the job's stamp and value into the first free
  entry of the globals' pending stamps, add one to `halt_count`, set
  `halted` and send `Fault`. The register is one value shared by the
  `sgx` block and the firmware (`agx::FaultRegister`). The renderer seam
  says why a job did not run (`queue::RenderError`): `NullRenderer` gives a
  fault for an address that does not map.
- **Timeout.** A job whose renderer takes more than `JOB_TIMEOUT_NS` (2 s
  of host time, ours, *est.*) halts the same way with `Timeout` (its count
  and slot) and no fault information.
- **Resume.** The driver fails the pending stamps and sets `resume` in
  `FwStatus`, and rings no doorbell (F2). The firmware looks at `resume`
  whenever it is polled: at every access of the mailbox and at every poll
  of the machine (`Asc::poll_firmware`, called from the poll of
  `vmlab-hv-vmm` `apple.rs`). Then it clears the register, `resume` and
  `halted`, retires the halted job (its stamp and firmware stamp get their
  values and its slot fires, so the driver completes the job with the
  error it marked), and runs the queues again.
- **ChannelError and RecoverChannel.** A run command that the model
  refuses by GD8, and whose `JobMeta` it can read, gives `ChannelError`
  (`Aborted`, its pipe, slot and value). Its queue waits on the command.
  The driver's `RecoverChannel` names the queue: the job retires with the
  value the driver gives, the queue moves past it, and a `Flag` says so. A
  command whose stamps cannot be read is still taken with no effect.
- **DestroyContext.** The translations go, as in GZ3. A message whose
  context bytes are not 0xff names a `GpuContextData`: the queues whose
  `QueueInfo` names it go too (`queue_info::GPU_CONTEXT`, 0xa4).
- **ps_gfx.** The power manager tells a wired device when a domain's
  target goes to power gated and when it leaves it
  (`PowerManager::set_power_hook`). The machine wires `ps_gfx` (0x3f8) to
  the GPU's ASC: off, the CPU is stopped and the firmware keeps nothing,
  the fault information included (`Asc::power`, `Firmware::power_off`).
  The driver's next `RUN` brings the magic number back.
- **Reviewer notes of #1711.** N3: a job's stamps and timestamps are kept
  until its whole microsequence succeeded and every address they go to
  maps, and only then written. N2: the firmware keeps the last timestamp
  in its state, and a restore in a new process carries on from it.
- **The current context after a job** (F4). The firmware writes 0 to the
  handoff's `cur_slot` when a job is over.
- **The layouts** (ours, counted from the fields of the driver for G13 at
  13.5): the pending stamps at 0x111a8 of the globals (F3), the fields of
  `RecoverChannel` and of `DestroyContext` at 13.3 and later, the four
  event messages.
- **GR8.** The events that wait for room are bounded by `MAX_EVENTS`, the
  queues that wait for `RecoverChannel` by `MAX_QUEUES`. The fuzz target
  `apple_agx` (T10) also runs the driver's answers: `resume`, a
  `RecoverChannel` of each errored queue and a `DestroyContext`.
- **The guest program** (`hv/scripts/asahi-mesa/gz4-fault.c`, ours). It
  opens `renderD128`, creates a VM with the kernel's part at its top and a
  queue, submits one compute command whose control stream is at
  0x10000000, which it never binds, waits for the syncobj with no time
  limit and prints the status of the job's fence. It is built against
  Mesa's copy of the UAPI header at build time (`asahi-mesa.sh`). The
  stage `gz3` puts every program of the tree into `/bin`.
- **Tracing.** An ASC logs each message of its mailbox at the trace level.

## Proofs

- **P3** (`apple/agx/tests.rs`, 9 new tests, as a script in the order of
  `channel.rs` and `gpu.rs`):
  - the vertex job's control stream outside its context: the register as
    `get_fault_info` decodes it, the pending stamp, the halt and `Fault`;
    the fragment job behind the barrier does not run; looks before
    `resume` change nothing; after the driver's `resume` the register is
    clear, both jobs retire, and one `Flag` names both slots;
  - a job that takes 3 s of a test clock: `Timeout` with count 1 and its
    slot, and the same resume (no wall clock);
  - a fragment job whose finalize names an unmapped stamp: no timestamp
    and no stamp is written (N3), `ChannelError` follows the vertex job's
    `Flag`, a `RecoverChannel` of another queue changes nothing, and the
    queue's own moves it on;
  - commands the driver does not queue, by name;
  - `DestroyContext` of a context, and one that is a cache flush;
  - timestamps after a restore in a process whose clock reads 5 (N2);
  - a snapshot taken while halted keeps the halt and the register;
  - `ps_gfx` off and on, and the next `RUN`;
  - the power manager's hook.
  `cargo test -p vmlab-hv-devices --lib apple::` passed 156 tests.
- **The seam (S1),**
  `a_gpu_fault_is_reported_the_next_context_completes_and_ps_gfx_goes_off_and_on`
  of `s1_apple`, with `just asahi-gz4` on helios. `gz4-fault` prints:

  ```
  gz4-fault: a compute job with its stream at 0x10000000 is submitted
  gz4-fault: the job's fence: status -5
  gz4-fault: done
  gz4-fault exit 0
  ```

  The kernel reports the fault with the register the model wrote, finds
  the pending stamp (F3) and resumes the firmware:

  ```
  asahi 206400000.gpu: GPU fault nya~!!!!!
  asahi 206400000.gpu:   Fault info: FaultInfo { address: 0x10000000,
      vm_slot: 0x1, unit_code: 0xa2, unit: dCDM_KS(0x0), level: 0x2,
      read: true, reason: Unmapped, ... }
  asahi 206400000.gpu:   Pending events:
  asahi 206400000.gpu:     [0:0] flags=1 value=0x100
  asahi 206400000.gpu:   Halt count: 1
  asahi 206400000.gpu:   Halted: 1
  asahi 206400000.gpu:   Attempting recovery...
  ```

  `-5` is `EIO`, the kernel's error of a fault in the job's own context.
  Then `gz3-gl`, another process and so another VM, prints `glFinish
  returned`. vmlab-hv's GPU lines are `a fault: a job of pipe 2 in context
  1: a read of 0x10000000: no entry at level 2`, `the firmware halts on a
  job of pipe 2 with Fault (slot 0, value 0x100)`, `the firmware resumes
  after Fault: slot 0 retires`, then the frame's jobs. Then the unbind:
  `the power domain is off: the GPU keeps nothing`; the bind: `the power
  domain is on`, the CPU starts, `the firmware is in the handoff` a second
  time, and the kernel prints `RTKit: Initializing (protocol version 12)`
  a second time. The driver does not bind a second time (F1). The test
  passed at `25b5fb60b`. The GZ3 seam passed again at the same commit.

## Findings

- **F1. The driver at `asahi-7.3.4-2` cannot bind a second time.**
  `GpuManager::new` stores the `RtKit` in the manager, and the `RtKit` and
  the event channel each hold the manager (`gpu.rs`, the end of `new`).
  The cycle keeps all of it after the unbind, with the first `RtKit`
  still on the mailbox (`apple_mbox_start` returns at once for an active
  mailbox). After `ps_gfx` goes off and on and the second probe starts
  the CPU, the restarted firmware asks for its crash log buffer, the
  first `RtKit`, which has one, prints `RTKit: co-processor has crashed`,
  and the second probe fails with -62 (`ETIME`). The same happens on a
  machine that ran no job: the run of that experiment unbound and bound
  right after the boot, with the same lines. So the row's proof "The
  driver unbinds and binds again" does not hold with this driver. The
  seam asserts the model's half: `ps_gfx` off at the unbind with the
  GPU's state gone, on at the bind, the magic number and RTKit's hello
  again, answered by the kernel. The rest needs a driver that frees its
  manager at the unbind.
- **F2. `resume` comes with no message.** `recover` of `gpu.rs` writes
  `halted = 0` and `resume = 1` and rings nothing. A firmware that only
  answers messages would hold the halted job until the next submission.
  The model looks at `resume` at each poll of the machine.
- **F3. The pending stamps are at 0x111a8 of the globals** for G13 at
  13.5, counted from `fw/initdata.rs`. The field names of `Globals` give
  no offset that is right at 13.5 here (`unk_117bc` follows the pending
  stamps, at 0x11a28 by the count). The seam shows that the driver read
  the entry the model wrote: `[0:0] flags=1 value=0x100`.
- **F4. GZ3's firmware left its context in the handoff.** The driver warns
  `VmInner::drop owning slot 1, but it is currently in use by the ASC?`
  when a process exits after its jobs. The firmware now writes 0 to
  `cur_slot` after each job, and the seam asserts that the warning is
  gone.
- **F5. A failed job still completes by its stamp.** `mark_error` of
  `workqueue.rs` marks the commands up to the value and calls `signal`
  first, which completes every command whose stamp is reached as a
  success. So the firmware writes no stamp of a halted job before the
  driver has failed it, and retires it only on `resume`.

## Marks

- E: the fault register and `Fault`, the halt, the pending stamp and
  `resume`, with the seam's program; `ps_gfx` off and on and the restart
  of the firmware, with the seam's unbind and bind; `DestroyContext` as a
  cache flush, with the GL programs.
- D: `Timeout`, `ChannelError`, `RecoverChannel` and `DestroyContext` of
  a context, which no guest of this card triggers. P3 holds them.

## What this card does not do

- The renderer still draws nothing (GZ5 and GZ6).
- `GrowTVB` and partial renders (GX3).
- GQ3: a snapshot of a machine with this GPU is still not refused.

## How to run it again

`just asahi-gz4 <dir>` in `hv/`, with the same build as `just asahi-gz3
<dir>` (docker and the network for Mesa, the Rust toolchain of GZ2 for
the kernel). On helios the work folder was `/home/vmlab/src/stc/b1721`.
