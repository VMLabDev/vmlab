---
slug: phase-raspi-rc14
kind: verification
created: 2026-11-30
card: 1388
---

# RC14 of phase raspi: the Pi 5 machine to a login on the serial console

The verification report of row RC14 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios (QEMU 11.1.3) on
2026-11-30 unless it says otherwise.

## What the card built

- **The `cortex-a76` model (RK1, RK2, RK4).** `CORTEX_A76` in
  `vmlab-hv-tcg-aarch64/src/sysreg.rs`: the ID values of QEMU's
  `cortex-a76,pmu=off`, probed with `just tcg-a64-sysprobe` into
  `tests/qemu-cortex-a76-sysregs.txt` (`MIDR_EL1` `0x414f_d0b1`, its cache
  geometry, `CLIDR_EL1`, `CTR_EL0`), less what the emulator leaves out. Its
  instruction sets are those of `vmlab-v8.5` that the A76 has: LSE, RDM,
  half precision, DotProd, LOR and LRCPC, the sets of QEMU's `neoverse-n1`
  that lead their lockstep since card Y8. Its system features are PAN,
  UAO, HPDS, DPB and RAS. The 16K granule (TGran16 1) is on, so
  `kernel_2712.img` runs. QEMU's `cortex-a76` and `neoverse-n1` differ only
  in their identity, the PMU, SSBS 1 against 2, and the 44 bits of the
  N1's physical address. So RO5's CPU lockstep against QEMU `-cpu
  cortex-a76` is the lockstep of `neoverse-n1` that cards Y3, Y4 and Y8
  ran, on the same sets.
- **The Pi 5 (RG1 for B3, the map of RD4 without PCIe).**
  `RaspiBoard::Pi5` in `vmlab-hv-proto` (`{"raspi": "pi5"}`). In
  `raspi.rs`, the map `b3` from the tree `bcm2712-rpi-5-b.dtb` (`/soc` is
  bus 0 at `0x10_0000_0000`):
  - the GIC-400 at `0x10_7fff_9000` with 288 SPIs, the timer PPIs 13, 14,
    11 and 10, and the counter at 54 MHz;
  - the debug PL011 at `0x10_7d00_1000` (SPI 121, `com1`), the console;
  - the system timer (SPIs 64 to 67), the mailbox at `0x10_7c01_3880`
    (SPI 33), the power manager and watchdog at `0x10_7d20_0000`, and the
    RNG200 at `0x10_7d20_8000`;
  - the SDHCI of the SD card at `0x10_00ff_f000` (SPI 273), with its
    brcmstb `cfg` range as a register file, and the radio's SDHCI with no
    card (SPI 274);
  - the T2 files: the two `brcmstb-gpio` banks, the two pin controllers,
    the four level-2 interrupt controllers, the DVP clock, the two reset
    controllers (the rescal reports done at once), the AVS monitor (a
    constant temperature), and the three IOMMUs and their cache. Each
    IOMMU reads a `DEBUG_INFO` that its probe takes without a warning.

  RAM is 2, 4, 8 or 16 GiB from 0 without a hole (Q6). Everything else
  from `0x10_0000_0000` to `0x20_0000_0000` is tier T3: the PCIe hosts,
  the MIP and RP1 (RC15, RC16), the DMA engines, the HEVC decoder and the
  ISP. The Pi 5 has no NIC, no `com2` and no display yet. Validation names
  RC16 and RC17 for each. It takes no snapshot yet (RC17).
- **PSCI on `SMC` and the MPIDR of the A76 (RK6).** `virt.rs` serves PSCI
  to a raspi machine when the board has it. On the Pi 5 only `SMC` is
  served, and `HVC` stays undefined, as the board has no EL2. Each CPU's
  MPIDR names it at affinity level 1, with the MT bit of the A76
  (`0x8100_0000`, `0x8100_0100`, ...), as the `reg` of the tree's CPU
  nodes says. A PSCI call's target is mapped from level 1 before
  `psci::decide`, which keeps the numbering of `virt`. No spin-table stub
  is loaded and no page is reserved.
- **The firmware stage for B3 (RF4, RF6).** `Model::Pi5` in
  `vmlab-hv-firmware/src/raspi`:
  - the filter `[pi5]` and `[board-type=0x17]`, the tree
    `bcm2712-rpi-5-b.dtb`, and `kernel_2712.img` before `kernel8.img`, with
    `auto_initramfs` taking `initramfs_2712`;
  - CPUs removed by their MPIDR (RK7);
  - RF6 on the Pi 5: the debug PL011 becomes `serial0` (`ttyAMA0`) and its
    `serial10` and `uart10` aliases go, with `stdout-path` following.
    The Bluetooth UART goes with its `bluetooth` child, and `spi10`
    (`spi@7d004000`) is turned off, as Raspberry Pi OS's overlay `nospi10`
    does;
  - the Pi 5 has no agent UART before RP1, so no `vmlab,agent-uart`.
- **The RTC tags (RD1, RV5).** `GET_RTC_REG` and `SET_RTC_REG` (`0x30087`,
  `0x38087`) on a board whose firmware has the clock. The time runs with
  the host's from where the guest set it, the alarm and its enable are
  kept, nothing is ever pending, a reset keeps the clock as a battery
  would, and a snapshot carries it.

Shared interfaces changed:

- `RaspiBoard` has a fifth variant, `Pi5`.
- `stage::Model` has `Pi5`.
- `BoardInfo` has `rtc`.
- `SavedProperty` has `rtc`, with a serde default, so a state of an older
  machine loads.
- `virt::psci` has `takes_affinity`.

The vmlab side of B3 is RC17's. `src/config` maps no `pi5` board yet.

## Sources read

- RS3: the tree `bcm2712-rpi-5-b.dtb` of the pinned Raspberry Pi OS Lite
  image (2026-10-06), read as data with `dtc` on helios: the map, the
  `ranges` of `/soc` and `/axi`, the interrupt specifiers, the `reg` of the
  CPUs, `/psci`, the aliases and `stdout-path`, `reserved-memory`, and the
  `config.txt` of both images (`[pi5]` `dtoverlay=nospi10`).
- RS7 (Q2): Linux's `sdhci-brcmstb.c`, `rtc-rpi.c`, `bcm2835-pm.c` and
  `bcm2712-iommu.c` of `raspberrypi/linux` `rpi-6.12.y`. They were read
  for the registers that their probes touch, the RTC tags and register
  numbers, and the fields of `DEBUG_INFO`. Nothing was copied.
- RS6: QEMU's `cortex-a76` as a running program, through the probe.
- The PSCI specification (DEN 0022) for the affinity of `CPU_ON` and
  `AFFINITY_INFO`.

No QEMU source was read, and no file under `target/arm` (X1).

## The proofs of the row

### The ID registers against QEMU's `cortex-a76`

`the_cortex_a76_is_qemus_outside_what_the_emulator_leaves_out`
(`sysreg/tests.rs`, inside `just ci::check`) compares every encoding of the
probe file with our `cortex-a76`. It requires that the rows that differ
are exactly `A76_DIFFERENCES`, and that each entry's QEMU value is the
probe's. The allow-list:

| Rows | QEMU | Why |
|---|---|---|
| The 19 AArch32 ID registers (`ID_PFR0` to `MVFR2`) | QEMU's values | no AArch32 at any level (RK2) |
| `ID_AA64PFR0_EL1` | `0x1100000010110012` | EL0 in AArch64 only (RK2); RAS, CSV2, CSV3, FP and AdvSIMD as QEMU's |
| `ID_AA64DFR0_EL1` | `0x10305008` | the debug architecture of the 3d CPU (Armv8.0, DebugVer 6). The A76 has Armv8.2's. PMUVer is 0 on both. |
| `ID_AA64MMFR0_EL1` | `0x101122` | the 4K and 16K granules only and little-endian only |
| `ID_AA64MMFR1_EL1` | `0x10212122` | no hardware update of the access and dirty flags, HPDS 1 without the hardware-use bits, no EL2 (VMIDBits, VH, XNX) |
| `ID_AA64MMFR2_EL1` | `0x1011` | CnP and IESB are not modelled |
| `SCTLR_EL1` | `0x30c50838` | nTLSMD and LSMAOE, bits of AArch32 at EL0 |
| `SSBS` | readable | `MRS` and `MSR` of SSBS need SSBS 2. The A76 says SSBS 1, and QEMU answers them anyway. |
| `RMR_EL1`, `S3_1_C15_C3_0` | `1`, `0x8000000` | as for the A53: no warm reset by the guest, and an IMPLEMENTATION DEFINED register |
| The 28 PMU registers | QEMU's values | no PMU (RK2, V5 of 3d) |

The rest matches QEMU's `cortex-a76`: `MIDR_EL1`, `ID_AA64PFR1_EL1`
(SSBS 1), `ID_AA64ISAR0_EL1` (`0x100010211120`: AES, SHA1, SHA2, CRC32,
the LSE atomics, RDM, DotProd), `ID_AA64ISAR1_EL1` (`0x100001`: DPB,
LRCPC), `CLIDR_EL1`, `CTR_EL0`, the cache geometry, and the registers of
PAN, UAO, LOR, RAS and `DISR_EL1`. These are the features that RK4 lists
from a Pi 5's `/proc/cpuinfo`: atomics, fphp, asimdhp, asimdrdm, lrcpc,
dcpop and asimddp.

### S1: Ubuntu Server for Pi and Raspberry Pi OS Lite reach the login

`just raspi-s1-pi5` (`hv/`, outside `just ci::check`: the images are
fetched) boots the unmodified images of RC3 (the copies of
`scripts/raspi-images.sh`, sha256 as pinned there) through the firmware
stage on a Pi 5 with four vCPUs and 4 GiB. The test waits for `login:` on
the serial console and stops the machine with `quit`. The tests are in
`vmlab-hv-tests/tests/s1_raspi5.rs`. Result on helios at `9f5d9976`, a
release build, with other cards loading the host: 2 passed, 0 failed.
Raspberry Pi OS Lite reached the login in 47.7 s and Ubuntu Server in
60.9 s. An earlier run at `855e7c52` gave 43.1 s and 65.2 s.

- **Raspberry Pi OS Lite**, `kernel_2712.img` (`6.18.50+rpt-rpi-2712`, 16K
  pages) and `initramfs_2712`. The log has the
  following lines:
  - `Booting Linux on physical CPU 0x0000000000 [0x414fd0b1]`
  - `Machine model: Raspberry Pi 5`
  - `psci: PSCIv1.1 detected in firmware.`
  - `smp: Brought up 1 node, 4 CPUs` and `CPU: All CPU(s) started at EL1`
  - `107d001000.serial: ttyAMA0 at MMIO 0x107d001000 ... is a PL011 rev3`
  - `mmc0: SDHCI controller on 1000fff000.mmc ... using ADMA`
  - `mmc0: new high speed SDHC card`, then the root on `mmcblk0p2` (ext4)
    mounted, checked and remounted read-write
  - `rpi-rtc ...: setting system clock to ...` from the RTC tags
  - the watchdog of the power manager under systemd, and
    `raspberrypi login:`.
- **Ubuntu Server for Pi**, `current/vmlinuz` (`7.0.0-1017-raspi`, 4K
  pages) from its `os_prefix`, with its `initrd.img`. The log has the same lines up
  to `/init`. Its `sdhci-brcmstb` is a module, and the console no longer
  prints the lines of that module. The root on `LABEL=writable` is what the
  login stands on: `ubuntu login:`.

What the logs show that is not a probe of this card, each expected:

- `brcm-pcie 1000120000.pcie: probe ... failed with error -22`: the PCIe
  host comes with RC15.
- `bcm2708_fb ...: Unable to determine number of FBs`: the Pi 5 has no
  display until RC17.
- `gpio-keys pwr_button: ... Unable to get irq number for GPIO 0`: the
  `brcmstb-gpio` banks are T2 files with no interrupt.
- `mmc0: CQHCI version 0.00`: the command queue engine at offset `0x200`
  of the host range is T3. An SD card does not use it.

The T3 pages that the guests touched:

- the DMA engine (`0x10_0001_0000`);
- the PCIe host (`0x10_0012_0000`) and the two MIPs (`0x10_0013_0000`,
  `0x10_0013_1000`);
- the DWC2 of Ubuntu's `dtoverlay=dwc2` (`0x10_0048_0000`);
- the HEVC decoder (`0x10_0080_0000`) and the ISP (`0x10_0088_0000`);
- the CQHCI (`0x10_00ff_f200`).

Two findings of the first run were fixed:

- Ubuntu's `config.txt` has no `nospi10`. Its `spidev` on `spi10` timed
  out on every transfer, at about 4.5 a second, after the login. RF6 now
  turns `spi10` off.
- The three IOMMUs warned in their probe on a `DEBUG_INFO` of 0. They now
  read a version-4 configuration.

### Unit tests at the seams below S1

All of the following run inside `just ci::check`:

- `a_pi_5_boots_kernel_2712_on_its_own_tree_with_the_debug_uart_as_console`
  and `a_pi_5_takes_kernel8_without_kernel_2712_and_reads_only_the_pi5_section`
  (the stage, on a FAT image with a tree of the Pi 5's shape);
- `the_pi_5_starts_its_a76_at_el1_and_its_second_cpu_through_psci`. This
  test checks:
  - CurrentEL, MIDR, the MPIDR at level 1 and the 54 MHz counter;
  - the revision `0xb04170` and the RTC tag through the mailbox;
  - the RP1 window reading 0;
  - PSCI `VERSION` 1.1, `CPU_ON` of `0x100` with its context, an invalid
    target refused, and `AFFINITY_INFO`;
  - `SYSTEM_OFF`;
- `psci_system_reset_restarts_the_pi_5`;
- `what_a_pi_5_does_not_have_yet_is_refused`;
- `the_pi_5_map_says_which_devices_the_machine_has`;
- `the_rtc_tags_of_the_pi_5_keep_the_time_the_guest_set` (the mailbox's
  property channel).

## Measurements

- **Speed (the bench pin of #1205).** These are the aarch64 rows of the
  emulator: `bench/run.py --backend jit --arch aarch64 --vcpus 1 --repeats
  3`, release builds from archives. Before is on `ccdc62d3` (`next`) and
  after is on `d20f8d48` (this card's code). There were two rounds,
  alternating the order (`b1388/speed.sh` on helios). The load average was
  6.5 to 7.2 (32 CPUs). The `interpreter-block` backend has no aarch64
  guest of this suite and stopped with an error on both sides.

  | Round | Side | `scalar_loop_300000000` MIPS (median of 3) | `coremark_algorithms_1000` MIPS (median of 3) |
  |---|---|---|---|
  | 1 | before | 11412.40 | 3037.31 |
  | 1 | after | 11367.96 | 3017.82 |
  | 2 | after | 11348.12 | 3004.66 |
  | 2 | before | 11137.47 | 2947.82 |

  Each round is faster for the side that runs first, by 0.4 to 3 %, so the
  difference is noise and no slowdown is seen. The card changes no code of
  the CPU core: it adds a CPU model, which the `virt` rows do not use, and
  on `virt` it adds one match in `start_state` and one check in the PSCI
  path.
- **Boot to the login**, on four vCPUs with a release build on a loaded
  host, over three runs: Raspberry Pi OS Lite took 43.1 to 47.7 s and
  Ubuntu Server took 55.8 to 65.2 s.

## Status of the proofs of RC14

| Proof | Status |
|---|---|
| The ID registers against QEMU's `cortex-a76`, with the differences of RK2 in the allow-list | Holds in `just ci::check`. The allow-list also names the debug architecture, HAFDBS, HPDS2, CnP, IESB and `MRS SSBS`, each with its reason. |
| S1: Ubuntu Server for Pi (4K pages) reaches the login | Holds (`just raspi-s1-pi5`). |
| S1: Raspberry Pi OS Lite (`kernel_2712.img`, 16K pages) reaches the login | Holds (`just raspi-s1-pi5`). |

## The merge bar

`just ci::check` on helios (`stc check card-1388`) at `9f5d9976` exited 0.
The libtest reports have 5,793 passed, 0 failed and 284 ignored:

- `main`: 2,980
- `hv`: 2,356
- `wscript`: 123
- the guest and agent steps: 327
- `tap`: 7

This report was changed after that run. The card's result gives the check
of the last commit.

## Left for later cards

- RC15: the PCIe host, the MIP, RP1.
- RC16: the GEM, USB through DWC3, and RP1's PL011 for the agent, which
  then becomes `serial1` and `vmlab,agent-uart`.
- RC17: the Pi 500 and the CM5, snapshots of B3, the framebuffer, and the
  vmlab side, `board = "pi5"`.
