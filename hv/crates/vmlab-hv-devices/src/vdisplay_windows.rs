//! Version two of the VMLABDSP layout: the window device of the apps console.
//!
//! The guest's capture helper writes one slot per window; this reader checks
//! every field of a slot before it copies pixels (L5 of the design, G4) and
//! turns the table into window frames and window ends. The binding contract
//! is `hv/docs/plans/apps-console/CONTRACT.md`.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{Ordering, fence};
use std::time::{Duration, Instant};

use vmlab_hv_proto::machine::WindowDisplay;

use crate::vdisplay::{Kind, Region, XRGB8888};

/// Header bit 1 of the features word at `0x40`: the region carries windows.
pub const FEATURE_WINDOWS: u32 = 1 << 1;
/// Host epoch (u32), written by the host on every reset and restore.
pub const HOST_EPOCH: u64 = 0x60;
/// Guest fields of the header.
pub const HELPER_ACTIVE: u64 = 0x300;
pub const HEARTBEAT: u64 = 0x308;
pub const TABLE_SEQUENCE: u64 = 0x310;
pub const HELPER_EPOCH: u64 = 0x314;
/// The guest desktop (apps console U10): a sequence, odd while the helper
/// writes, then x and y (i32) and width and height (u32) of the bounding
/// rectangle of every guest monitor, in the coordinates of the slots'
/// positions.
pub const DESKTOP_SEQ: u64 = 0x318;
pub const DESKTOP: u64 = 0x320;
/// The largest desktop side the reader takes: sixteen 4K monitors in a row.
pub const MAX_DESKTOP: u32 = 16 * WindowDisplay::MAX_WIDTH;

/// Offsets inside one 128-byte slot (L3).
pub mod slot {
    pub const STATE: u64 = 0x00;
    pub const FRAME_SEQ: u64 = 0x04;
    pub const WINDOW: u64 = 0x08;
    pub const FRONT: u64 = 0x10;
    pub const WIDTH: u64 = 0x14;
    pub const HEIGHT: u64 = 0x18;
    pub const STRIDE: u64 = 0x1c;
    pub const FORMAT: u64 = 0x20;
    pub const DAMAGE: u64 = 0x24;
    pub const FLAGS: u64 = 0x34;
    pub const X: u64 = 0x38;
    pub const Y: u64 = 0x3c;
    pub const PARENT: u64 = 0x40;
    pub const DPI: u64 = 0x48;
    pub const BUFFER0: u64 = 0x50;
    pub const BUFFER1: u64 = 0x60;
    pub const GEOMETRY_SEQ: u64 = 0x70;
    /// The frame sequence the helper writes next (F5): not 0 and not the
    /// frame sequence while a publication is written or a claimed slot has
    /// no frame yet. A helper that does not write it leaves 0.
    pub const PUBLISHING: u64 = 0x74;

    pub const FREE: u32 = 0;
    pub const LIVE: u32 = 1;
}

/// Slot flags at `0x34`.
pub mod flags {
    pub const VISIBLE: u32 = 1;
    pub const FOCUSED: u32 = 2;
    pub const MINIMIZED: u32 = 4;
    pub const POPUP: u32 = 8;
    pub const SUSPENDED: u32 = 16;
}

const PAGE: u64 = 4096;
const WARN_EVERY: Duration = Duration::from_secs(5);

/// Why a publication of a slot was not served (L5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    /// A live slot whose window id is 0.
    Window,
    /// The front buffer index is not 0 or 1.
    Front,
    /// Width or height is 0 or larger than the header's maximum.
    Size,
    /// The stride is under four bytes a pixel or not a multiple of four.
    Stride,
    /// A buffer extent is not page aligned or lies outside the heap.
    Extent,
    /// Stride times height does not fit the front buffer's extent.
    Length,
    /// The pixel format is not XRGB8888.
    Format,
    /// The damage rectangle reaches outside the frame.
    Damage,
}

impl Refusal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Window => "window id 0",
            Self::Front => "front buffer not 0 or 1",
            Self::Size => "width or height out of range",
            Self::Stride => "stride too small or not a multiple of four",
            Self::Extent => "buffer extent unaligned or outside the heap",
            Self::Length => "frame larger than its buffer",
            Self::Format => "unknown pixel format",
            Self::Damage => "damage outside the frame",
        }
    }
}

/// One published frame of one window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowFrame {
    pub slot: u32,
    pub window: u64,
    pub seq: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// The guest's damage, or the whole frame when it wrote none.
    pub damage: vmlab_hv_display::Rect,
    pub flags: u32,
    /// The frame's top left pixel on the guest desktop.
    pub x: i32,
    pub y: i32,
    pub parent: u64,
    pub dpi: u32,
    /// The slot's geometry sequence when the frame was read.
    pub geometry: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowEvent {
    Frame(WindowFrame),
    /// The window's slot is free, or the host epoch moved: no more frames.
    Gone(u64),
    /// The geometry sequence of a served window moved without a new frame:
    /// the window has a new position on the guest desktop (L3 `0x70`).
    Moved {
        window: u64,
        x: i32,
        y: i32,
    },
}

/// What a slot held at the last poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Seen {
    window: u64,
    /// The last sequence read, served or refused.
    seq: u32,
    /// The geometry sequence of the last served frame or move, `None` while
    /// the slot has served nothing.
    geometry: Option<u32>,
}

/// The fields of a live slot, as read before the pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fields {
    window: u64,
    front: u32,
    width: u32,
    height: u32,
    stride: u32,
    format: u32,
    damage: [u32; 4],
    flags: u32,
    x: i32,
    y: i32,
    parent: u64,
    dpi: u32,
    buffers: [(u64, u64); 2],
    geometry: u32,
}

/// Reads the slot table of a version-two region.
pub struct WindowReader {
    region: Arc<Region>,
    slots: u32,
    /// The heap's bounds, from the host's own layout. The header's copies at
    /// 0x50 and 0x58 are guest-writable and never trusted.
    heap: u64,
    heap_end: u64,
    epoch: u64,
    seen: Vec<Option<Seen>>,
    refused: BTreeMap<Refusal, u64>,
    retries: u64,
    warned: BTreeMap<Refusal, Instant>,
    /// The last whole read of the guest desktop (U10).
    desktop: Option<vmlab_hv_display::Desktop>,
}

impl WindowReader {
    pub fn new(region: Arc<Region>) -> io::Result<Self> {
        let Kind::Windows { slots } = region.kind() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the window reader needs a version-two region",
            ));
        };
        Ok(Self {
            epoch: region.epoch(),
            heap: WindowDisplay::heap_offset(slots),
            heap_end: region.size(),
            region,
            slots,
            seen: vec![None; slots as usize],
            refused: BTreeMap::new(),
            retries: 0,
            warned: BTreeMap::new(),
            desktop: None,
        })
    }

    /// Publications refused so far, by reason. vmlab-hv's diagnostics.
    pub fn refused(&self) -> &BTreeMap<Refusal, u64> {
        &self.refused
    }

    /// Reads that found the sequence moved and read again (L4).
    pub fn retries(&self) -> u64 {
        self.retries
    }

    /// The guest desktop the helper wrote (U10): `None` before it wrote
    /// one (and after a reset, which empties the header), and for a size of
    /// 0 or past [`MAX_DESKTOP`]. While the helper writes it, the last whole
    /// read stands.
    pub fn desktop(&mut self) -> Option<vmlab_hv_display::Desktop> {
        let r = &self.region;
        let seq = r.load_u32(DESKTOP_SEQ);
        if seq == 0 {
            self.desktop = None;
            return None;
        }
        if seq % 2 == 1 {
            return self.desktop;
        }
        let desktop = vmlab_hv_display::Desktop {
            x: r.load_u32(DESKTOP) as i32,
            y: r.load_u32(DESKTOP + 4) as i32,
            width: r.load_u32(DESKTOP + 8),
            height: r.load_u32(DESKTOP + 12),
        };
        fence(Ordering::Acquire);
        if r.load_u32(DESKTOP_SEQ) != seq {
            return self.desktop;
        }
        self.desktop = Some(desktop).filter(|d| {
            (1..=MAX_DESKTOP).contains(&d.width) && (1..=MAX_DESKTOP).contains(&d.height)
        });
        self.desktop
    }

    /// Every change since the last poll: frames of windows with a new
    /// sequence, and the windows that ended.
    pub fn poll(&mut self) -> io::Result<Vec<WindowEvent>> {
        self.poll_with_hook(|_| {})
    }

    pub(crate) fn poll_with_hook(
        &mut self,
        mut sampled: impl FnMut(u32),
    ) -> io::Result<Vec<WindowEvent>> {
        let mut events = Vec::new();
        let epoch = self.region.epoch();
        if epoch != self.epoch {
            self.epoch = epoch;
            for seen in self.seen.iter_mut().filter_map(Option::take) {
                if seen.window != 0 {
                    events.push(WindowEvent::Gone(seen.window));
                }
            }
        }
        for index in 0..self.slots {
            let base = WindowDisplay::TABLE_OFFSET + index as u64 * WindowDisplay::SLOT_SIZE;
            let state = self.region.load_u32(base + slot::STATE);
            let window = self.region.load_u64(base + slot::WINDOW);
            if let Some(seen) = self.seen[index as usize]
                && (state != slot::LIVE || seen.window != window)
            {
                self.seen[index as usize] = None;
                if seen.window != 0 {
                    events.push(WindowEvent::Gone(seen.window));
                }
            }
            if state != slot::LIVE {
                continue;
            }
            let seq = self.region.load_u32(base + slot::FRAME_SEQ);
            if seq == 0 {
                continue;
            }
            if let Some(seen) = &mut self.seen[index as usize]
                && seen.seq == seq
            {
                if let Some(event) = Self::moved(&self.region, base, seen) {
                    events.push(event);
                }
                continue;
            }
            match self.read_slot(index, base, &mut sampled)? {
                Read::Frame(frame) => {
                    self.seen[index as usize] = Some(Seen {
                        window: frame.window,
                        seq: frame.seq,
                        geometry: Some(frame.geometry),
                    });
                    events.push(WindowEvent::Frame(frame));
                }
                Read::Refused {
                    seq,
                    window,
                    reason,
                } => {
                    *self.refused.entry(reason).or_default() += 1;
                    self.warn(index, seq, reason);
                    // Counted once: the same sequence is not read again. A
                    // window id of 0 names no window and never gets a Gone.
                    self.seen[index as usize] = Some(Seen {
                        window,
                        seq,
                        geometry: None,
                    });
                }
                Read::Torn => {}
            }
        }
        Ok(events)
    }

    /// A move of a served window with no new frame: the geometry sequence
    /// changed, and it did not change again while the position was read.
    fn moved(region: &Region, base: u64, seen: &mut Seen) -> Option<WindowEvent> {
        let served = seen.geometry?;
        let geometry = region.load_u32(base + slot::GEOMETRY_SEQ);
        if geometry == served {
            return None;
        }
        let x = region.load_u32(base + slot::X) as i32;
        let y = region.load_u32(base + slot::Y) as i32;
        fence(Ordering::Acquire);
        if geometry != region.load_u32(base + slot::GEOMETRY_SEQ) {
            return None;
        }
        seen.geometry = Some(geometry);
        Some(WindowEvent::Moved {
            window: seen.window,
            x,
            y,
        })
    }

    fn warn(&mut self, index: u32, seq: u32, reason: Refusal) {
        let now = Instant::now();
        let last = self.warned.get(&reason);
        if last.is_none_or(|last| now.saturating_duration_since(*last) >= WARN_EVERY) {
            self.warned.insert(reason, now);
            log::warn!(
                "window display: slot {index} frame {seq} refused: {} ({} refused for this reason)",
                reason.as_str(),
                self.refused.get(&reason).copied().unwrap_or_default()
            );
        }
    }

    fn fields(&self, base: u64) -> Fields {
        let load = |offset| self.region.load_u32(base + offset);
        let load64 = |offset| self.region.load_u64(base + offset);
        Fields {
            window: load64(slot::WINDOW),
            front: load(slot::FRONT),
            width: load(slot::WIDTH),
            height: load(slot::HEIGHT),
            stride: load(slot::STRIDE),
            format: load(slot::FORMAT),
            damage: [0, 4, 8, 12].map(|o| load(slot::DAMAGE + o)),
            flags: load(slot::FLAGS),
            x: load(slot::X) as i32,
            y: load(slot::Y) as i32,
            parent: load64(slot::PARENT),
            dpi: load(slot::DPI),
            buffers: [
                (load64(slot::BUFFER0), load64(slot::BUFFER0 + 8)),
                (load64(slot::BUFFER1), load64(slot::BUFFER1 + 8)),
            ],
            geometry: load(slot::GEOMETRY_SEQ),
        }
    }

    /// The checks of L5, in the contract's order.
    fn check(&self, fields: &Fields) -> Result<(u64, u64), Refusal> {
        let (heap, heap_end) = (self.heap, self.heap_end);
        let (width, height, stride) = (fields.width, fields.height, fields.stride);
        if fields.window == 0 {
            return Err(Refusal::Window);
        }
        if fields.front > 1 {
            return Err(Refusal::Front);
        }
        if width == 0
            || height == 0
            || width > WindowDisplay::MAX_WIDTH
            || height > WindowDisplay::MAX_HEIGHT
        {
            return Err(Refusal::Size);
        }
        if (stride as u64) < width as u64 * 4 || !stride.is_multiple_of(4) {
            return Err(Refusal::Stride);
        }
        for (offset, length) in fields.buffers {
            if !offset.is_multiple_of(PAGE)
                || offset < heap
                || offset.checked_add(length).is_none_or(|end| end > heap_end)
            {
                return Err(Refusal::Extent);
            }
        }
        let (offset, length) = fields.buffers[fields.front as usize];
        let bytes = stride as u64 * height as u64;
        if bytes > length {
            return Err(Refusal::Length);
        }
        if fields.format != XRGB8888 {
            return Err(Refusal::Format);
        }
        let [x, y, w, h] = fields.damage.map(u64::from);
        if x + w > width as u64 || y + h > height as u64 {
            return Err(Refusal::Damage);
        }
        Ok((offset, bytes))
    }

    fn read_slot(
        &mut self,
        index: u32,
        base: u64,
        sampled: &mut impl FnMut(u32),
    ) -> io::Result<Read> {
        for attempt in 0..3 {
            if attempt > 0 {
                self.retries += 1;
            }
            let seq = self.region.load_u32(base + slot::FRAME_SEQ);
            let fields = self.fields(base);
            sampled(index);
            if seq != self.region.load_u32(base + slot::FRAME_SEQ) {
                continue;
            }
            // The helper writes the fields of its next publication before it
            // moves the sequence, and a claim leaves the last window's fields
            // in the slot: those are no frame of this sequence (F5).
            let publishing = self.region.load_u32(base + slot::PUBLISHING);
            if publishing != 0 && publishing != seq {
                return Ok(Read::Torn);
            }
            let (offset, bytes) = match self.check(&fields) {
                Ok(extent) => extent,
                Err(reason) => {
                    return Ok(Read::Refused {
                        seq,
                        window: fields.window,
                        reason,
                    });
                }
            };
            let mut pixels = vec![0; bytes as usize];
            self.region.read(offset, &mut pixels)?;
            fence(Ordering::Acquire);
            if seq != self.region.load_u32(base + slot::FRAME_SEQ) {
                continue;
            }
            let rect = if fields.damage == [0; 4] {
                [0, 0, fields.width, fields.height]
            } else {
                fields.damage
            };
            return Ok(Read::Frame(WindowFrame {
                slot: index,
                window: fields.window,
                seq,
                width: fields.width,
                height: fields.height,
                stride: fields.stride,
                damage: vmlab_hv_display::Rect {
                    x: rect[0],
                    y: rect[1],
                    width: rect[2],
                    height: rect[3],
                },
                flags: fields.flags,
                x: fields.x,
                y: fields.y,
                parent: fields.parent,
                dpi: fields.dpi,
                geometry: fields.geometry,
                pixels,
            }));
        }
        Ok(Read::Torn)
    }
}

enum Read {
    Frame(WindowFrame),
    Refused {
        seq: u32,
        window: u64,
        reason: Refusal,
    },
    Torn,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdisplay::Device;
    use crate::{Resettable, Snapshot};

    const SIZE: u64 = 256 << 20;

    /// A change that spoils one field of a published slot.
    type Spoil = Box<dyn Fn(&Region)>;

    /// A guest writer in the same process: the helper's side of L4.
    struct Writer {
        region: Arc<Region>,
        base: u64,
        heap: u64,
        seq: u32,
    }

    impl Writer {
        fn new(region: &Arc<Region>, index: u32) -> Self {
            Self {
                region: region.clone(),
                base: WindowDisplay::TABLE_OFFSET + index as u64 * WindowDisplay::SLOT_SIZE,
                heap: heap_of(region),
                seq: 0,
            }
        }
        fn claim(&mut self, window: u64, extents: [(u64, u64); 2]) {
            let r = &self.region;
            r.store_u32(self.base + slot::PUBLISHING, self.seq + 1);
            fence(Ordering::SeqCst);
            r.store_u64(self.base + slot::WINDOW, window);
            for (i, (offset, length)) in extents.into_iter().enumerate() {
                let at = if i == 0 { slot::BUFFER0 } else { slot::BUFFER1 };
                r.store_u64(self.base + at, self.heap + offset);
                r.store_u64(self.base + at + 8, length);
            }
            r.store_u32(self.base + slot::STATE, slot::LIVE);
        }
        fn publish(&mut self, width: u32, height: u32, damage: [u32; 4], fill: u8) {
            self.begin(width, height, damage, fill, false);
            self.end();
        }
        /// A publication that a resize grew: the back extent is cut to the
        /// frame, so a front read with the new size overruns it.
        fn publish_grown(&mut self, width: u32, height: u32, fill: u8) {
            self.begin(width, height, [0; 4], fill, true);
            self.end();
        }
        /// A publication up to the front buffer index: every field but the
        /// sequence written.
        fn begin(&mut self, width: u32, height: u32, damage: [u32; 4], fill: u8, grow: bool) {
            let r = &self.region;
            let front = (self.seq + 1) % 2;
            let at = if front == 0 {
                slot::BUFFER0
            } else {
                slot::BUFFER1
            };
            let offset = r.load_u64(self.base + at);
            let bytes = (width * 4 * height) as u64;
            r.write(offset, &vec![fill; bytes as usize]).unwrap();
            r.store_u32(self.base + slot::PUBLISHING, self.seq + 1);
            fence(Ordering::SeqCst);
            if grow {
                r.store_u64(self.base + at + 8, bytes.next_multiple_of(PAGE));
            }
            r.store_u32(self.base + slot::WIDTH, width);
            r.store_u32(self.base + slot::HEIGHT, height);
            r.store_u32(self.base + slot::STRIDE, width * 4);
            r.store_u32(self.base + slot::FORMAT, XRGB8888);
            for (i, value) in damage.into_iter().enumerate() {
                r.store_u32(self.base + slot::DAMAGE + 4 * i as u64, value);
            }
            r.store_u32(self.base + slot::FRONT, front);
        }
        fn end(&mut self) {
            fence(Ordering::SeqCst);
            self.seq += 1;
            self.region.store_u32(self.base + slot::FRAME_SEQ, self.seq);
        }
        fn bump(&mut self) {
            self.seq += 1;
            self.region
                .store_u32(self.base + slot::PUBLISHING, self.seq);
            self.region.store_u32(self.base + slot::FRAME_SEQ, self.seq);
        }
        fn free(&mut self) {
            self.region.store_u32(self.base + slot::STATE, slot::FREE);
        }
    }

    /// The heap offset of the host's layout, not the guest-writable header.
    fn heap_of(region: &Region) -> u64 {
        let Kind::Windows { slots } = region.kind() else {
            unreachable!("a version-two region")
        };
        WindowDisplay::heap_offset(slots)
    }

    fn frames(events: &[WindowEvent]) -> Vec<&WindowFrame> {
        events
            .iter()
            .filter_map(|e| match e {
                WindowEvent::Frame(f) => Some(f),
                WindowEvent::Gone(_) | WindowEvent::Moved { .. } => None,
            })
            .collect()
    }

    #[test]
    fn version_two_header_and_layout() {
        let device = Device::new_windows(SIZE, 2).unwrap();
        let r = &device.region;
        let mut magic = [0; 8];
        r.read(0, &mut magic).unwrap();
        assert_eq!(&magic, b"VMLABDSP");
        assert_eq!((r.load_u32(8), r.load_u32(12)), (2, 4096));
        assert_eq!(r.load_u64(0x10), SIZE);
        assert_eq!((r.load_u32(0x18), r.load_u32(0x1c)), (3840, 2160));
        assert_eq!(r.load_u32(0x20), 0, "no monitor buffers");
        assert_eq!(r.load_u32(0x40), FEATURE_WINDOWS);
        assert_eq!(r.load_u32(0x44), 2);
        assert_eq!(r.load_u64(0x48), 0x41000);
        assert_eq!(r.load_u64(0x50), 0x42000);
        assert_eq!(r.load_u64(0x58), SIZE - 0x42000);
        assert_eq!(r.load_u32(HOST_EPOCH), 1);
        assert_eq!(device.state_id(), "vdisplay-windows");
        assert!(
            Device::new_windows(32 << 20, 1).is_err(),
            "no room for a 4K window"
        );
        assert!(Device::new_windows(SIZE, 0).is_err());
        assert!(Device::new_windows(SIZE, 33).is_err());
        assert!(WindowReader::new(Device::new(128 << 20).unwrap().region).is_err());
    }

    /// U10: the guest desktop is read whole, never while the helper writes
    /// it, and never with a size of 0 or past the bound; a reset empties it.
    #[test]
    fn the_guest_desktop_is_read_between_writes_and_a_reset_empties_it() {
        let mut device = Device::new_windows(SIZE, 1).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let r = device.region.clone();
        assert_eq!(reader.desktop(), None, "nothing written");
        let write = |seq: u32, x: i32, y: i32, w: u32, h: u32| {
            r.store_u32(DESKTOP, x as u32);
            r.store_u32(DESKTOP + 4, y as u32);
            r.store_u32(DESKTOP + 8, w);
            r.store_u32(DESKTOP + 12, h);
            r.store_u32(DESKTOP_SEQ, seq);
        };
        write(1, -1920, 0, 3840, 1080);
        assert_eq!(reader.desktop(), None, "an odd sequence: being written");
        write(2, -1920, 0, 3840, 1080);
        let two = Some(vmlab_hv_display::Desktop {
            x: -1920,
            y: 0,
            width: 3840,
            height: 1080,
        });
        assert_eq!(reader.desktop(), two);
        write(3, 0, 0, 1, 1);
        assert_eq!(reader.desktop(), two, "being written: the last read stands");
        write(4, 0, 0, 0, 1080);
        assert_eq!(reader.desktop(), None, "a width of 0");
        write(6, 0, 0, MAX_DESKTOP + 1, 1080);
        assert_eq!(reader.desktop(), None, "wider than the bound");
        write(8, 0, 0, 1920, 1080);
        assert!(reader.desktop().is_some());
        device.reset().unwrap();
        assert_eq!(reader.desktop(), None, "a reset writes the header again");
    }

    #[test]
    fn a_move_without_a_frame_reports_the_new_position_once() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let mut a = Writer::new(&device.region, 0);
        let r = &device.region;
        a.claim(7, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        // A geometry change before the first served frame names nothing.
        r.store_u32(a.base + slot::GEOMETRY_SEQ, 1);
        assert!(reader.poll().unwrap().is_empty());
        r.store_u32(a.base + slot::X, 10);
        r.store_u32(a.base + slot::Y, 20);
        a.publish(2, 2, [0; 4], 1);
        let events = reader.poll().unwrap();
        let frame = frames(&events)[0];
        assert_eq!((frame.x, frame.y, frame.geometry), (10, 20, 1));
        r.store_u32(a.base + slot::X, (-5i32) as u32);
        r.store_u32(a.base + slot::Y, 30);
        r.store_u32(a.base + slot::GEOMETRY_SEQ, 2);
        assert_eq!(
            reader.poll().unwrap(),
            vec![WindowEvent::Moved {
                window: 7,
                x: -5,
                y: 30
            }]
        );
        assert!(reader.poll().unwrap().is_empty(), "one move is told once");
        a.free();
        assert_eq!(reader.poll().unwrap(), vec![WindowEvent::Gone(7)]);
    }

    #[test]
    fn claim_frames_damage_resize_free_and_two_slots() {
        let device = Device::new_windows(SIZE, 2).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let mut a = Writer::new(&device.region, 0);
        let mut b = Writer::new(&device.region, 1);
        assert!(reader.poll().unwrap().is_empty());
        a.claim(0x1_0000_0001, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        assert!(reader.poll().unwrap().is_empty(), "claimed, no frame yet");
        a.publish(4, 2, [0; 4], 7);
        let events = reader.poll().unwrap();
        let frame = frames(&events)[0];
        assert_eq!((frame.slot, frame.window, frame.seq), (0, 0x1_0000_0001, 1));
        assert_eq!((frame.width, frame.height, frame.stride), (4, 2, 16));
        assert_eq!(
            frame.damage,
            vmlab_hv_display::Rect {
                x: 0,
                y: 0,
                width: 4,
                height: 2
            }
        );
        assert_eq!(frame.pixels, vec![7; 32]);
        assert!(
            reader.poll().unwrap().is_empty(),
            "the same sequence is read once"
        );
        a.publish(4, 2, [1, 1, 2, 1], 8);
        let events = reader.poll().unwrap();
        assert_eq!(
            frames(&events)[0].damage,
            vmlab_hv_display::Rect {
                x: 1,
                y: 1,
                width: 2,
                height: 1
            }
        );
        // A size change with new extents.
        a.claim(0x1_0000_0001, [(2 << 20, 4 << 20), (6 << 20, 4 << 20)]);
        a.publish(640, 480, [0; 4], 9);
        b.claim(0x1_0000_0002, [(10 << 20, 1 << 20), (11 << 20, 1 << 20)]);
        b.publish(2, 2, [0; 4], 3);
        let events = reader.poll().unwrap();
        let got = frames(&events);
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].window, got[0].width, got[0].height),
            (0x1_0000_0001, 640, 480)
        );
        assert!(got[0].pixels.iter().all(|p| *p == 9));
        assert_eq!(
            (got[1].slot, got[1].window, got[1].pixels.len()),
            (1, 0x1_0000_0002, 16)
        );
        a.free();
        assert_eq!(
            reader.poll().unwrap(),
            vec![WindowEvent::Gone(0x1_0000_0001)]
        );
        assert!(reader.poll().unwrap().is_empty());
        // A new window in the same slot: the old one has gone already.
        a.claim(0x1_0000_0003, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        a.publish(1, 1, [0; 4], 1);
        assert_eq!(frames(&reader.poll().unwrap())[0].window, 0x1_0000_0003);
        // A slot that names another window without a free in between.
        a.claim(0x1_0000_0004, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        a.publish(1, 1, [0; 4], 1);
        let events = reader.poll().unwrap();
        assert_eq!(events[0], WindowEvent::Gone(0x1_0000_0003));
        assert_eq!(frames(&events)[0].window, 0x1_0000_0004);
    }

    #[test]
    fn a_moved_sequence_is_read_again_and_counted() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let region = device.region.clone();
        let mut reader = WindowReader::new(region.clone()).unwrap();
        let mut a = Writer::new(&region, 0);
        a.claim(5, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        a.publish(2, 1, [0; 4], 4);
        // The sequence moves below with nothing else written: a helper that
        // does not write the publishing sequence.
        region.store_u32(WindowDisplay::TABLE_OFFSET + slot::PUBLISHING, 0);
        let mut samples = 0;
        let events = reader
            .poll_with_hook(|_| {
                samples += 1;
                if samples == 1 {
                    region.store_u32(WindowDisplay::TABLE_OFFSET + slot::FRAME_SEQ, 2);
                }
            })
            .unwrap();
        assert_eq!(samples, 2);
        assert_eq!(frames(&events)[0].seq, 2);
        assert_eq!(reader.retries(), 1);
        // A writer that never stops moving the sequence: no frame, no refusal.
        let mut seq = 3;
        region.store_u32(WindowDisplay::TABLE_OFFSET + slot::FRAME_SEQ, seq);
        let events = reader
            .poll_with_hook(|_| {
                seq += 1;
                region.store_u32(WindowDisplay::TABLE_OFFSET + slot::FRAME_SEQ, seq);
            })
            .unwrap();
        assert!(events.is_empty());
        assert_eq!(reader.retries(), 3);
        assert!(reader.refused().is_empty());
        assert_eq!(frames(&reader.poll().unwrap())[0].seq, seq);
    }

    #[test]
    fn every_wrong_field_of_l5_is_refused_and_counted() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let r = device.region.clone();
        let heap = heap_of(&r);
        let heap_end = r.size();
        let mut reader = WindowReader::new(r.clone()).unwrap();
        let mut a = Writer::new(&r, 0);
        let base = WindowDisplay::TABLE_OFFSET;
        let good = [(0, 1 << 20), (1 << 20, 1 << 20)];
        let cases: Vec<(Refusal, Spoil)> = vec![
            (
                Refusal::Window,
                Box::new(move |r| r.store_u64(base + slot::WINDOW, 0)),
            ),
            (
                Refusal::Front,
                Box::new(move |r| r.store_u32(base + slot::FRONT, 2)),
            ),
            (
                Refusal::Size,
                Box::new(move |r| r.store_u32(base + slot::WIDTH, 0)),
            ),
            (
                Refusal::Size,
                Box::new(move |r| r.store_u32(base + slot::HEIGHT, 2161)),
            ),
            (
                Refusal::Size,
                Box::new(move |r| r.store_u32(base + slot::WIDTH, 3841)),
            ),
            (
                Refusal::Stride,
                Box::new(move |r| r.store_u32(base + slot::STRIDE, 15)),
            ),
            (
                Refusal::Stride,
                Box::new(move |r| r.store_u32(base + slot::STRIDE, 18)),
            ),
            (
                Refusal::Extent,
                Box::new(move |r| r.store_u64(base + slot::BUFFER0, heap + 1)),
            ),
            (
                Refusal::Extent,
                Box::new(move |r| r.store_u64(base + slot::BUFFER1, heap - 4096)),
            ),
            (
                Refusal::Extent,
                Box::new(move |r| r.store_u64(base + slot::BUFFER0, heap_end - 4096)),
            ),
            (
                Refusal::Extent,
                Box::new(move |r| r.store_u64(base + slot::BUFFER1 + 8, u64::MAX)),
            ),
            (
                Refusal::Length,
                Box::new(move |r| {
                    let front = r.load_u32(base + slot::FRONT) as u64;
                    r.store_u64(base + slot::BUFFER0 + 16 * front + 8, 31);
                }),
            ),
            (
                Refusal::Format,
                Box::new(move |r| r.store_u32(base + slot::FORMAT, 0x34324241)),
            ),
            (
                Refusal::Damage,
                Box::new(move |r| {
                    r.store_u32(base + slot::DAMAGE, 3);
                    r.store_u32(base + slot::DAMAGE + 8, 2);
                }),
            ),
            (
                Refusal::Damage,
                Box::new(move |r| {
                    r.store_u32(base + slot::DAMAGE + 4, 1);
                    r.store_u32(base + slot::DAMAGE + 12, 2);
                }),
            ),
        ];
        let mut want: BTreeMap<Refusal, u64> = BTreeMap::new();
        for (window, (reason, spoil)) in cases.iter().enumerate() {
            let window = window as u64 + 1;
            a.claim(window, good);
            a.publish(4, 2, [0; 4], 1);
            spoil(&r);
            let events = reader.poll().unwrap();
            assert!(
                frames(&events).is_empty(),
                "{reason:?} was served: {events:?}"
            );
            *want.entry(*reason).or_default() += 1;
            assert_eq!(reader.refused(), &want, "after {reason:?}");
            assert!(
                reader.poll().unwrap().is_empty(),
                "a refusal is counted once"
            );
            // The next good publication of the slot is served.
            a.claim(window, good);
            r.store_u32(base + slot::DAMAGE, 0);
            r.store_u32(base + slot::DAMAGE + 4, 0);
            r.store_u32(base + slot::DAMAGE + 8, 0);
            r.store_u32(base + slot::DAMAGE + 12, 0);
            a.publish(4, 2, [0; 4], 2);
            let events = reader.poll().unwrap();
            assert_eq!(frames(&events).len(), 1, "after {reason:?}: {events:?}");
            a.free();
            reader.poll().unwrap();
        }
        // Extents of two slots may overlap: only the guest's own pictures suffer.
        a.claim(99, [(0, 1 << 20), (0, 1 << 20)]);
        a.publish(4, 2, [0; 4], 5);
        assert_eq!(frames(&reader.poll().unwrap()).len(), 1);
    }

    #[test]
    fn the_guest_writable_heap_fields_do_not_widen_the_extents() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let r = device.region.clone();
        let mut reader = WindowReader::new(r.clone()).unwrap();
        let base = WindowDisplay::TABLE_OFFSET;
        // A guest that claims a heap of 2^62 bytes from offset 0, then
        // publishes a 4K window with a huge stride and an extent past the BAR.
        r.store_u64(0x50, 0);
        r.store_u64(0x58, 1 << 62);
        r.store_u64(base + slot::WINDOW, 1);
        r.store_u32(base + slot::WIDTH, 3840);
        r.store_u32(base + slot::HEIGHT, 2160);
        r.store_u32(base + slot::STRIDE, 0xFFFF_FFFC);
        r.store_u32(base + slot::FORMAT, XRGB8888);
        r.store_u32(base + slot::FRONT, 0);
        r.store_u64(base + slot::BUFFER0, 0);
        r.store_u64(base + slot::BUFFER0 + 8, 1 << 61);
        r.store_u64(base + slot::BUFFER1, 0);
        r.store_u64(base + slot::BUFFER1 + 8, 1 << 61);
        r.store_u32(base + slot::STATE, slot::LIVE);
        r.store_u32(base + slot::FRAME_SEQ, 1);
        assert!(frames(&reader.poll().unwrap()).is_empty());
        assert_eq!(reader.refused().get(&Refusal::Extent), Some(&1));
        // An offset near the end of the address space neither panics nor
        // passes: the bounds are the host's.
        r.store_u64(0x50, u64::MAX - 4095);
        r.store_u64(0x58, u64::MAX);
        r.store_u64(base + slot::BUFFER0, u64::MAX - 4095);
        r.store_u64(base + slot::BUFFER0 + 8, 1 << 20);
        r.store_u32(base + slot::STRIDE, 3840 * 4);
        r.store_u32(base + slot::FRAME_SEQ, 2);
        assert!(frames(&reader.poll().unwrap()).is_empty());
        assert_eq!(reader.refused().get(&Refusal::Extent), Some(&2));
    }

    #[test]
    fn reset_and_restore_end_every_window_and_move_the_host_epoch() {
        let mut device = Device::new_windows(SIZE, 2).unwrap();
        let r = device.region.clone();
        let mut reader = WindowReader::new(r.clone()).unwrap();
        let mut a = Writer::new(&r, 0);
        let mut b = Writer::new(&r, 1);
        a.claim(1, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        a.publish(1, 1, [0; 4], 1);
        b.claim(2, [(2 << 20, 1 << 20), (3 << 20, 1 << 20)]);
        b.publish(1, 1, [0; 4], 1);
        assert_eq!(frames(&reader.poll().unwrap()).len(), 2);
        r.store_u32(HELPER_EPOCH, 7);
        let saved = device.save_state().unwrap();
        assert!(saved.len() < 20000, "the header page only");
        r.store_u32(HELPER_EPOCH, 8);
        a.publish(1, 1, [0; 4], 2);
        device.restore_state(&saved).unwrap();
        assert_eq!(r.load_u32(HOST_EPOCH), 2);
        assert_eq!(r.load_u32(HELPER_EPOCH), 7, "the header comes back");
        assert_eq!(r.load_u32(WindowDisplay::TABLE_OFFSET + slot::STATE), 0);
        assert_eq!(
            reader.poll().unwrap(),
            vec![WindowEvent::Gone(1), WindowEvent::Gone(2)]
        );
        // The helper publishes again in full, under new ids.
        a.claim(3, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        a.publish(1, 1, [0; 4], 3);
        assert_eq!(frames(&reader.poll().unwrap())[0].window, 3);
        device.reset().unwrap();
        assert_eq!(r.load_u32(HOST_EPOCH), 3, "never a value the guest saw");
        assert_eq!(r.load_u32(8), 2);
        assert_eq!(reader.poll().unwrap(), vec![WindowEvent::Gone(3)]);
        a.bump();
        assert!(reader.poll().unwrap().is_empty(), "the table is empty");
        // A snapshot of the other layout is refused.
        let monitor = Device::new(128 << 20).unwrap().save_state().unwrap();
        assert!(device.restore_state(&monitor).is_err());
        // A new process restores a snapshot taken at host epoch 3: its own
        // counter is at 1, and the epoch still moves past the saved one.
        let saved = device.save_state().unwrap();
        let mut fresh = Device::new_windows(SIZE, 2).unwrap();
        assert_eq!(fresh.region.load_u32(HOST_EPOCH), 1);
        fresh.restore_state(&saved).unwrap();
        assert_eq!(
            fresh.region.load_u32(HOST_EPOCH),
            4,
            "never the epoch of the restored header"
        );
        fresh.reset().unwrap();
        assert_eq!(fresh.region.load_u32(HOST_EPOCH), 5);
    }

    /// F5: a resize writes the new size before it moves the sequence. A
    /// read in between found the new size over the old front's extent and
    /// refused the frame as larger than its buffer; it now waits.
    #[test]
    fn a_read_during_a_resize_waits_for_the_whole_publication() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let mut a = Writer::new(&device.region, 0);
        a.claim(7, [(0, PAGE), (1 << 20, PAGE)]);
        a.publish_grown(16, 16, 1);
        assert_eq!(frames(&reader.poll().unwrap())[0].width, 16);
        a.begin(200, 100, [0; 4], 2, true);
        assert!(reader.poll().unwrap().is_empty(), "half written");
        a.end();
        let events = reader.poll().unwrap();
        let frame = frames(&events)[0];
        assert_eq!((frame.seq, frame.width, frame.height), (2, 200, 100));
        assert!(frame.pixels.iter().all(|&p| p == 2));
        assert!(reader.refused().is_empty(), "{:?}", reader.refused());
        assert_eq!(reader.retries(), 0);

        // A helper that does not write the publishing sequence is read as
        // before, which is how the refusal of F5 came about.
        let r = &device.region;
        a.publish_grown(200, 100, 3);
        r.store_u32(a.base + slot::PUBLISHING, 0);
        // The first stores of the next publication, with frame 3 unread.
        r.store_u32(a.base + slot::WIDTH, 512);
        r.store_u32(a.base + slot::HEIGHT, 256);
        r.store_u32(a.base + slot::STRIDE, 2048);
        assert!(reader.poll().unwrap().is_empty());
        assert_eq!(reader.refused().get(&Refusal::Length), Some(&1));
    }

    /// F5: a claim of a used slot keeps the last window's frame sequence and
    /// fields until the new window's first frame; none of it is served or
    /// refused as a frame of the new window.
    #[test]
    fn a_reused_slot_serves_nothing_until_the_new_window_publishes() {
        let device = Device::new_windows(SIZE, 1).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let mut a = Writer::new(&device.region, 0);
        a.claim(7, [(0, 1 << 20), (1 << 20, 1 << 20)]);
        for fill in 1..=3 {
            a.publish(256, 256, [0; 4], fill);
        }
        assert_eq!(frames(&reader.poll().unwrap())[0].seq, 3);
        a.free();
        a.claim(8, [(2 << 20, PAGE), (3 << 20, PAGE)]);
        assert_eq!(reader.poll().unwrap(), vec![WindowEvent::Gone(7)]);
        assert!(reader.poll().unwrap().is_empty());
        a.publish(16, 16, [0; 4], 9);
        let events = reader.poll().unwrap();
        let frame = frames(&events)[0];
        assert_eq!((frame.window, frame.seq, frame.width), (8, 4, 16));
        assert!(reader.refused().is_empty(), "{:?}", reader.refused());
    }

    /// F5: a guest thread resizes the window on every frame while the host
    /// polls. Every frame served is whole and nothing is refused.
    #[test]
    fn resizes_while_frames_flow_are_never_refused_or_torn() {
        const FRAMES: u32 = 3000;
        const SIZES: [(u32, u32); 4] = [(16, 8), (200, 100), (64, 300), (512, 256)];
        let fill = |width: u32, height: u32| (width ^ height) as u8 | 1;
        let device = Device::new_windows(SIZE, 1).unwrap();
        let mut reader = WindowReader::new(device.region.clone()).unwrap();
        let mut a = Writer::new(&device.region, 0);
        a.claim(7, [(0, PAGE), (8 << 20, PAGE)]);
        let guest = std::thread::spawn(move || {
            for i in 0..FRAMES as usize {
                let (width, height) = SIZES[i % SIZES.len()];
                a.publish_grown(width, height, fill(width, height));
            }
        });
        let mut last = 0;
        while last != FRAMES {
            for event in reader.poll().unwrap() {
                let WindowEvent::Frame(frame) = event else {
                    panic!("only frames: {event:?}");
                };
                assert!(frame.seq > last, "{} after {last}", frame.seq);
                last = frame.seq;
                assert!(SIZES.contains(&(frame.width, frame.height)));
                assert_eq!(frame.stride, frame.width * 4);
                let want = fill(frame.width, frame.height);
                assert!(
                    frame.pixels.iter().all(|&p| p == want),
                    "frame {} of {}x{} torn",
                    frame.seq,
                    frame.width,
                    frame.height
                );
            }
            assert!(reader.refused().is_empty(), "{:?}", reader.refused());
        }
        guest.join().unwrap();
    }
}
