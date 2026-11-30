//! The legacy interrupt controller of the BCM2835 family as the BCM2836 and
//! BCM2837 keep it (DESIGN.md RD3, RG2; compatible
//! `brcm,bcm2836-armctrl-ic`), at 0x3f00_b200 on group B1. Its inputs are
//! the 64 GPU interrupts (banks 1 and 2 of the device tree) and the eight
//! ARM interrupts (bank 0: the ARM timer, the ARM mailbox, the doorbells,
//! ...). Its two outputs, an IRQ and a FIQ, are the GPU lines of the
//! ARM-local controller (`local.rs`).
//!
//! The registers, from offset 0: basic pending, pending 1, pending 2, the
//! FIQ control, enable 1, enable 2, enable basic, disable 1, disable 2,
//! disable basic. A pending register reads the inputs that are high and
//! enabled. The basic pending register has the ARM interrupts in bits 0 to
//! 7, bit 8 while pending 1 is not 0 and bit 9 while pending 2 is not 0,
//! and in bits 10 to 20 the GPU interrupts 7, 9, 10, 18, 19, 53, 54, 55,
//! 56, 57 and 62 again. An enable register sets the bits that are written
//! and reads the enables; a disable register clears them and reads their
//! inverse. The IRQ is high while any pending register is not 0.
//!
//! The FIQ control register selects one source, 0 to 63 a GPU interrupt
//! and 64 to 71 an ARM interrupt, in bits 0 to 6, and bit 7 enables it.
//! The FIQ follows the level of that source, enabled or not for the IRQ:
//! the two outputs are independent. A write that selects a source past 71
//! is ignored. An access that is not a whole word reads 0 and writes
//! nothing.
//!
//! What QEMU's `raspi3b` answers (RS6, `docs/hwref/raspi3b-intc-oracle.json`)
//! settled the masking of the pending registers, the read of a disable
//! register, the independence of the FIQ, the source past 71 and the narrow
//! access; this model follows it.
//!
//! Sources read: RS1 *from memory* ("BCM2835 ARM Peripherals", chapter 7,
//! the interrupt registers), RS3 (the tree `bcm2710-rpi-3-b.dtb`: the
//! banks of the interrupt specifiers and the controller on line 8 of the
//! local controller), RS6 (QEMU's `raspi3b` over qtest). No QEMU source was
//! read for this file.

use std::sync::Arc;

use parking_lot::Mutex;

use crate::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot};

/// The size of the register block.
pub const SIZE: u64 = 0x28;

const BASIC_PENDING: u64 = 0x00;
const PENDING_1: u64 = 0x04;
const PENDING_2: u64 = 0x08;
const FIQ_CONTROL: u64 = 0x0c;
const ENABLE_1: u64 = 0x10;
const ENABLE_2: u64 = 0x14;
const ENABLE_BASIC: u64 = 0x18;
const DISABLE_1: u64 = 0x1c;
const DISABLE_2: u64 = 0x20;
const DISABLE_BASIC: u64 = 0x24;

/// The GPU interrupts that the basic pending register shows again, from
/// bit 10.
const SHORTCUTS: [u32; 11] = [7, 9, 10, 18, 19, 53, 54, 55, 56, 57, 62];
const FIQ_ENABLE: u32 = 1 << 7;
/// The last source of the FIQ: the eighth ARM interrupt.
const LAST_FIQ_SOURCE: u32 = 71;

pub struct ArmController {
    irq: Arc<dyn IrqLine>,
    fiq: Arc<dyn IrqLine>,
    gpu_levels: u64,
    arm_levels: u32,
    gpu_enable: u64,
    arm_enable: u32,
    fiq_control: u32,
    irq_level: bool,
    fiq_level: bool,
}

impl ArmController {
    pub fn new(irq: Arc<dyn IrqLine>, fiq: Arc<dyn IrqLine>) -> Self {
        Self {
            irq,
            fiq,
            gpu_levels: 0,
            arm_levels: 0,
            gpu_enable: 0,
            arm_enable: 0,
            fiq_control: 0,
            irq_level: false,
            fiq_level: false,
        }
    }

    /// The input of GPU interrupt `number` (0 to 63).
    pub fn gpu_line(this: &Arc<Mutex<Self>>, number: u32) -> Arc<dyn IrqLine> {
        assert!(number < 64, "GPU interrupt {number}");
        Arc::new(Input {
            controller: this.clone(),
            gpu: true,
            number,
        })
    }

    /// The input of ARM interrupt `number` (0 to 7).
    pub fn arm_line(this: &Arc<Mutex<Self>>, number: u32) -> Arc<dyn IrqLine> {
        assert!(number < 8, "ARM interrupt {number}");
        Arc::new(Input {
            controller: this.clone(),
            gpu: false,
            number,
        })
    }

    fn set_input(&mut self, gpu: bool, number: u32, high: bool) {
        if gpu {
            if high {
                self.gpu_levels |= 1 << number;
            } else {
                self.gpu_levels &= !(1 << number);
            }
        } else if high {
            self.arm_levels |= 1 << number;
        } else {
            self.arm_levels &= !(1 << number);
        }
        self.update();
    }

    fn pending(&self) -> u64 {
        self.gpu_levels & self.gpu_enable
    }

    fn basic_pending(&self) -> u32 {
        let pending = self.pending();
        let mut value = self.arm_levels & self.arm_enable;
        if pending as u32 != 0 {
            value |= 1 << 8;
        }
        if (pending >> 32) as u32 != 0 {
            value |= 1 << 9;
        }
        for (index, number) in SHORTCUTS.iter().enumerate() {
            if pending & (1 << number) != 0 {
                value |= 1 << (10 + index);
            }
        }
        value
    }

    fn fiq_source_high(&self) -> bool {
        if self.fiq_control & FIQ_ENABLE == 0 {
            return false;
        }
        match self.fiq_control & 0x7f {
            source @ 0..=63 => self.gpu_levels & (1 << source) != 0,
            source => self.arm_levels & (1 << (source - 64)) != 0,
        }
    }

    fn update(&mut self) {
        let irq = self.pending() != 0 || self.arm_levels & self.arm_enable != 0;
        let fiq = self.fiq_source_high();
        if irq != self.irq_level {
            self.irq_level = irq;
            self.irq.set_level(irq);
        }
        if fiq != self.fiq_level {
            self.fiq_level = fiq;
            self.fiq.set_level(fiq);
        }
    }

    fn read_register(&self, offset: u64) -> u32 {
        match offset {
            BASIC_PENDING => self.basic_pending(),
            PENDING_1 => self.pending() as u32,
            PENDING_2 => (self.pending() >> 32) as u32,
            FIQ_CONTROL => self.fiq_control,
            ENABLE_1 => self.gpu_enable as u32,
            ENABLE_2 => (self.gpu_enable >> 32) as u32,
            ENABLE_BASIC => self.arm_enable,
            DISABLE_1 => !(self.gpu_enable as u32),
            DISABLE_2 => !((self.gpu_enable >> 32) as u32),
            DISABLE_BASIC => !self.arm_enable,
            _ => 0,
        }
    }

    fn write_register(&mut self, offset: u64, value: u32) {
        match offset {
            FIQ_CONTROL => {
                if value & 0x7f <= LAST_FIQ_SOURCE {
                    self.fiq_control = value & 0xff;
                }
            }
            ENABLE_1 => self.gpu_enable |= u64::from(value),
            ENABLE_2 => self.gpu_enable |= u64::from(value) << 32,
            ENABLE_BASIC => self.arm_enable |= value & 0xff,
            DISABLE_1 => self.gpu_enable &= !u64::from(value),
            DISABLE_2 => self.gpu_enable &= !(u64::from(value) << 32),
            DISABLE_BASIC => self.arm_enable &= !(value & 0xff),
            _ => {}
        }
        self.update();
    }
}

/// One input of the controller.
struct Input {
    controller: Arc<Mutex<ArmController>>,
    gpu: bool,
    number: u32,
}

impl IrqLine for Input {
    fn set_level(&self, high: bool) {
        self.controller
            .lock()
            .set_input(self.gpu, self.number, high);
    }
}

impl BusDevice for ArmController {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = if data.len() == 4 && offset & 3 == 0 {
            self.read_register(offset)
        } else {
            0
        };
        super::put(value, data);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if let (Ok(bytes), 0) = (<[u8; 4]>::try_from(data), offset & 3) {
            self.write_register(offset, u32::from_le_bytes(bytes));
        }
    }
}

impl Resettable for ArmController {
    fn reset(&mut self) -> Result<(), DeviceError> {
        // The inputs keep their levels: their devices reset on their own.
        self.gpu_enable = 0;
        self.arm_enable = 0;
        self.fiq_control = 0;
        self.update();
        Ok(())
    }
}

const MAGIC: &[u8; 8] = b"RPIAIC01";

/// The controller in a snapshot (RG7, card RC13): its registers and the
/// levels of its inputs at the save, which the devices restored after it
/// drive again.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    gpu_levels: u64,
    arm_levels: u32,
    gpu_enable: u64,
    arm_enable: u32,
    fiq_control: u32,
}

impl Snapshot for ArmController {
    fn state_id(&self) -> String {
        "raspi/armctrl".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        crate::bcm2835::save_state(
            MAGIC,
            &Saved {
                gpu_levels: self.gpu_levels,
                arm_levels: self.arm_levels,
                gpu_enable: self.gpu_enable,
                arm_enable: self.arm_enable,
                fiq_control: self.fiq_control,
            },
        )
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = crate::bcm2835::load_state(MAGIC, bytes, "raspi/armctrl")?;
        if saved.arm_levels > 0xff
            || saved.arm_enable > 0xff
            || saved.fiq_control > 0xff
            || saved.fiq_control & 0x7f > LAST_FIQ_SOURCE
        {
            return Err(DeviceError::State(
                "raspi/armctrl: the state has bits the controller lacks".into(),
            ));
        }
        self.gpu_levels = saved.gpu_levels;
        self.arm_levels = saved.arm_levels;
        self.gpu_enable = saved.gpu_enable;
        self.arm_enable = saved.arm_enable;
        self.fiq_control = saved.fiq_control;
        // Drive both outputs, whatever they were before the restore.
        self.irq_level = self.pending() != 0 || self.arm_levels & self.arm_enable != 0;
        self.fiq_level = self.fiq_source_high();
        self.irq.set_level(self.irq_level);
        self.fiq.set_level(self.fiq_level);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[derive(Default)]
    struct Level(AtomicBool);
    impl IrqLine for Level {
        fn set_level(&self, high: bool) {
            self.0.store(high, Ordering::SeqCst);
        }
    }

    fn bench() -> (Arc<Mutex<ArmController>>, Arc<Level>, Arc<Level>) {
        let irq = Arc::new(Level::default());
        let fiq = Arc::new(Level::default());
        let controller = Arc::new(Mutex::new(ArmController::new(irq.clone(), fiq.clone())));
        (controller, irq, fiq)
    }

    fn read(controller: &Arc<Mutex<ArmController>>, offset: u64) -> u32 {
        let mut data = [0; 4];
        controller.lock().read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(controller: &Arc<Mutex<ArmController>>, offset: u64, value: u32) {
        controller.lock().write(offset, &value.to_le_bytes());
    }

    #[test]
    fn a_gpu_interrupt_is_pending_while_high_and_enabled() {
        let (controller, irq, _) = bench();
        let line = ArmController::gpu_line(&controller, 57);
        line.set_level(true);
        assert_eq!(read(&controller, PENDING_2), 0);
        assert!(!irq.0.load(Ordering::SeqCst));
        write(&controller, ENABLE_2, 1 << 25);
        assert_eq!(read(&controller, PENDING_2), 1 << 25);
        // Bit 9 for bank 2, and the shortcut of interrupt 57 in bit 19.
        assert_eq!(read(&controller, BASIC_PENDING), 1 << 9 | 1 << 19);
        assert!(irq.0.load(Ordering::SeqCst));
        assert_eq!(read(&controller, DISABLE_2), !(1 << 25));
        line.set_level(false);
        assert!(!irq.0.load(Ordering::SeqCst));
        assert_eq!(read(&controller, BASIC_PENDING), 0);
    }

    #[test]
    fn an_arm_interrupt_is_in_the_basic_bank() {
        let (controller, irq, _) = bench();
        ArmController::arm_line(&controller, 1).set_level(true);
        write(&controller, ENABLE_BASIC, 0xffff_ffff);
        assert_eq!(read(&controller, ENABLE_BASIC), 0xff);
        assert_eq!(read(&controller, BASIC_PENDING), 2);
        assert!(irq.0.load(Ordering::SeqCst));
        write(&controller, DISABLE_BASIC, 2);
        assert!(!irq.0.load(Ordering::SeqCst));
    }

    #[test]
    fn the_fiq_follows_its_source_alone() {
        let (controller, irq, fiq) = bench();
        let line = ArmController::gpu_line(&controller, 50);
        line.set_level(true);
        write(&controller, FIQ_CONTROL, 50);
        assert!(!fiq.0.load(Ordering::SeqCst));
        write(&controller, FIQ_CONTROL, FIQ_ENABLE | 50);
        assert!(fiq.0.load(Ordering::SeqCst));
        assert!(!irq.0.load(Ordering::SeqCst));
        // A source past the ARM interrupts is not taken.
        write(&controller, FIQ_CONTROL, FIQ_ENABLE | 72);
        assert_eq!(read(&controller, FIQ_CONTROL), FIQ_ENABLE | 50);
        line.set_level(false);
        assert!(!fiq.0.load(Ordering::SeqCst));
    }
}
