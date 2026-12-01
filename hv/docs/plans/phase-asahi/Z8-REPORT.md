---
slug: phase-asahi-z8
kind: verification
created: 2026-12-01
card: 1465
---

# Z8 of phase asahi: the ASC mailbox and the RTKit protocol

The verification report of row Z8 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 at the
commit of the branch `card-1465` that each section names.

## What the card built

- **N9, the ASC mailbox (K2).** `vmlab-hv-devices/src/apple/mailbox.rs`:
  the two queues of 128-bit messages with the ASC offsets of both sides
  (the AP sends at +0x800/+0x808 and receives at +0x830/+0x838, the IOP
  reads at +0x810/+0x818 and sends at +0x820/+0x828), the write of the
  second half queues, the read of the second half takes off, `FULL`
  (bit 16) and `EMPTY` (bit 17) in each control, and the four interrupts
  as levels in the order of the Linux node: `send-empty`,
  `send-not-empty`, `recv-empty`, `recv-not-empty`. E: Linux
  (`apple-mailbox`).
- **N10, the RTKit protocol (K3).** `vmlab-hv-devices/src/apple/rtkit.rs`:
  the coprocessor's side as a state machine. The hello with versions 11
  to 12, the endpoint map in groups of 32 with `LAST` and `MORE`, the
  start of each endpoint, the service endpoints with their buffers (the
  crash log asks with its first `CRASH`, the system log and the I/O
  report with a buffer request, the system log also with its shape), the
  IOP's `ON` once every service endpoint has its buffer, the AP's power
  state acknowledged, an entry of the system log written into the AP's
  buffer at each power-on of the AP's side, and the power transitions of
  R5: `SLEEP`, `QUIESCED` and `OFF` lose the context, `IDLE` keeps it,
  `INIT` from `IDLE` is acknowledged with `ON`, from `SLEEP` or
  `QUIESCED` it starts with the hello again, from `OFF` it is not
  answered. A stop of the CPU forgets everything. E: Linux (`rtkit.c`).
- **The ASC and the test coprocessor.** `vmlab-hv-devices/src/apple/asc.rs`:
  `CPU_CTRL` with `CPU_START`, `CPU_STATUS`, the mailbox at +0x8000, and
  one coprocessor with no function whose one application endpoint (0x20)
  echoes. The coprocessor reads A2I in the write that fills it and puts
  its answers into I2A as room allows. A snapshot keeps the CPU control,
  both queues, the conversation and what was not yet in I2A.
- **On the machine.** `vmlab-hv-vmm/src/apple.rs`: the test coprocessor's
  ASC at `0x7_1000_0000` (`map::TEST_ASC`, its mailbox at +0x8000) with
  AIC IRQs 876 to 879, vmlab-hv's own values above the virtio-mmio
  transports of Z7. It sees guest physical addresses (no DART, Z9). No
  ADT node names it. A reset stops its CPU and empties the mailbox, and
  it is a section of the snapshot (`apple/asc@710000000`).
- **The test tree and the test driver.** `scripts/asahi-linux.sh` takes the
  stage `z8`: the 16K configuration of Z5 with `linux-z8.config`
  (`APPLE_MAILBOX`, `APPLE_RTKIT`), the test driver
  `tests/asahi/vmlab-rtkit-test.c` built into `drivers/soc/apple`, and the
  J274 tree with two nodes added by `fdtput` under `/soc`: the mailbox
  (`apple,t8103-asc-mailbox`, `apple,asc-mailbox-v4`) and the test
  coprocessor (`vmlab,rtkit-test`). The driver uses only Linux's own RTKit
  library and mailbox driver. `just asahi-z8` in `hv/` builds and runs the
  proof, and `ci::hv-gate` builds the kernel into its cache
  (`hv/scripts/asahi-g1.sh`, `linuxz8.macho`) and runs it.

Marks D (no guest of this card can show them): the depth of a queue (16),
the count and pointer fields of the second half on a read (0), the sizes
of the buffers (one 4K page each) and of the system log (8 entries of
0x80 bytes), and which wake answers with a hello.

## The proofs of the row

### P3: the conversation as a script, with shutdown and restart (R5)

`cargo test -p vmlab-hv-devices --lib apple::` at `9a9c309f`: 40 passed,
0 failed. Of them, for this card:

- `rtkit::tests` (9): each step is a message of the AP in the order
  `rtkit.c` sends it, or the message the coprocessor must send next, and
  nothing may be left over. The boot; shutdown and wake (a hello, new
  buffers, the second entry of the system log); idle and wake (only the
  acknowledgement, the context kept); quiesce and wake; a stop and start
  of the CPU (what was not in the mailbox is lost, a stopped CPU answers
  nothing); `OFF` is not woken; a version outside 11 to 12 and messages
  out of turn are not answered; the IOP is not on until every service
  endpoint has its buffer; a snapshot in the middle of the boot.
- `mailbox::tests` (6): both queues on both sides, order, the 32 bits of
  the second half, a full queue, the four interrupt levels, a restore
  with a half-sent message.
- `asc::tests` (5): the CPU status, A2I filling while the CPU is stopped,
  a boot through the registers alone as `mailbox.c` polls, answers
  beyond the depth of I2A, a reset and a restore.

`cargo test -p vmlab-hv-vmm --lib apple::`: 23 passed, with
`the_test_coprocessor_answers_on_its_mailbox_with_aic_interrupts_and_writes_guest_ram`
(the four lines in the AIC's `HW_STATE`, the system log entry in guest
RAM) and the snapshot test of Z5 extended by the test coprocessor.

### Seam: the Linux RTKit driver boots the test coprocessor, named in a test tree

`linux_rtkit_boots_the_test_coprocessor_which_comes_back_from_shutdown_and_restart`
(`s1_apple.rs`), `just asahi-z8 /home/vmlab/src/stc/b1465/asahi-z8` at
`9a9c309f`, m1n1 v1.9.9 and Linux 6.18.36 with 16K pages on
`cpu_model = "apple-m1"` at 8 vCPUs: passed, the shell after 2.7 s. The
kernel log:

```
vmlab-rtkit-test 710000000.rtkit-test: RTKit: Initializing (protocol version 12)
vmlab-rtkit-test 710000000.rtkit-test: RTKit: syslog message: vmlab-hv: the test coprocessor is on (1)
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: boot: running, endpoint 0x20 echoes 0x1001
vmlab-rtkit-test 710000000.rtkit-test: RTKit: syslog message: vmlab-hv: the test coprocessor is on (2)
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: idle and wake: running, endpoint 0x20 echoes 0x1002
vmlab-rtkit-test 710000000.rtkit-test: RTKit: Initializing (protocol version 12)
vmlab-rtkit-test 710000000.rtkit-test: RTKit: syslog message: vmlab-hv: the test coprocessor is on (3)
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: shutdown and wake: running, endpoint 0x20 echoes 0x1003
vmlab-rtkit-test 710000000.rtkit-test: RTKit: Initializing (protocol version 12)
vmlab-rtkit-test 710000000.rtkit-test: RTKit: syslog message: vmlab-hv: the test coprocessor is on (4)
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: quiesce and wake: running, endpoint 0x20 echoes 0x1004
vmlab-rtkit-test 710000000.rtkit-test: RTKit: Initializing (protocol version 12)
vmlab-rtkit-test 710000000.rtkit-test: RTKit: syslog message: vmlab-hv: the test coprocessor is on (5)
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: shutdown and a restart of the CPU: running, endpoint 0x20 echoes 0x1005
vmlab-rtkit-test 710000000.rtkit-test: vmlab rtkit test: done
```

Each syslog line is Linux reading the entry that the coprocessor wrote
into the buffer Linux allocated: the service endpoints and their buffers
work. Four hellos: the boot and the three losses of context; idle keeps
it. No RTKit warning and no failed step. `/proc/interrupts` counts 47 on
`710008000.mbox-recv` (AIC 879) and 0 on `710008000.mbox-send`: the
coprocessor drains A2I at once, so Linux never waits on `send-empty`.

## Findings

- **F1. The `asahi-*` recipes fail with their default directory.** The
  default `target/asahi-zN` lies inside the root cargo workspace, and
  m1n1's Rust build stops with "current package believes it's in a
  workspace". With a directory outside the repository (as the gate's
  cache is) they run. Not changed here.
- **F2. The real mailboxes of the J274 tree probe too.** With
  `APPLE_MAILBOX` the nodes of the GPU, SMC and NVMe coprocessors bind
  (their interrupts appear in `/proc/interrupts`) without touching their
  absent registers. No client drives them until Z11 and Z12.
- **F3. A snapshot from before this card does not restore** on a machine
  of this card: it lacks the section `apple/asc@710000000`. Apple
  snapshots exist since Z5, one day before.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the 16K Linux of Z5
(the stage `z5`, without the test coprocessor in its tree) on
`apple-m1` at 8 vCPUs: release builds of `next` at `3ee527f8` (the base
of this card) and of this card at `9a9c309f`, alternating, three rounds,
helios at a load average of 6.1 to 6.8 at the start of each row. The time
is the one the Z5 test prints, from the start of the process to the shell
of the initramfs (`b1465/bench.sh` on helios).

| Build | 8 vCPUs, `apple-m1`, 16K (s) | median (s) |
|---|---|---|
| base | 6.9, 7.0, 7.0 | 7.0 |
| branch | 7.4, 7.3, 6.6 | 7.3 |

The difference is inside the spread of one build. The card adds one
device on the MMIO bus that the boot does not touch, and nothing in a loop
of the CPU. The aarch64 boot row of the bench (`bench/run.py`) did not
run, as in Z3 and Z5: its inputs are not on helios.

## Shared interfaces changed

None. The new types are in `vmlab-hv-devices::apple` (`mailbox`,
`rtkit`, `asc`), and `rtkit::Dma` is the seam through which a coprocessor
writes guest memory, for a DART wrapper of Z9.
