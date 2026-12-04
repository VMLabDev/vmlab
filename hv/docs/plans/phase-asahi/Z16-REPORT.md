---
slug: phase-asahi-z16
kind: verification
created: 2026-12-02
card: 1511
---

# Z16 of phase asahi: Fedora Asahi Remix to agent ready on the emulated M1 Mac mini

The verification report of row Z16 of `DESIGN.md` (stage G2, U7). The codes
are those of the design. Every number is *measured* on helios on 2026-12-02
at the commits of the branch `card-1511`, unless it says otherwise.

## The bar, and how far it holds

The bar (operator M1Q1): an unmodified Fedora Asahi Remix image boots
through m1n1, U-Boot and GRUB to agent ready, headless, on the emulated M1
Mac mini.

It holds on the path of U7, with one stage of the image replaced:

- **What runs of the image, unchanged:** the package's ESP contents (shim
  and GRUB in `EFI/`), `boot.img` (GRUB's configuration, the kernel
  `7.3.4-401.asahi.fc44.aarch64+16k` and its initramfs) and `root.img` (the
  btrfs root, systemd and every unit of the image). U-Boot starts the ESP's
  `EFI/BOOT/BOOTAA64.EFI`, shim starts GRUB, GRUB boots the image's own
  menu entry, and the image's first boot grows its root and starts its own
  `initial-setup`.
- **What is added:** the vmlab agent and its unit in the root, and the
  device timeout drop-in of the bootstrap, as the bootstrap's
  `install.sh --root` installs them (a copy of `root.img` is written; the
  package's file is not). Without an agent there is no agent ready to
  reach, so every vmlab template adds it the same way.
- **What is replaced:** the image's two m1n1 stages. On a Mac the
  installer puts m1n1 stage 1 into an APFS stub and that chainloads
  `esp/m1n1/boot.bin`, the package's stage 2: m1n1 v2.0.1 with Fedora's
  device trees and U-Boot. Here the machine boots P7's Mach-O instead:
  m1n1 v1.9.9 with the upstream Linux 7.3.7 tree of the J274 (the stage
  z12 of `asahi-linux.sh`) and U-Boot 2025.10 as its payloads, and the two
  variables `chosen.asahi,efi-system-partition` and
  `chosen.vmlab,agent-uart`. `esp/m1n1/boot.bin` is on the ESP and is not
  run (F5).

So the bar holds with Fedora's stage 2 skipped. From U-Boot's EFI start of
the ESP onward the boot is the image's own; m1n1, the device tree and
U-Boot are P7's builds, not the package's.

## Sources read

- W2, m1n1 v1.9.9 and v2.0.1 (MIT): `src/chainload.c` (the chainloader of
  stage 1 and the `SEPFW` range of `/chosen/memory-map` it copies),
  `src/nvme.c`, `src/sart.c`, `src/asc.c`, `src/rtkit.c` (m1n1's own NVMe
  driver: the ADT's `ans` and `sart-ans`, the TCB it writes),
  `src/kboot.c` (`dt_set_display`, `dt_set_sep`), `src/kboot_atc.c` (the
  `atc-phy` compatible).
- The Fedora Asahi Remix installer data (`installer_data.json`): the
  package's partitions, the ESP's volume id, `expand`.
- Linux 7.3.7 `arch/arm64/boot/dts/apple/t8103.dtsi`: the children of
  `smc@23e400000`.
- Read for facts, nothing copied. No Apple file and no Apple device tree
  in the boot, the repo or CI, and no macOS boot chain (D1, O32).

## What the card built

- **The ANS2 for m1n1's NVMe driver** (`vmlab-hv-devices/src/apple/ans.rs`,
  `nvme/mod.rs`): the namespace in blocks of 4096 bytes, the M1's own
  (`Nvme::with_4k_blocks`); the NVMMU takes a TCB whatever its opcode,
  because m1n1 writes 0 there (F2); the chicken bit 11 of 0x24008 is clear
  at power-on, because m1n1 sends commands with a PRP of zero and never
  clears it (F3).
- **The ADT** (`vmlab-hv-vmm/src/apple.rs`): `/arm-io/ans` and
  `/arm-io/sart-ans` when the machine has the ANS2's disk;
  `/chosen/memory-map` with a `SEPFW` range of 16 KiB of zeros
  (`map::SEPFW`); the `atc-phy` nodes carry `compatible = "atc-phy,t8103"`;
  an empty leaf `/vmlab` ends the tree, because `/chosen` now has a child
  (U1's rule of card Z1).
- **The disk** (`hv/scripts/asahi-fedora.sh`): the package
  `fedora-44-minimal-202612011600.zip`, pinned by sha256, written as the
  installer writes it, less Apple's steps: a GPT in blocks of 4096 bytes,
  the ESP a FAT32 of 500 MiB with the installer's volume id and the
  package's `esp/`, `boot.img` and the root as they are, the root
  partition 1 GiB larger than its image (`expand`). With an agent, the
  root gets it through guestfish, labelled for the image's SELinux policy
  (F6). The stage z11 root of `asahi-linux.sh` moves to the same 4096-byte
  label.
- **The Mach-O**: m1n1 v1.9.9, the z12 tree and U-Boot 2025.10 (P7), and
  the variables above.
- **The proof**: `vmlab-hv-tests/tests/s1_apple_acceptance.rs` at the
  seam S1 and `just asahi-z16` in `hv/`, which builds the disk with the
  linux-aarch64 agent and sets `VMLAB_HV_TEST_APPLE_FEDORA`. `ci::hv-gate`
  does not build the disk or run the test (below, "The gate").

## The proof of the row

### The acceptance at the seam S1

`cargo test --release -p vmlab-hv-tests --test s1_apple_acceptance --
--nocapture --test-threads 1` in `hv/` on helios, from the checkout of
commit `b674654f`, with `VMLAB_HV_TEST_APPLE_FEDORA` the directory of
`asahi-fedora.sh` (the package above, the Mach-O of m1n1 v1.9.9, the z12
tree and U-Boot 2025.10, and the linux-aarch64 agent of commit `b3d717c0`)
and the release `vmlab-hv` of the same commit. Exit 0, `3 passed; 0
failed`, the test 219.5 s, at a host load average of 11 to 18 (other
cards' jobs ran). Its output, the items in the order they ran:

```
Z16: agent ready at 93.2 s (linux agent=b3d717c03)
Z16: Fedora Asahi Remix release 44 (Forty Four), 7.3.4-401.asahi.fc44.aarch64+16k
RO7 1: the kernel log from its first line in dmesg and on the serial console
RO7 10, P6: 8 CPUs, each with the feature line of apple-m1
RO7 2: the root /dev/nvme0n1p3[/root] grew: 5474615296; size 5.10GiB; [   55.205070] BTRFS info (device nvme0n1p3): resize device /dev/nvme0n1p3 (devid 1) from 4400873472 to 5474615296
P6: no probe error of a T1 device
P6: the AIC's IRQs ( AIC ): 4143 then 4302
P6: the IPIs (Rescheduling): 2575 then 2796
P6: the timer's FIQ (arch_timer): 311254 then 327504
RO7 3: the serial console shows Some("initial-setup")
RO7 8: saved during the copy in 3.2 s
RO7 8: loaded in 8.1 s
RO7 8: the copy ended with the right sum after the save and after the load
RO7 7, P6: the reboot came back to the agent at 212.7 s, and the file kept its sum
RO7 7: the power-off ended the machine at 219.3 s
```

Before the agent the test asserts that the serial log went through
`m1n1 v1.9.9`, `U-Boot 2025.10`, `GRUB` and `Booting Linux on physical
CPU`: the path of the bar. The machine is headless: no display client is
attached, and the agent is on the second serial port.

The runs of this card, all on the same disk:

| Run | Commit | Agent ready | Result |
|---|---|---|---|
| 1 (the earlier session) | `b256cfdc` | 67.1 s | P6 refused `macsmc-low-gpio` (F8) |
| 2 | `9b5bb0fe` | 90.1 s | the exec of `nproc` never answered (F9); the test was stopped by hand |
| 3 | `9b5bb0fe` | 87.5 s | P6 looked for a row `Timer`; Linux names the FIQ `arch_timer` |
| 4 | `b674654f` | 93.2 s | exit 0, every item |
| 5 | `0f22838e` | 75.1 s | every item to RO7 8; the reboot never completed (F10), stopped by hand |
| 6 | `0f22838e` | 84.8 s | under gdb; the exec of `dmesg` after RO7 2 never answered (F9), stopped by hand |
| 7 | `0f22838e` | 71.1 s | every item to RO7 8; the reboot never completed (F10), stopped by hand |
| 8 | `0f22838e` | 73.4 s | under gdb; every item, the reboot back to the agent at 218.6 s; the power-off ended the machine, and the exit status 1 is gdb's own, not the machine's |

Runs 5 to 8 are on the disk rebuilt by `asahi-fedora.sh` of `0f22838e`
(the quoted guestfish paths); RO7 2 and 3 are asserted from run 5 on. Of
the eight runs, the boot reached agent ready every time, and run 4 is the
one clean pass of every item at a recorded exit 0.

### P6 in full

- The guest: P6's items above, each a value read in the guest through the
  agent: the eight CPUs and their feature line (the public M1 line less
  C8), the root on the ANS2's disk, the kernel log without a probe error of
  a T1 device (the AIC, both serial ports, the power manager, the
  watchdog, the ANS2 and its SART, the SMC, SPMI, the timer) less F8, the
  three binding lines of `PROBED`, the counts of the AIC's IRQs, the IPIs
  and the timer's FIQ moving under load, a 256 MiB copy with its sum across
  an online snapshot's save and load and across a reboot.
- `ci::hv-gate`: see "The gate" below. Since card #1519 the gate runs this
  test.

### The checklist of `raspi:RO7`, less its line 6

| Line | What the machine shows | Result |
|---|---|---|
| 1 | the serial console and `dmesg` start at `Booting Linux on physical CPU 0x0000000000` | holds |
| 2 | the root mounts from the NVMe disk (`/dev/nvme0n1p3`), and the first boot grows btrfs from 4400873472 to 5474615296 bytes, the whole partition (asserted from the kernel's `resize device` line and the partition's size) | holds (NVMe in place of the SD card) |
| 3 | the serial console shows the prompt of the image's `initial-setup` text menu ("Please make a selection from the above"), which asks for a user before any login exists; the test waits for it or for `login:` | holds on the serial console as the image designs it; the framebuffer is not checked (headless bar) |
| 4 | no network: a distribution kernel reaches USB through the type C PHY's blocks, which the machine lacks (`phy-apple-atc ... -2`, Z14 F3) | does not hold, by the design's scope; holds since card #1529 (`Z14-F3-REPORT.md`) |
| 5 | the framebuffer and keyboard are the seam of Z17, not of a headless boot | not checked |
| 7 | `reboot` (through the agent) comes back to the agent, `poweroff` ends the machine with exit 0 | holds in runs 4 and 8; not in runs 5 and 7 (F10, fixed by card #1519) |
| 8 | a snapshot during a copy, its load, the copy ends with the right sum | holds |
| 9 | the agent answers and runs commands | holds |
| 10 | `nproc` is 8 | holds |

The checklist is a person's (RO7); here the test runs it, and the lines it
cannot show are named with their reason.

## Findings

- **F1. The distribution's disk is in blocks of 4096 bytes.** The
  installer writes the GPT in the M1's block size, and GRUB, U-Boot and
  m1n1 read it at that size. With 512-byte blocks no stage found a
  partition. The ANS2's namespace now has 4096-byte blocks.
- **F2. m1n1 writes 0 as the TCB's opcode.** The NVMMU of the model refused
  a TCB whose opcode differed from the command's. m1n1's driver, which
  runs on the M1, writes 0 for every command, so the check was not the
  hardware's and is gone.
- **F3. The chicken bit is clear at power-on.** The model set bit 11 of
  0x24008 at power-on (mark D). m1n1 never clears it and sends commands
  with a PRP of zero, so on the M1 it must be clear; Linux and U-Boot
  clear it anyway.
- **F4. m1n1's chainloader needs the ADT's ANS2 and SEPFW range.** Stage 1
  reads the ESP with its own NVMe driver (the ADT's `ans`, `sart-ans`) and
  copies `/chosen/memory-map/SEPFW` to the next stage; without the range it
  stops. No SEP runs (X4): the range is 16 KiB of zeros.
- **F5. Fedora's stage 2 stops in `dt_set_display` (G3).** With F1 to F4
  and the `atc-phy` compatible, P7's m1n1 built with chainloading starts
  the package's `esp/m1n1/boot.bin` (m1n1 v2.0.1). That stage then stops in
  `dt_set_display`: Fedora's tree names the DCP, and m1n1 needs
  `/chosen/carveout-memory-map` and the DART `disp0` mappings that the
  DCP's firmware sets up on a Mac. The machine has no DCP (G3, cards Z23 to
  Z30). Until the ADT has the display's carveouts and mappings, or a DCP
  model exists, the package's stage 2 cannot run, and the path of this card
  skips it. That is the one way in which the boot is not the image's own.
- **F6. The root needs SELinux labels on the agent.** The image enforces
  its targeted policy. Files written by guestfish have no label and the
  unit did not start; the script labels the directory, the binary, the
  unit and its link as the policy would.
- **F7. The first boot needs the bootstrap's device timeout.** On the
  emulator the first boot rebuilds the hwdb before udevd starts, past the
  45 s that systemd waits for the disks of fstab, and the boot went to
  emergency mode. The drop-in of the bootstrap (card #1491) gives five
  minutes.
- **F8. The Asahi kernel's SMC has a cell with no node in the P7 tree.**
  `macsmc-low-gpio: Failed to locate of_node` is the MFD core skipping a
  cell for a second GPIO bank: the upstream tree's `smc` has `gpio`,
  `reboot` and `hwmon` only. `macsmc-gpio` binds. It is the one line in the
  allow-list of P6.
- **F9. Two runs of eight did not get the answer of an exec.** In run 2
  the exec of `nproc` after RO7 1 got no answer, in run 6 the exec of
  `dmesg` after RO7 2, and the test, which waits without a limit, waited
  until it was stopped. Both came within a minute of agent ready, while
  the image's `initial-setup` started. The guest was alive each time: a
  new connection to the agent's socket got the agent's hello and ran an
  exec at once, no process of the lost exec remained, IRQ 43 kept its
  affinity on CPU 0 (`0-7`, effective 0), the port's receive and transmit
  interrupts all on CPU 0, and the agent's journal had no error. The cause
  is not found: a frame lost or cut on the agent's port (com2), in one
  direction, is the likely kind, which is a defect of the machine or of
  the agent's serial path. Open.
- **F10. A reboot after an online snapshot's load does not complete in two
  runs of four.** In runs 5 and 7, after RO7 8 had saved and loaded the
  snapshot, the agent's `reboot` led to the watchdog's bite: vmlab-hv logged
  "the watchdog bit: the machine resets" about 1,900 times in 2 s, then
  its events thread and all eight vCPU threads waited on futexes, m1n1
  never started again and the machine never ended. No `reboot:` line and
  no shutdown output reached the serial console. Run 4 and run 8 rebooted
  from the same point. The test's process is the parent of vmlab-hv, and
  helios's `ptrace_scope` is 1, so the hung runs gave no stacks; run 8 ran
  vmlab-hv under gdb to get them and did not hang. The service of a guest
  reset (`VmShared::service_reset_locked`) waits for the vCPUs with a
  10 s limit and exits with an error past it, which did not happen, so the
  wait is elsewhere: in the reset of the Apple devices or in the events
  thread's poll. Open.

  **Card #1519 found the causes, three of them** (measured on helios on
  2026-12-02, the gate's terms: the debug test binary and the release
  `vmlab-hv`):

  - **F9a, a byte lost on the agent's port.** The model of the M1's serial
    port wrote each byte of `UTXH` to the host socket at once and dropped
    it when the socket refused it. An AF_UNIX stream holds only some
    hundreds of one-byte writes (278 measured), so a host reader that fell
    behind for a moment lost bytes of the agent's frames: a temporary log
    counted 397 bytes of `apple/uart2` lost with `EAGAIN` in the run that
    hung after P6. The port now has a transmit FIFO of 16: a refused byte
    waits there, `TXBE`, `TXE` and `UFSTAT`'s transmit count and `TXFULL`
    say so, and the machine's poll sends it. Test:
    `apple::uart::tests` (a refused byte waits and leaves in order, the
    FIFO in a snapshot, and a host socket reader that falls behind loses
    no byte of 64 KiB).
  - **F9b and F10b, the image's `initial-setup` on the agent's port.** The
    guest's journal of a hung run says `The Initial Setup TUI will attempt
    to run on the following consoles: /dev/tty1 ... /dev/ttySAC0
    /dev/ttySAC2`: initial-setup runs on every entry of `/sys/class/tty`,
    the agent's port among them. It read the host's bytes there, wrote its
    menu into the agent's channel, and the port ended closed (the model
    showed `UCON` with every interrupt enable clear and the AIC's IRQ 607
    masked, as Linux's shutdown of the port leaves them). An exec, or the
    agent's `reboot`, was then never answered, with the guest alive (its
    console answered). The disk script now adds a drop-in that runs
    initial-setup with `--no-multi-tty` on the serial console alone
    (`10-vmlab-agent-port.conf`); RO7 3 still sees its menu there.
  - **F10a, the bites during a load.** A load puts the machine's clock back
    before it restores the watchdog, and the events thread's poll in
    between found the watchdog, which still counted from the later time,
    expired: about 2,000 bites in 2.3 s, each a reset request that the
    load's own reset state then replaced. That is the burst F10 recorded;
    it came with the load, not with the reboot, and the reboot did not
    complete for the reason of F10b. The Apple peripherals are no longer
    polled while a snapshot operation holds the machine. Test:
    `apple::tests::the_watchdog_does_not_bite_while_a_snapshot_operation_has_the_machine`.

## Four host CPUs (#1598)

On helios, `taskset -c 24-27` pinned the Z16 acceptance process and its
8-vCPU Apple M1 guest to four host CPUs. Both the #1592 baseline binary
and a release build of `772298ea8` reproduced the reset on the cached
Fedora disk from #1517. GRUB selected Fedora, then m1n1 started again
before Linux printed its first line. The first reset was 78.83 s after
the baseline's boot-stage log and 82.16 s after the traced build's.
The traced run started at a host one-minute load average of 35.46.

The T8103 system watchdog is the second register set at
`0x2_3d2b_0000`. On the traced boot, CPU 0 wrote the following:

| Event | Machine tick | Register offset | Value |
|---|---:|---:|---:|
| m1n1 disabled the boot watchdog | 891,614 | `0x1c` | 0 |
| U-Boot reset the count | 21,502,443 | `0x10` | 0 |
| U-Boot set a 60 s compare | 21,503,056 | `0x14` | 1,440,000,000 |
| U-Boot enabled reset | 21,503,181 | `0x1c` | 4 |
| U-Boot's last feed before the reset | 531,014,115 | `0x10` | 0 |

The device received 18 feeds after U-Boot armed it. Its next reset was
at tick 1,971,042,070, with the count at 1,440,027,955, 27,955 ticks
(1.165 ms) past the programmed alarm. The last feed and the bite were
60.001 s apart in both machine ticks and the host log timestamps.

m1n1 v1.9.9 calls `wdt_disable` during initialization and leaves the
watchdog disabled for the handoff. U-Boot 2025.10 enables the hardware
watchdog and services it through the cyclic scheduler, with a nominal
1 s interval. The EFI loader checks timers and calls that scheduler
cooperatively, for example after a disk operation returns. GRUB's
pre-Linux boot path went a full machine minute without another feed.
The register trace alone did not identify where execution was when
the firmware stopped servicing it. The follow-up below sampled the CPU.

The watchdog and the ARM physical counter both read the same 24 MHz
`MachineClock`. It follows monotonic host time while the VM is running
and stops when paused. The watchdog received the feeds and expired at
the programmed guest-clock deadline. The device's timing and reset
behavior stay as specified. To reproduce the register trace, set
`VMLAB_HV_LOG=warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::wdt=trace`
when running the pinned Z16 acceptance test.

### CPU samples and acceptance watchdog policy (#1604)

On helios at `8e07f8a4b`, the eight-vCPU guest pinned to host CPUs 24–27
reproduced the reset. CPU 0 last fed the watchdog at tick 523,464,598.
It expired at tick 1,963,476,717, 60.000505 machine seconds later.
The serial console still ended at the GRUB handoff. The control debugger
sampled CPU 0 by pausing the VM, reading PC and LR and resuming it. Matching
the instruction bytes against the EFI executables showed GRUB, U-Boot and
Fedora's compressed kernel stub before the handoff. From 23.351 to
82.496 host seconds after the sampler connected, 96 of 100 samples had PC
`0xffff80008011c418` and LR `0xffff80008011c584`. The sampled code and
Fedora's System.map resolve these to `flush_tlb_kernel_range+0x50`
(immediately after `TLBI VAALE1IS`) and `__set_fixmap+0x6c`, with a
`0xa0000` kernel relocation.

A second pinned run armed the hardware watchdog for 170 s. CPU 0's stack
placed the flush under `aarch64_insn_write_literal_u64`, `ftrace_init_nop`,
`ftrace_process_locs`, `ftrace_init` and `start_kernel`. The invalidation
covered one 16 KiB page. All seven secondary PCs were in m1n1's
`smp_secondary_entry` polling loop, which uses `WFE`. The emulator
allows that hint to complete without waiting, so the polling vCPUs
competed for the four host CPUs. At one early JIT report, all 353 page
invalidation broadcasts had waited for other vCPUs, spending 750,588 µs
in total, with a maximum of 4,976 µs. The second run also reset, at
170.001154 machine seconds after the last feed.

Linux had entered `start_kernel` before the reset and was initializing
ftrace before it printed to the serial console. The observed stall was the
synchronous TLB shootdowns under CPU contention. The acceptance Mach-O
now sets `u-boot,noautostart` on the watchdog node of its copied device
tree. m1n1 disables the power-on watchdog and U-Boot leaves it off
automatically for this fixture. The 32-bit compare at 24 MHz can represent
at most 178.956970 s, so even the tested 170 s setting left little room for
more contention.

With that property set, U-Boot reported that it skipped starting the
watchdog. The hardware trace showed m1n1 clearing its reset enable, and the
eight-vCPU Fedora guest on host CPUs 24–27 reached agent ready in 602.2 s
using the same vmlab-hv build and Fedora package.

## The gate

`ci::hv-gate` builds the Fedora disk in its cache (`asahi-g1.sh` with the
linux-aarch64 agent, `asahi-fedora.sh` taking the pinned package kept in
`<cache>/asahi-g1/fedora`) and runs this test, in the gate's terms: the test
binary in the debug profile and the release `vmlab-hv` (card #1519). With
the causes of F9 and F10 fixed, on helios on 2026-12-02: 11 runs in a row
of the test in that profile passed (each with the reboot back to the agent
between 241 and 277 s), no watchdog bite in the logs of the runs with the
fix of F10a, and the test passed inside a whole `just ci::hv-gate` run
(4 passed, 237.1 s) with the disk built from the cached package.

`just asahi-z16` in `hv/` runs the proof by hand, with the same
`FEDORA_ASAHI_PACKAGE`.

Card #1517 changed half of this. The gate's cache holds the copy of the
package now, in `asahi-g1/fedora` (on helios
`/var/build/cache/vmlab/stc/.ci-cache/asahi-g1/fedora/`), and `ci::hv-gate`
builds the Fedora disk from it, checking the sha256 and downloading
nothing, so U7 holds. The b1511 copy named above was gone by then, so the
cache was seeded from the pinned URL and checked against the sum. Card
#1517 left the test out of the gate, because F9 hung it in 2 of 2 runs of
the gate on 2026-12-02; card #1519 fixed F9 and F10 and set
`VMLAB_HV_TEST_APPLE_FEDORA` in the gate, as above.

## Lines of the kernel log outside T1

What the kernel log of run 4 names as an error, none of it a T1 device,
with the reason:

- `apple-dart 235004000.iommu: probe ... failed with error -12`: a DART
  of a block the machine does not decode (reads of 0x235004000 are logged
  by vmlab-hv as undecoded).
- `phy-apple-atc 383000000.phy` and `503000000.phy`: `Failed to read
  tunable apple,tunable-axi2af: -2`. m1n1 copies the tunables from
  the ADT into the Linux tree, and the machine's ADT has none; the PHYs
  are the type C blocks that the machine lacks (Z14 F3).
- `pcie-apple 690000000.pcie: Port ... setup fail: -110`: the PCIe of the
  J274 is not modelled.
- In earlier runs also `spi-nor spi0.0: ... -110`: the NOR flash is not
  modelled.
- systemd: `asahi-setup-swap-firstboot.service` fails on the first boot.
  The image's swap setup is not a part of the bar.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the boot of the
linux16k image of `asahi-g1.sh` (the 16K Linux of Z5, no disk) on
`apple-m1`: release builds of `next` at `a6b574c7` (the base of this
card) and of this card at `b674654f`, alternating, five rounds, helios at a
load average of 12 to 14. The time is from the start of the process to
`asahi init: shell` in the serial log, polled every 20 ms
(`b1511/bench.py` on helios, not committed).

| Build | 1 vCPU (s) | median | 8 vCPUs (s) | median |
|---|---|---|---|---|
| base | 2.13, 2.10, 2.07, 2.07, 2.11 | 2.10 | 6.67, 6.71, 7.61, 6.89, 6.00 | 6.71 |
| branch | 2.09, 2.09, 2.11, 2.07, 2.09 | 2.09 | 6.61, 6.81, 7.09, 6.61, 7.31 | 6.81 |

Base and branch are the same within the spread. The card changes the
ANS2, which this boot does not use, and the ADT, and no path of compiled
code. The aarch64 boot row of the bench did not run, as in Z3 to Z15: its
inputs are not on helios, and the card changes nothing of `virt`.

## Shared interfaces changed

- `vmlab-hv-devices`: `nvme::Nvme::with_4k_blocks`; the ANS2's TCB has no
  opcode field.
- `vmlab-hv-vmm`: `apple::map::{SEPFW, SEPFW_SIZE}`; the ADT's new nodes.
- `hv/scripts/asahi-fedora.sh` and the recipe `asahi-z16` of `hv/justfile`
  are new; `asahi-g1.sh` and `.just/ci/mod.just` are unchanged.
