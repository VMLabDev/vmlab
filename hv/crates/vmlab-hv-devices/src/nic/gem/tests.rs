//! The GEM model driven the way Linux's `macb` drives the GEM of RP1 (RS4,
//! RS7): the identity and the MDIO port at probe, the rings with 64-bit
//! addresses and extended descriptors of an open interface, the filters,
//! the interrupts, a ring with no free buffer, and a reset.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::*;

const MAC: [u8; 6] = [0x2c, 0xcf, 0x67, 0x76, 0x6d, 0x01];
/// RAM as RP1 reaches it on a Pi 5: at PCI 0x10_0000_0000.
const RAM: u64 = 0x10_0000_0000;
const RX_RING: u64 = RAM + 0x1000;
const TX_RING: u64 = RAM + 0x3000;
const RX_BUFFERS: u64 = RAM + 0x1_0000;
const TX_BUFFERS: u64 = RAM + 0x8_0000;
/// 64-bit addresses and extended descriptors in both directions: six words.
const DESC: u64 = 24;
const RX_COUNT: u64 = 8;
/// 1536 bytes, 24 units of 64.
const RX_BUF_LEN: u64 = 1536;

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Nic {
    dev: Gem,
    mem: GuestMemory,
    line: Arc<Line>,
}

fn frame(destination: [u8; 6], length: usize) -> Vec<u8> {
    let mut data = destination.to_vec();
    data.extend_from_slice(&[0x52, 0x54, 0, 0x12, 0x34, 0x56, 0x08, 0x00]);
    data.extend((data.len()..length).map(|i| i as u8));
    data
}

impl Nic {
    fn new() -> Self {
        let mem =
            GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20), (GuestAddress(RAM), 1 << 20)])
                .unwrap();
        let line = Arc::new(Line::default());
        let dev = Gem::new("gem", MAC, mem.clone(), line.clone()).unwrap();
        Self { dev, mem, line }
    }

    fn read(&mut self, offset: usize) -> u32 {
        let mut data = [0; 4];
        self.dev.read(offset as u64, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(&mut self, offset: usize, value: u32) {
        self.dev.write(offset as u64, &value.to_le_bytes());
    }

    fn word(&self, address: u64) -> u32 {
        self.mem.read_obj::<u32>(GuestAddress(address)).unwrap()
    }

    fn put(&self, address: u64, value: u32) {
        self.mem.write_obj(value, GuestAddress(address)).unwrap();
    }

    fn mdio(&mut self, read: bool, address: u32, reg: u32, value: u16) -> u32 {
        let op = if read { MAN_READ } else { MAN_WRITE };
        self.write(
            MAN,
            MAN_C22 << MAN_SOF_SHIFT
                | op << MAN_RW_SHIFT
                | address << MAN_PHYA_SHIFT
                | reg << MAN_REGA_SHIFT
                | 2 << 16
                | u32::from(value),
        );
        assert_ne!(self.read(NSR) & NSR_IDLE, 0, "the PHY logic is idle");
        self.read(MAN)
    }

    /// What `macb_open` sets up: the configuration of `macb_init_hw`, the
    /// DMA with 64-bit addresses and extended descriptors, the receive
    /// ring with its buffers, the transmit ring with every descriptor used,
    /// both queue bases, the interrupts, and both engines.
    fn open(&mut self) {
        self.dev.link_changed(true);
        self.write(NCFGR, 2 << NCFGR_RBOF_SHIFT | NCFGR_DRFCS | 1 << 3);
        self.write(
            DMACFG,
            ((RX_BUF_LEN / 64) as u32) << DMACFG_RXBS_SHIFT
                | DMACFG_ADDR64
                | DMACFG_RXEXT
                | DMACFG_TXEXT,
        );
        for index in 0..RX_COUNT {
            let at = RX_RING + index * DESC;
            let buffer = RX_BUFFERS + index * RX_BUF_LEN;
            let wrap = if index == RX_COUNT - 1 { RX_WRAP } else { 0 };
            self.put(at, buffer as u32 | wrap);
            self.put(at + 4, 0);
            self.put(at + 8, (buffer >> 32) as u32);
        }
        for index in 0..4 {
            let at = TX_RING + index * DESC;
            let wrap = if index == 3 { TX_WRAP } else { 0 };
            self.put(at, 0);
            self.put(at + 4, TX_USED | wrap);
            self.put(at + 8, 0);
        }
        self.write(RBQP, RX_RING as u32);
        self.write(RBQPH, (RX_RING >> 32) as u32);
        self.write(TBQP, TX_RING as u32);
        self.write(TBQPH, (TX_RING >> 32) as u32);
        self.write(
            IER,
            INT_RCOMP | INT_TCOMP | INT_TXUBR | INT_HRESP | 1 << 10 | 0x70,
        );
        self.write(NCR, NCR_RE | NCR_TE | 1 << 4);
    }

    /// Queue one frame from `parts` at transmit descriptor `first`, the
    /// first descriptor written last as the driver does, and start.
    fn send(&mut self, first: u64, parts: &[&[u8]], nocrc: bool) {
        let buffer = TX_BUFFERS + first * 0x1000;
        for (index, part) in parts.iter().enumerate().rev() {
            let at = TX_RING + ((first + index as u64) % 4) * DESC;
            let place = buffer + index as u64 * 0x800;
            self.mem.write_slice(part, GuestAddress(place)).unwrap();
            let wrap = self.word(at + 4) & TX_WRAP;
            let last = if index + 1 == parts.len() { TX_LAST } else { 0 };
            let crc = if index == 0 && nocrc { TX_NOCRC } else { 0 };
            self.put(at, place as u32);
            self.put(at + 8, (place >> 32) as u32);
            self.put(at + 4, part.len() as u32 | last | wrap | crc);
        }
        // The descriptor after the frame stops the engine.
        let after = TX_RING + ((first + parts.len() as u64) % 4) * DESC;
        self.put(after + 4, self.word(after + 4) | TX_USED);
        {
            let value = self.read(NCR) | NCR_TSTART;
            self.write(NCR, value);
        }
    }
}

#[test]
fn the_identity_is_a_gem_with_64_bit_dma_ptp_and_an_isr_cleared_on_read() {
    let mut nic = Nic::new();
    assert_eq!(nic.read(MID), MODULE_ID);
    assert!(nic.read(MID) >> 16 >= 2, "macb_is_gem");
    let dcfg1 = nic.read(DCFG1);
    assert_eq!(dcfg1 & 1, 1, "no PCS");
    assert_eq!(dcfg1 >> 23 & 1, 1, "the ISR is cleared on read");
    assert_eq!(dcfg1 >> 25 & 7, 2, "a 64-bit data bus");
    assert_eq!(
        nic.read(DCFG2) & (3 << 20),
        0,
        "no packet buffer: FIFO mode"
    );
    assert_eq!(nic.read(DCFG5) >> 8 & 1, 1, "the time stamp unit");
    let dcfg6 = nic.read(DCFG6);
    assert_eq!(dcfg6 >> 23 & 1, 1, "64-bit DMA addresses");
    assert_eq!(dcfg6 & 0xfe, 0, "one queue");
    assert_eq!(dcfg6 >> 27 & 1, 0, "no large send offload");
    // `hw_is_native_io`: the loopback bit reads back.
    nic.write(NCR, 1 << 1);
    assert_eq!(nic.read(NCR), 1 << 1);
    nic.write(NCR, 0);
    // The first specific address holds the board's MAC.
    assert_eq!(nic.read(SA1B), u32::from_le_bytes([0x2c, 0xcf, 0x67, 0x76]));
    assert_eq!(nic.read(SA1B + 4), 0x016d);
    // Interrupts: masked at reset, unmasked by IER, the line follows, and
    // a read of ISR clears it.
    assert_eq!(nic.read(IMR), INT_ALL);
    nic.mdio(true, PHY_ADDRESS, 2, 0);
    assert!(!nic.line.0.load(Ordering::SeqCst), "MFD is masked");
    nic.write(IER, INT_MFD);
    assert!(nic.line.0.load(Ordering::SeqCst));
    assert_eq!(nic.read(ISR) & INT_MFD, INT_MFD);
    assert!(!nic.line.0.load(Ordering::SeqCst));
    assert_eq!(nic.read(ISR), 0, "cleared by the read");
    nic.write(IDR, INT_MFD);
    assert_eq!(nic.read(IMR), INT_ALL);
    // The statistics read 0.
    assert_eq!(nic.read(0x108), 0);
}

#[test]
fn the_phy_answers_at_address_1_and_its_link_follows_the_switch() {
    let mut nic = Nic::new();
    let id = nic.mdio(true, PHY_ADDRESS, 2, 0) & 0xffff;
    assert_eq!(id, u32::from(crate::nic::phy::PHY_ID[0]));
    assert_eq!(
        nic.mdio(true, PHY_ADDRESS, 3, 0) & 0xffff,
        u32::from(crate::nic::phy::PHY_ID[1])
    );
    assert_eq!(nic.mdio(true, 0, 2, 0) & 0xffff, 0xffff, "no PHY at 0");
    assert_eq!(nic.mdio(true, PHY_ADDRESS, 1, 0) & 4, 0, "no link yet");
    nic.dev.link_changed(true);
    assert_eq!(
        nic.mdio(true, PHY_ADDRESS, 1, 0) & 0x24,
        0x24,
        "link, AN done"
    );
    // A write reaches the PHY: power down takes the link away.
    nic.mdio(false, PHY_ADDRESS, 0, 0x1940);
    assert_eq!(nic.mdio(true, PHY_ADDRESS, 1, 0) & 4, 0);
    // A clause 45 frame reads all ones.
    nic.write(
        MAN,
        MAN_READ << MAN_RW_SHIFT | PHY_ADDRESS << MAN_PHYA_SHIFT,
    );
    assert_eq!(nic.read(MAN) & 0xffff, 0xffff);
}

#[test]
fn a_frame_in_two_buffers_is_sent_and_its_first_descriptor_marked_used() {
    let mut nic = Nic::new();
    nic.open();
    let data = frame([0x52, 0x54, 0, 0, 0, 1], 200);
    nic.send(0, &[&data[..64], &data[64..]], false);
    assert_eq!(nic.dev.link().take_sent(), vec![data.clone()]);
    assert_ne!(nic.word(TX_RING + 4) & TX_USED, 0, "the first is used");
    assert_eq!(nic.word(TX_RING + DESC + 4) & TX_USED, 0, "the second not");
    let status = nic.read(ISR);
    assert_eq!(status & (INT_TCOMP | INT_TXUBR), INT_TCOMP | INT_TXUBR);
    assert_ne!(nic.read(TSR) & TSR_TXCOMPL, 0);
    // The engine stopped at the used descriptor after the frame, which
    // `TBQP` reads back (the driver's `macb_tx_restart`).
    assert_eq!(
        u64::from(nic.read(TBQP)),
        (TX_RING + 2 * DESC) & 0xffff_ffff
    );
    // The next frame starts there, wraps at the descriptor with WRAP, and
    // one whose first descriptor says NOCRC loses its FCS.
    let second = frame([0x52, 0x54, 0, 0, 0, 2], 100);
    let mut with_fcs = second.clone();
    with_fcs.extend_from_slice(&crate::nic::fcs(&second));
    nic.send(2, &[&with_fcs[..50], &with_fcs[50..]], true);
    assert_eq!(nic.dev.link().take_sent(), vec![second]);
    assert_eq!(u64::from(nic.read(TBQP)), TX_RING & 0xffff_ffff);
    // A transmitter turned off goes back to its base.
    nic.write(NCR, NCR_RE);
    assert_eq!(u64::from(nic.read(TBQP)), TX_RING & 0xffff_ffff);
}

#[test]
fn a_received_frame_lands_after_the_offset_with_its_length_and_raises_rcomp() {
    let mut nic = Nic::new();
    nic.open();
    let data = frame(MAC, 300);
    assert!(nic.dev.receive(&data));
    let word0 = nic.word(RX_RING);
    assert_ne!(word0 & RX_USED, 0);
    let ctrl = nic.word(RX_RING + 4);
    assert_eq!(ctrl & (RX_SOF | RX_EOF), RX_SOF | RX_EOF);
    assert_eq!(ctrl & RX_LENGTH_MASK, 300, "FCS removed (DRFCS)");
    let mut got = vec![0; 300];
    nic.mem
        .read_slice(&mut got, GuestAddress(RX_BUFFERS + 2))
        .unwrap();
    assert_eq!(got, data);
    assert!(nic.line.0.load(Ordering::SeqCst));
    assert_eq!(nic.read(ISR) & INT_RCOMP, INT_RCOMP);
    assert_ne!(nic.read(RSR) & RSR_REC, 0);
    assert_eq!(u64::from(nic.read(RBQP)), (RX_RING + DESC) & 0xffff_ffff);
    // A broadcast is taken and says so; a short frame is padded to 60.
    assert!(nic.dev.receive(&frame([0xff; 6], 42)));
    let ctrl = nic.word(RX_RING + DESC + 4);
    assert_ne!(ctrl & RX_BROADCAST, 0);
    assert_eq!(ctrl & RX_LENGTH_MASK, 60);
    // Another station's unicast is not, nor a multicast whose hash bit is
    // clear; with the bit set (the driver's `hash_get_index`) it is.
    assert!(nic.dev.receive(&frame([0x52, 0x54, 0, 0, 0, 9], 64)));
    let multicast = [0x01, 0x00, 0x5e, 0x00, 0x00, 0xfb];
    assert!(nic.dev.receive(&frame(multicast, 64)));
    assert_eq!(nic.word(RX_RING + 2 * DESC) & RX_USED, 0, "both dropped");
    let bit = |n: usize| (multicast[n / 8] >> (n % 8)) & 1;
    let index = (0..6).fold(0, |index, j| {
        index | (usize::from((0..8).fold(0, |p, i| p ^ bit(i * 6 + j))) << j)
    });
    let (register, shift) = if index < 32 {
        (HRB, index)
    } else {
        (HRT, index - 32)
    };
    nic.write(register, 1 << shift);
    {
        let value = nic.read(NCFGR) | NCFGR_MTI;
        nic.write(NCFGR, value);
    }
    assert!(nic.dev.receive(&frame(multicast, 64)));
    assert_ne!(nic.word(RX_RING + 2 * DESC + 4) & RX_MHASH, 0);
    // Copy all frames takes the other station's unicast too.
    {
        let value = nic.read(NCFGR) | NCFGR_CAF;
        nic.write(NCFGR, value);
    }
    assert!(nic.dev.receive(&frame([0x52, 0x54, 0, 0, 0, 9], 64)));
    assert_ne!(nic.word(RX_RING + 3 * DESC) & RX_USED, 0);
}

#[test]
fn a_frame_longer_than_a_buffer_spreads_over_descriptors_with_its_fcs() {
    let mut nic = Nic::new();
    nic.open();
    // Buffers of 128 bytes, the FCS kept.
    let dmacfg = nic.read(DMACFG) & !(0xff << DMACFG_RXBS_SHIFT);
    nic.write(DMACFG, dmacfg | 2 << DMACFG_RXBS_SHIFT);
    {
        let value = nic.read(NCFGR) & !NCFGR_DRFCS;
        nic.write(NCFGR, value);
    }
    let data = frame(MAC, 300);
    assert!(nic.dev.receive(&data));
    let mut expected = data.clone();
    expected.extend_from_slice(&crate::nic::fcs(&data));
    // 2 + 304 bytes: three buffers of 128.
    let mut got = Vec::new();
    for index in 0..3u64 {
        let at = RX_RING + index * DESC;
        assert_ne!(nic.word(at) & RX_USED, 0, "descriptor {index}");
        let ctrl = nic.word(at + 4);
        assert_eq!(ctrl & RX_SOF != 0, index == 0);
        assert_eq!(ctrl & RX_EOF != 0, index == 2);
        let skip = if index == 0 { 2 } else { 0 };
        let mut part = vec![0; 128 - skip];
        nic.mem
            .read_slice(
                &mut part,
                GuestAddress(RX_BUFFERS + index * RX_BUF_LEN + skip as u64),
            )
            .unwrap();
        got.extend_from_slice(&part);
    }
    assert_eq!(nic.word(RX_RING + 2 * DESC + 4) & RX_LENGTH_MASK, 304);
    assert_eq!(&got[..304], &expected[..]);
    assert_eq!(nic.word(RX_RING + 3 * DESC) & RX_USED, 0);
}

#[test]
fn with_no_free_buffer_a_frame_waits_and_rxubr_is_raised_once() {
    let mut nic = Nic::new();
    nic.open();
    nic.write(IER, INT_RXUBR);
    for index in 0..RX_COUNT {
        let at = RX_RING + index * DESC;
        nic.put(at, nic.word(at) | RX_USED);
    }
    let data = frame(MAC, 100);
    assert!(!nic.dev.receive(&data), "held");
    assert_eq!(nic.read(ISR) & INT_RXUBR, INT_RXUBR);
    assert_ne!(nic.read(RSR) & RSR_BNA, 0);
    let now = Instant::now();
    assert_eq!(
        nic.dev.poll_timers(now),
        Some(now + RX_RETRY),
        "looks again"
    );
    assert!(!nic.dev.receive(&data), "still held");
    assert_eq!(nic.read(ISR) & INT_RXUBR, 0, "raised once per stall");
    // The driver returns the buffer by clearing its used bit in memory.
    nic.put(RX_RING, nic.word(RX_RING) & !RX_USED);
    assert!(nic.dev.receive(&data));
    assert_eq!(nic.word(RX_RING + 4) & RX_LENGTH_MASK, 100);
    assert_eq!(nic.dev.poll_timers(now), None);
    // A receiver turned off drops what comes and goes back to its base.
    nic.write(NCR, NCR_TE);
    assert!(nic.dev.receive(&data));
    assert_eq!(u64::from(nic.read(RBQP)), RX_RING & 0xffff_ffff);
}

#[test]
fn a_descriptor_outside_memory_raises_hresp() {
    let mut nic = Nic::new();
    nic.open();
    nic.write(IER, INT_HRESP);
    nic.write(RBQPH, 0x20);
    assert!(nic.dev.receive(&frame(MAC, 64)));
    assert_eq!(nic.read(ISR) & INT_HRESP, INT_HRESP);
}

#[test]
fn a_reset_puts_back_the_mac_the_mask_and_the_bases() {
    let mut nic = Nic::new();
    nic.open();
    nic.write(SA1B, 0x1234_5678);
    nic.dev.reset().unwrap();
    assert_eq!(nic.read(NCR), 0);
    assert_eq!(nic.read(IMR), INT_ALL);
    assert_eq!(nic.read(RBQP), 0);
    assert_eq!(nic.read(SA1B), u32::from_le_bytes([0x2c, 0xcf, 0x67, 0x76]));
    assert!(!nic.line.0.load(Ordering::SeqCst));
}

/// The CM5's tree has its PHY at MDIO address 0 (card RC17).
#[test]
fn the_phy_can_answer_at_address_0() {
    let mut nic = Nic::new();
    nic.dev.set_phy_address(0);
    assert_eq!(
        nic.mdio(true, 0, 2, 0) & 0xffff,
        u32::from(crate::nic::phy::PHY_ID[0])
    );
    assert_eq!(nic.mdio(true, PHY_ADDRESS, 2, 0) & 0xffff, 0xffff);
}

/// RG7 (card RC17): an open interface comes back in a new GEM with its
/// registers, its PHY and the engines' descriptors, and receives into the
/// next buffer; quiesced, it takes no frame.
#[test]
fn an_open_gem_comes_back_from_a_snapshot() {
    use crate::Snapshot;
    let mut nic = Nic::new();
    nic.open();
    nic.mdio(false, PHY_ADDRESS, 4, 0x01e1);
    assert!(nic.dev.receive(&frame(MAC, 100)));
    let rbqp = nic.read(RBQP);
    nic.dev.quiesce();
    assert!(!nic.dev.receive(&frame(MAC, 100)), "quiesced: held");
    let saved = nic.dev.save_state().unwrap();
    nic.dev.resume_snapshot();

    let mut back = Nic::new();
    back.dev.link_changed(true);
    // The guest's RAM comes back with the machine's: the rings are copied.
    let mut ram = vec![0u8; 1 << 20];
    nic.mem.read_slice(&mut ram, GuestAddress(RAM)).unwrap();
    back.mem.write_slice(&ram, GuestAddress(RAM)).unwrap();
    back.dev.restore_state(&saved).unwrap();
    assert_eq!(back.read(RBQP), rbqp);
    assert_eq!(back.read(NCR) & (NCR_RE | NCR_TE), NCR_RE | NCR_TE);
    assert_eq!(back.read(DMACFG) & DMACFG_ADDR64, DMACFG_ADDR64);
    assert_eq!(back.mdio(true, PHY_ADDRESS, 4, 0) & 0xffff, 0x01e1);
    assert!(back.dev.receive(&frame(MAC, 100)));
    assert_eq!(back.read(RBQP), rbqp + DESC as u32);
    // Another device's section is refused.
    assert!(back.dev.restore_state(b"RPIGEN01{}").is_err());
}

/// Card RC17: `macb` writes the queue bases and their upper halves before
/// `DMACFG` with `ADDR64`, and on a Pi 500 with 8 GiB its rings are above
/// 4 GiB of RAM: the current descriptors take the upper halves from the
/// write of `DMACFG`, and a frame is sent from the ring where the driver
/// put it.
#[test]
fn the_rings_take_their_upper_halves_when_addr64_comes_after_the_bases() {
    let mut nic = Nic::new();
    nic.dev.link_changed(true);
    for index in 0..4 {
        let at = TX_RING + index * DESC;
        nic.put(at, 0);
        nic.put(at + 4, TX_USED | if index == 3 { TX_WRAP } else { 0 });
        nic.put(at + 8, 0);
    }
    nic.write(TBQPH, (TX_RING >> 32) as u32);
    nic.write(TBQP, TX_RING as u32);
    nic.write(RBQPH, (RX_RING >> 32) as u32);
    nic.write(RBQP, RX_RING as u32);
    nic.write(
        DMACFG,
        ((RX_BUF_LEN / 64) as u32) << DMACFG_RXBS_SHIFT
            | DMACFG_ADDR64
            | DMACFG_RXEXT
            | DMACFG_TXEXT,
    );
    nic.write(NCR, NCR_RE | NCR_TE);
    let data = frame([0xff; 6], 60);
    nic.send(0, &[&data], false);
    assert_eq!(nic.dev.link().take_sent(), vec![data]);
    assert_ne!(nic.read(ISR) & INT_TCOMP, 0);
    assert_ne!(
        nic.word(TX_RING + 4) & TX_USED,
        0,
        "the first descriptor is used"
    );
}
