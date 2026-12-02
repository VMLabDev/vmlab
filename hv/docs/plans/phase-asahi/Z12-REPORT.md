---
slug: phase-asahi-z12
kind: verification
created: 2026-12-01
card: 1481
---

# Z12 of phase asahi: SPMI and the SMC

The verification report of row Z12 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-12-01 (2026-12-02
in the time zone of helios) at the commit of the branch `card-1481` that
each section names.

## What the card built

- **N14, the SPMI controller and the PMIC.**
  `vmlab-hv-devices/src/apple/spmi.rs`: the controller of the first
  generation at `spmi@23d0d9300` (status +0x00, command +0x04, reply
  +0x08). A command runs when it has its data words, and its reply word
  (opcode, slave, acknowledge bit 15, a parity bit for each byte read in
  bits 31:16) and the bytes read go into the receive FIFO. All the forms
  of the bus: extended, extended long and plain reads and writes, the zero
  write, reset, sleep, shutdown and wakeup. A slave that is absent does not
  acknowledge. The receive FIFO holds 64 words; a reply that does not fit
  whole is dropped and the command still runs (review F1). E: Linux (`spmi-apple-controller.c`, `regmap-spmi`).
  `vmlab-hv-devices/src/apple/pmic.rs`: the PMIC at slave 0xf, 64K bytes of
  non-volatile registers that Linux sees as an NVMEM
  (`apple-spmi-nvmem.c`), with the cells of the node `pmic@f`: the boot
  stage, the error and panic counts, the shutdown flag, the RTC offset.
  A reset keeps the registers and writes the boot stage `0x2f`, as the
  boot stage of vmlab-hv does iBoot's last step. The RTC counter is the
  host's time since 2020-09-13 at 32768 Hz, and a new machine's RTC offset
  is that epoch: so the guest's clock is the host's. E: Linux
  (`macsmc-reboot.c`, `rtc-macsmc.c`).
- **N15, the SMC.** `vmlab-hv-devices/src/apple/smc.rs`: a table of keys
  on RTKit endpoint 0x20 behind the ASC of Z8, which now carries either
  the test coprocessor or the SMC (`asc.rs`). The SMC's CPU runs from the
  start of the machine and RTKit waits parked in `QUIESCED`, so Linux's
  `apple_rtkit_wake` starts it with the hello (`Rtkit::park`); its
  buffers are in its SRAM, asked for with the address and not answered
  (`Buffers::Own`), and `INITIALIZE` is answered with the shared buffer at
  the SRAM's start. The messages `READ_KEY`, `WRITE_KEY`, `RW_KEY`,
  `GET_KEY_BY_INDEX` and `GET_KEY_INFO`. The keys: `#KEY`, `CLKM` (the
  PMIC's RTC counter), `MBSE` (`phra` resets the machine, `off1` powers it
  off when the PMIC's shutdown flag is set and resets it when not),
  `NTAP`, the GPIOs `gP00` to `gP0f`, the fan and sensors of the Mac
  mini's tree, and `zVML`. E: Linux (`macsmc.c`, `macsmc-reboot.c`,
  `gpio-macsmc.c`, `rtc-macsmc.c`, `macsmc-hwmon.c`).
- **On the machine.** `vmlab-hv-vmm/src/apple.rs`: the SPMI controller at
  `0x2_3d0d_9300`, the SMC's ASC at `0x2_3e40_0000` with its mailbox at
  +0x8000 on AIC IRQs 400 to 403, and its SRAM at `0x2_3fe0_0000`, where
  the Linux tree has them. No ADT node: m1n1 v1.9.9 drives neither on the
  T8103. The machine polls the SMC: a restart is a reset of the machine,
  a power-off ends it as a guest power-off. The PMIC, the controller, the
  SMC and its SRAM are sections of a snapshot.
- **`ICH_VTR_EL2` on `apple-m1`** (`vmlab-hv-vmm/src/apple/cpu.rs`): it
  reads 0 at EL2 (F2).
- **The test kernel.** `scripts/asahi-linux.sh` takes the stage `z12`:
  Linux 7.3.7 with the configuration of Z5 and `linux-z12.config`
  (SPMI, the PMIC's NVMEM, the mailbox and RTKit, the SMC with its reboot,
  GPIO, RTC and hwmon drivers, `RTC_HCTOSYS`), the J274 tree of 7.3.7
  without the aliases `gpu`, `atcphy0` and `atcphy1` (F3), and the
  initramfs of g1. `just asahi-z12` in `hv/` builds and runs the proof,
  and `ci::hv-gate` builds it into its cache (`linux-z12.macho`) and runs
  it.

Marks D (no guest of this card can show them): the parity of the SPMI
reply beyond its mask, the depth of its receive FIFO, the power commands of the bus, where the RTC
counter starts and the RTC offset of a new machine, the boot stage before
the kernel, the type codes of `CLKM`, `MBSE` and the GPIOs, the values of
the sensors, the count and state of the GPIOs, the key `zVML`, the error
code of a refused message (0x84), the places of the SMC's buffers in its
SRAM, and `ICH_VTR_EL2`'s value.

## The proofs of the row

### P3: unit tests of each device against what its drivers do

`cargo test --release -p vmlab-hv-devices --lib apple::` at `917183a4`:
80 passed, 0 failed (the SMC's 7 again at `6084c2a0`, with `zVML`), and
`cargo test --release -p vmlab-hv-vmm --lib apple::` at `d6f4a0a5`: 35
passed, 0 failed. `just ci::check` runs them all again on the last
commit. Of them, for this card:

- `pmic::tests` (4): the RTC offset of a new PMIC makes its RTC the host
  clock; the RTC follows the host and keeps an offset that Linux's
  `set_time` writes; a reset keeps the registers and writes the boot
  stage; a snapshot keeps the registers and the counter goes on with the
  host.
- `spmi::tests` (5): the status counts the reply words; a long read of a
  PMIC cell with the reply m1n1 checks; long and short writes; an absent
  slave; a command waiting for its data across a snapshot, dropped by a
  reset.
- `smc::tests` (7): Linux's probe from the wake to `#KEY` through the
  mailbox registers; the keys by index in the order of their numbers, the
  GPIOs after every other key and `zVML` after them; `CLKM` gives the
  host clock; `MBSE` restart, power-off without and with the shutdown
  flag; the GPIO driver's commands; the sensors' types and values;
  a reset parks the SMC and a snapshot keeps its keys.
- `rtkit::tests::a_parked_coprocessor_with_its_own_buffers_boots_on_the_wake_without_buffer_answers`:
  the conversation of the SMC as a script, with a quiesce and a reset.
- `vmlab-hv-vmm`:
  `the_smc_resets_or_powers_off_the_machine_by_the_pmic_flag_on_the_spmi_bus`
  (the four devices on the bus at their addresses, the AIC lines, the
  machine's events, the reset, the sections) and
  `ich_vtr_el2_reads_zero_at_el2_on_apple_m1`.

### Seam: `reboot` and `poweroff` in the guest do that to the machine, and the guest clock is the host clock

`linux_reboots_and_powers_off_through_the_smc_and_its_clock_is_the_host_clock`
(`s1_apple.rs`), at `92953562`, m1n1 v1.9.9 and Linux 7.3.7 with 16K
pages on `cpu_model = "apple-m1"` at 8 vCPUs: passed in 6.7 s, the shell
after 2.8 s. The kernel log:

```
macsmc 23e400000.smc: RTKit: Initializing (protocol version 12)
macsmc 23e400000.smc: RTKit: syslog message: vmlab-hv: the SMC is on (1)
macsmc-gpio macsmc-gpio: First GPIO key: gP00 (0x67503030)
macsmc-rtc macsmc-rtc: registered as rtc0
macsmc-rtc macsmc-rtc: setting system clock to 2026-12-01T21:12:51 UTC (1796159571)
macsmc-reboot macsmc-reboot: Handling reboot and poweroff requests via SMC
```

- The guest's `date +%s` said 1796159572 and the host 1796159572. The
  RTC's `since_epoch`, read again through the SMC, is within 5 s.
- The hwmon driver reads the SMC's sensors: `temp2_input` 42000 (`WiFi/BT
  Module Temp`), `temp1_input` 38000, `fan1_input` 1700, the three powers,
  the voltage and the current, each with the label of the tree.
- `date -s` a day ahead and `hwclock -w -u` write the RTC offset into the
  PMIC over SPMI. `reboot -f`: Linux writes `MBSE = rest`, sets the boot
  stage to 0 and the shutdown flag to 0, then `MBSE = phra` in atomic
  mode; the log of vmlab-hv says "the SMC restarts the machine: it
  resets", and not "the watchdog bit". m1n1 runs again, and after the
  reboot the guest said 1796245974 against 1796245975 for the host plus a
  day: the offset survived in the PMIC.
- `poweroff -f`: Linux sets the shutdown flag and writes `MBSE = off1`;
  vmlab-hv says "the SMC powers the machine off" and ends with 0.
- No probe failed, no line of these drivers says error, and the SMC
  refused no message.

After the merges of `next` (Z11's changes to RTKit) and the bound of the
SPMI receive FIFO, the same test passed again at `be715af8`: the shell
after 3.0 s, the guest 1796163835 against the host 1796163835, and after
the reboot 1796250237 against 1796250238 for a day ahead; passed in
7.0 s.

## Findings

- **F1. Linux 6.18 cannot show the clock.** Linux 6.18.36, the pin of the
  other stages, has no `rtc-macsmc` and no RTC node in its J274 tree. The
  stage `z12` pins Linux 7.3.7 (sha256 `c4cbb90c…`), which has the RTC
  and the hwmon driver; with it the sensors of the tree are exercised and
  were built (N15 names them).
- **F2. Linux 7.3 reads `ICH_VTR_EL2` at EL2 on an M1 core.** Its
  `can_trap_icv_dir_el1` counts the M1 among the cores with the GICv3
  virtualization registers and reads `ICH_VTR_EL2` at boot, which
  `apple-m1` lacked: an Undefined instruction killed the boot CPU. It now
  reads 0 there (no `TDS`; mark D). Only the Apple machine's register hook
  has it, so the lockstep tables of the core do not change.
- **F3. m1n1 v1.9.9 panics on the tree of 7.3.7.** That tree names the
  type C PHYs by the aliases `atcphy0` and `atcphy1`; m1n1 then copies the
  PHY's tunables from the ADT and unwraps the `compatible` that the ADT
  nodes of Z13 do not have (`src/adt.rs:938`). The stage `z12` removes
  the two aliases as the stages remove `gpu`. A card that moves the other
  stages to a 7.x kernel meets the same.
- **F4. gpio-macsmc walks past the GPIOs.** Its valid mask reads
  `min(#KEY, 64)` keys by index from `gP00` on and stops at the first key
  after `gPff`; with the GPIOs as the last keys it read an index the SMC
  lacked and its probe failed with -5. A real SMC has many keys after its
  GPIOs; the model has one of its own, `zVML`.
- **F6. RTKit's outbox has no bound** (`Rtkit::send`, before this card):
  a guest that never reads I2A grows it. The test coprocessor of Z8 has
  this already, and the SMC is a second path to it. Not changed here; it
  needs a card of its own.
- **F5. A snapshot from before this card does not restore** on a machine
  of this card: it lacks the four new sections, as Z8's F3.

## Speed (the bench pin of #1205)

The pin of #1205, `taskset -c 14-15,30-31`, around the 16K Linux of Z5
(stage `z5`, Linux 6.18.36, which drives none of the new devices) on
`apple-m1` at 8 vCPUs: release builds of `next` at `194de22ee` (the base
of this card) and of this card at `92953562`, alternating, three rounds,
helios at a load average of 9.0 to 9.4. The time is from the start of the
process to the shell of the initramfs (`b1481/bench.sh` and `boot.py` on
helios).

| Build | 8 vCPUs, `apple-m1`, 16K (s) | median (s) |
|---|---|---|
| base | 6.87, 6.86, 6.99 | 6.87 |
| branch | 6.25, 7.05, 7.01 | 7.01 |

The difference is inside the spread of one build. The card adds four
devices on the MMIO bus that this boot does not touch, one poll of the
SMC in the machine's events thread each millisecond, and nothing in a
loop of the CPU. The aarch64 boot row of the bench (`bench/run.py`) did
not run, as in Z3, Z5 and Z8: its inputs are not on helios.

## Shared interfaces changed

None outside the Apple machine. `rtkit::Rtkit` gains `with` (a label for
the system log and `Buffers`) and `park`; `asc::Asc` gains `smc` and
`smc_function`, and its snapshot section an optional `smc` field that the
test coprocessor's sections do not carry.
