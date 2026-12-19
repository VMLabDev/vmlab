---
slug: phase-macos-m1-ms7
kind: verification
created: 2026-12-18
card: 2765
---

# MS7 of phase macos-m1: the GPU under Apple's driver

The report of stage MS7, a section for each card of the MC17 list in
`DESIGN.md` (the GPU's YC1 to YC11, which are not the display's YC1 to YC9
of MC16). By V6 and MD10 it holds names, counts, sizes, `reg` numbers and
offsets. macOS was not booted for any of it.

## GPU YC2. The GPU's nodes in the user's tree (card #2765)

YA1 and YU2 of MC17: what the tree of 13.5 holds of `/arm-io/sgx` and
`/arm-io/gfx-asc`, what iBoot adds, the fills for it, the check against the
map, and the GPU's model on the macOS path.

### What was read, and how

- **The tree of 13.5 for the J274** (the user's file of the boot set on
  helios). The machine was built with `--paused` from the boot set with
  `gpu = "agx"`, so the boot stage read, filled and checked the tree and no
  guest instruction ran (the serial log is 0 bytes). The filled tree was read
  from guest memory and listed by property name and size, on helios. Before
  this card the fills wrote nothing on the two nodes, so the listing of a
  boot of card #2757 gives the file's own names: that is the first listing
  below. Whether a property has the template flag was not read.
- **The tree of the J293** (the Mac `m1`, a MacBookPro17,1 after iBoot,
  under a later macOS): `ioreg -p IODeviceTree` over ssh, reduced on the Mac
  by a script to names, lengths and relations between values. No address
  and no value of the control loops left the Mac. Marked "read on the J293".

### The two nodes in the tree of 13.5

`sgx` has 52 properties and no child. `gfx-asc` has 13 properties and one
child, `iop-gfx-nub`, with 9.

| Node | Properties, with the length in bytes |
|---|---|
| `sgx` | `AAPL,phandle` 4, `clock-gates` 8, `clock-ids` 4, `compatible` 10, `device_type` 4, `function-mcc_dataset` 8, `gfx-qos` 8, `has-kf` 4, `interrupt-parent` 4, `interrupts` 20, `meta-sw-interrupt` 20, `metal-standard` 4, `name` 4, `opengl-standard` 4, `perf-state-count` 4, `perf-states` 128, `procedural-antialiasing` 0, `product-dram` 4, `reg` 32, and 33 values of the control loops of 4 bytes each (`gpu-avg-power-*` 5, `gpu-fast-die0-*` 5, `gpu-num-perf-states`, `gpu-perf-*` 7, `gpu-power-*` 4, `gpu-ppm-*` 3, `gpu-pwr-*` 7, `gpu-sochot-temp`) |
| `gfx-asc` | `AAPL,phandle` 4, `clock-gates` 4, `clock-ids` 4, `compatible` 15, `device_type` 8, `interrupt-parent` 4, `interrupts` 16, `iommu-parent` 4, `iop-version` 4, `name` 8, `power-gates` 4, `reg` 32, `role` 4 |
| `gfx-asc/iop-gfx-nub` | `AAPL,phandle` 4, `compatible` 19, `coredump-enable` 4, `coredump-rel-privacy-approved` 0, `firmware-name` 4, `name` 12, `no-firmware-service` 0, `power-managed` 5, `shutdown-sleep` 0 |

`reg` of `sgx` has two entries, the first at `0x2_0400_0000`. `reg` of
`gfx-asc` has two, the first at `0x2_0640_0000`. `interrupts` of `gfx-asc`
holds the four numbers 575 to 578. These are the addresses and the
interrupts of the model's map (`asahi:W4`).

### The findings

- **G1. The 13.5 file lacks 19 properties of `sgx` that the J293 has after
  iBoot** (71 there, read on the J293): 16 that name eight regions by
  `-base` and `-size`, of 8 bytes each (`gpu-region`, `gfx-shared-region`,
  `gfx-shared-l2-region`, `gfx-handoff`, `gfx-data`, `gfx-data-shared-ro`,
  `gfx-data-shared-rw`, `rtkit-private-vm-region`), and
  `ttbat-phys-addr-base`, `gptbat-ready` and `perf-state-table-count`, of 4
  bytes each. The other 52 names are the same on both. MC17's YA1 counted
  17 properties of regions: it is 16 and `ttbat-phys-addr-base`.
- **G2. It lacks two properties of `gfx-asc`** (15 there): `segment-names`
  and `segment-ranges`, 64 bytes, two entries of 32.
- **G3. The five regions with memory are the five `GUAT` entries of
  `pmap-io-ranges`** (read on the J293), in this order: `gpu-region` 1
  page, `gfx-shared-region` 16, `gfx-shared-l2-region` 1, `gfx-handoff` 1,
  `gfx-data` 69. Card #2757 had placed these five regions in
  `apple::IbootMemory` with no name. `gfx-data-shared-ro` and
  `gfx-data-shared-rw` hold a base and a size of 0.
  `rtkit-private-vm-region` is no memory: it is the firmware's half of the
  GPU's address space, with the base that T1 ("AGX") gives and a size that
  ends where the kernel's half starts (T2, `agx/__init__.py`).
  `ttbat-phys-addr-base` is the address of `gpu-region` in 16K pages.
- **G4. The two segments** (read on the J293): 19 pages and 69 pages, each
  with the same physical and remapped address, placed one after the other
  from the start of the firmware's address space, the last word 1 for the
  first and 0 for the second. The names are the two that a Mach-O gives its
  code and its data. The second segment is the region `gfx-data`. The first
  is in no entry of `pmap-io-ranges`. The form of an entry is T2's `struct
  adt_segment_ranges` (`src/adt.h`).
- **G5. Not filled, and why.** `gptbat-ready` holds 1 on the J293, and no
  text says what is ready. `perf-state-count` and `perf-states` are zeros in
  the tree that the kernel gets (128 bytes), and the J293 holds a count of
  7, one table (`perf-state-table-count`) and 56 bytes, the form that T2's
  `kboot_gpu.c` reads. The card asks for the regions and the segments, so
  these four stay as the file has them. Whether Apple's driver needs them is
  a line of the trace of the GPU's YC3 (YU3, YU4).
- **G6. V4 holds for the 13.5 tree with the GPU in the map.** With `gpu =
  "agx"` the map has `sgx` and `gfx-asc`, and the boot stage built the
  machine from the user's tree: no difference. The one node of the map that
  the tree lacks is `/arm-io/i2c4`, as before this card.
- **G7. The Mac `m1` has no Python.** The first try to run a Python script
  there asked macOS to install the developer tools, which may have left a
  dialog on its screen. The reads were made with `perl`, and the scripts
  were removed from the Mac.

### What was built

- **The fills V3w and V3x** (`apple/macos_tree.rs`, the rows of `FILLS`
  and the table of `DESIGN.md`). V3w writes 17 properties on `/arm-io/sgx`:
  the base and the size of the five regions of G3 (`GPU_REGIONS`), zeros
  for the two empty regions, the firmware's address space, and
  `ttbat-phys-addr-base`. V3x writes `segment-names` and `segment-ranges`
  on `/arm-io/gfx-asc` (`segment_ranges`). A row writes only where the tree
  has the node, and replaces a value that the tree holds: every address is
  the machine's.
- **The memory.** The five regions are those that `apple::IbootMemory`
  already kept below the panic region and outside `mem_size`. The first
  segment is new there: 19 pages of zeros (`GPU_FIRMWARE_PAGES`), in no
  entry of `pmap-io-ranges`. So `mem_size` of a kernel collection is 19
  pages smaller than before (167 pages kept in place of 148). No Apple
  firmware runs (KX2, ST6): both segments name memory of zeros.
- **`GpuMode::Agx` on the macOS path** (`apple::agx_regions`). Under a
  kernel collection the GPU's model reads its three UAT regions where the
  tree names them: the handoff at `gfx-handoff`, the kernel's tables at
  `gfx-shared-region`, the context table at `gpu-region`. Before, it read
  the regions of the m1n1 path, which lie in memory that the macOS layout
  uses for other things. The tree of our own for a kernel collection with
  no user's tree names the same regions. The m1n1 path is unchanged.
- **The check V4** needed no new code: `apple::model_map` had the two
  nodes for a machine with the GPU. Tests now hold it on the macOS path.
- **The test kernel of MC3** prints the properties of `/arm-io/sgx` and
  `/arm-io/gfx-asc` (`macos-test-kernel.S`, assembled again on helios with
  `llvm-mc`; the old source assembles to the old bytes).

### The proof

- **F1, the fills with a made-up tree** (`apple/macos_tree/tests.rs`):
  `the_gpus_nodes_get_their_regions_and_the_firmwares_segments`,
  `the_table_names_the_gpus_regions_in_the_order_of_the_io_ranges`,
  `the_gpus_nodes_are_checked_against_the_map_where_the_machine_has_the_gpu`,
  and the layout in
  `kernel_collection::tests::the_display_darts_hold_the_tables_that_the_tree_names`.
- **The seam** (`vmlab-hv-tests`, `s1_apple_macos.rs`):
  `the_test_kernel_reads_the_gpus_regions_of_the_user_tree` boots the test
  kernel with `gpu = "agx"` and a made-up tree, and the kernel prints the 17
  and the 2 properties with the machine's addresses, all outside
  `mem_size`. `a_user_tree_with_the_gpu_moved_is_refused_where_the_machine_has_the_gpu`
  is the refusal of V4 by the node's name, and the same tree boots on a
  machine without the GPU.
- **The tree of 13.5 on helios** (manual, the machine paused): 118
  properties written by V3, `sgx` with 69 properties and `gfx-asc` with 15
  after the fills, V4 with no difference (G6).
- **The Linux boots of `gs1:`** (manual, on helios, the release build of
  this card on `renderD129`): the 11 boots of the stage gz22 in
  `s1_apple.rs` that the built kernel of GZ22 serves (the tests named
  `honeykrisp`: the Vulkan triangle with the dEQP smoke case, textures,
  descriptor indexing, sparse binds, layers, samples, spilled attachments,
  the suspended render pass, occlusion queries) pass, 11 of 11. A twelfth
  test of that name skipped itself: its reference picture is not built
  there. The code of the m1n1 path did not change.

### What is open

- The four properties of G5, for the GPU's YC3.
- `/chosen/carveout-memory-map`: on the J293 both segments lie in regions
  that it names. Its row is pending (V3l, MC16).
- What the regions must hold before the driver starts. They are zeros. The
  model writes the handoff when the driver starts the coprocessor, as on
  the m1n1 path. Whether Apple's driver expects tables that iBoot left in
  `gfx-shared-region` is a line of the trace of the GPU's YC3.

## GPU YC3. Apple's GPU driver on the kernel that runs now (card #2802)

YU11 and the start of YA2 of MC17, by the chain rule of the card: each
stop of the GPU's driver fixed in the branch, one commit with a test,
until the time ran out. All runs on helios in `b2802`, as the account
vmlab: the 13.5 boot set with the RAM disk root of MS4, `gpu = "agx"` on
the software Vulkan, 8 vCPUs, 8 GiB, the command line `-v serial=3`. The
console of this kernel has no time stamps: times are host seconds from
the start of vmlab-hv. Names, counts, offsets and host times only.

### YU11: where the kernel meets the driver

- **The boot collection holds the driver.** Its 352 entries include
  `com.apple.AGXG13G`, `com.apple.AGXFirmwareKextG13GRTBuddy`,
  `com.apple.AGXFirmwareKextRTBuddy64`, `com.apple.iokit.IOGPUFamily`
  and `com.apple.driver.RTBuddy` (the names of the `LC_FILESET_ENTRY`
  commands, read from guest RAM). **YU11 is settled: the driver comes from
  the kernel collection, before the root.** No MS5 is needed to meet it.
- **AGXG13G matches `/arm-io/sgx`** and `RTBuddy(GFX)` starts on
  `iop-gfx-nub`. `gfx-asc`'s `iommu-parent` is `/arm-io/mapper-gfx-asc`
  (`iommu-mapper,gfx`), a node with no `reg`.

### The stops

| Stop | What, where, when | Cause | Fix |
|---|---|---|---|
| G1 | Run r1, 300 s: no access to `sgx` or `gfx-asc` at all. `ps_gfx` goes off at 7.6 s. The threads of the RAM at 150 s (run d1, the names of the entries a return address is in): AGXG13G's probe, the start of the JPEG driver, of the ANE interface and of the CLPC sleep in `ApplePMGR` (`IOCommandGate` `sleepGate`) for the whole run | The power manager's coprocessor. `RTBuddy(PMP)` starts and never starts the PMP: the file's `iop-pmp-nub` has no `pre-loaded` and the machine had no PMP. With the flag and a PMP of RTKit alone, the power manager sleeps inside `ApplePMP` after it starts endpoint 0x20: it waits for the firmware's first word there | `apple/pmp.rs` and `Asc::pmp`: RTKit with endpoint 0x20, whose firmware sends `Startup` when the AP starts it and acknowledges `Configure`, `Init1`, `Init2` and 0x100 (T2, `fw/pmp.py`). The machine places it under a kernel collection at `/arm-io/pmp` `reg` 0 on AIC lines 511 to 514. V3ab writes `pre-loaded`. V4 checks the node |
| G2 | Runs w2 to w4, at about 10.7 to 11.6 s: the panic `AGXFirmware::setupConfig(): !!! base_perf_state not valid (3)`, after the driver's first accesses to `sgx` | Open. Not the operating points of `sgx`: with `perf-state-count` 7, `perf-state-table-count` 1 and 56 bytes of our own points in `perf-states` (G5 of GPU YC2) the panic is the same, and with the power manager's `voltage-states9` (8 bytes of zeros in the file) filled the same way it is the same too. Both trials are not committed | Open for YC4: a trace of the loads of the driver's start (the names it reads, as MC6 traced other kexts), and the PMP's shared memory, which the model leaves as the AP wrote it |

What G1 measured beside the fix:

- **The mailbox lines of the PMP.** The tree's `interrupts` of
  `/arm-io/pmp` are 512, 511, 514, 513. Wired in that order to the
  mailbox's four lines (send empty, send not empty, receive empty,
  receive not empty), the kernel reads the receive control without end
  (about 379,000 reads in 90 s) and panics: `RTBuddy(PMP)` "No response
  received ..., PMP not started?". Wired as 511 to 514 in a row, RTKit
  boots in 0.04 s. Mark TR.
- **`pre-loaded` alone, not `running`.** With both flags RTBuddy
  resumes, leaves the CPU running, enables the receive side and waits
  for a message of the coprocessor first; the model has none to send, and
  the same panic follows. With `pre-loaded` alone RTBuddy starts the CPU,
  takes the HELLO and boots RTKit to `ON`, with the service endpoints 1,
  2 and 4.
- **The PMP's conversation (run w1).** `STARTEP` of 0x20 at 0.09 s, the
  model's `Startup`, the AP's `Configure` at 0.13 s, then nothing on 0x20
  before the panic of G2. `ApplePMP: started` is on the console. At the
  panic the AP sends one message of type 0x22 to the crash log endpoint,
  which RTKit's model does not know (one warning).
- **After G1** `ps_gfx` goes on at 10.5 s and AGXG13G reaches `sgx`.

### The trace (TG1, run w3, to the panic of G2)

The model logs the first access of each 16K page of a device, and each
offset of `sgx` that it does not decode once, so the counts are distinct
offsets, not accesses.

| Kind | Distinct | What |
|---|---|---|
| `sgx` pages read first at | 4 | 0xd14000, 0xd04000 (`ID_VERSION`), 0xd01500 (`CORE_MASK_0`), 0xd08000 |
| `sgx` offsets read that the model does not decode | 2 | 0xd14000 and 0xd08000 (read as 0) |
| `sgx` offsets written | 11 | 0xd14000, and the ten words 0xd08000 to 0xd08024; none decoded |
| `gfx-asc` registers | 0 | the driver panics before it starts the coprocessor |
| GPU mailbox messages | 0 | |
| `ps_gfx` | | off at 7.2 to 8.1 s, on at 10.5 to 11.2 s |

The offsets that the open driver never touches (0xd14000, the block
0xd08000 to 0xd08024) are registers that no text read for this card
names (YU3, part).

### The unknowns and the open items of GPU YC2

- **YU3**: in part, the table above. The interrupts of `sgx` were not
  taken (the driver did not reach them).
- **YU4, YU5**: not reached: no device control, no statistics.
- **G5** (the four properties): the operating points of `sgx` do not
  remove G2, as far as tried. `gptbat-ready` was not tried.
- **The V3l row of `carveout-memory-map`** and **what
  `gfx-shared-region` must hold**: not reached. The driver panics in its
  configuration before it starts the GPU's coprocessor.

### What is open for YC4

G2 first: the load trace of `AGXFirmware::setupConfig` by names (MD2
allows a trace of the unmodified guest), and whether the value it checks
comes from the tree, from `sgx` (the block at 0xd08000 reads 0) or from
the power manager and so from the PMP's shared memory, whose three
tables m1n1's client reads after `Configure_Ack`. Then the start of the
coprocessor (YA2 to YA5) as the card planned.

### F5 steps 2 and 6, and one slip

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `7471a41aa`), and both are checked again on the
last commit. **One slip (S1):** a summary of the console's driver lines
printed one line into the worker's session with the start of a build path
of an Apple kext; it went into no file of the repo, no log that left
helios and no report. The tools of the card mask paths since then. No VM
of the card runs after the report, and the RAM dumps are removed from
`b2802`.
