//! The Cadence GEM of RP1, the wired NIC of the Raspberry Pi 5 (phase raspi,
//! DESIGN.md RD4, card RC16): the device behind `raspberrypi,rp1-gem` and
//! `cdns,macb` at offset `0x100000` of RP1's peripherals, with its MDIO
//! port and one Gigabit PHY at MDIO address 1. QEMU has a model of the GEM
//! of the Zynq; no line of it was read or copied.
//!
//! Sources read: RS4, the GEM chapter and register appendix of the
//! Zynq-7000 technical reference manual (the register map, the buffer
//! descriptors, the DMA, the filters and the PHY maintenance register),
//! *from memory*; RS7 under Q2, Linux's `drivers/net/ethernet/cadence/
//! macb_main.c` and `macb.h` of the `rpi-6.12.y` branch, read for the
//! fields and the design-configuration registers that the driver reads
//! (`DCFG1` to `DCFG12`, `MID`), the order in which it programs the
//! device, and what it waits on; nothing was copied or translated. RS3,
//! the tree `bcm2712-rpi-5-b.dtb` of Raspberry Pi OS 2026-10-06 (the
//! `reg` of `ethernet@100000`, its interrupt 6, `phy-mode = "rgmii-id"`
//! and `ethernet-phy@1`). IEEE 802.3 clause 22 for the PHY (`nic/phy.rs`).
//!
//! What the model has:
//!
//! - The identity the driver checks: `MID` reads a GEM of revision
//!   `0x00070109`, and the design-configuration registers say what this
//!   GEM is: no PCS, the interrupt status cleared on read, a 64-bit data
//!   bus, 64-bit DMA addresses, the time stamp unit (the driver of RP1
//!   expects PTP), one queue, no large send offload and no packet buffer
//!   (FIFO mode: the guest computes every checksum, and asks for none).
//! - The network control register: receive and transmit enable, `TSTART`
//!   (each write sends what the transmit ring holds), the halt and the
//!   statistics clear, which act at once and clear themselves. The local
//!   loopback bit is kept, and the driver reads it back to learn that the
//!   registers are in its own byte order; it loops nothing back.
//! - The DMA: a receive and a transmit ring of buffer descriptors in guest
//!   memory, from the base registers (`RBQP`, `TBQP`, and their high words
//!   at `0x4d4` and `0x4c8` with 64-bit addressing). A descriptor is two
//!   words (address, control), two more with `ADDR64` (the high word of the
//!   address and a reserved word), and two more with the extended mode of
//!   its direction (`RXEXT`, `TXEXT`: the time stamp, which this model
//!   never writes, as it never sets the bits that say a stamp is valid).
//!   The base registers read back the engine's current descriptor, which
//!   the driver reads to restart a stopped transmitter. A receiver or
//!   transmitter that is turned off goes back to its base.
//! - Transmit: from the current descriptor, every buffer whose used bit is
//!   clear, a frame ending at the buffer with `LAST`. The used bit of a
//!   frame's first descriptor is set when it is sent, and `TCOMP` raised.
//!   The used bit that stops the engine raises `TXUBR`. A frame whose first
//!   descriptor has `NOCRC` carries its own FCS, which goes.
//! - Receive: the filters (copy all frames; else broadcast unless `NBC`,
//!   the four specific addresses, and the 64-bit hash of multicast and,
//!   with `UNI`, unicast destinations); the receive buffer offset of
//!   `NCFGR`; the FCS appended unless `DRFCS`; a frame spread over as many
//!   buffers as its length needs (the buffer size of `DMACFG`), with `SOF`,
//!   `EOF`, the length and the address-match bits; `RCOMP`. With no free
//!   buffer the frame waits (the link holds it) and `RXUBR` and `BNA` are
//!   raised once: a real GEM drops it. The GEM has no doorbell for a
//!   returned buffer, so the model looks again each millisecond while it
//!   holds a frame.
//! - The interrupts: status, enable, disable and mask, one line to RP1
//!   that is high while an unmasked status bit is set.
//! - The PHY maintenance register: a clause 22 read or write runs at once
//!   and raises `MFD`; the PHY answers at address 1, every other address
//!   reads all ones, as a clause 45 frame does.
//!
//! The other registers keep what is written: the specific addresses, the
//! hash, the user I/O, the jumbo length, the AXI settings and the time
//! stamp unit, whose clock does not run. The statistics registers read 0.
//! No pause frames, no checksum offload, no priority queues, no wake-on-LAN.
//! Frames go to the switch through the [`Link`] that the other NICs use,
//! and every descriptor and buffer access goes through the guest memory as
//! RP1 reaches it.

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{Duration, Instant};

use vm_memory::{Bytes, GuestAddress};

use super::phy::Phy;
use super::{Link, LinkClient, MAX_FRAME};
use serde::{Deserialize, Serialize};

use crate::{BusDevice, DeviceError, GuestMemory, IrqLine, Resettable, Snapshot};

/// The size of the register block in the device tree.
pub const SIZE: u64 = 0x4000;

const NCR: usize = 0x000;
const NCFGR: usize = 0x004;
const NSR: usize = 0x008;
const DMACFG: usize = 0x010;
const TSR: usize = 0x014;
const RBQP: usize = 0x018;
const TBQP: usize = 0x01c;
const RSR: usize = 0x020;
const ISR: usize = 0x024;
const IER: usize = 0x028;
const IDR: usize = 0x02c;
const IMR: usize = 0x030;
const MAN: usize = 0x034;
const HRB: usize = 0x080;
const HRT: usize = 0x084;
const SA1B: usize = 0x088;
const MID: usize = 0x0fc;
/// The statistics counters, which read 0.
const STATS: std::ops::Range<usize> = 0x100..0x1b4;
const DCFG1: usize = 0x280;
const DCFG2: usize = 0x284;
const DCFG5: usize = 0x290;
const DCFG6: usize = 0x294;
const TBQPH: usize = 0x4c8;
const RBQPH: usize = 0x4d4;

// The network control register.
const NCR_RE: u32 = 1 << 2;
const NCR_TE: u32 = 1 << 3;
const NCR_CLRSTAT: u32 = 1 << 5;
const NCR_TSTART: u32 = 1 << 9;
const NCR_THALT: u32 = 1 << 10;

// The network configuration register.
const NCFGR_CAF: u32 = 1 << 4;
const NCFGR_NBC: u32 = 1 << 5;
const NCFGR_MTI: u32 = 1 << 6;
const NCFGR_UNI: u32 = 1 << 7;
const NCFGR_RBOF_SHIFT: u32 = 14;
const NCFGR_DRFCS: u32 = 1 << 17;

/// The network status register: the PHY management logic is idle, which
/// it always is, as an operation runs at once.
const NSR_IDLE: u32 = 1 << 2;

// The DMA configuration register.
const DMACFG_RXBS_SHIFT: u32 = 16;
const DMACFG_RXEXT: u32 = 1 << 28;
const DMACFG_TXEXT: u32 = 1 << 29;
const DMACFG_ADDR64: u32 = 1 << 30;

// The transmit and receive status registers.
const TSR_UBR: u32 = 1 << 0;
const TSR_TXCOMPL: u32 = 1 << 5;
const TSR_HRESP: u32 = 1 << 8;
const RSR_BNA: u32 = 1 << 0;
const RSR_REC: u32 = 1 << 1;
const RSR_HNO: u32 = 1 << 3;

// The interrupts.
pub const INT_MFD: u32 = 1 << 0;
pub const INT_RCOMP: u32 = 1 << 1;
pub const INT_RXUBR: u32 = 1 << 2;
pub const INT_TXUBR: u32 = 1 << 3;
pub const INT_TCOMP: u32 = 1 << 7;
pub const INT_HRESP: u32 = 1 << 11;
/// The interrupt bits that exist: a write elsewhere is ignored.
const INT_ALL: u32 = 0x07ff_ffff;

// The PHY maintenance register.
const MAN_SOF_SHIFT: u32 = 30;
const MAN_RW_SHIFT: u32 = 28;
const MAN_PHYA_SHIFT: u32 = 23;
const MAN_REGA_SHIFT: u32 = 18;
const MAN_C22: u32 = 1;
const MAN_READ: u32 = 2;
const MAN_WRITE: u32 = 1;

/// `MID`: a GEM (module ID 7), revision `0x0109`, what the driver prints
/// as `Cadence GEM rev 0x00070109` on a Pi 5 (*from memory*).
pub const MODULE_ID: u32 = 0x0007_0109;
/// `DCFG1`: no PCS (bit 0), the interrupt status cleared on read (bit 23)
/// and a data bus of 64 bits (2 in bits 25 to 27).
const DCFG1_VALUE: u32 = 1 | 1 << 23 | 2 << 25;
/// `DCFG2`: no receive and no transmit packet buffer (bits 20 and 21).
const DCFG2_VALUE: u32 = 0;
/// `DCFG5`: the time stamp unit (bit 8).
const DCFG5_VALUE: u32 = 1 << 8;
/// `DCFG6`: 64-bit DMA addresses (bit 23); no queue past 0 (bits 1 to 7),
/// no large send offload (bit 27), no cut-through (bit 25).
const DCFG6_VALUE: u32 = 1 << 23;

// The words of a buffer descriptor.
const RX_USED: u32 = 1 << 0;
const RX_WRAP: u32 = 1 << 1;
const RX_ADDR_MASK: u32 = !3;
const RX_SOF: u32 = 1 << 14;
const RX_EOF: u32 = 1 << 15;
const RX_LENGTH_MASK: u32 = 0x3fff;
const RX_UHASH: u32 = 1 << 29;
const RX_MHASH: u32 = 1 << 30;
const RX_BROADCAST: u32 = 1 << 31;
const TX_LENGTH_MASK: u32 = 0x3fff;
const TX_LAST: u32 = 1 << 15;
const TX_NOCRC: u32 = 1 << 16;
const TX_WRAP: u32 = 1 << 30;
const TX_USED: u32 = 1 << 31;

/// The MDIO address of the PHY: `ethernet-phy@1` of the Pi 5's tree.
pub const PHY_ADDRESS: u32 = 1;

/// How often a held frame looks for a buffer again.
const RX_RETRY: Duration = Duration::from_millis(1);
/// At most this many descriptors are walked for one transmit: a ring with
/// no used bit anywhere would otherwise never end.
const TX_WALK: usize = 4096;

pub struct Gem {
    id: String,
    memory: GuestMemory,
    irq: Arc<dyn IrqLine>,
    link: Link,
    mac: [u8; 6],
    regs: Vec<u32>,
    phy: Phy,
    /// The MDIO address of the PHY: 1 on the Pi 5 and the Pi 500, 0 on the
    /// CM5 (`ethernet-phy@0` of its tree, card RC17).
    phy_address: u32,
    /// A snapshot is being taken: no frame is written to guest memory.
    quiesced: bool,
    /// The engines' current descriptors.
    rx_ptr: u64,
    tx_ptr: u64,
    /// A received frame waits for a buffer: `RXUBR` was raised for it and
    /// the link offers it again after [`RX_RETRY`].
    starved: bool,
    carrier: bool,
    /// What happened to the last received frame: a change is logged.
    outcome: &'static str,
}

impl Gem {
    /// The GEM with `mac` in its first specific address, as the board's
    /// firmware leaves it, whose DMA reaches `memory` and whose interrupt
    /// is `irq`.
    pub fn new(
        id: impl Into<String>,
        mac: [u8; 6],
        memory: GuestMemory,
        irq: Arc<dyn IrqLine>,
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
            quiesced: false,
            rx_ptr: 0,
            tx_ptr: 0,
            starved: false,
            carrier: false,
            outcome: "",
        };
        device.reset_registers();
        Ok(device)
    }

    /// Put the PHY at MDIO address `address` (card RC17: the CM5's).
    pub fn set_phy_address(&mut self, address: u32) {
        self.phy_address = address & 0x1f;
    }

    /// Connect to the switch at `socket` and start passing frames.
    pub fn start(device: &Arc<parking_lot::Mutex<Self>>, socket: std::path::PathBuf) {
        let mut link = std::mem::replace(
            &mut device.lock().link,
            Link::new().expect("socketpair for the GEM link"),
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
        self.set(IMR, INT_ALL);
        let mac = self.mac;
        self.set(SA1B, u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
        self.set(SA1B + 4, u32::from(u16::from_le_bytes([mac[4], mac[5]])));
        self.phy = Phy::new();
        self.rx_ptr = 0;
        self.tx_ptr = 0;
        self.starved = false;
        self.drive_line();
    }

    // ---- interrupts -----------------------------------------------------------

    fn raise(&mut self, bits: u32) {
        self.set(ISR, self.reg(ISR) | bits);
        self.drive_line();
    }

    fn drive_line(&self) {
        self.irq
            .set_level(self.reg(ISR) & !self.reg(IMR) & INT_ALL != 0);
    }

    // ---- registers ------------------------------------------------------------

    fn read_register(&mut self, offset: usize) -> u32 {
        match offset {
            NSR => NSR_IDLE,
            RBQP => self.rx_ptr as u32,
            TBQP => self.tx_ptr as u32,
            ISR => {
                // Cleared on read (`DCFG1.IRQCOR`).
                let status = self.reg(ISR);
                self.set(ISR, 0);
                self.drive_line();
                status
            }
            IER | IDR => 0,
            MID => MODULE_ID,
            DCFG1 => DCFG1_VALUE,
            DCFG2 => DCFG2_VALUE,
            DCFG5 => DCFG5_VALUE,
            DCFG6 => DCFG6_VALUE,
            o if STATS.contains(&o) => 0,
            // The other design-configuration registers: nothing to say.
            0x288 | 0x28c | 0x298..=0x2ac => 0,
            o => self.reg(o),
        }
    }

    fn write_register(&mut self, offset: usize, value: u32) {
        match offset {
            NCR => self.control(value),
            NSR | MID | IMR | DCFG1 | DCFG2 | DCFG5 | DCFG6 | 0x288 | 0x28c | 0x298..=0x2ac => {}
            o if STATS.contains(&o) => {}
            TSR | RSR => self.set(offset, self.reg(offset) & !value),
            ISR => {
                self.set(ISR, self.reg(ISR) & !value);
                self.drive_line();
            }
            IER => {
                self.set(IMR, self.reg(IMR) & !value & INT_ALL);
                self.drive_line();
            }
            IDR => {
                self.set(IMR, (self.reg(IMR) | value) & INT_ALL);
                self.drive_line();
            }
            RBQP => {
                self.set(RBQP, value);
                self.rx_ptr = self.rx_base();
                self.kick_receive();
            }
            RBQPH => {
                self.set(RBQPH, value);
                self.rx_ptr = self.rx_base();
            }
            TBQP => {
                self.set(TBQP, value);
                self.tx_ptr = self.tx_base();
            }
            TBQPH => {
                self.set(TBQPH, value);
                self.tx_ptr = self.tx_base();
            }
            DMACFG => {
                self.set(DMACFG, value);
                // `macb` writes the queue bases and their upper halves
                // before it sets `ADDR64`: the upper halves apply to the
                // current descriptors from the write that sets it (card
                // RC17, a Pi 500 whose rings are above 4 GiB).
                self.rx_ptr = self.with_upper(self.rx_ptr, RBQPH);
                self.tx_ptr = self.with_upper(self.tx_ptr, TBQPH);
            }
            MAN => self.mdio(value),
            o => self.set(o, value),
        }
    }

    /// A write of the network control register.
    fn control(&mut self, value: u32) {
        let old = self.reg(NCR);
        let kept = value & !(NCR_TSTART | NCR_THALT | NCR_CLRSTAT);
        self.set(NCR, kept);
        if old & NCR_RE != 0 && kept & NCR_RE == 0 {
            self.rx_ptr = self.rx_base();
        }
        if old & NCR_TE != 0 && kept & NCR_TE == 0 {
            self.tx_ptr = self.tx_base();
        }
        if kept & NCR_RE != 0 && old & NCR_RE == 0 {
            self.kick_receive();
        }
        if value & NCR_TSTART != 0 && kept & NCR_TE != 0 {
            self.transmit();
        }
    }

    fn mdio(&mut self, value: u32) {
        let mut result = value;
        let address = (value >> MAN_PHYA_SHIFT) & 0x1f;
        let reg = ((value >> MAN_REGA_SHIFT) & 0x1f) as usize;
        let operation = (value >> MAN_RW_SHIFT) & 3;
        let clause22 = value >> MAN_SOF_SHIFT == MAN_C22;
        if operation == MAN_READ {
            let data = if clause22 && address == self.phy_address {
                self.phy.read(reg, self.carrier)
            } else {
                0xffff
            };
            result = (value & !0xffff) | u32::from(data);
        } else if operation == MAN_WRITE && clause22 && address == self.phy_address {
            self.phy.write(reg, value as u16);
        }
        self.set(MAN, result);
        self.raise(INT_MFD);
    }

    // ---- the DMA --------------------------------------------------------------

    fn addr64(&self) -> bool {
        self.reg(DMACFG) & DMACFG_ADDR64 != 0
    }

    /// `pointer` with the upper half of `upper` (RBQPH or TBQPH) under
    /// 64-bit addressing, and with none without it: the GEM's rings do not
    /// cross a 4 GiB boundary.
    fn with_upper(&self, pointer: u64, upper: usize) -> u64 {
        let high = if self.addr64() { self.reg(upper) } else { 0 };
        u64::from(high) << 32 | (pointer & 0xffff_ffff)
    }

    fn rx_base(&self) -> u64 {
        let high = if self.addr64() { self.reg(RBQPH) } else { 0 };
        u64::from(high) << 32 | u64::from(self.reg(RBQP) & !3)
    }

    fn tx_base(&self) -> u64 {
        let high = if self.addr64() { self.reg(TBQPH) } else { 0 };
        u64::from(high) << 32 | u64::from(self.reg(TBQP) & !3)
    }

    /// The size of one descriptor of the receive (`rx`) or transmit ring.
    fn descriptor_size(&self, rx: bool) -> u64 {
        let dmacfg = self.reg(DMACFG);
        let extended = if rx { DMACFG_RXEXT } else { DMACFG_TXEXT };
        8 + if dmacfg & DMACFG_ADDR64 != 0 { 8 } else { 0 }
            + if dmacfg & extended != 0 { 8 } else { 0 }
    }

    fn read_u32(&self, address: u64) -> Result<u32, DeviceError> {
        self.memory
            .read_obj::<u32>(GuestAddress(address))
            .map(u32::from_le)
            .map_err(|e| DeviceError::Memory(e.to_string()))
    }

    fn write_u32(&self, address: u64, value: u32) -> Result<(), DeviceError> {
        self.memory
            .write_obj(value.to_le(), GuestAddress(address))
            .map_err(|e| DeviceError::Memory(e.to_string()))
    }

    /// The buffer address of the descriptor at `at`, from its first word
    /// with the flags of its ring masked off, and its third word with
    /// 64-bit addressing.
    fn buffer(&self, at: u64, word0: u32, mask: u32) -> Result<u64, DeviceError> {
        let high = if self.addr64() {
            self.read_u32(at + 8)?
        } else {
            0
        };
        Ok(u64::from(high) << 32 | u64::from(word0 & mask))
    }

    /// Send every frame from the current transmit descriptor to the first
    /// whose used bit is set.
    fn transmit(&mut self) {
        let size = self.descriptor_size(false);
        let mut frame = Vec::new();
        let mut first = None;
        let mut nocrc = false;
        let mut sent = false;
        for _ in 0..TX_WALK {
            let at = self.tx_ptr;
            let step = (|| -> Result<Option<(u32, u64)>, DeviceError> {
                let word0 = self.read_u32(at)?;
                let ctrl = self.read_u32(at + 4)?;
                if ctrl & TX_USED != 0 {
                    return Ok(None);
                }
                let address = self.buffer(at, word0, u32::MAX)?;
                let length = (ctrl & TX_LENGTH_MASK) as usize;
                if frame.len() + length <= MAX_FRAME {
                    let start = frame.len();
                    frame.resize(start + length, 0);
                    self.memory
                        .read_slice(&mut frame[start..], GuestAddress(address))
                        .map_err(|e| DeviceError::Memory(e.to_string()))?;
                }
                Ok(Some((ctrl, at)))
            })();
            match step {
                Ok(None) => {
                    // The used bit that stops the engine.
                    self.set(TSR, self.reg(TSR) | TSR_UBR);
                    self.raise(INT_TXUBR);
                    break;
                }
                Ok(Some((ctrl, at))) => {
                    if first.is_none() {
                        first = Some((at, ctrl));
                        nocrc = ctrl & TX_NOCRC != 0;
                    }
                    self.tx_ptr = if ctrl & TX_WRAP != 0 {
                        self.tx_base()
                    } else {
                        at + size
                    };
                    if ctrl & TX_LAST != 0 {
                        let mut data = std::mem::take(&mut frame);
                        if nocrc {
                            data.truncate(data.len().saturating_sub(4));
                        }
                        let (head, head_ctrl) = first.take().expect("a frame has a first");
                        if let Err(error) = self.write_u32(head + 4, head_ctrl | TX_USED) {
                            self.dma_failed(false, &error);
                            return;
                        }
                        if data.len() >= 14 {
                            self.link.send(data);
                        }
                        sent = true;
                        self.set(TSR, self.reg(TSR) | TSR_TXCOMPL);
                    }
                }
                Err(error) => {
                    self.dma_failed(false, &error);
                    return;
                }
            }
        }
        if sent {
            self.raise(INT_TCOMP);
        }
    }

    fn dma_failed(&mut self, rx: bool, error: &DeviceError) {
        log::warn!(
            "{}: a {} DMA access failed: {error}",
            self.id,
            if rx { "receive" } else { "transmit" }
        );
        if rx {
            self.set(RSR, self.reg(RSR) | RSR_HNO);
        } else {
            self.set(TSR, self.reg(TSR) | TSR_HRESP);
        }
        self.raise(INT_HRESP);
    }

    /// Whether the filters take a frame for `destination`, and the bits of
    /// its last descriptor that say why.
    fn accepts(&self, destination: &[u8]) -> Option<u32> {
        let config = self.reg(NCFGR);
        let broadcast = destination == [0xff; 6];
        let mut status = 0;
        if broadcast {
            status |= RX_BROADCAST;
        }
        let hashed = self.hash_match(destination);
        if destination[0] & 1 != 0 && !broadcast && hashed && config & NCFGR_MTI != 0 {
            status |= RX_MHASH;
        }
        if destination[0] & 1 == 0 && hashed && config & NCFGR_UNI != 0 {
            status |= RX_UHASH;
        }
        if config & NCFGR_CAF != 0 {
            return Some(status);
        }
        if broadcast {
            return (config & NCFGR_NBC == 0).then_some(status);
        }
        if status & (RX_MHASH | RX_UHASH) != 0 || self.specific_match(destination) {
            return Some(status);
        }
        None
    }

    /// One of the four specific addresses, those whose top half or bottom
    /// half is not 0.
    fn specific_match(&self, destination: &[u8]) -> bool {
        (0..4).any(|n| {
            let bottom = self.reg(SA1B + 8 * n);
            let top = self.reg(SA1B + 8 * n + 4) & 0xffff;
            if bottom == 0 && top == 0 {
                return false;
            }
            let b = bottom.to_le_bytes();
            let t = top.to_le_bytes();
            destination == [b[0], b[1], b[2], b[3], t[0], t[1]]
        })
    }

    /// The hash of a destination: bit `j` of the index is the exclusive or
    /// of bits `j`, `j + 6`, ... `j + 42` of the address, bit 0 being the
    /// first bit on the wire; the index selects a bit of `HRB` (0 to 31) or
    /// `HRT` (32 to 63).
    fn hash_match(&self, destination: &[u8]) -> bool {
        let bit = |n: usize| (destination[n / 8] >> (n % 8)) & 1;
        let index = (0..6).fold(0usize, |index, j| {
            let parity = (0..8).fold(0, |p, i| p ^ bit(i * 6 + j));
            index | (usize::from(parity) << j)
        });
        let hash = u64::from(self.reg(HRT)) << 32 | u64::from(self.reg(HRB));
        hash >> index & 1 != 0
    }

    fn drop_frame(&mut self, reason: &'static str) -> bool {
        self.note(reason);
        true
    }

    fn note(&mut self, outcome: &'static str) {
        if self.outcome != outcome {
            log::debug!("{}: received frame {outcome}", self.id);
            self.outcome = outcome;
        }
    }

    /// The receiver came on or got buffers: offer the held frames again.
    fn kick_receive(&mut self) {
        self.starved = false;
        self.link.kick();
    }

    /// Put one frame from the switch into the receive ring. `false` keeps
    /// it for later: the ring has no free buffer for it.
    fn receive_frame(&mut self, input: &[u8]) -> bool {
        if self.quiesced {
            return false;
        }
        if self.reg(NCR) & NCR_RE == 0 {
            return self.drop_frame("dropped: the receiver is off");
        }
        if input.len() < 14 {
            return self.drop_frame("dropped: shorter than an Ethernet header");
        }
        let Some(status) = self.accepts(&input[..6]) else {
            return self.drop_frame("dropped: no filter takes its destination");
        };
        let buffer = ((self.reg(DMACFG) >> DMACFG_RXBS_SHIFT) & 0xff) as usize * 64;
        let config = self.reg(NCFGR);
        let offset = ((config >> NCFGR_RBOF_SHIFT) & 3) as usize;
        if buffer <= offset {
            return self.drop_frame("dropped: the receive buffer size is 0");
        }
        let mut data = input.to_vec();
        // The shortest frame on the wire.
        data.resize(data.len().max(60), 0);
        if config & NCFGR_DRFCS == 0 {
            let fcs = super::fcs(&data);
            data.extend_from_slice(&fcs);
        }
        if data.len() > RX_LENGTH_MASK as usize {
            return self.drop_frame("dropped: longer than a descriptor can say");
        }
        // The descriptors the frame takes, each free.
        let size = self.descriptor_size(true);
        let base = self.rx_base();
        let mut slots = Vec::new();
        let mut room = 0;
        let mut at = self.rx_ptr;
        while room < data.len() {
            let word0 = match self.read_u32(at) {
                Ok(word0) => word0,
                Err(error) => {
                    self.dma_failed(true, &error);
                    return true;
                }
            };
            if word0 & RX_USED != 0 || slots.len() >= TX_WALK {
                if !self.starved {
                    self.starved = true;
                    self.set(RSR, self.reg(RSR) | RSR_BNA);
                    self.raise(INT_RXUBR);
                }
                self.note("held: the receive ring has no free buffer");
                return false;
            }
            let address = match self.buffer(at, word0, RX_ADDR_MASK) {
                Ok(address) => address,
                Err(error) => {
                    self.dma_failed(true, &error);
                    return true;
                }
            };
            let skip = if slots.is_empty() { offset } else { 0 };
            slots.push((at, word0, address + skip as u64, buffer - skip));
            room += buffer - skip;
            at = if word0 & RX_WRAP != 0 {
                base
            } else {
                at + size
            };
        }
        self.starved = false;
        let count = slots.len();
        let mut written = 0;
        for (index, &(at, word0, address, capacity)) in slots.iter().enumerate() {
            let part = capacity.min(data.len() - written);
            let mut ctrl = 0;
            if index == 0 {
                ctrl |= RX_SOF;
            }
            if index + 1 == count {
                ctrl |= RX_EOF | data.len() as u32 | status;
            }
            let result = self
                .memory
                .write_slice(&data[written..written + part], GuestAddress(address))
                .map_err(|e| DeviceError::Memory(e.to_string()))
                .and_then(|()| self.write_u32(at + 4, ctrl))
                .and_then(|()| self.write_u32(at, word0 | RX_USED));
            if let Err(error) = result {
                self.dma_failed(true, &error);
                return true;
            }
            written += part;
        }
        self.rx_ptr = at;
        self.set(RSR, self.reg(RSR) | RSR_REC);
        self.note("delivered");
        self.raise(INT_RCOMP);
        true
    }
}

impl BusDevice for Gem {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let offset = offset as usize;
        if offset >= SIZE as usize || data.len() > 4 {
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

impl LinkClient for Gem {
    fn link_changed(&mut self, up: bool) {
        // The guest's PHY driver polls the link: no interrupt.
        self.carrier = up;
    }

    fn receive(&mut self, frame: &[u8]) -> bool {
        self.receive_frame(frame)
    }

    fn poll_timers(&mut self, now: Instant) -> Option<Instant> {
        // While a frame waits, look at the ring again: the guest returns a
        // buffer by clearing its used bit in memory, which no register
        // reports.
        self.starved.then(|| now + RX_RETRY)
    }
}

/// The GEM in a snapshot (RG7, card RC17): its registers that are not 0,
/// the PHY, the engines' descriptors and whether a frame waits for a
/// buffer. A frame that the link holds for a later offer is not kept; the
/// guest's stack sends it again.
#[derive(Serialize, Deserialize)]
struct Saved {
    regs: Vec<(u32, u32)>,
    phy: Phy,
    rx_ptr: u64,
    tx_ptr: u64,
    starved: bool,
}

const MAGIC: &[u8] = b"RPIGEM01";

impl Snapshot for Gem {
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
        let saved = Saved {
            regs: self
                .regs
                .iter()
                .enumerate()
                .filter(|(_, value)| **value != 0)
                .map(|(index, value)| (index as u32, *value))
                .collect(),
            phy: self.phy.clone(),
            rx_ptr: self.rx_ptr,
            tx_ptr: self.tx_ptr,
            starved: self.starved,
        };
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, &saved).map_err(|e| DeviceError::State(e.to_string()))?;
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |why: &str| DeviceError::State(format!("{}: {why}", self.id));
        if bytes.len() > 64 << 10 {
            return Err(invalid("the state is too large"));
        }
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("another device or version"))?;
        let saved: Saved = serde_json::from_slice(body).map_err(|e| invalid(&e.to_string()))?;
        if saved.phy.regs.len() != 32 {
            return Err(invalid("the PHY has another count of registers"));
        }
        let mut regs = vec![0; self.regs.len()];
        for (index, value) in saved.regs {
            *regs
                .get_mut(index as usize)
                .ok_or_else(|| invalid("a register out of range"))? = value;
        }
        self.regs = regs;
        self.phy = saved.phy;
        self.rx_ptr = saved.rx_ptr;
        self.tx_ptr = saved.tx_ptr;
        self.starved = saved.starved;
        self.drive_line();
        self.link.kick();
        Ok(())
    }
}

impl Resettable for Gem {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.reset_registers();
        Ok(())
    }
}
