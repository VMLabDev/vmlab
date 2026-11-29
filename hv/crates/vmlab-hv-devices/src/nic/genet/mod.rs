//! The GENET v5 Ethernet controller of the BCM2711 (phase raspi, DESIGN.md
//! RD2, card RC6): the device behind `brcm,bcm2711-genet-v5` at
//! `0xfd58_0000`, with its UniMAC, its MDIO controller and one Gigabit PHY
//! at MDIO address 1. QEMU has no model of it (RM2).
//!
//! Sources read: RS5, the BSD drivers of the same block (FreeBSD and NetBSD
//! `if_genet.c` and `if_genetreg.h`) and RS7, Linux `bcmgenet` and
//! `mdio-bcm-unimac` (Q2), all *from memory*: no file was opened in this
//! card, and none was copied or translated. RS3, the device tree
//! `bcm2711-rpi-4-b.dtb` (the address, SPIs 157 and 158, the MDIO node at
//! `0xe14`, the PHY at address 1, the `dma-ranges` of `scb`, which map bus
//! addresses 1:1 onto RAM). IEEE 802.3 clause 22 for the PHY registers.
//!
//! What the model has:
//!
//! - The register blocks at their offsets: `SYS` (0x000), `EXT` (0x080), the
//!   two level-2 interrupt controllers `INTRL2_0` (0x200, SPI 157) and
//!   `INTRL2_1` (0x240, SPI 158), `RBUF` (0x300), `TBUF` (0x600), the UniMAC
//!   (0x800) with its MDIO command at 0xe14 and its match filter (`MDF`) at
//!   0xe50, the receive DMA (0x2000) and the transmit DMA (0x4000), and the
//!   filter block (0x8000 on). What no rule below names keeps what is
//!   written and reads it back.
//! - The DMA engines: each has 256 descriptors of three words (status,
//!   address low, address high) in the device at the start of its block, 17
//!   rings of registers (0 to 15 and 16, the default ring) after them, and
//!   the control and status registers after the rings. A ring is a range of
//!   descriptors from its start to its end word address, a producer and a
//!   consumer index of 16 bits, and the engine's own pointer into the range.
//!   A write of a transmit producer index sends every frame between the
//!   consumer and it, gathered from its descriptors (start of packet to end
//!   of packet). Received frames go to the default ring: ring 16, where
//!   frames land that no filter of the filter block steers, when it is
//!   enabled, else the lowest enabled ring (Linux 6.12 enables receive ring
//!   0 alone, and transmit rings 0 to 4). The filter block steers nothing
//!   here.
//! - `DMA_STATUS` says which parts of an engine are off: bit 0 the engine,
//!   bit `n + 1` ring `n`, from the enables of `DMA_CTRL`.
//! - The 64-byte status blocks: with `TBUF_CTRL` bit 0 each transmitted
//!   frame starts with one, whose checksum word asks for the insertion of a
//!   TCP or UDP checksum (a start, the place of the field, the UDP rule that
//!   a sum of 0 is sent as 0xffff). With `RBUF_CTRL` bit 0 each received
//!   frame is written after one, with its length and status, and with bit 1
//!   after two bytes more, so that the IP header is aligned. The receive
//!   checksum word is 0: the guest checks each checksum itself.
//! - The filters of the UniMAC: promiscuous, else the enabled entries of the
//!   match filter (entry `n` enabled by bit `16 - n` of `MDF_CTRL`), else,
//!   with no entry enabled, the station address, broadcast and multicast.
//! - The MDIO controller: a command with its start bit set runs at once,
//!   clears the bit and raises `MDIO_DONE`. A read of an address without a
//!   PHY sets the read-fail bit.
//! - The PHY: a clause 22 Gigabit PHY whose link follows the connection to
//!   the switch and whose negotiation completes at once, at 1000 Mb/s full
//!   duplex. Its identifier matches no PHY driver of Linux, so the guest
//!   binds its generic PHY driver: the board's BCM54213PE has vendor
//!   registers that a guest needs only for its delays and its LEDs.
//! - The station address registers start with the machine's MAC, as the
//!   board's firmware leaves them; the firmware stage (RF5) also writes
//!   `local-mac-address` into the tree.
//!
//! No wake-on-LAN, no flow control frames, no receive checksum, no ring
//! steering by the filter block, no loopback, no statistics (the counters
//! read 0). Frames go to the switch through the [`Link`] that e1000 and
//! PCnet use: the stream attachment. Every descriptor and buffer access goes
//! through [`GuestMemory`].

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use vm_memory::{Bytes, GuestAddress};

use super::{Link, LinkClient, MAX_FRAME, fold, ones_sum};
use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x1_0000;

// The system block.
const SYS_REV_CTRL: usize = 0x000;
/// GENET 5.0 (the major field says 6 for version 5), EPHY 0: what the
/// board's `bcmgenet` prints as `GENET 5.0 EPHY: 0x0000`.
const REVISION: u32 = 0x0600_0000;

// The two level-2 interrupt controllers and their registers.
const INTRL2_0: usize = 0x200;
const INTRL2_1: usize = 0x240;
const CPU_STAT: usize = 0x00;
const CPU_SET: usize = 0x04;
const CPU_CLEAR: usize = 0x08;
const CPU_MASK_STATUS: usize = 0x0c;
const CPU_MASK_SET: usize = 0x10;
const CPU_MASK_CLEAR: usize = 0x14;
/// `INTRL2_0`: the default rings and the MDIO controller.
pub const IRQ_RXDMA_DONE: u32 = 1 << 13;
pub const IRQ_TXDMA_DONE: u32 = 1 << 16;
pub const IRQ_MDIO_DONE: u32 = 1 << 23;
/// `INTRL2_1`: transmit ring `n` raises bit `n`, receive ring `n` bit
/// `16 + n`.
const IRQ1_RX_SHIFT: usize = 16;

// The receive and transmit buffers.
const RBUF_CTRL: usize = 0x300;
const RBUF_64B_EN: u32 = 1 << 0;
const RBUF_ALIGN_2B: u32 = 1 << 1;
const TBUF_CTRL: usize = 0x600;
const TBUF_64B_EN: u32 = 1 << 0;

// The UniMAC.
const UMAC_CMD: usize = 0x808;
const CMD_TX_EN: u32 = 1 << 0;
const CMD_RX_EN: u32 = 1 << 1;
const CMD_PROMISC: u32 = 1 << 4;
const CMD_CRC_FWD: u32 = 1 << 6;
const CMD_SW_RESET: u32 = 1 << 13;
const UMAC_MAC0: usize = 0x80c;
const UMAC_MAC1: usize = 0x810;
const UMAC_MAX_FRAME_LEN: usize = 0x814;
const UMAC_MDIO_CMD: usize = 0xe14;
const MDIO_START_BUSY: u32 = 1 << 29;
const MDIO_READ_FAIL: u32 = 1 << 28;
const MDIO_READ: u32 = 1 << 27;
const MDIO_WRITE: u32 = 1 << 26;
const UMAC_MDF_CTRL: usize = 0xe50;
const UMAC_MDF_ADDR: usize = 0xe54;
const MDF_ENTRIES: usize = 17;

// The DMA engines.
const RDMA: usize = 0x2000;
const TDMA: usize = 0x4000;
/// 256 descriptors of 12 bytes, then the rings.
const DESCRIPTORS: usize = 256;
const DESCRIPTOR_WORDS: u32 = 3;
const RINGS: usize = DESCRIPTORS * 12;
const RING_SIZE: usize = 0x40;
const DEFAULT_RING: usize = 16;
/// The control registers after the 17 rings.
const DMA_REGS: usize = RINGS + RING_SIZE * (DEFAULT_RING + 1);
const DMA_CTRL: usize = DMA_REGS + 0x04;
const DMA_STATUS: usize = DMA_REGS + 0x08;
const DMA_EN: u32 = 1 << 0;
const DMA_DISABLED: u32 = 1 << 0;
/// The engine's bit and the bits of the 17 rings in `DMA_STATUS`.
const DMA_STATUS_ALL: u32 = (1 << (DEFAULT_RING + 2)) - 1;
// Ring registers. The receive ring's engine pointer is its write pointer
// (0x00), the transmit ring's its read pointer (0x00); the producer and the
// consumer sit in the other order on the two engines.
const RING_ENGINE_PTR: usize = 0x00;
const RDMA_PROD_INDEX: usize = 0x08;
const RDMA_CONS_INDEX: usize = 0x0c;
const TDMA_CONS_INDEX: usize = 0x08;
const TDMA_PROD_INDEX: usize = 0x0c;
const RING_BUF_SIZE: usize = 0x10;
const RING_START_ADDR: usize = 0x14;
const RING_END_ADDR: usize = 0x1c;
const INDEX_MASK: u32 = 0xffff;

// The status word of a descriptor and of a status block.
const DESC_LENGTH_SHIFT: u32 = 16;
const DESC_LENGTH_MASK: u32 = 0x0fff;
const DESC_EOP: u32 = 1 << 14;
const DESC_SOP: u32 = 1 << 13;
const DESC_RX_BROADCAST: u32 = 1 << 6;
const DESC_RX_MULTICAST: u32 = 1 << 5;
const DESC_TX_DO_CSUM: u32 = 1 << 4;

// The status blocks.
const STATUS_BLOCK: usize = 64;
const TSB_CSUM_INFO: usize = 48;
const TX_CSUM_LV: u32 = 1 << 31;
const TX_CSUM_PROTO_UDP: u32 = 1 << 15;
const TX_CSUM_MASK: u32 = 0x7fff;
const TX_CSUM_START_SHIFT: u32 = 16;

/// The MDIO address of the PHY: `ethernet-phy@1` of the Pi 4B's and the
/// Pi 400's trees. The CM4's tree has `ethernet-phy@0` (card RC7).
pub const PHY_ADDRESS: u32 = 1;
/// The PHY's identifier (registers 2 and 3): no Linux PHY driver claims it.
const PHY_ID: [u16; 2] = [0x766d, 0x6c01];

/// A frame gathered from transmit descriptors cannot grow past this.
const MAX_TX_FRAME: usize = MAX_FRAME + STATUS_BLOCK;

/// The clause 22 registers of the PHY.
#[derive(Clone, Serialize, Deserialize)]
struct Phy {
    regs: Vec<u16>,
}

const BMCR: usize = 0;
const BMSR: usize = 1;
const ANLPAR: usize = 5;
const ANER: usize = 6;
const GBSR: usize = 10;
const BMCR_RESET: u16 = 1 << 15;
const BMCR_POWER_DOWN: u16 = 1 << 11;
const BMCR_ISOLATE: u16 = 1 << 10;
const BMCR_RESTART_AN: u16 = 1 << 9;
/// 10 and 100 Mb/s in both duplexes, extended status, preamble
/// suppression, negotiation, extended registers.
const BMSR_FIXED: u16 = 0x7949;
const BMSR_LINK: u16 = 1 << 2;
const BMSR_AN_COMPLETE: u16 = 1 << 5;
/// The partner: 10 and 100 Mb/s in both duplexes, acknowledged.
const ANLPAR_PARTNER: u16 = 0x41e1;
/// The partner: 1000 Mb/s in both duplexes; both receivers good.
const GBSR_PARTNER: u16 = 0x3c00;

impl Phy {
    fn new() -> Self {
        let mut regs = vec![0u16; 32];
        // Negotiation on, full duplex, 1000 Mb/s.
        regs[BMCR] = 0x1140;
        regs[2] = PHY_ID[0];
        regs[3] = PHY_ID[1];
        // We advertise 10 and 100 Mb/s in both duplexes, and 1000 full and
        // half; we can do 1000BASE-T in both duplexes.
        regs[4] = 0x01e1;
        regs[9] = 0x0300;
        regs[15] = 0x3000;
        Self { regs }
    }

    fn link(&self, carrier: bool) -> bool {
        carrier && self.regs[BMCR] & (BMCR_POWER_DOWN | BMCR_ISOLATE) == 0
    }

    fn read(&self, reg: usize, carrier: bool) -> u16 {
        let up = self.link(carrier);
        match reg {
            BMSR if up => BMSR_FIXED | BMSR_LINK | BMSR_AN_COMPLETE,
            BMSR => BMSR_FIXED,
            ANLPAR if up => ANLPAR_PARTNER,
            ANER if up => 0x0001,
            GBSR if up => GBSR_PARTNER,
            ANLPAR | ANER | GBSR => 0,
            2 | 3 | 15 => self.regs[reg],
            _ => self.regs[reg & 31],
        }
    }

    fn write(&mut self, reg: usize, value: u16) {
        match reg {
            BMCR if value & BMCR_RESET != 0 => *self = Self::new(),
            // A restarted negotiation completes at once.
            BMCR => self.regs[BMCR] = value & !BMCR_RESTART_AN,
            BMSR | 2 | 3 | ANLPAR | ANER | GBSR | 15 => {}
            _ => self.regs[reg & 31] = value,
        }
    }
}

/// A frame being gathered from the descriptors of one transmit ring.
#[derive(Clone, Default, Serialize, Deserialize)]
struct TxFrame {
    data: Vec<u8>,
    csum: bool,
    open: bool,
}

pub struct Genet {
    id: String,
    memory: GuestMemory,
    /// `INTRL2_0` and `INTRL2_1`.
    irq: [Arc<dyn IrqLine>; 2],
    link: Link,
    mac: [u8; 6],
    regs: Vec<u32>,
    phy: Phy,
    /// The MDIO address the PHY answers at.
    phy_address: u32,
    frames: Vec<TxFrame>,
    carrier: bool,
    quiesced: bool,
    /// What happened to the last received frame: a change is logged.
    outcome: &'static str,
}

impl Genet {
    pub fn new(
        id: impl Into<String>,
        mac: [u8; 6],
        memory: GuestMemory,
        irq: [Arc<dyn IrqLine>; 2],
    ) -> std::io::Result<Self> {
        let mut device = Self {
            id: id.into(),
            memory,
            irq,
            link: Link::new()?,
            mac,
            regs: vec![0; (SIZE / 4) as usize],
            phy: Phy::new(),
            phy_address: PHY_ADDRESS,
            frames: vec![TxFrame::default(); DEFAULT_RING + 1],
            carrier: false,
            quiesced: false,
            outcome: "",
        };
        device.reset_registers();
        Ok(device)
    }

    /// Put the PHY at MDIO address `address`, where the board's tree has
    /// it: 0 on the CM4 (card RC7). A board property, kept across a reset.
    pub fn set_phy_address(&mut self, address: u32) {
        self.phy_address = address & 0x1f;
    }

    /// Connect to the switch at `socket` and start passing frames.
    pub fn start(device: &Arc<parking_lot::Mutex<Self>>, socket: std::path::PathBuf) {
        let mut link = std::mem::replace(
            &mut device.lock().link,
            Link::new().expect("socketpair for the GENET link"),
        );
        link.start(device, socket);
        device.lock().link = link;
    }

    /// The link this model sends through (tests read frames off it).
    pub fn link(&self) -> &Link {
        &self.link
    }

    fn reg(&self, offset: usize) -> u32 {
        self.regs[offset / 4]
    }

    fn set(&mut self, offset: usize, value: u32) {
        self.regs[offset / 4] = value;
    }

    fn reset_registers(&mut self) {
        self.regs.fill(0);
        self.set(INTRL2_0 + CPU_MASK_STATUS, u32::MAX);
        self.set(INTRL2_1 + CPU_MASK_STATUS, u32::MAX);
        let mac = self.mac;
        self.set(
            UMAC_MAC0,
            u32::from_be_bytes([mac[0], mac[1], mac[2], mac[3]]),
        );
        self.set(UMAC_MAC1, u32::from(u16::from_be_bytes([mac[4], mac[5]])));
        self.set(UMAC_MAX_FRAME_LEN, 1518);
        self.phy = Phy::new();
        self.frames = vec![TxFrame::default(); DEFAULT_RING + 1];
        self.drive_lines();
    }

    /// The station address that the UniMAC holds.
    fn station(&self) -> [u8; 6] {
        let high = self.reg(UMAC_MAC0).to_be_bytes();
        let low = (self.reg(UMAC_MAC1) as u16).to_be_bytes();
        [high[0], high[1], high[2], high[3], low[0], low[1]]
    }

    // ---- interrupts -----------------------------------------------------------

    fn raise(&mut self, controller: usize, bits: u32) {
        let stat = self.reg(controller + CPU_STAT) | bits;
        self.set(controller + CPU_STAT, stat);
        self.drive_lines();
    }

    fn drive_lines(&self) {
        for (index, controller) in [INTRL2_0, INTRL2_1].into_iter().enumerate() {
            let pending =
                self.reg(controller + CPU_STAT) & !self.reg(controller + CPU_MASK_STATUS) != 0;
            self.irq[index].set_level(pending);
        }
    }

    fn ring_done(&mut self, rx: bool, ring: usize) {
        match (rx, ring) {
            (true, DEFAULT_RING) => self.raise(INTRL2_0, IRQ_RXDMA_DONE),
            (false, DEFAULT_RING) => self.raise(INTRL2_0, IRQ_TXDMA_DONE),
            (true, ring) => self.raise(INTRL2_1, 1 << (IRQ1_RX_SHIFT + ring)),
            (false, ring) => self.raise(INTRL2_1, 1 << ring),
        }
    }

    // ---- registers ------------------------------------------------------------

    fn read_register(&self, offset: usize) -> u32 {
        match offset {
            SYS_REV_CTRL => REVISION,
            o if Self::intrl2(o).is_some() => {
                let (controller, register) = Self::intrl2(o).unwrap();
                match register {
                    CPU_STAT | CPU_MASK_STATUS => self.reg(controller + register),
                    _ => 0,
                }
            }
            o if o == RDMA + DMA_STATUS || o == TDMA + DMA_STATUS => {
                // Bit 0: the engine is off; bit `n + 1`: ring `n` is off
                // (Linux waits for both before it sets the rings up).
                let ctrl = self.reg(o - DMA_STATUS + DMA_CTRL);
                if ctrl & DMA_EN == 0 {
                    DMA_STATUS_ALL
                } else {
                    !ctrl & DMA_STATUS_ALL & !DMA_DISABLED
                }
            }
            o => self.reg(o),
        }
    }

    /// The level-2 interrupt controller and the register that `offset` names.
    fn intrl2(offset: usize) -> Option<(usize, usize)> {
        [INTRL2_0, INTRL2_1]
            .into_iter()
            .find(|base| (*base..base + 0x18).contains(&offset))
            .map(|base| (base, offset - base))
    }

    fn write_register(&mut self, offset: usize, value: u32) {
        if let Some((controller, register)) = Self::intrl2(offset) {
            let stat = self.reg(controller + CPU_STAT);
            let mask = self.reg(controller + CPU_MASK_STATUS);
            match register {
                CPU_SET => self.set(controller + CPU_STAT, stat | value),
                CPU_CLEAR => self.set(controller + CPU_STAT, stat & !value),
                CPU_MASK_SET => self.set(controller + CPU_MASK_STATUS, mask | value),
                CPU_MASK_CLEAR => self.set(controller + CPU_MASK_STATUS, mask & !value),
                _ => {}
            }
            self.drive_lines();
            return;
        }
        match offset {
            SYS_REV_CTRL => {}
            o if o == RDMA + DMA_STATUS || o == TDMA + DMA_STATUS => {}
            UMAC_MDIO_CMD => self.mdio(value),
            o => self.set(o, value),
        }
        let tx_ring = |o: usize| {
            (TDMA + RINGS..TDMA + DMA_REGS).contains(&o)
                && (o - TDMA - RINGS) % RING_SIZE == TDMA_PROD_INDEX
        };
        let rx_ring = |o: usize| {
            (RDMA + RINGS..RDMA + DMA_REGS).contains(&o)
                && (o - RDMA - RINGS) % RING_SIZE == RDMA_CONS_INDEX
        };
        if offset == UMAC_CMD || offset == TDMA + DMA_CTRL || tx_ring(offset) {
            self.transmit();
        }
        if offset == UMAC_CMD || offset == RDMA + DMA_CTRL || rx_ring(offset) {
            // Receive buffers may have come free: offer held frames again.
            self.link.kick();
        }
    }

    fn mdio(&mut self, value: u32) {
        let mut command = value;
        if value & MDIO_START_BUSY != 0 {
            let address = (value >> 21) & 0x1f;
            let reg = ((value >> 16) & 0x1f) as usize;
            if value & MDIO_READ != 0 {
                command &= !(0xffff | MDIO_READ_FAIL);
                if address == self.phy_address {
                    command |= u32::from(self.phy.read(reg, self.carrier));
                } else {
                    command |= MDIO_READ_FAIL | 0xffff;
                }
            } else if value & MDIO_WRITE != 0 && address == self.phy_address {
                self.phy.write(reg, value as u16);
            }
            command &= !MDIO_START_BUSY;
            self.set(UMAC_MDIO_CMD, command);
            self.raise(INTRL2_0, IRQ_MDIO_DONE);
            return;
        }
        self.set(UMAC_MDIO_CMD, command);
    }

    // ---- rings ----------------------------------------------------------------

    fn ring_base(engine: usize, ring: usize) -> usize {
        engine + RINGS + RING_SIZE * ring
    }

    /// The byte offset of the descriptor at the engine pointer of a ring,
    /// if the pointer names one.
    fn descriptor(&self, engine: usize, ring: usize) -> Option<usize> {
        let words = self.reg(Self::ring_base(engine, ring) + RING_ENGINE_PTR) as usize;
        let offset = words.checked_mul(4)?;
        (offset % 12 == 0 && offset + 12 <= RINGS).then_some(engine + offset)
    }

    /// Move the engine pointer of a ring to the next descriptor, back to the
    /// start of the ring past its end.
    fn advance(&mut self, engine: usize, ring: usize) {
        let base = Self::ring_base(engine, ring);
        let start = self.reg(base + RING_START_ADDR);
        let end = self.reg(base + RING_END_ADDR);
        let next = self
            .reg(base + RING_ENGINE_PTR)
            .wrapping_add(DESCRIPTOR_WORDS);
        let next = if next > end || next < start {
            start
        } else {
            next
        };
        self.set(base + RING_ENGINE_PTR, next);
    }

    fn transmit(&mut self) {
        let ctrl = self.reg(TDMA + DMA_CTRL);
        if ctrl & DMA_EN == 0 {
            return;
        }
        for ring in 0..=DEFAULT_RING {
            if ctrl & (1 << (ring + 1)) != 0 {
                self.transmit_ring(ring);
            }
        }
    }

    fn transmit_ring(&mut self, ring: usize) {
        let base = Self::ring_base(TDMA, ring);
        let mut done = false;
        loop {
            let producer = self.reg(base + TDMA_PROD_INDEX) & INDEX_MASK;
            let consumer = self.reg(base + TDMA_CONS_INDEX) & INDEX_MASK;
            if producer == consumer {
                break;
            }
            let Some(at) = self.descriptor(TDMA, ring) else {
                log::warn!(
                    "{}: transmit ring {ring} points outside its descriptors",
                    self.id
                );
                break;
            };
            let status = self.reg(at);
            let address = u64::from(self.reg(at + 4)) | (u64::from(self.reg(at + 8)) << 32);
            let length = ((status >> DESC_LENGTH_SHIFT) & DESC_LENGTH_MASK) as usize;
            let frame = &mut self.frames[ring];
            if status & DESC_SOP != 0 {
                frame.data.clear();
                frame.csum = false;
                frame.open = true;
            }
            if frame.open {
                frame.csum |= status & DESC_TX_DO_CSUM != 0;
                let start = frame.data.len();
                let length = length.min(MAX_TX_FRAME.saturating_sub(start));
                frame.data.resize(start + length, 0);
                if self
                    .memory
                    .read_slice(&mut frame.data[start..], GuestAddress(address))
                    .is_err()
                {
                    frame.data.truncate(start);
                }
            }
            if status & DESC_EOP != 0 && frame.open {
                frame.open = false;
                let data = std::mem::take(&mut frame.data);
                let csum = frame.csum;
                self.send(data, csum);
            }
            self.advance(TDMA, ring);
            self.set(
                base + TDMA_CONS_INDEX,
                consumer.wrapping_add(1) & INDEX_MASK,
            );
            done = true;
        }
        if done {
            self.ring_done(false, ring);
        }
    }

    /// One gathered frame to the wire: its status block taken off, its
    /// checksum inserted. Dropped while the MAC does not transmit.
    fn send(&mut self, mut data: Vec<u8>, csum: bool) {
        if self.reg(TBUF_CTRL) & TBUF_64B_EN != 0 {
            if data.len() < STATUS_BLOCK {
                return;
            }
            let info =
                u32::from_le_bytes(data[TSB_CSUM_INFO..TSB_CSUM_INFO + 4].try_into().unwrap());
            data.drain(..STATUS_BLOCK);
            if csum && info & TX_CSUM_LV != 0 {
                insert_checksum(&mut data, info);
            }
        }
        let cmd = self.reg(UMAC_CMD);
        if cmd & CMD_TX_EN == 0 || cmd & CMD_SW_RESET != 0 {
            return;
        }
        if data.len() < 14 || data.len() > MAX_FRAME {
            return;
        }
        self.link.send(data);
    }

    /// Whether the UniMAC takes a frame for `destination`.
    fn accepts(&self, destination: &[u8]) -> bool {
        if self.reg(UMAC_CMD) & CMD_PROMISC != 0 {
            return true;
        }
        let enabled = self.reg(UMAC_MDF_CTRL);
        if enabled == 0 {
            return destination[0] & 1 != 0 || destination == self.station();
        }
        (0..MDF_ENTRIES).any(|entry| {
            if enabled & (1 << (MDF_ENTRIES - 1 - entry)) == 0 {
                return false;
            }
            let high = (self.reg(UMAC_MDF_ADDR + 8 * entry) as u16).to_be_bytes();
            let low = self.reg(UMAC_MDF_ADDR + 8 * entry + 4).to_be_bytes();
            destination == [high[0], high[1], low[0], low[1], low[2], low[3]]
        })
    }

    /// Drop a received frame, naming why when the reason changes.
    fn drop_frame(&mut self, reason: &'static str) -> bool {
        self.note(reason);
        true
    }

    /// Log what happens to received frames when it changes.
    fn note(&mut self, outcome: &'static str) {
        if self.outcome != outcome {
            self.outcome = outcome;
            log::info!("{}: received frames: {outcome}", self.id);
        }
    }

    /// The ring that takes received frames: 16 when it is enabled, else the
    /// lowest enabled ring; none while the engine is off.
    fn receive_ring(&self) -> Option<usize> {
        let ctrl = self.reg(RDMA + DMA_CTRL);
        if ctrl & DMA_EN == 0 {
            return None;
        }
        let enabled = |ring: usize| ctrl & (1 << (ring + 1)) != 0;
        if enabled(DEFAULT_RING) {
            return Some(DEFAULT_RING);
        }
        (0..DEFAULT_RING).find(|ring| enabled(*ring))
    }

    /// Put one frame from the switch into the default receive ring.
    /// `false` keeps it for later: the ring has no free buffer.
    fn receive_frame(&mut self, input: &[u8]) -> bool {
        if self.quiesced {
            return false;
        }
        let cmd = self.reg(UMAC_CMD);
        if cmd & CMD_RX_EN == 0 || cmd & CMD_SW_RESET != 0 {
            return self.drop_frame("dropped: the receiver is off or in reset");
        }
        let Some(ring) = self.receive_ring() else {
            return self.drop_frame("dropped: the receive engine or every ring is off");
        };
        if input.len() < 14 {
            return self.drop_frame("dropped: shorter than an Ethernet header");
        }
        if !self.accepts(&input[..6]) {
            return self.drop_frame("dropped: no filter takes its destination");
        }
        let base = Self::ring_base(RDMA, ring);
        let size = self.reg(base + RING_BUF_SIZE);
        let (descriptors, buffer) = (size >> 16, (size & 0xffff) as usize);
        let producer = self.reg(base + RDMA_PROD_INDEX);
        let consumer = self.reg(base + RDMA_CONS_INDEX) & INDEX_MASK;
        if (producer.wrapping_sub(consumer) & INDEX_MASK) >= descriptors {
            self.note("held: the receive ring has no free buffer");
            return false;
        }
        let Some(at) = self.descriptor(RDMA, ring) else {
            log::warn!(
                "{}: the receive ring points outside its descriptors",
                self.id
            );
            return true;
        };
        let rbuf = self.reg(RBUF_CTRL);
        let mut data = Vec::with_capacity(input.len() + STATUS_BLOCK + 6);
        if rbuf & RBUF_64B_EN != 0 {
            data.resize(STATUS_BLOCK, 0);
        }
        if rbuf & RBUF_ALIGN_2B != 0 {
            data.extend_from_slice(&[0, 0]);
        }
        let header = data.len();
        data.extend_from_slice(input);
        // The shortest frame on the wire.
        data.resize(data.len().max(header + 60), 0);
        if cmd & CMD_CRC_FWD != 0 {
            let fcs = super::fcs(&data[header..]);
            data.extend_from_slice(&fcs);
        }
        if data.len() > buffer || data.len() > DESC_LENGTH_MASK as usize {
            // Too long for one buffer: dropped and counted as a discard.
            let discards = (producer >> 16).wrapping_add(1) & INDEX_MASK;
            self.set(
                base + RDMA_PROD_INDEX,
                (discards << 16) | (producer & INDEX_MASK),
            );
            return self.drop_frame("dropped: longer than a receive buffer");
        }
        let mut status = ((data.len() as u32) << DESC_LENGTH_SHIFT) | DESC_SOP | DESC_EOP;
        if input[..6] == [0xff; 6] {
            status |= DESC_RX_BROADCAST;
        } else if input[0] & 1 != 0 {
            status |= DESC_RX_MULTICAST;
        }
        if rbuf & RBUF_64B_EN != 0 {
            data[..4].copy_from_slice(&status.to_le_bytes());
        }
        let address = u64::from(self.reg(at + 4)) | (u64::from(self.reg(at + 8)) << 32);
        if self
            .memory
            .write_slice(&data, GuestAddress(address))
            .is_err()
        {
            log::warn!(
                "{}: receive buffer {address:#x} is outside guest RAM",
                self.id
            );
            return true;
        }
        self.set(at, status);
        self.advance(RDMA, ring);
        self.set(
            base + RDMA_PROD_INDEX,
            (producer & !INDEX_MASK) | (producer.wrapping_add(1) & INDEX_MASK),
        );
        self.ring_done(true, ring);
        self.note("put into the receive ring");
        true
    }
}

/// Insert the checksum that a transmit status block asks for: the
/// ones-complement sum from its start to the end of the frame, over the
/// partial sum that the field holds, into the field.
fn insert_checksum(data: &mut [u8], info: u32) {
    let start = ((info >> TX_CSUM_START_SHIFT) & TX_CSUM_MASK) as usize;
    let field = (info & TX_CSUM_MASK) as usize;
    if start >= data.len() || field + 2 > data.len() {
        return;
    }
    let mut sum = !fold(ones_sum(0, &data[start..]));
    if sum == 0 && info & TX_CSUM_PROTO_UDP != 0 {
        sum = 0xffff;
    }
    data[field..field + 2].copy_from_slice(&sum.to_be_bytes());
}

impl BusDevice for Genet {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let offset = offset as usize;
        if offset >= SIZE as usize || data.is_empty() || data.len() > 4 {
            data.fill(0);
            return;
        }
        let word = self.read_register(offset & !3).to_le_bytes();
        let shift = offset & 3;
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = word.get(shift + index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let offset = offset as usize;
        if offset >= SIZE as usize || data.is_empty() || data.len() > 4 {
            return;
        }
        let aligned = offset & !3;
        let shift = offset & 3;
        let mut word = if data.len() == 4 && shift == 0 {
            [0; 4]
        } else {
            self.reg(aligned).to_le_bytes()
        };
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = word.get_mut(shift + index) {
                *slot = *byte;
            }
        }
        self.write_register(aligned, u32::from_le_bytes(word));
    }
}

impl LinkClient for Genet {
    fn link_changed(&mut self, up: bool) {
        // The guest's PHY driver polls the link: no interrupt.
        self.carrier = up;
    }

    fn receive(&mut self, frame: &[u8]) -> bool {
        self.receive_frame(frame)
    }

    fn poll_timers(&mut self, _now: Instant) -> Option<Instant> {
        None
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    /// Non-zero registers: (word index, value).
    regs: Vec<(u32, u32)>,
    phy: Phy,
    frames: Vec<TxFrame>,
}

impl Snapshot for Genet {
    fn quiesce(&mut self) {
        self.quiesced = true;
    }

    fn resume_snapshot(&mut self) {
        self.quiesced = false;
        self.link.kick();
    }

    fn state_id(&self) -> String {
        self.id.clone()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        serde_json::to_vec(&Saved {
            version: 1,
            regs: self
                .regs
                .iter()
                .enumerate()
                .filter(|(_, value)| **value != 0)
                .map(|(index, value)| (index as u32, *value))
                .collect(),
            phy: self.phy.clone(),
            frames: self.frames.clone(),
        })
        .map_err(|e| DeviceError::State(e.to_string()))
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved =
            serde_json::from_slice(state).map_err(|e| DeviceError::State(e.to_string()))?;
        if saved.version != 1
            || saved.phy.regs.len() != 32
            || saved.frames.len() != DEFAULT_RING + 1
            || saved.frames.iter().any(|f| f.data.len() > MAX_TX_FRAME)
        {
            return Err(DeviceError::State("invalid GENET state".into()));
        }
        let mut regs = vec![0; self.regs.len()];
        for (index, value) in saved.regs {
            *regs
                .get_mut(index as usize)
                .ok_or_else(|| DeviceError::State("GENET register out of range".into()))? = value;
        }
        self.regs = regs;
        self.phy = saved.phy;
        self.frames = saved.frames;
        self.drive_lines();
        self.link.kick();
        Ok(())
    }
}

impl Resettable for Genet {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.reset_registers();
        Ok(())
    }
}
