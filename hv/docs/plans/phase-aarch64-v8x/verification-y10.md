---
slug: phase-aarch64-v8x-y10
kind: verification
created: 2026-11-28
card: 1249
---

# Verification of card Y10: GICv3, the device model and the CPU interface, with INTx

This is the report of the proof of row Y10 of `DESIGN.md`: V2 to V6, the
INTx shape of V7, V8 and V9 inside vmlab-hv. It names what was run, on
which commit, and what came out. Every run was on helios (QEMU 11.1.3)
on 2026-11-28 and 2026-11-29.

## What was built

- **V2.** `vmlab-hv-devices/src/gicv3.rs`: the distributor (affinity
  routing always on, `GICD_IROUTER`), one redistributor per CPU with its
  two frames, the CPU interface, reset and snapshot (`GIC3\x01`). No ITS:
  `GICD_TYPER.MBIS` is 0 and nothing makes an LPI pending.
- **V3.** The `virt` machine with a GICv3 adds the `ICC_` registers to the
  core through the register hook of `3d:G3e`, which is now a closure that
  holds the controller and the number of its CPU (a change of
  `vmlab_hv_tcg_aarch64::exec::RegisterHook`). `ID_AA64PFR0_EL1.GIC` is 1
  on that machine.
- **V4.** Not built. The controller has one lock, as the GICv2 has. The
  split by writer is left to a later card. See "Open" below.
- **V5.** CPU `n` has affinity `Aff1 = n / 16`, `Aff0 = n % 16`: the `reg`
  of every `cpu@` node of QEMU's tree at 16 and 32 vCPUs, and
  `GICR_TYPER` of each of 17 redistributors (oracle run `gicv3-17`). PSCI
  names a CPU by the same affinity.
- **V6.** The device tree has `arm,gic-v3` with the one redistributor
  region and `#redistributor-regions`, no v2m frame, no `msi-map`, and PPI
  flags without a CPU mask. The MADT has a GICD of version 3, GICCs with no
  memory-mapped interface and the MPIDR of each CPU, and a GICR structure.
  The other tables do not change.
- **V7 (INTx shape).** No MSI controller (`NoMsi`): the guest uses the four
  INTx lines of the PCI host.
- **V8.** `MachineDescription.gic` (`"v2"` or `"v3"`). Without it a `virt`
  machine of up to 8 vCPUs has the GICv2, as before, and one of more has
  the GICv3. Another machine refuses the field. A snapshot holds the state
  of its controller under that controller's section name, so a restore
  into the other controller refuses.
- **V9.** `vmlab_hv_firmware::virt::max_vcpus(gicv3)`: 8, or 32 with a
  GICv3 (the proposal of Q6). vmlab still refuses more than 8 (`Y12`).

## The proof

### V10: the MMIO registers against QEMU

`scripts/virt-devices-oracle.py --gicv3` records QEMU's distributor and
redistributors over qtest with `-machine virt,gic-version=3,its=off` at 2
and 17 CPUs: `docs/hwref/virt-gicv3-oracle.json`, 536 steps (reset values,
write masks, `IROUTER`, `WAKER`, SPI and PPI lines, `SETSPI`, the private
registers of each CPU, `GICR_TYPER` of 17 redistributors). The unit tests
`gicv3::tests::gicv3_answers_as_qemu` and
`every_redistributor_has_the_affinity_and_the_number_of_its_cpu` replay it
with no difference.

### V11: the CPU interface in lockstep

`just tcg-a64-gicv3-lockstep` (`vmlab-hv-vmm/examples/a64_gicv3_lockstep.rs`):
QEMU `virt,gic-version=3,its=off` with the plugin, our CPU with our
controller behind the register hook. Each round resets both sides, makes
the same random set of SGIs, PPIs and SPIs pending with random groups,
enables and priorities, and runs 120 random operations on the `ICC_`
registers with IRQ and FIQ masked. Result at commit `1f1ed18f`:

| Seed | CPU | Rounds | Instructions agreed | Acknowledges of an interrupt (group 0, group 1) | Rounds where QEMU failed |
|---|---|---|---|---|---|
| 2 | interpreter | 5,000 | 1,595,852 | 3,821, 3,278 | 5 |
| 3 | JIT | 5,000 | 1,597,048 | 3,789, 3,369 | 4 |
| 4 | JIT | 5,000 | 1,599,124 | 3,899, 3,298 | 1 |

No round differed. In 10 of the 15,000 rounds QEMU 11.1.3 stopped on an
assertion of its own CPU interface (`icc_gprio_mask: bpr > 0`) after a
state that its `system_reset` keeps from earlier rounds: a round replayed
alone does not fail. Nothing of such a round is compared, and the harness
starts a new QEMU.

The lockstep found these differences of the first model, which the model
now does as QEMU does (the header of `gicv3.rs` lists them):

- `ICC_CTLR_EL1` says 24-bit INTIDs (IDbits 1) and a write changes `CBPR`
  and `EOImode` only (the boot lockstep found the IDbits first).
- Group 1 is the Non-secure group 1 of a CPU without EL3: its group
  priority uses `ICC_BPR1_EL1 - 1`, and with `CBPR` group 0's;
  `ICC_BPR1_EL1` then reads `ICC_BPR0_EL1 + 1` and ignores a write.
- A write of `ICC_EOIRn_EL1` drops a priority only where the highest
  active one is of that group.
- `ICC_HPPIRn_EL1` reads 1023 while the candidate's group is disabled in
  the CPU interface. A priority of 0xff is never a candidate.
- `ICC_SGI0R_EL1` and `ICC_ASGI1R_EL1` reach SGIs of group 0 only,
  `ICC_SGI1R_EL1` of group 1 only. IRM and the range selector are not
  used: an SPI goes to the CPU of its affinity, and target list bit `n` is
  affinity level 0 `n`.
- `ICC_AP0R1_EL1` to `AP0R3` and `AP1R1` to `AP1R3` are undefined at 5
  preemption bits.

These rules were settled from the lockstep and from QEMU's device source
`hw/intc/arm_gicv3_cpuif.c`, which the repository rules allow for a device.
No file under `target/arm` was read (`3d:X1`).

### V12: kvm-unit-tests

`scripts/a64-kvm-unit-tests.py --gicv3 --max-smp N` at the release build
of `5eac46f1`: the tests `gicv3-ipi`, `gicv3-active`, `psci` and `timer` on
QEMU (`gic-version=3,its=off`, `-cpu cortex-a53`) and on vmlab-hv
(`"gic": "v3"`).

| `--max-smp` | Same result lines as QEMU | Differ |
|---|---|---|
| 4 | 4 of 4 | none |
| 16 | 4 of 4 | none |
| 32 | 3 of 4 | `psci`: QEMU fails `psci: cpu-on`, vmlab-hv passes it |

The `its` tests are Y11's.

### The hwref diff for `gic-version=3,its=off`

`scripts/hwref/virt_fwcfg.py` captured three more configurations:
`gicv3-smp4-2g`, `gicv3-smp16-4g` and `gicv3-smp32-4g`
(`docs/hwref/virt-fwcfg/`). `tests/virt_hwref.rs` generates every fw_cfg
file of each byte for byte with the PMU interrupt of QEMU's CPU, and the
product tables differ from them only inside the allow-list (V5: no PMU),
one field per CPU. The test `loader_program_yields_tables_a_guest_can_walk`
walks the tables at 1, 9, 16, 17 and 32 CPUs with a GICv3.

### Boot lockstep to the UEFI shell

`just tcg-a64-boot-lockstep <firmware> 'Shell>' 0 0 <keep> 3`: AAVMF on our
machine beside QEMU's, both with a GICv3, the CPU interface reads of the
pending interrupts led by the leader as the timer reads are, and counted
where they differ. The first run (the host's `/usr/share/AAVMF`) found the
IDbits of `ICC_CTLR_EL1` after 326,233,608 instructions.

The run after the fixes, at commit `4dfda248` with the firmware of
`guest/fetch-firmware.sh aarch64` (Debian's AAVMF, as card C10 ran it):

| | |
|---|---|
| End | our serial log holds `Shell>` |
| Instructions compared | 1,405,550,592, in 2,701 s, all on the JIT |
| CPU differences | 0 |
| Interrupts taken | 883, none of them not pending in our controller |
| Timer, interrupt status and CPU interface reads that differed | 0 |
| Device reads taken from the leader | 8,442 |

Its one device finding is not of the GIC: the PL011 flag register at
0x09000018 reads 0x90 on our side and 0x80 on the leader's, 376 times
(the receive FIFO empty bit, while the leader takes its keys). A run of
the host's `/usr/share/AAVMF` had no CPU difference in 385,812,255
instructions; that firmware prints no boot menu prompt, so the run sends
no key and its leader went idle before a shell.

### Guests at 16 vCPUs

`bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 16 --suite boot
--cpus 0-31` at the release build of `5eac46f1`, one repeat each: the
machine description has no `gic`, so the 16 vCPUs chose the GICv3.

| Template | Agent ready |
|---|---|
| debian-13 | 26.67 s |
| ubuntu-24.04 | 34.01 s |
| fedora-44 | 58.38 s |
| alpine-3.23 | 62.10 s |

The last three ran beside a release build, so their times are no
measurement. Debian's serial log shows `GICv3: 256 SPIs implemented`,
`ITS: No ITS available, not enabling LPIs`, a redistributor found for
each of CPU0 to CPU15, `smp: Brought up 1 node, 16 CPUs`, virtio-blk on
INTx, and the agent started.

### The snapshot tests

`virt::tests::a_snapshot_of_a_gicv3_machine_brings_its_controller_back`
(with the JIT and on the interpreter) saves and loads a GICv3 machine and
compares the controller state; `gicv3::tests::state_survives_a_snapshot_and_a_reset_clears_it`
round-trips the state and refuses another size, the other controller and
a register out of range. `virt::tests::a_gicv3_machine_carries_an_sgi_to_a_cpu_of_the_second_cluster`
boots 17 CPUs, turns on CPU 16 by its affinity and carries an SGI to it
through `ICC_SGI1R_EL1`.

## Open

- **V4.** One lock for the controller. Each interrupt takes it for the
  line, the acknowledge and the end, from any of up to 32 vCPU threads.

## Speed

The card asks for the speed before and after with the pin of #1205. A
machine of up to 8 vCPUs keeps its GICv2 and its interrupt path. What
changed on that path is that the register hook of the core is a closure,
reached only for a register without a row, and that the machine builds its
lines through an enum at assembly.

`bench/run.py --backend vmlab-hv --arch aarch64 --vcpus 4 --repeats 3
--suite boot --guest debian-13` with the pin of #1205 (no `--cpus`), the
`next` base (`e687e7ca`) and this branch (`0e98940c`) in turn, twice each,
on 2026-11-29 between 02:35 and 02:44:

| Build | Boot to agent ready (s) | Median |
|---|---|---|
| base | 30.62, 36.32, 37.82, 59.08, 53.60, 40.37 | 39.10 |
| branch | 40.86, 42.88, 48.37, 38.83, 37.91, 52.15 | 41.87 |

Helios had a load average of 13 to 18 from other cards' builds and VMs
during the run, and the boot MIPS of one build alone moved from 338 to 643
between repeats. The two medians are 7 % apart inside a spread of 93 %
(base) and 38 % (branch): the run shows no difference that the noise does
not explain, and it is not a measurement to hold a regression against. A
quiet host is needed for one.
