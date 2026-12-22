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

## GPU YC4. From the panic of G2 to `Initialize` (card #2806)

The machine is the one of GPU YC3: the kernel collection of 13.5 with the
RAM disk root, `gpu = "agx"`, 8 vCPUs, 8 GiB, on helios. Times are host
seconds from the start of the process. The console of this boot carries no
time stamps, so no kernel time is given. A count of a run is of that run:
the times move by about a second from run to run.

### The stops

| Stop | Where | What it was | The fix |
|---|---|---|---|
| G2 | the panic of `AGXFirmware::setupConfig`, after `ps_gfx` goes on | the driver reads four names of `sgx` (the list below) and loads the table of operating points. The file of 13.5 holds a count of states that is smaller than the base state that the driver takes when the tree names none | V3ad: our own operating points and their three counts on `sgx` |
| G3 | the panic of `AGXFirmwareKextG13GRTBuddy`, about 12 s | the driver asks the nub of the coprocessor whether iBoot loaded the firmware. With the flag alone, RTBuddy panics in its own load of the firmware, because the nub names no segments | V3ae: `pre-loaded` and the two segment properties on `iop-gfx-nub`, from the model's own regions |
| G4 | a data abort of the kernel in `ml_io_write32`, about 11 s, not in every run | not the GPU driver: see "Other work" | none in this card |
| G5 | no panic: `Initialize` is taken 60 s after the init message | the driver puts `Initialize` into the device control ring before it sends the init message and rings no doorbell for it. The model read the ring on the doorbell only | the model reads the ring when it takes the init message |
| G6 | one warning of the model: a device control message that "the driver does not send" | a timer of the driver, 60 s after its start, sends six messages of type 0x1f, each with the doorbell 0x11 | the type is a row of its own, taken with no effect |

**G2, measured.** The load trace of the driver's start (the `read`
trigger on the names, MD2) shows four names read of `sgx`:
`gpu-num-perf-states`, `perf-state-table-count`, `perf-states` and
`perf-states-sram`. `perf-state-count` is not a name in the collection.
`gpu-perf-base-pstate` is not in the tree, so the base state is the
default that T2 gives. On a J293 with 13.x the node has
`gpu-num-perf-states`, `perf-state-count`, `perf-state-table-count` and
`perf-states`, and has neither `gpu-perf-base-pstate` nor
`perf-states-sram` (names, counts and sizes were read, no value was
kept). The fill writes seven points of our own (`GPU_PERF_STATES`, 8
bytes each, the first is off), the count 7, the table count 1 and the
count of states without the off state, 6.

**G3, measured.** The nub of the J293 has `pre-loaded` (4 bytes),
`segment-names` and `segment-ranges` (64 bytes), and no `running`. With
`pre-loaded` alone the panic moves to RTBuddy's `_attemptFirmwareLoad`.
With the three, RTBuddy prints that it resumes the coprocessor, starts the
model's CPU, the model writes its magic number into the handoff, RTKit
boots, and the kernel prints the model's syslog line.

**G5, measured.** A block trace of the three GPU kexts (run k1) shows
that in the 60 s the driver runs only a poll of 64 blocks once a second,
which goes on afterwards, and that the code that sends the messages is
entered once, from the timeout of an `IOTimerEventSource`. A scratch log
of the ring (run m2) shows the write pointer at 1 when the init message
comes, and no doorbell before the timer. So `Initialize` waited in the
ring. With the fix (run m3) the model takes it with the init message,
0.8 s after the CPU of the coprocessor starts. The timer still fires
60 s later with its six messages, so it is no wait for the firmware.

**G6.** Type 0x1f is past the 27 types that the driver's size check
names. T2 has a message with no name one below it for the firmware
before 13.3, where `Initialize` is one lower too, and its client waits
for nothing but the read pointer. The model consumes it. What the real
firmware does with it is in no text (KX1's third answer: one log line).

### The trace by kind and count (run m3, 200 s, after the fixes)

| Kind | Count | What |
|---|---|---|
| `sgx` offsets read that the model does not decode | 2 | 0xd14000 and 0xd08000, as in YC3 |
| `sgx` offsets written that the model does not decode | 11 | 0xd14000 and the ten words 0xd08000 to 0xd08024 |
| start of the coprocessor's CPU | 1 | 3.1 s, then the magic number in the handoff |
| init message (type 0x81, endpoint 0x20) | 1 | 3.9 s, the init data is read and accepted |
| device control `Initialize` (0x1a) | 1 | 3.9 s, with the init message, no doorbell |
| device control 0x1f | 6 | 63.8 s, in 7 ms |
| doorbell 0x11 (device control) | 6 | one for each message 0x1f |
| other doorbells, firmware control, kick | 0 | |
| messages that the model does not know | 0 | |
| translations made by `IOUnifiedAddressTranslator::doMap` | 37 | run g7, all before the init message |

No panic follows in 200 s, and the boot goes on to launchd as before.

### What was built

- V3ad and V3ae in `macos_tree.rs` with their rows in `DESIGN.md` and a
  test each, and the table's tests for the two classes and for a machine
  without the GPU.
- In `agx.rs`: the ring is read with the init message, and the row for
  type 0x1f. Tests with made-up rings (P3):
  `initialize_in_the_ring_before_the_init_message_is_taken_without_a_doorbell`
  and `the_message_after_initialize_is_taken_with_no_effect`. The test of
  T2's order (ring empty at the init message, then the doorbell) stays.
- The PMP model is not changed: its conversation is the one of YC3
  (`Startup`, `Configure`), and G2 did not come from it.

### Other work, not of this card

- **G4.** In some runs with loud logging of the device pages the kernel
  takes a data abort (a write permission fault at level 3) in
  `ml_io_write32`, called from the xHCI driver behind the PCIe host, and
  the machine resets and boots again. By the guest's own tables the
  address is in the third range of `/arm-io/pmp`, and a read of the same
  address just before went through. It was seen in 3 runs and not in 9
  others, and not with the GPU off. The cause is open. It belongs to the
  USB or PCIe work.
- T2's client of the PMP (`fw/pmp.py`) may carry another licence line
  than `pmp.rs` says for its source. Not checked in this card.

### What is open for YC5

- **The driver's entry in the guest's registry.** Not shown. The boot
  has no user program that reads the registry, and the console prints no
  line of the GPU driver after the firmware line. A trace of
  `IOService::registerService` by the class of its caller would show it.
- **A client.** After `Initialize` the driver sends nothing but the six
  messages of its timer. No user client opens the GPU on the RAM disk
  root, so no queue, no pipe doorbell and no kick was seen (YU4, YU5 are
  still not reached). The next stop needs a boot that reaches
  WindowServer, or a test client.
- **What type 0x1f carries.** Its fields were not read. Six messages and
  six states without the off state may be the same number by chance.
- **The 1 Hz poll** of the driver (64 blocks, 15 equal steps) reads no
  device page of the model. What it looks at is not named.
- **The registers of `sgx` at 0xd14000 and 0xd08000 to 0xd08024** are
  still not decoded (YU3).

### F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `ff5fab02c`), and both are checked again on the
last commit. The J293 was read with `ioreg` for names, counts and sizes.
No value of it is in a commit: the operating points are our own. The
scratch hooks of the measurements (a log of the ring, properties from an
environment variable) lived in an ignored work folder on helios and are
in no commit. No VM of the card runs after the report, and the RAM dumps
and logs are removed from `b2806`.

## GPU YC4b. G7, the 20 s wait of the GPU's coprocessor (card #2829)

The source of the card is Q3 of MC12i (#2825): on `next`, a boot of the
13.5 kernel that lives 29 s of host time panics in a 20 s wait of the
GPU's coprocessor. All runs on helios in `b2829`, as the account vmlab:
8 vCPUs, 8 GiB, `-v serial=3`. Times are host seconds from the start of
vmlab-hv. The console has no time stamps, so no kernel time is given.

### G7, measured

| Stop | Where, when | Cause | Fix |
|---|---|---|---|
| G7 | The panic of `RTBuddy(GFX)::_setManagedStateGated` that no response came in 20 s (the panic of `RTBuddy(PMP)` in GPU YC3, with the name GFX), at 30.6 s (run r1) and 31.3 s (run r2), 20.0 s after the kernel's first accesses to `gfx-asc` | The machine had the GPU's `sgx` and coprocessor only with `gpu = "agx"` in the description. The tree had both nodes in every boot, and the fills of V3w, V3x, V3ad and V3ae wrote the regions, the operating points and `pre-loaded` on the nub without a look at the description. So RTBuddy started a coprocessor that no device stood for | `has_gpu_coprocessor`: every machine under a kernel collection has `sgx` and the GPU's ASC with the firmware model. Without `gpu = "agx"` the firmware has the renderer that draws nothing and opens no host device |

- **Which wait.** RTBuddy's, not the GPU driver's and not the firmware
  model's. RTBuddy starts the coprocessor's CPU and waits for its first
  message, the `HELLO` of RTKit. In run r2 the kernel reads `sgx` at
  11.29 s, touches two offsets of `gfx-asc` at 11.32 s (0x44, the CPU
  control, and 0x8114, the mailbox's control of the receive side), and
  panics at 31.33 s. Both
  addresses are logged as "in the tree's node" (HM2), which is the line
  of an address with no device.
- **Why the boots of #2806 did not meet it.** Not because of the root or
  of what user space does. The boots of #2806 declared `gpu = "agx"`. The
  boots of the MC12 cards declare no GPU. The RAM disk root without a
  declared GPU meets G7 too (runs r1 and r2), and with a declared GPU it
  does not (run g1, 140 s). The card's assumption that a client or a
  power change of user space brings the wait is wrong.
- **Since when.** Since G1 of GPU YC3 (#2802). Before it the GPU driver
  slept in the power manager and never started its coprocessor. The 20 s
  count from the PMP's `Configure`, after which `ps_gfx` goes on.

### The runs

| Run | Tree and root | GPU declared | Result |
|---|---|---|---|
| r1, r2 | `next` at `a68049453`, RAM disk | no | G7 at 30.6 s and 31.3 s |
| g1 | the same | `agx`, software Vulkan | 140 s, no panic. `Initialize` at 12.1 s, the six 0x1f at 71.9 s |
| c1 | the same, the composed disk of that commit | `agx` | no GPU panic. The boot ends at 33.5 s in S22 of MC12 |
| f1 | the fix with `next` at `f47158d3b`, RAM disk | no | **150 s, no panic.** The GPU's CPU starts at 11.1 s, `Initialize` at 12.5 s, the six 0x1f at 72.4 s |
| d1 | the fix with `next` at `f47158d3b`, the disk composed at that tree | no | the boot ends at 18.7 s in S23 of MC12i: the APFS driver refuses an unencrypted data volume. `Initialize` at 10.2 s |
| k1 | d1 on a scratch copy of the disk with the keybags of #2825 (its scratch tool, in no commit), no tree edit | no | **the 20 s wait is passed.** The GPU's CPU starts at 9.8 s, `Initialize` at 10.4 s, the six 0x1f at 70.4 s. The boot ends at 84.7 s in S24 of MC12i: the SEP's system failed to boot at stage 1 |

`next` at `f47158d3b` has #2825, which merged after the workspace of
this card was made. The runs f1, d1 and k1 used a scratch merge of the
branch with it on helios. The merge is in no commit of this branch.

### The chain, and why it ends here

No further stop of the GPU path was met. After `Initialize` the driver
sends only the six messages of its 60 s timer, as in GPU YC4, in every
run above. No client opens the GPU before the boot ends:

- The composed disk ends at S23 (18.7 s), and with the scratch keybags
  at S24 (84.7 s). Both are stops of MC12 (the composer and the SEP
  model), which this card must not touch.
- **"A boot of the composed disk lives past 120 s" is not reached**, and
  cannot be inside this card: S23 ends the boot before the 20 s wait
  could end, and S24 ends it at 84.7 s. What is shown: the RAM disk
  lives 150 s (f1), and the composed disk passes the 29 s of G7 and
  runs to S24 with no GPU panic (k1).
- The next GPU stop needs a boot that reaches a client of the GPU (the
  window server), so it waits for MS5.

### What was built

- `has_gpu_coprocessor` in `apple.rs`. The machine's map (V4) expects
  `/arm-io/sgx` and `/arm-io/gfx-asc` under every kernel collection, and
  the assembly places `sgx` and the GPU's ASC there. The Vulkan renderer
  and its page watch are made only with `gpu = "agx"`. The m1n1 path is
  as before: no GPU without `gpu = "agx"`.
- The test
  `the_gpus_coprocessor_is_in_the_map_of_a_kernel_collection_without_a_declared_gpu`
  (`kernel_collection/tests.rs`): no display in the description, the two
  nodes in the map, the model's ID register on `sgx`, the CPU stopped
  until the kernel's word, and the `HELLO` on the line of a received
  message. The m1n1 path without `gpu` has neither node in the map.
- The seam test of GPU YC2 changes with the fix:
  `a_user_tree_with_the_gpu_moved_is_refused_with_and_without_a_declared_gpu`.
  A user's tree with `sgx` at another address was refused only with
  `gpu = "agx"`. It is refused in both cases now, because the device is
  there in both.
- Three tests of `macos_tree/tests.rs` held the old rule and change
  with it: the made-up tree agrees with the machine with the GPU's two
  nodes, the map of a machine without a declared GPU has `sgx` and
  `gfx-asc`, and the V4 test of GPU YC2 is now
  `the_gpus_nodes_are_checked_against_the_map_with_and_without_a_declared_gpu`.
- The row V3ae of `DESIGN.md` says so.
- `pmp.rs` and `agx.rs` are not changed. The card named them as the place
  of the fix, but G7 is in neither conversation: the coprocessor was
  absent, not silent.

### Seen beside the task

- At a panic the kernel sends the GPU's coprocessor one message of type
  0x22 on the crash log endpoint and then management messages of type
  0xf without end (some 40,000 to 88,000 warnings of RTKit's model in a
  run that stops 8 s after the panic). The warning is not limited to one
  line for each type. It costs log size only.
- The registers of `sgx` at 0xd14000 and 0xd08000 to 0xd08024 are still
  not decoded (YU3), with or without a declared GPU.

### Questions for the operator

- Q1. S23 and S24 of MC12i end every boot of the composed disk before a
  client of the GPU runs. The GPU chain (YC5: a client, queues, the
  first job) can go on only after them. No decision is needed for G7.

### F5 steps 2 and 6, and three slips

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `a68049453`), and both are checked again on
the last commit. No file was taken out of the boot set, and the disks
were copy-on-write copies in `b2829`. **Three slips**, all in the
worker's session and in no file of the repo, no commit and no report:
a result file of #2825 that the worker read for its run setup held three
console lines of the guest, a counting tool of an earlier card printed
one console line, and the panic line of S23 was printed with the name
and line of a source file of the APFS driver. No VM of the
card runs after the report, and the disks and logs are removed from
`b2829`.

## GPU YC4c. S32 with `gpu`: the work of Apple's driver that the firmware model did not decode, and the failed recovery (card #2860)

The source of the card is Q1 O2 of MC12o (#2852): on the composed disk
the GPU driver's recovery fails and the kernel panics at 123 s to 129 s
(S32). All runs on helios in `b2860`, as the account vmlab: the disk
composed at `next` `71cdc96e2` (a copy-on-write copy a boot), 8 vCPUs,
8 GiB, `com2`, `-v serial=3`, and `gpu = "agx"` on the software Vulkan
unless a run says otherwise. Times are host seconds from the start of
vmlab-hv. The console carries no panic line and no time stamps in these
runs, so no kernel time is given. Counts are message types and field
values of the model's protocol, and our model's log lines.

### S32, measured (run g7, before the fixes)

| Host time | What the model saw | What the driver waited for |
|---|---|---|
| 136.63 s | a job whose microsequence the model refused at operation 0x0, after the job's `RetireStamp`; `ChannelError` (`Aborted`) | its stamp, or a recovery |
| 141.63 s | message type 0x85 on endpoint 0x21, which the model did not know (m1n1's `HaltMsg`, Asahi's `MSG_HALT`) | the firmware's halt (see G9) |
| 148.87 s | 0x22 with no type on the crash log endpoint (m1n1's `crash_hard`), unknown to RTKit's model | the crash message on the crash log endpoint |
| 149.38 to 149.87 s | 37,992 management messages of type 0xf with data 0, unknown to RTKit's model | the same |
| after | the panic of S32 (MC12o) | |

So the recovery is not of the GPU's own making: it follows a job the
model refused and a halt request it did not answer. The burst of type
0xf is what the kernel sends while it waits for the crash message: once
0x22 is answered (G10), no message of type 0xf comes in any run (runs
h5, h6, k1 to k8). That is also what YC4b saw at every panic. No text
names type 0xf (Linux's `rtkit.c`, m1n1's `fw/asc/mgmt.py` and the Asahi
docs were read), and the model does not answer it.

### The stops

| Stop | Where, when | Cause | Fix |
|---|---|---|---|
| G8 | g7, 136.63 s: a job refused at operation 0x0 | Apple's driver gives a microsequence a size past its `RetireStamp`. The model walked the whole size. m1n1's `MicroSequence` ends at the end operation (`EndCmd`, 0x18), and its `NopCmd` (0x00) "doesn't exist" | `90ff67b31`: the walk ends after `RetireStamp`. A refused operation names the one before it |
| G8b | h2, 139.02 s: the same job refused again: its timestamp operation's user timestamp pointers are 0 | a pointer of 0 is no place to write | `6b771ee3e`: a pointer of 0 writes nothing. In h2 the driver then sent `RecoverChannel` for the refused job, which the model takes (GZ4) |
| G9 | g7, 141.63 s: type 0x85 on endpoint 0x21, then the recovery 7.2 s later | the model did not halt | `7387720ce`, `6039ff747`: the firmware halts as for a fault (`halt_count` counts each request, `halted` is set), with no event and no job, and goes on at the driver's `resume` or its next kick of a pipe or of the firmware |
| G10 | g7, 148.87 s: 0x22 on the crash log endpoint, then the 0xf burst and the panic | RTKit's model did not crash | `f89a8ab82`: the coprocessor writes a crash log (header, one `Cstr` section of our own words, the end, as Linux's `rtkit-crashlog.c` walks it) into the crash log's buffer, sends the crash message with the buffer's size and address, and answers nothing until its CPU starts again (0x40, the soft crash, the same) |

**G9, measured.** With the halt flags set (run h7), the driver starts no
recovery: the first vertex job is done at 122.14 s (its `Flag` goes
out), the first 0x85 comes at 127.15 s, 5 s later, and then one every
5 s while the GPU is idle (25 in 120 s). The driver clears neither flag
and sets no `resume`. At 243.50 s it kicks the vertex pipe again, and
that job waited behind the halt, so the model now takes a kick as the
end of a requested halt (mark TR). Asahi's `recover` names a request
among the causes of a halt. What 0x85 asks for in Apple's firmware (a
halt, or an idle power-down that the halt flags stand for) is in no
text read for this card.

### The runs

| Run | Build | GPU | End |
|---|---|---|---|
| g1 to g6 | `next` `71cdc96e2` | yes | a panic at 92 s to 119 s before any GPU job; 0x22 at each, and in g6 (stopped 30 s after) 26,115 messages of type 0xf in 0.5 s, then the watchdog's reset |
| g7 | the same | yes | S32: the table above |
| g8 | the same | yes | a panic at 49 s |
| n1 | the same | no | a panic at 102 s |
| h1 to h7 | G8, G8b, the first form of G9, G10 (`f89a8ab82`) | yes | h1: stopped by the harness at 122 s on a trap that was no panic. h2: G8b at 139.02 s and `RecoverChannel`. h3 to h6: a panic at 81 s to 139 s, the 0x22 answered, no type 0xf. **h7: 300 s, no stop**, the first vertex job done |
| k1 to k8 | `6039ff747` (G9 with the wake) | yes | a panic at 110 s to 123 s, before any GPU job; the 0x22 answered, no type 0xf |
| n2, n3 | `6039ff747` | no | a panic at 119 s and 128 s, the same |

### The chain, and why it ends here

- **With `gpu` the boot lives as long as without**: k1 to k8 end at
  110 s to 123 s, n2 and n3 at 119 s and 128 s, all in the same panic,
  in which the GPU's coprocessor gets only the panic-time 0x22. That
  panic is the headless boot's stop of MC12o (watchdogd and the busy
  registry at 104 s to 127 s), which #2858 works on and this card must
  not touch. The panic text was not found in the guest's RAM 0.3 s to
  30 s after the panic trap, and the console has none.
- **The GPU's work comes at 122 s to 139 s**, so only a boot that passes
  that panic reaches it: g7, h2 and h7 of the 23 boots with `gpu`. In h7 the boot lived the
  whole 300 s with `gpu`, ran Apple's first vertex job to its `Flag`, and
  met no GPU stop after G9.
- **YC5** (a first frame from a Metal program of ours) needs the agent,
  and no boot reached the agent. The next GPU stop needs boots past the
  panic of #2858; the chain stops at a stop outside the GPU path.
- **Not done**: the boot that lives as long as the headless boot of
  #2858 cannot be compared, because that boot is not in `next`. The
  comparison above is with this branch's boot without `gpu`, which has
  the GPU's coprocessor all the same (YC4b).

### What was built

- `agx/queue.rs`: the microsequence ends at `RetireStamp`; a timestamp
  pointer of 0 writes nothing; `halt_on_request`, `wake` and the
  requested halt in `QueueState` (a snapshot field with a default).
- `agx.rs`: `MSG_HALT` (0x85) on endpoint 0x21; a kick wakes.
- `rtkit.rs`: `CRASHLOG_REQUEST_HARD` and `_SOFT`, `Phase::Crashed`,
  `crash_log`, and no answer after the crash until the CPU starts again.
- Tests with made-up messages (P3):
  `a_microsequence_ends_at_its_retire_stamp_and_the_rest_of_its_size_is_not_read`,
  `a_timestamp_operation_with_no_user_timestamp_pointers_writes_the_kernels_alone`,
  `a_halt_the_driver_asks_for_lasts_until_its_resume_or_its_next_kick`,
  `a_crash_request_is_answered_with_the_crash_log_and_nothing_after_it`,
  `a_crash_request_before_the_crash_logs_buffer_is_not_answered` and
  `the_crash_log_is_cut_to_its_buffer`.

### Sources read

m1n1 (published): `proxyclient/m1n1/fw/asc/mgmt.py`, `fw/asc/crash.py`
(the crash requests 0x22 and 0x40, the crash message, the log's
sections), `fw/agx/__init__.py` (`HaltMsg` 0x85), `fw/agx/microsequence.py`
(`MicroSequence` ends at 0x18, 0x2b or 0x2c; `NopCmd`),
`fw/agx/initdata.py` (`FWStatus`), `trace/agx.py`. Asahi Linux: `gpu.rs`
(`MSG_HALT`, `recover`), `fw/microseq.rs`, `fw/channels.rs`,
`fw/initdata.rs`, `drivers/soc/apple/rtkit.c`. Linux:
`drivers/soc/apple/rtkit.c` and `rtkit-crashlog.c`. No Apple binary was
read for code, disassembled or patched.

### F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `71cdc96e2`, exit 0), and both are checked
again on the last commit. The composed disk, the run copies and the
logs stayed in `b2860` and are removed at the end. What left helios:
host times, counts, message types and field values of the model's
protocol, our model's log lines, and offsets. No VM of the card runs
after the report. **One slip (S1):** vmlab-hv's own log line for an
Undefined Instruction exception, which carries the guest's instruction
word, was printed into the worker's session for two words, and one of
them went into a worklog entry of the card with the instruction range
it is in. It is in no file of the repo, no commit and this report.

## GPU YC5. A first frame from a Metal program of ours, through `vmlab exec`, and YU12 (card #2867)

All runs on helios in `b2867`, as the account vmlab: the disk composed at
the card's base (a copy-on-write copy a boot), 8 vCPUs, 8 GiB, `com2`,
`gpu = "agx"` on renderD129 (RADV alone, under the lock
`win3d-gpu-AMD1`, at most 30 minutes a hold). Times are host seconds from
the start of vmlab-hv. Our program is `metal.js`, a JavaScript program of
ours run by `osascript -l JavaScript` through the agent's `exec`: a 64x64
`RGBA8Unorm` texture (`MTLPixelFormat` 70; the requeue adds 80,
`BGRA8Unorm`) over a buffer filled with bytes of 0x55, a render pass
whose load action clears it (green), and for the triangle the same pass
with a pipeline of our Metal source drawing one triangle (red on blue),
then the buffer read back in the guest and counted by colour. It prints only
our own words, counts and the bytes of the pixels it reads back. It stays
on helios.

### YU12: Metal with no developer tools

The guest has no Command Line Tools and no Xcode (`swift`, `xcrun` and
`python3` are the stubs), and the agent runs as uid 0. Through the agent's
`exec`, `/usr/bin/osascript -l JavaScript` (the system's scripting bridge)
reaches Metal: `ObjC.import("Metal")`, `MTLCreateSystemDefaultDevice`
through `ObjC.bindFunction` gives a device, `newLibraryWithSource` compiles
our Metal source (61.7 s the first time in a boot, 0.5 s to 31.8 s after),
both functions are found, and `newRenderPipelineState` builds the pipeline
(4.9 s to 9.2 s). Two slips of our own script were fixed on the way: a
`nil` options object (JXA passed `NSNull`, given `MTLCompileOptions` now)
and a `memset` bind (the buffer is made from bytes now).

### The stops

| Stop | Run, host time | What | Cause | Fix |
|---|---|---|---|---|
| G11 | r2, 141.0 s; r6, r8, r9 | the driver halts the GPU 5 s after the first vertex job of the window server, then the crash request and a panic whose line holds "recover" and "GPU" | the fragment pipe channel held a message no doorbell named | `6ae43f349`: the firmware takes every pipe channel at each doorbell, kick and poll |
| G12 | f1 | the fragment job faulted on its attachment | an attachment address that maps in no context | `ff588b607`: only the control stream must map |
| G13 | g3, from 127 s, 411 passes | the end-of-tile Texture word binds descriptors 0 to 22, the model took each as a render target (at most 8) | Apple's driver binds its whole table | `5dfc72ae4`: the targets are the descriptors the end-of-tile program stores into |
| G14 | g3 | a linear render target of 1920 pixels whose stride decodes 16 bytes short | Apple writes the stride less 16, Mesa less 4 | `e469f930c`: the stride is the field and 4, rounded up to 16 bytes |
| G15 | i1, 620.6 s and 647.9 s; m1, 41 and 220 programs | the end-of-tile program refused: a tile offset that is not a constant | the specialised end-of-tile program of Apple's driver moves its offset from a uniform half (`mov r0l, u<n>`) | `9cde4d6e8`: a `mov` of uniform halves the job's USC words fill is a constant, in `tile_stores` and in the translation (`Bindings::uniform_values`) |
| G15b | every boot: the first passes of a process | the generic end-of-tile program of Apple's driver (1,986 instructions, 210 `imgwblk`, the texture slot in a register, the offsets loaded from memory in a loop over the targets) | the model reads stores whose offsets are constants | not fixed: the driver replaces it with its specialised program after a few passes (the window server after 41 passes, ours after 1 to 5), so our script passes up to 20 times |
| G16 | n6, 715 s to 752 s, 8 passes | "the background program: the main at ...: no entry at level 0" | the message named the program's start for a fault of a later page; the cause is the first instruction, a `mov` with bit 46 set, which neither Mesa's `AGX2.xml` (group `unbitop`) nor the applegpu documentation (bits 46 and 47 of `bitop` are "?") names | `b231911e4`: the refusal names why the bytes were no whole program and the page. Bit 46 itself is **not** taken (Q1) |
| G17 | q1 (bit 46 taken in a scratch build), 45 passes | the background program's `st_tile`: "only the invocation's own pixel" | its coordinate is a register (bit 55) with `explicit_coords` (bit 35) clear, the register being the colour it stores; Mesa sets the two bits together (`agx_pack.c`) | `89a0c89bd`: with `explicit_coords` clear the field is not read |
| G18 | s4 (G15 to G17, bit 46 in scratch), 25 passes | the vertex stream of our passes: "a Cull 2 with bits 0x80 of byte 0 set, which no field has" | bit 7 of `Cull 2`, which Mesa's `cmdbuf.xml` does not name (it names bits 5, 9, 12 and 17) | not fixed (Q2) |
| G19 | t1 (bit 46 and `Cull 2` bit 7 in scratch), 36 passes | "a direct draw with the fields of an index buffer" | a draw with no index buffer whose header sets the restart flag, the index size or the high bits of the buffer's address; Mesa leaves them zero | `4312039f5`: with no index buffer present they are not read (a debug line names them) |
| G20 | v2 (the same scratch), 17 passes of the triangle | the fragment shader of our triangle (ours, made by Apple's compiler): `ldimm32` at offset 0 with bit 62 set | the same kind as G16 (Q1) | `dcec22bc0` after Q1 (see "The requeue") |

Every fix has a test with made-up words of our own table (P3):
`a_pipe_message_with_no_doorbell_is_taken_at_the_firmwares_next_look`,
`a_fragment_job_whose_attachment_does_not_map_runs_with_no_fault`,
`the_render_targets_are_the_descriptors_the_end_of_tile_program_stores_into`,
`a_linear_stride_less_4_or_less_16_decodes_to_its_row`,
`a_tile_offset_moved_from_a_known_uniform_half_is_the_stores_offset`,
`an_end_of_tile_store_of_an_offset_from_a_known_uniform_half_translates`,
`a_program_that_runs_into_a_page_that_does_not_map_names_that_page` and
`a_tile_store_whose_coordinate_is_a_register_without_explicit_coords_is_at_its_own_pixel`
and `a_direct_draw_with_index_fields_set_reads_no_index`.

Also seen, not of our passes: the window server's specialised passes stop
at "render target 0: layout 3" (1,801 in i1; Mesa's `cmdbuf.xml` names
layout 3 `Interchange` and gives no memory layout for it),
and compute launches on pipe 2 stop at "a local size of [0, 0, 1]" (40 in
s4) and once at an instruction the table does not know.

### The first frame

**The clear reads back right in the guest** in run v2, on the branch
(G11 to G19) with a scratch build that takes bit 46 of `unbitop` (G16) and
bit 7 of `Cull 2` (G18) as unnamed and unread: pass 1 met the generic
end-of-tile program (G15b), pass 2 completed (command buffer status 4, no
error, 1,554 ms) and all 4,096 pixels read back as 0,255,0,255 (RGBA, the
green of the clear). On the branch alone the clear stops at G16 and no
pass completes. **The triangle does not draw**: every pass stops at G20.
What the model and the renderer did for the completed clear pass: one
vertex job and one fragment job on pipe 1, the end-of-tile program's one
store (offset from a uniform, G15), the background program's one
`st_tile` (G17) and the write-back of the linear target (G14). The
passes before it each ended in a channel error the driver answered with
`RecoverChannel`, and no panic came of them.

Bits 46 of a 6-byte `mov` and 62 of an 8-byte `ldimm32` are each the
second-highest bit of their instruction, and each time on the **first
instruction of a program** (the two background programs listed in q1, the
fragment shader in v2). No other instruction of those listings has it.
That points to a mark of the program's start, not to an operand, but no
public source says so.

### The runs

| Runs | Build | End |
|---|---|---|
| r1 to r10, s1 to s3, f1, g1 to g3, h1, i1 | the earlier part of the card (worklog 10:46 to 11:53) | G11 to G14; i1: the agent, then our passes stopped at G15 |
| j1, j2, k1 to k6, m1 to m3 | the merge of `next` with a refusal that names the offset's writer | panics at 115 s to 236 s (S30, the timing of #2865); m1 gave the end-of-tile listings of G15 |
| n1 to n6 | G15 (`9cde4d6e8`) | n1 to n5: panics at 111 s to 119 s. n6: the agent at 434.5 s, G16 |
| p1, p2 | G16 (`b231911e4`) | p2: the agent at 287.5 s, G16 named |
| q1 | scratch: bit 46 | the agent at 312.6 s, G17 |
| s1 to s4 | G17 (`89a0c89bd`) and the scratch | s1 to s3: panics at 114 s to 170 s; s4: the agent at 362.7 s, G18 |
| t1 | the same, and `Cull 2` bit 7 in scratch | the agent at 326.6 s, G19 |
| u1, v1, v2 | G19 (`4312039f5`) and the scratch | u1: the agent at 345.5 s, then a spinlock-timeout panic at 517.0 s during our first pass; v1: a panic at 109 s; **v2: the agent at 393.9 s, the clear read back right, G20** |

About one boot in three passes the timing panic of #2865 (S30) and reaches
the agent, 287 s to 435 s after the start.

### The chain, and why it ends here

The chain stops at an operator decision. G16, G18 and G20 are encodings
that no public source names: Mesa's `AGX2.xml` and `cmdbuf.xml` at the pin
of GW2 and the applegpu documentation. GD8 and YS3 say such a form is
refused by name, never guessed. The clear completes only when two of them
are taken as unread, which the branch does not do. G15b (the generic
end-of-tile program) is left as a refusal because the driver replaces it.

### Questions for the operator

- **Q1. The second-highest bit of the first instruction (G16, G20).** May
  the decoder take bit 46 of a 6-byte `mov` and bit 62 of an 8-byte
  `ldimm32`, set only on the first instruction of an Apple program, as a
  bit it does not read? O1: yes, for those two instructions, refused
  anywhere but at offset 0, marked TR (recommended: the clear's read-back
  in v2 is the measurement). O2: no, the triangle and the clear stay
  stopped. O3: wait for MD4's reference machine.
- **Q2. Bit 7 of `Cull 2` (G18).** May the model take it as an unread
  bit? O1: yes, marked TR (recommended: with it unread the clear read
  back right). O2: no.

### What was built

- `agx/background.rs`: `uniform_halves`, `tile_stores` with the uniform
  halves (G15), the writer of an offset in the refusal, and the refusal of
  a program that runs into a page that does not map (G16).
- `vmlab-hv-agx` `translate`: `Bindings::uniform_values` (G15), and the
  `st_tile` coordinate field not read without `explicit_coords` (G17).
- `agx/vdm.rs`: the index fields of a direct draw not read (G19).
- `agx/queue.rs`, `agx/target.rs`, `agx/vulkan.rs`: G11 to G14.

### Sources read

Mesa at `mesa-26.3.1` (`fec8830e`) for facts (D3): `src/asahi/isa/AGX2.xml`
(`unbitop`, `st_tile`, `tilecoord`), `src/asahi/compiler/agx_pack.c` (how
`explicit_coords` is packed), `src/asahi/genxml/cmdbuf.xml` (`Cull 2`).
The applegpu documentation (Dougall Johnson, `docs.html`, `bitop`). By YQ1
and YQ2 the decoded listings of the end-of-tile and background programs
of Apple's driver for our passes, and of our triangle's fragment shader,
were read on helios by operation names, operand kinds and register numbers
only; nothing of them is in a commit or in this report beyond names and
counts. No Apple binary was disassembled or patched.

### The requeue: Q1 and Q2 answered, the first frame on the branch

The operator answered on 2026-12-20: Q1 = O1 (take bit 46 of a 6-byte
`mov` and bit 62 of an 8-byte `ldimm32` on the first instruction of a
program only) and Q2 = O1 (ignore bit 7 of `Cull 2`), in commits bit
positions only, each with a test that names where it was seen, marked
TR. The branch merged `next` (`172d3951b`) and took both:

- `dcec22bc0` (Q1, G16 and G20): `isa::Spec::first_only`, a bit the
  decoder takes unread at offset 0 of a part and refuses anywhere else,
  on `mov` (bit 46) and `ldimm32` (bit 62). Test
  `the_unnamed_bit_of_a_programs_first_mov_or_ldimm32_is_taken_there_only`
  (our own words: the table's `mov r0, u2` and `ldimm $r0, 65535` with
  that bit set, refused after another instruction, bit 47 still refused).
- `2d13d8015` (Q2, G18): `cmdbuf::UNREAD`, the list of bits no public
  source names that the reader takes unread, with `Cull 2` bit 7 its one
  entry; the per-structure check of `cmdbuf_tests.rs` expects exactly
  those to pass. Test `bit_7_of_cull_2_is_taken_unread`.

The runs, on the disk composed at `2d13d8015`, the same machine and
script, the four jobs one after another in one boot:

| Run | Build | End |
|---|---|---|
| w1 | `2d13d8015` alone, no scratch | the agent at 198.4 s; clear and triangle read back right (below); the two `blit` jobs: every pass ended in status 5, no pixel written |
| x1, y1 | the same with a scratch log (PBE fields, end-of-tile stores; y: program listings by name) | timing panics at 100.9 s and 114.0 s (#2865's S30) |
| x2 | as x1 | the agent at 354.8 s; w1 again |
| y2 | as y1, jobs for `RGBA8Unorm` and `BGRA8Unorm` | the agent at 391.0 s, no panic; both formats right |

**The clear and the triangle read back right in the guest, on the
branch with no scratch build.** In each linear job pass 1 meets G15b
(status 5, error 2) and pass 2 completes (status 4, no error):

| Job | Pass 2 read back (bytes in memory order, by count of 4,096) |
|---|---|
| clear, `RGBA8Unorm` (w1, x2) | 4,096 of 0,255,0,255: green |
| triangle, `RGBA8Unorm` (w1, x2, y2) | 3,584 of 0,0,255,255 (blue, the clear) and 512 of 255,0,0,255 (red, the fragment) |
| clear, `BGRA8Unorm` (y2) | 4,096 of 0,255,0,255: green |
| triangle, `BGRA8Unorm` (y2) | 3,584 of 255,0,0,255 (blue) and 512 of 0,0,255,255 (red) |

512 pixels is the area of our triangle (vertices at x = -0.5 and 0.5,
y = -0.5 and 0.5 in clip space, on 64 by 64 pixels: 32 by 32 halved).
At first the triangle looked as if red and blue were swapped; that was
our own misreading: format 70 is `RGBA8Unorm`, not `BGRA8Unorm`, and the
y2 jobs with 80 show the model writes both orders right. The scratch
log of y2 agrees: our RGBA target is a linear PBE of `R8G8B8A8`,
`unorm`, swizzle identity; the window server's BGRA targets have the
swizzle 2, 1, 0, 3; our fragment shader (Apple's compiler) loads four
immediates and stores them with one `st_tile` in `u8norm`, red in `x`.

What the model and the renderer did for one completed triangle pass
(y2, 652.6 s to 657.9 s): 1 vertex job and 1 fragment job on pipe 1, 1
direct draw of 3 vertices with its index fields not read (G19), 1
render on the host, the end-of-tile program's one store `u8norm` at
offset 0 (G15) and the write-back of the linear target (G14). Pass 1
before it: 1 channel error of the renderer (G15b) answered with
`RecoverChannel`.

### The stops after the requeue

| Stop | Run, host time | What | Kind |
|---|---|---|---|
| G15b | every job, pass 1; y2 588.7 s | the generic end-of-tile program (loads its offsets from memory in a loop) | open, a change of the model's reading of the end-of-tile program, not a decision. In y2 the driver answered the error and still reported the clear's pass 1 complete (status 4) with no pixel written, so a pass that meets it can look done |
| G22 | y2, 217 s on, 11,665 refusals (window server) | "render target 0: layout 3": a PBE of layout 3, compressed, with its extended word, swizzle 2, 1, 0, 3, `R8G8B8A8`, 1920 by 1080 | an operator decision (Q3) |

G21 (red and blue swapped) is withdrawn: our misreading of format 70,
above. Q3 asks what G22 needs. Mesa's `cmdbuf.xml` names layout 3
`Interchange`, and neither Mesa's `ail` nor the applegpu documentation
gives its memory layout or its compression. The window server renders
into it, and on hardware the display reads it; here both the GPU and the
display are models of ours.

- **Q3. Layout 3 (`Interchange`) of a render target and a texture
  (G22).** O1: treat it as a layout of the model's own, the GPU-tiled
  layout with its compression metadata written as "uncompressed", in the
  GPU model and in the display model alike, marked TR. It needs no Apple
  data, holds only while no guest code reads those bytes but the GPU and
  the display, and is the shortest way to the login window
  (recommended). O2: keep refusing it, and wait for a public description
  or MD4's reference machine. O3: a measurement first on helios: what the
  window server's surfaces of layout 3 hold in their extended word and
  who reads them (names and sizes only), then O1 or O2.

The chain stops at Q3 for the window server. For our own passes the next
stop is G15b, which the driver works around for us by giving its
specialised program on pass 2.

### F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (`apple-assets-before.log`, exit 0), and both are checked
again on the last commit. For the requeue: before on `2d13d8015`
(`apple-assets-before2.log`, exit 0, porcelain 0). The composed disk, the run copies and the logs
stayed in `b2867` and are removed at the end. What left helios: host
times, counts, our model's refusal lines, operation names, operand kinds,
register numbers, bit numbers and offsets, and the bytes of the pixels
our program read back. No VM of the card runs after the report.

## GPU YC1. The window server and loginwindow on the MS5 boot, with no GPU and with `gpu` (card #2875)

All runs on helios in `b2875`, as the account vmlab: the disk composed at
`next` `993602526` (a copy-on-write copy a boot), 8 vCPUs, 8 GiB, `com2`,
`-v serial=3`, the display `apple-boot-fb` with the 36 callbacks of
#2828 (`dcp_callbacks`), one boot at a time unless a row says otherwise.
The agent's client is the scratch client of MS5 (vmlab's agent frames on
`agent.sock`), which ran `ps`, `launchctl print`, `ioreg` by class, and
`log show` by process; the outputs stayed on helios and only counts,
process names, class names and launchd's own field names left it. The
frames were taken through vmlab-hv's frame protocol on `display.sock`
with the work tool of #2828 and stayed on helios. `vmlab exec` through a
lab daemon was not used: that is MC15. Times are host seconds from the
start of vmlab-hv. The console has no time stamps, so no kernel time is
given. No Apple binary was read, disassembled or patched, and no setting
turns a check of the guest off.

### The result in short

- **R1. Without a GPU the window server cannot run.** With no `sgx` node
  (no `gpu`, MQ4) the window server starts, opens the framebuffer
  service, logs a line with the words Metal and device and exits (read
  as no Metal device: the line's text was not brought off helios), and
  launchd starts it again
  every 35 s: 6 to 7 launches by 240 s, launchd's `successive crashes` 4
  to 6. No swap call reaches IOMFB and the frame source shows the boot
  framebuffer to the end. The system stays up (no panic to 554 s) and
  loginwindow runs.
- **R2. With `gpu` the window server stays up and drives the GPU.** On
  the GPU model as #2867 leaves it, one launch of the window server
  lives for the whole run and submits about 3,575 jobs a minute. Each
  one ends in a channel error of the model's renderer (render target 0,
  layout 3, #2867's open G20) and a `RecoverChannel`. No frame completes,
  so no swap call reaches IOMFB, and the frame source shows the boot
  framebuffer.
- **R3. The path to the login window is the MS7 path** (YP1, YU1,
  MU16). The window server has no path without the GPU on this boot
  (R1), and with it the next stop is in the GPU's renderer, not in the
  display (R2). The next card toward YC10 is the one that answers
  #2867's Q1 and G20, the render target layout 3 of the renderer.
- **R4. Two endpoints of #2828's list stop the boot of the composed
  disk** (stop W1, open). With `dpdev` or `hdcp` in `apple_dcp_endpoints`
  every boot ends at the registry's busy timeout. The two cases were
  measured with the five endpoints that boot (below).

### The stops

| Stop | What | Where | Host time | State |
|---|---|---|---|---|
| S30, S31 | The registry's busy timeout, before the agent | every boot with the full endpoint list of #2828: 0 of 45 (a1 to k9, two to four boots at a time and alone, with and without `gpu`) | 104.3 s to 152.4 s | Not timing: the lists cause it (W1) |
| W1 | The `dpdev` endpoint: the kernel sends one entry of type 7, category command, sub type `0xc0` (a service call, 0/13, 30 bytes), which the model does not answer, and the registry stays busy | `afk.rs`, an endpoint with no service of ours | the entry at 9.2 s, the panic at 97.9 s to 117 s | Open. Three answers were tried in a scratch build: the reply of a command with the EPIC error (v1), the return code alone (v2), the call answered with return code 0 and its data echoed (v3). Each made the kernel take a data abort at 11.4 s to 11.9 s. No open text names type 7 (m1n1's `fw/afk/epic.py` has 0, 3, 4 and 8). No commit |
| W1b | The `hdcp` endpoint alone: the same panic, and the model logs only its start (no entry comes) | `afk.rs` | 115.2 s (m5) | Open, not measured further |
| G21 | With `gpu` on `next`: the GPU driver's recovery panic (the words GPU, recover, stop) after the model's halt at the driver's request | the first vertex job done at 108.6 s, the halt (0x85) at 113.6 s, the crash request at 125.6 s | 121.5 s to 125.8 s (q1 to q3) | Not seen on #2867's build (r1). Not of this card |
| G20 | Every job of the window server ends in a channel error of the renderer: render target 0, layout 3 | the GPU model of #2867 | from 182.2 s on, 33,170 in 562 s | #2867, Q1 to the operator |

The bisection of the endpoint list, alone, 180 s each: `dpavctrl` alone
passes (w3), `dpdev` alone panics at 97.9 s (w4), the list less `dpdev`
panics (m1), less `dpdev`, `av` and `dptxport` panics (m2), `test`,
`dcpexpert`, `dcpav-power` and `dpsac` pass (m3), `hdcp`,
`cb-ap-to-dcp-service` and `remotealloc` panic (m4), `hdcp` alone panics
(m5). The callbacks alone pass (z2). Whether `av`, `dptxport`,
`cb-ap-to-dcp-service` and `remotealloc` stop the boot was not split. In
#2828 the restore tool on the RAM disk did not wait on the registry, which
is why the list did not stop it there.

### Case A: no GPU (task 1)

Run n1: the display, the 36 callbacks, the endpoints `test`,
`dcpexpert`, `dpavctrl`, `dcpav-power` and `dpsac`, no `gpu`, so no
`sgx` and no `gfx-asc` in the tree. The controls x1 (no display, no
lists: the machine of MS5), y1 (the display, no lists) and z2 (the
display, the callbacks only) measured the same in every row.

| What | n1 |
|---|---|
| The agent answers | 246 s |
| The window server | running, but launchd's `runs` 6 and `successive crashes` 5 at 252 s; its log has 7 launches of 35 s each |
| What it logs, each launch | about 147 lines: 11 errors and 2 faults, among them errors of its display subsystem with the word display, one error of its render subsystem with the word unable, and a line with the words Metal and device just before its end. No crash report file is written |
| loginwindow | one launch, from about 37 s to the end |
| The registry | 2 `AppleCLCD2` (`dcp`, `dcpext`), 4 `IOMobileFramebufferUserClient`, 1 `IOSurfaceRoot`, no entry under `IOAccelerator` |
| IOMFB in the model's log | `A401` and `A000` at 10.4 s. Then on each DCP, to 554 s: `A034` 182, `A413` 28, `A438` 15, `A426` 14, `A449` 14 (once per launch of the window server, about). No `A407` or other swap call, 0 swaps |
| The frame source | 1024 by 768, the boot framebuffer with the kernel's console, 2 colours, at 20 s, 248 s, 308 s and 428 s |
| The end | no panic to 554 s, stopped by the harness |

So the window server reaches the display driver (it opens the
framebuffer's user clients and reads the display's state on each
launch) and gives up on the GPU before it draws. The display has nothing
to do with its exit: x1, with no display declared, measures the same.

### Case B: `gpu` (task 2)

On `next` no boot with `gpu` reached the window server: q1 to q3 ended
at G21 (above). The card asks for the boot as #2860 and #2867 leave it,
and #2867 is blocked and not in `next`, so run r1 is a scratch build of
`card-2867` (`df31ff72a`) as a measurement aid, in no commit: `gpu =
"agx"` on the software Vulkan, the same display lists.

| What | r1 |
|---|---|
| The agent answers | 317 s |
| The window server | running, launchd's `runs` 2; the launch measured is 3:46 old at about 364 s and 8:50 old at about 667 s, so it starts at about 137 s and stays up |
| Metal's compiler service | 2 processes from about 177 s |
| loginwindow | one launch from about 38 s, 43 lines, among them one that names the window server |
| The registry | the GPU driver's accelerator under `IOAccelerator` (1 entry), 2 `AppleCLCD2`, 4 `IOMobileFramebufferUserClient`, 1 `IOSurfaceRoot` |
| What the window server logs | 6,000 lines in 40 s (the tail that was read): 4,192 errors, in pairs, a line with the words Metal and abort and an error of its display subsystem with the words fail and Error |
| What the GPU model sees | Initialize at 10.5 s; the first vertex job at 182.2 s; then 32,463 vertex jobs done and 33,170 channel errors of the renderer to 744.1 s, about 3,575 a minute, all but one "render target 0: layout 3" (one "a Texture word of render targets 0 to 22", the first), each followed by `RecoverChannel` and the next job |
| IOMFB in the model's log | `A401`, `A000` at 10.4 s; `A034` 26, `A413` 4, `A438` 3, `A426` 2, `A449` 2: one launch. No swap call, 0 swaps |
| The frame source | the boot framebuffer, 2 colours, at 20 s, 318 s, 378 s and 498 s |
| The end | no panic to 744 s, stopped by the harness |

The GPU model is all that the window server waits on in r1: its command
buffers are aborted because the renderer refuses every pass at its
render target, and it starts the next one at once. Nothing reaches the
display, so the display's path (MS6) is not in question yet.

### The path to the login window (YC10)

**The MS7 path.** YP1 asked whether YC1 would show that the login window
needs only MS6. It does not: without the GPU's nodes the window server
exits after its line about the Metal device every 35 s and draws nothing, on a machine
with a display and without one alike (MU16: a headless system keeps
loginwindow and the agent up, with the window server in a restart loop).
With the GPU the window server stays up and its first stop is G20 in the
GPU's renderer. The next card toward YC10 is #2867's Q1 and G20 (the
render target layout 3), then the first swap of the window server
through IOMFB. W1 (the `dpdev` and `hdcp` endpoints on the composed disk)
must be answered before the full endpoint list of #2828 can be the
display of a macOS machine.

### The runs

| Run | Machine | End |
|---|---|---|
| a1, b1, c1 to c12, g1 to g12, d1 to d5, h1 to h5, k1 to k9 | the full lists of #2828; with and without `gpu`; 2 to 4 at a time, then alone (k) | the busy timeout at 104.3 s to 152.4 s, all 45 |
| x1, y1, z2 | no display; the display; the display and the callbacks | the agent at 233 s, 206 s and 225 s, no panic |
| z1, w1, w2, w4, m1, m2, m4, m5 | endpoint lists with `dpdev` or `hdcp` | the busy timeout at 97.9 s to 117.2 s |
| w3, m3 | `dpavctrl`; four endpoints with no entry | no panic to 180 s |
| v1 to v3 | the full lists, scratch answers to type 7 | a kernel data abort at 11.4 s to 11.9 s |
| n1 | case A | the agent at 246 s, no panic to 554 s |
| p1 | case B on `next`, beside n1 | the busy timeout at 103.9 s |
| q1 to q3 | case B on `next`, alone | G21 at 121.5 s to 125.8 s |
| r1 | case B on #2867's build | the agent at 317 s, no panic to 744 s |

Of the boots with the five endpoints that boot, alone, n1 and r1 passed
on the first boot. Two boots at a time or more slowed every boot, the
panics came later (up to 152 s) but none passed.

### Sources read

`MS5-REPORT.md` (MS5, MS5b), `MS6-REPORT.md` (YC8), `MC6-REPORT.md`
(MC7h), this report (YC4c), the worklog of #2867, `DESIGN.md` (YC1,
YP1, YU1, MU16, YA13), `afk.rs`, `iomfb.rs`. m1n1 (published):
`proxyclient/m1n1/fw/afk/epic.py` (the EPIC types). No Apple binary was
read for code, disassembled or patched.

### F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `993602526`, exit 0), and both are checked
again on the last commit. The composed disk, the run copies, the frames
and the logs stayed in `b2875` and are removed at the end. What left
helios: host times, counts, process names, class names, launchd's field
names and values, which words of a list a log line or a panic line holds,
and the model's own log lines. No VM of the card runs after the report.

## GPU YC6. Render target layout 3 (`Interchange`) as a layout of our own, Q3 = O1 (card #2892)

### The decision

Stop G22 of YC5: with `gpu` and the display, the window server renders
into a PBE of layout 3 (`Interchange`), compressed, with its extended
word, swizzle 2, 1, 0, 3, `R8G8B8A8`, 1920 by 1080, and the model refused
every one. The operator's answer to Q3 is O1 (technical order, no Apple
data): layout 3 is a layout of the model's own, the GPU-tiled layout with
its compression metadata written as "uncompressed", in the GPU model and
the display model alike, marked TR. It holds only while nothing but the
GPU model and the display model reads those bytes.

### What was built

- `58d1c34de`: `miptree::tiling_of` gives the tiling of a descriptor's
  `Layout`, with 3 the GPU-tiled one. The render target PBE
  (`target.rs`), the written image (`image.rs`) and the texture
  (`texture.rs`) take it. A compressed target of layout 3 is the compressed
  GPU-tiled target of GZ28b: its metadata at the extended word, every tile
  of the rendered level marked uncompressed after the store. The swizzle is
  read as for layout 2. The guard is `agx/interchange.rs`. The guest CPU's
  reads cannot be seen by the model. What it can see is a linear or
  twiddled descriptor whose first layer lies in a layout 3 surface it has
  decoded (the last 64 kept): such a reader is counted and logged at the
  first and every power of ten. The layout 3 descriptors are counted and
  logged the same way. Tests (made-up sizes and addresses, our own
  encoders): `a_render_target_of_layout_3_is_stored_gpu_tiled_with_its_swizzle_and_marked_uncompressed`,
  `a_texture_of_layout_3_loads_the_gpu_tiled_layout_with_its_swizzle`,
  `a_linear_reader_of_a_layout_3_surface_is_counted`, and
  `the_gpu_tiled_layout_of_a_1080p_surface_spans_the_interchange_texels`.
  The last one checks the size of G22's surface: at 1920 by 1080 of 4
  bytes the GPU-tiled layout spans 30 by 17 pages, the same 8,355,840
  bytes as the 120 by 68 tiles of 16 by 16 that Asahi Linux's
  `apple_get_ix_layout` (`drivers/gpu/drm/apple/plane.c`) puts before the
  metadata. Its metadata is 131,072 bytes, the same as that function's
  `meta_size`. So the model writes no byte past the window server's
  surface. Before this card, `texture_refusals` and
  `what_a_written_image_cannot_be_is_refused_by_name` expected layout 3 to
  be refused. They now expect it to decode as layout 2 does.
- `245ef3ddc`: the display model (`iomfb/scanout.rs`) reads the address
  format of the surface's first plane (`dcp_plane_info.address_fmt` when
  `has_planes` is set, the layouts of `dcp_surface` and `dcp_addr_fmt` in
  Asahi Linux's `iomfb_plane.h`). Format 3 (GPU tiled) and 5 (interchange)
  are read in the GPU model's GPU-tiled layout, the whole surface through
  `disp0_dart`, and the metadata is not read. Linear (0) stays as before.
  Twiddled (2) shows nothing, with one warning. Test
  `a_tiled_surface_is_scanned_out_in_the_gpu_models_layout`: a 96 by 70
  BGRA surface stored by the GPU model's target is composed right for
  formats 3 and 5, survives a swap request's encoding there and back, and
  warns for format 2 and for a surface past what the DART maps.
- `b47457240`: rustfmt and clippy.

### The end run

On helios in `b2892`, as the account vmlab, alone: the disk
composed at `b47457240` (the checker accepted it, a copy-on-write copy a
boot), 8 vCPUs, 8 GiB, `com2`, `-v serial=3`, `gpu = "agx"` with software
rendering, the display `apple-boot-fb` with the 36 callbacks of #2828 and
the five endpoints that boot (YC1), up to 600 s. The agent client of YC1
ran `ps`, `launchctl print`, `ioreg` by class and `log show` of the window
server. Only counts and words of a list left helios. Times are host
seconds from the start of vmlab-hv.

| Run | End |
|---|---|
| a1 | the registry's busy timeout at 153.0 s (S30) |
| a2 | the agent at 321.6 s, no panic to 600.4 s |

What a2 measured:

| What | a2 |
|---|---|
| Layout 3 | **taken**: more than 1,000 render targets of layout 3 decoded from 155.3 s (the guard logs at 1, 10, 100 and 1,000), and no reader of another layout counted. G22 is gone |
| The GPU model | 1,358 vertex jobs, from 154.9 s to 257.1 s. 1,357 of them end in a channel error of the renderer, each answered with `RecoverChannel`. No job after 257.1 s |
| The refusals | G23 695 times (155.4 s to 167.5 s). G24 611 times (246.8 s to 257.1 s). G15b 52 times. "`iterproj`: `kill`" in a fragment shader 3 times (155.3 s) |
| The window server | launchd's `runs` 2, state running. The second launch starts at about 205 s and is still up at about 461 s. Its log has 1,356 groups of lines with the words Metal, abort and error, then fail and Error, then display, GPU, restart and recover: one group a failed job. After the last group it logs 10 lines and nothing about the GPU |
| loginwindow | one launch, from about 78 s to the end |
| IOMFB | the calls of a window server's launch (`A034` and the others of YC1), no swap request (`A407`, `A408`), 0 swaps |
| The frame source | 1024 by 768, the boot framebuffer, 2 colours, at 20 s, 330 s, 390 s and 510 s |

**The window server does not swap yet.** Every pass it submits now gets
past its render target and stops in the renderer at a program of Apple's
driver.

### The stops

| Stop | What | Kind |
|---|---|---|
| G22 | the render target of layout 3 | fixed by O1 (above) |
| G23 | the background program of the window server's passes: `st_tile` at offset 0x2d4 with bit 23 set, which the table does not know. Bits 16 to 21 and 55 are the tile coordinate, 22 the samples and 24 to 27 the format (Mesa's `AGX2.xml`), and no public source names bit 23 | an operator decision (Q4) |
| G24 | the background program of the second launch: `smpf` at offset 0x40 with its `kill` flag (bit 69) set. Mesa's table names the flag. Mesa's compiler never sets it, and no public source gives what it does | an operator decision (Q4) |
| G15b | the generic end-of-tile program (YC5) | open, as in YC5. 52 of 1,357 errors, so it does not block the window server's frames |

G23 and G24 are of the kind of G16, G18 and G20. GD8 and YS3 say such a
form is refused by name and never guessed. The chain stops here for an
operator decision.

- **Q4. Bit 23 of `st_tile` (G23) and the `kill` flag of `smpf` (G24)
  in Apple's background programs.** O1: take bit 23 of `st_tile` as
  unread, as Q1 did for bit 46 of `mov`, marked TR. Treat `smpf` with
  `kill` as `smpf` without it in a background program only. A background
  program writes every pixel of the tile once, so the kill can drop a
  pixel only where the clear would overwrite it. Also marked TR, and
  refused in any other program (recommended: the shortest path to a swap,
  measured by the next run). O2: keep refusing both, and wait for a public
  description or MD4's reference machine. O3: first a measurement on
  helios: how many of the window server's background programs hold each
  form, and whether the passes that do not hold them complete. Then O1 or
  O2.

The display path of the swap (task 2) is covered by its test only: no
swap came in a2, so the scan-out of a layout 3 surface was not seen live.

### Sources read

Asahi Linux (`asahi` branch, GPL-2.0-only OR MIT):
`drivers/gpu/drm/apple/iomfb_plane.h` (`dcp_surface`, `dcp_plane_info`,
`dcp_compression_info`, `dcp_addr_fmt`, `dcp_compression_type`) and
`plane.c` (`apple_get_ix_layout`: the interchange layout's tiles of 16 by
16, its row stride, the metadata after the texels and its size).
Read for facts under D3. Nothing was copied. Mesa at `mesa-26.3.1` as in
YC5 (`AGX2.xml`, `cmdbuf.xml`). No Apple binary was read, disassembled or
patched.

### F5 steps 2 and 6, and one slip

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `b47457240`, `apple-assets-before.log`, exit 0).
Both are checked again on the last commit. The composed disk, the run
copies, the frames and the logs stayed in `b2892` and are removed at the
end. What left helios: host times, counts, our model's refusal lines (op
names, bit numbers and offsets), IOMFB selector names, which words of a
list a log line holds, and the frame source's size and colour count.
**A slip:** one command printed the last 5 lines of the model's log
into the session. One of those lines is the model's listing of a refused
background program, and its first three instructions came with their
words, operation names and register numbers. They went into the session
only. They are in no commit, no report and no file off helios. The later
commands of the card filter the log by message kind. No VM of the card
runs after the report.

## GPU YC7. The generic end-of-tile program run as a program (G15b, card #2897)

### The change

Stop G15b of YC5: Apple's driver first gives each process a generic
end-of-tile program. It loads the tile offset and the texture state slot
of each render target from memory, in a loop over the targets, and stores
through a texture slot held in a register. `background::tile_stores`
reads only stores whose offset is a constant loaded before them, so pass
1 of each process ended in a channel error. MS7 named it a change of the
model's reading, not a decision.

The model now runs such a program for one thread (`agx/eot.rs`), when the
constant reading refuses it: the register file, the uniform halves the
job's uniform words fill (the preamble's `uniform_store`s on top), `load`
from the job's memory, `if`, `else`, `while` and `pop_exec` on `r0l`,
`jmp_any` and `jmp_none`, and `stop`. Each `imgwblk` it reaches is a store
with the offset and the slot its registers hold there. What each
instruction computes is what the translation of `vmlab-hv-agx` computes
for it (`translate/alu.rs`, `flow.rs`, `vertex.rs`'s `load`), from the
applegpu documentation and Mesa's `AGX2.xml`. A value the thread cannot
know before it runs (a special register, a float result, a uniform half
no word fills) is unknown. A branch, an address, a tile offset or a slot
that reads one is refused by name, with the instruction that wrote it and
where it came from. An instruction that writes anything but registers,
and a jump other than `jmp_any` and `jmp_none`, is refused by name. The
tilebuffer, the render targets of the job (`stored_slots`) and the check
of `end_of_tile` take the stores the run reaches. `end_of_tile` checks
each target stored once, from the offset the tilebuffer gives it, into its
own slot.

- `6fe92b908`: the run, with tests of our own program in the form of G15b
  (written from the table's fields by a test encoder, decoded and checked
  in the test): `the_generic_end_of_tile_program_runs_as_a_program_and_stores_both_targets`
  (a table of two targets, offsets 0 and 4, slots 0 and 1, read in a
  loop, the slot in a register; the constant reading refuses it and names
  the `load`), `a_run_of_the_generic_end_of_tile_program_refuses_what_it_cannot_know`,
  and the render test
  `the_generic_end_of_tile_program_stores_both_targets_from_offsets_it_loads`:
  the driver's render job of two targets (RGBA8 linear, BGRA8 GPU-tiled),
  a background program that clears both, and the generic program, both
  targets cleared in guest RAM, every pixel, no padding written. On
  helios the render tests print `SKIP` (no software Vulkan on the host,
  MD15); this one was also run on lavapipe in a throwaway `archlinux`
  container as `hv/scripts/asahi-gz11-lavapipe.sh` does, and passed with
  the control `a_clear_of_mesas_background_program_arrives_in_guest_ram_in_both_layouts`.
- `63022fed5`: the float conditions (`if`, `else`, `while` and `fcsel` on
  a float comparison) on known values, as the translation's `fcmp`; the
  refusal names the writer of an unknown source. Test
  `a_run_takes_a_float_condition_on_known_values`.
- `fa532edec`: the refusal names where an unknown value came from through
  the instructions that carried it. Test
  `a_refusal_of_an_unknown_value_names_where_it_came_from`.
- `de27f6d68`: `popcnt`, `ffs`, `bitrev` and `intl`, as the translation's
  `unary` and `interleave`. Test `a_run_counts_bits_as_the_translation_does`.
- `752c4e654`, `51524682e`, `ed5a37292`, `71aab880a`, `7b3e7a8f1`: rustfmt
  and a test name.

No form that no public source names was taken: every instruction the run
computes is one the translation already computes.

### The runs

All on helios in `b2897`, as the account vmlab: the disk composed at
`next` `f1bfb87b3` with the macOS agent of the merge bar's last build (a
copy-on-write copy a boot), the machine of YC6 (b2892's harness): 8 vCPUs,
8 GiB, `com2`, `-v serial=3`, the display `apple-boot-fb` with the 36
callbacks of #2828 and the five endpoints that boot (YC1), `gpu = "agx"`.
The Metal runs (m) rendered on renderD129 (RADV) under the lock
`win3d-gpu-AMD1`, at most 30 minutes a hold. Our program is `metal.js`,
written again for this card in the form of YC5's (YC5's stayed in `b2867`
and was removed): a 64 by 64 texture of format 70 (`RGBA8Unorm`) or 80
(`BGRA8Unorm`) over a buffer of 0x55 bytes, a pass that clears it green,
or clears it blue and draws one red triangle of our own Metal source,
three passes a job, each in a new buffer, read back in the guest. Its
triangle has the vertices (-0.5, -0.5), (0.5, -0.5) and (-0.5, 0.5): 496
pixels (32 times 31, halved), not YC5's 512. The jobs run in one osascript
process each, so pass 1 of each job is the first pass of a process. Times
are host seconds from the start of vmlab-hv.

| Run | Build | End |
|---|---|---|
| m1 | `51524682e` | the agent at 270 s, jobs done at 462 s, stopped by us. Pass 1 of each job: the run refused at an `if_fcmp` (a float condition), 9 times |
| m2 | `ed5a37292` | the agent at 270 s; the job that writes our program timed out at 60 s under the window server's 15,582 G24 refusals, so no pass ran. The run refused at an `if_icmp` on an `and`, 3 times |
| m3 | `71aab880a` | stopped at the start by us (the job's timeout raised to 300 s), no result |
| m4 | `71aab880a` | the agent at 282 s. The run refused at an `if_icmp` on an `and` of a `popcnt`, 11 times |
| m5 | `7b3e7a8f1` | the agent at 229 s, jobs done at 554 s, stopped by us. **No G15b refusal** |
| b1 | `7b3e7a8f1` | `software` render device, no Metal jobs: the agent at 301 s, no panic to 600.3 s |

What m5 measured, by job (bytes in memory order, of 4,096 pixels):

| Job | Pass 1 | Passes 2 and 3 |
|---|---|---|
| clear, 70 | status 5, error 2 | status 5, error 2; status 5, error 4 |
| triangle, 70 | status 5, error 2 | status 4: 3,600 of 0,0,255,255 (blue) and 496 of 255,0,0,255 (red) |
| clear, 80 | status 5, error 2 | status 4: 4,096 of 0,255,0,255 (green) |
| triangle, 80 | status 5, error 2 | status 4: 3,600 of 255,0,0,255 (blue) and 496 of 0,0,255,255 (red) |

The run of the generic program completed 12 times in m5, twice a pass
that met it (the tilebuffer, then the check of `end_of_tile`): 96
instructions run, 3 loads, 1 `imgwblk` reached and 1 store each time, for
our one target. The program is about 1,986 instructions; the run follows
its branches and so runs a few of them. **Pass 1 still does not write
its pixels**: at the time of each of the five passes that met the generic
program (447.6 s, 467.7 s, 521.6 s, 536.3 s and 555.7 s), right after the
two runs, the background program of that pass is refused at G23 (`st_tile`
with bit 23 set). Apple's driver gives the first passes a generic
background program too, and it holds G23. The clear in format 70 met it on
passes 1 and 2, and pass 3 ended with error 4 with no refusal of ours at
its time. The completed passes read back right in both formats.

b1, the boot with `gpu` and the display, to 600.3 s:

| What | b1 |
|---|---|
| G15b | **0** (YC6's a2: 52). The run completed 38 times, from 105.0 s to 197.1 s, each 96 instructions, 3 loads, 1 store |
| G23 | 17 times, from 105.0 s to 197.1 s (a2: 695) |
| G24 | 4,105 times, from 197.1 s to 266.2 s (a2: 611) |
| "`iterproj`: `kill`" in a fragment shader | 3 times, 196.6 s to 196.7 s (a2: 3) |
| Channel errors (`RecoverChannel`) | 4,122 of 4,123 vertex jobs, the last at 266.2 s |

### The stops

| Stop | What | Kind |
|---|---|---|
| G15b | the generic end-of-tile program | fixed: run as a program, 0 refusals in m5 and b1 |
| G23 | the first passes of each process: the background program, `st_tile` with bit 23 | an operator decision, Q4 of YC6 (out of the card's scope) |
| G24 | the window server's background program, `smpf` with `kill` | an operator decision, Q4 of YC6 (out of the card's scope) |

With G15b gone, pass 1 of our program stops at G23, which waits for Q4.
The clear in format 70 failing on all three passes is not explained by a
refusal of ours on pass 3; it is left open.

### Sources read

The applegpu documentation (Dougall Johnson, `docs.html`) and Mesa's
`AGX2.xml` at `mesa-26.3.1`, through the table and the translation of
`vmlab-hv-agx` as they stand; nothing new was taken. No Apple binary was
read for code, disassembled or patched.

### F5 steps 2 and 6, and one slip

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `f1bfb87b3`, `apple-assets-before.log`, exit 0).
Both are checked again on the last commit. The composed disk, the run
copies and the logs stayed in `b2897` and are removed at the end. What
left helios: host times, counts, our model's refusal lines with every
number replaced, operation names, the status and error codes of our
command buffers and the bytes of the pixels our program read back.
**A slip:** one command printed the last 400 bytes of the compose test's
log into the session, and one of its lines names a file of the restore
image with its size in bytes. It went into the session only, and is in
no commit, no report and no file off helios. No VM of the card runs after
the report.

## GPU YC8. Q4 = O1: bit 23 of `st_tile` and `smpf`'s `kill` in background programs (G23, G24, card #2903)

### The change

The operator's answer to Q4 of YC6 is O1. Both forms are marked TR.

- G23: bit 23 of `st_tile` is taken and not read, at any offset
  (`Spec::unread` in `vmlab-hv-agx/src/isa.rs`). Before, only bits that
  sit on the first instruction of a part could be taken (`first_only`,
  Q1 of YC5), and G23 is at offset 0x2d4. Test
  `bit_23_of_st_tile_is_taken_unread_at_any_offset`: our own `st_tile`
  word with that bit decodes as the word without it, after another
  instruction too, and bit 62 of the same word stays refused. Seen in the
  YC6 run a2 (the window server) and the YC7 run m5 (our first passes).
- G24: `background::smpf_kill_unread` clears the `kill` flag (bit 69) of
  each `smpf` of a background program, and only `background()` calls it.
  A draw's fragment shader and `smpi` still refuse `kill` (GD8). Tests
  in `agx/bg_kill_tests.rs`, on our own 12-byte `smpf` word: the
  translation refuses it with `kill` set and takes it after the clear,
  the instruction then equal to the word without bit 69, and `smpi` is
  left as it is. Seen in the YC6 run a2 and the YC7 boot b1.

Commits: `20e61667b` (G23), `af5739489` (G24), and a rustfmt and a test
fix. The merge bar passed on `d9387f114`.

### The runs

On helios in `b2903`, as the account vmlab: the disk composed at
`d9387f114`. The agent is b2897's macOS build, because the agent's sources
did not change from `f1bfb87b3` to the tip, and cargo-zigbuild is not on
the host. The checker accepted the disk. The machine is YC7's, and the
Metal program and the jobs are YC7's `metal.js` (four jobs of three
passes). Times are host seconds.

| Run | Build | End |
|---|---|---|
| m1, m2, m3 | `d9387f114`, renderD129 | S30 at 108.2 s, 110.7 s and 112.5 s. These runs took the full endpoint list of `dcp.env` (11 names), which W1 of YC1 stops. YC1 to YC7 set `EP` to the five endpoints that boot. Our slip: an hour of runs |
| x1 | b2897's binary, the same list | S30, as a control: the list, not the build |
| m4 | `d9387f114`, renderD129, the five endpoints | no agent by 379 s; a panic at 382.9 s whose first lines hold the word `nvme` |
| m5 | the same | the agent at 267 s, the four jobs done at 417 s, no panic to the stop at about 650 s |
| s1, s2, s4 | scratch builds (below), software rendering | stopped by us |
| s3 | a scratch build | S30 at 108.2 s |

The Metal jobs of m5 (bytes in memory order, 4,096 pixels):

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | status 5, error 2, unwritten | status 4, error 0, **unwritten** | 4,096 green |
| triangle, 70 | status 5, error 2, unwritten | 3,600 blue, 496 red | the same |
| clear, 80 | status 4, error 0, **unwritten** | 4,096 green | the same |
| triangle, 80 | status 4, error 0, **unwritten** | 3,600 blue, 496 red | the same |

In the time of the jobs the model refused five passes, each with "the
background program: ... the code ends inside an instruction", and each
ended in a channel error. Three of the five were reported to Metal as
complete with no error, and the buffer was not written. That explains the
RGBA8 clear of YC7 that failed on all three passes: its second pass met
the same program. The generic end-of-tile run completed 10 times, 96
instructions each. The passes the model did not refuse read back right.

The window server, by the model's log:

| What | m4 (to 382.9 s) | m5 (to about 650 s) |
|---|---|---|
| G23, G24 refused | 0, 0. G24 taken 11,564 times, one `smpf` a program | 0, 0 |
| Vertex jobs, each with a channel error (`RecoverChannel`) | 11,671, from 99.2 s to 382.7 s | 16, of which 8 with a channel error |
| `iterproj`: `kill` in a draw's fragment shader | **11,562** | 2 (188.9 s) |
| The background program "ends inside an instruction" | 102 | 8 (5 of them ours) |
| `smpf`: `kill` in a draw's fragment shader (refused, as Q4 says) | 6 | 0 |
| Others, 2 each | the kernel of a launch at an unknown word, `iterproj`: `elide`, a background program that writes a target as Uint, an unknown bit of `fmul` and of `smpf` in a draw | none |
| IOMFB | no `A407`, `A408` or other swap call. `A034` 50, `A500` 3 | no swap call. `A034` 102, `A500` 37 |
| The frame source | 1024 by 768, the boot framebuffer, 2 colours, at 20 s | 1024 by 768, the boot framebuffer, 2 colours, at 20 s, 277 s, 337 s and 457 s |

**No swap yet.** In m4 the window server's draws pass their background
programs now and stop at their fragment shaders. In m5 it submitted 16
jobs and then none. The two boots differ that much, and the window
server's state was not read in either.

### The stops

| Stop | What | Kind |
|---|---|---|
| G23, G24 | as above | fixed by O1, 0 refusals in m4 and m5 |
| G25 | `iterproj` with its `kill` flag (bit 52) in the fragment shaders of the window server's draws, 11,562 times in m4. Mesa's table names the flag, and Mesa's compiler never sets it (`translate/frag.rs` says so) | an operator decision (Q5) |
| G26 | the generic background program, which Apple's driver gives the first pass of each process. The model reads at most `MAX_CODE` (0x10000) bytes of a part, and that program has no `stop` there | open (Q6) |
| G26b | with the bound raised in a scratch build: "texture slot # is not the load of a stored render target", 9 times in s4 | open, behind G26 |
| S30 | the registry's busy timeout. It ended s3 with the five endpoints too (1 of 4 such boots) | as in MS5 |
| the panic of m4 | its first lines hold `nvme`. It came after 284 s of about 41 jobs a second | not measured further |

G26, measured with scratch builds that were never committed (s1, s2,
then s4 with `MAX_CODE` at 1 MiB). In its first 0x10000 bytes the
program decodes to 10,090 instructions with no `stop`. The count holds
610 each of `smpf`, `st_tile` and `else_fcmp`, 1,527 `jmp_none` and
1,131 `if_icmp`: a dispatch over cases. Its `st_tile` at 0x2d4 was G23.
Read whole, the part ends at 0x4d12a: 48,778 instructions, read in 126 ms
to 173 ms a pass. To raise the bound alone is not enough. A key of a
computed texture (`translate/computed.rs`, GZ33b) holds the offset of
its sample in 16 bits, because 64 KiB was the bound. Translating a
program of 48,778 instructions for each pass is also untried, and G26b
comes next.

- **Q5. `iterproj` with `kill` (G25) in a draw's fragment shader.** O1:
  take it as `iterproj` without `kill`, marked TR. A pixel that the flag
  would end is then drawn, so a draw can write pixels it should not.
  O2: keep refusing it, until a public source or MD4's reference machine
  says what it does. O3: first count, on helios, how many of the window
  server's draws have it, and whether the draws without it complete. My
  recommendation is O3: m5 met it only twice, so the count tells how
  near a swap is without it.
- **Q6. The generic background program (G26).** O1: raise `MAX_CODE`
  above 0x4d12a for background programs only, refuse by name a computed
  texture whose sample lies past 64 KiB, and then take G26b. O2: run the
  dispatch for one thread on the job's uniforms, as the end-of-tile run
  of YC7 does, and translate only the case it reaches. O3: leave it
  refused. The window server takes it on its first pass only. My
  recommendation is O2, because it keeps the translated program small,
  but it is a card of its own.

### Sources read

Mesa's `AGX2.xml` at `mesa-26.3.1` and the applegpu documentation,
through the table of `vmlab-hv-agx` as it stands. Nothing new was taken.
No Apple binary was read for code, disassembled or patched.

### F5 steps 2 and 6, and the slip

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `d9387f114`, `apple-assets-before.log`, exit
0). Both are checked again on the last commit. The composed disk, the run
copies, the frames and the logs stayed in `b2903` and are removed at the
end. What left helios: host times, counts, our model's refusal lines with
the numbers replaced, the operation names and counts of our decoder over
the generic program (no listing and no bytes), its length and offsets,
IOMFB selector names, which words of a list a panic's first lines hold,
the status and error codes of our command buffers, and the bytes of the
pixels our program read back. The slip is the endpoint list of m1 to m3
(above). No Apple string or byte went into the session. No VM of the card
runs after the report.

## GPU YC9. The generic background program run as a dispatch (G26, Q6 = O2), and the G25 count (Q5 = O3, card #2906)

### The change

- G26: a background program whose part has no `stop` within `MAX_CODE`
  (0x10000) is read again to `MAX_RUN_CODE` (0x10_0000), for this only,
  and run for one thread on the job's uniforms and memory
  (`eot::dispatch`, beside YC7's `eot::run`). The run keeps the set of
  states a thread can be in, each a counter `r0l` and whether the thread
  is active, and follows the jumps it can decide. What it gives back is
  the run as it went: the jumps left out, each loop given a pass at a
  time, each load whose values it knows as `ldimm16`s, and each `smpf` or
  `smpi` whose texture register it knows with that texture slot. Only
  that case is translated, and it must fit in `MAX_CODE`, so the 16-bit
  offset of GZ33b is untouched. A condition the run cannot know keeps
  both ways, and a case past `MAX_CODE` is refused with the value that
  made it so, by name (the uniform half and the preamble store that
  wrote it). Tests in `agx/dispatch_tests.rs`, on a dispatch of our own
  in the same form (1,400 cases of 56 bytes, Mesa's clear as the body,
  the case reached at 70,000 bytes).
- Fixes from the runs, one commit and one test each: the preamble's
  `uniform_store` is computed (m1); a uniform that the preamble stored
  with a value the run does not know is named by its store (m2); a write
  of `r0l` in a part with no control flow leaves the thread active (m3);
  the known loads and texture registers (m4, m6); the loop given back a
  pass at a time (m6).
- G26b: the case reaches only some of the texture slots that the USC
  words of the generic program name. The slots it does not sample are not
  bound (`background()`), and a texture register the run knows becomes
  its slot. G26b did not come back after m4.
- G27, new, found in this card: the case's one `st_tile` has bit 23 set
  (G23) and an immediate samples source of one bit, not bit 0, in a pass
  of one sample. Mesa packs that source as the mask of the samples the
  store writes (0xFF for all, `agx_pack.c`). As a mask it writes nothing,
  so the translation left the pixel as the tile held it. The store is now
  refused by name (`background::store_of_no_sample`, test
  `a_tile_store_whose_samples_hold_none_of_the_pass_is_refused_by_name`).

Commits: `c6877a05f` (G26), `da2908bb2` (m1), `6ce954261` (m2),
`05f638392` (m3), `4cce0590e` (m4, G26b), `d7d13149e` (m6), `76f0abf0e`
(G27), and tests, a refactor and rustfmt commits. The merge bar runs
on the card's last commit, and its result is in the card's worklog.

### The runs

On helios in `b2906`, as the account vmlab: the disk composed at
`fb6c189e5` with b2897's macOS agent (the agent's sources did not change
from `f1bfb87b3`), the checker accepted it. renderD129 under the GPU's
lock, the five endpoints that boot, YC7's Metal program and jobs (four
jobs of three passes). Scratch builds (s) were never committed: they add
log lines only, or, where marked, a probe. Times are host seconds.

| Run | Build | What it showed |
|---|---|---|
| m1 | `fb6c189e5` | the agent at 271.6 s. The run refused the preamble's `uniform_store` 11 times, so pass 1 and clear70 pass 2 failed (status 5) |
| m2, m3 | `da2908bb2`, `6ce954261` | a `jmp_any` the run could not decide, 45 times. The cause: the preamble writes `r0l` as a plain register, which the run took as an inactive thread |
| b1 | s | S30 at 110.65 s |
| b2 | s, 600 s, no Metal jobs | the agent at 329.3 s, 31 vertex jobs, 30 `RecoverChannel`, G26 refused 29 times, G25 3, no fragment job done, no swap call, no panic to 600.65 s |
| b3 | s | the generic program's USC words: two uniform words, one texture word of 8 slots, one sampler, a preshader. Its preamble (17 instructions) stores uniform halves 8 to 17 |
| m4 | the `r0l` fix | the dispatch passes: 55 to 160 of 48,795 instructions kept. Next: a texture in a register 10, a read of memory by address 3 |
| m5, m7 | committed tip | S30 at 114.92 s and 109.89 s |
| m6 | loads and textures | textures resolved, 2 of 5 loads still unknown, because each pass of a loop loads other values |
| m8 | the trace (`d7d13149e`) | no background refusal. All 12 passes status 4 error 0. Pass 1 of each job and clear70 pass 2, the passes that met the generic program, read 255,0,0,0 (RGBA8) or 0,0,255,0 (BGRA8) whatever the clear colour |
| m9 to m12 | s | at our clears' `st_tile` the run knows the colour exactly (green, blue). The translated case run by `vmlab-hv-agx`'s SPIR-V interpreter gave 0 in every channel. A first bisection was not conclusive |
| m13 | s, probe | each 32-bit register that the case writes, read back after each instruction through the translation and the interpreter: 53 of 53 and 76 of 76 equal to the run, in 12 cases. The registers are right |
| m14, m16 | s, probe | the case has one `st_tile` (u8norm, mask xyzw), bit 23 set, and an immediate samples source of one bit that is not bit 0. With that source taken as all samples, the interpreter gives our green. m15 was S30 at 102.19 s |
| f1 | `24e30ae66` with the G25 count (s, logging only), 600 s, gpu, the display on | below |

f1: the agent at 213.8 s, no panic to the stop at 600.46 s. The Metal
jobs (bytes in memory order, 4,096 pixels; 85,85,85,85 is the fill our
program writes before a pass):

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | status 5, error 2, unwritten | status 5, error 2, unwritten | status 5, error 4, unwritten |
| triangle, 70 | status 4, error 0, **unwritten** | 3,600 blue, 496 red | the same |
| clear, 80 | status 5, error 2, unwritten | 4,096 green | the same |
| triangle, 80 | status 5, error 2, unwritten | 3,600 red, 496 blue | the same |

The model refused the generic program's case 10 times, each with G27, in
our first passes and the window server's. The dispatch ran with 103, 125
or 172 of 48,795 instructions kept (0x200 to 0x3a4 bytes). Clear70's
pass 3 failed too, after the refusals of its passes 1 and 2; in m8 it
read back right. The passes that do not meet the generic program read
back right.

### The G25 count (Q5 = O3)

From f1's scratch count, per VDM stream of the window server (draws walked
to the end of the stream, though the job fails at the first refusal):

| What | Count |
|---|---|
| Streams with a draw that has `iterproj` with `kill` | 2,670 |
| Draws in those streams | 2,670, each with `kill`, none without |
| Streams with no such draw | 6, with 4 draws, all 4 taken |
| Vertex jobs, `RecoverChannel` | 2,685, 2,678 |
| Fragment jobs done | 7 |
| Swap calls to IOMFB | none: no `A407` and no other swap selector. `A034` 102, `A500` 37, 19 other selectors 4 to 16 times each |

Each stream that holds a G25 draw holds only that one draw, and the
window server submits it again after each channel error. The draws
without `kill` complete. The boot b2 (600 s, no Metal jobs) met G25 3
times, and f1 2,671 times, so the count depends on how often the window
server retries, not on how many draws it has.

**Recommendation for Q5: O1**, take `iterproj` with `kill` as `iterproj`
without it, marked TR, in a card of its own. Every stream that fails
fails on that one draw, and every draw without the flag completes, so
G25 is the stop in front of the window server's first frame. A pixel
that the flag would end is drawn, which a first frame can show; O2
leaves the window server at no frame.

### The stops

| Stop | What | Kind |
|---|---|---|
| G26 | the generic background program, past `MAX_CODE` | fixed: run as a dispatch (Q6 = O2), no refusal in m8 and f1 |
| G26b | its texture slots | fixed: the slots the case does not sample are not bound, a known texture register becomes its slot |
| G27 | the case's `st_tile`: bit 23 and an immediate samples source of one bit, not bit 0, in a pass of one sample. Read as Mesa's mask, it writes nothing | fixed under Q7 = O1 (below): a store of every sample, TR |
| G25 | `iterproj` with `kill` | counted above (Q5); fixed under Q5 = O1 (below): taken without it, TR |
| G28 | `iterproj` with `elide` (bit 46) in the window server's draws | new in n1 (below); refused by name, an operator decision (Q8) |
| S30 | the registry's busy timeout, about 110 s | 4 of 20 boots (b1, m5, m7, m15) |

- **Q7. Bit 23 of `st_tile` with an immediate samples source (G27).**
  O1: when bit 23 is set, take the store as one of every sample of the
  pixel, marked TR. m14 and m16 show that the case then gives our clear
  colour, and on the chip the pass is cleared, so this is the effect the
  driver asks for. O2: keep the refusal until a public source or MD4's
  reference machine says what the bit does to the source. My
  recommendation is O1, under the same mark as G23 and G24, because
  pass 1 of every process waits on it.

### Sources read

Mesa at `mesa-26.3.1` on helios: `src/asahi/isa/AGX2.xml` (the `samples`
encoding and `st_tile`) and `src/asahi/compiler/agx_pack.c` (how
`st_tile` and `sample_mask` pack their samples source). The applegpu
documentation, through the table of `vmlab-hv-agx`. No Apple binary was
read for code, disassembled or patched.

### F5 steps 2 and 6, and the slip

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work (checkout `fb6c189e5`, `apple-assets-before.log`, exit
0). Both are checked again on the card's last commit. The composed disk, the run copies, the frames and the logs
stayed in `b2906` and are removed at the end. What left helios: host
times, counts, our model's refusal lines with the numbers replaced, the
operation names of single instructions at which our probes stopped, the
format and mask names of the case's `st_tile`, which bits of its samples
immediate are set by class (zero or not, how many, bit 0, bit 23), the
special register names the case reads, IOMFB selector names, the status
and error codes of our command buffers, and the bytes of the pixels our
program read back.

The slip: a scratch log (G26OPS), in the runs before m4, printed the op names, with
their offsets, of the generic program's 17-instruction preamble and its
first 12 main instructions into the session. That is a listing of an
Apple program's op names, with no operands and no bytes. It was removed
from the scratch patch at once, and no later run printed one. No Apple
string or byte went into the session. No VM of the card runs after the
report.

### Q7 = O1 and Q5 = O1 (operator, 2026-12-21), and the run n1

The change, one commit and one test each, both marked TR:

- G27, Q7 = O1: an `st_tile` with bit 23 set in a background program is
  a store of every sample. Its samples source is made the immediate 0xFF
  (`background::st_tile_every_sample`), in place of the refusal of
  `76f0abf0e`. Test `a_tile_store_with_bit_23_stores_every_sample` in
  `agx/dispatch_tests.rs`, on our own clear with bit 23 and the samples
  immediate 2: the source becomes 0xFF, the same immediate without bit 23
  is kept, and the job goes past the store. Commit `68780817e`.
- G25, Q5 = O1: `iterproj` with its `kill` flag (bit 52) in a draw's
  fragment shader is taken as `iterproj` without it
  (`draw::iterproj_kill_unread`, called in `draw::build` for the fragment
  stage). `iter` with `kill`, and `elide` on either, stay refused. Test
  `agx/draw_kill_tests.rs`, on the 8-byte `iterproj` of Mesa's
  `varying_array` program with and without bit 52. Commit `dbbfda57d`.

Run n1 on helios in `b2906`: `ef65314e3` built with no scratch patch,
the disk composed again at that commit with b2897's macOS agent and
accepted by the checker, renderD129 under the GPU's lock, the five
endpoints that boot, `gpu` and the display on, YC7's Metal program and
jobs, 600 s.

- The agent at 289.2 s, no panic to the stop at 600.3 s.
- All 12 passes of the 4 jobs status 4, error 0, and read back right,
  pass 1 of each job and clear70 passes 2 and 3 included:

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | 4,096 green | 4,096 green | 4,096 green |
| triangle, 70 | 3,600 blue, 496 red | the same | the same |
| clear, 80 | 4,096 green | the same | the same |
| triangle, 80 | 3,600 red, 496 blue | the same | the same |

- The model's counts: G27 taken 11 times, G24 731, G25 741; 14
  end-of-tile runs; 754 vertex jobs, 741 `RecoverChannel`, 13 fragment
  jobs done. No `ChannelError` line.
- Refusals by name: one kind, 742 times, G28 below. No background
  refusal.
- Swap calls to IOMFB: none. No `A407` and no other swap selector;
  `A034` 102, `A500` 37, 18 other `A` selectors 4 to 16 times each. With
  no swap there was no layout 3 surface to check on the scan-out. The
  frame tool had been removed at the end of the first part of the card,
  so n1 took no frames.

### G28, the next stop

G28: `iterproj` with its `elide` flag (bit 46) in the fragment shaders of
the window server's draws, refused by name ("elide, which Mesa's
compiler does not set") 742 times. The translation checks `kill` before
`elide`, so G25 hid it until Q5 = O1. The count of G28 refusals (742)
and of draws whose `kill` was taken (741) are near equal: the window
server submits the same draw again after each channel error, as in f1.
Mesa's table names the flag and its compiler never sets it; no public
source gives what it does.

- **Q8. `iterproj` with `elide` (G28).** O1: take it as `iterproj`
  without `elide` in a draw's fragment shader, marked TR, as G24 and G25.
  O2: keep the refusal until a public source or MD4's reference machine
  says what the flag does. My recommendation is O1: it is the stop in
  front of the window server's first frame, on the same draws as G25.

Rules: `git status --porcelain` was empty and `just ci::apple-assets`
exited 0 at `ef65314e3` before n1, and both are checked again on the
card's last commit. The disk, the run and its logs stayed in `b2906` and
are removed at the end. What left helios: host times, counts, the
model's refusal words with the numbers replaced, IOMFB selector names,
the status and error codes of our command buffers, and the bytes of the
pixels our program read back.

## GPU YC10. Q8 = O1: `iterproj` with `elide` in a draw's fragment shader (G28, card #2914)

### The change

G28, Q8 = O1, marked TR: `iterproj` with its `elide` flag (bit 46) in a
draw's fragment shader is taken as `iterproj` without it
(`draw::iterproj_elide_unread`, called in `draw::build` for the fragment
stage after G25's `iterproj_kill_unread`). `iter` with `elide` stays
refused. Tests in `agx/draw_elide_tests.rs`, on the 8-byte `iterproj` of
Mesa's `varying_array` program with and without bit 46, with bits 46 and
52 together, and `iter` with bit 46; bit 46 was seen in the YC9 run n1
(742 refusals). Commit `5f83a4c35`. The merge bar passed on it.

### The runs

On helios in `b2914`, as the account vmlab: vmlab-hv and the disk at
`5f83a4c35`, b2897's macOS agent, the disk accepted by the checker,
renderD129 under the GPU's lock, the five endpoints that boot, YC7's
Metal program and jobs, 600 s unless marked. P1 and P2 are scratch
probes, never committed (below). Times are host seconds.

| Run | Build | What it showed |
|---|---|---|
| r1, r2 | `5f83a4c35` | S30 at 206.3 s and 111.8 s |
| r3 | `5f83a4c35`, the display on | below |
| m1 | `5f83a4c35`, the display off | a watchdog panic whose line names `configd` and `userspace`, at 224.5 s |
| m2 | `5f83a4c35`, the display off | as r3: the same refusals within 12 %, the Metal job not ended |
| p1, s1 | P1, P2 | S30 at 112.0 s and 109.6 s |
| t1, t2, t3 | `5f83a4c35`, 1,500 s | S30 at 129.8 s, 103.2 s and 111.2 s |
| t4 | `5f83a4c35`, 1,500 s, stopped by us at about 650 s | a quiet boot: the agent at 328.4 s, no refusal, 15 vertex jobs, 15 fragment jobs, 16 end-of-tile runs, no `RecoverChannel`, all 12 passes right (below), no swap call, the frame source the boot framebuffer at 20 s, 339 s, 399 s and 519 s |
| p2 | P1 | no refusal, 15 vertex jobs, 15 fragment jobs, no `RecoverChannel`, all 12 passes right, no swap call |
| q1 | P1, and the state of the window server | below |
| s2 | P2, and the state of the window server | below |

r3: the agent at 304.8 s, no panic to the stop at 600.6 s. No `elide`
refusal. 35,186 vertex jobs, 35,121 `RecoverChannel`, 100 fragment jobs,
12 end-of-tile runs. From 270 s the window server submits about 110
vertex jobs a second, each refused and each followed by a channel
recovery. The refusals, by our words and bit positions:

| Refusal | Count |
|---|---|
| G29: `smpf` with bit 30 set, in a draw's fragment shader | 27,872 |
| G30: `fmul` with bit 47 set, in a draw's fragment shader | 4,680 |
| G31: a PPP `Fragment control` with bits 20 and 23 (byte 2) set, which no field has | 2,349 |
| G32: `ffma` with bit 52 set, in a draw's fragment shader | 200 |
| G37: a kernel launch's image slot with a linear stride not a multiple of 16 (26 at or above the row, 12 below it) | 38 |
| `smpf` with `kill` in a draw's fragment shader (G33 below) | 9 |
| a background program that writes a target as Uint | 4 |
| a kernel launch at an instruction the table does not know | 2 |

Mesa 26.3.1's `AGX2.xml` and `cmdbuf.xml` name none of the bits of G29
to G32. Swap calls to IOMFB: none, no `A407` and no other swap selector
(`A034` 50, `A500` 3). The frame source: 1024 by 768, the boot
framebuffer, 2 colours, at 20 s, 314 s, 374 s and 494 s. The Metal job
`clear70` started at 355.8 s and had not ended at 600 s: in the flood
our program's passes did not complete. m2 shows the flood with the
display off too.

P1 takes G29 to G32 without reading them (`unread`, as G23 does, and the
`Fragment control` bits in `cmdbuf::UNREAD`). P2 adds what q1 met: `hfma`
bit 51, `smpf` bit 86, `smpf`'s `kill` cleared in a draw's fragment
shader as G24 does in a background program, and `Fragment control`'s
`Unk 1` (bit 9) not held to 1. Both are only to see what the window
server does past these stops.

| Run | p2 (P1) | q1 (P1) | s2 (P2) |
|---|---|---|---|
| The agent | 303.8 s | 317.8 s | 293.5 s |
| Vertex jobs, `RecoverChannel` | 15, 0 | 21,769, 21,744 | 1,103, 246 |
| Fragment jobs | 15 | 60 | 892 |
| Refusals | none | G33 `smpf` with `kill` in a draw 18,066; G34 `hfma` bit 51 2,172; G35 `Fragment control` `Unk 1` 0 where Mesa holds it at 1, 1,414; G36 `smpf` bit 86 115; G37 38 | G38 a PPP `Fragment face` with bits 28 to 30 (byte 3) set 88; G39 `mov` bit 46 75; G40 a draw's fragment shader whose code ends inside an instruction 57; G37 38; G41 a sampler of unnormalised coordinates with a depth comparison 5 |
| The window server | not read | one `WindowServer`, state R, 2:35.87 of CPU (at 339 to 514 s); one `loginwindow`, state R, 0:01.38; no `WindowServer` crash report | one `WindowServer`, state R, 2:26.08 of CPU (at 300 to 480 s) |
| Metal passes | all 12 right | not run (the flood) | `clear70`'s 3 right, the rest not run by 600 s |
| Swap calls | none | none | none |
| The frame source | the boot framebuffer, 2 colours | the same | the same |

The Metal jobs of t4, on the committed build (bytes in memory order,
4,096 pixels), all 12 passes status 4, error 0:

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | 4,096 green | the same | the same |
| triangle, 70 | 3,600 blue, 496 red | the same | the same |
| clear, 80 | 4,096 green | the same | the same |
| triangle, 80 | 3,600 red, 496 blue | the same | the same |

**No swap yet.** The boots fall in two kinds, whatever the build. In a
quiet boot (p2 under P1, t4 on the committed build) the window server
submits about 15 jobs, nothing is refused, and our passes complete. In
a boot that draws (r3, m2, q1, s2) it submits draws that are refused,
again after each channel recovery. Each probe removed the stops it was
made for and met the next ones. The window server is alive and on the
CPU in q1 and s2 and has not crashed. In none of the 14 boots did it
make a swap call.

### The stops

| Stop | What | Kind |
|---|---|---|
| G28 | `iterproj` with `elide` | fixed under Q8 = O1, TR: none in r3, m2 |
| G29 to G32 | `smpf` bit 30, `fmul` bit 47, `ffma` bit 52, `Fragment control` bits 20 and 23 | new in r3: bits no public source names; an operator decision (Q9) |
| G33 to G36 | `smpf` with `kill` in a draw, `hfma` bit 51, `Fragment control` `Unk 1` = 0, `smpf` bit 86 | new in q1, behind G29 to G32; an operator decision (Q10) |
| G37 | a kernel launch's linear stride not a multiple of 16, 12 of them below the row | new in r3, 38 in each boot that drew; a rule of our model, to look at in a card of its own |
| G38 to G41 | `Fragment face` bits 28 to 30, `mov` bit 46, fragment code that ends inside an instruction, an unnormalised sampler with a comparison | new in s2, behind G33 to G36, not studied |
| The flood | about 110 refused vertex jobs a second from about 270 s, each with a channel recovery; our Metal job does not complete in it | in the boots that draw, and with the refusals: 246 in s2 |
| S30 | the registry's busy timeout | 7 of 14 boots (r1, r2, p1, s1, t1, t2, t3) |

- **Q9. G29 to G32.** O1: take each bit without reading it, marked TR,
  as G23 (an `unread` bit in the instruction table, a bit in
  `cmdbuf::UNREAD`), one commit and one test each. O2: keep the
  refusals until a public source or MD4's reference machine says what
  the bits do. My recommendation is O1: in r3 and m2 they are 99 % of
  the refusals, and with them taken (q1) the same draws go on to the
  later instructions of G33 to G36. Our own passes do not have these
  bits: they read back right on the committed build (t4) and under P1
  (p2).
- **Q10. G33 to G36.** O1: as Q9, and for G33 take `smpf`'s `kill` in a
  draw's fragment shader as G24 does in a background program, which
  revisits Q4 (Q4 kept it refused in draws), and for G35 do not hold
  `Unk 1` to Mesa's 1. O2: keep them refused. My recommendation is O1
  for G34 and G36 with Q9, and G33 and G35 as separate answers, because
  both undo a rule Mesa's driver states (GD8): in s2, with all four
  taken, the refusals fell from 21,811 (q1) to 269 and the channel
  recoveries to 246.

### Sources read

Mesa at `mesa-26.3.1` on helios: `src/asahi/isa/AGX2.xml` (`smp`,
`ffma`, `fmul`, `hfma`, `iterproj`), `src/asahi/genxml/cmdbuf.xml`
(`Fragment control`, the texture and PBE `Stride`),
`src/asahi/layout/layout.h`, and the stride packing in
`src/asahi/vulkan/hk_image_view.c`, `hk_buffer_view.c` and
`src/gallium/drivers/asahi/agx_state.c`. No Apple binary was read for
code, disassembled or patched.

### F5 steps 2 and 6, and the slip

`git status --porcelain` was empty and `just ci::apple-assets` exited 0
at `5f83a4c35` before the runs (`apple-assets-before.log`); both are
checked again on the card's last commit. The composed disk, the run
copies, the frames and the logs stayed in `b2914` and are removed at the
end. What left helios: host times, counts, our model's refusal words
with the numbers replaced, bit and byte positions, the class of a
stride (below the row or not, a multiple of 16 or not), IOMFB selector
names, the status and error codes of our command buffers, the bytes of
the pixels our program read back, and the names, state letters and CPU
times of two guest processes and a count of crash reports by name.

The slip: the first count of r3 masked hex values of eight digits or
more only, so one refusal line ("no instruction of the table matches
...") printed four hex digits, two bytes of an instruction word of a
kernel launch's program, into the session. The counter now masks every
token of hex digits, and no later count printed one. No other Apple
string or byte left helios.

## GPU YC11. The linear stride of a kernel's image slot (G37, card #2917)

### What it was

G37 was a wrong reading of our model: the right slot and the right field,
in the wrong form. The refused slots are PBE descriptors of 2D images,
of one level, with no extended word and more than one row. None is a
buffer view, another dimension or another layout.

| Reader | The stride field | The stride |
|---|---|---|
| Mesa, texture (`hk_image_view.c`, `hk_buffer_view.c`, `agx_state.c`) | 18 bits at 110, in 16 bytes | written less 16 |
| Mesa, PBE (the same files) | 21 bits at 104, in bytes ("Off by 4?" in `cmdbuf.xml`) | written less 4 |
| Apple's driver, PBE | the same 21 bits | written less 16: measured for a render target in YC5 (G14), here for a kernel's image |
| Our model, texture (`texture.rs`) | as Mesa | the field and 16 |
| Our model, a render target's PBE (`target.rs`, since YC5) | the same 21 bits | the field and 4, rounded up to 16 |
| Our model, a kernel's PBE (`image.rs`, before this card) | the same 21 bits | the field and 4 |

A stride that Apple's driver writes was so read 12 bytes short. That is
never a multiple of 16, and it is below the row where the rows are
packed. A texture descriptor cannot give G37: its field is in 16 bytes.

The rule that a linear stride is a multiple of 16 stays. Mesa's driver
documentation states it ("Strides must be a multiple of 16 bytes") and
`ail` asserts it (`src/asahi/layout/layout.c`).

### The change

`image::linear_stride`, called in `image::decode_written`, which reads
every PBE of a kernel or a draw that writes an image: a field 12 past a
multiple of 16 is the stride less 4, a field that is a multiple of 16 is
the stride less 16, and any other field is refused by name. The form less
16 is marked TR: it rests on the two measurements and on the texture
descriptor's form, and no public source states it for a PBE. Test
`a_kernels_linear_stride_less_4_or_less_16_is_the_textures` in
`agx/image_tests.rs`, on strides of our own. Commit `2c36d336c`.

### The runs

On helios in `b2917`, as the account vmlab: b2897's macOS agent, the disk
composed at `c92564801` and accepted by the checker, renderD129 under the
GPU's lock, the five endpoints that boot, `gpu` and the display on, YC7's
Metal program and jobs. The probe is a scratch patch, never committed,
that logs the class of each linear descriptor and changes nothing else.

| Run | Build | What it showed |
|---|---|---|
| p1, p2, p3 | `c92564801` and the probe, at most 420 s | S30 at 121.9 s, 116.9 s and 110.1 s |
| f1 | `2c36d336c` and the probe, 600 s | S30 at 112.6 s |
| f2 | the same | draws: below |
| m1 to m6 | `2c36d336c`, 600 s | S30 at 110.7 s, 107.1 s, 121.1 s, 110.2 s, 106.0 s and 112.5 s |
| m7 | the same | stopped by us before it had an end |
| m8 | `2c36d336c` and the two CPU commits of #2916's branch, a scratch build | a quiet boot: the agent at 207.6 s, all 12 passes right (below) |

The limit of 6 boots was taken as the limit for the search for a boot
that draws: f2 was the fifth. The read-back of our Metal program needed a
quiet boot, and S30 had ended 10 of the 11 boots that ran to an end, on
the old code and the new. Card #2916 found why (a slow boot in the CPU
model), so m8 took its two commits (`44beac57a`, `a992dd8c6`, about the
CPU model only). m8 is not the committed build for that reason. It has
no probe and no other patch.

f2: no panic to the stop at 600.6 s, the agent at 548.9 s. 22,571 lines of
vertex jobs, 22,523 `RecoverChannel`, 73 fragment jobs, 12 end-of-tile
runs. No stride refusal of any kind, where r3, q1 and s2 of YC10 had 38
each.

f2's 34 linear PBE descriptors, by class (all of 16-byte texels):

| The field mod 16 | The field and 4 (before) | The field and 16 (now) | Count |
|---|---|---|---|
| 0 | above the row, not a multiple of 16 | above the row, a multiple of 16 | 24 |
| 0 | below the row | the row exactly | 10 |

The 25 linear texture descriptors of f2 decode to a multiple of 16 at or
above the row, 23 of them packed.

Refusals in f2: `smpf` with a bit the table does not know (G29) 17,891,
`fmul` (G30) 2,970, `Fragment control` (G31) 1,494, `ffma` (G32) 158,
`stack_store` with `u8norm` in a kernel (G42, new) 26, `smpf` with
`kill` (G33) 9, a background program that writes a target as Uint 4, a
kernel at an instruction the table does not know 2. G42 is behind G37:
YC10 did not have it. Swap calls to IOMFB: none. The frame source stays
the boot framebuffer, 2 colours. The Metal passes did not run in f2: the
agent answered 52 s before its end, in the flood.

The Metal jobs of m8 (bytes in memory order, 4,096 pixels), all 12
passes status 4, error 0:

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | 4,096 green | the same | the same |
| triangle, 70 | 3,600 blue, 496 red | the same | the same |
| clear, 80 | 4,096 green | the same | the same |
| triangle, 80 | 3,600 red, 496 blue | the same | the same |

m8's model counts: 15 vertex jobs, 15 fragment jobs, 16 end-of-tile runs,
no refusal, no `RecoverChannel`. The proof of the fix is f2, not m8: a
quiet boot refuses nothing without the fix too (t4 of YC10).

### The stops

| Stop | What | Kind |
|---|---|---|
| G37 | a kernel's linear PBE whose stride field is the stride less 16 | fixed, TR: 38 in each boot that drew in YC10, none in f2 |
| G42 | `stack_store` with the format `u8norm` in a kernel, which our translation does not convert | new, behind G37: 26 launches in f2, for a card of its own |
| G29 to G33 | the draws of the window server | as in YC10, refused, Q9 and Q10 |
| S30 | the registry's busy timeout | 10 of 11 boots without #2916's commits, a card of its own |

No question for the operator comes from this card.

### Sources read

Mesa at `mesa-26.3.1` on helios: `src/asahi/genxml/cmdbuf.xml` (the
texture and PBE `Stride`), `src/asahi/layout/layout.c` and `layout.h`,
`src/asahi/vulkan/hk_image_view.c` and `hk_buffer_view.c`,
`src/gallium/drivers/asahi/agx_state.c`. Mesa's driver documentation,
https://docs.mesa3d.org/drivers/asahi.html. No Apple binary was read for
code, disassembled or patched.

### F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` exited 0
at `c92564801` before the runs, and both are checked again on the card's
last commit. The composed disk, the run copies, the frames and the logs
stayed in `b2917` and are removed at the end. What left helios: host
times, counts, our model's refusal words with every hex token and number
masked, the class of a stride against its row, the size of a texel in
bytes, and the status codes and read-back pixels of our own program. No
Apple string or byte left helios.

## GPU YC12. Q9 = O1 and Q10 = O1: the bits no public source names, taken unread (G29 to G35, G38, G39, G42, card #2918)

### The change

Q9 = O1 is a standing rule: a bit that no public source names is taken
without reading it, marked TR, with a commit and a test of its own. Q10
= O1 adds two answers of its own, G33 and G35. A bit that a public
source names stays refused. Each test uses a word of Mesa's or of our
own with the bit set, and names the YC10 run in which the bit was seen.

| Stop | Bit | Seen in | Commit |
|---|---|---|---|
| G29 | `smpf` bit 30 | YC10 r3 | `2a22a8be7` |
| G30 | `fmul` bit 47 | YC10 r3 | `092829456` |
| G31 | `Fragment control` bits 20 and 23 | YC10 r3 | `4e559c02e` |
| G32 | `ffma` bit 52 | YC10 r3 | `ac32370a2` |
| G33 | `smpf` with `kill` in a draw's fragment shader, taken as `smpf` without it | YC10 q1 | `c017ecfae`, `b2a7baaf5` |
| G34 | `hfma` bit 51 | YC10 q1 | `51333447e` |
| G35 | `Fragment control` `Unk 1` = 0 accepted (`cmdbuf::NOT_HELD`) | YC10 q1 | `d7e839e7b` |
| G38 | `Fragment face` bits 28 to 30 | YC10 s2 | `836f75146` |
| G39 | `mov` bit 46, at any place in the program | YC10 s2 | `b0a8dcd21` |
| G42 | `Fragment face 2` bits 8 to 11 | kyp2 below | `4e679dd54` |

Three of these bits need a note.

- **G29.** applegpu has bit 30 of the sample instruction in a 2-bit
  field it lists as unknown, with no meaning for the value.
- **G31.** Mesa 21.3 and 22.1 had bit 20 inside a field `Unk 2`, with no
  meaning. Later versions dropped it.
- **G33.** Mesa and applegpu both name the bit `kill`. It is taken under
  the operator's answer Q10 = O1 and not under the rule.

**The code G42.** Here it is `Fragment face 2` bits 8 to 11. In YC11 it is
another stop, `stack_store` with `u8norm` in a kernel (card #2922).

**G36 is not taken.** The card lists it under Q9, but applegpu names
`smpf` bit 86: it is the low bit of the 5-bit field `compare`. By the
limit of the rule it stays refused, and it is Q11 below.

**G41, tried and taken back.** Apple's driver writes `Compare enable`
with `Never`, the default compare function of a Metal sampler, into
samplers whose program has no sample with a reference. Our model gives
the host sampler the comparison and refuses it with unnormalised
coordinates. `a4173cdac` applied the comparison only for a program that
samples with a reference. The draw then ran, and the host GPU hung: 122
s, the Vulkan device lost, the guest's GPU driver in a panic (run kyr1).
The sample was at an implicit level through an unnormalised sampler,
which Vulkan does not allow, so `92ad668f0` put it at the explicit level
0 (`Bindings::pixel_samplers`). The same draw hung the GPU again (run
kym6). `64b428083` refuses it by name again, as before this card. The
cause is not known. The translation of the draw took 142 ms, where the
draw before it took under 1 ms, so its program is a large one. The level
0 rule stays: Vulkan asks for it, and a render test of our own on
renderD129 reads the right texel in each pixel.

### The runs

On helios in `b2918`, as the account vmlab: the disk composed as in
YC10, renderD129 under the GPU's lock, 600 s unless marked. Host load 12
to 20 from other cards. P3 and P4 are scratch probes, never committed:
P3 takes G36 and G38 as well and counts what follows, on the build
before G38, G41 and G42. P4 is on `a4173cdac`. M is `64b428083` with the
three commits of card #2916 against S30 (`44beac57a`, `a992dd8c6`,
`9e140570f`) applied in a scratch tree, never committed here: its GPU
model is this card's.

Task 3, the six boots of the committed build:

| Run | Build | What it showed |
|---|---|---|
| c1, c3, kyc4 | `98e761aaf` | S30 at 133.5 s, 123.2 s and 112.8 s |
| c2 | `98e761aaf` | a panic with the words "timeout after" at 11.8 s |
| kyd1, kyd2 | `4bfe9b554` | S30 at 190.3 s and 148.1 s |

None of the six reached the agent and none drew.

Task 2, the boots for our Metal program (no DCP lists set):

| Run | Build | What it showed |
|---|---|---|
| kym1 to kym5 | `4bfe9b554` | S30 at 116.1, 123.1, 114.8, 112.9 and 111.2 s |
| kym6 | `4bfe9b554` | the agent at 323.5 s, then the hang of G41 and a panic of the guest's GPU driver at 404.0 s; no Metal job ended |
| kyw1, kyw3 | M, 900 s | past S30 without the agent, both drew (below), then a panic whose line holds the word `nvme`, at 283.5 s and 261.3 s |
| kyw2, kyw4, kyx1 | M, 900 s | S30 at 108.3 s, 98.3 s and 88.4 s |
| kyx2 | M, stopped by us after the jobs | the agent at 242.4 s, the four Metal jobs ended at 507.1 s, below |

**All 12 Metal passes read back right** in kyx2, a quiet boot: no refusal,
no `RecoverChannel`, 15 vertex jobs, 15 fragment jobs and 14 end-of-tile
runs, no swap call, the frame source the boot framebuffer at 20 s, 252 s,
312 s, 432 s and 522 s. The bytes are in memory order, 4,096 pixels,
every pass with status 4 and error 0:

| Job | Pass 1 | Pass 2 | Pass 3 |
|---|---|---|---|
| clear, 70 | 4,096 green | the same | the same |
| triangle, 70 | 3,600 blue, 496 red | the same | the same |
| clear, 80 | 4,096 green | the same | the same |
| triangle, 80 | 3,600 red, 496 blue | the same | the same |

These are the values of t4 in YC10. The GPU model of M is the committed
one, and what M adds is CPU code of card #2916.

The probe boots:

| Run | Build | What it showed |
|---|---|---|
| p1 to p6, kyp1 | P3 | S30 at 138.7, 127.3, 114.1, 121.1, 126.1, 116.5 and 108.0 s |
| q1 | P3 | void: its driver was ended by the clean-up of card #2916, which had a run of the same name |
| kyp2 | P3 | it drew, below |
| kyr1 | P4 | the host Vulkan device lost after 122 s in the draw of G41, then a panic of the guest's GPU driver at 244.7 s |
| kyr2 | P4 | S30 at 105.5 s |
| kyr3 | P4 | stopped by us before any GPU job, because of kyr1 |

The boots that drew are kyp2, kyw1 and kyw3. kyp2: the agent at 446.1 s,
no panic to the stop at 601 s, 873 log lines of vertex jobs. The `nvme`
panic of kyw1 and kyw3 is not from this card: card #2916 saw the same
class at 246.5 s with the display and no GPU, on a build without these
commits.

| Count | YC10 s2 (P2) | kyp2 (P3) at about 500 s | kyw1 (M) at 283 s | kyw3 (M) at 261 s |
|---|---|---|---|---|
| Vertex jobs | 1,103 | 593 | 278 | 225 |
| Fragment jobs | 892 | 466 | 181 | 151 |
| `RecoverChannel` | 246 | 162 | 132 | 109 |

The refusals, by our words:

| Refusal | kyp2 | kyw1 | kyw3 |
|---|---|---|---|
| G36: `smpf` bit 86 | taken by P3 | 63 | 45 |
| G37: a kernel launch's linear stride | 38 | 38 | 38 |
| G42: `Fragment face 2` with bits 8 to 11 set | 49 | taken | taken |
| G44: `Fragment face 2` with an `Object type` that has no name | behind G42 | 24 | 19 |
| G40: a draw's fragment shader longer than the bound | 46 | 0 | 0 |
| G43: `ld_tile` at a pixel other than the invocation's own | 42 | 18 | 16 |
| G41: an unnormalised sampler with a comparison | 5 | 5 | 5 |
| a background program that writes a target as Uint | 4 | 4 | 4 |
| a kernel launch at an instruction the table does not know | 2 | 2 | 2 |

None of G29 to G35, G38 or G39 was refused in any of them, and none of
G42 in kyw1 and kyw3, whose GPU model is the committed one.

Swap calls to IOMFB: none in the three boots, no `A407`. The selectors
of kyp2 are `A401` 4, `A413` 8, `A426` 4, `A438` 6, `A444` 4, `A445` 4,
`A449` 2, `A463` 4, `A466` 4 and `A500` 35, those of kyw1 and kyw3 the
same with `A500` 3. In kyp2 the frame source showed the boot
framebuffer, 1024 by 768 with 2 colours, at 20 s and at 455 s. One
`WindowServer` process, state R, 4:42.55 of CPU, one `loginwindow`, no
crash report. With no swap, the scan-out of the layout 3 surface could
not be checked.

### What the window server waits for

This is not known yet. The runs were on a build without YC11's fix of
G37. The question of the card holds once nothing is
refused, and G36, G37, G40, G41, G43 and G44 still are. What our model
shows in kyp2: the window server is alive and on the CPU, submits draws,
and gets a channel recovery after a refused one. No swap call follows.

### The stops

| Stop | What | Kind |
|---|---|---|
| G29 to G35, G38, G39, G42 | bits taken unread | fixed, TR |
| G41 | an unnormalised sampler with a comparison no sample asks for | refused: its draw hangs the host GPU, Q14 |
| G36 | `smpf` bit 86 | refused, named by applegpu: Q11 |
| G40 | a draw's fragment shader longer than `MAX_CODE` (64 KiB) | refused: Q12 |
| G43 | `ld_tile` with a coordinate that is not the immediate 0 | new in kyp2, refused: Q13 |
| G44 | `Fragment face 2` with an `Object type` Mesa's list has no name for | new in kyw1, behind G42, refused: Q15 |
| G37 | a kernel launch's linear stride | card #2917 |
| S30 | the registry's busy timeout | 21 of the 30 boots; card #2916 |

G40 is not a length or a field our decoder reads wrongly: 9,843
instructions decode one after the other with no stop, up to the 64 KiB
where our model ends the read, and the code goes on. It is the case of
G26, there in a background program.

- **Q11. G36, `smpf` bit 86.** O1: take it unread, TR, although applegpu
  names the field. O2: keep it refused until a source says what the
  value does in a sample without a reference. O3: model it from
  applegpu's `compare` field. I recommend O1, as TR: with G42 taken it is
  the most frequent refusal (63 of 154 in kyw1), and kyp2, which took it,
  went on to later stops with no error. The risk is wrong pixels with no
  message.
- **Q12. G40, a long fragment shader.** O1: run it as a dispatch, as
  G26 does for a background program (Q6 = O2): only the case the known
  uniforms reach is translated. O2: raise `MAX_CODE`. O3: keep it
  refused. I recommend O1, with a scratch probe first that counts what
  the reached case holds. The probe P4 has this code but no boot of it
  got to such a draw. O2 hands the host compiler a very long shader.
- **Q13. G43, `ld_tile` at an explicit pixel.** Mesa names the
  coordinate field, and holds bit 35 at 1 with the comment "Unknown";
  the same bit is `explicit_coords` in `st_tile`. O1: measure first
  whether the coordinate is the invocation's own position, and accept
  only that case. O2: model a read of another pixel of the tile. O3:
  keep it refused. I recommend O1: it needs one scratch probe and
  changes no pixel when the coordinate is the pixel's own.
- **Q14. G41, the draw that hangs the host GPU.** O1: a card of its own
  with a scratch probe that translates the draw, logs the counts of its
  loops, instructions and samples, and does not submit it, then a replay
  in a render test with a small step budget. O2: keep it refused. I
  recommend O1. Until then O2 holds: 5 refusals a boot, and the boots go
  on drawing past them.
- **Q15. G44, the object type.** Mesa names the values 0, 1, 2 and 4 and
  says in a comment that the list is not complete. PowerVR's table names
  more, for another GPU. The parts of the record end exactly at its end,
  so nothing says that our model reads the wrong word. O1: log which
  value it is, as a number, and map it from the PowerVR name when one
  fits, TR. O2: keep it refused. I recommend O1. The value is not
  printed here, because the counting script masks every digit.

### Sources read

Mesa at `mesa-26.3.1`: `AGX2.xml`, `cmdbuf.xml`, `agx_pack.c`,
`agx_opcodes.py`, `agx_state.c`, `hk_sampler.c`; `cmdbuf.xml` of Mesa
21.3 to 25.0; `rogue_ppp.xml` of Mesa 24.2.0 (PowerVR, another GPU: it
has a point and line width at bits 8 to 15 of the word that is like
`Fragment face 2`, where G42 is, which is not taken as a name);
`applegpu.py`. No Apple binary was read for code, disassembled or
patched.

### F5 steps 2 and 6, and the slips

`git status --porcelain` was empty and `just ci::apple-assets` exited 0
at `b2a7baaf5` before the runs. Both are checked again on the card's
last commit. The composed disk, the run copies, the frames and the logs
stayed in `b2918` and are removed at the end. What left helios: host
times, counts, our model's refusal words with every token of hex digits
masked, bit positions, IOMFB selector names, process names with state
letters and CPU times, and the results of our own Metal program. No
Apple string or byte left helios.

- **A hung GPU, twice.** The draw of G41 hung the host GPU that three
  cards share for 122 s each time (kyr1, kym6). Before the second, a
  render test of our own had passed, but it did not have the program of
  that draw.
- **Run names.** Cards #2916 and #2918 both had a run q1. The clean-up
  of #2916 ended our driver, and ours may have ended theirs, after its
  job had given its results. The kill script now matches the work folder.
- **Boots.** The card allows six drawing boots, and the committed build
  had six. The study of G38 to G41 took twelve probe boots with the same
  devices, and task 2 took twelve. The boots of task 2 were to run
  without the display, but `NODCP=1` leaves the default lists on, so
  they draw as the others do.
- **A stale build.** One pair of binaries was built from the tip before
  the revert. It was found before any boot, and the build script now
  checks the commit.
- **Git.** One commit already pushed was amended and restored without a
  forced push, and one `git fetch` was run and its ref put back. Nothing
  was merged.
