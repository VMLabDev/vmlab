//! The MPHI block of the BCM2835 family at 0x3f00_6000 on the Pi 3B (phase
//! raspi, card RC12): the second register range of the USB node of the
//! tree (`usb@7e980000`, interrupt "soft", GPU interrupt 32). The USB
//! driver of Raspberry Pi OS (`dwc_otg`) runs its fast handler on the
//! DWC2's interrupt and wakes its slow handler through this block: a write
//! of OUTDDB raises the interrupt, and a write of INTSTAT with bit 16 drops
//! it. Every other register keeps what is written; CTRL reads bit 17 set.
//!
//! Sources: RS6, QEMU 11.1.3's `raspi3b` through qtest (the run `mphi` of
//! `docs/hwref/raspi3b-usb-oracle.json`), which settled every behaviour
//! above. No QEMU source was read.

use std::sync::Arc;

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

pub const SIZE: u64 = 0x1000;

const OUTDDB: usize = 0x2c;
const CTRL: usize = 0x4c;
const INTSTAT: usize = 0x50;
/// What CTRL always reads set.
const CTRL_FIXED: u32 = 1 << 17;
/// The bit of INTSTAT whose write drops the interrupt.
const CLEAR: u32 = 1 << 16;

pub struct Mphi {
    regs: Vec<u32>,
    irq: Arc<dyn IrqLine>,
    /// The level of the interrupt, which a snapshot keeps.
    level: bool,
}

impl Mphi {
    pub fn new(irq: Arc<dyn IrqLine>) -> Self {
        Self {
            regs: vec![0; 0x60 / 4],
            irq,
            level: false,
        }
    }

    fn set_level(&mut self, high: bool) {
        self.level = high;
        self.irq.set_level(high);
    }
}

impl BusDevice for Mphi {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let word = (offset & !3) as usize;
        let mut value = self.regs.get(word / 4).copied().unwrap_or(0);
        if word == CTRL {
            value |= CTRL_FIXED;
        }
        super::put(offset, value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset & 3 != 0 || data.len() != 4 {
            return;
        }
        let word = offset as usize;
        let value = u32::from_le_bytes(data.try_into().unwrap_or_default());
        if let Some(slot) = self.regs.get_mut(word / 4) {
            *slot = value;
        }
        match word {
            OUTDDB => self.set_level(true),
            INTSTAT if value & CLEAR != 0 => self.set_level(false),
            _ => {}
        }
    }
}

impl Resettable for Mphi {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.regs.fill(0);
        self.set_level(false);
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIMPH01";

/// The block in a snapshot (RG7, card RC13).
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    regs: Vec<u32>,
    level: bool,
}

impl Snapshot for Mphi {
    fn state_id(&self) -> String {
        "raspi/mphi".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        super::save_state(
            MAGIC,
            &Saved {
                regs: self.regs.clone(),
                level: self.level,
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = super::load_state(MAGIC, bytes, "raspi/mphi")?;
        if saved.regs.len() != self.regs.len() {
            return Err(DeviceError::State(
                "raspi/mphi: the state has another register block".into(),
            ));
        }
        self.regs = saved.regs;
        self.set_level(saved.level);
        Ok(())
    }
}
