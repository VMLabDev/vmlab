//! The version-2 window region of the apps-console design (L2, L3) as offsets,
//! and the spike's own measure page. Shared by `capture` (the guest writer)
//! and `reader` (the host reader) through `#[path]`.
//!
//! The measure page is not part of the version-2 contract. It exists only in
//! the spike, at a place that the contract leaves to the region's owner.

#![allow(dead_code)]

pub const MAGIC: &[u8; 8] = b"VMLABDSP";
pub const VERSION: u32 = 2;
pub const HEADER_SIZE: u64 = 4096;
pub const FEATURE_WINDOWS: u32 = 1 << 1;
pub const XRGB8888: u32 = 0x3432_5258;
pub const MAX_WIDTH: u32 = 3840;
pub const MAX_HEIGHT: u32 = 2160;
pub const PAGE: u64 = 4096;

// Header, host fields (L2).
pub const H_VERSION: u64 = 0x08;
pub const H_HEADER_SIZE: u64 = 0x0c;
pub const H_REGION_SIZE: u64 = 0x10;
pub const H_MAX_WIDTH: u64 = 0x18;
pub const H_MAX_HEIGHT: u64 = 0x1c;
pub const H_MONITOR_BUFFERS: u64 = 0x20;
pub const H_FEATURES: u64 = 0x40;
pub const H_SLOT_COUNT: u64 = 0x44;
pub const H_TABLE: u64 = 0x48;
pub const H_HEAP: u64 = 0x50;
pub const H_HEAP_SIZE: u64 = 0x58;
pub const H_HOST_EPOCH: u64 = 0x60;
// Header, guest fields (L2).
pub const G_ACTIVE: u64 = 0x300;
pub const G_HEARTBEAT: u64 = 0x308;
pub const G_TABLE_SEQ: u64 = 0x310;
pub const G_HELPER_EPOCH: u64 = 0x314;

// Slot fields (L3). One slot is 128 bytes.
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
/// Spike only (U2): the offset of a third buffer, with the length of buffer 0.
/// Zero when the slot has two buffers, as the contract has.
pub const S_SPIKE_BUF2: u64 = 0x78;

// The spike's standalone layout, used when the program writes the header
// itself because the host has no version-2 device yet (`--standalone`).
pub const MEASURE: u64 = 0x2000;
pub const TABLE: u64 = 0x3000;
pub const HEAP: u64 = 0x10000;

// The measure page (spike only).
/// u64, written by the host reader all the time: its CLOCK_MONOTONIC in ns.
pub const M_HOST_NOW: u64 = MEASURE;
/// u32, `READER_ALIVE` while a host reader runs.
pub const M_READER: u64 = MEASURE + 0x08;
pub const READER_ALIVE: u32 = 0x5245_4144;
/// The ring of per-frame records, one per published frame, by sequence.
pub const M_RING: u64 = MEASURE + 0x100;
pub const RING_ENTRY: u64 = 64;
pub const RING_LEN: u64 = 56;
// Ring entry fields.
pub const R_SEQ: u64 = 0x00;
/// Host time of the app's own draw, from the stamp in the picture; 0 if none.
pub const R_APP_PRESENT: u64 = 0x08;
/// Host time of the frame's `SystemRelativeTime` (the composition).
pub const R_WGC_PRESENT: u64 = 0x10;
/// Host time just before the sequence was raised.
pub const R_PUBLISH: u64 = 0x18;
/// Rows copied into the BAR, and rows in the damage rectangle.
pub const R_ROWS_COPIED: u64 = 0x20;
pub const R_ROWS_DAMAGED: u64 = 0x24;

pub fn ring_entry(seq: u32) -> u64 {
    M_RING + (seq as u64 % RING_LEN) * RING_ENTRY
}

/// The stamp the mover draws: 64 bits of its QPC, one pixel a bit, white for
/// one, then eight pixels of the marker, alternating white and black.
pub const STAMP_BITS: usize = 64;
pub const STAMP_MARKER: usize = 8;

pub fn align_page(value: u64) -> u64 {
    (value + PAGE - 1) & !(PAGE - 1)
}
