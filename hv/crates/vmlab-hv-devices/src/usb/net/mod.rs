//! The USB network functions of the Pi 3B family (phase raspi RD3, card
//! RC12): the Ethernet function of the LAN9514 (`0424:ec00`, Linux's
//! `smsc95xx`) and the LAN7800 (`0424:7800`, `lan78xx`). Both are reached
//! through vendor requests that read and write a register file, move
//! frames on two bulk endpoints with a command header in front of each,
//! and have an interrupt endpoint that reports nothing here (the guest's
//! PHY driver polls the link). Each has its internal PHY on MDIO address 1,
//! behind the register file. Frames go to vmlab's switch through the
//! [`Link`] that the other NICs use.
//!
//! This module holds what the two share: the side of the link that keeps
//! received frames for the bulk IN endpoint ([`Wire`]), the standard
//! requests, the PHY, and the checksum and segmentation offloads.

pub mod lan78xx;
pub mod smsc95xx;

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use parking_lot::Mutex;

use super::state::{Reader, Writer, invalid};
use super::{SetupPacket, UsbTransfer};
use crate::DeviceError;
use crate::nic::{Link, LinkClient, fold, ones_sum};

/// Received frames that wait for a bulk IN transfer. Past this the link
/// holds them, which pushes back on the switch.
const RECEIVE_QUEUE: usize = 512;

/// The link's side of a USB network function: frames received from the
/// switch, and the carrier.
#[derive(Default)]
pub struct Wire {
    received: VecDeque<Vec<u8>>,
    up: bool,
}

impl LinkClient for Wire {
    fn link_changed(&mut self, up: bool) {
        self.up = up;
    }
    fn receive(&mut self, frame: &[u8]) -> bool {
        if self.received.len() >= RECEIVE_QUEUE {
            return false;
        }
        self.received.push_back(frame.to_vec());
        true
    }
    fn poll_timers(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
}

/// A function's connection to the switch: the link and its wire.
pub struct Connection {
    link: Link,
    wire: Arc<Mutex<Wire>>,
}

impl Connection {
    /// A connection to the switch at `socket`, or a port with no cable.
    pub fn new(socket: Option<std::path::PathBuf>) -> std::io::Result<Self> {
        let mut link = Link::new()?;
        let wire = Arc::new(Mutex::new(Wire::default()));
        if let Some(socket) = socket {
            link.start(&wire, socket);
        }
        Ok(Self { link, wire })
    }

    pub fn up(&self) -> bool {
        self.wire.lock().up
    }

    pub fn send(&self, frame: Vec<u8>) {
        self.link.send(frame);
    }

    /// Received frames, oldest first, for as long as `take` takes them.
    pub fn receive(&self, mut take: impl FnMut(&[u8]) -> bool) {
        let mut wire = self.wire.lock();
        let full = wire.received.len() >= RECEIVE_QUEUE;
        while let Some(frame) = wire.received.front() {
            if !take(frame) {
                break;
            }
            wire.received.pop_front();
        }
        drop(wire);
        if full {
            // The link held frames back: offer them again.
            self.link.kick();
        }
    }

    /// Frames sent and not taken by a worker (tests).
    pub fn take_sent(&self) -> Vec<Vec<u8>> {
        self.link.take_sent()
    }

    /// Put a frame on the wire as if the switch had sent it (tests).
    pub fn inject(&self, frame: &[u8]) {
        self.wire.lock().receive(frame);
    }

    /// The wire, which a test keeps to put frames on after the function
    /// went behind a hub.
    pub fn wire(&self) -> Arc<Mutex<Wire>> {
        self.wire.clone()
    }
}

/// The descriptors of a vendor-specific network function with a bulk IN
/// endpoint 1, a bulk OUT endpoint 2 and an interrupt IN endpoint 3.
pub(crate) fn device_descriptor(vendor: u16, product: u16, release: u16) -> Vec<u8> {
    let [vl, vh] = vendor.to_le_bytes();
    let [pl, ph] = product.to_le_bytes();
    let [rl, rh] = release.to_le_bytes();
    vec![
        18, 1, 0, 2, 0xff, 0, 0xff, 64, vl, vh, pl, ph, rl, rh, 1, 2, 3, 1,
    ]
}

pub(crate) fn configuration_descriptor(kind: u8) -> Vec<u8> {
    vec![
        9, kind, 39, 0, 1, 1, 0, 0xe0, 1, // self-powered, remote wakeup
        9, 4, 0, 0, 3, 0xff, 0, 0xff, 0, // one vendor-specific interface
        7, 5, 0x81, 2, 0, 2, 0, // bulk IN, 512 bytes
        7, 5, 0x02, 2, 0, 2, 0, // bulk OUT, 512 bytes
        7, 5, 0x83, 3, 16, 0, 4, // interrupt IN, 16 bytes, every 1 ms
    ]
}

fn string_descriptor(text: &str) -> Vec<u8> {
    let mut bytes = vec![0, 3];
    for unit in text.encode_utf16() {
        bytes.extend(unit.to_le_bytes());
    }
    bytes[0] = bytes.len() as u8;
    bytes
}

/// A register file in a snapshot.
fn save_words(w: &mut Writer, words: &[u32]) {
    w.u64(words.len() as u64);
    for &word in words {
        w.u64(u64::from(word));
    }
}

/// Read what [`save_words`] wrote into `words`, which must have its length.
fn restore_words(r: &mut Reader, words: &mut [u32]) -> Result<(), DeviceError> {
    if r.u64()? != words.len() as u64 {
        return Err(invalid());
    }
    for word in words {
        *word = r.u32()?;
    }
    Ok(())
}

/// The standard requests of a function (USB 2.0 9.4), on its device state.
#[derive(Default)]
pub(crate) struct Standard {
    pub configuration: u8,
    pub remote_wakeup: bool,
    /// The halt of endpoints 1 to 3.
    pub halted: [bool; 4],
}

impl Standard {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The device state in a snapshot (RG7, card RC13).
    pub(super) fn save(&self, w: &mut Writer) {
        w.u64(u64::from(self.configuration));
        w.u64(u64::from(self.remote_wakeup));
        for halted in self.halted {
            w.u64(u64::from(halted));
        }
    }

    pub(super) fn restore(r: &mut Reader) -> Result<Self, DeviceError> {
        let configuration = u8::try_from(r.u64()?).map_err(|_| invalid())?;
        if configuration > 1 {
            return Err(invalid());
        }
        let remote_wakeup = r.bool()?;
        let mut halted = [false; 4];
        for halt in &mut halted {
            *halt = r.bool()?;
        }
        Ok(Self {
            configuration,
            remote_wakeup,
            halted,
        })
    }

    /// Answer `s` when it is a standard request; `None` for the rest.
    pub fn answer(
        &mut self,
        s: SetupPacket,
        device: &[u8],
        strings: [&str; 3],
    ) -> Option<UsbTransfer> {
        let endpoint = (s.index & 0x0f) as usize;
        let reply = match (s.request_type, s.request) {
            (0x80, 0) => vec![1 | u8::from(self.remote_wakeup) << 1, 0],
            (0x81, 0) => vec![0, 0],
            (0x82, 0) => vec![u8::from(*self.halted.get(endpoint)?), 0],
            (0x00, 1) if s.value == 1 => {
                self.remote_wakeup = false;
                vec![]
            }
            (0x00, 3) if s.value == 1 => {
                self.remote_wakeup = true;
                vec![]
            }
            (0x02, 1) if s.value == 0 => {
                *self.halted.get_mut(endpoint)? = false;
                vec![]
            }
            (0x02, 3) if s.value == 0 => {
                *self.halted.get_mut(endpoint)? = true;
                vec![]
            }
            (0x80, 6) => match ((s.value >> 8) as u8, s.value as u8) {
                (1, 0) => device.to_vec(),
                (2, 0) => configuration_descriptor(2),
                (7, 0) => configuration_descriptor(7),
                (6, 0) => {
                    let mut qualifier = vec![10, 6];
                    qualifier.extend_from_slice(&device[2..8]);
                    qualifier.extend([1, 0]);
                    qualifier
                }
                (3, 0) => vec![4, 3, 9, 4],
                (3, index @ 1..=3) => string_descriptor(strings[index as usize - 1]),
                _ => return Some(UsbTransfer::Stall),
            },
            // SET_ADDRESS: the address lives in the host controller, which
            // routes by it. Behind the DWC2 of phase raspi `usb::attached` takes
            // the request; the xHCI core sends it with Address Device (card
            // Z14).
            (0x00, 5) if s.value < 128 && s.length == 0 => vec![],
            (0x80, 8) => vec![self.configuration],
            (0x00, 9) => {
                if s.value > 1 {
                    return Some(UsbTransfer::Stall);
                }
                self.configuration = s.value as u8;
                self.halted = [false; 4];
                vec![]
            }
            (0x81, 10) => vec![0],
            (0x01, 11) if s.value == 0 => vec![],
            _ => return None,
        };
        Some(UsbTransfer::Ack(reply))
    }
}

/// The clause 22 PHY inside a function, at MDIO address 1, whose link
/// follows the switch and whose negotiation completes at once. Its
/// identifier matches no Linux PHY driver, so the guest binds the generic
/// one, which polls. `gigabit` adds the 1000BASE-T registers.
pub(crate) struct Phy {
    regs: [u16; 32],
    gigabit: bool,
}

pub(crate) const PHY_ADDRESS: u32 = 1;

impl Phy {
    pub fn new(gigabit: bool) -> Self {
        let mut phy = Self {
            regs: [0; 32],
            gigabit,
        };
        phy.reset();
        phy
    }

    /// The registers in a snapshot (RG7, card RC13).
    pub(super) fn save(&self, w: &mut Writer) {
        for value in self.regs {
            w.u64(u64::from(value));
        }
    }

    pub(super) fn restore(&mut self, r: &mut Reader) -> Result<(), DeviceError> {
        let mut regs = [0u16; 32];
        for value in &mut regs {
            *value = u16::try_from(r.u64()?).map_err(|_| invalid())?;
        }
        self.regs = regs;
        Ok(())
    }

    pub fn reset(&mut self) {
        self.regs = [0; 32];
        // Autonegotiation on, full duplex, the speed of the PHY.
        self.regs[0] = 0x1100 | if self.gigabit { 0x0040 } else { 0x2000 };
        self.regs[2] = 0x766d;
        self.regs[3] = if self.gigabit { 0x6c03 } else { 0x6c02 };
        self.regs[4] = 0x01e1;
        if self.gigabit {
            self.regs[9] = 0x0300;
        }
    }

    pub fn read(&self, register: u32, up: bool) -> u16 {
        let register = register as usize & 31;
        match register {
            // 10 and 100 full and half, autonegotiation, extended
            // capabilities; the link and the negotiation done with it.
            1 => {
                let mut status = 0x7809;
                if self.gigabit {
                    status |= 0x0100;
                }
                if up {
                    status |= 0x0024;
                }
                status
            }
            5 if up => 0x45e1,
            6 => 0x0001,
            10 if up && self.gigabit => 0x3c00,
            15 if self.gigabit => 0x3000,
            _ => self.regs[register],
        }
    }

    pub fn write(&mut self, register: u32, value: u16) {
        let register = register as usize & 31;
        match register {
            0 => {
                if value & 0x8000 != 0 {
                    self.reset();
                } else {
                    // The restart of a negotiation is done at once.
                    self.regs[0] = value & !0x0200;
                }
            }
            1 | 2 | 3 | 5 | 6 | 10 | 15 => {}
            _ => self.regs[register] = value,
        }
    }
}

/// The TCP or UDP checksum of an IPv4 or IPv6 frame, computed whole: the
/// pseudo-header and the segment with the checksum field taken as 0. A
/// frame that is neither is left as it is.
pub(crate) fn insert_l4_checksum(frame: &mut [u8]) {
    let Some((l3, protocol, l4, pseudo)) = l4_of(frame) else {
        return;
    };
    let _ = l3;
    let field = match protocol {
        6 => l4 + 16,
        17 => l4 + 6,
        _ => return,
    };
    if frame.len() < field + 2 {
        return;
    }
    frame[field..field + 2].fill(0);
    let length = (frame.len() - l4) as u32;
    let sum = ones_sum(pseudo + u32::from(protocol) + length, &frame[l4..]);
    let mut checksum = !fold(sum);
    if protocol == 17 && checksum == 0 {
        checksum = 0xffff;
    }
    frame[field..field + 2].copy_from_slice(&checksum.to_be_bytes());
}

/// The IPv4 header checksum of a frame, inserted.
pub(crate) fn insert_ipv4_checksum(frame: &mut [u8]) {
    let Some(l3) = l3_of(frame) else { return };
    if frame.get(12..14) != Some(&[0x08, 0x00][..]) && frame.get(16..18) != Some(&[0x08, 0x00][..])
    {
        return;
    }
    let header = usize::from(frame[l3] & 0x0f) * 4;
    // A header shorter than its 20 bytes has no checksum field to fill.
    if frame[l3] >> 4 != 4 || header < 20 || frame.len() < l3 + header {
        return;
    }
    frame[l3 + 10..l3 + 12].fill(0);
    let checksum = !fold(ones_sum(0, &frame[l3..l3 + header]));
    frame[l3 + 10..l3 + 12].copy_from_slice(&checksum.to_be_bytes());
}

/// Where the network header starts: after the Ethernet header and one VLAN
/// tag.
fn l3_of(frame: &[u8]) -> Option<usize> {
    match frame.get(12..14)? {
        [0x81, 0x00] => Some(18),
        _ => Some(14),
    }
    .filter(|l3| frame.len() > *l3)
}

/// The network header, the transport protocol, where its header starts,
/// and the sum of the pseudo-header's addresses.
fn l4_of(frame: &[u8]) -> Option<(usize, u8, usize, u32)> {
    let l3 = l3_of(frame)?;
    match frame[l3] >> 4 {
        4 => {
            let header = usize::from(frame[l3] & 0x0f) * 4;
            if header < 20 {
                return None;
            }
            let protocol = *frame.get(l3 + 9)?;
            Some((
                l3,
                protocol,
                l3 + header,
                ones_sum(0, frame.get(l3 + 12..l3 + 20)?),
            ))
        }
        6 => {
            let protocol = *frame.get(l3 + 6)?;
            Some((
                l3,
                protocol,
                l3 + 40,
                ones_sum(0, frame.get(l3 + 8..l3 + 40)?),
            ))
        }
        _ => None,
    }
}

/// A TCP frame cut into frames of `mss` bytes of payload each (large send
/// offload): each with its IPv4 length, identification and checksum (or
/// IPv6 payload length), its sequence number, FIN and PSH on the last
/// only, and its TCP checksum. A frame that is not TCP over IPv4 or IPv6,
/// has a TCP data offset below 5, or has no payload past `mss`, comes back
/// whole with its checksums.
pub(crate) fn segment(frame: &[u8], mss: usize) -> Vec<Vec<u8>> {
    let whole = |frame: &[u8]| {
        let mut frame = frame.to_vec();
        insert_ipv4_checksum(&mut frame);
        insert_l4_checksum(&mut frame);
        vec![frame]
    };
    let Some((l3, 6, l4, _)) = l4_of(frame) else {
        return whole(frame);
    };
    let Some(offset) = frame.get(l4 + 12) else {
        return whole(frame);
    };
    let payload = l4 + usize::from(offset >> 4) * 4;
    // A TCP header shorter than its 20 bytes is no segment to cut: the
    // frame goes whole, as it came.
    if payload < l4 + 20 || mss == 0 || frame.len() <= payload + mss {
        return whole(frame);
    }
    let v4 = frame[l3] >> 4 == 4;
    let sequence = u32::from_be_bytes(frame[l4 + 4..l4 + 8].try_into().unwrap());
    let identification = u16::from_be_bytes([frame[l3 + 4], frame[l3 + 5]]);
    let flags = frame[l4 + 13];
    let chunks: Vec<&[u8]> = frame[payload..].chunks(mss).collect();
    let last = chunks.len() - 1;
    chunks
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            let mut out = frame[..payload].to_vec();
            out.extend_from_slice(chunk);
            if v4 {
                let total = (out.len() - l3) as u16;
                out[l3 + 2..l3 + 4].copy_from_slice(&total.to_be_bytes());
                let id = identification.wrapping_add(index as u16);
                out[l3 + 4..l3 + 6].copy_from_slice(&id.to_be_bytes());
            } else {
                let length = (out.len() - l3 - 40) as u16;
                out[l3 + 4..l3 + 6].copy_from_slice(&length.to_be_bytes());
            }
            let seq = sequence.wrapping_add((index * mss) as u32);
            out[l4 + 4..l4 + 8].copy_from_slice(&seq.to_be_bytes());
            if index != last {
                out[l4 + 13] = flags & !0x09;
            }
            insert_ipv4_checksum(&mut out);
            insert_l4_checksum(&mut out);
            out
        })
        .collect()
}

/// The ones' complement sum of a received frame past its Ethernet header,
/// not complemented: what a function reports for the guest's
/// CHECKSUM_COMPLETE.
pub(crate) fn receive_sum(frame: &[u8]) -> u16 {
    fold(ones_sum(0, frame.get(14..).unwrap_or_default()))
}

#[cfg(test)]
mod tests;
