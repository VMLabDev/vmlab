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

## MS5c: the second cluster and the CLPC (card #2871)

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
  `ApplePMGR`, which sends `ApplePMP` a request (code 0xa in run `q4`),
  and `ApplePMP` answers it from a field of its own that reads 0. The
  CLPC fails right after the second such call. The field is never
  nonzero in any run of this card.
- **F3. The PMP's conversation stops after `Configure_Ack`.** With the
  PMP's messages logged (runs `t3`, `r5`): `Startup`, then the AP's
  `Configure`, then the model's `Configure_Ack`, and the AP sends nothing
  more: no `Init1`, `Init2` or 0x100 (T2's order). The field of
  `Configure` is a 4K page number (0x1c000 in every run), not an
  address.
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
| S35 | The CLPC fails to start; the P cluster gets no thread | `AppleT8103CLPCv3` through `ApplePMGR` to `ApplePMP` (request 0xa), on a field of `ApplePMP` that the PMP's firmware would set | 9.6 s (a1) | Open: Q1 |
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
  the page of F4 and of the scratch tables, the request code 0xa, the
  page number of `Configure`, and the register offsets and values of our
  own models.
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
