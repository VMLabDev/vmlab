//! The guest's side of the version-2 window device of the apps console
//! (`hv/docs/plans/apps-console/CONTRACT.md`): the header checks, the heap of
//! buffer extents, and the slot writer that claims, publishes, moves and frees
//! one slot per window (DESIGN.md L2 to L6, H3).
//!
//! The module has no dependency and no platform code: the helper hands it the
//! mapped BAR as a base pointer and a size, and the doorbell stays with the
//! caller. That keeps it testable on any host, and lets the host's own test
//! (`hv/crates/vmlab-hv-devices/tests/window_writer.rs`) drive vmlab-hv's
//! reader with this writer.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

pub const MAGIC: &[u8; 8] = b"VMLABDSP";
pub const VERSION: u32 = 2;
pub const HEADER_SIZE: u64 = 4096;
pub const FEATURE_WINDOWS: u32 = 1 << 1;
/// `XR24`: bytes B G R X.
pub const XRGB8888: u32 = 0x3432_5258;
pub const PAGE: u64 = 4096;

// The header: the host's fields.
pub const H_VERSION: u64 = 0x08;
pub const H_HEADER_SIZE: u64 = 0x0c;
pub const H_REGION_SIZE: u64 = 0x10;
pub const H_MAX_WIDTH: u64 = 0x18;
pub const H_MAX_HEIGHT: u64 = 0x1c;
pub const H_FEATURES: u64 = 0x40;
pub const H_SLOT_COUNT: u64 = 0x44;
pub const H_TABLE: u64 = 0x48;
pub const H_HEAP: u64 = 0x50;
pub const H_HEAP_SIZE: u64 = 0x58;
pub const H_HOST_EPOCH: u64 = 0x60;
// The header: the guest's fields.
pub const G_ACTIVE: u64 = 0x300;
pub const G_HEARTBEAT: u64 = 0x308;
pub const G_TABLE_SEQ: u64 = 0x310;
pub const G_HELPER_EPOCH: u64 = 0x314;
/// The guest desktop (U10): a sequence, odd while it is written, then x, y,
/// width and height of the bounding rectangle of every monitor.
pub const G_DESKTOP_SEQ: u64 = 0x318;
pub const G_DESKTOP: u64 = 0x320;

// One slot of the table, 128 bytes.
pub const SLOT_SIZE: u64 = 128;
pub const S_STATE: u64 = 0x00;
pub const S_SEQ: u64 = 0x04;
pub const S_WINDOW: u64 = 0x08;
pub const S_FRONT: u64 = 0x10;
pub const S_WIDTH: u64 = 0x14;
pub const S_HEIGHT: u64 = 0x18;
pub const S_STRIDE: u64 = 0x1c;
pub const S_FORMAT: u64 = 0x20;
pub const S_DAMAGE: u64 = 0x24;
pub const S_FLAGS: u64 = 0x34;
pub const S_X: u64 = 0x38;
pub const S_Y: u64 = 0x3c;
pub const S_PARENT: u64 = 0x40;
pub const S_DPI: u64 = 0x48;
pub const S_BUF0: u64 = 0x50;
pub const S_BUF1: u64 = 0x60;
pub const S_GEOMETRY_SEQ: u64 = 0x70;
/// The frame sequence the helper writes next (F5): the host takes no
/// fields from a slot while it differs from the frame sequence.
pub const S_PUBLISHING: u64 = 0x74;

pub const STATE_FREE: u32 = 0;
pub const STATE_LIVE: u32 = 1;

// The flags of a slot.
pub const VISIBLE: u32 = 1;
pub const FOCUSED: u32 = 2;
pub const MINIMIZED: u32 = 4;
pub const POPUP: u32 = 8;
pub const SUSPENDED: u32 = 16;

/// Rounds up to a whole page.
pub fn align_page(value: u64) -> u64 {
    value.div_ceil(PAGE) * PAGE
}

/// The mapped region: the BAR in the guest, any page-aligned memory in a test.
#[derive(Debug)]
pub struct Memory {
    base: *mut u8,
    size: u64,
}

// SAFETY: the region is shared memory that the host reads concurrently by
// design. Every field access is an atomic of its own size, and the pixels
// are covered by the frame sequence, so no Rust reference to it is shared.
unsafe impl Send for Memory {}

impl Memory {
    /// # Safety
    ///
    /// `base` is 8-byte aligned and points at `size` bytes that stay mapped
    /// and writable for the life of the value.
    pub unsafe fn new(base: *mut u8, size: u64) -> Self {
        Self { base, size }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    fn check(&self, offset: u64, len: u64) {
        assert!(
            offset.checked_add(len).is_some_and(|end| end <= self.size),
            "window region access at {offset:#x}+{len} past {:#x}",
            self.size
        );
    }

    pub fn r32(&self, offset: u64) -> u32 {
        self.check(offset, 4);
        assert!(offset.is_multiple_of(4));
        // SAFETY: inside the mapping (checked) and aligned (base is 8-aligned).
        u32::from_le(
            unsafe { &*(self.base.add(offset as usize) as *const AtomicU32) }
                .load(Ordering::Acquire),
        )
    }

    pub fn r64(&self, offset: u64) -> u64 {
        self.check(offset, 8);
        assert!(offset.is_multiple_of(8));
        // SAFETY: as `r32`.
        u64::from_le(
            unsafe { &*(self.base.add(offset as usize) as *const AtomicU64) }
                .load(Ordering::Acquire),
        )
    }

    pub fn w32(&self, offset: u64, value: u32) {
        self.check(offset, 4);
        assert!(offset.is_multiple_of(4));
        // SAFETY: as `r32`.
        unsafe { &*(self.base.add(offset as usize) as *const AtomicU32) }
            .store(value.to_le(), Ordering::Release);
    }

    pub fn w64(&self, offset: u64, value: u64) {
        self.check(offset, 8);
        assert!(offset.is_multiple_of(8));
        // SAFETY: as `r32`.
        unsafe { &*(self.base.add(offset as usize) as *const AtomicU64) }
            .store(value.to_le(), Ordering::Release);
    }

    /// Plain bytes, for the pixels: the frame sequence orders them.
    pub fn copy_in(&self, offset: u64, bytes: &[u8]) {
        self.check(offset, bytes.len() as u64);
        // SAFETY: inside the mapping (checked); `bytes` is ordinary memory
        // and cannot overlap the BAR.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                self.base.add(offset as usize),
                bytes.len(),
            )
        };
    }

    pub fn magic(&self) -> [u8; 8] {
        let mut magic = [0; 8];
        self.check(0, 8);
        // SAFETY: inside the mapping (checked).
        unsafe { std::ptr::copy_nonoverlapping(self.base, magic.as_mut_ptr(), 8) };
        magic
    }
}

/// The places of a version-2 region, from its header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u64,
    pub slots: u32,
    pub table: u64,
    pub heap: u64,
    pub heap_end: u64,
    pub max_width: u32,
    pub max_height: u32,
}

/// Checks the header as the contract asks before a guest writes anything:
/// the magic, the version, the header size, the windows feature, and that the
/// table and the heap lie inside the region.
pub fn validate(memory: &Memory) -> Result<Layout, String> {
    if memory.size() < HEADER_SIZE {
        return Err(format!("region of {} bytes has no header", memory.size()));
    }
    if &memory.magic() != MAGIC {
        return Err("no VMLABDSP header".into());
    }
    let version = memory.r32(H_VERSION);
    if version != VERSION {
        return Err(format!("header version {version}, not {VERSION}"));
    }
    if memory.r32(H_HEADER_SIZE) as u64 != HEADER_SIZE {
        return Err(format!("header size {}", memory.r32(H_HEADER_SIZE)));
    }
    if memory.r32(H_FEATURES) & FEATURE_WINDOWS == 0 {
        return Err("the header has no windows feature".into());
    }
    let size = memory.r64(H_REGION_SIZE);
    if size != memory.size() {
        return Err(format!(
            "the header says {size} bytes, the mapping has {}",
            memory.size()
        ));
    }
    let slots = memory.r32(H_SLOT_COUNT);
    let table = memory.r64(H_TABLE);
    let heap = memory.r64(H_HEAP);
    let heap_size = memory.r64(H_HEAP_SIZE);
    let table_end = (slots as u64)
        .checked_mul(SLOT_SIZE)
        .and_then(|n| n.checked_add(table));
    let heap_end = heap.checked_add(heap_size);
    let (Some(table_end), Some(heap_end)) = (table_end, heap_end) else {
        return Err("the table or the heap overflows".into());
    };
    if slots == 0
        || table < HEADER_SIZE
        || !table.is_multiple_of(8)
        || table_end > heap
        || !heap.is_multiple_of(PAGE)
        || heap_end > size
        || heap_size < PAGE
    {
        return Err(format!(
            "slots {slots}, table {table:#x}, heap {heap:#x}+{heap_size:#x} do not fit a region of {size:#x}"
        ));
    }
    let (max_width, max_height) = (memory.r32(H_MAX_WIDTH), memory.r32(H_MAX_HEIGHT));
    if max_width == 0 || max_height == 0 {
        return Err("the header has no largest window size".into());
    }
    Ok(Layout {
        size,
        slots,
        table,
        heap,
        heap_end,
        max_width,
        max_height,
    })
}

/// The buffer heap: page-aligned extents, first fit, freed extents merged with
/// their neighbours. Its state lives in the helper's memory, never in the
/// region (L4).
#[derive(Clone, Debug)]
pub struct Heap {
    start: u64,
    end: u64,
    /// Free extents, sorted by offset, never touching each other.
    free: Vec<(u64, u64)>,
}

impl Heap {
    pub fn new(start: u64, end: u64) -> Self {
        let mut heap = Self {
            start,
            end,
            free: Vec::new(),
        };
        heap.reset();
        heap
    }

    /// Everything free again.
    pub fn reset(&mut self) {
        self.free.clear();
        if self.end > self.start {
            self.free.push((self.start, self.end - self.start));
        }
    }

    /// An extent of at least `len` bytes, rounded up to whole pages.
    pub fn alloc(&mut self, len: u64) -> Option<(u64, u64)> {
        let len = align_page(len.max(1));
        let index = self.free.iter().position(|&(_, free)| free >= len)?;
        let (offset, free) = self.free[index];
        if free == len {
            self.free.remove(index);
        } else {
            self.free[index] = (offset + len, free - len);
        }
        Some((offset, len))
    }

    /// Gives an extent back. An extent that is not wholly inside the heap,
    /// or that overlaps a free one, is a bug of the caller.
    pub fn free(&mut self, (offset, len): (u64, u64)) {
        assert!(
            offset >= self.start && offset + len <= self.end,
            "extent {offset:#x}+{len:#x} outside the heap"
        );
        let index = self.free.partition_point(|&(o, _)| o < offset);
        if let Some(&(prev, prev_len)) = index.checked_sub(1).and_then(|i| self.free.get(i)) {
            assert!(prev + prev_len <= offset, "extent {offset:#x} freed twice");
        }
        if let Some(&(next, _)) = self.free.get(index) {
            assert!(offset + len <= next, "extent {offset:#x} freed twice");
        }
        self.free.insert(index, (offset, len));
        // Merge with the next, then with the previous.
        if index + 1 < self.free.len() && offset + len == self.free[index + 1].0 {
            self.free[index].1 += self.free[index + 1].1;
            self.free.remove(index + 1);
        }
        if index > 0 && self.free[index - 1].0 + self.free[index - 1].1 == offset {
            self.free[index - 1].1 += self.free[index].1;
            self.free.remove(index);
        }
    }

    /// Bytes free, for the refusal's words and the tests.
    pub fn available(&self) -> u64 {
        self.free.iter().map(|&(_, len)| len).sum()
    }

    /// The largest extent that one alloc can give.
    pub fn largest(&self) -> u64 {
        self.free.iter().map(|&(_, len)| len).max().unwrap_or(0)
    }
}

/// Why a window got no slot, or lost the one it had (B4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Every slot of the table is live.
    TableFull,
    /// The heap has no room for the window's two buffers.
    HeapFull,
    /// The window is larger than the header's largest window.
    TooLarge,
}

impl Refusal {
    pub fn reason(self) -> &'static str {
        match self {
            Refusal::TableFull => "table full: every slot of the window device holds a window",
            Refusal::HeapFull => {
                "heap full: the window device has no room for the window's buffers"
            }
            Refusal::TooLarge => "larger than the largest window of the window device",
        }
    }
}

/// Where a window is and how it looks, apart from its pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub flags: u32,
    /// The window id of the owner window, 0 for none.
    pub parent: u64,
    pub dpi: u32,
}

/// The guest's virtual desktop (U10): the bounding rectangle of every
/// monitor, in the coordinates of the window positions. The host scales the
/// absolute pointer to it, so a window on any monitor is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Desktop {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A live window's slot. Only the [`Writer`] that made it reads it.
#[derive(Debug)]
pub struct Window {
    id: u64,
    slot: u32,
}

impl Window {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn slot(&self) -> u32 {
        self.slot
    }
}

#[derive(Clone, Debug)]
struct Live {
    id: u64,
    width: u32,
    height: u32,
    geometry: Geometry,
    /// Each buffer's extent: offset and length.
    extents: [(u64, u64); 2],
    /// The rows of each buffer that the frames since its last write changed,
    /// `None` when it is current.
    owed: [Option<(u32, u32)>; 2],
    front: u32,
    geometry_seq: u32,
}

/// What [`Writer::publish`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Published {
    /// A new frame: ring the doorbell.
    Frame { seq: u32, rows: (u32, u32) },
    /// The frame changed nothing: no publication (H3).
    Unchanged,
}

/// The slot table of one helper. It owns the table and the heap from its start
/// to its stop (L6, "A new helper").
#[derive(Debug)]
pub struct Writer {
    memory: Memory,
    layout: Layout,
    heap: Heap,
    slots: Vec<Option<Live>>,
    /// Each slot's last frame sequence, kept across the windows it holds.
    seqs: Vec<u32>,
    helper_epoch: u32,
    counter: u32,
    host_epoch: u32,
    heartbeat: u64,
    /// The desktop last written, written again after a host reset.
    desktop: Option<Desktop>,
}

fn union(a: Option<(u32, u32)>, b: (u32, u32)) -> (u32, u32) {
    match a {
        Some(a) => (a.0.min(b.0), a.1.max(b.1)),
        None => b,
    }
}

impl Writer {
    /// Takes the region: checks the header, raises the helper epoch, empties
    /// the table and says the helper is active.
    pub fn start(memory: Memory) -> Result<Self, String> {
        let layout = validate(&memory)?;
        let helper_epoch = memory.r32(G_HELPER_EPOCH).wrapping_add(1);
        memory.w32(G_HELPER_EPOCH, helper_epoch);
        let mut writer = Self {
            heap: Heap::new(layout.heap, layout.heap_end),
            slots: vec![None; layout.slots as usize],
            seqs: vec![0; layout.slots as usize],
            host_epoch: memory.r32(H_HOST_EPOCH),
            memory,
            layout,
            helper_epoch,
            counter: 0,
            heartbeat: 0,
            desktop: None,
        };
        writer.clear_table();
        writer.memory.w32(G_ACTIVE, 1);
        Ok(writer)
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    pub fn helper_epoch(&self) -> u32 {
        self.helper_epoch
    }

    pub fn heap(&self) -> &Heap {
        &self.heap
    }

    fn base(&self, slot: u32) -> u64 {
        self.layout.table + slot as u64 * SLOT_SIZE
    }

    fn bump_table_seq(&self) {
        let seq = self.memory.r32(G_TABLE_SEQ).wrapping_add(1);
        self.memory.w32(G_TABLE_SEQ, seq);
    }

    fn clear_table(&mut self) {
        for slot in 0..self.layout.slots {
            let base = self.base(slot);
            self.memory.w32(base + S_STATE, STATE_FREE);
            for offset in (S_SEQ..SLOT_SIZE).step_by(4) {
                self.memory.w32(base + offset, 0);
            }
        }
        self.slots.iter_mut().for_each(|s| *s = None);
        self.seqs.iter_mut().for_each(|s| *s = 0);
        self.heap.reset();
        self.bump_table_seq();
    }

    /// The heartbeat of the header: call it on every tick.
    pub fn tick(&mut self) {
        self.heartbeat = self.heartbeat.wrapping_add(1);
        self.memory.w64(G_HEARTBEAT, self.heartbeat);
    }

    /// A new window id: the helper epoch in the high half, a counter in the
    /// low half, never 0 and never used twice by this helper.
    fn next_id(&mut self) -> u64 {
        self.counter = self.counter.wrapping_add(1).max(1);
        (self.helper_epoch as u64) << 32 | self.counter as u64
    }

    /// The frame sequence after `seq`: never 0.
    fn next_seq(seq: u32) -> u32 {
        seq.wrapping_add(1).max(1)
    }

    fn buffer_len(width: u32, height: u32) -> u64 {
        width as u64 * 4 * height as u64
    }

    fn check_size(&self, width: u32, height: u32) -> Result<(), Refusal> {
        if width == 0
            || height == 0
            || width > self.layout.max_width
            || height > self.layout.max_height
        {
            return Err(Refusal::TooLarge);
        }
        Ok(())
    }

    /// Claims a free slot for a window of this size, with both buffers.
    pub fn claim(
        &mut self,
        width: u32,
        height: u32,
        geometry: Geometry,
    ) -> Result<Window, Refusal> {
        self.check_size(width, height)?;
        let slot = self
            .slots
            .iter()
            .position(Option::is_none)
            .ok_or(Refusal::TableFull)? as u32;
        let id = self.next_id();
        self.claim_in(slot, id, width, height, geometry)
    }

    fn claim_in(
        &mut self,
        slot: u32,
        id: u64,
        width: u32,
        height: u32,
        geometry: Geometry,
    ) -> Result<Window, Refusal> {
        self.check_size(width, height)?;
        let len = Self::buffer_len(width, height);
        let first = self.heap.alloc(len).ok_or(Refusal::HeapFull)?;
        let Some(second) = self.heap.alloc(len) else {
            self.heap.free(first);
            return Err(Refusal::HeapFull);
        };
        let base = self.base(slot);
        let m = &self.memory;
        // The last window's fields stay in the slot until the first frame:
        // the host reads none of them while this differs from the sequence.
        m.w32(
            base + S_PUBLISHING,
            Self::next_seq(self.seqs[slot as usize]),
        );
        fence(Ordering::SeqCst);
        m.w64(base + S_WINDOW, id);
        m.w32(base + S_FRONT, 0);
        m.w32(base + S_FORMAT, XRGB8888);
        Self::write_geometry(m, base, geometry);
        for (field, (offset, length)) in [(S_BUF0, first), (S_BUF1, second)] {
            m.w64(base + field, offset);
            m.w64(base + field + 8, length);
        }
        fence(Ordering::SeqCst);
        m.w32(base + S_STATE, STATE_LIVE);
        self.bump_table_seq();
        let full = Some((0, height - 1));
        self.slots[slot as usize] = Some(Live {
            id,
            width,
            height,
            geometry,
            extents: [first, second],
            owed: [full, full],
            front: 0,
            geometry_seq: 0,
        });
        Ok(Window { id, slot })
    }

    fn write_geometry(m: &Memory, base: u64, g: Geometry) {
        m.w32(base + S_FLAGS, g.flags);
        m.w32(base + S_X, g.x as u32);
        m.w32(base + S_Y, g.y as u32);
        m.w64(base + S_PARENT, g.parent);
        m.w32(base + S_DPI, g.dpi);
    }

    fn live(&self, window: &Window) -> &Live {
        self.slots[window.slot as usize]
            .as_ref()
            .filter(|l| l.id == window.id)
            .expect("a window of this writer")
    }

    fn live_mut(&mut self, window: &Window) -> &mut Live {
        self.slots[window.slot as usize]
            .as_mut()
            .filter(|l| l.id == window.id)
            .expect("a window of this writer")
    }

    /// The size the window's next frame has. A new size reallocates each
    /// buffer just before it is written, so the front keeps its extent until
    /// the publication that replaces it (L4, "Grow").
    pub fn resize(&mut self, window: &Window, width: u32, height: u32) -> Result<(), Refusal> {
        self.check_size(width, height)?;
        let live = self.live_mut(window);
        if (live.width, live.height) != (width, height) {
            live.width = width;
            live.height = height;
            live.owed = [Some((0, height - 1)); 2];
        }
        Ok(())
    }

    pub fn size(&self, window: &Window) -> (u32, u32) {
        let live = self.live(window);
        (live.width, live.height)
    }

    pub fn geometry(&self, window: &Window) -> Geometry {
        self.live(window).geometry
    }

    /// Publishes a frame of the window's current size from `pixels`, rows of
    /// `width * 4` bytes, of which `changed` are the rows that differ from
    /// the last frame (`None`: none did). Only the rows that the back buffer
    /// has not seen are copied (H3, L4).
    pub fn publish(
        &mut self,
        window: &Window,
        pixels: &[u8],
        changed: Option<(u32, u32)>,
    ) -> Result<Published, Refusal> {
        let slot = window.slot as usize;
        let base = self.base(window.slot);
        let mut live = self.slots[slot]
            .take()
            .filter(|l| l.id == window.id)
            .expect("a window of this writer");
        let result = self.publish_live(&mut live, base, slot, pixels, changed);
        self.slots[slot] = Some(live);
        result
    }

    fn publish_live(
        &mut self,
        live: &mut Live,
        base: u64,
        slot: usize,
        pixels: &[u8],
        changed: Option<(u32, u32)>,
    ) -> Result<Published, Refusal> {
        let (width, height) = (live.width, live.height);
        let row_bytes = width as usize * 4;
        assert_eq!(
            pixels.len(),
            row_bytes * height as usize,
            "a frame of {width}x{height}"
        );
        let back = 1 - live.front as usize;
        let damage = match changed {
            Some((first, last)) => {
                assert!(
                    first <= last && last < height,
                    "rows {first}..={last} of {height}"
                );
                for owed in live.owed.iter_mut() {
                    *owed = Some(union(*owed, (first, last)));
                }
                (first, last)
            }
            // Nothing changed, but the back buffer still owes rows (a new
            // size, a reclaim): the same picture is published from it.
            None => match live.owed[back] {
                Some(owed) => owed,
                None => return Ok(Published::Unchanged),
            },
        };
        let need = Self::buffer_len(width, height);
        let (offset, length) = live.extents[back];
        let mut grown = false;
        if length < need || length / 4 > align_page(need) {
            // The host reads only the front buffer, so the back's extent can
            // go back to the heap before the new one is taken.
            self.heap.free((offset, length));
            let Some(extent) = self.heap.alloc(need) else {
                // The slot loses its window: the caller frees it and says why.
                live.extents[back] = (0, 0);
                return Err(Refusal::HeapFull);
            };
            live.extents[back] = extent;
            live.owed[back] = Some((0, height - 1));
            grown = true;
        }
        let rows = live.owed[back].take().expect("owed above");
        let buffer = live.extents[back].0;
        for y in rows.0..=rows.1 {
            let from = &pixels[y as usize * row_bytes..(y as usize + 1) * row_bytes];
            self.memory
                .copy_in(buffer + y as u64 * row_bytes as u64, from);
        }
        let m = &self.memory;
        let seq = Self::next_seq(self.seqs[slot]);
        // From here to the sequence the slot's fields are half old and half
        // new: the host waits while the two sequences differ (F5).
        m.w32(base + S_PUBLISHING, seq);
        fence(Ordering::SeqCst);
        if grown {
            let field = if back == 0 { S_BUF0 } else { S_BUF1 };
            m.w64(base + field, buffer);
            m.w64(base + field + 8, live.extents[back].1);
        }
        m.w32(base + S_WIDTH, width);
        m.w32(base + S_HEIGHT, height);
        m.w32(base + S_STRIDE, width * 4);
        m.w32(base + S_FORMAT, XRGB8888);
        m.w32(base + S_DAMAGE, 0);
        m.w32(base + S_DAMAGE + 4, damage.0);
        m.w32(base + S_DAMAGE + 8, width);
        m.w32(base + S_DAMAGE + 12, damage.1 - damage.0 + 1);
        m.w32(base + S_FRONT, back as u32);
        fence(Ordering::SeqCst);
        self.seqs[slot] = seq;
        m.w32(base + S_SEQ, seq);
        live.front = back as u32;
        Ok(Published::Frame { seq, rows })
    }

    /// A new position or new flags without a frame: the geometry sequence
    /// moves. Returns whether anything changed.
    pub fn set_geometry(&mut self, window: &Window, geometry: Geometry) -> bool {
        let base = self.base(window.slot);
        let live = self.live_mut(window);
        if live.geometry == geometry {
            return false;
        }
        live.geometry = geometry;
        live.geometry_seq = live.geometry_seq.wrapping_add(1);
        let seq = live.geometry_seq;
        Self::write_geometry(&self.memory, base, geometry);
        fence(Ordering::SeqCst);
        self.memory.w32(base + S_GEOMETRY_SEQ, seq);
        true
    }

    /// The guest desktop (U10). Returns whether it changed, so the caller
    /// rings the doorbell.
    pub fn set_desktop(&mut self, desktop: Desktop) -> bool {
        if self.desktop == Some(desktop) {
            return false;
        }
        self.desktop = Some(desktop);
        self.write_desktop(desktop);
        true
    }

    fn write_desktop(&self, d: Desktop) {
        let m = &self.memory;
        // Odd while written: the host keeps its last whole read.
        let seq = m.r32(G_DESKTOP_SEQ) | 1;
        m.w32(G_DESKTOP_SEQ, seq);
        fence(Ordering::SeqCst);
        m.w32(G_DESKTOP, d.x as u32);
        m.w32(G_DESKTOP + 4, d.y as u32);
        m.w32(G_DESKTOP + 8, d.width);
        m.w32(G_DESKTOP + 12, d.height);
        fence(Ordering::SeqCst);
        m.w32(G_DESKTOP_SEQ, seq.wrapping_add(1).max(2));
    }

    /// Ends a window: its slot is free and its buffers go back to the heap.
    pub fn free(&mut self, window: Window) {
        let base = self.base(window.slot);
        let live = self.slots[window.slot as usize]
            .take()
            .filter(|l| l.id == window.id)
            .expect("a window of this writer");
        self.memory.w32(base + S_STATE, STATE_FREE);
        self.bump_table_seq();
        for extent in live.extents {
            if extent.1 != 0 {
                self.heap.free(extent);
            }
        }
    }

    /// Whether the host wrote a new header since the last look: a reset or a
    /// restore, which emptied the table (L6).
    pub fn host_epoch_moved(&self) -> bool {
        self.memory.r32(H_HOST_EPOCH) != self.host_epoch
    }

    /// After the host epoch moved: the allocator is cleared, and every live
    /// window is claimed again under its own id in its own slot, owing a full
    /// frame. Windows that no longer fit come back as refused.
    pub fn reclaim(&mut self) -> Vec<(u64, Refusal)> {
        self.host_epoch = self.memory.r32(H_HOST_EPOCH);
        // The host wrote the header again, which emptied the desktop.
        if let Some(desktop) = self.desktop {
            self.write_desktop(desktop);
        }
        let lives: Vec<(usize, Live)> = self
            .slots
            .iter_mut()
            .enumerate()
            .filter_map(|(i, s)| s.take().map(|l| (i, l)))
            .collect();
        self.clear_table();
        let mut refused = Vec::new();
        for (index, live) in lives {
            // The same slot, so the caller's handle stays good.
            if let Err(refusal) = self.claim_in(
                index as u32,
                live.id,
                live.width,
                live.height,
                live.geometry,
            ) {
                refused.push((live.id, refusal));
            }
        }
        refused
    }

    /// The slot of a live window, by id (a window that `reclaim` kept is
    /// reached again through it).
    pub fn window(&self, id: u64) -> Option<Window> {
        self.slots
            .iter()
            .position(|s| s.as_ref().is_some_and(|l| l.id == id))
            .map(|slot| Window {
                id,
                slot: slot as u32,
            })
    }

    /// The helper stops: every slot free and the helper no longer active.
    pub fn stop(&mut self) {
        self.clear_table();
        self.memory.w32(G_ACTIVE, 0);
    }
}

/// The row compare of H3: a copy of the last frame in the helper's own memory,
/// and the bounding rows of what changed.
#[derive(Default)]
pub struct Shadow {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Shadow {
    /// Takes a frame of `width` by `height` whose row `y` is `row(y)`, at
    /// least `width * 4` bytes, and returns the rows that changed. A new size
    /// changes every row.
    pub fn update<'a>(
        &mut self,
        width: u32,
        height: u32,
        row: impl Fn(usize) -> &'a [u8],
    ) -> Option<(u32, u32)> {
        let row_bytes = width as usize * 4;
        let resized = (self.width, self.height) != (width, height);
        if resized {
            self.width = width;
            self.height = height;
            self.pixels = vec![0; row_bytes * height as usize];
        }
        let (mut first, mut last) = (None, 0);
        for y in 0..height as usize {
            let new = &row(y)[..row_bytes];
            let old = &mut self.pixels[y * row_bytes..(y + 1) * row_bytes];
            if resized || old != new {
                old.copy_from_slice(new);
                first.get_or_insert(y as u32);
                last = y as u32;
            }
        }
        first.map(|first| (first, last))
    }

    /// The last frame, rows of `width * 4` bytes.
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
