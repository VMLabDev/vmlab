//! The MIP of the BCM2712 (phase raspi, card RC15, RG3): the MSI-X
//! interrupt controller of the Pi 5's PCIe hosts, an [`MsiSink`] that
//! raises one SPI of the GIC per vector.
//!
//! A function behind the host writes its MSI-X message to the address of
//! the MIP's node (its second `reg`, PCI `0xff_ffff_f000`); an inbound
//! window of the host (the third `dma-ranges` of `pcie@1000120000`) maps
//! that address onto the MIP's register block, so the write lands on
//! `RAISE` (offset 0), its data the vector. Vector `d` of a MIP is SPI
//! `base + d`, for `d` from the MIP's `brcm,msi-offset` to that plus the
//! count of its `msi-ranges` (MIP0: SPIs 128 to 191 for vectors 0 to 63;
//! MIP1: SPIs 255 to 262 for vectors 8 to 15).
//!
//! The registers: `RAISE` (0x00) and `CLEAR` (0x10) take a vector number;
//! the host's configuration (0x20, 0x30: 1 is an edge), the host's mask
//! (0x40, 0x50) and the VPU's mask (0x60, 0x70) are kept as written, each
//! the low and the high 32 vectors; the host's and the VPU's status (0x80
//! to 0xb0) read the raised vectors that their mask lets through. An edge
//! vector that the host does not mask pulses its SPI and is no longer
//! raised; a masked one stays raised and pulses when it is unmasked. A
//! level vector holds its SPI while it is raised and unmasked, until its
//! `CLEAR`. After a reset every vector is masked for both.
//!
//! Sources read: RS3, the nodes `msi-controller@1000130000` and
//! `msi-controller@1000131000` of `bcm2712-rpi-5-b.dtb` (their `reg`,
//! `msi-ranges` and `brcm,msi-offset`) and the `dma-ranges` of
//! `pcie@1000120000`; RS7 under Q2, Linux's
//! `drivers/irqchip/irq-bcm2712-mip.c` of the `rpi-6.12.y` branch (the
//! register offsets, what the driver writes at its probe, the message it
//! composes), read and not copied. The driver writes no `RAISE` and no
//! `CLEAR` and reads no status: what these do beyond the message's write
//! is this model's reading of their names.

use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::{BusDevice, DeviceError, IrqLine, MsiMessage, MsiSink, Snapshot};

use super::pcie::Inbound;

/// The size of the register block (the first `reg` of the node).
pub const SIZE: u64 = 0xc0;
/// What an inbound window maps onto the block.
pub const WINDOW: u64 = 0x1000;

const RAISE: u64 = 0x00;
const CLEAR: u64 = 0x10;
const CFGL_HOST: u64 = 0x20;
const CFGH_HOST: u64 = 0x30;
const MASKL_HOST: u64 = 0x40;
const MASKH_HOST: u64 = 0x50;
const MASKL_VPU: u64 = 0x60;
const MASKH_VPU: u64 = 0x70;
const STATUSL_HOST: u64 = 0x80;
const STATUSH_HOST: u64 = 0x90;
const STATUSL_VPU: u64 = 0xa0;
const STATUSH_VPU: u64 = 0xb0;

/// One MIP.
pub struct Mip {
    /// The first vector that has a line: the MIP's `brcm,msi-offset`,
    /// which tells the two MIPs apart in a snapshot.
    first: usize,
    /// The SPI line of each vector that the MIP has, by vector.
    lines: Vec<Option<Arc<dyn IrqLine>>>,
    raised: u64,
    edge: u64,
    mask_host: u64,
    mask_vpu: u64,
}

impl Mip {
    /// A MIP whose vectors `first..first + lines.len()` raise `lines`.
    pub fn new(first: usize, lines: Vec<Arc<dyn IrqLine>>) -> Self {
        assert!(first + lines.len() <= 64, "a MIP has 64 vectors");
        let mut by_vector: Vec<Option<Arc<dyn IrqLine>>> = vec![None; 64];
        for (index, line) in lines.into_iter().enumerate() {
            by_vector[first + index] = Some(line);
        }
        Self {
            first,
            lines: by_vector,
            raised: 0,
            edge: 0,
            mask_host: u64::MAX,
            mask_vpu: u64::MAX,
        }
    }

    pub fn reset(&mut self) {
        for vector in 0..64 {
            if self.raised & (1 << vector) != 0 && self.edge & (1 << vector) == 0 {
                self.level(vector, false);
            }
        }
        self.raised = 0;
        self.edge = 0;
        self.mask_host = u64::MAX;
        self.mask_vpu = u64::MAX;
    }

    fn level(&self, vector: usize, high: bool) {
        if let Some(line) = &self.lines[vector] {
            line.set_level(high);
        }
    }

    /// Bring the SPI of each vector in `vectors` to what the state says.
    fn update(&mut self, vectors: u64) {
        let mut rest = vectors;
        while rest != 0 {
            let vector = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            let bit = 1u64 << vector;
            let live = self.raised & !self.mask_host & bit != 0;
            if self.edge & bit != 0 {
                if live {
                    self.level(vector, true);
                    self.level(vector, false);
                    self.raised &= !bit;
                }
            } else {
                self.level(vector, live);
            }
        }
    }

    /// Raise `vector`: the write of a message.
    pub fn raise(&mut self, vector: u32) {
        let Some(Some(_)) = self.lines.get(vector as usize) else {
            log::debug!("raspi mip: a message for vector {vector}, which this MIP has not");
            return;
        };
        self.raised |= 1 << vector;
        self.update(1 << vector);
    }

    /// The vectors raised and not yet signalled or cleared.
    pub fn raised(&self) -> u64 {
        self.raised
    }

    fn read_register(&self, offset: u64) -> u32 {
        let value = match offset & !0xf {
            CFGL_HOST => self.edge,
            CFGH_HOST => self.edge >> 32,
            MASKL_HOST => self.mask_host,
            MASKH_HOST => self.mask_host >> 32,
            MASKL_VPU => self.mask_vpu,
            MASKH_VPU => self.mask_vpu >> 32,
            STATUSL_HOST => self.raised & !self.mask_host,
            STATUSH_HOST => (self.raised & !self.mask_host) >> 32,
            STATUSL_VPU => self.raised & !self.mask_vpu,
            STATUSH_VPU => (self.raised & !self.mask_vpu) >> 32,
            _ => 0,
        };
        value as u32
    }

    /// A write of the register at `offset` of the block (or of its
    /// window): the message's `RAISE`, `CLEAR`, a configuration or a
    /// mask.
    pub fn write_register(&mut self, offset: u64, value: u32) {
        let low = |old: u64| (old & !0xffff_ffff) | u64::from(value);
        let high = |old: u64| (old & 0xffff_ffff) | u64::from(value) << 32;
        match offset {
            RAISE => self.raise(value),
            CLEAR => {
                if value < 64 {
                    self.raised &= !(1 << value);
                    self.update(1 << value);
                }
            }
            CFGL_HOST => self.edge = low(self.edge),
            CFGH_HOST => self.edge = high(self.edge),
            MASKL_HOST | MASKH_HOST => {
                let old = self.mask_host;
                self.mask_host = if offset == MASKL_HOST {
                    low(old)
                } else {
                    high(old)
                };
                self.update(old ^ self.mask_host);
            }
            MASKL_VPU => self.mask_vpu = low(self.mask_vpu),
            MASKH_VPU => self.mask_vpu = high(self.mask_vpu),
            _ => {}
        }
    }
}

/// A MIP in a snapshot (RG7, card RC17): its raised vectors, its
/// configuration and its two masks. The lines follow from them.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    raised: u64,
    edge: u64,
    mask_host: u64,
    mask_vpu: u64,
}

const MAGIC: &[u8] = b"RPIMIP01";

impl Snapshot for Mip {
    fn state_id(&self) -> String {
        format!("raspi/mip-{}", self.first)
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let saved = Saved {
            raised: self.raised,
            edge: self.edge,
            mask_host: self.mask_host,
            mask_vpu: self.mask_vpu,
        };
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, &saved).map_err(|e| DeviceError::State(e.to_string()))?;
        Ok(bytes)
    }

    /// The level vectors that are raised and unmasked drive their SPI
    /// again; the others are low.
    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let id = self.state_id();
        let invalid = |why: &str| DeviceError::State(format!("{id}: {why}"));
        if bytes.len() > 4096 {
            return Err(invalid("the state is too large"));
        }
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("another device or version"))?;
        let saved: Saved = serde_json::from_slice(body).map_err(|e| invalid(&e.to_string()))?;
        let has = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, line)| line.is_some())
            .fold(0u64, |mask, (vector, _)| mask | 1 << vector);
        if saved.raised & !has != 0 {
            return Err(invalid("a raised vector that this MIP has not"));
        }
        self.raised = saved.raised;
        self.edge = saved.edge;
        self.mask_host = saved.mask_host;
        self.mask_vpu = saved.mask_vpu;
        for vector in 0..64 {
            let bit = 1u64 << vector;
            let live = self.raised & !self.mask_host & !self.edge & bit != 0;
            self.level(vector, live);
        }
        Ok(())
    }
}

impl BusDevice for Mip {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3).to_le_bytes();
        let start = (offset & 3) as usize;
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = value.get(start + index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset & 3 != 0 || data.len() != 4 {
            return;
        }
        let value = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        self.write_register(offset, value);
    }
}

/// The MSI path of the BCM2712's host: a function's message goes through
/// the host's inbound windows to the CPU's address that they map it to,
/// and a MIP whose block is there takes it.
pub struct MsiRouter {
    inbound: Arc<Mutex<Vec<Inbound>>>,
    mips: Vec<(u64, Arc<Mutex<Mip>>)>,
}

impl MsiRouter {
    /// The router of a host whose inbound windows `inbound` holds, with
    /// each MIP at its CPU address.
    pub fn new(inbound: Arc<Mutex<Vec<Inbound>>>, mips: Vec<(u64, Arc<Mutex<Mip>>)>) -> Self {
        Self { inbound, mips }
    }
}

impl MsiSink for MsiRouter {
    fn signal(&self, msg: MsiMessage) {
        let cpu = Inbound::translate(&self.inbound.lock(), msg.address);
        let target = cpu.and_then(|cpu| {
            self.mips
                .iter()
                .find(|(base, _)| (*base..base + WINDOW).contains(&cpu))
                .map(|(base, mip)| (cpu - base, mip))
        });
        match target {
            Some((offset, mip)) => mip.lock().write_register(offset, msg.data),
            None => log::debug!(
                "raspi pcie: dropped a write of {:#x} to PCI {:#x}, which no inbound window \
                 carries to a MIP",
                msg.data,
                msg.address
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[derive(Default)]
    struct Level(AtomicBool);

    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn mip(first: usize, count: usize) -> (Mip, Vec<Arc<Level>>) {
        let levels: Vec<Arc<Level>> = (0..count).map(|_| Arc::default()).collect();
        let lines = levels
            .iter()
            .map(|level| level.clone() as Arc<dyn IrqLine>)
            .collect();
        (Mip::new(first, lines), levels)
    }

    /// RG7 (card RC17): the raised vectors, the configuration and both
    /// masks come back, a raised level vector drives its SPI again, and
    /// the two MIPs have sections of their own.
    #[test]
    fn a_mip_comes_back_from_a_snapshot() {
        let (mut first, _) = mip(0, 64);
        // Vector 3 a level, unmasked and raised; vector 5 an edge, masked
        // and raised.
        first.write_register(CFGL_HOST, 1 << 5);
        first.write_register(MASKL_HOST, !(1 << 3));
        first.raise(3);
        first.raise(5);
        first.write_register(MASKL_VPU, 0x0f);
        let saved = first.save_state().unwrap();
        assert_eq!(first.state_id(), "raspi/mip-0");
        let (mut back, levels) = mip(0, 64);
        back.restore_state(&saved).unwrap();
        assert!(levels[3].0.load(Ordering::SeqCst), "the level vector");
        assert!(!levels[5].0.load(Ordering::SeqCst), "the masked edge");
        assert_eq!(back.raised(), 1 << 3 | 1 << 5);
        assert_eq!(back.read_register(MASKL_VPU), 0x0f);
        assert_eq!(back.read_register(STATUSL_HOST), 1 << 3);
        // The edge vector signals at its unmask, as before the save.
        back.write_register(MASKL_HOST, 0);
        assert_eq!(back.raised(), 1 << 3);
        // MIP1 names itself by its first vector, and refuses a vector it
        // has not.
        let (mut second, _) = mip(8, 8);
        assert_eq!(second.state_id(), "raspi/mip-8");
        assert!(second.restore_state(&saved).is_err());
    }
}
