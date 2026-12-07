---
slug: phase-asahi-gz2
kind: verification
created: 2026-12-07
card: 1702
---

# GZ2 of phase asahi GS1: the sgx node, the UAT regions and the ASC, to a bound driver

The verification report of row GZ2 of `GS1-GPU.md` (GP-a steps 1 to 3,
GF2). The codes are those of `GS1-GPU.md` and `DESIGN.md`. Codes `F1` to
`F4` are new and belong to this report. Everything was run on helios on
2026-12-07. No Apple file is in the repo or in CI (C1, C2). The Asahi
fork's driver and m1n1 were read for facts (D3), and nothing was copied.

## What the card built

- **The description.** `GpuMode::Agx` in `vmlab-hv-proto`. The apple
  machine takes it with a `render_node` and refuses virgl and venus. The
  q35 builder, `virt`, `riscv_virt` and `raspi` refuse it by name.
- **The ADT.** With the GPU, `/arm-io/sgx` has its `reg`, `clock-gates`
  (pmgr device 12, `GFX`, added to the pmgr table only with the GPU), seven
  perf states of ours in one table, `perf-states-sram`, and the three
  regions (`gfx-handoff`, `gfx-shared-region`, `gpu-region`, one 16K page
  each, below the display memory of Z24, which is below the framebuffer). The boot arguments' `mem_size` ends
  below the regions. Without a GPU the ADT and the boot arguments are those
  of G1.
- **The device.** `vmlab-hv-devices` `apple/agx.rs`: the `sgx` registers
  (the ID registers of a G13G B1 with one cluster of 8 cores), the GPU's ASC
  at `0x2_0640_0000` with its mailbox on AIC IRQs 575 to 578, and the
  firmware behind it on endpoints `0x20` and `0x21`. `agx/uat.rs` is the UAT
  walker (16K pages, 39-bit VA, three levels, bounded to guest RAM, GR8) and
  the firmware's side of the handoff lock. `agx/initdata.rs` is our table of
  the offsets of G13 at 13.5 (GD2) and the reader of the init data. The
  firmware writes the handoff magic under the lock when the CPU starts,
  reads the init data on `MSG_INIT`, and consumes the device control ring on
  its doorbell: `Initialize` sets it initialized. The pipe rings and
  `DestroyContext` are logged once as GZ3, `GrowTVBAck` and
  `RecoverChannel` as GZ4.
- **The kernel stage (GR6).** `hv/scripts/asahi-linux.sh` stage `gz2`: the
  fork kernel of Z23 with `linux-gz2.config` (`CONFIG_RUST`,
  `CONFIG_DRM_ASAHI`), built with the rustup toolchain
  `nightly-2026-07-21` (`LINUX_RUSTUP_TOOLCHAIN`), its `rust-src` and
  `bindgen`, checked with `make rustavailable` first. The DCP nodes and
  their DARTs are disabled, and the `gpu` alias is kept. `just asahi-gz2`
  builds it and runs all of `s1_apple`. `ci::hv-gate` passes it as
  `VMLAB_HV_TEST_APPLE_GZ2_LINUX`.

## Proofs

- **P3, the handoff lock and the init** (`apple/agx/tests.rs`, 11 tests):
  - the lock in each state, and a two-thread contention test (20000 rounds
    each side) that never puts both sides in;
  - the magic written only when the AP's side lets go;
  - the whole probe through the ASC registers: RTKit boot, the syslog
    entry read through the UAT, the init data's fields, `Initialize`;
  - a wrong version and an early doorbell refused;
  - snapshot and reset, and the offsets pinned to the sizes the driver
    asserts.
  `cargo test -p vmlab-hv-devices --lib apple::` passed 127 tests.
- **R5, RTKit shutdown and restart.** The same tests take the firmware
  through quiesce, sleep, wake and a second init, and a CPU stop and
  start, which writes the magic again.
- **The machine** (`vmlab-hv-vmm` `apple/tests.rs`): the ADT of the card
  with its perf states and regions, the description's checks, and the GPU
  answering at `sgx` and writing the handoff on RUN. Without a GPU, nothing
  decodes at `sgx`.
- **The seam (S1),** `the_asahi_gpu_driver_binds_to_the_agx_and_creates_render_d128`
  of `s1_apple`, on helios with the stage `gz2`. m1n1 v1.9.9 reads the 13.5
  identity (`OS FW version: 13.5 (iBoot-8422.141.2)`), fills the GPU node
  (`FDT: GPU: Initializing GPU info`, its power and leakage tables) and
  writes `apple,firmware-compat` = `00 00 00 0d 00 00 00 05 00 00 00 00`
  (13.5.0). Linux prints:

  ```
  asahi 206400000.gpu: MMU: initialized
  asahi 206400000.gpu: GPU ID registers: 0x4021100 0x0 0x808 0x40000 0x0 0x1000
  asahi 206400000.gpu: GPU Information:
  asahi 206400000.gpu:   Type: G13G
  asahi 206400000.gpu:   Clusters: 1
  asahi 206400000.gpu:   Cores: 8 (8)
  asahi 206400000.gpu:   Active cores: 8
  asahi 206400000.gpu: RTKit: Initializing (protocol version 12)
  asahi 206400000.gpu: RTKit: syslog message: vmlab-hv: the GPU firmware is on (1)
  [drm] Initialized asahi 0.0.0 for 206400000.gpu on minor 0
  ```

  `/sys/bus/platform/drivers/asahi` holds `206400000.gpu`, and `/dev/dri`
  holds `card0` and `renderD128`. The hv log has the handoff, the init data
  and `Initialize`. The render node named in the description is
  `/dev/dri/renderD129`, and nothing opens it at this stage (C2).
- **The G1 boots without a GPU** run in the same `just asahi-gz2`, with the
  G1 inputs, after the change of F2.

## Findings

- **F1. The RTKit buffers carry 44 bits.** The driver's shared memory is at
  kernel VAs of `0xffffffa0_00000000` and up, and an RTKit buffer message
  carries the low 44 bits of the address. The model sign-extends from bit
  43 (`agx::kernel_va`) before it walks the UAT. Without that, the syslog
  buffer and the init data were not found.
- **F2. m1n1 needs FP at EL2.** With an `sgx` in the ADT, m1n1 reaches
  `get_core_counts` (`kboot_gpu.c`), where the compiler made a popcount
  into `fmov s0, w12; cnt v0.8b`. Our cores came out of reset with
  CPTR_EL2.FPEN = 0, so m1n1 took an FP trap
  (`ESR 0x1fe00000 (FP off)`) and rebooted in a loop. m1n1 never writes
  CPTR_EL2, so iBoot leaves FP on. `apple::cpu::identify` now sets
  CPTR_EL2.FPEN = 3. The G1 boots never reached code that used FP before
  Linux enabled it, which is why this did not show earlier.
- **F3. GU5: the ID registers.** The driver checks the ID registers of GF3
  and prints from them. No other register was needed to bind. Mesa names
  the GPU from the generation, variant and revision that the kernel reports
  (from `ID_VERSION`), so this machine is "Apple M1 (G13G B1)". The values
  are: `ID_VERSION` `0x04021100`, `COUNTS_1` `0x0808`, `COUNTS_2`
  `0x40000`, `CLUSTERS` `0x1000`, `CORE_MASK_0` `0xff`, `CORE_MASK_1` 0.
  Mesa's string is from reading its source (D3), not run here. GS1.1's
  "Mesa names the GPU" needs the Fedora image of GU4 and is not shown by
  this card.
- **F4. The `DestroyContext` at the end of the probe.** The driver sends one
  on the device control ring right after `Initialize`. The model takes it
  with no effect (GZ3).

## What this card does not do

- GQ3: a snapshot of a machine with this GPU is not refused yet.
- The pipe rings, events and the firmware control channel (GZ3 and on).
- GR8's fuzz target for the init data reader: hv has no fuzz crate yet
  (`docs/reviews/fuzz-coverage.md`, N2). The reader reaches guest memory
  only through the bounded UAT walker.

## How to run it again

`just asahi-gz2 <dir>` in `hv/`. It builds m1n1 v1.9.9, the G1, Z5 and
U-Boot inputs and the stage `gz2` (the fork tarball of Z23, a nightly Rust
toolchain with `rust-src`, and `bindgen` on `PATH`), and runs all of
`s1_apple`.
