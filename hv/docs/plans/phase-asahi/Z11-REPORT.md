---
slug: phase-asahi-z11
kind: verification
created: 2026-12-01
card: 1480
---

# Z11 of phase asahi: SART and the ANS2 front, to a root on NVMe

The verification report of row Z11 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-02 at the
commits of the branch `card-1480` that each section names.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **N11, SART** (`vmlab-hv-devices/src/apple/sart.rs`, K4): the second
  version of the block, `iommu@27bc50000` of `t8103.dtsi`. Sixteen
  entries, of entry `n` the configuration word at `4 * n` (flags in bits
  31 to 24, size in 4K pages in bits 23 to 0) and the address in 4K pages
  at `0x40 + 4 * n`, stored as written. A range is allowed when an entry
  with flags covers it. E: Linux (`sart.c`, through `apple.c`'s buffers)
  and U-Boot (`arch/arm/mach-apple/sart.c`). D: what each flag bit means
  (any flag allows), and no boot loader entry at power-on.
- **The Apple front of N12, the ANS2** (`vmlab-hv-devices/src/apple/
  ans.rs`, K5): `nvme@27bcc0000` with its coprocessor's ASC at
  `0x2_7740_0000` and the mailbox at +0x8000 (`mbox@277408000`), the
  controller's interrupt on AIC 590 and the mailbox's on 583 to 586.
  - The coprocessor is an ASC of Z8 whose RTKit has the three service
    endpoints and no application endpoint, called "the NVMe coprocessor"
    in its system log. It writes the log only where the SART allows the
    range (F1). E: Linux and U-Boot.
  - The boot status at 0x1300 reads `0xde71ce55` while RTKit is on. E:
    both drivers poll it.
  - The NVMe core of Z10 behind it, with linear submission: a tag written
    to 0x2490c or 0x24910 runs the entry at that tag of the admin or the
    I/O queue with the opcode and the PRPs of the TCB at that tag of the
    queue's TCB array (0x28108, 0x28110), up to `NUM_TCBS` (0x28100). E:
    Linux (one array of 64 tags shared by both queues) and U-Boot (each
    queue's slots from 0).
  - The NVMMU refuses a command without its TCB or with a TCB of another
    opcode (Internal Error), and, while the chicken bit 11 of 0x24008 is
    set, a TCB with a PRP of zero (Invalid Field). D: both statuses and
    the power-on value of the bit (set); E: both drivers clear the bit.
  - A tag whose completion queue is full waits for the head doorbell. D:
    neither driver can fill a completion queue.
  - The NVMMU's invalidation (0x28118) is stored and its status (0x28120)
    reads 0. E: Linux and U-Boot write and read them after each
    completion. D: the model keeps no copy of a TCB to invalidate.
  - CC.EN before RTKit is on is dropped; a stop of the coprocessor's CPU
    disables the controller. D.
  - Identify controller: Apple's PCI vendor 0x106b, the model `vmlab-hv
    ANS2` (vmlab-hv's own), the disk's id as the serial number, and OAES
    0 (F3). The NVMe core gained `with_identity` and
    `without_event_notices`; the controller of Z10 is unchanged.
- **RTKit as U-Boot holds it** (`rtkit.rs`): U-Boot asks for the IOP's
  `ON` before the hello and starts no system log. A wake while the
  conversation starts is now answered by the `ON` at its end, and the IOP
  turns on once the crash log and the I/O report are started and every
  started service endpoint has its buffer (F2). Linux's conversation of
  Z8 is unchanged.
- **`DiskBus::AppleNvme`** (`vmlab-hv-proto`, wire name `apple_nvme`): the
  one disk of an Apple machine that is the ANS2's namespace, with no
  `pci`, `port` or `cdrom`, its `id` the serial number. Without it the
  ANS2 and the SART are absent, as before. It takes no virtio-mmio slot.
  q35, pc and virt refuse it.
- **On the machine** (`vmlab-hv-vmm/src/apple.rs`): the SART, the ASC
  block and the NVMe block at the addresses of `t8103.dtsi`, found by
  Linux and U-Boot through the tree of the J274. m1n1 touches the ANS2
  only from its proxy, so the ADT has no node for it (D7). Sections
  `apple/sart` and `apple/ans` in the snapshot, the disk in the disk
  registry, and a reset of the machine to power-on.
- **P7 for the row.** `tests/asahi/linux-z11.config` (`APPLE_MAILBOX`,
  `APPLE_RTKIT`, `APPLE_SART`, `NVME_APPLE`, `EFI_PARTITION`, `EXT4_FS`)
  over the configurations of Z5; the stage `z11` of `asahi-linux.sh`
  makes `root.img`, a GPT label made by `sfdisk` on a file with one
  partition from LBA 2048 that holds an ext4 file system with busybox and
  `init-z11`, and boots with `root=/dev/nvme0n1p1`. `just asahi-z11` in
  `hv/` builds the inputs and runs both seams; `asahi-g1.sh` builds them
  for `ci::hv-gate`, which hands them to the seams as
  `VMLAB_HV_TEST_APPLE_Z11_LINUX` and `VMLAB_HV_TEST_APPLE_Z11_ROOT`.

## The proofs of the row

### P3

On helios (the device tests and the machine tests are in `just
ci::check`; the counts are of the commit of its last run, below):

- `cargo test -p vmlab-hv-devices --lib apple::`: 76 passed. For this
  card `sart::tests` (3: the words as both drivers write them and the
  ranges they allow; an entry without flags; a snapshot and a reset),
  `ans::tests` (8: Linux's boot of the coprocessor and its shutdown;
  U-Boot's boot without a system log; no system log outside the SART;
  CC.EN before the boot dropped; identify, a 12 KiB write over a PRP list
  at tag 2 and its read at tag 63, a flush with PRPs of zero; the NVMMU's
  refusals and linear queues off; a tag held by a full completion queue,
  across a snapshot; a snapshot restored on a new ANS2, a stop of the CPU
  and a reset) and `rtkit::tests` (2 new: U-Boot's conversation, and a
  label in the system log).
- `cargo test -p vmlab-hv-vmm --lib apple::`: 35 passed, with
  `one_apple_nvme_disk_is_the_ans2_and_takes_no_virtio_slot` and
  `the_ans2_boots_on_its_mailbox_behind_the_aic_and_comes_back_from_its_sections`.
- `cargo test -p vmlab-hv-devices --lib nvme::`: 6 passed, the oracle of
  Z10 against QEMU among them.

### The seams

`just asahi-z11`'s two tests (`seam.sh nvme` in `b1480` on helios, the
same inputs and command) at `3c01a06b`: m1n1 v1.9.9, the 16K Linux
6.18.36 of the stage z11 and U-Boot 2025.10 on `cpu_model = "apple-m1"`
at EL2, 2 vCPUs. Exit 0, 2 passed.

**U-Boot lists the disk.** `nvme_apple` starts the coprocessor, boots
RTKit through the SART and enables the controller; `nvme scan; nvme info;
part list nvme 0; ls nvme 0:1 /etc`:

```
Device 0: Vendor: Apple Rev: 1.0      Prod: vmlab-ans
            Type: Hard Disk
            Capacity: 66.0 MB = 0.0 GB (135168 x 512)

Partition Map for nvme device 0  --   Partition Type: EFI

Part	Start LBA	End LBA		Name
  1	0x00000800	0x000207ff	"asahi-z11"
            ./
            ../
       33   asahi-z11
```

**Linux mounts its root.** The shell of the root after 2.5 s:

```
nvme-apple 27bcc0000.nvme: RTKit: Initializing (protocol version 12)
nvme-apple 27bcc0000.nvme: RTKit: syslog message: vmlab-hv: the NVMe coprocessor is on (1)
 nvme0n1: p1
EXT4-fs (nvme0n1p1): mounted filesystem 287299e2-... r/w with ordered data mode.
VFS: Mounted root (ext4 filesystem) on device 259:1.
asahi z11: / is /dev/root ext4 rw
```

`/sys/class/nvme/nvme0/model` is `vmlab-hv ANS2`, the serial `vmlab-ans`.

**A snapshot under load restores.** The ANS2's disk is a qcow2 marked
`vmstate`. With a loop that renames a counter and writes 256 KiB with
`conv=fsync` to the disk in the background, a `snapshot_save`, a marker
`after` written and synced, a `snapshot_load`: the marker reads `before`,
the counter moves on (`the loop runs on`), and the checksum of the file
below holds.

**A checksum survives a reboot.** 4 MiB of `/dev/urandom` written to
`/z11.bin` and synced: `17c07285...16984bb`. The same after the load,
and after `reboot -f`, which runs `apple_nvme_shutdown` (RTKit to sleep,
the CPU stopped), resets the machine through the watchdog and boots
m1n1 and Linux again ("the NVMe coprocessor is on (2)"; ext4 replays its
journal, as `reboot -f` does not unmount). `/proc/interrupts` counts 1440
on `nvme-apple`. The kernel log has no Oops and no line of `nvme`,
`RTKit` or `sart` with an error, and the log of vmlab-hv no undefined
register, no DMA outside the SART and no refused tag.

### The seams of the stages before

On this branch: Z5's U-Boot prompt (`m1n1_starts_u_boot`, 1 passed), the
16 tests of `s1_apple` that need no inputs (16 passed), and Z8's seam for
the RTKit change of F2 (`linux_rtkit_boots_the_test_coprocessor...` with
the kernel of the stage z8, 1 passed: the hello four times, "the test
coprocessor is on" (1) to (5), as in Z8's report). The nine scripts of
`rtkit::tests` from Z8 pass unchanged.

## Findings

- **F1. SART guards the coprocessor's own DMA, not the I/O.** K4 says
  "the NVMe model refuses DMA outside it". Linux's `apple.c` allows only
  the buffers of RTKit's service endpoints through the SART, and says
  that the DMA of commands goes through the NVMMU (the TCBs), only
  Apple's vendor commands through the SART. A model that refused the
  PRPs outside the SART would fail every read of Linux. So the model
  checks the coprocessor's system log writes against the SART and the
  commands against their TCBs.
- **F2. U-Boot's RTKit differs from Linux's in two places.** It asks for
  the IOP's `ON` before the hello, and it starts no system log endpoint.
  Z8's coprocessor answered the early `ON` at once (out of turn for
  U-Boot, which waits for the map) and waited for the system log's buffer
  before `ON`. Both are changed (`rtkit.rs`, mark D: no open text says
  what a real firmware requires).
- **F3. OAES must be 0 on the ANS2.** With the identity of Z10 (OAES
  0x100) Linux's core queues `nvme_async_event_work`, which calls the
  transport's `submit_async_event`; `apple.c` has none, and the kernel
  took an Oops at pc 0 in the first run. `apple.c`'s header says the
  controller has no asynchronous events.
- **F4. U-Boot's serial console stalls on a burst of 16 bytes.**
  `serial_s5p`'s `getc` waits on the count field of UFSTAT only; the
  S5L's 16-byte FIFO, full, reads count 0 with the full bit (bit 8), as
  the model of Z1 presents it. U-Boot then reads nothing more. A host
  that types fast enough fills it; the seam types in pieces of 8 bytes.
  Not changed here (the UART of Z1, a U-Boot driver).
- **F5. The coprocessor's system log counts across a reset.** "is on
  (2)" after the reboot: the counter of Z8 survives a stop of the CPU,
  and so a reset of the machine. No guest reads it.

## Speed (the bench pin of #1205)

Release builds of `next` at `bbc6b227` (the base)
and of this card, alternating, `taskset -c 14-15,30-31`, the time from
the start of vmlab-hv to U-Boot's autoboot line on `apple-m1` at 1 vCPU
with no disk (`b1480/bench.sh`, `time.py`).

| Build | 1 vCPU, `apple-m1`, to U-Boot's autoboot line (s) | median (s) |
|---|---|---|
| base | 0.38, 0.38, 0.45 | 0.38 |
| branch | 0.36, 0.47, 0.40 | 0.40 |

helios ran at a load average of 20 to 24 (other cards' jobs). The two
rows overlap.

The card adds devices on the MMIO bus that this boot does not touch, and
nothing in a loop of the CPU. The aarch64 boot row of the bench
(`bench/run.py`) did not run, as in Z3 to Z13: its inputs are not on
helios.

## Shared interfaces changed

- `vmlab-hv-proto`: `DiskBus::AppleNvme` (`apple_nvme`). The exhaustive
  matches in `builder.rs` and `virt.rs` refuse it.
- `vmlab-hv-devices::nvme::Nvme`: `with_identity`,
  `without_event_notices`, and crate-private linear submission
  (`linear_submit`, `set_linear`) for the front. A controller built as
  before behaves as before.
- `vmlab-hv-devices::apple::asc::Asc::new` and `running`, and
  `rtkit::Rtkit::labelled`; `rtkit::REQUIRED`.

## Open

- ANS2 without linear queues (the T8015's ring submission) is not built.
- Apple's vendor commands (admin opcode 0xd8), whose buffers the SART
  allows: no open guest sends one.
- Resolved in #1584. The Asahi NVMe driver asserts reset while it
  reinitializes RTKit, then releases reset before starting the CPU. The
  T8103 PMGR asserts it with bit 31 of `ps_ans2` at offset `0x3f0`.
  That assertion now synchronously resets the ANS2 and its SART. The
  Apple machine device test arms NVMe admin queues and leaves a mailbox
  reply pending, then checks that a PMGR reset clears the queues, mailbox
  and SART and that the ASC can send a fresh RTKit hello. This test
  (`the_ans2_boots_on_its_mailbox_behind_the_aic_and_comes_back_from_its_sections`)
  exited 0 on helios (1 passed).
  On helios at `eef3dc0ad`, the release `s1_apple` test
  `linux_mounts_its_root_from_the_nvme_disk_of_the_ans2_which_keeps_a_checksum_and_a_snapshot`
  exited 0 (1 passed). The pinned Z11 guest mounted ext4 from
  `nvme0n1p1` on both boots, preserved its checksum and resumed writes
  after restoring the snapshot. The test drains the console socket so
  the UART can continue delivering output to the serial log.

## Sources read

- W4, Linux 6.18.36: `drivers/nvme/host/apple.c`, `drivers/soc/apple/
  sart.c`, `rtkit.c`, `drivers/pmdomain/apple/pmgr-pwrstate.c` (the reset
  bits), `drivers/nvme/host/core.c` (when it submits an asynchronous
  event request), the Kconfig of `drivers/nvme/host`, `drivers/soc/apple`
  and `block/partitions`, and `arch/arm64/boot/dts/apple/t8103.dtsi`,
  `t8103-pmgr.dtsi`. Read for facts, nothing copied.
- W6, U-Boot 2025.10: `drivers/nvme/nvme_apple.c`, `nvme.c`, `nvme.h`,
  `arch/arm/mach-apple/rtkit.c`, `sart.c`, `board.c`,
  `drivers/mailbox/apple-mbox.c`, `drivers/serial/serial_s5p.c`,
  `configs/apple_m1_defconfig`, `boot/Kconfig`. Read for facts, nothing
  copied.
- W2, m1n1 v1.9.9 (MIT): `src/nvme.c`, `src/main.c`, `src/kboot.c`
  (that it touches the ANS2 only from its proxy and disables no NVMe node).
- No Apple file, no Apple device tree, no macOS boot chain (D1, D2, O32).

## Guest call traces (#1588)

The first Z11 run of #1584 at `4c11f6ce75` reported two `Call trace`
headers while CI was running. Z11's assertion already rejected those
headers, but its failure output listed only the matching lines. The
available worklog and gate log do not carry the corresponding stacks.
The supplied `next` at `fd44cdde5` did not yet include #1584, so the
investigation also rebuilt the original merge and ran its Z11 test on
helios. Four of six replays passed. The other two stopped earlier at
the write loop's one-second progress sample after snapshot restore.
None printed a call trace, so the original stacks could not be
attributed to ANS2 reset or PMGR.

Fedora Asahi's USB test captured a distinct warning and call trace on
`7.3.4-401.asahi.fc44.aarch64+16k`. The test plugged in the LAN7800
as soon as its network interface disappeared. The old xHCI host was
still up, so enumeration began before the DWC3 driver's USB role
change removed that host. A read of LAN7800's MII access register
(`MII_ACC`, `0x120`) over USB returned `-ENODEV` during PHY probe.
The old adapter's shutdown also received `-ENODEV` on reads of
`MII_ACC`, `MAC_CR` (`0x100`), and `FCT_TX_CTL` (`0x0c4`).
The failed probe in `lan78xx_phy_init` called
`phylink_disconnect_phy` without RTNL, triggering its assertion in
`drivers/net/phy/phylink.c:2362`. The acceptance test waits for the
first DWC3's xHCI platform device to disappear before replugging.

The overlapping Fedora runs also logged an xHCI Stop Endpoint timeout
and command completion mismatches. After the host timed out a Stop
Endpoint command, a LAN7800 `MII_ACC` read returned `-ETIMEDOUT`.
`phy_check_link_status` passed that error to the generic PHY state
machine, which emitted a warning at `drivers/net/phy/phy.c:1352`.
The guest log identifies the timed-out command and the failed USB
register read. It gives no cause for the missed completion.

The watchdog also reported soft lockups in `apple_nvme_queue_rq`
and in an expedited RCU grace period waiting in
`__smp_call_function_single`. The NVMe submission path writes the
ANS2 I/O doorbell at offset `0x24910` with local interrupts disabled.
The model serviced that write synchronously, including backing
disk I/O. During an isolated rerun, host thread samples placed
vCPU 3 in Btrfs log commit waits for 27.4 consecutive seconds while
other vCPUs waited on futexes. Fedora printed a soft lockup on CPU 3
in the NVMe path. The RCU stack shows a cross-CPU call wait with no
device access in the captured frames.

The ANS2 posts submission doorbells and TCB invalidations to a worker.
Completion doorbells update the queue head and recompute the interrupt
line immediately. The worker resumes submissions that were waiting for
room in a completion queue. A device test blocks backing I/O, acknowledges
both completion queues and checks the line drops before I/O resumes.
Reading the fixed-zero TCB status does not wait for a disk operation.
Other register accesses and snapshot capture drain the posted writes,
and a coprocessor reset invalidates any writes still queued for the
old controller state. A device test holds the backing disk lock while
posting a read and checking TCB status, then verifies completion and
the DMA data after releasing the disk.

Fedora's `dracut-pre-udev` also prints a userspace warning that vendor
firmware is missing from the EFI partition. The fixture deliberately
omits Apple firmware. This message has no kernel stack or register
access.

The shared serial check runs after VM exit in the Z tests and in the
Fedora Asahi acceptance test. It rejects Linux's `Call trace:` header,
including timestamped and colorized serial output, and prints the
complete guest transcript on failure. The allow list is empty.

On helios at `3522998c2`, the Fedora acceptance suite passed all four
tests, including USB replug, snapshot restore, reboot and power-off.
Host samples caught Btrfs log commit waits on the ANS2 worker only.
The Z suite passed all 21 tests with every guest input, including Z7
and Z9. The 22 serial transcripts had no `Call trace`, `WARNING:`,
`BUG:` or `Oops` markers. The blocked-disk device test passed.

#1584 has since merged as `bd9249e2e5`. With that merge and the
completion acknowledgement fix in the branch, the focused Z11 U-Boot
test passed. The Linux test completed snapshot restore and reboot but
logged one NVMe completion-polled timeout while the merge gate was
running concurrently. The same Linux test passed in isolation. The
cause of that timeout remains open. The two original headers remain
unattributed because their stacks are missing from the retained logs
and the replays did not reproduce them.

## Restore progress and NVMe timeout under load (#1593)

The restore check samples a cumulative byte count that the guest updates
after each successful, flushed 256 KiB write. It waits for the count to
increase and fails if the writer exits before it observes an increase.
The former one-second sample could fail while a write was still in flight.

On helios, with four CPU burners and two concurrent file writers calling
`fsync`, consecutive samples over an 8.88-second interval placed the
ANS2 worker in Btrfs's `wait_log_commit`. Linux 6.18.36 reads CSTS in
`apple_nvme_timeout` before it polls the completion queue. In this model
the register read drains posted writes, so a completion that arrives
while the timeout handler waits on the worker can produce the same
message as a missed interrupt.

Eight loaded Linux runs with the revised restore check and the old
flush path passed at `ee1835891`. Their elapsed times ranged from 20.39
to 157.51 seconds. None of them reproduced the timeout.

**The completion is late, not lost.** A diagnostic build held one fsync
of the ANS2 worker for 35 seconds through an `LD_PRELOAD` shim
(`b1593/delay-sync.so` on helios). The run logged exactly the message
of the original failure, `I/O 30(aq:0) timeout: completion polled`.
`aq:0` is the I/O queue, whose timeout in Linux is `NVME_IO_TIMEOUT`,
30 seconds. The handler's CSTS read waited for the worker, the worker
posted the completion and raised INTx when the fsync returned, and the
handler's poll then found the entry. No completion or interrupt was
dropped. The source of the delay is the host: an NVMe Flush ends in
host fsyncs, and on a loaded Btrfs a single fsync waited 8.88 seconds in
`wait_log_commit`. The fix is to issue fewer host syncs per Flush.

**Fewer syncs per Flush, with the same durability.** Before, a qcow2
Flush synced the image file up to three times: after the refcounts,
after the mappings, and once more in `flush`. Now:

- qcow2, with or without a backing file: `flush_metadata` always syncs
  after the refblocks and the refcount table are written. That sync
  covers every guest data write before the Flush, the dirty marker, and
  the refcounts. It then writes the L1, the dirty L2s and the header,
  and syncs again when it wrote any of them. Nothing is written after
  the last sync, so a Flush completes only after every write before it
  is durable. The third sync in `flush` covered nothing new and is gone.
  A backing file is opened read-only and is never written.
- raw: unchanged, `flush` calls `sync_all`.

`qcow2::tests::flush_returns_only_after_every_write_is_synced` counts
writes to the image file since its last sync and asserts the count is
zero after each Flush: after a write that maps a new cluster, after an
overwrite that changes no mapping (only the first sync covers it), after
a Flush with nothing written, and the same three over a backing file.
With the first sync removed, the test fails on the overwrite. A device
test,
`flush_posts_its_completion_and_interrupt_after_backing_io_returns`,
holds a backing flush and observes an empty completion slot and low
INTx, then releases it and observes the completion, the asserted INTx,
and the line lowered when the entry is acknowledged.

**Twenty loaded runs pass.** On helios at `d647e7457`, the Z11 Linux
test (`cargo test --release -p vmlab-hv-tests --test s1_apple --
linux_mounts_its_root_from_the_nvme`) ran 20 times in a row beside four
CPU burners and two writers of 64 MiB files with `conv=fsync` on the
same Btrfs, with the host load average between 20 and 41. 20 of 20
passed, each in 25.14 to 127.36 seconds. No log has an NVMe timeout or
a `Call trace`, and every run printed `the loop runs on` after the
restore. The script and the logs are in `b1593/trials` on helios.
