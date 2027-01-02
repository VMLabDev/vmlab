//! The user's tree of the J274, filled and checked (phase macos-m1, V1 to
//! V5 and HM2, card MC4, `hv/docs/plans/phase-macos-m1/DESIGN.md`): the
//! boot stage of a kernel collection hands the kernel the user's own tree
//! file, read by `adt::decode_foreign`, with what iBoot fills in filled by
//! vmlab-hv (V3), and the filled tree checked against the machine (V4).
//! Each step is a pure function of its inputs (ADR-0003).
//!
//! **The fills (V3)** are the table [`FILLS`]: one row per property, with
//! the class of V3 that it belongs to, the node, whether the row writes the
//! property always or only where the tree has it, and the source of the
//! value. The classes become exact names here from three places that a
//! card may read: the names that m1n1 reads from iBoot's tree (`asahi:M5`,
//! T2: `kboot.c`, `hv/__init__.py`), the names our own tree of the m1n1
//! path already uses, and, marked *from memory* in the table, names of
//! public descriptions of the ADT that MC2 checks against the user's
//! tree. A row whose source does not exist yet (`Source::Pending`) writes
//! nothing and names the card that brings the source. After the rows, every
//! property with the template flag (M9) that no row names is set to zeros
//! of its size (V3h, V3k, V3m): what a loader that fills nothing of it
//! leaves. The memory map of V3a is the layout's, and
//! `kernel_collection::stage` writes it. The panic region of V3o is the
//! layout's too, right below the framebuffer and outside `mem_size`. The
//! lock block of V3p (card #2684) is the reading of a real M1 (J293, macOS
//! 26.6 25G72, read with `ioreg` on 2026-12-17): register offsets, masks
//! and limits of the memory controller, no identity value, written where the
//! user's tree has `/chosen/lock-regs/amcc` and `amcc-ctrr-a`, and the
//! machine places the block they describe
//! (`vmlab_hv_devices::apple::amcc`). The NVRAM store of V3g (card MC6b)
//! is an empty store of ours of one bank (`super::nvram`): its size, the
//! number of banks, the bank in use and its image, the four properties
//! that the 13.5 kernel reads when IOKit starts. The boot nonce hash of
//! V3q (card MC6h, Q8 = O2) is `BNCH` in `/chosen/manifest-properties`,
//! [`BOOT_NONCE_HASH`]: 48 bytes of ours (mark TR), the only property of a
//! manifest node that the fills write. The fixed clock of V3r (card MC6j)
//! is `fixed-frequency` on the CPU that boots, [`FIXED_FREQUENCY`]: the
//! 24 MHz reference, the clock that the watchdog, the UARTs and the I2C
//! buses of the J274's tree name by the clock number 4, which the file of
//! a restore image leaves out with the five other frequencies of the node.
//! The rows of V3s (card #2739) are the board and the two halves of the
//! chip revision on `/arm-io/pmgr`, three names that the 13.5 kext of the
//! power manager demands and the file lacks, with the tree's own values.
//! The rows of V3t (card #2744) are four tables of operating points on
//! `/arm-io/pmgr` that the same kext demands and the file lacks,
//! [`VOLTAGE_STATES`]: the frequencies of the two CPU clusters from T4,
//! voltages of ours, and the form and the counts of the entries as read
//! on the J293 (card #2754).
//! The rows of V3u and V3v (card #2757) are what iBoot leaves for the
//! display's four DARTs: on each DART's node the region of page tables of
//! each stream that it translates (`pt-region-<n>`), the second-level
//! tables at its start (`l2-tt-<n>`) and the DART's number (`dart-id`),
//! and in `/defaults` `pmap-io-ranges` the 28 entries that iBoot adds
//! ([`IBOOT_IO_RANGES`]). The names, the sizes, the counts and the
//! attributes are read on the J293, and every address is our machine's
//! (`apple::IbootMemory`).
//! The rows of V3w and V3x (GPU YC2 of MC17, card #2765) are what iBoot
//! leaves for the GPU: on `/arm-io/sgx` the base and the size of the five
//! regions of the `GUAT` entries ([`GPU_REGIONS`]), two regions that are
//! empty, the firmware's own address space and the page number of the
//! context table, and on `/arm-io/gfx-asc` the two segments of the
//! coprocessor's firmware (`segment-names`, `segment-ranges`). The 13.5
//! file of the J274 has none of these names. The names, the sizes and
//! which region is which entry are read on the J293, and every address is
//! our machine's. No Apple firmware runs (KX2): the segments name memory
//! of zeros.
//! The rows of V3ad (GPU YC4, card #2806, stop G2) are the GPU's operating
//! points on `/arm-io/sgx`, which iBoot writes: the 13.5 file holds a
//! table of zeros and a count that is too small for the driver's base
//! state ([`GPU_STATE_COUNT_NAME`]). The points are the machine's own
//! (`super::GPU_PERF_STATES`), in the form read on the J293.
//! The rows of V3ae (GPU YC4, card #2806, stop G3) mark the nub of the
//! GPU's coprocessor ([`GPU_NUB`]) as iBoot leaves it: `pre-loaded` and
//! the two segments of V3x again, on the nub. No Apple firmware runs
//! (KX2): the coprocessor that RTBuddy then starts is the machine's model.
//! The rows of V3y (MC6y, card #2776) write the count of stream ids,
//! `sid-count`, on the DARTs of the two PCIe controllers that the machine
//! does not have (`dart-apciec0`, `dart-apciec1`) as [`STREAM_ID_COUNT`],
//! a value of ours marked TR: the 13.5 kernel panics where the count of
//! the tree differs from the count that it takes from the DART. The list
//! of stream ids beside it, `sids`, becomes the node's own `sids-a0`, the
//! form of the file for that count.
//! The rows of V3af (card #3100) are `lp-smb0` and `lp-spih` in
//! `/chosen/asmb`, Reduced Security and the hash of the board's cryptex
//! ticket, only for a machine whose disk has that ticket: the only two
//! properties of the local policy that the fills write.
//! The rows of V3z (MC12c, card #2782) are what iBoot leaves on the nub of
//! a coprocessor that it loaded, here the NVMe coprocessor's
//! ([`ANS_NUB`]) where the machine has the ANS2: `pre-loaded` and
//! `running`, the two segments of its firmware (`segment-names`,
//! `segment-ranges`) and the region of the nub (`region-base`,
//! `region-size`). The file of a restore image has the nub with none of
//! the first four, and RTBuddy of the 13.5 kernel then waits for a
//! firmware service of user space and never starts the coprocessor. The
//! names and the sizes are read on the J293, and every address is our
//! machine's. No Apple firmware runs (KX2): the segments and the region
//! name memory of zeros, and the device model is the coprocessor.
//!
//! **The check (V4)** runs on the filled tree, so that a property that
//! iBoot fills is checked as the fills leave it (MC2, D1). It compares
//! `reg` and `interrupts` of every node of the user's tree whose device
//! the machine has with the machine's map
//! ([`Expect`], made by `apple::model_map` from the addresses of
//! `asahi:W4`), and the tree's identity (`target-type`, `chip-id`) with the
//! machine's. An address of a node is its `reg` translated through the
//! `ranges` of each parent, with the cells of each parent, as m1n1 reads
//! the ADT (T2). A difference refuses the boot and names each node and
//! property that differs, with the machine's value and not the tree's: a
//! value of the user's tree is in no message (V6). A node of the map that
//! the tree lacks is not a difference: it is logged by its path. The
//! machine's addresses never come from the user's file.
//!
//! **The node names of HM2** ([`address_names`]): each range that a node's
//! `reg` names, by the node's path, for the log line of an access that no
//! device decodes.
//!
//! Sources: T2, m1n1 v1.9.9 (MIT): `proxyclient/m1n1/hv/__init__.py` (the
//! memory map entries and `/defaults` `serial-device`, the `AAPL,phandle`
//! of `/arm-io/uart0`), `src/kboot.c` (`random-seed`, `dram-base`,
//! `dram-size`, the `mac-address-*` names, `serial-number`), `src/adt.c`
//! (the cells and `ranges` of a `reg`); T1, the Asahi page "ADT"; T3, XNU
//! `xnu-8796.141.3`, `pexpert/arm/pe_init.c` (the panic region: `/pram`
//! `reg` and `/chosen` `embedded-panic-log-size`, a 32-bit size),
//! `iokit/Kernel/IONVRAM.cpp` (the four `nvram-` properties of `/chosen`),
//! `pexpert/arm/pe_identify_machine.c` and `pexpert/arm/pe_serial.c` (the
//! six frequencies of the running CPU's node, and the UART's clock as the
//! fixed one); T1, the Asahi pages "Clocks" and "Watchdog Timer (WDT)";
//! T4, Linux's `t8103.dtsi` (the reference clock of 24 MHz as the clock of
//! the watchdog, the UART and the I2C buses, and the operating points of
//! the two CPU clusters); T2, `proxyclient/m1n1/adt.py`, `src/kboot_gpu.c`
//! and `proxyclient/experiments/cpu_pstates.py` (the form of a table of
//! operating points and the frequencies of the clusters), `src/adt.h`
//! (`struct adt_segment_ranges`), `proxyclient/m1n1/agx/__init__.py` and
//! `proxyclient/m1n1/hw/uat.py` (what the regions of `sgx` are); T1, the
//! Asahi page "AGX" (the firmware's address space).
//! Read for
//! facts, nothing copied. No Apple file and no user's tree was read: the
//! tests use made-up trees only (F1).

use std::collections::BTreeSet;

use vmlab_hv_firmware::apple::adt::{Foreign, Node, cells64};

use super::nvram;

/// Whether a row writes its property where the node lacks it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// The row writes the property, on each node that its path names.
    Always,
    /// The row writes the property only where the user's tree has it.
    IfPresent,
}

/// Where the value of a row comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The layout of L2d: `kernel_collection::stage` writes it.
    Layout,
    /// The base and the size of RAM.
    RamBase,
    RamSize,
    /// The host's random source, of the size the tree gives the property
    /// (64 bytes where it lacks it).
    RandomSeed,
    /// `iBoot-8422.141.2`, the version of `asahi:U5`, which names 13.5.
    FirmwareVersion,
    /// The machine's chip, where the tree's value is all zeros: iBoot
    /// fills it, and the file of a restore image holds zeros there (MC2,
    /// D1). A value that is not zero stays, and V4 checks it.
    ChipId,
    /// The machine's board ([`super::BOARD_ID`]), only where the tree holds
    /// zeros, as for [`Source::ChipId`]. A value that is not zero stays.
    BoardId,
    /// The machine's identity in the lab (`asahi:V5`).
    UniqueChipId,
    /// The value of a production machine at full security (MU5). Never a
    /// value that turns a check of the guest off (ST5).
    Production(u64),
    /// No source yet: the property stays as the tree has it, and the card
    /// named here brings the source.
    Pending(&'static str),
    /// The identifier of the system volume of the machine's disk, as text
    /// ([`Inputs::boot_uuid`]); nothing where the disk has none.
    BootUuid,
    /// The name of the snapshot that the kernel roots from, as text
    /// ([`RootAuth::snapshot`]); nothing where the disk gives none.
    RootSnapshot,
    /// The root hash of the system volume on the machine's disk in the
    /// form of the user's root hash file ([`RootAuth::blob`]); nothing
    /// where the disk gives none.
    RootHash,
    /// Reduced Security, a 32-bit 1 ([`Inputs::cryptex_ticket`]); nothing
    /// where the disk has no board ticket.
    ReducedSecurity,
    /// The hash of the board's cryptex ticket on the machine's disk
    /// ([`Inputs::cryptex_ticket`]); nothing where the disk has none.
    CryptexTicket,
    /// `running` for the boot CPU, `waiting` for the others.
    CpuState,
    /// The serial number of the m1n1 path, from the machine's identity.
    SerialNumber,
    /// A MAC address: index 0 is the machine's network function's, the
    /// others are made from the machine's identity.
    Mac(u8),
    /// The MAC of the description's bcm57762 NIC, and no fill without one.
    EthernetMac,
    /// The framebuffer of `asahi:N23` in the cells of the root.
    Framebuffer,
    /// The `AAPL,phandle` of `/arm-io/uart0`, the kernel's console (H1).
    ConsolePhandle,
    /// The panic region in the cells of the root: its base, and its size
    /// as iBoot's own region's (V3o).
    PanicRegion,
    /// The most the kernel writes into the panic region: a 32-bit integer,
    /// the region's size in bytes (V3o).
    PanicLogSize,
    /// The empty NVRAM store of V3g (`super::nvram`): the size of a bank,
    /// the number of banks, the bank in use and the size of all banks as
    /// 32-bit integers, and the image of the bank.
    NvramBankSize,
    NvramBankCount,
    NvramCurrentBank,
    NvramTotalSize,
    NvramBank,
    /// The NVRAM part of the NOR flash (V3g, card #2784): its offset in the flash and
    /// its size (`nvram::flash_reg`).
    NvramPartition,
    /// A value of the reading of a real M1 (V3p): a 32-bit integer.
    Reading32(u32),
    /// The same, a 64-bit integer.
    Reading64(u64),
    /// The boot nonce hash of V3q: [`BOOT_NONCE_HASH`], ours.
    BootNonceHash,
    /// The fixed clock of V3r: [`FIXED_FREQUENCY`], on the CPU that boots
    /// and on no other.
    FixedFrequency,
    /// V3s: the board of the tree, `/chosen` `board-id` as the fills leave
    /// it, as a 32-bit integer.
    TunableBoard,
    /// V3s: one half of the chip revision of the tree, `/arm-io`
    /// `chip-revision`, as a 32-bit integer: the high four bits of its low
    /// byte (`true`, the major revision) or the low four (the minor).
    TunableRevision(bool),
    /// V3t: one table of [`VOLTAGE_STATES`], by its index there, where the
    /// tree lacks the property. A table that the tree has stays.
    VoltageStates(usize),
    /// V3u: the region of page tables that the boot stage keeps for one
    /// stream of a display DART, as its first and its last address plus
    /// one: the region of [`Inputs::pt_regions`] of the row's node and of
    /// this stream.
    PtRegion(u32),
    /// V3u: the second-level tables at the start of that region, as the
    /// region's first address and their count, [`L2_TABLES`].
    L2Tables(u32),
    /// V3u: the number of a DART among the DARTs of `/arm-io`, in the
    /// order of the tree, from 0. Only on a node whose `device_type` is
    /// `dart`.
    DartId,
    /// V3v: the tree's own `pmap-io-ranges` and after it each entry of
    /// [`Inputs::io_ranges`] whose address the tree does not name yet.
    IoRanges,
    /// V3w: the address of the region of [`Inputs::gpu_regions`] at this
    /// index, a 64-bit integer.
    GpuRegionBase(usize),
    /// V3w: the size of that region, a 64-bit integer.
    GpuRegionSize(usize),
    /// V3w: the page number of the context table, the first region of
    /// [`Inputs::gpu_regions`]: its address in 16K pages, a 32-bit
    /// integer.
    ContextTablePage,
    /// V3x: [`SEGMENT_NAMES`].
    SegmentNames,
    /// V3x: the two entries of `segment-ranges`, [`segment_ranges`].
    SegmentRanges,
    /// V3y: [`STREAM_ID_COUNT`], a 32-bit integer. Nothing under the
    /// monitors.
    StreamIdCount,
    /// V3ae: 1 as a 32-bit integer, where the machine has the GPU and so
    /// the segments of V3x.
    GpuLoaded,
    /// V3ad: the GPU's operating points, [`gpu_perf_states`], where the
    /// machine has the GPU.
    GpuPerfStates,
    /// V3ad: a count of those points, a 32-bit integer: all of them
    /// (`false`), or those above the first, which is the GPU off
    /// (`true`). Where the machine has the GPU.
    GpuPerfStateCount(bool),
    /// V3ad: 1 as a 32-bit integer, the count of tables of those points,
    /// where the machine has the GPU.
    GpuPerfStateTables,
    /// V3z, V3ac: 1 as a 32-bit integer, where the machine has the
    /// coprocessor ([`Inputs::loaded`]).
    Loaded(Iop),
    /// V3z, V3ac: [`SEGMENT_NAMES`], where the machine has the coprocessor.
    LoadedSegmentNames(Iop),
    /// V3z, V3ac: the two entries of `segment-ranges` of the coprocessor's
    /// segments, from address 0 of its own space.
    LoadedSegmentRanges(Iop),
    /// V3z: the base (`false`) or the size (`true`) of the nub's region,
    /// a 64-bit integer: 0 where the machine has no coprocessor, as a
    /// template that no row names.
    LoadedRegion(bool),
    /// V3y: the bytes of another property of the same node, by its name.
    /// A node without that property gets nothing, and none does under the
    /// monitors.
    Sibling(&'static str),
    /// V3aa: 1 as a 32-bit integer, on a coprocessor that every machine
    /// has and that runs when the boot hands over.
    Running,
}

/// One row of the fills.
#[derive(Clone, Copy, Debug)]
pub struct Fill {
    /// The class of V3.
    pub code: &'static str,
    /// The path of the node; a path that ends in `/*` names each child of
    /// the node before it.
    pub node: &'static str,
    /// The property; `*` names each property of the node.
    pub property: &'static str,
    pub presence: Presence,
    pub source: Source,
}

const fn row(
    code: &'static str,
    node: &'static str,
    property: &'static str,
    presence: Presence,
    source: Source,
) -> Fill {
    Fill {
        code,
        node,
        property,
        presence,
        source,
    }
}

use Presence::{Always, IfPresent};

/// The fills of V3, by class.
pub const FILLS: &[Fill] = &[
    // V3a: the memory map, the layout of L2d (M6, M7, M8).
    row(
        "V3a",
        "/chosen/memory-map",
        "DeviceTree",
        Always,
        Source::Layout,
    ),
    row(
        "V3a",
        "/chosen/memory-map",
        "TrustCache",
        Always,
        Source::Layout,
    ),
    row(
        "V3a",
        "/chosen/memory-map",
        "Kernel-mach_header",
        Always,
        Source::Layout,
    ),
    row("V3a", "/chosen/memory-map", "SEPFW", Always, Source::Layout),
    row(
        "V3a",
        "/chosen/memory-map",
        "BootArgs",
        Always,
        Source::Layout,
    ),
    // V3b: RAM and the random seed (M6; m1n1's `kboot.c`).
    row("V3b", "/chosen", "dram-base", Always, Source::RamBase),
    row("V3b", "/chosen", "dram-size", Always, Source::RamSize),
    row("V3b", "/chosen", "random-seed", Always, Source::RandomSeed),
    // V3c: the two firmware version strings (M6, `asahi:I1`).
    row(
        "V3c",
        "/chosen",
        "firmware-version",
        Always,
        Source::FirmwareVersion,
    ),
    row(
        "V3c",
        "/chosen",
        "system-firmware-version",
        Always,
        Source::FirmwareVersion,
    ),
    // V3d: the chip and the board from the tree, the unique number from the
    // machine (`asahi:V4`, T1). A chip or a board of zeros is unfilled: the
    // machine's. The kernel compares the board with the one that the
    // cryptex ticket is for (card #3100, G640).
    row("V3d", "/chosen", "chip-id", IfPresent, Source::ChipId),
    row("V3d", "/chosen", "board-id", IfPresent, Source::BoardId),
    row(
        "V3d",
        "/chosen",
        "unique-chip-id",
        Always,
        Source::UniqueChipId,
    ),
    // V3e: the security state of a production machine at full security
    // (*from memory*, MU5: MC2 reads the names, MC5 the kernel's reaction).
    row(
        "V3e",
        "/chosen",
        "effective-production-status-ap",
        IfPresent,
        Source::Production(1),
    ),
    row(
        "V3e",
        "/chosen",
        "effective-security-mode-ap",
        IfPresent,
        Source::Production(1),
    ),
    row(
        "V3e",
        "/chosen",
        "certificate-production-status",
        IfPresent,
        Source::Production(1),
    ),
    row(
        "V3e",
        "/chosen",
        "certificate-security-mode",
        IfPresent,
        Source::Production(1),
    ),
    // The file of a restore image has no such name, and the kernel ends the
    // check of a cryptex ticket with "not found" without it (card #3100,
    // G641), so this row writes it always.
    row(
        "V3e",
        "/chosen",
        "security-domain",
        Always,
        Source::Production(1),
    ),
    // V3f: the boot volume, the manifest hash and the nonce (*from
    // memory*): B6, B3 and ST3.
    // `boot-uuid` is written where the machine's disk has a system volume
    // ([`Inputs::boot_uuid`]), whether the file has the property or not:
    // the published `IOFindBSDRoot` (`iokit/bsddev/IOKitBSDInit.cpp`)
    // reads it as a C string, publishes it, and waits for the media that
    // answers to it. Without it the kernel waits for an HFS volume (card
    // #2782, stop S6).
    row("V3f", "/chosen", "boot-uuid", Always, Source::BootUuid),
    // The driver that publishes the root's media says on the console that
    // it uses `apfs-preboot-uuid`, and it publishes the volume of that
    // identifier (card #2782, stop S7, on our model): with the system
    // volume's it publishes the system volume, with the Preboot volume's
    // the Preboot volume, which is no root. So the property has the same
    // identifier as `boot-uuid`: the one of the volume group, as on a Mac
    // (card #3262, stop G1610), which names the folder of the Preboot
    // volume too (FB12). On a disk of 13.5 it is the system volume's.
    row(
        "V3f",
        "/chosen",
        "apfs-preboot-uuid",
        Always,
        Source::BootUuid,
    ),
    // The root's authentication (card MC12d, #2787, stop S9; measured by
    // boots of the 13.5 kernel). The kernel mounts its root only when the
    // APFS driver has authenticated it: the driver takes the root hash
    // from `system-volume-auth-blob` of `/chosen/secure-boot-hashes` and
    // the snapshot to root from by `root-snapshot-name` of `/chosen`, and
    // compares the hash with the seal of that snapshot. On a Mac iBoot
    // writes both after it checked the root hash file against the
    // machine's manifest (B3). Here both come from the machine's disk at
    // each start ([`Inputs::root_auth`]): the hash is the one of the
    // volume on the disk, so the driver's check runs as on a Mac and
    // fails on a volume that does not match its seal (ST5: no check is
    // turned off). It is the one row under `secure-boot-hashes`; no row
    // writes a property of the manifest or of the local policy but
    // `BNCH` (Q8 = O2) and the two of V3af (question 42 of #3092), and a
    // test holds the table to that.
    row(
        "V3f",
        SECURE_BOOT_HASHES,
        ROOT_HASH_NAME,
        Always,
        Source::RootHash,
    ),
    row(
        "V3f",
        "/chosen",
        "root-snapshot-name",
        Always,
        Source::RootSnapshot,
    ),
    row(
        "V3f",
        "/chosen",
        "boot-manifest-hash",
        IfPresent,
        Source::Pending("MC11 (B3, MU14)"),
    ),
    row(
        "V3f",
        "/chosen",
        "boot-objects-nonce",
        IfPresent,
        Source::Pending("MC11 (ST3)"),
    ),
    // V3g: the NVRAM store (T3, `iokit/Kernel/IONVRAM.cpp`: the 13.5
    // kernel reads the size of a bank, the number of banks, the bank in use
    // and the image of that bank from `/chosen`; card MC6b): an empty store
    // of one bank, `nvram::empty_bank`. The file of a restore image gives
    // the kernel a bank size of 0, and the kernel then reads an image that
    // it never made (MC6-REPORT.md). The four are written together, so
    // that the image always has the size that the tree names. The store is
    // new at each boot: keeping it is MC8 (H7, MU10).
    row(
        "V3g",
        "/chosen",
        "nvram-bank-size",
        Always,
        Source::NvramBankSize,
    ),
    row(
        "V3g",
        "/chosen",
        "nvram-bank-count",
        Always,
        Source::NvramBankCount,
    ),
    row(
        "V3g",
        "/chosen",
        "nvram-current-bank",
        Always,
        Source::NvramCurrentBank,
    ),
    row(
        "V3g",
        "/chosen",
        "nvram-proxy-data",
        Always,
        Source::NvramBank,
    ),
    // The size of all banks (*from memory*; the 13.5 kernel does not read
    // it).
    row(
        "V3g",
        "/chosen",
        "nvram-total-size",
        IfPresent,
        Source::NvramTotalSize,
    ),
    // V3g too: where the NVRAM store is in the NOR flash (card #2784, MC7b).
    // The file of a restore image has an empty `reg` on the node `anvram`
    // of the flash, and a running M1 has 8 bytes there (a J293's registry:
    // the length only). The kernel's driver of that node is the NVRAM
    // controller, whose registration publishes `IONVRAM`. The offset and
    // the size are ours: the flash is ours (`nvram::flash_image`).
    row(
        "V3g",
        "/arm-io/spi1/spinor/anvram",
        "reg",
        IfPresent,
        Source::NvramPartition,
    ),
    // V3i: the state of each CPU (M6, m1n1's `smp.c`).
    row("V3i", "/cpus/*", "state", Always, Source::CpuState),
    // V3j: the identity (`asahi:V5`, M9; m1n1's `kboot.c`).
    row("V3j", "/", "serial-number", IfPresent, Source::SerialNumber),
    row(
        "V3j",
        "/chosen",
        "mac-address-ethernet0",
        IfPresent,
        Source::Mac(0),
    ),
    row(
        "V3j",
        "/chosen",
        "mac-address-ethernet1",
        IfPresent,
        Source::Mac(1),
    ),
    row(
        "V3j",
        "/chosen",
        "mac-address-wifi0",
        IfPresent,
        Source::Mac(2),
    ),
    row(
        "V3j",
        "/chosen",
        "mac-address-bluetooth0",
        IfPresent,
        Source::Mac(3),
    ),
    // The MAC of the Broadcom function, which iBoot fills on a real Mac
    // (card #3277, stop G1701): with zeros there Apple's driver gives up
    // before it touches a register. Without a NIC the zeros stay, and the
    // guest has no Ethernet interface, as before.
    row(
        "V3j",
        "/arm-io/apcie/pci-bridge2/lan-1gb",
        "local-mac-address",
        IfPresent,
        Source::EthernetMac,
    ),
    // V3l: the video record's memory and the display's carveouts
    // (`asahi:I10`). No display coprocessor runs on this path (Y2).
    row("V3l", "/vram", "reg", IfPresent, Source::Framebuffer),
    row(
        "V3l",
        "/chosen/carveout-memory-map",
        "*",
        IfPresent,
        Source::Pending("MC16 (Y2)"),
    ),
    // V3n: the console, by the transport of H1 (M8, MU6).
    row(
        "V3n",
        "/defaults",
        "serial-device",
        Always,
        Source::ConsolePhandle,
    ),
    // V3o: the panic region (T3, `pexpert/arm/pe_init.c`): `/pram` `reg`
    // is its base and the size of iBoot's region, which the file of a
    // restore image holds as zeros, and `/chosen`
    // `embedded-panic-log-size` the most the kernel writes there, which
    // the file lacks. Without both a panic leaves no text in memory.
    row("V3o", "/pram", "reg", Always, Source::PanicRegion),
    row(
        "V3o",
        "/chosen",
        "embedded-panic-log-size",
        Always,
        Source::PanicLogSize,
    ),
    // V3p: the lock block of the memory controller (MS1 Q1, O1), from the
    // reading of a real M1 (J293, macOS 26.6 25G72, `ioreg`, 2026-12-17):
    // the layout of `vmlab_hv_devices::apple::amcc::M1`, where the machine
    // places that block. The 13.5 file has both nodes with no property but
    // `AAPL,phandle`, and its kernel panics without `aperture-count` (MS1).
    // The 26.6 tree's `amcc-ctrr-b` to `-d` have only a name, and the 13.5
    // file lacks them: no row names them.
    lock("aperture-count", Source::Reading32(AMCC.aperture_count)),
    lock(
        "aperture-phys-addr",
        Source::Reading64(AMCC.aperture_phys_addr),
    ),
    lock("aperture-size", Source::Reading32(AMCC.aperture_size)),
    lock("plane-count", Source::Reading32(AMCC.plane_count)),
    lock("plane-stride", Source::Reading32(AMCC.plane_stride)),
    lock(
        "broadcast-reg-offset",
        Source::Reading32(AMCC.broadcast.offset as u32),
    ),
    lock("broadcast-reg-mask", Source::Reading32(AMCC.broadcast.mask)),
    lock(
        "broadcast-reg-value",
        Source::Reading32(AMCC.broadcast.value),
    ),
    lock(
        "cache-status-reg-offset",
        Source::Reading32(AMCC.cache_status.offset as u32),
    ),
    lock(
        "cache-status-reg-mask",
        Source::Reading32(AMCC.cache_status.mask),
    ),
    lock(
        "cache-status-reg-value",
        Source::Reading32(AMCC.cache_status.value),
    ),
    ctrr(
        "lower-limit-reg-offset",
        Source::Reading32(AMCC.lower_limit.offset as u32),
    ),
    ctrr(
        "lower-limit-reg-mask",
        Source::Reading32(AMCC.lower_limit.mask),
    ),
    ctrr(
        "upper-limit-reg-offset",
        Source::Reading32(AMCC.upper_limit.offset as u32),
    ),
    ctrr(
        "upper-limit-reg-mask",
        Source::Reading32(AMCC.upper_limit.mask),
    ),
    ctrr(
        "enable-reg-offset",
        Source::Reading32(AMCC.enable.offset as u32),
    ),
    ctrr("enable-reg-mask", Source::Reading32(AMCC.enable.mask)),
    ctrr("enable-reg-value", Source::Reading32(AMCC.enable.value)),
    ctrr(
        "lock-reg-offset",
        Source::Reading32(AMCC.lock.offset as u32),
    ),
    ctrr("lock-reg-mask", Source::Reading32(AMCC.lock.mask)),
    ctrr("lock-reg-value", Source::Reading32(AMCC.lock.value)),
    ctrr("page-size-shift", Source::Reading32(AMCC.page_size_shift)),
    // V3q: the boot nonce hash (MC6 Q8, answered O2 by the operator on
    // 2026-12-17; card MC6h): `BNCH` in `/chosen/manifest-properties`, the
    // one property of the boot manifest that the start of the 13.5
    // kernel's AppleImage4 demands (MC6c, a trace). The value is
    // [`BOOT_NONCE_HASH`], ours, mark TR. It is the only row on that node
    // and the only row of a manifest node: no other manifest property is
    // written (ST3, ST5), and a test holds the table to that.
    row(
        "V3q",
        MANIFEST_PROPERTIES,
        BOOT_NONCE_HASH_NAME,
        Always,
        Source::BootNonceHash,
    ),
    // V3af: Reduced Security with the board's cryptex ticket (card #3100,
    // the operator's answer to question 42 of #3092 on 2026-12-24). Both
    // rows write only for a machine whose disk has the ticket of the
    // user's restore image, and they are the only properties of the local
    // policy that any row writes: not `lp-smb1`, no `lp-sip` (ST5).
    // `lp-smb0` says that the owner chose Reduced Security, in which a Mac
    // takes the ticket for a board (Apple Platform Security, pages 37 and
    // 42). It is a 32-bit integer, as every boolean of the node is (T3,
    // `bsd/kern/kern_csr.c`). `lp-spih` is the SHA-384 of the ticket file.
    // The kernel judges Apple's signature and every digest as before.
    row(
        "V3af",
        LOCAL_POLICY,
        REDUCED_SECURITY_NAME,
        Always,
        Source::ReducedSecurity,
    ),
    row(
        "V3af",
        LOCAL_POLICY,
        CRYPTEX_TICKET_NAME,
        Always,
        Source::CryptexTicket,
    ),
    // V3r: the fixed clock of the CPU that boots (card MC6j, MC6i Q16).
    // The 13.5 kernel reads six frequencies from the node of the running
    // CPU (T3, `pexpert/arm/pe_identify_machine.c`), and the file of a
    // restore image has none of them: iBoot adds them. The watchdog's
    // `clock-ids` names the clock number 4, a number below 0x100 and so a
    // clock of that node and no entry of `/arm-io` `clock-frequencies` (T1,
    // "Clocks"). The watchdog's driver reads entry 4 of a table of six, and
    // panics when it is not the rate of the kernel's time (a trace,
    // MC6-REPORT.md "MC6j"). Entry 4 is `fixed-frequency`: mark TR. The
    // row writes that one name, on the one CPU that boots. The five others
    // (`timebase-`, `bus-`, `memory-`, `peripheral-` and `clock-frequency`)
    // have no row: no stop reads them, and the kernel's own default of the
    // timebase is the model's 24 MHz.
    row(
        "V3r",
        "/cpus/*",
        FIXED_FREQUENCY_NAME,
        Always,
        Source::FixedFrequency,
    ),
    // V3s: the board and the chip revision for the kernel's table of
    // register settings (card #2739, MC6q). The 13.5 kext of the power
    // manager reads `/chosen` `chip-id` and then asks its own node for
    // `tunableh-board-id`, and panics when it is absent (a trace:
    // `AppleT8103PMGR::initDriver`, "REQUIRE failed: data"). The kernel
    // holds two more names of the same form, `tunableh-major-rev` and
    // `tunableh-minor-rev`. The file of a restore image has none of the
    // three: iBoot adds them. The values are the tree's own: the board of
    // `/chosen` `board-id` and the two halves of `/arm-io`
    // `chip-revision`, as the fills leave them. Mark TR: the names and the
    // node are one trace, the size of 4 bytes and the halves are ours, and
    // no public text names the properties.
    row(
        "V3s",
        "/arm-io/pmgr",
        TUNABLE_BOARD_NAME,
        Always,
        Source::TunableBoard,
    ),
    row(
        "V3s",
        "/arm-io/pmgr",
        TUNABLE_MAJOR_NAME,
        Always,
        Source::TunableRevision(true),
    ),
    row(
        "V3s",
        "/arm-io/pmgr",
        TUNABLE_MINOR_NAME,
        Always,
        Source::TunableRevision(false),
    ),
    // V3t: the tables of operating points that the 13.5 kext of the power
    // manager demands (card #2744, MC6r). `ApplePMGR::initDriver` panics
    // with "voltage-states<n> not found" for 1, 5, 8 and 11 in turn (a
    // trace). The file of a restore image has the tables 0, 2 and 9 and
    // none of these four: iBoot adds them. The content is
    // [`VOLTAGE_STATES`]. A table that the user's tree has stays.
    row(
        "V3t",
        "/arm-io/pmgr",
        VOLTAGE_STATES[0].name,
        Always,
        Source::VoltageStates(0),
    ),
    row(
        "V3t",
        "/arm-io/pmgr",
        VOLTAGE_STATES[1].name,
        Always,
        Source::VoltageStates(1),
    ),
    row(
        "V3t",
        "/arm-io/pmgr",
        VOLTAGE_STATES[2].name,
        Always,
        Source::VoltageStates(2),
    ),
    row(
        "V3t",
        "/arm-io/pmgr",
        VOLTAGE_STATES[3].name,
        Always,
        Source::VoltageStates(3),
    ),
    // V3u: what iBoot leaves on the nodes of the display's four DARTs
    // (card #2757, MC6v). The file of a restore image has none of these
    // names, and the 13.5 kernel's DART code panics for `dart-disp0` or
    // `dart-dispext0` without them ("Can't ignore lock validation", a
    // trace). **Read on the J293** (the tree of a MacBookPro17,1 after
    // iBoot, `ioreg -p IODeviceTree`): the names, the sizes, which node
    // has which stream, the count of pages of each region and the count
    // 2 of `l2-tt-<n>`. T2, m1n1's `src/dart.c` (`dart_setup_pt_region`),
    // gives the meaning: `pt-region-<n>` is the first and the last
    // address plus one of a region of 16K tables that iBoot keeps for
    // stream n, and `l2-tt-<n>` the region's start and the number of
    // second-level tables there, which translate from the DART's
    // `vm-base` on. The addresses are ours ([`Inputs::pt_regions`]).
    dart("/arm-io/dart-disp0", "pt-region-0", Source::PtRegion(0)),
    dart("/arm-io/dart-disp0", "l2-tt-0", Source::L2Tables(0)),
    dart("/arm-io/dart-disp0", "pt-region-4", Source::PtRegion(4)),
    dart("/arm-io/dart-disp0", "l2-tt-4", Source::L2Tables(4)),
    dart("/arm-io/dart-dcp", "pt-region-0", Source::PtRegion(0)),
    dart("/arm-io/dart-dcp", "l2-tt-0", Source::L2Tables(0)),
    dart("/arm-io/dart-dispext0", "pt-region-0", Source::PtRegion(0)),
    dart("/arm-io/dart-dispext0", "l2-tt-0", Source::L2Tables(0)),
    dart("/arm-io/dart-dispext0", "pt-region-4", Source::PtRegion(4)),
    dart("/arm-io/dart-dispext0", "l2-tt-4", Source::L2Tables(4)),
    dart("/arm-io/dart-dcpext", "pt-region-0", Source::PtRegion(0)),
    dart("/arm-io/dart-dcpext", "l2-tt-0", Source::L2Tables(0)),
    // `dart-id` on every DART of `/arm-io`. Read on the J293: 23 DARTs
    // hold the numbers 0 to 22 in the order of the tree.
    dart("/arm-io/*", DART_ID_NAME, Source::DartId),
    // V3v: the entries that iBoot adds to `/defaults` `pmap-io-ranges`
    // (card #2757). Read on the J293: the tree after iBoot has 127
    // entries, the first 99 equal to the 99 of the 13.5 file of the
    // J274, and then 28 more ([`IBOOT_IO_RANGES`]). T3,
    // `osfmk/arm/pmap/pmap_data.h` and `pmap_data.c`, gives the form of
    // an entry and the rule that no entry may lie in the memory that the
    // kernel manages. The row writes only where the tree has the
    // property: a tree without it is no tree of this kind.
    row(
        "V3v",
        "/defaults",
        IO_RANGES_NAME,
        IfPresent,
        Source::IoRanges,
    ),
    // V3w: the GPU's regions on `/arm-io/sgx` (GPU YC2 of MC17, card
    // #2765). The 13.5 file of the J274 has `sgx` with none of these
    // names: iBoot adds them. **Read on the J293** (the tree of a
    // MacBookPro17,1 after iBoot, `ioreg -p IODeviceTree`): the names,
    // the size of 8 bytes of each, and that the five regions are the five
    // `GUAT` entries of `pmap-io-ranges` in the order of [`GPU_REGIONS`],
    // of 1, 16, 1, 1 and 69 pages. T2 (`proxyclient/m1n1/hw/uat.py`,
    // `src/kboot_gpu.c`) gives the meaning of three: `gpu-region` is the
    // table of the contexts, `gfx-shared-region` the tables of the
    // kernel's half, `gfx-handoff` the handoff structure. The addresses
    // are ours ([`Inputs::gpu_regions`]). A row writes only where the
    // tree has the node.
    gpu("gpu-region-base", Source::GpuRegionBase(0)),
    gpu("gpu-region-size", Source::GpuRegionSize(0)),
    gpu("gfx-shared-region-base", Source::GpuRegionBase(1)),
    gpu("gfx-shared-region-size", Source::GpuRegionSize(1)),
    gpu("gfx-shared-l2-region-base", Source::GpuRegionBase(2)),
    gpu("gfx-shared-l2-region-size", Source::GpuRegionSize(2)),
    gpu("gfx-handoff-base", Source::GpuRegionBase(3)),
    gpu("gfx-handoff-size", Source::GpuRegionSize(3)),
    gpu("gfx-data-base", Source::GpuRegionBase(4)),
    gpu("gfx-data-size", Source::GpuRegionSize(4)),
    // Two regions that the J293 holds as a base and a size of 0 (read on
    // the J293).
    gpu("gfx-data-shared-ro-base", Source::Reading64(0)),
    gpu("gfx-data-shared-ro-size", Source::Reading64(0)),
    gpu("gfx-data-shared-rw-base", Source::Reading64(0)),
    gpu("gfx-data-shared-rw-size", Source::Reading64(0)),
    // The firmware's own half of the GPU's address space: T1 ("AGX") and
    // T2 (`proxyclient/m1n1/agx/__init__.py`), the same on the J293.
    gpu(
        "rtkit-private-vm-region-base",
        Source::Reading64(FIRMWARE_VM_BASE),
    ),
    gpu(
        "rtkit-private-vm-region-size",
        Source::Reading64(FIRMWARE_VM_SIZE),
    ),
    // The page number of the context table (read on the J293: the
    // address of `gpu-region` in 16K pages, 4 bytes; T1 "AGX" names the
    // property beside a register of the coprocessor).
    gpu(CONTEXT_TABLE_PAGE_NAME, Source::ContextTablePage),
    // V3ad: the GPU's operating points on `/arm-io/sgx` (GPU YC4, card
    // #2806, stop G2). A trace of the 13.5 kernel: Apple's GPU driver
    // asks `sgx` for `gpu-num-perf-states`, `perf-state-table-count`,
    // `perf-states` and `perf-states-sram`, in that order, loads one
    // entry of `perf-states` more than the count says, and panics in its
    // firmware's setup where its base state is past the count. The driver
    // also asks for `gpu-perf-base-pstate`; the file has none, and the
    // base state is then 3, as in T2 (`proxyclient/m1n1/agx/initdata.py`).
    // The file's count is below that, and its table is zeros: iBoot
    // writes both. **Read on the J293**: `perf-state-count` is the count
    // of entries of `perf-states`, 8 bytes each (T2's `struct
    // perf_state`, `src/kboot_gpu.c`), `gpu-num-perf-states` is one less,
    // `perf-state-table-count` is 1, and there is neither
    // `perf-states-sram` nor `gpu-perf-base-pstate`. The points are ours
    // (`super::GPU_PERF_STATES`), measured on no chip.
    row(
        "V3ad",
        SGX,
        "perf-state-count",
        Always,
        Source::GpuPerfStateCount(false),
    ),
    row(
        "V3ad",
        SGX,
        "perf-state-table-count",
        Always,
        Source::GpuPerfStateTables,
    ),
    row(
        "V3ad",
        SGX,
        GPU_STATE_COUNT_NAME,
        Always,
        Source::GpuPerfStateCount(true),
    ),
    row("V3ad", SGX, "perf-states", Always, Source::GpuPerfStates),
    // V3x: the segments of the GPU coprocessor's firmware on
    // `/arm-io/gfx-asc` (GPU YC2, card #2765). The 13.5 file has the
    // node with neither name: iBoot adds them when it loads the firmware.
    // The form of an entry is T2's `struct adt_segment_ranges`
    // (`src/adt.h`). **Read on the J293**: two segments of 19 and 69
    // pages, the second the region `gfx-data`, each at the same physical
    // and remapped address, at the start of the firmware's address space
    // one after the other, the last word 1 and 0. No Apple firmware runs
    // (KX2, ST6): both are memory of ours, zeros.
    row(
        "V3x",
        GPU_ASC,
        SEGMENT_NAMES_NAME,
        Always,
        Source::SegmentNames,
    ),
    row(
        "V3x",
        GPU_ASC,
        SEGMENT_RANGES_NAME,
        Always,
        Source::SegmentRanges,
    ),
    // V3ae: the nub of the GPU's coprocessor as iBoot leaves it (GPU YC4,
    // card #2806, stop G3). The file of the J274 has the nub with none of
    // the three names, and Apple's firmware kext for the GPU panics at its
    // start: the firmware "was not loaded by iBoot". With `pre-loaded`
    // alone RTBuddy fails a check in its load of the firmware; with the
    // segments as well it resumes the coprocessor, whose CPU is the
    // machine's model. **Read on the J293**: the nub has `pre-loaded`, 4
    // bytes with the value 1, `segment-names` and `segment-ranges` of 64
    // bytes, and no `running`. The values are those of V3x.
    row("V3ae", GPU_NUB, "pre-loaded", Always, Source::GpuLoaded),
    row(
        "V3ae",
        GPU_NUB,
        SEGMENT_NAMES_NAME,
        Always,
        Source::SegmentNames,
    ),
    row(
        "V3ae",
        GPU_NUB,
        SEGMENT_RANGES_NAME,
        Always,
        Source::SegmentRanges,
    ),
    // V3z: the nub of the NVMe coprocessor as iBoot leaves it (MC12c,
    // card #2782). **Read on the J293**: the nub has `pre-loaded` and
    // `running`, 4 bytes each with the value 1, `segment-names` with the
    // names of V3x and `segment-ranges` of two entries, each at the same
    // physical and remapped address, the last word 1 and 0, the address
    // in the coprocessor's space below 4 GiB. The file of the J274 has
    // `region-base` and `region-size` as templates. The trace of the
    // 13.5 kernel shows RTBuddy asking the nub for these names at its
    // start. The addresses and the sizes are ours ([`Inputs::ans_firmware`]).
    row(
        "V3z",
        ANS_NUB,
        "pre-loaded",
        Always,
        Source::Loaded(Iop::Ans),
    ),
    row("V3z", ANS_NUB, "running", Always, Source::Loaded(Iop::Ans)),
    row(
        "V3z",
        ANS_NUB,
        SEGMENT_NAMES_NAME,
        Always,
        Source::LoadedSegmentNames(Iop::Ans),
    ),
    row(
        "V3z",
        ANS_NUB,
        SEGMENT_RANGES_NAME,
        Always,
        Source::LoadedSegmentRanges(Iop::Ans),
    ),
    row(
        "V3z",
        ANS_NUB,
        "region-base",
        IfPresent,
        Source::LoadedRegion(false),
    ),
    row(
        "V3z",
        ANS_NUB,
        "region-size",
        IfPresent,
        Source::LoadedRegion(true),
    ),
    // V3aa: the nub of the SMC as iBoot leaves it (MC7c, card #2789).
    // The SMC runs its own firmware from before iBoot, so its nub has no
    // segments. **Read on the J293**: `pre-loaded` and `running`, 4 bytes
    // each with the value 1. The file of the J274 has `pre-loaded` as 0
    // and no `running`, and RTBuddy of the 13.5 kernel then never starts
    // the coprocessor's mailbox (stop Y16a of MC7c).
    row("V3aa", SMC_NUB, "pre-loaded", Always, Source::Running),
    row("V3aa", SMC_NUB, "running", Always, Source::Running),
    // V3ab: the nub of the power manager's coprocessor as iBoot leaves
    // a coprocessor whose firmware it loaded (card #2802, GPU YC3, stop
    // G1). The file of the J274 has neither flag. Without `pre-loaded`
    // RTBuddy never starts the PMP, and the power manager driver keeps its
    // clients, the GPU's driver among them, waiting for the whole boot.
    // With `pre-loaded` RTBuddy starts the CPU and boots RTKit; with
    // `running` as well it waits for a message of the coprocessor that no
    // text names, and panics. Ours, marked TR: the J293 was not read.
    row("V3ab", PMP_NUB, "pre-loaded", Always, Source::Running),
    // V3ag: the rest of what iBoot leaves on that nub, on a boot under the
    // monitors only (card #3258, stop G1458). The driver of the 27.3.1
    // kernel refuses a coprocessor that is `pre-loaded` and no more, with
    // and without its segments: iBoot must have loaded the firmware. With
    // the segments and `running` it resumes the coprocessor, whose CPU is
    // the machine's model. The names are those of V3z, and m1n1 names the
    // segments among the properties of this nub (T2). Ours, marked TR.
    row("V3ag", PMP_NUB, "running", Always, Source::Loaded(Iop::Pmp)),
    row(
        "V3ag",
        PMP_NUB,
        SEGMENT_NAMES_NAME,
        Always,
        Source::LoadedSegmentNames(Iop::Pmp),
    ),
    row(
        "V3ag",
        PMP_NUB,
        SEGMENT_RANGES_NAME,
        Always,
        Source::LoadedSegmentRanges(Iop::Pmp),
    ),
    // V3ac: the nubs of the two display coprocessors as iBoot leaves
    // them (card #2804, YC7 of MC16). iBoot loads the DCP's firmware as it
    // loads the NVMe coprocessor's (T2: m1n1 reserves the DCP's firmware
    // from `segment-ranges` of the nub, YB6 of MS6-REPORT.md), so the nub
    // says so with the names of V3z. The 13.5 file of the J274 has none of
    // them, and RTBuddy of the 13.5 kernel then starts the coprocessor's
    // driver and never its mailbox (a trace). With `pre-loaded` alone it
    // panics where it takes the firmware over (a trace). Marked TR: the
    // names rest on the J293's nub of the ANS2, the sizes and every
    // address are ours ([`Inputs::dcp_firmware`]).
    row(
        "V3ac",
        DCP_NUB,
        "pre-loaded",
        Always,
        Source::Loaded(Iop::Dcp),
    ),
    row("V3ac", DCP_NUB, "running", Always, Source::Loaded(Iop::Dcp)),
    row(
        "V3ac",
        DCP_NUB,
        SEGMENT_NAMES_NAME,
        Always,
        Source::LoadedSegmentNames(Iop::Dcp),
    ),
    row(
        "V3ac",
        DCP_NUB,
        SEGMENT_RANGES_NAME,
        Always,
        Source::LoadedSegmentRanges(Iop::Dcp),
    ),
    row(
        "V3ac",
        DCPEXT_NUB,
        "pre-loaded",
        Always,
        Source::Loaded(Iop::Dcpext),
    ),
    row(
        "V3ac",
        DCPEXT_NUB,
        "running",
        Always,
        Source::Loaded(Iop::Dcpext),
    ),
    row(
        "V3ac",
        DCPEXT_NUB,
        SEGMENT_NAMES_NAME,
        Always,
        Source::LoadedSegmentNames(Iop::Dcpext),
    ),
    row(
        "V3ac",
        DCPEXT_NUB,
        SEGMENT_RANGES_NAME,
        Always,
        Source::LoadedSegmentRanges(Iop::Dcpext),
    ),
    // V3y: the count of stream ids of the DARTs of the two PCIe
    // controllers that the machine does not have (MC6y, card #2776).
    // The 13.5 kernel's DART driver compares `sid-count` of the node with
    // a count that it takes from the DART and panics where the two differ
    // (W3 of MC6x). Card #2775 found no register of our DART model that
    // changes the kernel's count, so the tree says the kernel's count.
    // Ours, marked TR, until the J293 is read. With the count alone the
    // driver fails a check of its own on `sids` (stop Y5 of MC6y): the
    // list must have the form of the count. The file has that form in
    // `sids-a0`, beside a `sid-count-a0` that is this count, so `sids`
    // becomes the node's own `sids-a0`. The two `-a0` properties stay.
    row(
        "V3y",
        "/arm-io/dart-apciec0",
        STREAM_ID_COUNT_NAME,
        IfPresent,
        Source::StreamIdCount,
    ),
    row(
        "V3y",
        "/arm-io/dart-apciec1",
        STREAM_ID_COUNT_NAME,
        IfPresent,
        Source::StreamIdCount,
    ),
    row(
        "V3y",
        "/arm-io/dart-apciec0",
        STREAM_IDS_NAME,
        IfPresent,
        Source::Sibling(STREAM_IDS_FORM_NAME),
    ),
    row(
        "V3y",
        "/arm-io/dart-apciec1",
        STREAM_IDS_NAME,
        IfPresent,
        Source::Sibling(STREAM_IDS_FORM_NAME),
    ),
];

/// The property of a DART's count of stream ids (V3y).
pub const STREAM_ID_COUNT_NAME: &str = "sid-count";
/// The property of a DART's list of stream ids (V3y).
pub const STREAM_IDS_NAME: &str = "sids";
/// The property of the same node whose bytes V3y writes there: the list
/// in the form of [`STREAM_ID_COUNT`].
pub const STREAM_IDS_FORM_NAME: &str = "sids-a0";
/// The count of stream ids that V3y writes: the count that the 13.5
/// kernel's DART driver names as the hardware's in its panic (W3 of
/// MC6x, "Hardware config"). Ours, marked TR: no reading of a real M1
/// stands behind it yet.
pub const STREAM_ID_COUNT: u32 = 16;

/// The node of the GPU (V3w).
pub const SGX: &str = "/arm-io/sgx";
/// The node of the GPU's coprocessor (V3x).
pub const GPU_ASC: &str = "/arm-io/gfx-asc";

/// The count of the GPU's operating points above the first, the GPU off
/// (V3ad): what Apple's driver takes for the count of its states.
pub const GPU_STATE_COUNT_NAME: &str = "gpu-num-perf-states";

/// `perf-states` of `/arm-io/sgx` (V3ad): each point of the machine
/// (`super::GPU_PERF_STATES`) as its frequency in Hz and its voltage in
/// mV, two 32-bit integers (T2's `struct perf_state`).
pub fn gpu_perf_states() -> Vec<u8> {
    super::GPU_PERF_STATES
        .iter()
        .flat_map(|(freq, volt)| freq.to_le_bytes().into_iter().chain(volt.to_le_bytes()))
        .collect()
}

/// The nub of the GPU's coprocessor (V3ae).
pub const GPU_NUB: &str = "/arm-io/gfx-asc/iop-gfx-nub";

/// A row of V3w on `/arm-io/sgx`.
const fn gpu(property: &'static str, source: Source) -> Fill {
    row("V3w", SGX, property, Always, source)
}

/// The five regions of the GPU that V3w names by `<name>-base` and
/// `<name>-size`, in the order of the `GUAT` entries of
/// [`IBOOT_IO_RANGES`] (read on the J293): the table of the contexts, the
/// tables of the kernel's half, a second-level table, the handoff
/// structure and the data segment of the coprocessor's firmware.
pub const GPU_REGIONS: [&str; 5] = [
    "gpu-region",
    "gfx-shared-region",
    "gfx-shared-l2-region",
    "gfx-handoff",
    "gfx-data",
];
/// The start of the firmware's half of the GPU's address space, **E**:
/// T1 ("AGX": the private region of the coprocessor, which lines up with
/// this property) and T2 (`proxyclient/m1n1/agx/__init__.py`).
pub const FIRMWARE_VM_BASE: u64 = 0xffff_ff80_0000_0000;
/// Its size, **E**: the kernel's half starts right after it (T2), at the
/// address that T1 gives. The J293 holds the same.
pub const FIRMWARE_VM_SIZE: u64 = 0x20_0000_0000;
/// The property of the context table's page number (V3w).
pub const CONTEXT_TABLE_PAGE_NAME: &str = "ttbat-phys-addr-base";
/// `segment-names` and `segment-ranges` of an ASC's node (T2,
/// `src/kboot.c`).
pub const SEGMENT_NAMES_NAME: &str = "segment-names";
pub const SEGMENT_RANGES_NAME: &str = "segment-ranges";
/// The names of the two segments of V3x, as a Mach-O names its code and
/// its data (read on the J293).
pub const SEGMENT_NAMES: &str = "__TEXT;__DATA";
/// The size of an entry of `segment-ranges` (T2, `struct
/// adt_segment_ranges`): the physical address, the address in the
/// coprocessor's space, the remapped address, the size and a last word.
pub const SEGMENT_RANGE_SIZE: usize = 32;

/// `segment-ranges` of V3x: the code segment at `code` and the data
/// segment at `data`, each an address and a size, one after the other
/// from [`FIRMWARE_VM_BASE`] on, the last word 1 for the code and 0 for
/// the data (read on the J293). `None`: a size past 32 bits.
pub fn segment_ranges(code: (u64, u64), data: (u64, u64)) -> Option<Vec<u8>> {
    segment_ranges_from(FIRMWARE_VM_BASE, code, data)
}

/// The node of the SMC's nub (V3aa).
pub const SMC_NUB: &str = "/arm-io/smc/iop-smc-nub";
/// The nub of the power manager's coprocessor (V3ab, card #2802).
pub const PMP_NUB: &str = "/arm-io/pmp/iop-pmp-nub";

/// The node of the DCP's nub (V3ac).
pub const DCP_NUB: &str = "/arm-io/dcp/iop-dcp-nub";

/// The node of the second DCP's nub (V3ac).
pub const DCPEXT_NUB: &str = "/arm-io/dcpext/iop-dcpext-nub";

/// The node of the NVMe coprocessor's nub (V3z).
pub const ANS_NUB: &str = "/arm-io/ans/iop-ans-nub";

/// A coprocessor whose nub says that iBoot loaded its firmware (V3z,
/// V3ac).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Iop {
    /// The NVMe coprocessor (V3z).
    Ans,
    /// The DCP (V3ac).
    Dcp,
    /// The second DCP, `dcpext` (V3ac).
    Dcpext,
    /// The power manager's coprocessor (V3ag).
    Pmp,
}

/// The memory that the boot stage keeps for a coprocessor that iBoot
/// loads (V3z): the code segment, the data segment and the region of the
/// nub, each an address and a size. Zeros: no Apple firmware runs (KX2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadedFirmware {
    pub code: (u64, u64),
    pub data: (u64, u64),
    pub region: (u64, u64),
}

/// `segment-ranges` of two segments whose addresses in the coprocessor's
/// space start at `iova`: the form of [`segment_ranges`].
pub fn segment_ranges_from(iova: u64, code: (u64, u64), data: (u64, u64)) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(2 * SEGMENT_RANGE_SIZE);
    let mut iova = iova;
    for ((address, size), last) in [(code, 1u32), (data, 0)] {
        bytes.extend(address.to_le_bytes());
        bytes.extend(iova.to_le_bytes());
        bytes.extend(address.to_le_bytes());
        bytes.extend(u32::try_from(size).ok()?.to_le_bytes());
        bytes.extend(last.to_le_bytes());
        iova = iova.checked_add(size)?;
    }
    Some(bytes)
}

/// A row of V3u.
const fn dart(node: &'static str, property: &'static str, source: Source) -> Fill {
    row("V3u", node, property, Always, source)
}

/// `dart-id` of a DART's node (V3u).
pub const DART_ID_NAME: &str = "dart-id";
/// The second-level tables that `l2-tt-<n>` names at the start of a
/// region: 2, read on the J293 for every stream, and the number that
/// m1n1 writes there (T2, `src/dart.c`).
pub const L2_TABLES: u64 = 2;
/// `pmap-io-ranges` of `/defaults` (V3v; T3, `pmap_data.c`).
pub const IO_RANGES_NAME: &str = "pmap-io-ranges";

/// One region of page tables of a display DART's stream (V3u): the path
/// of the DART's node, the stream, and the region's first address and its
/// last plus one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PtRegion {
    pub node: &'static str,
    pub stream: u32,
    pub start: u64,
    pub end: u64,
}

/// One entry of `pmap-io-ranges` (T3, `pmap_io_range_t` of
/// `osfmk/arm/pmap/pmap_data.h`): 24 bytes, the address, the length, the
/// attributes and a signature of four characters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IoRange {
    pub address: u64,
    pub length: u64,
    pub wimg: u32,
    /// The signature as it reads, `DART`: the entry holds it as a 32-bit
    /// integer, so its bytes are in the reverse order.
    pub signature: [u8; 4],
}

/// The size of an entry of `pmap-io-ranges`.
pub const IO_RANGE_SIZE: usize = 24;

impl IoRange {
    /// The 24 bytes of the entry.
    pub fn encode(&self) -> [u8; IO_RANGE_SIZE] {
        let mut bytes = [0; IO_RANGE_SIZE];
        bytes[..8].copy_from_slice(&self.address.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.length.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.wimg.to_le_bytes());
        bytes[20..].copy_from_slice(&u32::from_be_bytes(self.signature).to_le_bytes());
        bytes
    }
}

/// The attributes of an entry of `pmap-io-ranges`, **read on the J293**
/// (the 28 entries that iBoot adds), with the names of T3's
/// `pmap_data.h` for the bits that it names.
pub mod io_range {
    /// A page of device registers that the kernel's protected layer owns:
    /// the attribute of every entry of the 13.5 file, and of the entries
    /// `RVBR` and `CPMU`.
    pub const DEVICE: u32 = 0x4007;
    /// Memory carved out by the boot loader (bit 30) that is kept in the
    /// hibernation image (bit 29): the tables of a display stream and the
    /// regions of the GPU.
    pub const CARVEOUT: u32 = 0x6000_4002;
    /// The same with the cache attribute of the display's own regions.
    pub const CARVEOUT_DISPLAY: u32 = 0x6000_4016;
    /// The attribute of the entry `SMKD`.
    pub const SMKD: u32 = 0x0c00_0000;
    /// The attribute of the last entry `GUAT`.
    pub const PLAIN: u32 = 0x4002;
}

/// One kind of the entries that iBoot adds to `pmap-io-ranges` (V3v), in
/// the order of the J293's tree: the signature, the attributes, and what
/// the entry names. **Read on the J293**: the signatures, the attributes,
/// the counts, the order and the sizes; every address is our machine's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IbootRange {
    /// The first page of a CPU's implementation registers, where the
    /// reset address is: one entry for each of the 8 CPUs.
    ResetVector,
    /// The page 0x20000 below it in the same CPU's block: one for each
    /// CPU.
    CpuPmu,
    /// A region of 16 pages of the boot loader's memory.
    Smkd,
    /// The region of page tables of a display stream, by its index in
    /// the six regions.
    DisplayTables(usize),
    /// A region of the GPU of this many pages, with these attributes.
    Gpu(u64, u32),
}

/// The 28 entries of V3v in the order of the J293's tree: 8 `RVBR`, 8
/// `CPMU`, 1 `SMKD`, 6 `CARV` (the DCP's, the display's stream 0 and its
/// stream 4, then the same three of the external display) and 5 `GUAT`
/// (1, 16, 1, 1 and 69 pages).
pub const IBOOT_IO_RANGES: [(&[u8; 4], IbootRange); 28] = {
    use IbootRange::*;
    [
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"RVBR", ResetVector),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"CPMU", CpuPmu),
        (b"SMKD", Smkd),
        (b"CARV", DisplayTables(0)),
        (b"CARV", DisplayTables(1)),
        (b"CARV", DisplayTables(2)),
        (b"CARV", DisplayTables(3)),
        (b"CARV", DisplayTables(4)),
        (b"CARV", DisplayTables(5)),
        (b"GUAT", Gpu(1, io_range::CARVEOUT_DISPLAY)),
        (b"GUAT", Gpu(16, io_range::CARVEOUT)),
        (b"GUAT", Gpu(1, io_range::CARVEOUT)),
        (b"GUAT", Gpu(1, io_range::CARVEOUT_DISPLAY)),
        (b"GUAT", Gpu(69, io_range::PLAIN)),
    ]
};

/// One table of operating points of V3t: the property of `/arm-io/pmgr`,
/// the form of its entries and the frequency of each entry in MHz.
#[derive(Clone, Copy, Debug)]
pub struct VoltageStates {
    pub name: &'static str,
    pub form: VoltageForm,
    /// The frequency of each entry in MHz, lowest first. Under
    /// [`VoltageForm::Level`] it only gives the voltage of the entry.
    pub mhz: &'static [u32],
}

/// What the two 32-bit words of an entry of a table of V3t hold. The
/// forms are read on the J293 (card #2754): the tree of a MacBookPro17,1
/// after iBoot, by `ioreg -p IODeviceTree` under macOS, as the form and
/// the count of the entries of each table and the frequencies. No voltage
/// of that Mac is here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoltageForm {
    /// The period of the frequency, 65 536 000 divided by the MHz and
    /// rounded down, and then a voltage in mV: the tables of the two CPU
    /// clusters.
    Period,
    /// The frequency in Hz, and then a word of all ones: table 8.
    Hertz,
    /// The number 1, and then a voltage in mV: table 11.
    Level,
}

/// The tables of operating points of V3t on the node of the power manager,
/// in the order in which the 13.5 kext asks for them.
///
/// **The form** of a table is a list of entries of two 32-bit words
/// ([`VoltageForm`]), **read on the J293** (card #2754): the tables 1 and
/// 5 hold a period and a voltage, 5 and 15 entries; table 8 holds 12
/// frequencies in Hz, each with a word of all ones; table 11 holds 3
/// entries of the number 1 and a voltage. Card #2744 had taken T2's `struct
/// perf_state` (a frequency in Hz and a voltage) for all four: the kext
/// reads the second word of the first entry and the first word of every
/// entry and accepts either form (a trace), and a table of no entry makes
/// it fault.
///
/// **The frequencies of the tables 1 and 5** are **E**: the operating
/// points of the E cluster and of the P cluster of T4, Linux's
/// `t8103.dtsi` (`opp-table-0` and `opp-table-1`, `opp-hz`), which m1n1's
/// `proxyclient/experiments/cpu_pstates.py` lists too. The periods read on
/// the J293 are those of the same 5 and 15 frequencies, which also shows
/// that table 1 is the E cluster and table 5 the P cluster.
///
/// **The frequencies of table 8** are **read on the J293**: 12 values
/// from 432 MHz to 1464 MHz. No listed text says which domain they are.
///
/// **The voltages** are **D, ours**: [`voltage_of_ours`], a rule made for
/// this model. No listed text gives a voltage of a CPU operating point,
/// and a voltage of a real chip is a calibration of that chip, which this
/// model does not carry (V6, MD10). The emulated CPU has no voltage, and
/// the trace shows the kext takes these values (and zeros as well). For
/// table 11 the three voltages are those of the rule for 800, 1600 and
/// 2400 MHz, numbers of ours that name no frequency.
pub const VOLTAGE_STATES: [VoltageStates; 4] = [
    VoltageStates {
        name: "voltage-states1",
        form: VoltageForm::Period,
        mhz: &[600, 972, 1332, 1704, 2064],
    },
    VoltageStates {
        name: "voltage-states5",
        form: VoltageForm::Period,
        mhz: &[
            600, 828, 1056, 1284, 1500, 1728, 1956, 2184, 2388, 2592, 2772, 2988, 3096, 3144, 3204,
        ],
    },
    VoltageStates {
        name: "voltage-states8",
        form: VoltageForm::Hertz,
        mhz: &[
            432, 492, 552, 684, 804, 888, 996, 1164, 1236, 1320, 1380, 1464,
        ],
    },
    VoltageStates {
        name: "voltage-states11",
        form: VoltageForm::Level,
        mhz: &[800, 1600, 2400],
    },
];

/// The period that a table of the form [`VoltageForm::Period`] holds for
/// a frequency in MHz.
pub const fn period_of(mhz: u32) -> u32 {
    65_536_000 / mhz
}

/// The voltage in mV that V3t writes beside a frequency in MHz: 500 mV and
/// 1 mV for every 8 MHz, rounded down. A rule of ours (mark D): it rises
/// with the frequency and is the value of no chip.
pub const fn voltage_of_ours(mhz: u32) -> u32 {
    500 + mhz / 8
}

/// The bytes of a table of V3t: the two 32-bit words of each entry in the
/// table's form.
pub fn voltage_states(table: &VoltageStates) -> Vec<u8> {
    table
        .mhz
        .iter()
        .flat_map(|mhz| match table.form {
            VoltageForm::Period => [period_of(*mhz), voltage_of_ours(*mhz)],
            VoltageForm::Hertz => [mhz * 1_000_000, u32::MAX],
            VoltageForm::Level => [1, voltage_of_ours(*mhz)],
        })
        .flat_map(u32::to_le_bytes)
        .collect()
}

/// The three properties of V3s on the node of the power manager.
pub const TUNABLE_BOARD_NAME: &str = "tunableh-board-id";
pub const TUNABLE_MAJOR_NAME: &str = "tunableh-major-rev";
pub const TUNABLE_MINOR_NAME: &str = "tunableh-minor-rev";

/// The property of the fixed clock on a CPU's node (T3,
/// `pexpert/arm/pe_identify_machine.c`).
pub const FIXED_FREQUENCY_NAME: &str = "fixed-frequency";
/// The fixed clock of V3r in Hz: the 24 MHz reference of the M1.
///
/// The value is **E**, from public texts and equal to the model's own
/// clocks: T4, Linux's `t8103.dtsi`, has one fixed reference clock of
/// 24 MHz (`clkref`) and names it as the clock of the watchdog, of the
/// UART and of each I2C bus; T1, "Watchdog Timer (WDT)", says the
/// watchdog's counter runs at 24 MHz, and "Clocks" that the clocks of the
/// CPU's node are 24 MHz; T3, `pexpert/arm/pe_serial.c`, takes the UART's
/// clock from the fixed frequency. It is the rate of the watchdog's counter
/// in the model (`wdt::FREQUENCY`) and of the machine's counter, which a
/// test holds equal. It is no reading of a machine and no identity or
/// calibration value (V6, MD10).
///
/// That the clock number 4 of the tree is this property is **TR**: the
/// J274's tree gives the number 4 to the watchdog, two UARTs and four I2C
/// buses, which are the users of the reference clock in T4, and with the
/// property the 13.5 kernel's watchdog driver reads 24,000,000 where it
/// read 0 (MC6j). The size is **D**: 8 bytes where the tree lacks the
/// property, since the kernel takes 8 bytes or 4 (T3).
pub const FIXED_FREQUENCY: u64 = vmlab_hv_devices::apple::wdt::FREQUENCY;

/// The node of the properties of the boot manifest, which iBoot fills from
/// the manifest that it verified. The file of a restore image holds it with
/// placeholder properties and no manifest tag (MC6c).
pub const MANIFEST_PROPERTIES: &str = "/chosen/manifest-properties";
/// The manifest tag of the boot nonce hash (T3,
/// `EXTERNAL_HEADERS/img4/nonce.h`).
pub const BOOT_NONCE_HASH_NAME: &str = "BNCH";

/// The node of the local boot policy, and the two properties of it that the
/// fills write (V3af).
pub const LOCAL_POLICY: &str = "/chosen/asmb";
pub const REDUCED_SECURITY_NAME: &str = "lp-smb0";
pub const CRYPTEX_TICKET_NAME: &str = "lp-spih";

/// The node and the property that hand the 13.5 kernel the root hash of
/// the system volume (card MC12d, stop S9: the names the driver asks the
/// tree for, by a trace of names).
pub const SECURE_BOOT_HASHES: &str = "/chosen/secure-boot-hashes";
pub const ROOT_HASH_NAME: &str = "system-volume-auth-blob";

/// What authenticates the root: read from the machine's disk at each start
/// (`vmlab_hv_firmware::apple::apfs::write::disk::RootAuth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootAuth<'a> {
    /// The name of the system volume's snapshot.
    pub snapshot: &'a str,
    /// The root hash of the volume on the disk, in the form of the user's
    /// root hash file.
    pub blob: &'a [u8],
}
/// The size of the boot nonce hash on this chip: a SHA-384 digest, the size
/// of `/chosen` `boot-manifest-hash` in the tree.
pub const BOOT_NONCE_HASH_SIZE: usize = 48;
/// The boot nonce hash of V3q: 48 bytes of zeros. **Ours, mark TR**: taken
/// from no Apple file, and the hash of no nonce.
///
/// Why a value at all: the start of the 13.5 kernel's AppleImage4 panics
/// when `BNCH` is absent, reads the 48 bytes whole when it is there and
/// compares them with nothing before it goes on (MC6c F1, a trace of the
/// unmodified guest). The operator allowed this one property (Q8 = O2).
///
/// Why zeros: our boot stage verified no boot manifest and holds no boot
/// nonce (`/chosen` `boot-objects-nonce` has no source, V3f), so there is
/// nothing that a hash could be of. A digest of a made-up nonce would look
/// like the record of a verification that never ran. Zeros state that
/// plainly, and they are the value that every stop past the kext was
/// measured with (MC6d to MC6f).
///
/// What it does not do: the kext keeps the value as the shadow that a
/// manifest's nonce is validated against later (T3,
/// `bsd/kern/code_signing/ppl.c`). No manifest that Apple signed carries
/// a nonce that hashes to it, so it makes no later check pass (MC6c F3).
pub const BOOT_NONCE_HASH: [u8; BOOT_NONCE_HASH_SIZE] = [0; BOOT_NONCE_HASH_SIZE];

/// The layout of the memory controller's lock block (V3p).
const AMCC: vmlab_hv_devices::apple::amcc::Layout = vmlab_hv_devices::apple::amcc::M1;

/// The node of V3p's properties of the aperture.
pub const LOCK_REGS_AMCC: &str = "/chosen/lock-regs/amcc";
/// The node of V3p's properties of the read-only region.
pub const LOCK_REGS_CTRR_A: &str = "/chosen/lock-regs/amcc/amcc-ctrr-a";

/// A row of V3p on `/chosen/lock-regs/amcc`.
const fn lock(property: &'static str, source: Source) -> Fill {
    row("V3p", LOCK_REGS_AMCC, property, Always, source)
}

/// A row of V3p on `/chosen/lock-regs/amcc/amcc-ctrr-a`.
const fn ctrr(property: &'static str, source: Source) -> Fill {
    row("V3p", LOCK_REGS_CTRR_A, property, Always, source)
}

/// What the fills read of the machine.
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    pub ram_base: u64,
    pub ram_size: u64,
    /// The machine's chip, for a `chip-id` of zeros (V3d).
    pub chip_id: u32,
    pub unique_chip_id: u64,
    /// The address of the machine's network function, if it has one.
    pub ethernet0: Option<[u8; 6]>,
    /// The framebuffer's base and size.
    pub framebuffer: (u64, u64),
    /// The panic region's base and size (V3o).
    pub panic_region: (u64, u64),
    /// The regions of page tables of the display's DARTs (V3u).
    pub pt_regions: &'a [PtRegion],
    /// The entries that the boot stage adds to `pmap-io-ranges` (V3v).
    pub io_ranges: &'a [IoRange],
    /// The GPU's regions, each its address and its size, in the order of
    /// [`GPU_REGIONS`] (V3w).
    pub gpu_regions: &'a [(u64, u64)],
    /// The first segment of the GPU coprocessor's firmware: its address
    /// and its size (V3x).
    pub gpu_firmware: (u64, u64),
    /// The memory of the NVMe coprocessor's firmware, where the machine
    /// has the ANS2 (V3z).
    pub ans_firmware: Option<LoadedFirmware>,
    /// The memory of the firmware of the DCP and of the second DCP, in
    /// that order (V3ac); `None` where the machine has none.
    pub dcp_firmware: Option<[LoadedFirmware; 2]>,
    /// The memory of the power manager's firmware, on a boot under the
    /// monitors (V3ag).
    pub pmp_firmware: Option<LoadedFirmware>,
    /// The identifier of the volume group of the system volume on the
    /// machine's `apple_nvme` disk, or of the volume itself in no group, read from the disk at each start and kept nowhere; `None`
    /// where the machine has no such disk or the disk has no container
    /// with one system volume.
    pub boot_uuid: Option<[u8; 16]>,
    /// What authenticates the root volume, read from the same disk at each
    /// start and kept nowhere; `None` where the disk has no sealed system
    /// volume with a snapshot or no root hash file on its Preboot volume.
    pub root_auth: Option<RootAuth<'a>>,
    /// The SHA-384 of the board's cryptex ticket on the same disk, computed
    /// from the file at each start; `None` where the disk has none.
    pub cryptex_ticket: Option<[u8; 48]>,
    /// Whether the machine declares a `gpu` (`gpu = "agx"`). A machine
    /// without one is headless, and the rows of [`REMOVALS`] of
    /// [`When::NoGpu`] apply to it (card #2859).
    pub gpu: bool,
    /// Whether the kernel runs under the monitors, as one of macOS 27 does
    /// (card #3258).
    pub monitored: bool,
    /// The machine's vCPUs: CPU `n` of the machine is the tree's CPU of
    /// `cpu-id` `n`, and the row of [`When::CpuBeyondVcpus`] takes the
    /// CPUs at or above this count out (card #2886).
    pub vcpus: u32,
    /// Fills a buffer from the random source: the host's at a boot, a fixed
    /// pattern under test.
    pub seed: fn(&mut [u8]),
}

impl Inputs<'_> {
    /// The memory of the firmware of `iop`, where the machine has it.
    pub fn loaded(&self, iop: Iop) -> Option<LoadedFirmware> {
        match iop {
            Iop::Ans => self.ans_firmware,
            Iop::Dcp => self.dcp_firmware.map(|[dcp, _]| dcp),
            Iop::Dcpext => self.dcp_firmware.map(|[_, dcpext]| dcpext),
            Iop::Pmp => self.pmp_firmware,
        }
    }
}

/// A node that the boot stage takes out of the tree in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removal {
    /// The path of the node's parent.
    pub parent: &'static str,
    /// The name of the node.
    pub node: &'static str,
    /// The properties of the node that go. Empty: the whole node goes.
    pub properties: &'static [&'static str],
    /// Why its device is outside the goal line. The boot log has it.
    pub reason: &'static str,
    /// On which machines the row applies.
    pub when: When,
}

/// On which machines a row of [`REMOVALS`] applies: a row may depend on the
/// machine's description (card #2859).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// On every machine.
    Always,
    /// On a machine that declares no `gpu` ([`Inputs::gpu`]): a headless
    /// machine, whose GPU is outside its goal line. A machine with `gpu`
    /// keeps the node.
    NoGpu,
    /// On a machine with fewer vCPUs than the tree names CPUs: the row's
    /// node is `*`, each child of its parent whose `cpu-id` is the
    /// machine's vCPU count ([`Inputs::vcpus`]) or above (card #2886).
    CpuBeyondVcpus,
    /// On a boot under the monitors ([`Inputs::monitored`]), a kernel of
    /// macOS 27 (card #3258).
    Monitored,
}

impl When {
    /// Whether a row of this kind applies to the machine of `inputs`.
    pub fn applies(self, inputs: &Inputs<'_>) -> bool {
        match self {
            When::Always => true,
            When::NoGpu => !inputs.gpu,
            // The fill takes only the CPUs at or above the count: a tree
            // that names no more CPUs than the machine has loses none.
            When::CpuBeyondVcpus => true,
            When::Monitored => inputs.monitored,
        }
    }
}

/// The reason of the two rows of the DisplayPort audio (MS6b, card
/// #2878).
const DP_AUDIO_REASON: &str = "the machine has no model of the SIO coprocessor, whose DMA \
     controller the audio interface of the DCP's endpoint av waits for at its start without \
     end, holding the registry busy (MS6b, as S29). The audio of a display link is no part \
     of a stage up to the goal line";

/// The reason of the rows of the analog audio (G363, card #3002).
const AUDIO_REASON: &str = "the machine has no model of the audio DMA controller, the I2S \
     clusters and the converters. The audio is no part of a stage up to the goal line, and \
     the kernel panics in the I2S driver when a program of the guest plays its first sound \
     (G363). Each converter has a control node on its I2C bus and a data node below its I2S \
     cluster, and both go: with the data node alone gone the driver of the control node waits \
     for it without end and holds the registry busy";

/// The reason of the four rows of the type C ports' PCIe (G1463, card
/// #3258).
const TYPE_C_PCIE_REASON: &str = "the machine has nothing behind the PCIe hosts of its type C \
     ports, and no model of the 64 streams of their DARTs: the DART driver of macOS 27 holds \
     them for DARTs of 16 streams and panics on the 64 of the tree, and the driver of the \
     ports takes no other count (G1463)";

/// The reason of the two rows of the DMA blocks of those hosts (G1862, card
/// #3408).
const TYPE_C_PIODMA_REASON: &str = "the PCIe host of a type C port that this DMA block serves \
     and the DART of both are taken out for G1463, and the driver of the block waits without \
     end for the mapper below that DART, holding the registry busy (G1862)";

/// The reason of the two rows of the DisplayPort audio nodes (G1862, card
/// #3408).
const DP_AUDIO_NODE_REASON: &str = "the machine has no model of the SIO coprocessor, whose DMA \
     controller the driver of the DisplayPort audio of macOS 27 waits for without end, holding \
     the registry busy (G1862). The nodes of the display coprocessors name it no more (MS6b)";

/// The reason of the two rows of the JPEG decoder (G3101, card #3748).
const JPEG_REASON: &str = "the machine has no model of the hardware JPEG decoder, whose driver \
     starts on registers that answer 0, and a program of macOS 13.5 that gives it a picture then \
     waits without end (G3101). Without the nodes the system decodes on the CPU";

/// The reason of the row of the CPUs that the machine lacks (MS5f, card
/// #2886, S36 of `MS5-REPORT.md`).
const CPU_REASON: &str = "the machine has fewer vCPUs than the tree names CPUs, and starts \
     only its own: with the 8 CPUs of an M1's tree and 4 vCPUs the kernel waited for the CPUs \
     that never start and the watchdog reset the machine again and again (S36). The tree in \
     memory keeps the CPUs whose cpu-id is below the vCPU count, the E cluster first, as the \
     machine numbers its vCPUs";

/// The nodes, and the properties of nodes, that [`fill`] takes out of the
/// tree in memory, each with its reason (the operator's answer MQ4 = O1 of
/// 2026-12-19: a node whose device is outside the goal line, named here and
/// in the boot log). The user's file on disk is not changed, and a tree
/// that lacks a node or a property of this table is left as it is.
///
/// The first row is form F-e of `MC6-REPORT.md`, section MC12f, measured
/// there and in section MC12g by boots: with the node the guest's boot
/// task of data protection asks the SEP for the storage of the xART
/// volume, a service that this machine's SEP model does not have, and
/// stops (S16). Without it the task says that the platform has no xART
/// and goes on to the boot of the SEP.
///
/// The second and third rows are S29 of `MC6-REPORT.md`, section MC12n:
/// the kernel's registry stays busy because two driver starts never end,
/// each waiting for a service that this machine does not publish. The
/// serial driver of `uart2` (the second serial port, the agent's, AT1)
/// waits for the DMA controller of `dma-parent`, the SIO coprocessor's,
/// which has no model; the same driver serves `uart0` with no DMA
/// property, so `uart2` keeps its node and loses its three DMA
/// properties. The start of the driver of `dp2hdmi-gpio` (the firmware
/// updates of the Mac mini's DisplayPort to HDMI converter) waits in the
/// kernel's wait for a service that this machine does not publish; the
/// node names the DCP and a function of the SMC's PMU, and which of them
/// the driver waits for was not measured.
///
/// The rows of [`When::NoGpu`] are S32 of `MC6-REPORT.md`, section MC12o,
/// and the operator's decision Q1 = O1 of card #2859: Apple's GPU driver
/// gives the GPU's coprocessor work that its model (built for the Asahi
/// driver) does not decode, and panics when its recovery cannot stop the
/// firmware. A machine that declares no `gpu` is headless, so its GPU is
/// outside its goal line: `sgx` and `gfx-asc` (with its nub) go. A machine
/// with `gpu` keeps them.
///
/// The rows of the property `audio` of both DCP nodes are MS6b of
/// `MS6-REPORT.md` (card #2878): the audio interface of the DCP's EPIC
/// endpoint `av` takes the DisplayPort audio node that the property names
/// and waits at its start for that node's DMA controller, the SIO
/// coprocessor's, which has no model (as S29). Without the property the
/// interface ends its start and the registry is not held busy; without
/// only the audio node's DMA properties the kernel stops with a data
/// abort (run t2).
///
/// The rows of the analog audio are G363 (card #3002): 16 s after the first
/// key press at the first window the kernel panicked in the I2S driver, in
/// the process `coreaudiod`, right after accesses to the audio DMA
/// controller, which has no model. The converters go, with their control
/// nodes on the I2C buses and their data nodes below the I2S clusters: with
/// the data nodes alone gone, five boots of five ended with the busy
/// timeout of the registry, held by a converter's control node. The
/// clusters stay and their drivers start as before.
///
/// The rows of [`When::Monitored`] are G1463 of card #3258: the PCIe hosts
/// of the two type C ports and their DARTs go on a boot under the monitors.
/// The 13.5 kernel keeps the four, with the fills of V3y. Four more go there
/// for G1862 of card #3408: the watchdog of macOS 27.3.1 panics when the
/// registry is busy for 60 s, and the DMA block of each of those two hosts
/// and both nodes of the DisplayPort audio held it. Each node names a parent
/// that the tree in memory does not have (`iommu-parent`), or whose driver
/// this machine cannot start (`dma-parent`).
///
/// The rows of `jpeg0` and `jpeg1` are G3101 of card #3748: the two units of
/// the hardware JPEG decoder have no model, and Preview of 13.5 waited for
/// ever in their driver at each JPEG picture. Their two DARTs stay, as the
/// other DARTs that have no master.
///
/// The row of [`When::CpuBeyondVcpus`] is S36 of `MS5-REPORT.md` (MS5e,
/// card #2883) and MS5f (card #2886): a machine of fewer vCPUs than the
/// tree's CPUs loses each child of `/cpus` whose `cpu-id` is its vCPU
/// count or above. vCPU `n` is CPU `n` of the machine, and CPUs 0 to 3 are
/// the E cluster, so the E cluster's CPUs stay first. The two properties
/// that count the CPUs of the tree, `#main-cpus` of `/arm-io/aic` (the
/// count of CPUs) and `clusters` of `/arm-io/pmgr` (the count of cores of
/// each cluster, a word a cluster by `cluster-id`), then count only the
/// CPUs that stay, a cluster with none left dropping off the end of
/// `clusters` ([`Filled::recounted`]). Each is changed only where it
/// holds the counts of the tree's CPUs, so a tree whose property means
/// something else keeps it.
pub const REMOVALS: &[Removal] = &[
    Removal {
        parent: "/arm-io/sep/iop-sep-nub",
        node: "xART",
        properties: &[],
        reason: "the SEP model has no xART service: the anti-replay storage of the SEP is no \
                 part of a stage up to the goal line (MS5, the login window), no open text \
                 gives the format of its requests, and the guest has a path of its own for a \
                 platform with no xART",
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "uart2",
        properties: &["dma-parent", "dma-channels", "dma-types"],
        reason: "the machine has no model of the SIO coprocessor, whose DMA controller the \
                 serial driver of the agent's port waits for without end (S29). The same \
                 driver serves uart0, which has no DMA property, by its own transfers",
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "dp2hdmi-gpio",
        properties: &[],
        reason: "the firmware update of the DisplayPort to HDMI converter is no part of a \
                 stage up to the goal line (MS5, headless), and the start of its driver waits \
                 without end for a service that this machine does not publish (S29)",
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "dcp",
        properties: &["audio"],
        reason: DP_AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "dcpext",
        properties: &["audio"],
        reason: DP_AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "sgx",
        properties: &[],
        reason: "the machine declares no gpu, so it is headless and its GPU is outside its \
                 goal line (MQ4 = O1, card #2859): the GPU coprocessor's model is built for \
                 the Asahi driver, and Apple's GPU driver panics when it fails to stop that \
                 firmware for a recovery (S32)",
        when: When::NoGpu,
    },
    Removal {
        parent: "/arm-io",
        node: "gfx-asc",
        properties: &[],
        reason: "the machine declares no gpu, so it is headless and the GPU's coprocessor is \
                 outside its goal line (MQ4 = O1, card #2859): its model is built for the \
                 Asahi driver, and Apple's GPU driver panics when it fails to stop that \
                 firmware for a recovery (S32)",
        when: When::NoGpu,
    },
    Removal {
        parent: "/arm-io/i2c1",
        node: "audio-tas5770L-speaker",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io/i2c2",
        node: "audio-codec-output",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io/mca0/mca0a",
        node: "audio-loopback",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io/mca1/mca1a",
        node: "audio-tas5770L-speaker",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io/mca3/mca3a",
        node: "audio-codec-output",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io/mca3/mca3b",
        node: "audio-codec-input",
        properties: &[],
        reason: AUDIO_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "apciec0",
        properties: &[],
        reason: TYPE_C_PCIE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "apciec1",
        properties: &[],
        reason: TYPE_C_PCIE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "dart-apciec0",
        properties: &[],
        reason: TYPE_C_PCIE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "dart-apciec1",
        properties: &[],
        reason: TYPE_C_PCIE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "apciec0-piodma",
        properties: &[],
        reason: TYPE_C_PIODMA_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "apciec1-piodma",
        properties: &[],
        reason: TYPE_C_PIODMA_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "dp-audio0",
        properties: &[],
        reason: DP_AUDIO_NODE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "dp-audio1",
        properties: &[],
        reason: DP_AUDIO_NODE_REASON,
        when: When::Monitored,
    },
    Removal {
        parent: "/arm-io",
        node: "jpeg0",
        properties: &[],
        reason: JPEG_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/arm-io",
        node: "jpeg1",
        properties: &[],
        reason: JPEG_REASON,
        when: When::Always,
    },
    Removal {
        parent: "/cpus",
        node: "*",
        properties: &[],
        reason: CPU_REASON,
        when: When::CpuBeyondVcpus,
    },
];

/// The boot log's line for an entry of [`Filled::removed`]: a node is its
/// path, a property is its node's path and its name.
pub fn removal_line(removed: &str, reason: &str) -> String {
    let what = match removed.split_once(' ') {
        Some((node, property)) => format!("property {property} of {node}"),
        None => format!("node {removed}"),
    };
    format!(
        "the device tree's {what} is taken out of the tree in memory, the file is not \
         changed (MQ4): {reason}"
    )
}

/// The boot log's line for an entry of [`Filled::recounted`].
pub fn recount_line(node: &str, property: &str, reason: &str) -> String {
    format!(
        "the device tree's property {property} of {node} counts only the CPUs that stay in the \
         tree in memory, the file is not changed (MQ4): {reason}"
    )
}

/// The `cpu-id` of a child of `/cpus`, where it has one of one word.
fn cpu_id(cpu: &Node) -> Option<u32> {
    cpu.property("cpu-id")
        .filter(|id| id.len() == 4)
        .and_then(word)
}

/// The words of a property that is a whole number of words.
fn words(value: &[u8]) -> Option<Vec<u32>> {
    value
        .len()
        .is_multiple_of(4)
        .then(|| value.chunks(4).filter_map(word).collect())
}

/// The count of cores of each cluster, by `cluster-id`, of the CPUs of
/// `cpus`; `None` where a CPU has no `cluster-id` of one word.
fn cluster_counts(cpus: &[Node]) -> Option<Vec<u32>> {
    let mut counts: Vec<u32> = Vec::new();
    for cpu in cpus {
        let id = cpu
            .property("cluster-id")
            .filter(|id| id.len() == 4)
            .and_then(word)? as usize;
        if id >= counts.len() {
            counts.resize(id + 1, 0);
        }
        counts[id] += 1;
    }
    Some(counts)
}

/// The row of [`When::CpuBeyondVcpus`] (MS5f, card #2886): each child of
/// `/cpus` whose `cpu-id` is `vcpus` or above goes, and the properties
/// that count the tree's CPUs count those that stay (see [`REMOVALS`]). A
/// CPU without a `cpu-id` stays, and [`check_cpus`] refuses the machine
/// where it is one too many.
fn trim_cpus(
    root: &mut Node,
    removal: &Removal,
    vcpus: u32,
    removed: &mut Vec<(String, &'static str)>,
    recounted: &mut Vec<(String, String, &'static str)>,
) {
    let Some(cpus) = root.at_mut(removal.parent) else {
        return;
    };
    let before = cpus.children.clone();
    if before.len() <= vcpus as usize {
        return;
    }
    cpus.children
        .retain(|cpu| cpu_id(cpu).is_none_or(|id| id < vcpus));
    let after = cpus.children.clone();
    if after.len() == before.len() {
        return;
    }
    for cpu in &before {
        if cpu_id(cpu).is_some_and(|id| id >= vcpus) {
            removed.push((
                join(removal.parent, cpu.name().unwrap_or("")),
                removal.reason,
            ));
        }
    }
    let mut recount = |path: &str, name: &str, old: Vec<u32>, new: Vec<u32>| {
        let Some(node) = root.at_mut(path) else {
            return;
        };
        if node.property(name).and_then(words) != Some(old) {
            return;
        }
        node.set(name, new.iter().flat_map(|w| w.to_le_bytes()).collect());
        recounted.push((path.to_string(), name.to_string(), removal.reason));
    };
    recount(
        "/arm-io/aic",
        "#main-cpus",
        vec![before.len() as u32],
        vec![after.len() as u32],
    );
    if let (Some(old), Some(mut new)) = (cluster_counts(&before), cluster_counts(&after)) {
        while new.last() == Some(&0) {
            new.pop();
        }
        recount("/arm-io/pmgr", "clusters", old, new);
    }
}

/// The tree after the fills, and what they did.
#[derive(Clone, Debug)]
pub struct Filled {
    pub tree: Node,
    /// Each node taken out by [`REMOVALS`], its path, and each property,
    /// its node's path and its name: with the reason.
    pub removed: Vec<(String, &'static str)>,
    /// Each property that counts the tree's CPUs and now counts only those
    /// that the row of [`When::CpuBeyondVcpus`] left: its node, its name
    /// and the reason.
    pub recounted: Vec<(String, String, &'static str)>,
    /// Each property written: its node, its name and its class.
    pub written: Vec<(String, String, &'static str)>,
    /// Each property that the tree has and a pending row leaves: its node,
    /// its name and the card that brings its source.
    pub pending: Vec<(String, String, &'static str)>,
    /// Each property with the template flag that no row names, now zeros.
    pub zeroed: Vec<(String, String)>,
}

/// The size of a random seed where the tree lacks one.
pub const SEED_SIZE: usize = 64;
/// The largest random seed that the fills write.
pub const MAX_SEED: usize = 4096;

/// `serial-number` of the machine of identity `id`: the m1n1 path's form,
/// never Apple's form of a real number (V3j).
pub fn serial_number(id: u64) -> String {
    format!("VM{:010X}", id & 0xff_ffff_ffff)
}

/// An identifier of 16 bytes in the text form of `uuid_unparse_upper`: 36
/// characters, the groups of 4, 2, 2, 2 and 6 bytes in order.
pub fn uuid_text(uuid: &[u8; 16]) -> String {
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02X}")).collect() };
    [
        hex(&uuid[..4]),
        hex(&uuid[4..6]),
        hex(&uuid[6..8]),
        hex(&uuid[8..10]),
        hex(&uuid[10..]),
    ]
    .join("-")
}

fn cstring(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

/// An integer in the size that the tree gives the property (4 or 8
/// bytes), else in `default` bytes.
fn integer(existing: Option<&[u8]>, value: u64, default: usize) -> Vec<u8> {
    let size = match existing.map(<[u8]>::len) {
        Some(4) => 4,
        Some(8) => 8,
        _ => default,
    };
    value.to_le_bytes()[..size].to_vec()
}

/// The path of the child `name` of the node at `parent`.
fn join(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

/// The nodes that a row's path names: the node, or each child of the node
/// before `/*`.
fn targets(root: &Node, path: &str) -> Vec<String> {
    match path.strip_suffix("/*") {
        Some(parent) => root
            .at(parent)
            .map(|node| {
                node.children
                    .iter()
                    .filter_map(Node::name)
                    .map(|name| join(parent, name))
                    .collect()
            })
            .unwrap_or_default(),
        None => vec![path.to_string()],
    }
}

/// Whether a machine of `vcpus` vCPUs has every CPU that the filled tree
/// names under `/cpus` (MS5e, card #2883). The machine starts only the
/// CPUs it has, and with fewer the boot stood still until the watchdog
/// reset the machine (S36). The fill takes the CPUs at or above the vCPU
/// count out by their `cpu-id` (MS5f, card #2886), so this refuses only a
/// tree that cannot be trimmed so: a CPU without a `cpu-id` of one word,
/// or two CPUs of one `cpu-id`. A tree without `/cpus` passes.
pub fn check_cpus(root: &Node, vcpus: u32) -> Result<(), String> {
    let named = root.at("/cpus").map_or(0, |cpus| cpus.children.len());
    if named > vcpus as usize {
        return Err(format!(
            "the tree names {named} CPUs under /cpus after the CPUs of a cpu-id of {vcpus} or \
             above were taken out, and the machine has {vcpus} vCPUs: a CPU without a cpu-id \
             of one word, or two CPUs of one cpu-id, cannot be taken out, and the kernel would \
             wait for the CPUs that never start; give each CPU its own cpu-id or the machine \
             {named} vCPUs"
        ));
    }
    Ok(())
}

/// The CPU that boots: the child of `/cpus` whose `cpu-id` is 0, else the
/// first.
fn boot_cpu(root: &Node) -> Option<String> {
    let cpus = root.at("/cpus")?;
    let first = cpus.children.first()?;
    let boot = cpus
        .children
        .iter()
        .find(|cpu| {
            cpu.property("cpu-id")
                .is_some_and(|id| id.iter().all(|b| *b == 0))
        })
        .unwrap_or(first);
    Some(join("/cpus", boot.name()?))
}

/// A `reg` of one entry, `base` and `size`, in two cells each: the cells
/// of the root.
fn one_reg((base, size): (u64, u64)) -> Vec<u8> {
    let mut cells = Vec::new();
    cells.extend(cells64(base));
    cells.extend(cells64(size));
    cells.iter().flat_map(|cell| cell.to_le_bytes()).collect()
}

/// The value of a row for the property `property` of the node `path`, which
/// has `existing` there now. `None`: the row writes nothing.
fn value(
    source: Source,
    root: &Node,
    path: &str,
    existing: Option<&[u8]>,
    inputs: &Inputs<'_>,
    boot: Option<&str>,
) -> Option<Vec<u8>> {
    Some(match source {
        Source::Layout | Source::Pending(_) => return None,
        Source::RamBase => integer(existing, inputs.ram_base, 8),
        Source::RamSize => integer(existing, inputs.ram_size, 8),
        Source::RandomSeed => {
            let size = match existing.map(<[u8]>::len) {
                Some(size @ 1..=MAX_SEED) => size,
                _ => SEED_SIZE,
            };
            let mut seed = vec![0; size];
            (inputs.seed)(&mut seed);
            seed
        }
        Source::FirmwareVersion => cstring(super::FIRMWARE_VERSION),
        Source::ChipId => match existing {
            Some(value) if value.iter().all(|byte| *byte == 0) => {
                integer(existing, u64::from(inputs.chip_id), 4)
            }
            _ => return None,
        },
        Source::BoardId => match existing {
            Some(value) if value.iter().all(|byte| *byte == 0) => {
                integer(existing, u64::from(super::BOARD_ID), 4)
            }
            _ => return None,
        },
        Source::UniqueChipId => integer(existing, inputs.unique_chip_id, 8),
        Source::Production(value) => integer(existing, value, 4),
        Source::CpuState => cstring(if Some(path) == boot {
            "running"
        } else {
            "waiting"
        }),
        Source::SerialNumber => cstring(&serial_number(inputs.unique_chip_id)),
        Source::Mac(index) => {
            let id = inputs.unique_chip_id.to_le_bytes();
            let made = [0x02, id[0], id[1], id[2], id[3], index];
            let mac = match (index, inputs.ethernet0) {
                (0, Some(mac)) => mac,
                _ => made,
            };
            let mut bytes = mac.to_vec();
            bytes.resize(existing.map_or(6, <[u8]>::len).max(6), 0);
            bytes
        }
        // The size of a MAC, whatever the size of the placeholder.
        Source::EthernetMac => inputs.ethernet0?.to_vec(),
        Source::Framebuffer => one_reg(inputs.framebuffer),
        Source::ConsolePhandle => root.at("/arm-io/uart0")?.property("AAPL,phandle")?.to_vec(),
        Source::PanicRegion => one_reg(inputs.panic_region),
        Source::PanicLogSize => u32::try_from(inputs.panic_region.1)
            .ok()?
            .to_le_bytes()
            .to_vec(),
        Source::NvramBankSize => nvram::BANK_SIZE.to_le_bytes().to_vec(),
        Source::NvramBankCount => nvram::BANK_COUNT.to_le_bytes().to_vec(),
        Source::NvramCurrentBank => nvram::CURRENT_BANK.to_le_bytes().to_vec(),
        Source::NvramTotalSize => (nvram::BANK_SIZE * nvram::BANK_COUNT)
            .to_le_bytes()
            .to_vec(),
        Source::NvramBank => nvram::empty_bank(),
        Source::NvramPartition => nvram::flash_reg(),
        Source::Reading32(value) => value.to_le_bytes().to_vec(),
        Source::Reading64(value) => value.to_le_bytes().to_vec(),
        Source::BootNonceHash => BOOT_NONCE_HASH.to_vec(),
        Source::FixedFrequency => {
            if Some(path) != boot {
                return None;
            }
            integer(existing, FIXED_FREQUENCY, 8)
        }
        Source::TunableBoard => {
            let board = root.at("/chosen")?.property("board-id")?;
            word(board)?.to_le_bytes().to_vec()
        }
        Source::TunableRevision(major) => {
            let revision = word(root.at("/arm-io")?.property("chip-revision")?)?;
            let half = if major { revision >> 4 } else { revision } & 0xf;
            half.to_le_bytes().to_vec()
        }
        Source::VoltageStates(index) => {
            if existing.is_some() {
                return None;
            }
            voltage_states(VOLTAGE_STATES.get(index)?)
        }
        Source::PtRegion(stream) => {
            let region = pt_region(inputs, path, stream)?;
            [region.start, region.end]
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .collect()
        }
        Source::L2Tables(stream) => {
            let region = pt_region(inputs, path, stream)?;
            [region.start, L2_TABLES]
                .into_iter()
                .flat_map(u64::to_le_bytes)
                .collect()
        }
        Source::DartId => {
            let (parent, name) = path.rsplit_once('/')?;
            let is_dart = |node: &Node| {
                node.property("device_type")
                    .is_some_and(|kind| kind.split(|byte| *byte == 0).next() == Some(b"dart"))
            };
            let parent = root.at(if parent.is_empty() { "/" } else { parent })?;
            let id = parent
                .children
                .iter()
                .filter(|node| is_dart(node))
                .position(|node| node.name() == Some(name))?;
            (id as u32).to_le_bytes().to_vec()
        }
        Source::IoRanges => {
            let mut bytes = existing?.to_vec();
            let named: BTreeSet<[u8; 8]> = bytes
                .as_chunks::<IO_RANGE_SIZE>()
                .0
                .iter()
                .map(|entry| *entry.first_chunk().expect("an entry's address"))
                .collect();
            for range in inputs.io_ranges {
                if !named.contains(&range.address.to_le_bytes()) {
                    bytes.extend(range.encode());
                }
            }
            bytes
        }
        Source::GpuRegionBase(index) => inputs.gpu_regions.get(index)?.0.to_le_bytes().to_vec(),
        Source::GpuRegionSize(index) => inputs.gpu_regions.get(index)?.1.to_le_bytes().to_vec(),
        Source::ContextTablePage => {
            let (table, _) = inputs.gpu_regions.first()?;
            u32::try_from(table >> 14).ok()?.to_le_bytes().to_vec()
        }
        Source::SegmentNames => {
            // The names are written with the ranges or not at all.
            inputs.gpu_regions.get(GPU_REGIONS.len() - 1)?;
            cstring(SEGMENT_NAMES)
        }
        Source::StreamIdCount => {
            // The driver of the 27.3.1 kernel takes the 64 of the file and
            // no other count (card #3258, G1461).
            if inputs.monitored {
                return None;
            }
            STREAM_ID_COUNT.to_le_bytes().to_vec()
        }
        Source::GpuLoaded => {
            inputs.gpu_regions.get(GPU_REGIONS.len() - 1)?;
            1u32.to_le_bytes().to_vec()
        }
        Source::GpuPerfStates => {
            inputs.gpu_regions.first()?;
            gpu_perf_states()
        }
        Source::GpuPerfStateCount(above_off) => {
            inputs.gpu_regions.first()?;
            let count = super::GPU_PERF_STATES.len() as u32 - u32::from(above_off);
            count.to_le_bytes().to_vec()
        }
        Source::GpuPerfStateTables => {
            inputs.gpu_regions.first()?;
            1u32.to_le_bytes().to_vec()
        }
        Source::BootUuid => cstring(&uuid_text(&inputs.boot_uuid?)),
        Source::RootSnapshot => cstring(inputs.root_auth?.snapshot),
        Source::RootHash => inputs.root_auth?.blob.to_vec(),
        Source::ReducedSecurity => {
            inputs.cryptex_ticket?;
            1u32.to_le_bytes().to_vec()
        }
        Source::CryptexTicket => inputs.cryptex_ticket?.to_vec(),
        Source::Loaded(iop) => {
            inputs.loaded(iop)?;
            1u32.to_le_bytes().to_vec()
        }
        Source::LoadedSegmentNames(iop) => {
            inputs.loaded(iop)?;
            cstring(SEGMENT_NAMES)
        }
        Source::LoadedSegmentRanges(iop) => {
            let firmware = inputs.loaded(iop)?;
            segment_ranges_from(0, firmware.code, firmware.data)?
        }
        Source::LoadedRegion(size) => {
            let (base, length) = inputs.ans_firmware.map_or((0, 0), |f| f.region);
            (if size { length } else { base }).to_le_bytes().to_vec()
        }
        Source::Sibling(name) => {
            // The list goes with the count (V3y).
            if inputs.monitored {
                return None;
            }
            root.at(path)?.property(name)?.to_vec()
        }
        Source::Running => 1u32.to_le_bytes().to_vec(),
        Source::SegmentRanges => segment_ranges(
            inputs.gpu_firmware,
            *inputs.gpu_regions.get(GPU_REGIONS.len() - 1)?,
        )?,
    })
}

/// The region of [`Inputs::pt_regions`] of the node at `path` and of
/// `stream`.
fn pt_region<'a>(inputs: &Inputs<'a>, path: &str, stream: u32) -> Option<&'a PtRegion> {
    inputs
        .pt_regions
        .iter()
        .find(|region| region.node == path && region.stream == stream)
}

/// The first four bytes of a property as a 32-bit integer.
fn word(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?))
}

/// Fill the user's tree `tree` by [`FILLS`] with the machine's `inputs`.
/// Fails when the tree has no `/chosen`.
pub fn fill(tree: &Foreign, inputs: &Inputs<'_>) -> Result<Filled, String> {
    let mut root = tree.root.clone();
    if root.at("/chosen").is_none() {
        return Err("the device tree has no /chosen".into());
    }
    // The removals come first, so that no row fills a node that goes.
    let mut removed = Vec::new();
    let mut recounted = Vec::new();
    for removal in REMOVALS {
        if !removal.when.applies(inputs) {
            continue;
        }
        if removal.when == When::CpuBeyondVcpus {
            trim_cpus(
                &mut root,
                removal,
                inputs.vcpus,
                &mut removed,
                &mut recounted,
            );
            continue;
        }
        let Some(parent) = root.at_mut(removal.parent) else {
            continue;
        };
        let path = join(removal.parent, removal.node);
        if removal.properties.is_empty() {
            let before = parent.children.len();
            parent
                .children
                .retain(|child| child.name() != Some(removal.node));
            if parent.children.len() != before {
                removed.push((path, removal.reason));
            }
            continue;
        }
        let Some(node) = parent
            .children
            .iter_mut()
            .find(|child| child.name() == Some(removal.node))
        else {
            continue;
        };
        for property in removal.properties {
            let before = node.properties.len();
            node.properties.retain(|(name, _)| name != property);
            if node.properties.len() != before {
                removed.push((format!("{path} {property}"), removal.reason));
            }
        }
    }
    let boot = boot_cpu(&root);
    let mut claimed = BTreeSet::new();
    let mut written = Vec::new();
    let mut pending = Vec::new();
    for fill in FILLS {
        for path in targets(&root, fill.node) {
            let Some(node) = root.at(&path) else {
                continue;
            };
            let names: Vec<String> = if fill.property == "*" {
                node.properties
                    .iter()
                    .map(|(name, _)| name.clone())
                    .filter(|name| name != "name")
                    .collect()
            } else {
                vec![fill.property.to_string()]
            };
            for name in names {
                claimed.insert((path.clone(), name.clone()));
                let existing = root.at(&path).and_then(|node| node.property(&name));
                if fill.presence == IfPresent && existing.is_none() {
                    continue;
                }
                if let Source::Pending(card) = fill.source {
                    pending.push((path.clone(), name, card));
                    continue;
                }
                let Some(bytes) =
                    value(fill.source, &root, &path, existing, inputs, boot.as_deref())
                else {
                    continue;
                };
                root.at_mut(&path)
                    .expect("the node of a row")
                    .set(&name, bytes);
                written.push((path.clone(), name, fill.code));
            }
        }
    }
    let mut zeroed = Vec::new();
    for (path, name) in &tree.templates {
        if claimed.contains(&(path.clone(), name.clone())) {
            continue;
        }
        let Some(node) = root.at_mut(path) else {
            continue;
        };
        let Some(size) = node.property(name).map(<[u8]>::len) else {
            continue;
        };
        node.set(name, vec![0; size]);
        zeroed.push((path.clone(), name.clone()));
    }
    Ok(Filled {
        tree: root,
        removed,
        recounted,
        written,
        pending,
        zeroed,
    })
}

/// A node of the machine's map, as V4 checks the user's tree against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expect {
    pub path: String,
    /// The physical address of each `reg` entry by its index.
    pub regs: Vec<(usize, u64)>,
    /// The AIC interrupt at each index of `interrupts`.
    pub interrupts: Vec<(usize, u32)>,
    /// AIC interrupts that `interrupts` holds at some index: those of a
    /// node whose order of interrupts no open text fixes.
    pub among: Vec<u32>,
}

/// The `#address-cells` and `#size-cells` of a node: 2 and 2 where it
/// lacks them, as m1n1 reads the ADT.
fn cells_of(node: &Node) -> (usize, usize) {
    let read = |name: &str| {
        node.property(name)
            .and_then(|value| value.get(..4))
            .map(|value| u32::from_le_bytes(value.try_into().unwrap()) as usize)
            .unwrap_or(2)
    };
    (read("#address-cells"), read("#size-cells"))
}

/// The 32-bit cells of a value.
fn cells(value: &[u8]) -> Vec<u32> {
    value
        .as_chunks::<4>()
        .0
        .iter()
        .map(|cell| u32::from_le_bytes(*cell))
        .collect()
}

/// A number of `count` cells, low word first, at most two.
fn number(cells: &[u32]) -> Option<u64> {
    match cells {
        [] => Some(0),
        [low] => Some(u64::from(*low)),
        [low, high] => Some(u64::from(*low) | u64::from(*high) << 32),
        _ => None,
    }
}

/// The nodes from the root to the node at `path`.
fn chain<'a>(root: &'a Node, path: &str) -> Option<Vec<&'a Node>> {
    let mut nodes = vec![root];
    for part in path.split('/').filter(|part| !part.is_empty()) {
        nodes.push(nodes.last()?.child(part)?);
    }
    Some(nodes)
}

/// Translate `address` of the space of `nodes[last]`'s children up to the
/// root's, through the `ranges` of each node of the chain but the root.
fn translate(nodes: &[&Node], mut address: u64) -> Result<u64, String> {
    for level in (1..nodes.len()).rev() {
        let node = nodes[level];
        let Some(ranges) = node.property("ranges") else {
            continue;
        };
        let (child_cells, size_cells) = cells_of(node);
        let (parent_cells, _) = cells_of(nodes[level - 1]);
        let entry = child_cells + parent_cells + size_cells;
        let ranges = cells(ranges);
        if ranges.is_empty() {
            continue;
        }
        if entry == 0 || child_cells > 2 || parent_cells > 2 || size_cells > 2 {
            return Err("its parent has cells that are not one or two words".into());
        }
        let found = ranges.chunks_exact(entry).find_map(|range| {
            let child = number(&range[..child_cells])?;
            let parent = number(&range[child_cells..child_cells + parent_cells])?;
            let size = number(&range[child_cells + parent_cells..])?;
            if address >= child && address - child < size {
                parent.checked_add(address - child)
            } else {
                None
            }
        });
        address = found.ok_or("it is outside the ranges of its parents")?;
    }
    Ok(address)
}

/// The physical ranges that `reg` of the node at `path` names, each its
/// address and its size.
pub fn reg(root: &Node, path: &str) -> Result<Vec<(u64, u64)>, String> {
    let nodes = chain(root, path).ok_or("the node is not in the tree")?;
    if nodes.len() < 2 {
        return Err("the root has no reg".into());
    }
    let node = nodes[nodes.len() - 1];
    let value = node.property("reg").ok_or("it has no reg")?;
    let (address_cells, size_cells) = cells_of(nodes[nodes.len() - 2]);
    let entry = address_cells + size_cells;
    if entry == 0 || address_cells > 2 || size_cells > 2 {
        return Err("its parent has cells that are not one or two words".into());
    }
    let parent = &nodes[..nodes.len() - 1];
    cells(value)
        .chunks_exact(entry)
        .map(|cells| {
            let address = number(&cells[..address_cells]).expect("two cells");
            let size = number(&cells[address_cells..]).expect("two cells");
            Ok((translate(parent, address)?, size))
        })
        .collect()
}

/// The identity of the machine that V4 checks the tree's against.
pub struct Identity {
    pub target_type: &'static str,
    pub chip_id: u32,
}

/// V4: check the user's tree against the machine's map and identity. `Ok`:
/// the nodes of the map that the tree lacks. `Err`: every difference, by
/// node and property, with the machine's value.
pub fn check(root: &Node, map: &[Expect], identity: &Identity) -> Result<Vec<String>, String> {
    let mut differences = Vec::new();
    if let Some(value) = root.property("target-type")
        && value.split(|b| *b == 0).next() != Some(identity.target_type.as_bytes())
    {
        differences.push(format!("/ target-type is not {}", identity.target_type));
    }
    if let Some(value) = root
        .at("/chosen")
        .and_then(|chosen| chosen.property("chip-id"))
        && value.get(..4) != Some(&identity.chip_id.to_le_bytes()[..])
    {
        differences.push(format!("/chosen chip-id is not {:#x}", identity.chip_id));
    }
    let mut missing = Vec::new();
    for expect in map {
        let Some(node) = root.at(&expect.path) else {
            missing.push(expect.path.clone());
            continue;
        };
        if !expect.regs.is_empty() {
            match reg(root, &expect.path) {
                Ok(found) => {
                    for (index, address) in &expect.regs {
                        if found.get(*index).map(|(at, _)| at) != Some(address) {
                            differences.push(format!(
                                "{} reg {index} is not at {address:#x}",
                                expect.path
                            ));
                        }
                    }
                }
                Err(error) => differences.push(format!("{} reg: {error}", expect.path)),
            }
        }
        let interrupts = node.property("interrupts").map(cells).unwrap_or_default();
        for (index, irq) in &expect.interrupts {
            if interrupts.get(*index) != Some(irq) {
                differences.push(format!("{} interrupt {index} is not {irq}", expect.path));
            }
        }
        for irq in &expect.among {
            if !interrupts.contains(irq) {
                differences.push(format!("{} has no interrupt {irq}", expect.path));
            }
        }
    }
    if differences.is_empty() {
        Ok(missing)
    } else {
        Err(format!(
            "the device tree disagrees with the machine (macos-m1 V4): {}",
            differences.join("; ")
        ))
    }
}

/// HM2: each range that a node's `reg` names, by the node's path, sorted
/// by the address. The subtrees of `/cpus` and `/chosen` name no device
/// addresses, and a `reg` that does not translate is left out.
pub fn address_names(root: &Node) -> Vec<(u64, u64, String)> {
    fn walk(root: &Node, node: &Node, path: &str, out: &mut Vec<(u64, u64, String)>) {
        for child in &node.children {
            let Some(name) = child.name() else {
                continue;
            };
            let path = join(path, name);
            if path == "/cpus" || path == "/chosen" {
                continue;
            }
            if child.property("reg").is_some()
                && let Ok(ranges) = reg(root, &path)
            {
                for (address, size) in ranges {
                    if size > 0 {
                        out.push((address, size, path.clone()));
                    }
                }
            }
            walk(root, child, &path, out);
        }
    }
    let mut out = Vec::new();
    walk(root, root, "/", &mut out);
    out.sort();
    out
}

/// The node of `names` that holds `address`: the smallest range that does.
pub fn node_of(names: &[(u64, u64, String)], address: u64) -> Option<&str> {
    names
        .iter()
        .filter(|(base, size, _)| address >= *base && address - base < *size)
        .min_by_key(|(_, size, _)| *size)
        .map(|(_, _, path)| path.as_str())
}

/// A made-up tree in the form of a user's tree file of the J274, for the
/// tests of this crate and the seam test (F1): the nodes of the machine's
/// map at the machine's addresses, through `ranges` of two entries, with
/// the template flag on the properties that the fills write and on a few
/// that no row names. No value of it comes from an Apple tree.
pub mod testing {
    use vmlab_hv_firmware::apple::adt::{Foreign, Node, cells64};

    use crate::apple::map;

    /// The address of `/arm-io/made-up0`, which no device of the machine
    /// decodes (HM2).
    pub const ABSENT: u64 = 0x2_9000_0000;
    /// The `AAPL,phandle` of `/arm-io/uart0`.
    pub const UART0_PHANDLE: u32 = 0x42;
    /// The bytes of a template property before the fills.
    pub const PLACEHOLDER: u8 = 0xee;
    /// The board number of the made-up tree.
    pub const BOARD_ID: u32 = 0x5a;
    /// The three `reg` entries of the made-up `smc`: the ASC first, as a
    /// real tree has it (MC2, D2), and two made-up blocks after it, none
    /// of them the SRAM window of our map.
    pub const SMC_REGS: [u64; 3] = [map::SMC, 0x2_3e00_8000, 0x2_3e90_0000];

    /// The two ranges of `/arm-io`: child 0 is physical `0x2_0000_0000`
    /// for 256 MiB, and child `0x4000_0000` physical `0x2_1000_0000` to RAM.
    const LOW: (u64, u64, u64) = (0, 0x2_0000_0000, 0x1000_0000);
    const HIGH: (u64, u64, u64) = (0x4000_0000, 0x2_1000_0000, map::RAM - 0x2_1000_0000);

    /// The child address in `/arm-io` of the physical address `address`.
    pub fn io(address: u64) -> u64 {
        if address < HIGH.1 {
            address - LOW.1 + LOW.0
        } else {
            address - HIGH.1 + HIGH.0
        }
    }

    fn cells(values: &[u64]) -> Vec<u32> {
        values.iter().flat_map(|value| cells64(*value)).collect()
    }

    /// A node of `/arm-io` with one `reg` entry of 16 KiB at `address` and
    /// `interrupts`.
    pub fn device(name: &str, address: u64, interrupts: &[u32]) -> Node {
        let node = Node::new(name).cells("reg", &cells(&[io(address), 0x4000]));
        if interrupts.is_empty() {
            node
        } else {
            node.cells("interrupts", interrupts)
        }
    }

    /// A node of `/arm-io` with a `reg` entry of 16 KiB at each address of
    /// `addresses`, in order, and `interrupts`.
    pub fn device_regs(name: &str, addresses: &[u64], interrupts: &[u32]) -> Node {
        let reg: Vec<u64> = addresses
            .iter()
            .flat_map(|address| [io(*address), 0x4000])
            .collect();
        let node = Node::new(name).cells("reg", &cells(&reg));
        if interrupts.is_empty() {
            node
        } else {
            node.cells("interrupts", interrupts)
        }
    }

    /// The made-up `apcie` with its ECAM at `config`: the six shared entries
    /// and four of each port, as our own tree has them.
    pub fn apcie(config: u64) -> Node {
        let mut addresses = vec![
            config,
            map::APCIE_RC,
            map::APCIE_PHY,
            map::APCIE_PHY_IP,
            map::APCIE_AXI,
            0x2_3d2b_c000,
        ];
        for port in 0..3 {
            addresses.extend([
                map::APCIE_PORT[port],
                map::APCIE_LTSSM[port],
                map::APCIE_PORT_PHY[port],
                map::APCIE_PHY_IP,
            ]);
        }
        device_regs("apcie", &addresses, &[]).u32("#ports", 3)
    }

    /// The made-up `usb-drd<port>` with its DWC3 at `dwc3`, and the four
    /// entries of our own tree.
    pub fn usb_drd(port: usize, dwc3: u64) -> Node {
        device_regs(
            &format!("usb-drd{port}"),
            &[
                dwc3,
                map::DWC3[port] + map::DWC3_APPLE,
                map::DWC3_DART[port],
                map::PIPEHANDLER[port],
            ],
            &[],
        )
    }

    /// The made-up tree with the GPU's two nodes as the file of a restore
    /// image has them (GPU YC2, card #2765): `sgx` and `gfx-asc` at the
    /// machine's addresses with a second made-up `reg` entry each, the
    /// mailbox's four interrupts in an order of ours, a made-up value of
    /// the GPU's control loops, and none of the names that V3w and V3x
    /// write.
    pub fn with_gpu(mut tree: Foreign) -> Foreign {
        let irqs: Vec<u32> = [1, 0, 3, 2]
            .iter()
            .map(|n| (map::GPU_MBOX_IRQ + n) as u32)
            .collect();
        let arm_io = tree.root.at_mut("/arm-io").expect("the made-up /arm-io");
        *arm_io = arm_io
            .clone()
            .with(
                device_regs("sgx", &[map::SGX, 0x2_04d0_0000], &[0x50, 0x51])
                    .u32("gpu-made-up-gain", 7)
                    // The form of a restore image's file (GPU YC4, stop
                    // G2): a count below the driver's base state and a
                    // table of zeros, with made-up sizes.
                    .u32("gpu-num-perf-states", 1)
                    .u32("perf-state-count", 0)
                    .bytes("perf-states", &[0; 96]),
            )
            .with(
                device_regs("gfx-asc", &[map::GPU_ASC, 0x2_0605_0000], &irqs)
                    // The nub as a restore image's file has it: no word
                    // of a loaded firmware (GPU YC4, stop G3).
                    .with(Node::new("iop-gfx-nub").u32("made-up-flag", 5)),
            );
        tree
    }

    /// The tree.
    pub fn made_up_tree() -> Foreign {
        let placeholder = |size: usize| vec![PLACEHOLDER; size];
        let mut arm_io = Node::new("arm-io")
            .u32("#address-cells", 2)
            .u32("#size-cells", 2)
            .cells(
                "ranges",
                &cells(&[LOW.0, LOW.1, LOW.2, HIGH.0, HIGH.1, HIGH.2]),
            )
            .with(
                device("uart0", map::UART0, &[map::UART0_IRQ as u32])
                    .u32("AAPL,phandle", UART0_PHANDLE),
            )
            .with(device("aic", map::AIC, &[]))
            .with(device_regs(
                "dockchannel-uart",
                &[map::DOCKCHANNEL, map::DOCKCHANNEL_IRQ],
                &[],
            ))
            .with(device("sep", map::SEP, &[]))
            .with(device("pmgr", map::PMGR, &[]))
            .with(device("wdt", map::WDT, &[map::WDT_IRQ as u32]))
            // An SPMI controller's AIC line is its second interrupt: the
            // first is a line of its own (a made-up number).
            // Its second `reg` is its second queue (card #2778).
            .with(device_regs(
                "nub-spmi",
                &[map::SPMI, map::SPMI_QUEUE2[0]],
                &[0x40, map::SPMI_IRQ as u32],
            ))
            .with(device_regs(
                "nub-spmi1",
                &[map::NUB_SPMI1, map::SPMI_QUEUE2[1]],
                &[0x40, map::NUB_SPMI1_IRQ as u32],
            ))
            .with(device_regs(
                "aop-spmi1",
                &[map::AOP_SPMI1, map::SPMI_QUEUE2[2]],
                &[0x40, map::AOP_SPMI1_IRQ as u32],
            ))
            .with(device("dart-dcp", map::DCP_DART, &[]))
            .with(device("dart-disp0", map::DISP0_DART, &[]))
            .with(device("dart-dcpext", map::DCPEXT_DART, &[]))
            .with(device("dart-dispext0", map::DISPEXT0_DART, &[]));
        // The SPI controller of the NOR flash, whose NVRAM part has an
        // empty `reg` in the file of a restore image (V3g).
        arm_io = arm_io.with(
            device("spi1", map::SPI1, &[map::SPI1_IRQ as u32]).with(
                Node::new("spinor")
                    .with(Node::new("anvram").bytes("reg", &[]))
                    .with(Node::new("syscfg").bytes("reg", &[])),
            ),
        );
        for index in 0..map::I2C_COUNT {
            arm_io = arm_io.with(device(
                &format!("i2c{index}"),
                map::I2C + index as u64 * map::I2C_STRIDE,
                &[(map::I2C_IRQ + index) as u32],
            ));
        }
        for port in 0..2 {
            arm_io = arm_io
                .with(device(&format!("atc-phy{port}"), map::USB2PHY[port], &[]))
                .with(device(
                    &format!("dart-usb{port}"),
                    map::DWC3_DART[port],
                    &[],
                ))
                .with(usb_drd(port, map::DWC3[port]));
        }
        let smc_irqs: Vec<u32> = (0..4).map(|n| (map::SMC_IRQ + n) as u32).collect();
        let arm_io = arm_io
            .with(apcie(map::APCIE_CONFIG))
            .with(device_regs("smc", &SMC_REGS, &smc_irqs))
            // The power manager's coprocessor (card #2802): its mailbox's
            // lines in the order of the J274's file, a second made-up
            // `reg` entry.
            .with(device_regs(
                "pmp",
                &[map::PMP, 0x2_3bc6_0000],
                &[512, 511, 514, 513],
            ))
            .with(device("made-up0", ABSENT, &[]).bytes("calibration-blob", &placeholder(12)));
        let memory_map = Node::new("memory-map")
            .bytes("DeviceTree", &placeholder(16))
            .bytes("preoslog", &placeholder(16));
        let chosen = Node::new("chosen")
            .bytes("dram-base", &placeholder(8))
            .bytes("dram-size", &placeholder(8))
            .bytes("random-seed", &placeholder(32))
            .bytes("unique-chip-id", &placeholder(8))
            .bytes("firmware-version", &placeholder(32))
            .u32("chip-id", 0x8103)
            .u32("board-id", BOARD_ID)
            .bytes("effective-production-status-ap", &placeholder(4))
            .bytes("boot-manifest-hash", &placeholder(48))
            .bytes("nvram-proxy-data", &placeholder(64))
            .bytes("mac-address-wifi0", &placeholder(6))
            .string("made-up-note", "kept")
            .with(memory_map);
        let cpus = Node::new("cpus")
            .with(
                Node::new("cpu0")
                    .u32("cpu-id", 0)
                    .bytes("state", &placeholder(8)),
            )
            .with(
                Node::new("cpu1")
                    .u32("cpu-id", 1)
                    .bytes("state", &placeholder(8)),
            );
        let root = Node::new("device-tree")
            .u32("#address-cells", 2)
            .u32("#size-cells", 2)
            .string("target-type", "J274")
            .bytes("serial-number", &placeholder(16))
            .with(cpus)
            .with(arm_io)
            .with(chosen)
            .with(Node::new("defaults").bytes("serial-device", &placeholder(4)))
            .with(Node::new("vram").cells("reg", &cells(&[0, 0])))
            .with(Node::new("vmlab"));
        let templates = [
            ("/", "serial-number"),
            ("/chosen", "dram-base"),
            ("/chosen", "dram-size"),
            ("/chosen", "random-seed"),
            ("/chosen", "unique-chip-id"),
            ("/chosen", "firmware-version"),
            ("/chosen", "effective-production-status-ap"),
            ("/chosen", "boot-manifest-hash"),
            ("/chosen", "nvram-proxy-data"),
            ("/chosen", "mac-address-wifi0"),
            ("/chosen/memory-map", "DeviceTree"),
            ("/chosen/memory-map", "preoslog"),
            ("/cpus/cpu0", "state"),
            ("/cpus/cpu1", "state"),
            ("/defaults", "serial-device"),
            ("/arm-io/made-up0", "calibration-blob"),
        ];
        Foreign {
            root,
            templates: templates
                .iter()
                .map(|(node, name)| (node.to_string(), name.to_string()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests;
