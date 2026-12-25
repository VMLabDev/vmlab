//! The DART of the Apple M1 (phase asahi, `hv/docs/plans/phase-asahi/
//! DESIGN.md`, K1 and N8, card Z9): the IOMMU in front of each DMA master
//! of the T8103, `apple,t8103-dart` in the Linux tree. A device behind a
//! DART reaches memory by bus addresses (IOVAs), which the DART translates
//! per stream through tables in guest memory.
//!
//! Sources: W4, Linux v6.18 `drivers/iommu/apple-dart.c` (the registers of
//! the T8020 family that the T8103 is, the parameters of `t8103`, the reset
//! that the driver does, the stream command, the error register and its
//! codes) and `drivers/iommu/io-pgtable-dart.c` (the format of the tables:
//! the TTBR, the two levels of a 16K granule and the bits of an entry).
//! Read for facts, nothing copied. No Apple file.
//!
//! | Offset | Register |
//! |---|---|
//! | `0x000` | PARAMS1: the page shift in bits 27 to 24 (14, a 16K page); bit 31, access region protection, on the DARTs that have it (card #2757, TR: the bit that the macOS 13.5 kernel compares with the tree's `dart-options`, found by a search over the register's bits, in no source read) |
//! | `0x004` | PARAMS2: bit 0, bypass supported; bits 15 to 8, the count of slices of the address filter (the DAPF), on the DARTs that have one (card #2768: the place of `NUM_APFS` in the register with the bypass bit of the T8110's DART in m1n1's `proxyclient/m1n1/hw/dart8110.py`, confirmed for this DART by a run: the macOS 13.5 kernel panics when the tree's `filter-data-instance-0` has more entries than this count; mark TR); bit 1, the DART has the lock of CONFIG, on each DART of a node that has a filter (card #2775: found by a search over the register's bits, and it is the place of `SUPPORT_REG_LOCK` in the same register of the T8110's DART in m1n1's `hw/dart8110.py`, as bit 0 and bits 15 to 8 are; mark TR. With the bit the 13.5 kernel reads CONFIG and compares its lock with the lock of the filter, bit 0 of `0x0f0`, `DAPF_LOCK` of m1n1's `hw/dart8020.py`; without it the kernel holds the DART for one with no lock and panics on a DART with a filter, and it panics when the DARTs of one node differ in it. The lock itself is on every DART of the model; which other DARTs of a real T8103 say the bit is not known) |
//! | `0x020` | STREAM_COMMAND: bit 20 invalidates the TLB of the selected streams, bit 2 busy |
//! | `0x034` | STREAM_SELECT: a bit for each of the 16 streams |
//! | `0x040` | ERROR: bit 31 the flag, bits 27 to 24 the stream, bits 11 to 0 the code; a write of 1 clears |
//! | `0x050`, `0x054` | ERROR_ADDR_LO, ERROR_ADDR_HI: the bus address of the error |
//! | `0x060` | CONFIG: bit 15 locks the TCRs and the TTBRs until a reset |
//! | `0x080 + 4 * n` | REMAP n: a byte for each of the streams 4n to 4n+3, the stream that it is mapped to |
//! | `0x0fc` | STREAMS_ENABLE: a bit for each stream |
//! | `0x100 + 4 * sid` | TCR: bit 7 translate, bit 8 bypass, bit 12 bypass of the DAPF |
//! | `0x200 + 16 * sid + 4 * n` | TTBR n of the stream: bit 31 valid, bits 23 to 0 the table address in 4K units |
//!
//! What the model does:
//!
//! - The tables of a 16K granule: a TTBR points at a first-level table of
//!   2048 entries, each covering 32 MiB; an entry points at a second-level
//!   table of 2048 entries, each a 16K page. An entry is valid with bit 0;
//!   its address is in bits 35 to 12. A page entry with bit 8 cannot be
//!   read and with bit 7 cannot be written. TTBR n translates the bus
//!   addresses from `n << 36`; Linux uses TTBR 0 alone (its address space
//!   is 32 bits).
//! - The TLB is the translation that a device sees ([`Window`]): it is made
//!   again from the tables of a stream when the stream's TLB is
//!   invalidated (the stream command, which completes at once), and is
//!   empty after a reset. A change of the tables or of the TCR takes
//!   effect at the invalidation, as on the hardware.
//! - A stream translates when its bit of STREAMS_ENABLE is set and its TCR
//!   has translate. With bypass (when PARAMS2 says so) a bus address is the
//!   physical address. Otherwise the stream reaches nothing.
//! - A write that the TLB does not allow is dropped, and ERROR takes the
//!   stream, the address and the code (no TTBR, no first-level entry, no
//!   page entry, or a write fault), when it holds no error already; the
//!   interrupt is high while the flag is set. A read is not checked (mark
//!   D: the window is plain memory, and a device read leaves no trace in
//!   it): a page that the tables do not map reads zeros, and a page that
//!   may be written and not read (bit 8, which Linux sets on a buffer that
//!   the device only fills) reads the RAM behind it.
//! - The subpage protection of an entry (bits 63 to 40, which Linux sets to
//!   the whole page) and the DAPF are not modelled (mark D).
//!
//! The DART of a real T8103 is at a fixed place in front of a fixed master.
//! Card Z9 places one in front of a test device (`vmlab-hv-vmm`'s
//! `apple.rs`); later cards place the real ones.
//!
//! Card Z24 (I9) gives a DART what iBoot leaves in it: the streams that
//! the boot stage translates through tables of its own
//! ([`Dart::set_boot_streams`]). A power-on, and so a reset of the
//! machine, enables each such stream with translate and its TTBR 0, as the
//! boot stage writes its tables into RAM again. The lock stays the
//! software's to set: m1n1 locks `dart-disp0` itself.
//!
//! Card #2757 (MC6v) adds the four REMAP registers (T2, m1n1's
//! `proxyclient/m1n1/hw/dart8020.py`: `REMAP` at `0x80`, four registers of
//! four bytes, `MAP0` to `MAP3`). At reset each stream is mapped to
//! itself: the 13.5 kernel of macOS reads the first register of a DART
//! and panics when it is not that ("Unexpected SID 3..0 remap", a trace;
//! mark TR). The registers keep what is written, and the model does not
//! apply them: a stream translates through its own TCR and TTBRs (mark
//! D), which is the same thing while each is mapped to itself.

mod window;

use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};

use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

pub use window::Window;

/// The size of the register block (`reg` of a DART of `t8103.dtsi`, and the
/// least that Linux takes).
pub const SIZE: u64 = 0x4000;
/// The streams of a DART of the T8103 (`max_sid_count`).
pub const STREAMS: usize = 16;
/// The TTBRs of each stream.
pub const TTBRS: usize = 4;
/// The page: 16K (PARAMS1).
pub const PAGE_SHIFT: u32 = 14;
pub const PAGE: u64 = 1 << PAGE_SHIFT;
/// The bits of a table index: a 16K table of 8-byte entries.
const INDEX_BITS: u32 = PAGE_SHIFT - 3;
const ENTRIES: u64 = 1 << INDEX_BITS;
/// The output addresses: 36 bits (`oas` of `t8103`).
pub const OUTPUT_BITS: u32 = 36;
/// The bus addresses that one TTBR translates.
pub const TTBR_SPAN_BITS: u32 = PAGE_SHIFT + 2 * INDEX_BITS;

/// The register offsets.
pub mod reg {
    pub const PARAMS1: u64 = 0x000;
    pub const PARAMS2: u64 = 0x004;
    pub const STREAM_COMMAND: u64 = 0x020;
    pub const STREAM_SELECT: u64 = 0x034;
    pub const ERROR: u64 = 0x040;
    pub const ERROR_ADDR_LO: u64 = 0x050;
    pub const ERROR_ADDR_HI: u64 = 0x054;
    pub const CONFIG: u64 = 0x060;
    pub const REMAP: u64 = 0x080;
    pub const STREAMS_ENABLE: u64 = 0x0fc;
    pub const TCR: u64 = 0x100;
    pub const TTBR: u64 = 0x200;
}

pub const PARAMS1_PAGE_SHIFT: u32 = 24;
pub const PARAMS1_ACCESS_REGION_PROTECTION: u32 = 1 << 31;
pub const PARAMS2_BYPASS: u32 = 1 << 0;
pub const PARAMS2_LOCK: u32 = 1 << 1;
pub const PARAMS2_FILTER_SLICES_SHIFT: u32 = 8;
pub const COMMAND_BUSY: u32 = 1 << 2;
pub const COMMAND_INVALIDATE: u32 = 1 << 20;
pub const ERROR_FLAG: u32 = 1 << 31;
pub const ERROR_STREAM_SHIFT: u32 = 24;
pub const CONFIG_LOCK: u32 = 1 << 15;
pub const TCR_TRANSLATE: u32 = 1 << 7;
pub const TCR_BYPASS: u32 = 1 << 8;
pub const TCR_BYPASS_DAPF: u32 = 1 << 12;
pub const TTBR_VALID: u32 = 1 << 31;
const TTBR_ADDRESS: u32 = 0x00ff_ffff;

/// The REMAP registers: one byte for each stream.
pub const REMAPS: usize = STREAMS / 4;

/// REMAP register `n` at reset: each of its four streams mapped to itself.
pub const fn remap_reset(n: usize) -> u32 {
    let first = 4 * n as u32;
    first | (first + 1) << 8 | (first + 2) << 16 | (first + 3) << 24
}

/// The bits of a table entry.
pub const PTE_VALID: u64 = 1 << 0;
pub const PTE_NO_WRITE: u64 = 1 << 7;
pub const PTE_NO_READ: u64 = 1 << 8;
const PTE_ADDRESS: u64 = 0xf_ffff_f000;

/// Why an access was not translated: the code of the error register.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    NoTtbr,
    NoPmd,
    NoPte,
    Write,
    Read,
}

impl Fault {
    pub fn code(self) -> u32 {
        match self {
            Fault::NoTtbr => 1 << 0,
            Fault::NoPmd => 1 << 1,
            Fault::NoPte => 1 << 2,
            Fault::Write => 1 << 3,
            Fault::Read => 1 << 4,
        }
    }
}

/// A page of the TLB: where it is, and whether a device may write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    pub address: u64,
    pub write: bool,
}

/// What the TLB of a stream holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Tlb {
    /// No access.
    #[default]
    Off,
    /// A bus address is the physical address.
    Bypass,
    /// The pages that the tables map, by bus page number.
    Translate(std::collections::BTreeMap<u64, Page>),
}

/// The registers of one stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Stream {
    tcr: u32,
    ttbr: [u32; TTBRS],
}

/// The error register and the line it drives, which the DART and the
/// windows of its streams share: a window reports the writes that it drops.
pub(crate) struct Errors {
    error: u32,
    address: u64,
    irq: Option<Arc<dyn IrqLine>>,
}

impl Errors {
    /// Note a fault of `stream` at `address`, unless an error is held.
    pub(crate) fn report(&mut self, stream: usize, address: u64, fault: Fault) {
        if self.error & ERROR_FLAG != 0 {
            return;
        }
        log::debug!("dart: stream {stream}: {fault:?} at {address:#x}");
        self.error = ERROR_FLAG | ((stream as u32 & 0xf) << ERROR_STREAM_SHIFT) | fault.code();
        self.address = address;
        self.drive();
    }

    fn drive(&self) {
        if let Some(irq) = &self.irq {
            irq.set_level(self.error & ERROR_FLAG != 0);
        }
    }
}

/// A DART of the T8103.
pub struct Dart {
    name: String,
    /// Guest RAM, where the tables are and what a page maps.
    ram: GuestMemory,
    bypass: bool,
    /// Whether PARAMS1 says access region protection (card #2757).
    access_region_protection: bool,
    /// The slices of the address filter that PARAMS2 says (card #2768).
    filter_slices: u8,
    /// Whether PARAMS2 says the lock of CONFIG (card #2775).
    lock: bool,
    config: u32,
    enabled: u32,
    select: u32,
    remap: [u32; REMAPS],
    streams: [Stream; STREAMS],
    /// The TTBRs that each stream last translated through
    /// ([`Dart::display_read`]).
    held: [Option<[u32; TTBRS]>; STREAMS],
    errors: Arc<Mutex<Errors>>,
    windows: Vec<(usize, Window)>,
    /// The streams that the boot stage left translating, with their TTBR
    /// 0 (card Z24).
    boot: Vec<(usize, u32)>,
    /// The streams that STREAMS_ENABLE says at every power-on (card MC6y).
    boot_enabled: u32,
    /// The streams that the boot stage leaves mapped to another stream in
    /// the REMAP registers, each with that stream (card #2804).
    boot_remaps: Vec<(usize, usize)>,
}

/// The registers in a snapshot.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    config: u32,
    enabled: u32,
    select: u32,
    /// Absent in a snapshot from before card #2757: the reset values.
    #[serde(default = "remap_at_reset")]
    remap: [u32; REMAPS],
    streams: Vec<Stream>,
    error: u32,
    address: u64,
    /// Absent in a snapshot from before card #2973.
    #[serde(default)]
    held: Vec<Option<[u32; TTBRS]>>,
}

fn remap_at_reset() -> [u32; REMAPS] {
    std::array::from_fn(remap_reset)
}

impl Dart {
    /// A DART named `name` in the log and in snapshots, in front of guest
    /// RAM `ram`, with bypass supported or not.
    pub fn new(name: impl Into<String>, ram: GuestMemory, bypass: bool) -> Self {
        Self {
            name: name.into(),
            ram,
            bypass,
            access_region_protection: false,
            filter_slices: 0,
            lock: false,
            config: 0,
            enabled: 0,
            select: 0,
            remap: remap_at_reset(),
            streams: [Stream::default(); STREAMS],
            held: [None; STREAMS],
            errors: Arc::new(Mutex::new(Errors {
                error: 0,
                address: 0,
                irq: None,
            })),
            windows: Vec::new(),
            boot: Vec::new(),
            boot_enabled: 0,
            boot_remaps: Vec::new(),
        }
    }

    /// The streams of `mask` are enabled in STREAMS_ENABLE at every
    /// power-on, from now on (card MC6y, stop Y2). The macOS 13.5 kernel
    /// never writes that register of a DART it sets up itself: it gives a
    /// stream its tables and sets translate in the stream's TCR, and the
    /// master behind the stream then reaches memory. So the register says
    /// the stream before the kernel runs (*inferred* from that; Linux
    /// writes every stream there itself, W4). The TCR still decides: an
    /// enabled stream with a TCR of 0 reaches nothing.
    pub fn set_streams_enabled_at_power_on(&mut self, mask: u32) {
        self.boot_enabled = mask & ((1 << STREAMS) - 1);
        self.power_on();
    }

    /// A DART whose PARAMS1 says access region protection (card #2757):
    /// the macOS 13.5 kernel panics when the bit and the tree's
    /// `dart-options` of the node disagree, and the tree asks for it on the
    /// DARTs of the PCIe ports. The model protects no region.
    pub fn set_access_region_protection(&mut self) {
        self.access_region_protection = true;
    }

    /// A DART with an address filter of `slices` slices in PARAMS2 (card
    /// #2768): the macOS 13.5 kernel panics when the tree's filter data of
    /// the node has more entries than the count ("Invalid APF slice
    /// count"). The model filters nothing (mark D).
    pub fn set_filter_slices(&mut self, slices: u8) {
        self.filter_slices = slices;
    }

    /// A DART whose PARAMS2 says that it has the lock of CONFIG (card
    /// #2775). On a DART with an address filter the macOS 13.5 kernel
    /// compares that lock with the lock of the filter (`0x0f0`, which
    /// reads 0: not locked, as CONFIG at reset), and without the bit it
    /// panics ("DART lock (-1) != APF lock (0)"). It also wants the same
    /// of every DART of the node ("inconsistent lock state").
    pub fn set_lock(&mut self) {
        self.lock = true;
    }

    /// The streams that the boot stage leaves translating (card Z24, I9):
    /// each `(stream, ttbr)` is enabled with translate and `ttbr` in its
    /// TTBR 0 at every power-on, from now on. `ttbr` is the register's
    /// value: [`TTBR_VALID`] and the table's address in 4K units, which
    /// [`ttbr`] makes.
    pub fn set_boot_streams(&mut self, streams: &[(usize, u32)]) {
        assert!(streams.iter().all(|(sid, _)| *sid < STREAMS));
        self.boot = streams.to_vec();
        self.power_on();
    }

    /// The streams that the boot stage leaves mapped to another stream
    /// (card #2804, YC7 of MC16): each `(stream, to)` puts `to` in the
    /// byte of `stream` of the REMAP registers at every power-on, from now
    /// on. The macOS 13.5 kernel compares the REMAP register of a DART
    /// whose node has `remap` with what that property names, and panics
    /// when they differ (a trace; mark TR).
    /// The model still translates each stream through its own registers.
    pub fn set_boot_remaps(&mut self, remaps: &[(usize, usize)]) {
        assert!(
            remaps
                .iter()
                .all(|(sid, to)| *sid < STREAMS && *to < STREAMS)
        );
        self.boot_remaps = remaps.to_vec();
        self.power_on();
    }

    /// Wire the interrupt line.
    pub fn set_irq(&mut self, irq: Arc<dyn IrqLine>) {
        let mut errors = self.errors.lock();
        errors.irq = Some(irq);
        errors.drive();
    }

    /// The bus address space of `stream`, as the memory that the device
    /// behind it is given in place of guest RAM. Guest RAM must be mapped
    /// from a file (a memfd): the window maps its pages again.
    pub fn window(&mut self, stream: usize) -> Result<GuestMemory, DeviceError> {
        if stream >= STREAMS {
            return Err(DeviceError::Memory(format!(
                "{}: no stream {stream}",
                self.name
            )));
        }
        if let Some((_, window)) = self.windows.iter().find(|(sid, _)| *sid == stream) {
            return Ok(window.memory());
        }
        let window = Window::new(self.ram.clone(), stream, self.errors.clone())?;
        let memory = window.memory();
        self.windows.push((stream, window));
        Ok(memory)
    }

    /// A read by the device behind `stream` of `bytes.len()` bytes at bus
    /// address `iova`, through the registers and the tables as they are
    /// now (card MC6y, stop Y2). A window serves the TLB of the last
    /// invalidation, which is what Linux keeps current: it invalidates
    /// after it maps. The macOS 13.5 kernel maps a page and invalidates
    /// nothing, as the hardware allows, because a TLB holds no entry for a
    /// page that was not mapped and walks the tables for it. A device
    /// behind such a stream reads and writes with these two. `false`: a
    /// page did not translate, the fault is in the error register, and
    /// nothing more was read.
    pub fn dma_read(&self, stream: usize, iova: u64, bytes: &mut [u8]) -> bool {
        self.read_pages(iova, bytes, |at| {
            self.translate(stream, at, false).inspect_err(|fault| {
                self.errors.lock().report(stream, at, *fault);
            })
        })
    }

    /// A read by the display behind `stream`, as [`Dart::dma_read`] reads.
    /// The macOS 13.5 driver takes the tables of `dart-disp0` away with the
    /// power of the DCP some milliseconds after each call, also behind a
    /// swap, while the display goes on showing the frame (stop G167, card
    /// #2973, mark TR). A stream with no tables then reads through those it
    /// had last, and a page that they do not map is no DART error, because
    /// the DART is off. A stream in bypass needs no tables and reads as
    /// [`Dart::translate`] says.
    ///
    /// This read is the host's, at a time of the host's (a viewer, a
    /// screenshot, a recording), so a page that does not translate is
    /// never a DART error (card #3178, stop G1000: the 13.5 kernel panics
    /// at one). What a real display reads by itself is
    /// [`Dart::display_fetch`].
    pub fn display_read(&self, stream: usize, iova: u64, bytes: &mut [u8]) -> bool {
        let held = self.display_held(stream);
        self.read_pages(iova, bytes, |at| match &held {
            Some(held) => {
                Ok((walk(&self.ram, held, at)? & PTE_ADDRESS & !(PAGE - 1)) | (at & (PAGE - 1)))
            }
            None => self.translate(stream, at, false),
        })
    }

    /// The display behind `stream` starts to read `len` bytes at `iova`, a
    /// surface that a swap names: a page that is not mapped is a fault in
    /// the error register, as a real display makes it. Nothing is read.
    /// While the stream is off nothing faults, as in
    /// [`Dart::display_read`]. `false`: a page did not translate.
    pub fn display_fetch(&self, stream: usize, iova: u64, len: u64) -> bool {
        if self.display_held(stream).is_some() {
            return true;
        }
        let Some(end) = iova.checked_add(len) else {
            return false;
        };
        let mut at = iova;
        while at < end {
            if let Err(fault) = self.translate(stream, at, false) {
                self.errors.lock().report(stream, at, fault);
                return false;
            }
            at = (at | (PAGE - 1)).saturating_add(1);
        }
        true
    }

    /// The tables that the display goes on with while `stream` has none.
    fn display_held(&self, stream: usize) -> Option<[u32; TTBRS]> {
        let off = !matches!(self.mode(stream), Mode::Bypass) && self.tables(stream).is_none();
        self.held.get(stream).copied().flatten().filter(|_| off)
    }

    /// `bytes` from bus address `iova`, page by page, each where
    /// `translate` says. `false`: a page did not translate or is no RAM,
    /// and nothing more was read.
    fn read_pages(
        &self,
        iova: u64,
        bytes: &mut [u8],
        translate: impl Fn(u64) -> Result<u64, Fault>,
    ) -> bool {
        let mut done = 0;
        while done < bytes.len() {
            let at = iova + done as u64;
            let count = (bytes.len() - done).min((PAGE - at % PAGE) as usize);
            let chunk = &mut bytes[done..done + count];
            let Ok(address) = translate(at) else {
                return false;
            };
            if self.ram.read_slice(chunk, GuestAddress(address)).is_err() {
                return false;
            }
            done += count;
        }
        true
    }

    /// The TTBRs that `stream` translates through now, if the first is
    /// valid.
    fn tables(&self, stream: usize) -> Option<[u32; TTBRS]> {
        match self.mode(stream) {
            Mode::Translate(ttbrs) if ttbrs[0] & TTBR_VALID != 0 => Some(ttbrs),
            _ => None,
        }
    }

    /// Hold the TTBRs of `stream` before a write that may take them away.
    fn hold(&mut self, stream: usize) {
        if let Some(ttbrs) = self.tables(stream) {
            self.held[stream] = Some(ttbrs);
        }
    }

    /// A write by the device behind `stream`, as [`Dart::dma_read`] reads.
    /// A page that does not translate takes nothing; the pages before it
    /// are written.
    pub fn dma_write(&self, stream: usize, iova: u64, bytes: &[u8]) -> bool {
        let mut done = 0;
        while done < bytes.len() {
            let at = iova + done as u64;
            let count = (bytes.len() - done).min((PAGE - at % PAGE) as usize);
            let chunk = &bytes[done..done + count];
            match self.translate(stream, at, true) {
                Ok(address) if self.ram.write_slice(chunk, GuestAddress(address)).is_ok() => {}
                Ok(_) => return false,
                Err(fault) => {
                    self.errors.lock().report(stream, at, fault);
                    return false;
                }
            }
            done += count;
        }
        true
    }

    /// The translation of a device access of `stream` at bus address
    /// `iova`, from the registers and the tables now (not the TLB).
    pub fn translate(&self, stream: usize, iova: u64, write: bool) -> Result<u64, Fault> {
        match self.mode(stream) {
            Mode::Off => Err(Fault::NoTtbr),
            Mode::Bypass => Ok(iova),
            Mode::Translate(ttbr) => {
                let entry = walk(&self.ram, &ttbr, iova)?;
                if write && entry & PTE_NO_WRITE != 0 {
                    return Err(Fault::Write);
                }
                if !write && entry & PTE_NO_READ != 0 {
                    return Err(Fault::Read);
                }
                Ok((entry & PTE_ADDRESS & !(PAGE - 1)) | (iova & (PAGE - 1)))
            }
        }
    }

    fn mode(&self, stream: usize) -> Mode {
        let Some(registers) = self.streams.get(stream) else {
            return Mode::Off;
        };
        if self.enabled & (1 << stream) == 0 {
            return Mode::Off;
        }
        if self.bypass && registers.tcr & TCR_BYPASS != 0 {
            return Mode::Bypass;
        }
        if registers.tcr & TCR_TRANSLATE != 0 {
            return Mode::Translate(registers.ttbr);
        }
        Mode::Off
    }

    /// The TLB of `stream` made from the tables now.
    pub fn tlb(&self, stream: usize) -> Tlb {
        let ttbrs = match self.mode(stream) {
            Mode::Off => return Tlb::Off,
            Mode::Bypass => return Tlb::Bypass,
            Mode::Translate(ttbrs) => ttbrs,
        };
        let mut pages = std::collections::BTreeMap::new();
        // The windows end at the output addresses: TTBR 0 alone reaches
        // into them with 16K pages.
        let ttbr = ttbrs[0];
        if ttbr & TTBR_VALID == 0 {
            return Tlb::Translate(pages);
        }
        let mut table = vec![0u8; PAGE as usize];
        let l1 = u64::from(ttbr & TTBR_ADDRESS) << 12;
        let read = |address: u64, table: &mut [u8]| {
            self.ram
                .read_slice(table, GuestAddress(address))
                .map(|()| true)
                .unwrap_or(false)
        };
        if !read(l1, &mut table) {
            return Tlb::Translate(pages);
        }
        let firsts: Vec<(u64, u64)> = table
            .as_chunks::<8>()
            .0
            .iter()
            .enumerate()
            .map(|(i, bytes)| (i as u64, u64::from_le_bytes(*bytes)))
            .filter(|(_, entry)| entry & PTE_VALID != 0)
            .collect();
        for (i, entry) in firsts {
            if !read(entry & PTE_ADDRESS, &mut table) {
                continue;
            }
            for (j, bytes) in table.as_chunks::<8>().0.iter().enumerate() {
                let pte = u64::from_le_bytes(*bytes);
                // A page that may be neither read nor written is no page.
                // One that may be written and not read (a buffer that the
                // device fills) is in the window: a read of it is not
                // checked.
                let neither = PTE_NO_READ | PTE_NO_WRITE;
                if pte & PTE_VALID == 0 || pte & neither == neither {
                    continue;
                }
                pages.insert(
                    (i << INDEX_BITS) | j as u64,
                    Page {
                        address: pte & PTE_ADDRESS & !(PAGE - 1),
                        write: pte & PTE_NO_WRITE == 0,
                    },
                );
            }
        }
        Tlb::Translate(pages)
    }

    /// Invalidate the TLB of each stream in `streams`: its window takes the
    /// translation of the tables now.
    fn invalidate(&mut self, streams: u32) {
        let tlbs: Vec<(usize, Tlb)> = self
            .windows
            .iter()
            .filter(|(sid, _)| streams & (1 << sid) != 0)
            .map(|(sid, _)| (*sid, self.tlb(*sid)))
            .collect();
        for (sid, tlb) in tlbs {
            let ttbr = self.streams[sid].ttbr;
            if let Some((_, window)) = self.windows.iter_mut().find(|(s, _)| *s == sid)
                && let Err(error) = window.load(tlb, ttbr)
            {
                log::warn!("{}: stream {sid}: {error}", self.name);
            }
        }
    }

    fn locked(&self) -> bool {
        self.config & CONFIG_LOCK != 0
    }

    pub fn read_register(&self, offset: u64) -> u32 {
        match offset {
            reg::PARAMS1 => {
                let protection = if self.access_region_protection {
                    PARAMS1_ACCESS_REGION_PROTECTION
                } else {
                    0
                };
                PAGE_SHIFT << PARAMS1_PAGE_SHIFT | protection
            }
            reg::PARAMS2 => {
                let bypass = if self.bypass { PARAMS2_BYPASS } else { 0 };
                let lock = if self.lock { PARAMS2_LOCK } else { 0 };
                bypass | lock | u32::from(self.filter_slices) << PARAMS2_FILTER_SLICES_SHIFT
            }
            // The command completes at once: busy reads 0.
            reg::STREAM_COMMAND => 0,
            reg::STREAM_SELECT => self.select,
            reg::ERROR => self.errors.lock().error,
            reg::ERROR_ADDR_LO => self.errors.lock().address as u32,
            reg::ERROR_ADDR_HI => (self.errors.lock().address >> 32) as u32,
            reg::CONFIG => self.config,
            reg::STREAMS_ENABLE => self.enabled,
            _ if Self::remap_register(offset).is_some() => {
                self.remap[Self::remap_register(offset).expect("a REMAP register")]
            }
            _ => match Self::stream_register(offset) {
                Some((sid, None)) => self.streams[sid].tcr,
                Some((sid, Some(n))) => self.streams[sid].ttbr[n],
                None => 0,
            },
        }
    }

    pub fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            reg::STREAM_COMMAND => {
                if value & COMMAND_INVALIDATE != 0 {
                    self.invalidate(self.select);
                }
            }
            reg::STREAM_SELECT => self.select = value & ((1 << STREAMS) - 1),
            reg::ERROR => {
                let mut errors = self.errors.lock();
                errors.error &= !value;
                if errors.error & ERROR_FLAG == 0 {
                    errors.error = 0;
                }
                errors.drive();
            }
            // The lock holds until a reset.
            reg::CONFIG => self.config |= value & CONFIG_LOCK,
            reg::STREAMS_ENABLE => {
                (0..STREAMS).for_each(|sid| self.hold(sid));
                self.enabled = value & ((1 << STREAMS) - 1);
            }
            _ => {
                if self.locked() {
                    return;
                }
                if let Some(n) = Self::remap_register(offset) {
                    self.remap[n] = value;
                    return;
                }
                match Self::stream_register(offset) {
                    Some((sid, None)) => {
                        self.hold(sid);
                        self.streams[sid].tcr =
                            value & (TCR_TRANSLATE | TCR_BYPASS | TCR_BYPASS_DAPF)
                    }
                    Some((sid, Some(n))) => {
                        self.hold(sid);
                        self.streams[sid].ttbr[n] = value & (TTBR_VALID | TTBR_ADDRESS)
                    }
                    None => {}
                }
            }
        }
    }

    /// The number of the REMAP register at `offset`.
    fn remap_register(offset: u64) -> Option<usize> {
        let remaps = reg::REMAP..reg::REMAP + 4 * REMAPS as u64;
        remaps
            .contains(&offset)
            .then(|| ((offset - reg::REMAP) / 4) as usize)
    }

    /// The stream of a TCR (`None`) or of TTBR n (`Some(n)`).
    fn stream_register(offset: u64) -> Option<(usize, Option<usize>)> {
        let tcrs = reg::TCR..reg::TCR + 4 * STREAMS as u64;
        let ttbrs = reg::TTBR..reg::TTBR + 4 * (STREAMS * TTBRS) as u64;
        if tcrs.contains(&offset) {
            Some((((offset - reg::TCR) / 4) as usize, None))
        } else if ttbrs.contains(&offset) {
            let n = ((offset - reg::TTBR) / 4) as usize;
            Some((n / TTBRS, Some(n % TTBRS)))
        } else {
            None
        }
    }

    fn power_on(&mut self) {
        self.config = 0;
        self.enabled = self.boot_enabled;
        self.select = 0;
        self.remap = remap_at_reset();
        for &(sid, to) in &self.boot_remaps {
            let shift = 8 * (sid % 4);
            let word = &mut self.remap[sid / 4];
            *word = (*word & !(0xff << shift)) | (to as u32) << shift;
        }
        self.streams = [Stream::default(); STREAMS];
        self.held = [None; STREAMS];
        for (sid, ttbr) in self.boot.clone() {
            self.enabled |= 1 << sid;
            self.streams[sid].tcr = TCR_TRANSLATE;
            self.streams[sid].ttbr[0] = ttbr & (TTBR_VALID | TTBR_ADDRESS);
        }
        {
            let mut errors = self.errors.lock();
            errors.error = 0;
            errors.address = 0;
            errors.drive();
        }
        self.invalidate(u32::MAX);
    }
}

/// The TTBR value of a first-level table at `table`, a 16K-aligned
/// address below the output addresses.
pub fn ttbr(table: u64) -> u32 {
    assert!(table.is_multiple_of(PAGE) && table < 1 << OUTPUT_BITS);
    TTBR_VALID | (table >> 12) as u32
}

/// A table entry that points at the second-level table or the page at
/// `address`: valid, readable and writable.
pub fn pte(address: u64) -> u64 {
    (address & PTE_ADDRESS) | PTE_VALID
}

/// The index of `iova` in a first-level table and in a second-level one.
pub fn indices(iova: u64) -> (usize, usize) {
    (
        ((iova >> (PAGE_SHIFT + INDEX_BITS)) & (ENTRIES - 1)) as usize,
        ((iova >> PAGE_SHIFT) & (ENTRIES - 1)) as usize,
    )
}

/// The page entry of `iova` in the tables of the TTBRs `ttbr` in `ram`, or
/// why there is none.
pub(crate) fn walk(ram: &GuestMemory, ttbr: &[u32; TTBRS], iova: u64) -> Result<u64, Fault> {
    // An entry of a table: what is not RAM reads 0.
    let entry = |address: u64| {
        ram.read_obj::<u64>(GuestAddress(address))
            .map(u64::from_le)
            .unwrap_or(0)
    };
    let index = (iova >> TTBR_SPAN_BITS) as usize;
    let ttbr = *ttbr.get(index).ok_or(Fault::NoTtbr)?;
    if ttbr & TTBR_VALID == 0 {
        return Err(Fault::NoTtbr);
    }
    let l1 = u64::from(ttbr & TTBR_ADDRESS) << 12;
    let l1_index = (iova >> (PAGE_SHIFT + INDEX_BITS)) & (ENTRIES - 1);
    let table = entry(l1 + l1_index * 8);
    if table & PTE_VALID == 0 {
        return Err(Fault::NoPmd);
    }
    let l2_index = (iova >> PAGE_SHIFT) & (ENTRIES - 1);
    let pte = entry((table & PTE_ADDRESS) + l2_index * 8);
    if pte & PTE_VALID == 0 {
        return Err(Fault::NoPte);
    }
    Ok(pte)
}

/// How a stream reaches memory.
enum Mode {
    Off,
    Bypass,
    Translate([u32; TTBRS]),
}

impl BusDevice for Dart {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let word = self.read_register(offset & !3);
        log::trace!(
            "{}: read +{offset:#x} {} bytes {word:#x}",
            self.name,
            data.len()
        );
        let value = word.to_le_bytes();
        for (byte, value) in data
            .iter_mut()
            .zip(value.iter().chain(std::iter::repeat(&0)))
        {
            *byte = *value;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let mut value = [0; 4];
        for (value, byte) in value.iter_mut().zip(data) {
            *value = *byte;
        }
        let word = u32::from_le_bytes(value);
        log::trace!(
            "{}: write +{offset:#x} {} bytes {word:#x}",
            self.name,
            data.len()
        );
        self.write_register(offset & !3, word);
    }
}

impl Resettable for Dart {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.power_on();
        Ok(())
    }
}

/// The registers. A restore loads the TLB of every stream from the tables
/// in the restored RAM: what a device sees is the translation of the
/// tables, as after an invalidation.
impl Snapshot for Dart {
    fn state_id(&self) -> String {
        self.name.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let errors = self.errors.lock();
        super::save_json(
            &self.name,
            &Saved {
                config: self.config,
                enabled: self.enabled,
                select: self.select,
                remap: self.remap,
                streams: self.streams.to_vec(),
                error: errors.error,
                address: errors.address,
                held: self.held.to_vec(),
            },
        )
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_json(&self.name, state)?;
        let streams: [Stream; STREAMS] = saved.streams.try_into().map_err(|_| {
            DeviceError::State(format!(
                "{}: the snapshot has another stream count",
                self.name
            ))
        })?;
        self.config = saved.config;
        self.enabled = saved.enabled;
        self.select = saved.select;
        self.remap = saved.remap;
        self.streams = streams;
        self.held = saved.held.try_into().unwrap_or([None; STREAMS]);
        {
            let mut errors = self.errors.lock();
            errors.error = saved.error;
            errors.address = saved.address;
            errors.drive();
        }
        self.invalidate(u32::MAX);
        Ok(())
    }
}

/// The first word of an SMMU block (card #2775): bit 21.
pub const SMMU_STATE: u32 = 1 << 21;

/// The register block of the kind `SMMU` beside the DARTs of a node (card
/// #2775, MC6x; `instance` of `dart-ave` names it after its two DARTs),
/// with nothing behind it. No text read describes the block. The macOS
/// 13.5 kernel reads its first word before it starts the DARTs of the
/// node, takes a lock state of the SMMU from it, and panics when that
/// differs from the lock of the DARTs ("inconsistent DART/SMMU lock
/// state"). With bit 21 set the kernel holds the two for equal while the
/// DARTs are not locked: found by a search over the word's bits (mark TR);
/// what the bit is called is not known, and the other bits read 0 (mark
/// D). Every other word reads 0 and a write is lost, as before the block
/// had a model.
pub struct IdleSmmu;

impl BusDevice for IdleSmmu {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let word = if offset & !3 == 0 { SMMU_STATE } else { 0 };
        let within = (offset & 3) as usize;
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = word.to_le_bytes().get(within + index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

#[cfg(test)]
mod tests;
