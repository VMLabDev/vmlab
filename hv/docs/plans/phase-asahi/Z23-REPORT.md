---
slug: phase-asahi-z23
kind: verification
created: 2026-12-07
card: 1691
---

# Z23 of phase asahi: the fork kernel and the 13.5 identity

The verification report of row Z23 of `DESIGN.md` (I11 and the string of
U5, U10, U11). The codes are those of the design. Every number is
*measured* on helios on 2026-12-07 at the commits of the branch
`card-1691` that each section names, unless it says otherwise.

## What the card built

- **The 13.5 identity (U5).** `vmlab-hv-vmm/src/apple.rs`:
  `FIRMWARE_VERSION`, the ADT's `/chosen` `firmware-version` and
  `system-firmware-version`, is `iBoot-8422.141.2` in place of
  `iBoot-7429.61.2`. m1n1 v1.9.9 reads it as macOS 13.5 (`OS FW version:
  13.5 (iBoot-8422.141.2)`) and hands Linux `asahi,os-fw-version = "13.5"`
  in `/chosen`. The unit test of the ADT of Z1 pins the string. E: m1n1,
  Linux.
- **The P7 stage of the fork (I11).** `hv/scripts/asahi-linux.sh` takes
  the stage `z23`: the Asahi fork of Linux (W5) at the tag
  `asahi-7.3.4-2`, GitHub's tarball of the tag pinned by sha256
  (`726c1ba2…7722401`, 270,643,257 bytes), built with clang and ld.lld as
  the other kernels, from `linux-g1.config`, `linux-z5.config` and
  `tests/asahi/linux-z23.config`: the 16K kernel at EL2 with `DRM`,
  `DRM_APPLE`, `APPLE_RTKIT`, `APPLE_MAILBOX`, `IOMMU_SUPPORT`,
  `APPLE_DART` and `APPLE_PMP_REPORT`, which `DRM_APPLE` selects, and no
  Rust. The initramfs is that of G1. Every line of ours holds in the
  resulting configuration (the script's check).
- **The tree of the stage.** The fork's J274 tree with these changes,
  each for a device the machine does not have yet:
  - the aliases `gpu` (Z2's finding) and `dcp` deleted. Without `dcp`
    m1n1's `dt_set_display` reads no carveouts and no `/vram` from the ADT
    (I10), and writes no `apple,firmware-compat`, which is Z24's to show;
  - `status = "disabled"` on the DCP (`/soc/dcp@231c00000`), its mailbox
    (`mbox@231c08000`) and its DART (`iommu@23130c000`);
  - `status = "disabled"` on the GPU's three `/reserved-memory` nodes and
    on four DARTs of absent devices (F1, F2).
- **In the gate.** `hv/scripts/asahi-g1.sh` builds the stage into the
  cache of `ci::hv-gate` (`linux-z23/`, `inputs/linux-z23.macho`), and
  the gate passes it to `s1_apple.rs` as `VMLAB_HV_TEST_APPLE_Z23_LINUX`.
  `just asahi-z23` in `hv/` builds m1n1, the 4K and the 16K Linux of G1,
  U-Boot and the fork, and runs the whole of `s1_apple` on them.

## Findings

- **F1. The fork's tree stops m1n1 v1.9.9 at the GPU's reserved memory
  (U10).** The fork's `t8103.dtsi` has `/reserved-memory/uat-handoff@10`,
  `uat-pagetables@20` and `uat-ttbs@30` with placeholder addresses (0x10,
  0x20, 0x30, size 0), which m1n1 fills in through the alias `gpu`
  (`dt_set_gpu`). With the alias gone, `dt_set_memory` finds the first
  below RAM and not page-aligned and fails:

  ```
  FDT: reserved-memory node uat-handoff@10 not page-aligned, ignoring (10..10)
  Failed to prepare FDT!
  No valid payload found
  Running proxy...
  ```

  m1n1 then sits in its proxy. Disabled, the nodes are skipped
  (`dt_set_memory` skips a node whose status is `disabled`). The GPU's
  cards (GS1-GPU.md) bring the alias back with the GPU.
- **F2. The fork's tree enables four DARTs that the machine has no device
  for (U10).** apple-dart's probe fails with -12 (ENOMEM) on the SIO
  coprocessor's DART (`iommu@235004000`), the scaler's (`iommu@263200000`)
  and the video decoder's (`iommu@269010000`), and takes the SEP's
  (`iommu@2412c0000`) for a DART with `pagesize 1`. They are disabled. The
  DARTs the machine has (the type C ports' four of Z14 and the PCIe ports'
  three of Z21) initialise with page size 0x4000. Why the
  probe fails with -12 and not with an error of the hardware was not
  looked into: the devices are absent either way.
- **F3. Beyond F1 and F2, m1n1 v1.9.9 stops at nothing in the fork's tree
  (U10).** Every other step of `kboot_prepare_dt` that reads a node of the
  fork's tree only logs: `dart: Error getting DART node
  /arm-io/dart-disp0` (the lock of `dart-disp0`, I9, waits for Z24),
  `FDT: sep alias not found`, `FDT: pmp not found`, `ADT: '/arm-io/sio'
  not found`, `FDT: 'isp' not found`, and the missing devices of M4
  (`cio@`, `i2c@`). The SIO node, which the J274 tree enables, has no
  driver in the configuration of the stage.
- **F4. U11: the Asahi installer gives an M1 the 13.5 OS firmware.** The
  installer at `0259acb9` (2026-11-24) lists four OS firmware versions in
  `IPSW_VERSIONS` of `src/main.py`: 12.3.1, 12.3, 13.5 and 14.8.3, the
  last for the M3 machines alone. Without expert mode `choose_ipsw`
  takes the newest of those the machine may use, so a J274 gets 13.5
  (`UniversalMac_13.5_22G74_Restore.ipsw`). 12.3 and 12.3.1 remain for
  expert mode only. The choice of U5 is therefore also what an M1 runs
  today. The installer's own minimum macOS is 13.5 (`MIN_MACOS_VERSION`).
  The string `iBoot-8422.141.2` is the minimum system firmware that the
  installer's table gives for 13.5, and it is m1n1's name of 13.5
  (`src/firmware.c`).
- **F5. The new string changes no boot of G1.** Of m1n1's branches on the
  version, the one on the path of G1 is `cpufreq_fixup_cluster`, which now
  leaves `CLUSTER_PSTATE_UNK_M1` alone (13.5 is above 13.3). The boots of
  G1 below pass with their timings of Z2 and Z5.

## The proofs of the row

### Seam: the fork kernel reaches the shell at EL2 with the DCP node disabled

`the_asahi_fork_kernel_reaches_the_shell_at_el2_with_the_dcp_disabled_under_the_13_5_identity`
(`s1_apple.rs`), a release build at `dd3376c7`, m1n1 v1.9.9 and the fork
at `asahi-7.3.4-2` with 16K pages on `cpu_model = "apple-m1"` at 8 vCPUs:
passed, the shell after 2.8 s. m1n1:

```
OS FW version: 13.5 (iBoot-8422.141.2)
System FW version: 13.5 (iBoot-8422.141.2)
*  Running in EL2
FDT prepared at 0x805914000
```

Linux:

```
[    0.000000] Linux version 7.3.4 (vmlab@helios) (clang version 23.1.4, LLD 23.1.4) #1 SMP PREEMPT Mon Dec  7 11:21:39 AEST 2026
[    0.000000] CPU features: detected: Virtualization Host Extensions
[    0.233332] CPU: All CPU(s) started at EL2
asahi init: 8 CPUs online
```

In the shell: the page size is 16384, `nproc` is 8, and the tree that
Linux got says

```
/sys/firmware/devicetree/base/chosen/asahi,os-fw-version   13.5
/sys/firmware/devicetree/base/chosen/asahi,iboot2-version  iBoot-8422.141.2
dcp@231c00000 disabled
mbox@231c08000 disabled
iommu@23130c000 disabled
```

The drivers `apple-dcp`, `apple-dart` and `apple-mailbox` are registered
and `apple-dcp` has no device bound. The kernel log has no failed probe,
and vmlab-hv's log no undefined register or instruction.

### Seam: the boots of G1 pass unchanged with the new string

`cargo test --release -p vmlab-hv-tests --test s1_apple` at `dd3376c7`
with the inputs of Z1, Z2, Z3 and Z5 from the cache of `ci::hv-gate` on
helios (m1n1, the P4 client, the 4K and the 16K Linux, U-Boot) and the
fork of this card: 26 passed, 0 failed, the boots of other stages skipped
for their inputs. Of them the boots of G1: Z1's banner and proxy (0.1 s)
and P4 through the proxy, Z2's shell at 1, 2 and 8 vCPUs (2.2 s, 2.3 s
and 2.9 s) and the watchdog reboot, Z3's feature line under `apple-m1`
(2.8 s), Z5's 16K Linux at EL2 with the snapshot under load and the
watchdog reboot (2.9 s), the U-Boot
prompt (1.1 s), Z18's GXF calls through the proxy beside them, and the
tests without inputs (the boot stage, the serial
port, the snapshot and reset at EL2, the snapshot from before the PCIe
host).

### Every other Apple boot

The same run with every other input that the cache of `ci::hv-gate` on
helios holds (the stages z6, z8, z11 with its root, z12, z13, z14, z17,
z20 and z21), at `dd3376c7`: 26 passed, 0 failed in 135 s, with only
Z7's and Z9's boots skipped (the gate does not build their inputs). So the
13.5 string changes none of the boots of the later stages either: the
PMU, RTKit, the ANS2 under Linux and U-Boot, the SMC, the type C ports,
the USB and PCIe network functions, the boot framebuffer and KVM. Fedora's
boot of Z16 did not run (its agent build is the gate's).

### Below the seam

`just ci::check` at the last commit runs `vmlab-hv-vmm`'s
`the_adt_of_card_z1_has_what_m1n1_reads_on_its_way_to_the_proxy`, which
pins the string (CHECK).

## Shared interfaces changed

- `vmlab-hv-vmm`: `apple::FIRMWARE_VERSION` is `iBoot-8422.141.2`.

## Open

- The alias `dcp`, the DCP's nodes and `apple,firmware-compat = 13.5.0`
  come back with the DCP's ASC, its DARTs and its memory (Z24).
- The GPU's alias and reserved memory come back with the GPU (GS1-GPU.md,
  GZ2).

## Sources read

W5 at `asahi-7.3.4-2`: `arch/arm64/boot/dts/apple/t8103.dtsi`,
`t8103-jxxx.dtsi` and `t8103-j274.dts` for the nodes, aliases and
reserved memory; `drivers/gpu/drm/apple/Kconfig`,
`drivers/soc/apple/Kconfig` for the options; `dcp.c`, `apple_drv.c`,
`drivers/iommu/apple-dart.c` and `drivers/soc/apple/mailbox.c` for the
driver names. W2, m1n1 v1.9.9: `src/kboot.c` (`kboot_prepare_dt`,
`dt_set_display`, `dt_set_dcp_firmware`, `dt_carveout_reserved_regions`,
`dt_vram_reserved_region`, `dt_set_memory`, `dt_setup_sio`,
`dt_set_acio_tunables`), `src/firmware.c`, `src/cpufreq.c`. The Asahi
installer (`AsahiLinux/asahi-installer`, MIT) at `0259acb9`:
`src/main.py` and `src/bugs.py`, for U11. Read for facts under D3,
nothing copied. No Apple file and no Apple device tree (C2).
