//! Test T3 of `SOUND.md` (card #3284): the codec against the registers after
//! a reset of Linux's `cs42l83-i2c.c`, and the plug in the order of
//! `cs42l42.c`, through the I2C controller. All values are those of the
//! public driver and of the data sheet, none is a trace of macOS.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parking_lot::Mutex;

use super::*;
use crate::apple::i2c::{
    I2cController, MRXFIFO, MTXFIFO, MTXFIFO_READ, MTXFIFO_START, MTXFIFO_STOP, SMSTA, SMSTA_MTN,
};

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

struct Bus {
    i2c: I2cController,
    codec: Arc<Mutex<Cs42l83>>,
    line: Arc<Line>,
    count: Arc<AtomicU64>,
}

impl Bus {
    fn new() -> Self {
        let count = Arc::new(AtomicU64::new(0));
        let counter = count.clone();
        let mut codec = Cs42l83::new(
            "apple/codec",
            Arc::new(move || counter.load(Ordering::SeqCst)),
        );
        let line = Arc::new(Line::default());
        codec.set_irq(line.clone());
        let codec = Arc::new(Mutex::new(codec));
        let mut i2c = I2cController::new("apple/i2c2");
        i2c.attach(ADDRESS, codec.clone());
        Self {
            i2c,
            codec,
            line,
            count,
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        self.i2c
            .write_register(MTXFIFO, MTXFIFO_START | u32::from(ADDRESS) << 1);
        for (index, byte) in bytes.iter().enumerate() {
            let stop = if index + 1 == bytes.len() {
                MTXFIFO_STOP
            } else {
                0
            };
            self.i2c.write_register(MTXFIFO, u32::from(*byte) | stop);
        }
        assert_eq!(self.i2c.read_register(SMSTA) & SMSTA_MTN, 0);
    }

    fn receive(&mut self, count: u32) -> Vec<u8> {
        self.i2c
            .write_register(MTXFIFO, MTXFIFO_START | u32::from(ADDRESS) << 1 | 1);
        self.i2c
            .write_register(MTXFIFO, MTXFIFO_READ | MTXFIFO_STOP | count);
        (0..count)
            .map(|_| self.i2c.read_register(MRXFIFO) as u8)
            .collect()
    }

    /// As the register map of Linux does: the page, then the register.
    fn write(&mut self, register: u16, value: u8) {
        self.send(&[0, (register >> 8) as u8]);
        self.send(&[register as u8, value]);
    }

    fn read(&mut self, register: u16) -> u8 {
        self.send(&[0, (register >> 8) as u8]);
        self.send(&[register as u8]);
        self.receive(1)[0]
    }

    fn wait_ms(&mut self, ms: u64) {
        self.count.fetch_add(ms * TICKS_PER_MS, Ordering::SeqCst);
        self.codec.lock().poll();
    }

    fn irq(&self) -> bool {
        self.line.0.load(Ordering::SeqCst)
    }

    /// `cs42l42_init`: power up, latch the detect block, turn both senses
    /// on with their invert bits, and unmask the plug.
    fn linux_init(&mut self) {
        self.write(PWR_CTL1, 0xfe);
        self.write(PWR_CTL3, 0x22);
        self.write(RSENSE_CTL3, 0x9b);
        self.write(MIC_DET_CTL1, 0x9f);
        self.write(TSENSE_CTL, 0x9b);
        self.write(TIPSENSE_CTL, 0xc2);
        self.write(TSRS_PLUG_INT_MASK, 0x03);
    }
}

#[test]
fn the_registers_after_a_reset_are_those_of_the_public_driver() {
    let mut bus = Bus::new();
    // `cirrus_read_device_id`: five digits, CS42L83_CHIP_ID.
    let id: Vec<u8> = (0..3).map(|n| bus.read(DEVID + n)).collect();
    assert_eq!(id, [0x42, 0xa8, 0x30]);
    // The one deviation from the CS42L42 that `cs42l83-i2c.c` names.
    assert_eq!(bus.read(0x1009), 0);
    for (register, value) in DEFAULTS {
        assert_eq!(bus.read(*register), *value, "{register:#x}");
    }
    assert!(!bus.irq());

    bus.write(0x2301, 0x05);
    assert_eq!(bus.read(0x2301), 0x05);
    bus.write(DEVID, 0);
    assert_eq!(bus.read(DEVID), 0x42, "the chip number is read only");
    bus.write(SOFT_RESET, SFT_RST_REBOOT);
    assert_eq!(bus.read(0x2301), 0x3f);
}

#[test]
fn the_pointer_moves_on_only_with_its_top_bit() {
    let mut bus = Bus::new();
    bus.send(&[0, 0x23]);
    bus.send(&[0x81, 1, 2, 3]);
    bus.send(&[0x81]);
    assert_eq!(bus.receive(3), [1, 2, 3]);
    bus.send(&[0x01]);
    assert_eq!(bus.receive(2), [1, 1]);
    // Past 0x7f comes the page register.
    bus.send(&[0xff, 0, 0x10]);
    bus.send(&[0x81]);
    assert_eq!(bus.receive(2), [0x42, 0xa8]);
}

#[test]
fn the_plug_is_reported_in_the_public_order() {
    let mut bus = Bus::new();
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0, "no circuit is on");
    assert_eq!(bus.read(DET_STATUS1), 0);
    bus.linux_init();
    // `cs42l42_setup_hs_type_detect` saves the first state: not yet.
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0);
    assert_eq!(bus.read(DET_STATUS1), TIP_SENSE);
    // The debounce of 500 ms (DS 7.4.8 and 7.4.9, the default).
    assert!(bus.codec.lock().deadline().is_some());
    bus.wait_ms(499);
    assert!(!bus.irq());
    bus.wait_ms(1);
    assert!(bus.irq());
    assert_eq!(bus.codec.lock().deadline(), None);
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0x0f, "CS42L42_TS_PLUG is 3");
    assert!(!bus.irq(), "the read ends the interrupt");
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0x0f, "and keeps the state");

    // `cs42l42_init_hs_type_detect`, then the interrupt of its end.
    bus.write(MISC_DET_CTL, 0x07);
    bus.write(CODEC_INT_MASK, 0x01);
    assert!(!bus.irq());
    bus.write(HSDET_CTL2, 0xe3);
    assert!(bus.irq());
    assert_eq!(bus.read(CODEC_STATUS), HSDET_AUTO_DONE);
    assert!(!bus.irq());
    // CS42L42_PLUG_HEADPHONE, and both comparators low.
    assert_eq!(bus.read(HS_DET_STATUS), 2);
}

#[test]
fn a_sense_pair_follows_the_plug_only_with_its_invert_bit() {
    let mut bus = Bus::new();
    bus.linux_init();
    bus.write(TSENSE_CTL, 0x1b);
    bus.wait_ms(500);
    assert_eq!(bus.read(TRSENSE_STATUS), RING_PLUGGED);
    bus.write(TSENSE_CTL, 0x9b);
    assert!(bus.irq(), "the tip pair comes up");
    assert_eq!(bus.read(TRSENSE_STATUS), RING_PLUGGED | TIP_PLUGGED);
}

#[test]
fn the_detect_block_raises_the_tip_event_at_both_places() {
    for status in [DET_INT_STATUS1, VP_INT_STATUS1] {
        let mut bus = Bus::new();
        // Without the latch the tip sense stays off.
        bus.write(TIPSENSE_CTL, 0xc2);
        assert_eq!(bus.read(DET_STATUS1), 0);
        bus.write(MIC_DET_CTL1, 0x9f);
        assert_eq!(bus.read(DET_STATUS1), TIP_SENSE);
        assert!(!bus.irq(), "masked");
        bus.write(DET_INT1_MASK, 0x80);
        assert!(bus.irq());
        assert_eq!(bus.read(status), TIP_SENSE_PLUG);
        assert!(!bus.irq());
        assert_eq!(bus.read(status), 0);
    }
}

#[test]
fn a_plug_without_a_microphone_is_a_short() {
    let mut bus = Bus::new();
    bus.linux_init();
    assert_eq!(bus.read(DET_STATUS2), 0, "the bias is off");
    // `cs42l42_process_hs_type_detect` for button detection: bias 2.7 V,
    // the level detector on. The normal mode adds the short detector.
    bus.write(MISC_DET_CTL, 0x06);
    assert_eq!(bus.read(DET_STATUS2), HS_TRUE);
    assert_eq!(bus.read(DET_INT_STATUS2), DETECT_FALSE_TRUE);
    bus.write(MISC_DET_CTL, 0x1e);
    assert_eq!(bus.read(DET_STATUS2), HS_TRUE | SHORT_TRUE);
    assert_eq!(bus.read(DET_INT_STATUS2), SHORT_DETECTED);
}

/// Bit 7 of 0x1b74 and bits 3 and 4 of the second detect status are reserved
/// in the public sources. That the driver waits for them is a trace of ours.
#[test]
fn the_measurement_of_the_contact_ends_with_an_event_each_time() {
    let mut bus = Bus::new();
    bus.linux_init();
    bus.write(DET_INT2_MASK, !CONTACT_DONE);
    bus.write(MISC_DET_CTL, CONTACT_START);
    assert!(!bus.irq(), "the short detector does not run");
    // Normal mode, bias 2.7 V, level detector on (DS 7.9.5).
    let normal = 3 << 3 | 3 << 1;
    for _ in 0..2 {
        bus.write(MISC_DET_CTL, normal);
        assert!(!bus.irq());
        bus.write(MISC_DET_CTL, normal | CONTACT_START);
        assert!(bus.irq());
        assert_eq!(bus.read(VP_INT_STATUS2) & CONTACT_DONE, CONTACT_DONE);
        assert!(!bus.irq());
        bus.write(MISC_DET_CTL, 0x03);
    }
}

#[test]
fn a_power_down_is_a_condition_and_ends_the_senses() {
    let mut bus = Bus::new();
    bus.linux_init();
    bus.wait_ms(500);
    assert!(bus.irq());
    bus.write(CODEC_INT_MASK, 0x02);
    bus.write(PWR_CTL1, 0xff);
    assert!(bus.irq());
    assert_eq!(bus.read(CODEC_STATUS), PDN_DONE);
    assert_eq!(bus.read(CODEC_STATUS), PDN_DONE, "it holds");
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0);
    bus.write(PWR_CTL1, 0xfe);
    assert_eq!(bus.read(CODEC_STATUS), 0);
    assert!(!bus.irq());
    bus.wait_ms(500);
    assert_eq!(bus.read(TSRS_PLUG_STATUS), 0x0f);
}

#[test]
fn a_restore_goes_on_with_the_debounce_and_a_reset_ends_it() {
    let mut bus = Bus::new();
    bus.linux_init();
    bus.wait_ms(200);
    let saved = bus.codec.lock().save_state().unwrap();
    let mut other = Bus::new();
    other.count.store(200 * TICKS_PER_MS, Ordering::SeqCst);
    other.codec.lock().restore_state(&saved).unwrap();
    other.wait_ms(299);
    assert!(!other.irq());
    other.wait_ms(1);
    assert!(other.irq());

    let saved = other.codec.lock().save_state().unwrap();
    other.codec.lock().reset().unwrap();
    assert!(!other.irq());
    assert_eq!(other.codec.lock().deadline(), None);
    other.codec.lock().restore_state(&saved).unwrap();
    assert!(other.irq(), "a pending event comes back");
}
