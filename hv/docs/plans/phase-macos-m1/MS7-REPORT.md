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
