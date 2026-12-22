---
slug: phase-macos-m1-ms5
kind: verification
created: 2026-12-20
card: 2859
---

# MS5 of phase macos-m1: the agent of the composed disk runs a command in a headless macOS

Card #2859 (MC12p), 2026-12-20. Base: `next` at `71cdc96e2`. Work folder
on helios: `b2859`. The chain of `MC6-REPORT.md`, section MC12o, goes on
here from its stop S32. Every boot is on a disk composed on helios from
the branch, 8 vCPUs, 8 GiB, `com2` given, no display (so no `gpu`), a
copy-on-write copy a boot, run to the console's panic line or to the
time.

By V6 and MD10 this report holds names, counts, host times, register
offsets and values of our models, and the fields of vmlab's own agent
protocol. No Apple binary was read for code, disassembled or patched
(MD2, MD3), and no setting turns a check of the guest off (ST5). The
scratch harness (the counters of `uart2`, a reader of the data volume)
is in the work folder and in no commit.

## The pass line

**MS5 passes at the agent's protocol, and not yet through the `vmlab`
CLI.** In run `e1` (the release build of `057cfb3db`, no scratch hook)
the agent of the composed disk (MC14a) answers vmlab's `hello` on the
machine's `com2` socket at 263.0 s after the client started (the client
starts 8 s after the machine): protocol version 2, `os` `macos`, the
features `terminal`, `exec`, `fileops`, `tail`, `metrics`, `set_time`,
`get_time`. The client then sends `open_exec` with `/bin/echo
vmlab-exec-ok`. The agent opens the channel, its output is
`vmlab-exec-ok` and a newline, and `exited` gives the code 0 at 265.1 s.
The run had no panic. Run `d1` (the same tree with the scratch counters)
gives the same at 287.0 s and runs to 600 s with no panic.

The client is a scratch script of the work folder that speaks the frames
of `guest/agent-proto` (the magic, the length, the kind, the channel,
the JSON control messages) on the socket that vmlab-hv serves for
`com2`. That socket and those frames are what the lab daemon's agent
client (`labd/vm_agent.rs`) uses. What is not shown: `vmlab exec`
through a lab daemon on a `j274` macOS machine. That is the acceptance
of row MC15 (the checklist F5 to `vmlab exec`).

## The changes (one commit and a test each)

- **D1. A removal row may depend on the machine** (S32, MQ4 = O1, Q1 of
  MC12o answered O1). `macos_tree::Removal` has a field `when`, of
  `When::Always` or `When::NoGpu`, and `Inputs` has `gpu`: whether the
  machine declares `gpu = "agx"` (`apple::has_agx`). The fill skips a
  row of `NoGpu` on a machine with `gpu`. The boot log's line of each
  removal (`macos_tree::removal_line`) names the node or the property
  and the reason, and V4 no longer names a removed node as one that the
  tree lacks. Tests: `a_removal_of_no_gpu_applies_without_gpu_and_not_with_it`,
  `the_removal_line_names_a_node_or_a_property_of_a_node`.
- **D2. The rows of the GPU.** `/arm-io/sgx` and `/arm-io/gfx-asc` (with
  its nub `iop-gfx-nub`) go from the tree of a machine without `gpu`,
  with the reason S32. No other node was taken out: in the boots without
  them no stop names a node that hangs on them. A machine with `gpu`
  keeps both and the fills of V3w, V3ad, V3x and V3ae. The device models
  stay in the machine. Tests:
  `a_machine_without_gpu_loses_the_gpus_nodes_and_one_with_gpu_keeps_them`,
  and at the seam S1
  `a_machine_without_gpu_boots_with_the_gpus_nodes_taken_out_of_its_tree`
  (the test kernel of MC3 finds neither node, the log has both lines).
  The S1 test of a moved `sgx` is now
  `a_user_tree_with_the_gpu_moved_is_refused_with_a_declared_gpu`: a
  machine without `gpu` takes the node out before the check.
- **D3. The receive timeout of the M1's UART** (stop S33 below). The
  model set only `RXTO` (bit 9 of `UTRSTAT`) when bytes came. It now
  sets the legacy timeout bit (bit 3) where `UCON` enables the legacy
  timeout (bit 11) and not `RXTO` (bit 9), and a write of `UCON` while
  bytes wait moves the waiting timeout to the bit that it enables.
  Linux's flow, which enables `RXTO`, is as before. Test:
  `the_legacy_receive_timeout_serves_a_driver_that_enables_only_it`.

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S32 | The GPU driver panics: it fails to stop the GPU firmware for a recovery | Apple's GPU driver against the GPU firmware model of phase asahi | 123.5 s, 129.2 s (MC12o) | Gone without `gpu` by D1 and D2: no run of this card has it |
| S33 | The agent gets no byte: the guest's serial driver opens `uart2` and never reads `URXH` | `uart2`, Apple's serial driver: its write of `UCON` sets the enables of the legacy receive timeout (bit 11) and of the receive threshold (bit 12), not that of `RXTO` (bit 9); the model raised only `RXTO`, so no receive interrupt came. 16 bytes wait in the FIFO, the host's later bytes wait in the socket | from 320.2 s (c1) | Fixed by D3 |
| S30 again | IOKit busy timeout of 60 s, the registry root held: kernelmanagerd has not checked in | the same panic as S30 of MC12o | 114.9 s (a2), 125.1 s (b2) | Open, timing (Q1) |
| S31 again | IOKit busy timeout of 60 s: the leaves `IOHIDInterface` and `IOUserResources` | the same panic as S31 of MC12o | 127.9 s (a4) | Open, timing (Q1) |
| S34 | A spinlock timeout of the kernel (the open XNU words "timeout after", "ticks", "owner") | not measured further | 271.3 s (a3), 126.6 s (b1) | Open, timing (Q1) |

Kernel times are not given: the panic lines carry none.

## The agent's path (task 3)

- **The launch description.** `/Library/LaunchDaemons/dev.vmlab.agent.plist`
  on the data volume, 631 bytes, mode 0644, with `RunAtLoad` and
  `KeepAlive` (`content.rs`, MC14a). launchd starts
  `/Library/vmlab/vmlab-agent` (704,272 bytes, mode 0755) and gives its
  standard error to `/var/log/vmlab-agent.log`.
- **Its signature.** The agent of the gate carries the linker's ad hoc
  signature: one CodeDirectory (version 0x20400, flags adhoc and
  linker-signed, 171 page hashes of 4 KiB, SHA-256), no requirements and
  no CMS blob. The kernel's console has three lines of AMFI about
  the agent's path and its signature. They are not a refusal: the agent
  runs and writes its log.
- **What the agent says.** Its log, read back from the data volume of
  run c1 after the boot (167 bytes, the agent's own text): it serves on
  the serial port `/dev/cu.wlan-debug` with the features above. The
  agent takes its port by name (`guest/agent/src/darwin.rs`): its own
  name if the guest has one, else the first callout node in name order
  that is not the console or Bluetooth's. The guest has no node of the
  agent's name, and `cu.wlan-debug` is `uart2`: the first access of the
  guest to `uart2` comes when the agent starts (320.2 s in c1), and the
  agent answers there after D3. This answers MU6 of `DESIGN.md` for the
  13.5 kernel.
- **The transport.** The second serial port of the machine, `com2`
  (`serial@235208000`, `uart2` of the tree, AT1), served by vmlab-hv as
  the socket `agent.sock` of the machine's port `vmlab.agent.0`. The
  frames are those of every other agent. The transmit side needed no
  change: the agent's replies came at once.
- **The time.** The agent answers 263 s to 287 s after the client
  started, about 270 s to 295 s after the machine.

## The runs

| Run | Build and harness | End |
|---|---|---|
| a1 | `eb7ab7d46` (D1, D2) | no panic to 400 s. The agent did not answer (no client) |
| a2 | `eb7ab7d46`, the client | S30 again, 114.9 s |
| a3, a4 | `eb7ab7d46`, a3 with the client, the two at once | S34 at 271.3 s, S31 again at 127.9 s |
| b1, b2 | the `uart2` counters, b1 with the client, the two at once | S34 at 126.6 s, S30 again at 125.1 s; no access to `uart2` before the panic |
| c1 | the `uart2` counters, the client, the disk kept | no panic to 480 s. S33 measured; the agent's log read back |
| d1 | `057cfb3db` (D3) and the counters, the client | no panic to 600 s. The exec answered at 287 s |
| e1 | `057cfb3db`, the release build with no hook, the client | the exec answered at 265 s, no panic to 420 s |

Each of the five runs a2 to b2 hit a timing stop. Four of them ran two
at once, beside other users' load on helios (load average 9 to 13 of 32
threads). Of the five runs that ran alone (a1, a2, c1, d1, e1), a2 hit
one.

## Questions for the operator (MC12p)

- **Q1 (the timing stops).** S30, S31 and S34 end 5 of the 9 boots.
  S30 and S31 are not new: the 60 s busy timeout of the registry with
  the boot near its edge (kernelmanagerd checks in at 71 s to 96 s in
  MC12o). S34 is first seen here, and is not shown to come from this
  card's changes or from the CPU model. No fix is made: a longer
  timeout is a setting that turns a check off (ST5). O1: accept MS5 with
  the rate, and run the acceptance (MC15) alone on helios. O2: a card on
  the speed of the emulator to the check-in (the instructions of the
  boot up to kernelmanagerd's check-in, MU16, A8), and one on S34 with
  the RAM of the guest at the panic. Recommendation: O1 now, O2 as the
  next card of the chain, since every later stop of MS6 and MS7 runs on
  the same boot.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `71cdc96e2`, the
  clean checkout's `git status --porcelain` empty. After: see the card's
  result.
- The composed disk, the copies of each run, the logs and the read-back
  of the data volume stayed in `b2859` on helios and are removed at the
  end. No VM and no daemon of the card is left.
- What left helios: counts, host times, names of nodes, classes,
  processes and paths, the register offsets and values of our UART
  model, the fields of vmlab's agent protocol, the lines of our own
  agent's log, and the fields of our own agent's signature.
- Slips, none in a commit: (S1) two instruction words of the guest from
  vmlab-hv's undefined-instruction warnings of run a1 were printed into
  the session. (S2) three hexadecimal values of the lines after a2's
  panic line (identifiers of the kernel's panic text) were printed into
  the session while its names were extracted. (S3) Two entries of the
  card's worklog, which leaves helios, hold the value that the guest's
  driver wrote to `UCON` of `uart2`, and a paraphrase of two of the
  AMFI lines. None of the four is in this report or in a commit.

## Sources read (MC12p)

- No new outside text. The UART's bits are the model's own constants,
  named from W4 (Linux's `samsung_tty.c` and `serial_s3c.h`) when the
  model was written; the words of S34 were matched against the console,
  not read from a source.
- `guest/agent-proto`, `guest/agent/src/darwin.rs`, the composer's
  `content.rs`: our own.
- Our model's logs, the guest's console by words and counts, on helios.

# MS5b: the timing stops (card #2865)

Card #2865, 2026-12-20. Base: `next` at `1e1d87e54`. Work folder on
helios: `b2865`. Every boot is on a disk composed on helios from the
branch (the compose test passed in 370 s), 8 vCPUs, 8 GiB, `com2`
given, no display, no `gpu`, a copy-on-write copy a boot, two boots at a
time beside other users' load (load average 14 to 25 of 32 threads),
the agent client of MS5 from 8 s on, to the agent's answer, to the
console's panic line or to 480 s. A thread monitor of the work folder
read each thread of vmlab-hv every 0.1 s (state, system call, kernel
wait channel, CPU time and run-queue delay from `/proc`), and `eu-stack`
named the frames of our own binary in a window with no vCPU progress.
By V6 and MD10 this section holds names, counts and host times only.

## The result in short

- R1. **The rate before: 0 of 10** (a1 to a10). Each boot ends at a
  60 s busy timeout of the registry: S30 (the root) in 7, the S31 form
  (`IOKit` and leaves) in 3, at 128 s to 153 s.
- R2. **The I/O stalls are named and fixed** (F1, F2, D4). On `next`
  the boot stands still for 30 s to 106 s of its first 160 s in windows
  of 1 s to 20 s. In every window the ANS2's worker is in `fdatasync`
  of the disk image under the controller's lock, and every vCPU is in
  `WFI`. With D4 no such window is left.
- R3. **The rate after D4: 1 of 10** (b1 to b9, c1). b4 answers the
  hello at 452 s and runs `/bin/echo` with exit 0. The nine others end at
  the same busy timeout, at 112 s to 132 s.
- R4. **The busy timeout fires for speed alone** (F3 to F5). With the
  stalls gone the boot is CPU bound on four vCPUs: vCPUs 0 to 3 run
  100 % of a host CPU each from 40 s to the end, with no run-queue
  delay, at 18 to 53 distinct PCs in 50 to 70 samples (real work, no
  spin), and vCPUs 4 to 7, the second cluster, sit at one PC in `WFI`.
  With the busy timeout's panic off as a measurement (`io=0`, d1),
  kernelmanagerd checks in at 115.5 s and the agent answers at about
  380 s. Nothing in the boot waits for the model in that phase.
- R5. **S34 (the spinlock timeout) is not seen** in the 22 boots of
  this card. Before D4 a vCPU that read a register of the NVMe block
  waited for the worker, so for a running `fdatasync`, for seconds,
  possibly with a lock of the guest held. D4 takes that wait out.
- R6. **9 of 10 is not reached.** What is left went to a decision:
  Q1 = O2, a card for the idle second cluster (see Q1).

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S35 | Every vCPU idle for 1 s to 20 s, 30 s to 106 s a boot, while the guest's clock runs on | the ANS2's worker runs a flush's `fdatasync` under the controller; reads behind it wait | from 47 s (a1 to a8) | Fixed by D4 |
| S30, S31 | IOKit busy timeout of 60 s | the boot reaches the check-in of kernelmanagerd and of the DriverKit servers too late, CPU bound on four vCPUs | 112 s to 153 s | Open, Q1 = O2 (a card of its own) |
| S34 | A spinlock timeout | not seen in 22 boots | none | Its likely cause (a vCPU held in the NVMe block for a host sync) is removed by D4 |

## Measured

- F1. Base, run a2: 7 windows of 1 s or more with less than 10 % of a
  host CPU for all vCPUs together, 52.6 s of 158 s, the longest 19.6 s
  at 101 s. a1: 26 windows, 105.8 s of 480 s. a3: 30.7 s. In every
  window the thread `apple-ans-nvme` is in system call 75 (`fdatasync`)
  with the wait channels `wait_log_commit`, `btrfs_sync_log`,
  `wait_dev_flush` of the host's btrfs, and the vCPU threads in system
  call 202 (`futex`).
- F2. a4 at 50 s and 54 s, `eu-stack`: the eight vCPU threads in
  `vcpu::emulated::wait` (the halt of `WFI`), the worker in
  `fdatasync` under `RawImage::flush` under `Nvme::io`. The guest waits
  for its disk: the commands behind the flush, its reads among them,
  waited for the host's sync. virtio-blk had the same fault until card
  #1625.
- F3. After D4 (b1): the vCPUs' CPU time a 10 s bin is 40.6 s to 40.9 s
  from 50 s on, run-queue delay 0.0 s to 0.3 s. By vCPU, 20 s bins:
  vCPUs 0 to 3 19.7 s to 19.9 s each, vCPUs 4 to 7 0.5 s to 0.8 s.
  d1 and d2 (to 480 s): the same to the end.
- F4. The samples of c1 and e1 (every 1 s to 3 s from 30 s on, the
  level and the process name of each vCPU): cores 0 to 3 run many
  processes at EL0 and the kernel at EL2; cores 4 to 7 are at EL2 at
  one PC in every sample. One console line of the CLPC holds the words
  "fail" and "start". The scheduler of 13.5 keeps the work on the boot
  cluster when no performance controller recommends the other (T3, the
  thread group recommendation of `sched_amp_common.c`, as the author
  recalls the published text). Why the CLPC does not start is not
  measured: the PMP model of GPU YC3 writes no table into its shared
  memory (`apple/pmp.rs`, mark D), and this card does not touch it.
- F5. The busy timeout's wait starts at about 60 s to 70 s and the boot
  needs until 115 s for kernelmanagerd's check-in (d1) and more for the
  DriverKit servers. One boot in ten (b4) made it. The margin is not a
  model fault: the emulator runs the four E cores at its speed, and the
  machine's clock is the host's.

## The change (one commit and a test)

- **D4. The ANS2's flush syncs the image on a thread of its own**
  (`47ce79696`, S35). The NVMe core runs the sync of a flush on the
  linear queues on a thread of its own when its owner gives it a wake
  (`Nvme::set_flush_wake`), as virtio-blk does since #1625: the reads
  of the I/O queue run meanwhile, every other I/O command waits in
  order (`Linear::Wait`, `Ans::after_flush`) and runs after the flush,
  and the image sees nothing but reads between the steps of its flush
  (`DiskImage::flush_start`). The worker of `AnsNvme` takes the flush on
  when the sync returned. A snapshot waits for the flush and what waits
  behind it; a reset abandons it. The PCI NVMe and an ANS2 without the
  worker flush in place, as before. Tests:
  `a_read_completes_while_a_flush_syncs_and_a_write_waits_for_the_flush`
  (a disk whose sync waits on a gate: the read completes, the write and
  the flush do not, and after the gate the flush then the write),
  `a_snapshot_waits_for_the_flush_in_flight_and_the_commands_behind_it`.

## The runs

| Run | Build | End |
|---|---|---|
| a1 to a10 | `next`, `1e1d87e54` | busy timeout at 128.3 s to 153.0 s (a1: three panic lines, no answer by 480 s) |
| b1 to b9, c1 | D4 (`47ce79696`); c1 with the sampler | busy timeout at 112.0 s to 132.4 s; b4 answers at 452 s, exit 0, no panic |
| d1 | D4, `io=0 kextlog=0x4f` (measurement only) | check-in at 115.5 s, the agent answers at about 380 s |
| d2 | D4, `io=0` (measurement only) | no panic, no answer by 480 s |
| e1 | D4, the sampler with the PCs | stopped at 150 s for the samples (F4) |

## Question for the operator (MS5b)

- **Q1 (the busy timeout for speed alone).** O1: the time of the
  `macos-m1` machine runs slower than the host's, at a fixed rate, so
  that every limit of the guest scales with the emulator. That is A8's
  statement (a time limit inside the guest does not fire because the
  host is slow) built, and MC12n's O5; a design change of the machine,
  so not made here (ST5, MQ5). O2: a card for the second cluster: why
  the CLPC fails to start (the PMP's tables, GPU YC3's model), which
  would give the boot the four idle vCPUs, about twice the speed, and
  bring the agent's answer from about 380 s towards 200 s (task 3).
  O3: accept the rate and run MC15 alone on an idle host.
  Recommendation: O2 as the next card, since it is a fault of the model
  and halves every later stage, and O1 after it if the rate is still
  below 9 of 10.

- **Decision (leader, 2026-12-20): Q1 = O2.** A card of its own finds
  why the CLPC does not start and the second cluster stays idle. O1 (a
  slower machine clock) comes only if the rate is still below 9 of 10
  after that card, and then as a question to the operator, since it is a
  design change. This card ends with D4 and the rate from 0 of 10 to 1
  of 10; the 9 of 10 of its task moves to the O2 card and, if needed, O1.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `1e1d87e54`, the
  clean checkout's `git status --porcelain` empty. After: see the
  card's result.
- The composed disk, the copies of each run, the monitor files, the
  stacks of our own binary and the logs stayed in `b2865` on helios and
  are removed at the end. No VM and no daemon of the card is left.
- What left helios: counts, host times, the names of our own threads and
  functions, the host kernel's wait channels, the names of processes and
  of the registry's classes as in MS5, and whether a console line holds
  a given word. No console line of an Apple program, no guest address
  and no register value of the guest.

## Sources read (MS5b)

- T3, `pexpert/arm/pe_identify_machine.c` of `xnu-8796.141.3`, by a
  fetch that answered which tree names it reads (the six frequencies of
  the running CPU's node, no scale of the kernel's time). Facts only.
- vmlab-hv's own `virtio/block.rs` (#1625) for the stepped flush.

# MS5d: the PMP's DMA through `dart-pmp` (card #2876)

Card #2876, 2026-12-20, finding F6 of MS5c (#2871). Base: `next` at
`993602526`. Work folder on helios: `b2876`. Every boot is on a disk
composed on helios from the branch, 8 vCPUs, 8 GiB, `com2` given, no
display, no `gpu`, a copy-on-write copy a boot, the agent client of MS5
from 8 s on, to the agent's answer or to the time. By V6 and MD10 this
section holds names, counts and host times only.

## The change

- **D5. Stream 0 of `dart-pmp` is enabled at power-on, and the PMP's
  RTKit writes its buffers through it** (`apple.rs`, `map::PMP_DART`,
  `map::PMP_STREAM`). Before, the PMP's DMA closure wrote nothing, so
  each entry of its system log was lost with the model's warning that
  the buffer cannot take an entry. Now the DART is set up as `dart-sio`
  is for the AES (stop Y2 of MC6y): the stream is enabled in
  STREAMS_ENABLE from power-on with a TCR of 0, and the PMP writes
  through the stream's tables as they are at each access
  (`Dart::dma_write`), with no invalidation. The TCR still decides: a
  stream the kernel has not given tables reaches nothing. Values of
  ours only. Tests:
  `the_pmps_system_log_lands_through_stream_0_of_dart_pmp` (the stream
  enabled with a TCR of 0 at power-on and after a reset, and with tables
  of ours the PMP's entry at the AP's power-on lands in RAM, the AP gets
  `SYSLOG_LOG`, and the DART records no fault), and
  `every_dart_without_a_master_answers_as_a_dart_at_reset` (STREAMS_ENABLE
  of each idle DART at power-on, now with `dart-pmp`'s stream).

## The runs

| Run | Build | Model warnings: PMP buffer | Console lines with the PMP's entry | End |
|---|---|---|---|---|
| b1 | `next`, `993602526` | 1 | 0 | agent hello at 210.3 s, `/bin/echo` exit 0, no panic |
| m1 | D5 (`70cec04a4`) | 0 | 1 | agent hello at 217.8 s, `/bin/echo` exit 0, no panic |
| m2 | D5 (`70cec04a4`) | 0 | 1 | agent hello at 218.2 s, `/bin/echo` exit 0, no panic |

b1 and m2 ran at the same time, m1 beside a build and the merge bar,
all beside other users' load (load average 8 to 12 of 32 threads). No line of vmlab-hv's log names
`dart-pmp` (no DART fault) in any run.

## The stop

No new stop: the boot reaches the agent's answer on `com2` as in MS5.
S35 of MS5c is unchanged: each of the three runs has one console line of
the CLPC with the words "fail" and "start". D5 is the DMA of MS5c's
option O2 and is no answer to Q1.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `70cec04a4`, the
  clean checkout's `git status --porcelain` empty. After: see the card's
  result.
- The composed disk, the runs and their logs stayed in `b2876` on helios
  and are removed at the end. No VM and no daemon of the card is left.
- What left helios: counts, host times, and whether a console line holds
  a given word or the model's own text. No console line of an Apple
  program, no guest address and no register value of the guest.

# MS5e: the boot rate of next to the agent (card #2883)

Card #2883, 2026-12-20. Base: `next` at `31c664dbc` (with #2865, #2876
and #2878). Work folder on helios: `b2883`. The disk was composed on
helios from `next` by the compose test (the checker accepted it, 0
violations). Every boot is on a copy-on-write copy of it, 8 GiB, `com2`
given, no `gpu`, one boot at a time with no other boot of the card,
beside other users' load (load average 3 to 9 of 32 threads). The agent
client of MS5 says hello from 8 s on and then runs `/bin/echo`. A boot
ends 2 s after that exec answers, 4 s after the console's first panic
line, or at 330 s. Host times count from the start of vmlab-hv. By V6
and MD10 this section holds names, counts and host times only.

## The result in short

- R1. **No display, 8 vCPUs: 10 of 10** (n1 to n10). The agent answers
  at 181.6 s to 248.5 s (median 216.0 s), `/bin/echo` exits 0 in each,
  no console has a panic line.
- R2. **The display on, 8 vCPUs: 10 of 10** (d1 to d10). The display
  without `gpu`, the 36 callbacks of YC8 and the 10 endpoints of `next`
  (all but `dpdev`; `hdcp` is left out of the map by MS6b, one line of
  the boot log a boot). The agent answers at 178.2 s to 316.7 s (median
  231.0 s), `/bin/echo` exits 0 in each, no panic line.
- R3. **S30, S31 and S34 are not seen** in these 20 boots, and no other
  panic.
- R4. **4 vCPUs: 0 of 5** (f1 to f5), from a new stop, S36: the tree
  names 8 CPUs and the machine has 4. No panic line: the watchdog
  resets the machine 4 or 5 times a boot. It is a fault of our model,
  and D6 refuses such a machine at its start.
- R5. **The comparison with MS5b.** The card's premise is not right:
  MS5b booted 8 vCPUs, of which 4 ran (its F3). The same holds on
  `next` (x1, F2): vCPUs 0 to 3 run, vCPUs 4 to 7 are idle. So the
  comparison is at the same 4 busy vCPUs: MS5b 1 of 10 after D4, `next`
  10 of 10. S35 (the second cluster idle) is unchanged, and the boot
  reaches the agent without it.

## The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S30, S31 | IOKit busy timeout of 60 s | not seen in 20 boots | none | Open, Q1 of #2871 (not measured further here) |
| S34 | A spinlock timeout | not seen in 20 boots | none | As MS5b |
| S36 | A machine of 4 vCPUs stands still and the watchdog resets it, again and again, with no panic line | the tree in memory names 8 CPUs under `/cpus` (`cpu0` to `cpu7`), the machine has 4, and the machine starts only the CPUs it has. Between two resets only 1 or 2 of CPUs 1 to 3 get their start, and vCPU 0 is nearly idle (F3). The likely reading is that the kernel waits for CPUs that never come up. This was not traced further | resets at 65.4 s to 67.2 s and every 65 s to 67 s after (f1 to f5, x2) | Fixed by D6 (a refusal) |

## Measured

- F1. The rows of the boots are in "The runs". The agent's time with
  the display on is longer by about 15 s in the median and has the two
  latest answers (d2, d6), both still inside 330 s.
- F2. x1 (8 vCPUs, no display): the CPU time of each vCPU thread at
  180 s is 157 s to 171 s for vCPUs 0 to 3 and 1.8 s to 2.1 s for vCPUs
  4 to 7. The agent answered at 219.9 s.
- F3. x2 (4 vCPUs, no display): vCPU 0 has 7.8 s of CPU time at 60 s,
  vCPUs 1 to 3 under 1 s; resets at 65.9 s, 132.7 s and 199.6 s. The
  console of f1 has 2,593 lines at 330 s against 6,056 of n1 at its
  answer. The model's log of each boot of 4 vCPUs has 3 to 5 lines "the
  watchdog bit: the machine resets" and none of 8 vCPUs.

## The change (one commit and a test)

- **D6. A macOS tree that names more CPUs than the machine has vCPUs is
  refused at the start** (`5a14746a9`, S36):
  `macos_tree::check_cpus`, called after V4's check of the filled tree,
  names both counts and asks for the tree's count. The fixtures of the
  made-up tree, which names two CPUs, boot two vCPUs. Test:
  `a_tree_that_names_more_cpus_than_the_machine_has_is_refused` (the
  made-up tree boots with 2 and 3 vCPUs and is refused with 1, by its
  counts). On helios (r1, v1) a machine of 4 vCPUs is refused before
  its control socket, and one of 8 reaches the agent. vmlab's `macos-m1` profile gives 8 CPUs, so the refusal comes
  only for a machine that asks for fewer. Taking the CPUs that the
  machine lacks out of the tree would let a smaller machine boot. That
  is a change to the model with boots of its own, and is not made here.

## The runs

| Run | vCPUs, display | Agent answer | `/bin/echo` | End |
|---|---|---|---|---|
| n1 | 8, none | 219.1 s | exit 0 at 219.5 s | no panic |
| n2 | 8, none | 248.5 s | exit 0 at 248.7 s | no panic |
| n3 | 8, none | 189.8 s | exit 0 at 203.3 s | no panic |
| n4 | 8, none | 214.8 s | exit 0 at 215.1 s | no panic |
| n5 | 8, none | 181.6 s | exit 0 at 181.9 s | no panic |
| n6 | 8, none | 217.1 s | exit 0 at 217.3 s | no panic |
| n7 | 8, none | 230.6 s | exit 0 at 231.8 s | no panic |
| n8 | 8, none | 213.0 s | exit 0 at 217.6 s | no panic |
| n9 | 8, none | 224.1 s | exit 0 at 224.5 s | no panic |
| n10 | 8, none | 184.9 s | exit 0 at 191.4 s | no panic |
| d1 | 8, on | 252.7 s | exit 0 at 253.8 s | no panic |
| d2 | 8, on | 299.1 s | exit 0 at 299.5 s | no panic |
| d3 | 8, on | 203.3 s | exit 0 at 206.0 s | no panic |
| d4 | 8, on | 191.4 s | exit 0 at 191.7 s | no panic |
| d5 | 8, on | 218.1 s | exit 0 at 219.8 s | no panic |
| d6 | 8, on | 316.7 s | exit 0 at 319.7 s | no panic |
| d7 | 8, on | 202.7 s | exit 0 at 202.9 s | no panic |
| d8 | 8, on | 178.2 s | exit 0 at 183.5 s | no panic |
| d9 | 8, on | 243.9 s | exit 0 at 245.7 s | no panic |
| d10 | 8, on | 264.7 s | exit 0 at 265.0 s | no panic |
| f1 | 4, none | none by 330 s | - | S36: 4 watchdog resets, no panic line |
| f2 | 4, none | none by 330 s | - | S36: 5 watchdog resets, no panic line |
| f3 | 4, none | none by 330 s | - | S36: 4 watchdog resets, no panic line |
| f4 | 4, none | none by 330 s | - | S36: 4 watchdog resets, no panic line |
| f5 | 4, none | none by 330 s | - | S36: 4 watchdog resets, no panic line |
| x1 | 8, none, CPU time a vCPU | 219.9 s | exit 0 at 222.2 s | no panic (F2) |
| x2 | 4, none, CPU time a vCPU | none by 200 s | - | S36: 3 watchdog resets (F3) |
| r1 | 4, none, D6 (`5a14746a9`) | - | - | refused at the start, exit 2, naming 8 CPUs and 4 vCPUs |
| v1 | 8, none, D6 (`5a14746a9`) | 227.1 s | exit 0 at 227.9 s | no panic |

## For Q1 of #2871

On `next`, 8 vCPUs reach the agent 20 of 20 times, with the display or
without it, inside 330 s. The second cluster still does not run (S35),
and the margin to the busy timeout is not measured here: no boot came
near it. This is the number that Q1 waits for. The guest clock is not
changed (O1 waits for the operator).

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `31c664dbc`, the
  clean checkout's `git status --porcelain` empty. After: see the card's
  result.
- The composed disk, the runs and their logs stayed in `b2883` on helios
  and are removed at the end. No VM and no daemon of the card is left.
- What left helios: counts, host times, CPU times of our own threads,
  the names of the children of `/cpus` (`cpu0` to `cpu7`, read from the
  tree in memory by our own parser), the model's own log lines, and
  whether a console holds a panic line. No console line of an Apple
  program, no guest address and no register value of the guest.

## Sources read (MS5e)

- None outside the repo: our model's code (`apple.rs`,
  `apple/macos_tree.rs`), its logs, and the earlier sections of this
  report.

# MS5f: macOS on 4 vCPUs, `/cpus` trimmed to the vCPU count (card #2886)

Card #2886, 2026-12-20. Base: `next` at `0826aa826`. Work folder on
helios: `b2886`. The disk was composed on helios from `next` by the
compose test (exit 0, the checker accepted it), from the one restore
image in `/home/vmlab/apple-assets`. Every boot runs the release
`vmlab-hv` of the branch at `029d61db1` on a copy-on-write copy of that
disk, 8 GiB, `com2` given, no display, no `gpu`, one boot at a time with
no other boot or build of the card, beside other users' load (load
average 4 to 8 of 32 threads). The harness is MS5e's (the agent client
says hello from 8 s on and then runs `/bin/echo`). A boot ends 2 s after
that exec answers, 4 s after the console's first panic line, or at
330 s. Host times count from the start of vmlab-hv. By V6 and MD10 this
section holds names, counts, sizes and host times only.

## The result in short

- R1. **4 vCPUs: 5 of 5** (g1 to g5). The agent answers at 227.1 s to
  321.5 s (median 310.4 s), `/bin/echo` exits 0 in each, no console has
  a panic line, and the model's log has no watchdog reset. S36 is gone.
- R2. **8 vCPUs: unchanged** (e1). The agent answers at 267.2 s, and the
  boot log names no CPU taken out and no count changed.
- R3. **No new stop** in these 6 boots.
- R4. The margin of 4 vCPUs to 330 s is small: three of the five
  answers come after 310 s. The 8-vCPU boots of MS5e answered at
  181.6 s to 248.5 s. Whether that is the fewer busy vCPUs or the load
  of the host was not measured (out of scope, as S35 and the guest
  clock).

## What the tree names (measured)

Read on helios from the boot set's tree by our own parser (a scratch
reader of the work folder, in no commit), names and sizes only, and
whether a value equals a count:

- F1. `/cpus` has 8 children, `cpu0` to `cpu7`, each of 23 properties
  of the same names. `cpu-id` is 0 to 7 in that order, `cluster-id` 0
  for `cpu0` to `cpu3` and 1 for `cpu4` to `cpu7`. This is the order in
  which vmlab-hv numbers its vCPUs (`apple/cpu.rs`: CPUs 0 to 3 the E
  cluster), so the CPUs of a cpu-id below the vCPU count are the E
  cluster first.
- F2. Two properties outside `/cpus` count the tree's CPUs: `#main-cpus`
  of `/arm-io/aic` (one word, equal to the count of CPUs) and `clusters`
  of `/arm-io/pmgr` (two words, each equal to 4, the cores of a
  cluster).
- F3. Other names that hold `cpu` or `cluster` do not count them:
  `numClusters` of `/arm-io/mca-switch` is not the count of clusters,
  `cpms-dt-topology` of `/arm-io/pmgr/ppm` (8 words) holds no count of
  CPUs or clusters, and `acc-impl` and `cpm-impl` of `/arm-io` are the
  register blocks of the clusters, which the machine has whatever its
  vCPUs. These stay as they are. The node `/arm-io/pmgr/clpc` is S35's
  and was not touched.

## The change (one commit and its tests)

- **D7. The CPUs that the machine lacks are taken out of the tree in
  memory** (`e53226995`, with `029d61db1` its formatting; MQ4 = O1).
  `REMOVALS` has a row of the new kind `When::CpuBeyondVcpus`: parent
  `/cpus`, node `*`, the reason S36. `macos_tree::fill` takes each child
  of `/cpus` whose `cpu-id` is the vCPU count (`Inputs::vcpus`) or above
  out, and then writes `#main-cpus` and `clusters` (F2) with the counts
  of the CPUs that stay, a cluster with none left dropping off the end
  of `clusters`; each only where it held the counts of the tree's CPUs.
  The boot log has a line for each CPU taken out
  (`macos_tree::removal_line`) and for each count changed
  (`macos_tree::recount_line`). With 4 vCPUs that is `cpu4` to `cpu7`,
  `#main-cpus` 4 and `clusters` one word of 4. The file on disk is not
  changed.
- **D6 of MS5e is replaced.** `check_cpus` still runs after the fill and
  now refuses only a tree that cannot be trimmed: a CPU without a
  `cpu-id` of one word, or two CPUs of one `cpu-id`, naming both counts.
  0 vCPUs, and more than 8, are refused before as for every apple
  machine. More vCPUs than the tree names CPUs is allowed as before:
  the extra vCPUs are never started.
- Tests: `a_machine_of_fewer_vcpus_keeps_the_first_cpus_of_the_tree`
  (the made-up tree of an M1's 8 CPUs on 4 and on 2 vCPUs, and 6 keeping
  both clusters),
  `a_machine_of_as_many_vcpus_as_the_tree_keeps_its_cpus_and_counts`
  (8 vCPUs, and the two-CPU tree on 3, unchanged),
  `a_tree_that_cannot_be_trimmed_is_refused_and_a_foreign_count_kept`,
  `a_tree_that_names_more_cpus_than_the_machine_has_is_trimmed_or_refused`
  (assembly), and at the seam S1
  `a_machine_of_fewer_vcpus_boots_with_the_cpus_it_lacks_taken_out_of_its_tree`.
  The counts in the tests are the M1's two clusters of four of
  `apple/cpu.rs`, no value of a user's tree.

## The runs

| Run | vCPUs, display | Agent answer | `/bin/echo` | End |
|---|---|---|---|---|
| g1 | 4, none | 227.1 s | exit 0 at 235.5 s | no panic, no watchdog reset |
| g2 | 4, none | 227.6 s | exit 0 at 227.8 s | no panic, no watchdog reset |
| g3 | 4, none | 321.5 s | exit 0 at 321.7 s | no panic, no watchdog reset |
| g4 | 4, none | 310.4 s | exit 0 at 310.8 s | no panic, no watchdog reset |
| g5 | 4, none | 315.9 s | exit 0 at 316.6 s | no panic, no watchdog reset |
| e1 | 8, none | 267.2 s | exit 0 at 268.4 s | no panic, nothing trimmed |

The consoles of g1 to g5 have 5,600 to 7,020 lines, against 2,593 of
MS5e's f1 at 330 s.

## The stops

| Stop | What | State |
|---|---|---|
| S36 | A machine of 4 vCPUs stands still and the watchdog resets it | Fixed by D7: 5 of 5 boots of 4 vCPUs reach the agent |

No new stop.

## F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `0826aa826`, the
  clean checkout's `git status --porcelain` empty. After the boots: exit
  0 at `0826aa826` and at `029d61db1`, both checkouts' `git status
  --porcelain` empty.
- The composed disk, the boot set, the runs and their logs stayed in
  `b2886` on helios and are removed at the end. No VM and no daemon of
  the card is left.
- What left helios: counts, sizes and host times, the names of the
  children of `/cpus` and of the properties of F1 to F3, the values of
  `cpu-id` and `cluster-id` (0 to 7, 0 and 1), whether a value equals a
  count, the model's own log lines, and whether a console holds a panic
  line. No console line of an Apple program, no guest address and no
  register value of the guest.

## Sources read (MS5f)

- None outside the repo: our model's code (`apple.rs`, `apple/cpu.rs`,
  `apple/macos_tree.rs`), its logs, the tree's names as above, and the
  earlier sections of this report.

# MS5c: the second cluster and the CLPC (card #2871)

Card #2871, 2026-12-20. Base: `next` at `7c4590679`. Work folder on
helios: `b2871`. Every boot is on a disk composed on helios from `next`,
8 vCPUs, 8 GiB, `com2`, no display. The card asked why the second CPU
cluster stays in `WFI` and why the CLPC (`AppleT8103CLPCv3`) does not
start, and to fix both in the model. **No fix is made.** The second
cluster is idle because the CLPC does not start (F1), and the CLPC does
not start on a state of the PMP's firmware that no public text describes
(F2 to F5). The chain stops at an operator decision (Q1 below).

### What was measured

- **F1. The second cluster runs, the guest's scheduler gives it no
  thread.** The CPU start block starts CPUs 1 to 7 at boot (the model's
  log), and each of CPUs 4 to 7 sits in its idle loop: 27 samples of
  each from 30 s to 300 s (run `a1`) show 1 to 3 distinct PCs, all at
  EL2. Cause, from the open XNU source of 13.5 (`xnu-8796.141.3`,
  `osfmk/kern/sched_clutch.c`, the Edge scheduler): every thread group
  starts with the boot cluster (`pset0`, the E cluster) as its preferred
  cluster, and `sched_edge_cpu_init_completed` sets the edge from an E
  cluster to a P cluster with migration and steal not allowed. Only the
  performance controller changes either (`sched_edge_matrix_set`, the
  preferred clusters of a thread group). Without a CLPC no thread leaves
  the E cluster. The CPU start, the fast IPI to the other cluster
  (`ml_cpu_signal_type` against `cpu.rs`) and the `WFI` of the model are
  not the cause. Nothing in the model makes the P cluster run without
  the CLPC.
- **F2. Where the CLPC stops.** Its start line comes at about 7.4 s host
  time and its failure line at about 9.6 s (run `a1`, the console by host
  time). A guest trace with the load trigger on the failure text (run
  `t2`) and the ring sorted by the collection's entries: the CLPC calls
  `ApplePMGR`, which sends `ApplePMP` a request (run `q4`),
  and `ApplePMP` answers it from a field of its own that reads 0. The
  CLPC fails right after the second such call. The field is never
  nonzero in any run of this card.
- **F3. The PMP's conversation stops after `Configure_Ack`.** With the
  PMP's messages logged (runs `t3`, `r5`): `Startup`, then the AP's
  `Configure`, then the model's `Configure_Ack`, and the AP sends nothing
  more: no `Init1`, `Init2` or 0x100 (T2's order). The field of
  `Configure` is a 4K page number, the same in every run. It names
  the shared memory as an address through `dart-pmp` (MS5i, run `c1`).
- **F4. The field of `Configure_Ack` is a page the AP reads.** Scratch
  builds (no commit) answered it with other values. 0, the model's
  answer: the AP reads nothing. Any other value: the AP reads the
  physical page of that number at once, first one byte at +0x400 (runs
  `p6`, `p7`, `p8`; the page as an SError where the M1 maps nothing). A
  logging register file at a free page gave the reads: a byte at +0x400,
  which counts a list of bytes after it (+0x401 on, read one by one), a
  byte at +0x410, a 32-bit word at +0x800, a 64-bit word at +0x0 while
  that word is 0, and a 16-bit word at +0xa02 (runs `p9` to `r7`). With
  the word at +0x800 0 the boot panics in ApplePMGR when it starts the PMP (a
  `REQUIRE` on the memory map of an energy node): the power manager
  builds its energy nodes from the page. With it nonzero the panic is
  gone, and the CLPC still fails on the field of F2.
- **F5. A message of the firmware that the AP did not ask for panics
  it.** A scratch build sent each of the types 0x200, 0x202, 0x100 and
  their acknowledgements after `Configure_Ack` (runs `s1`, `s2`): each
  boot panics in `ApplePMP`'s message handler on a `REQUIRE` that a
  command is pending for the message's domain. Those types answer
  commands of the AP. So the AP sends its next command only after a
  state of the firmware that it reads elsewhere (the page of F4 or the
  shared memory of `Configure`), and no text says which.
- **F6. The PMP's DMA.** The model writes nothing through `dart-pmp`
  (`apple.rs`). In a scratch build the PMP's RTKit writes through stream
  0 of that DART once the stream is enabled at power-on, as `dart-sio`
  is for the AES (stop Y2 of MC6y): the PMP's system log then reaches
  the console, and the warning that its buffer takes no entry is gone.
  Not committed: no stop of this card needs it alone.

### The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S35 | The CLPC fails to start; the P cluster gets no thread | `AppleT8103CLPCv3` through `ApplePMGR` to `ApplePMP` (one request), on a field of `ApplePMP` that the PMP's firmware would set | 9.6 s (a1) | Open: Q1 |
| S35a | ApplePMGR panics at the PMP start on the memory map of an energy node | the page of `Configure_Ack` with its word at +0x800 zero | at the PMP's start (p9 to p13) | Only with a scratch answer, not in `next` |
| S35b | `ApplePMP`'s message handler panics: no command pending for the domain | an unasked message of the firmware | at the PMP's start (s1, s2) | Only with a scratch answer, not in `next` |

### The rate

No change was committed, so the rate after is the rate of `next`. MS5b
(#2865) measured 0 of 10 boots of `next` to the agent before its own
fix (the ANS2 flush on a thread, not in `next` at `7c4590679`). Run `a1`
of this card (`next`, `7c4590679`, alone on helios): no panic to 300 s,
no answer of the agent by 292 s. No further rate runs were made: they
would measure the same tree.

### Questions for the operator (MS5c)

- **Q1 (S35).** The CLPC needs a state of the PMP's firmware after
  `Configure_Ack` that no public text gives: the page of F4 and what
  makes `ApplePMP` send its next command. Options:
  - O1: the slower guest clock of MS5b (a design change, not built here).
  - O2: a card that builds the PMP's side from the AP's reads alone:
    the page of F4 (values of ours, mark D), the DMA of F6, and then each
    next read or wait of `ApplePMP`, `ApplePMGR` and the CLPC by trace,
    with no text to check any value against. The size is open: each
    answer so far led to one more structure.
  - O3: a reading of a real M1's PMP state after its boot (the page of
    F4 and the shared memory of `Configure`), which needs m1n1 on the
    J293 and is outside this card (the card keeps m1 and zeus out).
  Recommendation: O3 if a reading of the J293 can be had, else O1.
  O2 stays a guess at every step.

### F5 step 2, and the handling of the files

- `just ci::apple-assets` before the work: exit 0 at `7c4590679`, the
  clean checkout's `git status --porcelain` empty. After: see the card's
  result.
- The composed disk, the runs, the scratch builds and their logs stayed
  in `b2871` on helios. No VM and no daemon of the card is left.
- What left helios: counts, host times, names of kernel extensions,
  classes, functions of panic texts and tree properties, offsets inside
  the page of F4 and of the scratch tables, and the register offsets and
  values of our own models. The request code of F2 and the page number
  of `Configure` were read in the session, and this report holds
  neither.
- Slips, none in a commit: (S1) one instruction word of the guest, from
  vmlab-hv's undefined-instruction warning, was printed into the session.
  (S2) seven short names from the CLPC's constant data, and a few other
  names of the same kind from the trace's string reads, were printed into
  the session. (S3) The names of the entries of four properties of
  `/arm-io/pmgr` (`events`, `power-domains`, `energy-counters`,
  `perf-domains`) and of `function-perf-boost` were printed into the
  session, with the integer fields of `energy-counters`. None is in this
  report or in a commit.

### Sources read (MS5c)

- The open XNU source of 13.5, tag `xnu-8796.141.3` (APSL):
  `osfmk/kern/sched_clutch.c` (the Edge scheduler), `sched_prim.c`,
  `sched_amp.c`, `sched_amp_common.c`, `processor.c`,
  `osfmk/arm64/machine_routines.c` (`ml_cpu_signal_type`),
  `osfmk/arm64/cpu.c` (`cpu_idle`), `iokit/Kernel/IOCPU.cpp`. Read for
  facts.
- m1n1 (MIT, with GPL-2.0-or-later files): `proxyclient/m1n1/fw/pmp.py`
  (the v1 messages), `proxyclient/tools/pmp_assist.py`, `src/kboot.c`
  (`dt_set_pmp`), `proxyclient/m1n1/adt.py` (the PMGR's tables). Asahi
  Linux: `drivers/soc/apple/pmp.rs` and `drivers/pmdomain/apple/pmp-report.c`
  (the protocol of the later PMP, which the T8103 does not speak). Read
  for facts, nothing copied.
- Our model's logs, guest traces by offsets and counts, the guest's
  console by words, on helios.

# MS5g: the PMP after `Configure_Ack`, from the O3 reading (card #2871)

Card #2871, second run, 2026-12-21, after the operator's answer to Q1 of
MS5c (O3). Base: `next` merged into the branch at `5a978bf74`. Work
folder on helios: `b2871`. The disk was composed on helios from the
branch by the compose test (exit 0). The reading of a real M1 is T12 of
MC6-REPORT.md (#2815); its raw pages stay on zeus, and this card took
from them only the layout: which words and bytes are nonzero, string or
not, the bit length of a field, whether a field lies inside a range of
the AP's own table, and whether two fields are equal. Every boot is
8 vCPUs, 8 GiB, `com2`, no display, no `gpu`, on a copy-on-write copy of
the disk. By V6 and MD10 this section holds names, counts, offsets and
host times only.

## The result in short

- R1. **The CLPC still does not start, and the P cluster still gets no
  thread.** Each boot has the CLPC's one failure line, and at 100 s
  vCPUs 4 to 7 have about 3 s of CPU time each against 70 s to 89 s for
  vCPUs 0 to 3, on the branch (rm1) as on the base (rb1).
- R2. **Two stops of MS5c are passed.** `Configure_Ack` now names a page
  that the power manager reads (S35's first half), and the page keeps it
  from the panic on an energy node's memory map (S35a). The chain stops
  at the next stop, S37: after `Configure_Ack` the AP sends no `Init1`.
- R3. **The rate, one boot at a time: 4 of 5 on the branch** (rm2 to
  rm6, the agent's hello at 261.3 s to 348.0 s, median 279.2 s), and 2 of
  2 on the base (rb2, rb3, at 256.2 s and 342.2 s), beside a load of 10
  to 15 of 32 threads. The one failure (rm5) is the 60 s busy timeout of
  the registry (S30, S31) at 118.0 s. Two boots at a time end at that
  timeout at 108.9 s to 122.1 s, the base (rb1) as the branch (r1, r2,
  rm1): MS5b's timing stop under the host's load. The change does not
  make the boot faster, because S35 is still open, and the runs show no
  sign that it makes it slower.

## Measured

- F1. **The PMP's acknowledgements carry the fields of their requests.**
  In T12's mailbox, each of the 85 answers of the firmware (0x201, 0x203,
  0x205, 0x209, 0x20b, 0x20d and 0x110) has exactly the fields of the
  AP's request before it, and nothing answers 0x20e and 0x20f. The AP
  sends `Init1` at most 23 ms after `Configure_Ack` (the reading paused
  the guest in between).
- F2. **The page of `Configure_Ack` is a page of the PMP's SRAM.** Its
  field is a physical page number (T12's tool reads it so), and on the
  real M1 that page lies in the third `reg` of `/arm-io/pmp` (512 KiB,
  2 MiB below the power manager), which the model did not decode. F3 and
  F4 of MS5c read it as a free page; the region it belongs to is the
  new fact. The model now has the region and keeps the page in it at an
  offset of ours.
- F3. **What the power manager reads of the page** (runs `e2`, `e3`, the
  model's log of the offsets it reads). `ApplePMGR` reads it from its
  work loop right after the acknowledgement, in two passes over a list
  of nodes. First pass, per node: the first byte of a name in a 16-byte
  slot from +0x400 (the list ends at an empty slot), a 32-bit word from
  +0x800, and, only where that word is 0, a 64-bit word from +0x20.
  Second pass, per node: the name to its end and the upper 16 bits of a
  32-bit word from +0xa00. On the real M1 (T12, layout only) the page
  has 22 names, ASCII and NUL-ended; the 32-bit word is nonzero for six
  nodes, each below 0x100; the 64-bit word of 14 of the others is an
  address inside the table of DART mappings that the AP writes at
  +0xe000 of the shared memory (the PMP's view of its own registers), so
  the AP turns it into a mapping it already made; the words at +0xa00 are
  zero in their upper halves. A node with both words 0 panics the power
  manager on its memory map (S35a; run `e2`, 22 names of which 4 had a
  word). That explains MS5c's F4 without its reading of a count: +0x400
  is a name, not a count.
- F4. **What follows the page** (traces `t3`, `t4` of the guest trace,
  kext names and counts only). After the second pass `ApplePMGR` calls
  `ApplePMP` once (10 blocks), walks seven entries of a table of its own
  and leaves its work loop. No block of `RTBuddy` follows on that vCPU,
  and the AP sends nothing more on endpoint 0x20: no `Init1`. In the
  150,000 blocks before the parse, no load reads the shared memory of
  `Configure` (it carried a pattern of ours in run `t4`), and filling the
  firmware's three parts of it (the properties at +0x0, the device
  information at +0x4000, the status at +0xc000, after m1n1's `pmp.py`)
  with a pattern or with nonzero status words changed nothing (runs `e4`,
  `e6`). A `Configure_Ack` sent 30 ms late (run `e7`) is not delivered:
  the AP does not touch the mailbox while it waits for the interrupt, and
  the model sends only from a mailbox access. That test is not done.

## The changes (one commit and a test each)

- **D7. The AP's later requests are acknowledged with their fields**
  (`0cf1b7948`, F1): 0x204, 0x208, 0x20a and 0x20c get the next type up
  with the request's fields, and 0x20e and 0x20f get no answer and no
  warning (`pmp.rs`, `REQUESTS`, `NOTICES`). Test:
  `the_later_requests_are_acknowledged_with_their_fields_and_the_notices_are_not`.
  The boot of 13.5 on the model does not reach them yet (S37).
- **D8. `Configure_Ack` names an information page in the PMP's SRAM**
  (`c6f503050`, F2, F3): the SRAM at `map::PMP_SRAM` (512 KiB,
  read-only, zero but for the page), the page at an offset of ours with
  four nodes of ours, `pmp0` to `pmp3`, each with a 32-bit word of ours
  (nonzero, below 0x100), and the acknowledgement's field the page's
  number (`pmp.rs`, `Sram`, `info_page`; `apple.rs`). Values of ours
  only (mark D). The nodes whose 64-bit word points into the AP's DART
  table are left out: the firmware would have to read that table through
  `dart-pmp`, and S37 does not need them. Tests:
  `the_sram_holds_the_information_page_in_the_layout_of_t12` (the
  offsets of F3, the end of the list, a write dropped),
  `configure_ack_names_the_information_page_in_the_pmps_sram` (the
  machine: the SRAM's place, the page through the bus, and the
  acknowledgement's field after RTKit's boot and `Configure`), and the
  existing PMP tests with the field.

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S35 | The CLPC fails to start; the P cluster gets no thread | `AppleT8103CLPCv3` through `ApplePMGR` to `ApplePMP` | 9 s to 14 s | Open: it now waits on S37 |
| S35a | `ApplePMGR` panics on an energy node's memory map | a node of the page with both words 0 | at the parse | Passed by D8 (no node without a word) |
| S37 | After `Configure_Ack` and the page, the AP sends no `Init1` | `ApplePMP` after `ApplePMGR`'s parse (F4) | right after `Configure_Ack`, 8 s to 14 s | Open: Q2 |

## The runs

Host times from the start of vmlab-hv. "P cluster" is the CPU time of
vCPUs 4 to 7 at 100 s, "E cluster" of vCPUs 0 to 3 (the thread monitor).
Each console has the CLPC's one failure line.

| Run | Build | Alone | Agent's hello | `/bin/echo` | End | E cluster at 100 s | P cluster at 100 s |
|---|---|---|---|---|---|---|---|
| r1 | branch `c6f503050` | no (with r2, a build) | none | none | busy timeout panic at 109.6 s | 76 s to 89 s | 2 s each |
| r2 | branch | no (with r1, a build) | none | none | busy timeout panic at 108.9 s | 77 s to 91 s | 2 s each |
| rb1 | base `5a978bf74` | no (with rm1) | none | none | busy timeout panic at 117.2 s | 70 s to 87 s | 2 s each |
| rm1 | branch | no (with rb1) | none | none | busy timeout panic at 122.1 s | 70 s to 89 s | 2 s to 3 s |
| rm2 | branch | yes | 279.5 s | exit 0 | the answer | 76 s to 90 s | 2 s each |
| rm3 | branch | yes | 348.0 s | exit 0 | the answer | 77 s to 90 s | 1 s each |
| rm4 | branch | yes | 261.3 s | exit 0 | the answer | 78 s to 90 s | 1 s to 2 s |
| rm5 | branch | yes | none | none | busy timeout panic at 118.0 s | 73 s to 88 s | 2 s each |
| rm6 | branch | yes | 278.8 s | exit 0 | the answer | 73 s to 90 s | 2 s each |
| rb2 | base | yes | 256.2 s | exit 0 | the answer | 78 s to 90 s | 1 s to 2 s |
| rb3 | base | yes | 342.2 s | exit 0 | the answer | 75 s to 90 s | 2 s each |

Load average of the host from 10 to 15 of 32 threads, from other users,
against 3 to 9 in MS5e. The branch alone: 4 of 5 (median hello 279.2 s);
the base alone: 2 of 2. MS5e had 10 of 10 alone at 181.6 s to 248.5 s
(median 216.0 s) under a lighter load.

## Question for the operator (MS5g)

- **Q2 (S37).** Answered by the leader as O1; see MS5h. What makes
  `ApplePMP` send `Init1` is not in the page, not in the firmware's parts of the shared memory as far as a pattern
  shows, and not in a trace of the vCPU that parses the page. Options:
  - O1: a card that traces `ApplePMP` itself: its message handler and
    the work loop that would send `Init1`, by the guest trace on each
    vCPU (`at=` on its blocks), to find the state it waits on. Values
    of ours as before.
  - O2: a second reading on the real M1 (#2815's set-up), now of the
    shared memory of `Configure` at `Configure_Ack` with the AP's reads
    of it marked, so that the parts `ApplePMP` reads are known before
    the model fills them.
  - O3: stop here: the boot reaches the agent without the CLPC (MS5e),
    at half the CPUs.
  Recommendation: O1, then O2 only if O1 shows that `ApplePMP` waits on
  the shared memory.

## F5 step 2, and the handling of the files

- `just ci::apple-assets`: see the card's result.
- What left helios and zeus: counts, offsets, bit lengths, byte classes
  (zero, ASCII, other) and comparisons of fields of T12's pages, the
  names of kernel extensions and the kernel collection's regions in the
  trace, host times, the model's own log lines, and whether a console
  line holds a given word. No byte value of T12's pages, no name of the
  page, no console line of an Apple program, no guest address.
- The composed disk, the runs, the scratch builds and their logs stayed
  in `b2871` on helios and are removed at the end. No VM and no daemon
  of the card is left.

## Sources read (MS5g)

- T12 of MC6-REPORT.md (#2815) and its pages on zeus, for the layout
  only.
- m1n1 (proxyclient `m1n1/fw/pmp.py`, GPL-2.0-or-later): the message
  types, the shared memory's parts and the client's order. Read for
  facts, nothing copied.
- Our model's logs and the guest trace of the runs, by offsets, names of
  kernel extensions and counts.

# MS5h: what `ApplePMP` waits on before `Init1` (card #2871, Q2 = O1)

Card #2871, third run, 2026-12-21, after the leader's answer to Q2 of
MS5g (O1: trace `ApplePMP`, then O2 only if the wait is on the shared
memory). Base: `next` merged into the branch at `557b6325b`. Work folder
on helios: `b2871`, the disk composed there from the branch (exit 0).
Every boot is 8 vCPUs, 8 GiB, `com2`, no display, no `gpu`, on a
copy-on-write copy of the disk. The traces used the block trigger over
the text of `ApplePMP` and `ApplePMPFirmware` (and, in one run, of
`ApplePMGR`) on every vCPU. Two scratch builds, never committed, armed
the trace only from the PMP's first RTKit message (so that a boot reaches
the PMP in about 80 s of host time), raised the cap of the stderr log,
logged the AP's reads of the PMP's SRAM, and wrote single bytes of ours
into the shared memory of `Configure` through `dart-pmp` when the AP
sends it. By V6 and MD10 this section holds names of kernel extensions,
offsets, counts and host times only; the only values in it are ours.

## The result in short

- R1. **The wait is on the shared memory** (step 3 of the hand-off):
  `ApplePMP` decides at `Configure_Ack` from the device information that
  the firmware writes at +0x4000 of the shared memory of `Configure`,
  which the model leaves zero. With two bytes of ours there, the AP sends
  `Init1` 154 ms after `Configure_Ack` (run `pb`, no trace), then `Init2`
  and the later requests and notices of T12. S37 is that wait.
- R2. **The CLPC still fails with those two bytes, and the P cluster
  still gets no thread** (run `m1` against `m0`): the CLPC's two console
  lines are at the same places, and at 100 s vCPUs 4 to 7 have about
  2.5 s of CPU time each against 72 s to 90 s for vCPUs 0 to 3, in both.
  What the device information must hold is the next question (Q3), and
  no public text gives it.
- R3. No model change is committed: by the hand-off, a wait on the shared
  memory goes to O2 (a reading of the real M1).

## Measured

- F1. **`ApplePMP` handles `Configure_Ack` itself** (runs `p3`, `p8`).
  On one vCPU, 20 ms after the acknowledgement, its handler
  (`ApplePMP`+0x60e4 to +0x6448) reads the information page of MS5g's D8
  (the first byte of each name from +0x400 and the word at +0x800, four
  nodes, the list ending at the empty slot +0x440) and keeps the count
  of nodes. It then reads two lists of another page (F2), keeps a count
  of each, logs, and returns through +0x4bc8 and +0x64b4 to +0x4d74. No
  block of it sends a message: with both counts 0 the handler ends there,
  and nothing of `ApplePMP` runs after it but the polled request path of
  MS5c (+0x9614 to +0x74cc, eleven blocks) and a helper (+0x402c). The
  power manager's parse of the page (MS5g F3) comes later, from its own
  work loop.
- F2. **That page is the device information at +0x4000 of the shared
  memory** (runs `p8`, `pa`, `pb` to `pf`). It is not the SRAM (the
  model's log of the AP's SRAM reads shows none at those offsets after
  `Configure`) and not +0x0 of the shared memory (run `p8`: bytes of ours
  at +0x0 and +0xb0 change nothing). With a byte of ours at +0x4000 and
  one at +0x40b0, the handler takes the other path (run `pa`):
  - the first list starts at +0x4000, with records of 0x2c bytes: the
    handler reads one byte at +0x0 of each record and stops at the first
    0 (four records fill the 0xb0 bytes before the second list), and
    reads one byte at +0x8 of a record;
  - the second list starts at +0x40b0, with records of 0x18 bytes: one
    byte at +0x0 of each, ending at the first 0;
  - with one record in each list, the handler goes on, and the AP sends
    `Init1`.
  One byte at +0x4000 alone, or at +0x40b0 alone, is not enough (runs
  `pe`, `pf`: no `Init1`); both are (runs `pb`, `pa`). Bytes of ours at
  +0x8000 and +0xc000 (runs `pc`, `pd`) change nothing. MS5g's runs
  `e4` and `e6` filled these parts with a 32-bit pattern whose byte at
  +0x4000 is 0, which is why they showed no change.
- F3. **After `Init1`** (run `pa`, under the trace; run `pb`, without):
  `Init1` and `Init2` are acknowledged by the model with their fields
  (D7), and the AP then sends 0x20e notices and one 0x208 request,
  acknowledged with 0x209, as on the real M1 in T12. The AP sends no
  0x100 in these runs.
- F4. **The CLPC and the P cluster do not change** (runs `m0`, `m1`, two
  boots at a time, one with the two bytes of F2): the CLPC's start and
  failure lines are at about the same console lines in both, and the CPU
  times at 100 s are those of R2. The CLPC's request (MS5c F2) is
  answered from state that the device information or a later firmware
  message would fill.
- F5. **The power manager driver reads the SRAM before the PMP starts**
  (run `p9`): at about 9.7 s, before `Startup`, five passes each read
  32-bit words at +0x20 to +0x100, +0x204 to +0x244, +0xc00 to +0xc40,
  +0x1020 to +0x1060, +0x1204 to +0x1244, +0x4020 to +0x4060 and +0x4204
  to +0x4244 of the SRAM, all 0 in the model. Nothing waits on them as
  far as these runs show; they are what a reading of the real SRAM would
  have to cover too.

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S35 | The CLPC fails to start; the P cluster gets no thread | `AppleT8103CLPCv3` through `ApplePMGR` to `ApplePMP` | 9 s to 14 s | Open: it waits on S38 |
| S37 | After `Configure_Ack` the AP sends no `Init1` | `ApplePMP`'s handler of `Configure_Ack` (F1), from the device information at +0x4000 of the shared memory (F2) | 20 ms after `Configure_Ack` | Found: two lists of records there must each have one; with bytes of ours `Init1` comes |
| S38 | With `Init1`, `Init2` and the requests, the CLPC still fails | the content of the device information (F2, F4) | 9 s to 14 s | Open: Q3 |

## The runs

Host times from the start of vmlab-hv. "Scratch" is the scratch build of
the branch (`557b6325b` with the patches above, not committed).

| Run | Build | Trace | Bytes of ours in the shared memory | What it shows |
|---|---|---|---|---|
| p1 | branch | `ApplePMP`, from the start | none | the trace from the start is too slow (45 console lines in 40 s) |
| p2 | branch | none | none | the PMP's messages: `Startup` at 9.55 s, `Configure` at 9.58 s, no `Init1` |
| p3 | branch | `ApplePMP` and `ApplePMPFirmware` | none | F1 |
| p4 | branch | with `ApplePMGR` | none | the stderr cap ended the log before the PMP |
| p5 | scratch | with `ApplePMGR`, armed | none | the power manager's blocks on all eight vCPUs; a spinlock timeout panic under the trace |
| p6, p7 | scratch | armed too late | +0x0, +0xb0 | none (the handler ran before the arming) |
| p8 | scratch | armed | +0x0, +0xb0 | F2: not that page |
| p9 | scratch | none, SRAM reads logged | none | F5 |
| pa | scratch | armed | +0x4000, +0x40b0, +0x8000, +0x80b0, +0xc000, +0xc0b0 | `Init1`, `Init2`, 0x20e, 0x208; the lists of F2 |
| pb | scratch | none | +0x4000, +0x40b0 | `Init1` 154 ms after `Configure_Ack` |
| pc | scratch | none | +0x8000, +0x80b0 | no `Init1` |
| pd | scratch | none | +0xc000, +0xc0b0 | no `Init1` |
| pe | scratch | none | +0x4000 | no `Init1` |
| pf | scratch | none | +0x40b0 | no `Init1` |
| m0 | scratch | none | none | CLPC fails, P cluster 2.5 s each at 100 s (two boots at a time) |
| m1 | scratch | none | +0x4000, +0x40b0 | the same as m0 (F4) |

No boot of this run went on to the agent: the rate of MS5g stands.

## Question for the operator (MS5h)

- **Q3 (S38), answered: O1 (the leader, hand-off 283; see MS5i).**
  `ApplePMP` waits on the device information of the
  shared memory (F2), which the firmware writes and the model does not.
  Bytes of ours start the conversation of T12 but do not start the CLPC,
  so the content matters. Options:
  - O1: O2 of MS5g, a reading of the real M1 (#2815's set-up), now
    narrowed: the shared memory of `Configure` at `Configure_Ack`, its
    part +0x4000 to +0x5000 (the two lists of F2: records of 0x2c bytes
    from +0x4000 and of 0x18 bytes from +0x40b0, how many, which bytes
    are nonzero, text or not), and the SRAM ranges of F5, for the layout
    only. Values of ours in the model, as before.
  - O2: probe the content with values of ours (record by record, with
    the trace on the CLPC's request). Open-ended.
  - O3: stop here: the boot reaches the agent without the CLPC.
  Recommendation: O1, the step the hand-off names for this case.

## F5 step 2, and the handling of the files

- `just ci::apple-assets`: exit 0 before this run (at `557b6325b`, clean
  checkout, `git status --porcelain` empty); after: see the card's
  result.
- What left helios: offsets, record strides, counts, kernel-extension
  names with code offsets, host times, the model's own log lines, whether
  a console line holds a given word, and the bytes of ours. No byte of
  the guest's memory other than ours, no console text, no guest address.
- The composed disk, the runs, the scratch builds and their logs stayed
  in `b2871` on helios and are removed at the end. No VM and no daemon
  of the card is left.

## Sources read (MS5h)

- m1n1 (proxyclient `m1n1/fw/pmp.py`, GPL-2.0-or-later): the parts of the
  shared memory (the properties at +0x0, the device information at
  +0x4000, the status at +0xc000) and that the client sends `Init1` right
  after `Configure_Ack`. Read for facts, nothing copied.
- Our model's logs and the guest trace of the runs, by offsets, names of
  kernel extensions and counts.

# MS5i: the device information from the O3 reading (card #2871, Q3 = O1)

Card #2871, fourth run, 2026-12-21, after the leader's answer to Q3 of
MS5h (O1: the second reading of the real M1, hand-off 283). Base: the
branch at `039a7a0b2` (`next` merged at `557b6325b`, nothing newer on
`next`). Work folder on helios: `b2871`, the disk composed there from the
branch (exit 0). Every boot is 8 vCPUs, 8 GiB, `com2`, no display, no
`gpu`, on a copy-on-write copy of the disk. By V6 and MD10 this section
holds names of kernel extensions and tree properties, offsets, sizes,
counts, labels of records and host times; no name or value of an Apple
file or of the real M1's pages is in it, and the only values are ours.

## The result in short

- R1. **No visit was needed.** #2815's run 6 (M1N1-SETUP.md H10) had
  saved the shared memory of `Configure` at `Configure_Ack` and at the
  end, and the `Configure_Ack` page, in `/home/wil/b2815/raw` on zeus.
  The layout of +0x4000 to +0x5000 was read there (F1). m1 was not
  started and the 13.7.8 kernel was not fetched again.
- R2. **The model now writes the device information** (commit
  `c52357eaa`): the two lists of F1 at +0x4000 of the shared memory,
  before `Configure_Ack`, with the names of the guest's own tree (F3).
  `ApplePMP` then sends `Init1` 0.3 s after the acknowledgement, and
  `Init2`, 0x20e and 0x208 follow (run `c1`). S37 is fixed in the model.
- R3. **The CLPC needs one more name, which only Apple's files hold**
  (S38, F4, F5). With the perf domains of the tree and one record of the
  real page's second list, B0, the CLPC starts, and vCPUs 4 to 7 get
  threads: 44 s to 77 s of CPU each at 100 s against 2 s to 3 s (runs
  `u3`, `v2`, `w0`, `z1`, `z4`, `z5`). Without B0 it fails as before.
  B0 is a constant of `AppleT8103CLPCv3`, `ApplePMGR` and
  `AppleARMPlatform`, and no whole string of the tree. By Q35 the model
  cannot hold it, so the chain stops here for a decision (Q4).

## Measured

- F1. **The layout of the device information** (zeus, the page at
  `Configure_Ack`; scripts `devinfo_layout.py`, `devinfo_rel.py`,
  `devinfo_late.py` in `/home/wil/b2815/tools`, layout only):
  - list A from +0x4000: three records of 0x2c bytes, then an empty one.
    Each is a NUL-terminated name of 3 or 4 characters in 8 bytes, then
    three entries of 12 bytes from +0x8: a NUL-terminated text of 4
    characters, a zero word, and a 16-bit number of at least 0x100;
  - list B from +0x40b0: 22 records of 0x18 bytes, then an empty one.
    Each is a NUL-terminated name of 3 to 6 characters at +0x0; two of
    them also have three ascending 16-bit numbers at +0xc, +0x10 and
    +0x14, and one of these a byte below 16 at +0x8;
  - nothing else is nonzero up to +0x5000 at `Configure_Ack`. By the end
    of the run a third list is filled at +0x43b0: four records of 0x28
    bytes, each a name and numbers, whose names are those of records 4,
    4, 5 and 6 of list B.
  - Of list B's names, 7 are names of the `Configure_Ack` page; one name
    of list A is one too. The texts of list A's entries match no name.
- F2. **Where the CLPC fails** (run `q4`, scratch, the block trigger over
  the text from `ApplePMGR` to `AppleT8103PMGR` with six loads, armed when
  the model gets `Init1`): the CLPC calls `ApplePMGR`, which calls
  `ApplePMP` (+0x9614, +0x65e4). There `ApplePMP` loops over 22 objects,
  one for each record of list B, with one short kernel call each, finds
  none, and returns (+0x68e4, +0x6668). The CLPC then takes its failure
  path (+0x1c034 to +0x1ac78) and prints its failure line. So `ApplePMP`
  looks the CLPC's request up among the records of list B: the names
  matter, and bytes of ours cannot match.
- F3. **The tree names most of them** (helios, keyed hashes: a random
  key, the hashes of the real names made on zeus, the strings of the
  boot set hashed on helios, `hm.py`, `hadt.py`, no name shown). The
  property `perf-domains` of the tree's `/arm-io/pmgr` holds six records
  of 0x1c bytes, each a name at +0xc and a 16-bit field at +0x8. The
  three records with the field set have the names of list A, in its
  order. The other three have the names of list B's records 1, 2 and 12.
  Other names of list B are whole strings of `/arm-io/pmgr`'s `clocks`,
  `power-domains`, `energy-counters` and `devices`, or of
  `/arm-io/sep`'s `role`. Records 0, 3, 4, 9 and 13 of list B are no
  whole string of the tree: 0, 3, 4 and 9 are whole strings of
  `ApplePMGR` and `AppleT8103CLPCv3`, and 13 is the end of a longer string
  of the boot set. Records 6, 7, 10 and 16 to 21 are in neither.
- F4. **Which names the CLPC needs** (scratch runs, the names taken on
  helios from the boot set by their hash, the rest ours):

  | Run | Names of the real page in the lists | CLPC | vCPUs 4 to 7 at 100 s |
  |---|---|---|---|
  | `n0` | none | fails | 2.6 s each |
  | `na`, `nb` | none (all ours, two variants) | fails | 2.4 s |
  | `u1`, `u2` | the six perf domains of the tree, list B's three first | fails | 1.5 s to 2.0 s |
  | `u3` | every name the boot set has (list A, its texts, list B but 6, 7, 10, 16 to 21) | starts | 50 s to 72 s |
  | `v1` | list A, the names of list B that the tree has | fails | 2.8 s |
  | `v2` | `v1` and list B's 0, 3, 4, 9, 13 | starts | 51 s to 74 s |
  | `v3` | list A and its texts | fails | 2.7 s |
  | `w0` | `v1` and B0 | starts | 62 s to 77 s |
  | `w3`, `w4`, `w9`, `w13` | `v1` and B3, B4, B9 or B13 | fails | 2.5 s to 3.3 s |
  | `x1` | B0 alone | fails | 1.7 s |
  | `y1`, `y2`, `y3` | B0 with list A, with list B's perf domains, or with the rest | fails | 1.9 s to 2.9 s |
  | `z1` | B0 and the six perf domains, at their places | starts | 48 s to 70 s |
  | `z4` | B0 and the six perf domains, list B in four records in another order | starts | 44 s to 69 s |
  | `z5` | as `z4`, list B padded with 18 names of ours | starts | 45 s to 70 s |

  So the CLPC needs the six perf domains of the tree, split into the two
  lists by the field at +0x8, and B0 in list B. The order and the count
  of the records do not matter, and the texts of list A's entries are
  not needed.
- F5. **B0 is no whole string of the tree.** As a part of longer strings
  (the second to fourth characters of names in `/arm-io/pmgr`'s
  `events`, a part of one in `bridge-counter-configs` and of one in
  `ap-wake-sources`) it is everywhere a fragment, so no rule of the tree
  gives it. It is a 3-character constant of `AppleT8103CLPCv3`,
  `ApplePMGR` and `AppleARMPlatform`.
- F6. **The branch's boot** (run `c1`): `Startup` at 8.55 s,
  `Configure` at 8.57 s, `Init1` 0.32 s after `Configure_Ack`, `Init2`,
  0x20e and 0x208; the CLPC's failure line at 8.91 s. On the real M1
  `Init1` follows the acknowledgement in 4 ms, then 0x20c, 0x100 and
  0x20a, which the model's AP does not send while the CLPC fails.

## The change (one commit and its tests)

- `c52357eaa` fix(hv): the PMP writes the device information from the
  tree's perf domains at `Configure`. `pmp::device_information` builds
  the 4 KiB part of F1 from the property `perf-domains` of
  `/arm-io/pmgr` (list A: the records with the field at +0x8, with
  entries of ours; list B: the others); the vmm reads the property from
  the guest's tree and gives it to the PMP; at `Configure` the model
  writes it through `dart-pmp` at the field's address plus 0x4000, then
  acknowledges. `Rtkit::dma` is the one new shared method. Tests:
  `the_device_information_puts_the_perf_domains_into_the_two_lists_of_a_real_m1`
  and `configure_writes_the_device_information_into_the_shared_memory_first`.
- `50906d57e` style(hv): clippy fixes in the test of `c52357eaa`.
- `30aab40d1` test(hv): a boot without a user's tree gives the PMP no
  device information.

## The stops (the chain rule)

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S37 | After `Configure_Ack` the AP sends no `Init1` | `ApplePMP`, the device information | 9 s | **Fixed** (`c52357eaa`, run `c1`) |
| S38 | The CLPC fails; the P cluster gets no thread | `ApplePMP`'s lookup in list B for the CLPC (F2) | 8.9 s (`c1`) | Open: needs B0 (F4, F5), Q4 |
| S35 | The CLPC fails to start | as S38 | | Open with S38 |

## The runs

Host times from the start of vmlab-hv. "Scratch" is a build of
`039a7a0b2` with the patches of MS5h (single bytes into the shared memory
at `Configure`, from an environment variable) and an arming of the trace
when the model gets `Init1`, never committed. The names of the real page
were put into such a variable on helios from the boot set, by their
hashes (F3); they were never shown, and are in no file of the repo.

| Run | Build | What it shows |
|---|---|---|
| `n0`, `na`, `nb` | scratch, three at a time | F4: no names of the real page, the CLPC fails |
| `t0`, `ta` | scratch | the CLPC's failure line 64 ms after `Configure_Ack` (`t0`), 10 ms after `Init2`'s acknowledgement (`ta`) |
| `q1`, `q2` | scratch, traced | the CLPC's path ends in `ApplePMP` +0x7474 to +0x74c8 and +0x9614 |
| `q3` | scratch, the whole text traced | the log's cap ended it before `Init2` |
| `q4` | scratch, traced from `ApplePMGR` to `AppleT8103PMGR` | F2 |
| `u1` to `z5` | scratch | F4 |
| `c1` | branch `c52357eaa` | F6 |
| `c2`, `c3`, `c4` | branch `c52357eaa`, one at a time | the rate (below) |
| `s1`, `s2`, `s3` | scratch with B0 and the six perf domains (as `z4`), one at a time | the rate with the CLPC started |

The rate, each boot alone to the agent's `exec` answer (`vmlab-exec-ok`),
host load 5.6 to 12.2 of 32 threads from other users:

| Run | CLPC | Agent hello (host s) | vCPUs 0 to 3 at 100 s | vCPUs 4 to 7 at 100 s | All eight |
|---|---|---|---|---|---|
| `c2` | fails | 240.2 | 78 s to 92 s | 2 s | 342 s |
| `c3` | fails | 223.8 | 79 s to 93 s | 2 s | 342 s |
| `c4` | fails | 233.6 | 75 s to 89 s | 2 s | 332 s |
| `s1` | starts | 222.5 | 50 s to 59 s | 28 s to 48 s | 366 s |
| `s2` | starts | 224.5 | 66 s to 75 s | 45 s to 71 s | 516 s |
| `s3` | starts | 208.4 | 70 s to 80 s | 57 s to 73 s | 558 s |

All six reach the agent, none panics. With the CLPC started the P
cluster takes about half of the work, but the agent answers only about
5 % sooner (median 222.5 s against 233.6 s): the boot to the agent is
not bound by the number of busy vCPUs. The rate is 3 of 3 for the
branch, as #2883's 20 of 20 on `next`; the card's 10 boots were not run,
because the branch changes the PMP's conversation and not the CLPC.

## Question for the operator (MS5i)

- **Q4 (S38).** The CLPC starts only when list B of the device
  information holds B0, a 3-character name that is a constant of
  `AppleT8103CLPCv3`, `ApplePMGR` and `AppleARMPlatform` and no whole
  string of the tree (F4, F5). By Q35 no commit may hold it. Options:
  - O1: the name reaches vmlab-hv at run time from the user's side, as
    the Apple SMC key does (a mode-600 pipe, never a file of the repo or
    an argv): a host setting or a file beside the restore image in
    `/home/vmlab/apple-assets`, which vmlab passes on and the PMP model
    adds to list B. A design change.
  - O2: stop here. The boot reaches the agent without the CLPC (3 of 3
    here, 20 of 20 in #2883), and the CLPC's P cluster makes it only
    about 5 % faster (the rate above).
  - O3: a model rule that picks the name out of the guest's kernel
    collection at boot. No rule is known that does not hold the name
    or a hash of it, so this is O1 in another form.
  Recommendation: O2, because the measured gain is small. O1 if the
  P cluster is wanted for later work (GPU, user programs).

State (the leader, hand-off 286): Q4 is open with the operator, sent
with the recommendation O2. This card closes at S37: the S37 fix
(`c52357eaa`, `50906d57e`, `30aab40d1`) merges, and S38 and S35 stay
open. If the operator picks O1, that is a card of its own.

## F5 step 2, and the handling of the files

- `just ci::apple-assets`: exit 0 before this run (at `039a7a0b2`, clean
  checkout, `git status --porcelain` empty); after: see the card's
  result.
- What left zeus: offsets, record sizes, counts, which bytes are zero,
  text or not, relations between fields by index, the bit lengths of the
  mailbox's fields, and keyed hashes of the names (8 hex digits, a key
  that changes each run). What left helios: labels of matched hashes,
  kernel-extension and tree-property names with offsets, counts, host
  times and CPU times. No name of the real page or of an Apple file,
  and no byte of either, is in this report or in a commit.
- The raw pages stay in `/home/wil/b2815/raw` on zeus with the layout
  scripts beside them in `tools`. On helios the composed disk, the runs,
  the scratch build, the hash files and the logs are removed at the end,
  and no VM or daemon of the card is left.

## Sources read (MS5i)

- The pages of #2815's run 6 on zeus (`pmp-cfg-atack-addr.bin`,
  `pmp-cfg-late-addr.bin`, `pmp-ack-atack.bin`, `pmp-mbox.jsonl`), for
  the layout only.
- The guest's tree of the boot set (the property `perf-domains` of
  `/arm-io/pmgr`: record size, field and name offsets), and the strings
  of the boot set by keyed hash only.
- Our model's logs and the guest trace of the runs, by offsets, names of
  kernel extensions and counts.

# MS5j: the PMP device name for the CLPC, from the user's host config (card #2915, Q4 = O1)

Card #2915, 2026-12-21/22, after the operator's answer to Q4 of MS5i (O1,
the user supplies the value) and the change of its place (overseer mail
2259): a setting of the whole host, in a block of the host config for
Apple's values, and no field in the lab file. Base: `next` at `fda4a90e7`.
Work folder on helios: `b2915`. Every boot is 8 vCPUs, 8 GiB, `com2`, no
`gpu`, on a disk composed there from the branch. By V6 and MD10 this
section holds names of kernel extensions, counts, CPU seconds and host
times, and nothing about B0 beyond MS5i.

## The result in short

- R1. **The host config has a block for Apple's values**,
  `host { apple { smc_osk, pmp_clpc_name } }`. `pmp_clpc_name` carries B0
  to the PMP model, which adds it as one more record of list B after the
  tree's perf domains. Every VM on the `macos-m1` profile on that host gets
  it, and a lab file carries nothing. vmlab ships no value: the tests use
  `ZZZ`, a placeholder of ours.
- R2. **With the name, the CLPC starts and vCPUs 4 to 7 work** on both
  disks. Of the first 9 boots with the name none shows a CLPC failure
  line; vCPUs 4 to 7 get 36 s to 75 s of CPU each at 100 s, against 1.8 s
  to 2.1 s unset. 7 of the 9 reach the agent, at a median of 202 s against
  283 s for the 3 unset boots (which vary from 202 s to 299 s).
- R3. **Two of the first six 13.5 boots with the name panic** (`a1` at
  13 s, a spinlock timeout; `a2` at 117 s, a busy timeout): see "The runs"
  and Q5. The three 13.7.8 boots reach the agent.
- R4. **The whole path works through vmlab's own CLI**: with the name only in a host config,
  `vmlab up --wait` starts the CLPC and `vmlab exec` answers (`v2`, `v4`).
  That path also stalls in some boots, set or unset, and it does so
  on the vmlab-hv of `next` as well (F1).

## The design (the choices the card asked to write down)

- D1. **The place.** `apple {}` is a child of `host {}`, as `hypervisor {}`
  is. Each field is optional, validated and without a default, and later
  values join the block. `pmp_clpc_name` is exactly 3 printable ASCII
  characters. An error names the field and the rule, never the value, and
  an issue in a host config shows no text of the file. There is no field on
  a vm or a template block, so no lab and no template can hold it.
- D2. **The SMC key moved into the block** as `smc_osk`.
  `host.apple_smc_osk` still works and gives a warning in `vmlab
  validate`, `vmlab up` and the lab daemon's log. The two places read as
  the same config, so the move does not make a running lab stale. Both at
  once are an error.
- D3. **The pass-through.** The lab daemon reads the host config at each
  launch of a macos-m1 VM and puts the name into
  `MachineDescription::apple_pmp_clpc_name`, whose `Debug` is redacted.
  `has_secrets()` is true with it, so the description goes to vmlab-hv
  through the mode-600 FIFO that the SMC key uses (`SecretHandover`),
  never a file and never an argv. `redacted()` hides it in every dump.
- D4. **Snapshots and restore.** The snapshot digest is computed on the
  redacted description, so it records only whether the name was set, and
  no device state keeps the name (`PmpState` holds only the RTKit context
  of `Startup`). A restore launches vmlab-hv with a new description, so
  the name comes from the host config again. An online snapshot taken with
  the name set does not restore while it is unset, nor the reverse; with a
  host setting this holds for every such VM on the host, and the manual
  says so. Guest RAM in an online snapshot holds what the guest holds.
- D5. **vmlab-hv.** The vmm refuses the field off the macOS boot of an
  apple machine, checks its form again, and logs one line at boot: `PMP:
  CLPC device name set; ...` or `PMP: CLPC device name unset in the host
  config; the second CPU cluster stays idle (see the manual)`.

## The runs

B0 was taken on helios only, by the facts of MS5i (F4, F5) and one short
boot of each candidate, into mode-600 files of the work folder, and was
never printed.

**The rate** (`db046c999`, the first version of the branch; what vmlab-hv
does with the name has not changed since, only the wording of its unset
line). The harness built the description itself and handed it over through
a FIFO. Host times from the start of vmlab-hv; the agent hello is the first
answer of the agent client, and its `exec` of `/bin/echo` gave exit 0 and
the expected output in every boot that reached it. Host load 11 to 17 of
32 threads. No display.

| Run | Disk | Name | CLPC failure line | Agent hello (s) | vCPUs 0 to 3 at 100 s | vCPUs 4 to 7 at 100 s | All eight |
|---|---|---|---|---|---|---|---|
| `a1` | 13.5 | set | none | panic at 13.4 s | | | |
| `a2` | 13.5 | set | none | panic at 116.8 s | 53 s to 61 s | 36 s to 52 s | 403 s |
| `a3` | 13.5 | set | none | 202.3 | 62 s to 70 s | 43 s to 66 s | 483 s |
| `a4` | 13.5 | set | none | 203.5 | 68 s to 77 s | 47 s to 70 s | 522 s |
| `a5` | 13.5 | set | none | 192.0 | 69 s to 79 s | 49 s to 71 s | 538 s |
| `a6` | 13.5 | set | none | 199.7 | 71 s to 80 s | 42 s to 68 s | 522 s |
| `b1` | 13.7.8 | set | none | 208.9 | 69 s to 78 s | 56 s to 75 s | 552 s |
| `b2` | 13.7.8 | set | none | 201.7 | 69 s to 78 s | 50 s to 71 s | 537 s |
| `b3` | 13.7.8 | set | none | 222.8 | 68 s to 78 s | 48 s to 72 s | 527 s |
| `u1` | 13.5 | unset | at 10.0 s | 283.1 | 76 s to 89 s | 2.0 s to 2.1 s | 333 s |
| `u2` | 13.5 | unset | at 9.6 s | 299.3 | 77 s to 91 s | 1.8 s to 1.9 s | 339 s |
| `u3` | 13.5 | unset | at 9.3 s | 201.6 | 76 s to 90 s | 2.0 s to 2.1 s | 337 s |

The card asked for 3 boots per disk and one unset; `a4` to `a6`, `u2` and
`u3` were added to tell the panics of `a1` and `a2` from the rate.

**Through vmlab** (vmlab and vmlab-hv of `e94ec7405`, the host config version; only
formatting and documents changed after it). `vmlab up --wait` of a lab whose VM clones a
local 13.5 template, staged in a private store from the composed disk and
its boot set, with a private host config; then `vmlab exec` and `vmlab
down`. This boot has the board's frame buffer, as every VM of vmlab has.

| Run | vmlab-hv | Name | Clone | `up --wait` | `exec` | vCPUs 0 to 3 at 100 s | vCPUs 4 to 7 at 100 s |
|---|---|---|---|---|---|---|---|
| `v1` | branch | set | fresh | not asked to wait; stopped at 100 s | | 69 s to 79 s | 44 s to 70 s |
| `v2` | branch | set | as `v1` left it | ready at 250 s | ok | 70 s to 80 s | 38 s to 70 s |
| `n1` | branch | unset | as `v2` left it | not ready in 600 s | | 75 s to 91 s | 2.4 s to 2.5 s |
| `v3` | branch | set | as `n1` left it | not ready in 600 s | | 68 s to 79 s | 44 s to 72 s |
| `n2` | branch | unset | fresh | not ready in 600 s | | 76 s to 93 s | 1.9 s to 2.0 s |
| `v4` | branch | set | fresh | ready at 203 s | ok | 70 s to 80 s | 55 s to 74 s |
| `n3` | branch | unset | fresh | ready at 242 s | ok | 75 s to 90 s | 2.2 s to 2.4 s |
| `c1` | `next` | unset | fresh | ready at 354 s | ok | 75 s to 91 s | 1.4 s to 1.5 s |
| `c2` | `next` | unset | fresh | not ready in 600 s | | 76 s to 92 s | 1.2 s to 1.3 s |
| `c3` | `next` | unset | fresh | not ready in 600 s | | 74 s to 90 s | 2.3 s |

Each boot of the branch logged the PMP's line for its setting, set or
unset. In the boots on a fresh clone (`n2`, `v4`, `n3`), whose logs start
empty, it is the only one of the two. vmlab-hv's argv did not have the name
in any boot, and in the last search no file that vmlab wrote (the logs, the
state, the runtime folder with its hidden files) had it as a quoted value.
The serial log of these boots is empty, because vmlab gives the kernel no
`serial=3`: they show the CLPC by the vCPU seconds alone, and say nothing
about panics.

- F1. **Through vmlab the 13.5 guest sometimes does not reach the agent in
  600 s**, with the name (1 of 3) and without (2 of 3) on the branch, and
  with the vmlab-hv of `next` (2 of 3, the controls `c1` to `c3`). So the
  stall is older than this branch. It was not traced: the empty console
  hides its cause. The harness boots, with `-v serial=3` and no display,
  did not stall. This is work for a card of its own.

The panics, by which words of a fixed list of ours the panic line and the
six lines after it hold (no text shown): `a1` "Spinlock", "timeout",
"owner", cpu 1 and cpu 6, at 13.4 s, about 4 s after the CLPC starts;
`a2` "busy", "timeout", "kernelmanagerd", the class of MS5c. With the
CLPC off, the host runs four busy vCPU threads; with it on, eight. A vCPU
that holds a spinlock while the host does not run it is the likely cause
of `a1`; this was not traced.

## Question for the operator (MS5j)

- **Q5.** With the name set, 2 of the first 6 boots of 13.5 panicked, and
  the setting applies to every macos-m1 VM on the host. Options:
  - O1: merge the setting as built, unset by default; measure the rate with
    the name in a card of its own (10 to 20 boots on a quieter host), and
    look at the spinlock timeout there if it repeats.
  - O2: hold the setting off until the rate is measured.
  Recommendation: O1, because a host that does not set it is as before.

## F5 step 2, and the handling of the files

- `just ci::apple-assets`: exit 0 before (clean checkout, `git status
  --porcelain` empty); after: see the card's result.
- What left helios: counts, host times, CPU seconds, names of kernel
  extensions, vmlab's own messages, and which words of our own list a
  panic line holds. At the end the composed disks, the private template
  store, the runs, the candidates and the host config of the runs are
  removed, and no VM or daemon of the card is left.

## Sources read (MS5j)

- MS5i of this report (F1 to F5).
- The boot set of the 13.5 restore image on helios, by count only.
- Our model's logs, the console by counts and fixed words, and
  `/proc/<pid>/task/*/schedstat` of our own vmlab-hv.

# MS5k: why S30 ends half of the boots with the GPU and the display (card #2916)

Card #2916, 2026-12-21 and 2026-12-22. Base: `next` at `c92564801`. Work
folder on helios: `b2916`. The disk was composed on helios from the base by
the compose test (the checker accepted it). Every boot is on a copy-on-write
copy of it, 8 vCPUs, 8 GiB, `com2` given, one boot of the card at a time,
beside other users' work. The agent client says hello from 8 s on and then
runs `/bin/echo`. A boot ends after that exec answers, 4 s after the
console's first panic line, or at the limit (420 s before the fix, 600 s
after it). Host times count from the start of vmlab-hv. The host setting of
the CLPC's name (#2915) is not set. By V6 and MD10 this section holds names,
counts and host times only. No guest clock was changed, and no setting turns
the guest's timeout off (ST5).

## The result in short

- R1. **S30 needs neither the GPU nor the display.** On the base it ends 5
  of 6 boots with neither, 6 of 6 with the display and 5 of 6 with both.
- R2. **The cause is the speed of our CPU model, against a limit of 60 s
  of the guest.** No device thread is late. vCPUs 0 to 3 are busy all the
  time from about 40 s on, and the check-in of `kernelmanagerd` and of the
  DriverKit servers comes too late by seconds. A good boot and a failed one
  of the same setting pass the same places of the console within 5 s of
  each other (n4, n5).
- R3. **Three costs of the model were needless, and are fixed** (D1 to D3):
  whole flushes of the TLBs at each change of the guarded level, a call for
  every store while an exclusive mark is set, and a call for each pointer
  authentication that is not a hint.
- R4. **After the fix S30 ends 2 of 19 boots, before it 16 of 18.** The
  agent answers in 15 of 19, before in 2 of 18.
- R5. **S30 is not gone.** What is left is a race that a busy host still
  loses. The host's load is the second factor: the 20 of 20 good boots of
  MS5e ran at a load average of 3 to 9, those of this card at 10 to 38 of
  32 threads.

## The boots

"Load" is the load average of one minute at the start and at the end.

### Before (`c92564801`)

| Run | Setting | Load | End |
|---|---|---|---|
| n1 | neither | 18.6 to 16.3 | S30 at 110.3 s |
| n2 | neither | 11.9 to 15.0 | S30 at 111.1 s |
| n3 | neither | 17.6 to 15.4 | S30 at 111.8 s |
| n4 | neither | 18.2 to 14.6 | S30 at 122.6 s |
| n5 | neither | 20.4 to 9.8 | the agent at 245.5 s |
| n6 | neither | 12.3 to 18.1 | S30 at 109.3 s |
| d1 | the display | 16.3 to 13.9 | S30 at 121.0 s |
| d2 | the display | 15.8 to 14.6 | S30 at 115.9 s |
| d3 | the display | 15.2 to 18.2 | S30 at 124.5 s |
| d4 | the display | 15.0 to 20.4 | S30 at 110.5 s |
| d5 | the display | 9.8 to 12.3 | S30 at 104.9 s |
| d6 | the display | 18.1 to 23.2 | S30 at 112.6 s |
| g1 | GPU and display | 21.8 to 25.5 | S30 at 161.2 s |
| g2 | GPU and display | 25.5 to 22.4 | S30 at 144.1 s |
| g3 | GPU and display | 14.5 to 12.8 | the agent at 307.7 s |
| g4 | GPU and display | 13.8 to 12.4 | S30 at 109.8 s |
| g5 | GPU and display | 12.5 to 11.4 | S30 at 114.2 s |
| g6 | GPU and display | 12.1 to 15.6 | S30 at 117.9 s |

### After (`9e140570f`)

| Run | Setting | Load | End |
|---|---|---|---|
| an1 | neither | 16.0 to 14.0 | the agent at 244.1 s |
| an2 | neither | 11.3 to 14.5 | the agent at 178.7 s |
| an3 | neither | 17.9 to 32.4 | S39 at 53.2 s |
| an4 | neither | 38.0 to 13.8 | the agent at 276.7 s |
| an5 | neither | 12.6 to 13.3 | the agent at 207.6 s |
| an6 | neither | 12.6 to 16.0 | the agent at 168.3 s |
| an7 | neither | 19.1 to 15.7 | the agent at 258.6 s |
| ad1 | the display | 12.0 to 11.3 | the agent at 207.8 s |
| ad2 | the display | 12.8 to 27.7 | the agent at 204.8 s |
| ad3 | the display | 32.4 to 38.0 | S30 at 121.4 s |
| ad4 | the display | 11.4 to 12.6 | the agent at 254.8 s |
| ad5 | the display | 13.3 to 12.6 | S40 at 246.5 s |
| ad6 | the display | 16.0 to 19.1 | S30 at 134.4 s |
| ag1 | GPU and display | 27.7 to 17.9 | the agent at 310.9 s |
| ag2 | GPU and display | 12.4 to 12.5 | the agent at 278.5 s |
| ag3 | GPU and display | 12.6 to 12.1 | the agent at 282.6 s |
| ag4 | GPU and display | 12.3 to 14.5 | the agent at 326.9 s |
| ag5 | GPU and display | 17.9 to 12.1 | the agent at 270.9 s |
| ag6 | GPU and display | 11.2 to 12.4 | the agent at 276.7 s |

| Setting | Agent before | Agent after | S30 before | S30 after |
|---|---|---|---|---|
| neither | 1 of 6 | 6 of 7 | 5 of 6 | 0 of 7 |
| the display | 0 of 6 | 3 of 6 | 6 of 6 | 2 of 6 |
| GPU and display | 1 of 6 | 6 of 6 | 5 of 6 | 0 of 6 |
| all | 2 of 18 | 15 of 19 | 16 of 18 | 2 of 19 |

an7 is one more boot of its setting, as an3 was ended by the host's disk.
The order was not the same in the two rows of boots: the last four GPU
boots before the fix (g3 to g6) ran between those after it, as another card
held the lock of the GPU, so they saw the same load.
n1, n2, d1 and d2 ran with a monitor of the threads that read `/proc` five
times a second, the others with one that reads it every 5 s. S30 came with
both.

## What holds the registry (step 2 of the card)

- F1. The panic line names one of two holders. In 6 of the 16 S30
  boots before the fix it is the registry root, with `kernelmanagerd` not
  checked in. In the others it is `IOHIDInterface`, alone or with
  `IOUserResources`, which is the S31 form: the DriverKit servers of the
  serial console and of the HID devices check in too late.
- F2. CPU time of the threads of vmlab-hv in n1 up to the panic (110 s):
  vCPUs 0 to 3 have 94, 85, 82 and 78 s, vCPUs 4 to 7 2.8 s each (S35, S38),
  the thread of the machine's events 1.5 s, that of the disk 1.1 s. The
  wait for a host CPU is 0.3 s or less for each thread. So no vCPU and no
  device thread waits for its turn.
- F3. Where the vCPUs spend it (our own sampler at 997 Hz of CPU time, n2,
  25 s to 60 s): compiled code 20 % to 23 %, the thunk and the store path
  behind it about 40 %.

## The causes, counted

- C1. **The guarded level.** The kernel's page table code sits behind GXF
  (P4 of the design). vCPUs 0 to 3 enter it 250,000 to 480,000 times each
  up to the panic, and each entry and each exit changed the state that the
  permissions of SPRR read, which flushed the TLB, the fast TLB and the
  jump cache: about 3 million whole flushes a boot. MR5 named this risk and
  left the count to the card that passes `machine_lockdown`. In a boot
  after D1 and D2 the inlined accesses miss the fast TLB 215 million times
  against 1,350 million (c1, k1).
- C2. **The exclusive mark.** 530 of 550 million stores that left compiled
  code did so only because the CPU held an exclusive mark (k1). An
  exclusive load that no exclusive store follows leaves the mark set until
  the next exception return, and the thunk took the write table away while
  it was set. That rule is older than card S3: a straight store moves no
  stamp of the memory, so there is nothing to carry over it.
- C3. **Pointer authentication.** Only the hint forms were inline (card
  1528). macOS signs and checks with the register forms, the branches, the
  returns and the loads, with the data keys, and strips with `XPACD`. With
  the instruction keys inline 300 million calls of the helper were left in
  107 s (c1): 148 million checks with a data key, 110 million strips, 33
  million signatures with a data key and 11 million `PACGA`.

## The changes (a commit and tests each)

- D1. `44beac57a`: the MMU holds a TLB and a fast TLB for each guarded
  state and changes between them. The jump cache has the state in its tag.
  Every invalidation reaches both. Tests
  `each_guarded_state_keeps_its_entries_across_the_way_there_and_back` and
  `an_invalidation_reaches_the_entries_of_both_guarded_states`. The image
  test of SPRR now asks for no flush at a change of the level.
- D2. `a992dd8c6`: a plain store with a mark set takes the straight path
  and the write table as any other. A store that finds its page watched
  moves the stamps and carries the mark. Tests
  `a_store_under_an_exclusive_mark_hits_the_write_table_and_keeps_the_mark`
  and `an_inlined_store_to_the_marked_word_fails_the_exclusive_store_when_it_changes_the_value`.
- D3. `9e140570f`: every form of pointer authentication but `PACGA` is
  inline on `apple-m1`, with copies of the data keys and of the strip
  fields in register slots. Tests: 900 random rounds over 28 forms against
  the helper, in the interpreter, the JIT and the check of the JIT, and the
  branches, the returns and the loads.

## The boots between (diagnosis, neither GPU nor display)

| Run | Build | End |
|---|---|---|
| k1 | the base with counters | S30 at 111.8 s |
| m1, m2 | D1 alone | S30 at 123.8 s and 105.4 s |
| s1, s2 | D2 alone | S30 at 99.6 s and 120.1 s |
| f1 to f4 | D1 and D2 | the agent at 160.5, 218.3 and 342.3 s; f4 S30 at 117.6 s (load 22 to 33) |
| c1 | D1, D2, the instruction keys of D3, counters shared by all vCPUs | S30 at 107.2 s (load 23 to 34) |
| p1 to p3 | the same without counters | the agent at 343.8 and 223.6 s; p2 S30 at 91.8 s |
| q1 to q3 | D1 to D3 | the agent at 248.0 and 267.2 s; q2 S30 at 128.0 s (load 16 to 18) |
| t1, t2 | D1 to D3, the host's sync of the image a no-op | the agent at 194.0 and 230.4 s |
| j4a, j4b | D1 to D3 | the agent at 194.4 and 160.8 s |
| j16a | D1 to D3, a jump cache of 16,384 entries | the agent at 209.1 s |

- N1. No single change is enough: D1 alone and D2 alone end in S30 in all
  four boots.
- N2. A faster boot also starts the wait of 60 s earlier (p2 ends at
  91.8 s), so the gain in margin is smaller than the gain in speed.
- N3. The sync of the host's disk and the size of the jump cache show no
  gain, so nothing was changed there.

## The stops

| Stop | What | Boots after the fix | State |
|---|---|---|---|
| S30, S31 | the registry's busy timeout | 2 of 19 (ad3 at 121.4 s, load 32.4 to 38.0, ad6 at 134.4 s, load 16.0 to 19.1) | rarer, open under load (Q1) |
| S39 | the guest's NVMe driver panics after the host's disk stood still | an3, 53.2 s: the flush of the image waited more than 25 s for the log commit of the host's btrfs while other work wrote, and every vCPU was idle | the host, not S30 |
| S40 | a panic whose line holds the word `nvme`, with the vCPUs busy and no sync in flight | ad5, 246.5 s | open, not traced. The same class ended m4 of MS7 on an older build |

## Question for the operator (MS5k)

- **Q1.** What is left of S30 is the speed of four busy vCPUs on a shared
  host. Options:
  - O1: set the CLPC's name in the host configuration (#2915), so that
    the second cluster runs and the work has eight vCPUs. MS5i measured
    about 5 % on the time to the agent, on a quiet host. Its effect on S30
    on a busy host is not measured.
  - O2: boot macOS for a measurement only while the load average of
    helios is under about 10.
  - O3: go on with the model: the misses of the jump cache and of the fast
    TLB are the largest block left (the thunk 13 % and the lookup 8 % of
    the vCPU time in p3).
  Recommendation: O2 now, as it costs nothing, and O1 as the next
  measurement once #2915 is merged.

## F5 step 2, and the handling of the files

- `just ci::apple-assets`: exit 0 before this run (at `c92564801`, clean
  checkout, `git status --porcelain` empty); after: see the card's result.
- What left helios: names of kernel classes and of processes that the
  panic line of the kernel prints, counts, sizes, host times and load
  averages. One slip: a first summary of our own log showed a line that
  it had to leave out, in the session of the worker only. It is in no
  commit and in no card entry.
- The composed disk, the runs, the scratch builds and the logs on helios
  are removed at the end, and no VM or daemon of the card is left.

## Sources read (MS5k)

- Our model's counters and logs, `/proc` of our own process, and the
  console's panic line by a fixed list of words. No Apple binary was read.
