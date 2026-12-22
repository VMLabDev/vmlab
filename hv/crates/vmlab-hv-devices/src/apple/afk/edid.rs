//! The EDID of the display of ours (card Z28, I7, I14): one base block of
//! EDID 1.4 that says what IOMFB's mode list says (`iomfb::MODES`, card
//! Z25). Each mode is a detailed timing descriptor, the preferred mode the
//! first, and the image size is IOMFB's `DisplayAttributes`. The DP-AV
//! service hands it to the AP (`afk.rs`), and Linux shows it in the
//! connector's `edid` in sysfs.
//!
//! Sources: the VESA E-EDID standard, release A2 (EDID 1.4): the header,
//! the vendor and product fields, the basic display parameters, the
//! chromaticity, the established and standard timings, the 18-byte
//! descriptors and the checksum. Every value is vmlab-hv's own (V3 source
//! 4, mark D): the vendor letters `VML`, the product, the serial, the
//! year, sRGB primaries and the monitor name.

use crate::apple::iomfb::{IMAGE_SIZE_CM, MODES, Mode};

/// The size of an EDID block.
pub const BLOCK: usize = 128;

/// The monitor name of the display of ours.
pub const MONITOR_NAME: &str = "vmlab-hv";

/// The vendor letters, three of `A` to `Z`.
pub const VENDOR: &str = "VML";
/// The product, the endpoint of the DP-AV service, and the serial number.
pub const PRODUCT: u16 = 0x0028;
pub const SERIAL: u32 = 1;
/// The week (unknown) and the year of manufacture.
pub const WEEK: u8 = 0;
pub const YEAR: u16 = 2026;

/// The primaries of sRGB and its white point, as pairs of coordinates.
pub const RED: [f64; 2] = [0.640, 0.330];
pub const GREEN: [f64; 2] = [0.300, 0.600];
pub const BLUE: [f64; 2] = [0.150, 0.060];
pub const WHITE: [f64; 2] = [0.3127, 0.3290];

/// The gamma, in hundredths.
pub const GAMMA: u16 = 220;

/// The pixel clock of a mode in units of 10 kHz, as a detailed timing
/// carries it.
pub fn clock_10khz(mode: &Mode) -> u16 {
    ((mode.clock_hz() + 5_000) / 10_000) as u16
}

/// One detailed timing descriptor of `mode`.
fn detailed(mode: &Mode) -> [u8; 18] {
    let h = mode.horizontal;
    let v = mode.vertical;
    let h_blank = h.total - h.active;
    let v_blank = v.total - v.active;
    let (width_mm, height_mm) = (IMAGE_SIZE_CM.0 as u32 * 10, IMAGE_SIZE_CM.1 as u32 * 10);
    let clock = clock_10khz(mode).to_le_bytes();
    let lo = |x: u32| (x & 0xff) as u8;
    let hi = |x: u32, shift: u32| (((x >> 8) & 0xf) << shift) as u8;
    let mut d = [0u8; 18];
    d[0] = clock[0];
    d[1] = clock[1];
    d[2] = lo(h.active);
    d[3] = lo(h_blank);
    d[4] = hi(h.active, 4) | hi(h_blank, 0);
    d[5] = lo(v.active);
    d[6] = lo(v_blank);
    d[7] = hi(v.active, 4) | hi(v_blank, 0);
    d[8] = lo(h.front_porch);
    d[9] = lo(h.sync_width);
    d[10] = (((v.front_porch & 0xf) << 4) | (v.sync_width & 0xf)) as u8;
    d[11] = ((((h.front_porch >> 8) & 3) << 6)
        | (((h.sync_width >> 8) & 3) << 4)
        | (((v.front_porch >> 4) & 3) << 2)
        | ((v.sync_width >> 4) & 3)) as u8;
    d[12] = lo(width_mm);
    d[13] = lo(height_mm);
    d[14] = hi(width_mm, 4) | hi(height_mm, 0);
    // No border, not interlaced, digital separate sync.
    d[17] = 0x18 | if mode.positive_syncs() { 0x06 } else { 0 };
    d
}

/// The monitor name descriptor.
fn monitor_name() -> [u8; 18] {
    let mut d = [0u8; 18];
    d[3] = 0xfc;
    let mut text = [0x20u8; 13];
    let name = MONITOR_NAME.as_bytes();
    text[..name.len()].copy_from_slice(name);
    text[name.len()] = 0x0a;
    d[5..].copy_from_slice(&text);
    d
}

/// A chromaticity coordinate in the ten bits of EDID.
pub fn coordinate(value: f64) -> u16 {
    (value * 1024.0).round() as u16
}

/// The vendor as the two bytes of an EDID: three letters of five bits.
pub fn vendor() -> u16 {
    VENDOR
        .bytes()
        .fold(0, |id, c| (id << 5) | u16::from(c - b'A' + 1))
}

/// The UUID of the display (stop G161, card #2973): the 16 bytes of the EDID
/// from the vendor to the gamma, with the serial number as zeros, written as
/// a UUID. Three displays of public registry dumps have it in this form
/// (the report of the card names the dumps).
pub fn uuid() -> String {
    let mut id = [0u8; 16];
    id.copy_from_slice(&edid()[8..24]);
    id[4..8].fill(0);
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02X}")).collect::<String>();
    [&id[..4], &id[4..6], &id[6..8], &id[8..10], &id[10..]]
        .map(hex)
        .join("-")
}

/// The EDID: one base block.
pub fn edid() -> Vec<u8> {
    let mut e = vec![0u8; BLOCK];
    e[..8].copy_from_slice(&[0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x00]);
    e[8..10].copy_from_slice(&vendor().to_be_bytes());
    e[10..12].copy_from_slice(&PRODUCT.to_le_bytes());
    e[12..16].copy_from_slice(&SERIAL.to_le_bytes());
    e[16] = WEEK;
    e[17] = (YEAR - 1990) as u8;
    // EDID 1.4.
    e[18] = 1;
    e[19] = 4;
    // Digital, 8 bits per colour, HDMI-a.
    e[20] = 0x80 | (0b010 << 4) | 0x2;
    e[21] = IMAGE_SIZE_CM.0 as u8;
    e[22] = IMAGE_SIZE_CM.1 as u8;
    e[23] = (GAMMA - 100) as u8;
    // sRGB is the default colour space, the preferred timing is the native
    // mode, RGB 4:4:4 only, no continuous frequency.
    e[24] = 0x04 | 0x02;
    // The primaries and white point of sRGB.
    let [[rx, ry], [gx, gy], [bx, by], [wx, wy]] =
        [RED, GREEN, BLUE, WHITE].map(|point| point.map(coordinate));
    let low = |x: u16, shift: u16| ((x & 3) << shift) as u8;
    e[25] = low(rx, 6) | low(ry, 4) | low(gx, 2) | low(gy, 0);
    e[26] = low(bx, 6) | low(by, 4) | low(wx, 2) | low(wy, 0);
    for (n, c) in [rx, ry, gx, gy, bx, by, wx, wy].into_iter().enumerate() {
        e[27 + n] = (c >> 2) as u8;
    }
    // Established timings: 1024x768 at 60 Hz, the one mode of ours there.
    e[35] = 0;
    e[36] = 0x08;
    e[37] = 0;
    // Standard timings: the 16:9 modes at 60 Hz, then unused slots.
    let mut standard = MODES
        .iter()
        .filter(|mode| mode.horizontal.active * 9 == mode.vertical.active * 16)
        .map(|mode| {
            [
                (mode.horizontal.active / 8 - 31) as u8,
                (0b11 << 6) | (mode.refresh - 60) as u8,
            ]
        })
        .chain(std::iter::repeat([1, 1]));
    for slot in e[38..54].chunks_mut(2) {
        slot.copy_from_slice(&standard.next().unwrap());
    }
    // The descriptors: each mode, the preferred first, then the name.
    let mut modes: Vec<&Mode> = MODES.iter().collect();
    modes.sort_by_key(|mode| std::cmp::Reverse(mode.score));
    let descriptors = modes
        .into_iter()
        .map(detailed)
        .chain(std::iter::once(monitor_name()));
    for (slot, descriptor) in e[54..126].chunks_mut(18).zip(descriptors) {
        slot.copy_from_slice(&descriptor);
    }
    // No extension block.
    e[126] = 0;
    let sum = e[..127].iter().fold(0u8, |sum, b| sum.wrapping_add(*b));
    e[127] = 0u8.wrapping_sub(sum);
    e
}
