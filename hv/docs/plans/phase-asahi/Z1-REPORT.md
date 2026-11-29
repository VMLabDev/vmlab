---
slug: phase-asahi-z1
kind: verification
created: 2026-11-29
card: 1291
---

# Z1 of phase asahi: the M1 machine, the boot stage and the serial port, to the m1n1 banner

The verification report of row Z1 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29, at commit
`b2cc2b50` of the branch `card-1291`, unless it says otherwise.

## What the card built

- **N1.** `Machine::Apple(AppleBoard::J274)` in `vmlab-hv-proto`, and
  `vmlab-hv-vmm/src/apple.rs`: RAM of 8 or 16 GiB at `0x8_0000_0000` (H1),
  the serial port at `0x2_3520_0000`, and every other address outside RAM
  reading 0, with the first access to each 16K page logged (tier T3). The
  machine is a `Virt` with a board of its own, as the Pi 4B is: `Virt`'s
  GIC and PL011 became optional (the shared interface that changed), and
  `apple` sits beside `raspi`. One vCPU, `vmlab-v8.0` at EL1 (E2), no
  PSCI (B7), no snapshot yet. A description with more vCPUs, disks, NICs,
  a display, an initrd or a dtb is refused with the card that brings it.
- **The boot stage (H2, B2 to B5).** `boot_stage` in `apple.rs` is a value
  (ADR-0003): the loads with their addresses, the entry and `x0`. It loads
  the Mach-O that the description names as `kernel` 8 MiB above the base
  of RAM, writes the ADT 4 MiB above it, the boot arguments in the 16K page
  after the image's last segment, and starts the CPU at the entry with the
  MMU off and `x0` at the boot arguments. `top_of_kernel_data` is the page
  after them. A reset of the machine runs the stage again.
- **The Mach-O loader (B4).** `vmlab-hv-firmware/src/apple/macho.rs`: the
  64-bit arm64 header, `LC_SEGMENT_64` and the pc of `LC_UNIXTHREAD`. The
  zeros past a segment's file size are loaded; a segment that the file
  ends inside (m1n1's 64 MiB payload segment) loads what the file has.
- **The boot arguments (V1).** `boot_args.rs`: revision 2, in the natural
  C layout that m1n1 v1.9.9 reads (`src/xnuboot.h`): the device tree
  pointer at 96, the command line of 608 bytes at 112.
- **The ADT builder (V2) and the tree of Z1 (V4).** `adt.rs` writes and
  reads Apple's format with the limits of m1n1's reader. The tree:
  the root (`model` `Macmini9,1`, `target-type` `J274`, two cells),
  `/cpus/cpu0` (`cpu-id`, `reg`, `state` `running`), `/arm-io` with one
  range of 24 bytes (child 0 at `0x2_0000_0000`, up to RAM) and
  `uart0`, and `/chosen` (`board-id`, `chip-id` `0x8103`,
  `firmware-version` and `system-firmware-version` `iBoot-7429.61.2`,
  `dram-base`, `dram-size`). The three strings of V6 are used as Q5
  recommends.
- **N5, the serial port (H3).** `vmlab-hv-devices/src/apple/uart.rs`: the
  nine registers that m1n1 names, a transmitter that is always empty, a
  receive FIFO of 16 bytes, the FIFO reset bits, and no interrupt line
  before the AIC of Z2. com1 of the description is its socket, and the
  serial log has what it sends.
- **P7.** `hv/scripts/asahi-m1n1.sh` fetches the m1n1 v1.9.9 source (MIT,
  sha256 `8a0dc272…ef91`), and builds it with clang and ld.lld, its Rust
  part with `-Z build-std` on a toolchain with `rust-src`: no GNU cross
  compiler and no installed aarch64 target. About 1 minute on helios.
  Nothing built is committed.

## U1: where m1n1 stops with the tree of V4, and what changed

Two things stopped m1n1 on its way to the proxy. Both are fixed in the
boot stage, and both are findings for the cards after this one.

- **A framebuffer is needed.** m1n1 is built with `USE_FB`, and `fb_init`
  draws its logo into the framebuffer of the video record whatever the
  board. With none it took a data abort past the end of RAM (`fb.c` line
  152 of v1.9.9, through `fb_unblit_image`). The boot stage now hands over
  1024 by 768 at 32 bits at the top of RAM, outside `mem_size`. That is
  the RAM half of N23; its scan-out is still N23's.
- **The last node of the ADT.** m1n1's `ADT_FOREACH_CHILD` reads the node
  header after the last child it visits, and its reader panics on one past
  the end of the tree (`called Result::unwrap() on an Err value:
  BadOffset`, `rust/src/adt.rs` line 773). With `/arm-io` last, the walk of
  its children in `usb_init` panicked. `/chosen` now ends the tree; a test
  holds that the last node is a leaf of the root.

Every missing node after that is a message and no stop: `MCC node not
found!`, `MMU: defaults node not found!`, `AIC node not found!`, `Error
getting /arm-io/pmgr node`, `WDT node not found!`, `/product node not
found!`, `/arm-io/disp0 node not found!`, `asc: Error getting ASC node
/arm-io/sep`. m1n1 ran with its MMU on (4K granule, the CPU has no 16K)
and reached the proxy.

R1: the CPU took no Undefined exception for a system register on the way
(m1n1 sees part `0x3d0`, "Unknown", and writes no Apple register, M4). The
only T3 accesses were two reads, of `0x2_10e2_0020` and `0x2_11e2_0020`:
the cluster frequency blocks of H9 (`cpufreq: Correcting setting for
cluster ECPU`, `PCPU`), card Z2. In the first run, before the framebuffer,
m1n1's exception dump read `L2C_ERR_STS` (`S3_3_C15_C8_0`), which this CPU
lacks: the error status registers are N29.

## The proofs of the row

### V2

`cargo test -p vmlab-hv-firmware --lib apple`: 9 passed (the ADT bytes
against the format, a round trip, the refusals of m1n1's reader; the
Mach-O loader on m1n1-like files; the boot argument offsets).
`cargo test -p vmlab-hv-vmm --lib apple`: 4 passed (the checks of a
description; the tree of Z1 read back, with `reg` of `uart0` resolved
through `ranges` as m1n1 resolves it; the layout of the boot stage; the
entry state, and the stage again after a reset).
`cargo test -p vmlab-hv-devices apple::uart`: 4 passed (P3 of the serial port).

### Seam: a Mach-O of ours (in `just ci::check`)

`s1_apple.rs`, `the_boot_stage_hands_a_mach_o_its_boot_arguments_and_adt_and_the_serial_port_echoes`:
a program of 26 instructions in a Mach-O checks the revision of the boot
arguments in `x0` and the root of the ADT that `devtree` points at, prints
`apple boot stage: ok`, and echoes a line sent on the serial socket.
Passed.

### Seam: m1n1 to its banner and "Running proxy", and P4

`just asahi-z1` (hv/) builds m1n1 and runs
`m1n1_prints_its_banner_and_runs_its_proxy_which_reads_and_writes_memory`.
The serial log has `m1n1 v1.9.9`, `Running in EL1`, `Model: Macmini9,1`,
`Target: J274`, `Chip-ID: 0x8103`, `OS FW version: 12.1
(iBoot-7429.61.2)`, `Devicetree compatible value: apple,j274`, `No valid
payload found` and `Running proxy...`, after 0.7 s to 1.2 s (a debug build
of vmlab-hv, three runs). Then `scripts/asahi-proxy-p4.py` drives the
proxy with m1n1's client library (`proxyclient/`, MIT, from the same
source; pyserial 3.5 and construct 2.10.70 through `uv`) on the serial
socket:

```
ok   the proxy answers NOP
ok   m1n1 runs at 0x800800000, in RAM at 0x800000000
ok   the boot arguments at 0x804bb0000 are revision 2
ok   write32 then read32
ok   write64 then read64
ok   writemem then readmem, 4 KiB
ok   UTRSTAT of the serial port reads 0x6
P4 passed
```

Result: 2 passed. Like the boots of P7, this one runs outside `just
ci::check`: it needs the network and the m1n1 build.

## Sources read

W2 (m1n1 v1.9.9, MIT): `src/start.S`, `src/startup.c`, `src/main.c`,
`src/uart.c`, `src/uart_regs.h`, `src/xnuboot.h`, `src/soc.h`,
`src/firmware.c`, `src/memory.c`, `src/heapblock.c`, `src/payload.c`,
`src/fb.c`, `src/display.c`, `src/chickens.c`, `src/utils.c`,
`src/usb.c`, `src/tps6598x.c`, `src/smp.c`, `rust/src/adt.rs`, `m1n1.ld`,
the `Makefile`, and `proxyclient/m1n1/proxy.py`. W4 for the address of the
serial port. W1 *from memory* for the base of RAM and the 24 MHz counter.
Nothing was copied; the facts are in factory memory. No Apple file, no
Apple device tree, and no file under QEMU's `target/arm` (D1, X1).
