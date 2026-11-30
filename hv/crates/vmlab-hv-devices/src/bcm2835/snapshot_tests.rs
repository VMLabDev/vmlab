//! The snapshot sections of the devices of the family (RG7 of phase raspi,
//! card RC7): each comes back as it was saved into a new device of the same
//! machine, and a section of another device or a state outside what the
//! device holds is refused.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use vm_memory::GuestAddress;

use super::aux::Aux;
use super::dma::Dma;
use super::mailbox::Mailbox;
use super::pm::PowerManager;
use super::property::{self, BoardInfo, Property};
use super::regfile::{self, Kind, RegisterFile};
use super::rng200::Rng200;
use super::systimer::SystemTimer;
use crate::serial::SerialOut;
use crate::{BusDevice, GuestMemory, IrqLine, Snapshot};

#[derive(Default)]
struct TestClock(AtomicU64);
impl crate::pl031::Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct Level(AtomicBool);
impl IrqLine for Level {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

fn write(device: &mut dyn BusDevice, offset: u64, value: u32) {
    device.write(offset, &value.to_le_bytes());
}

fn read(device: &mut dyn BusDevice, offset: u64) -> u32 {
    let mut data = [0; 4];
    device.read(offset, &mut data);
    u32::from_le_bytes(data)
}

/// Save `from`, restore into `into`, and check that `into` saves the same
/// bytes; a section of another device is refused.
fn round_trip<T: Snapshot>(from: &T, into: &mut T) {
    let bytes = from.save_state().unwrap();
    assert_eq!(into.state_id(), from.state_id());
    into.restore_state(&bytes).unwrap();
    assert_eq!(into.save_state().unwrap(), bytes, "{}", from.state_id());
    let mut other = bytes.clone();
    other[3] ^= 1;
    assert!(into.restore_state(&other).is_err(), "{}", from.state_id());
    assert!(into.restore_state(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn the_system_timer_keeps_its_compares_and_raises_a_pending_match() {
    let clock = Arc::new(TestClock::default());
    let lines: [Arc<Level>; 4] = Default::default();
    let timer = |lines: &[Arc<Level>; 4]| {
        SystemTimer::new(
            clock.clone(),
            lines.clone().map(|line| line as Arc<dyn IrqLine>),
        )
    };
    let mut from = timer(&lines);
    write(&mut from, 0x0c, 100);
    write(&mut from, 0x10, 5_000);
    clock.0.store(200_000, Ordering::SeqCst);
    from.tick();
    let fresh: [Arc<Level>; 4] = Default::default();
    let mut into = timer(&fresh);
    round_trip(&from, &mut into);
    assert!(
        fresh[0].0.load(Ordering::SeqCst),
        "the match of C0 is pending"
    );
    assert_eq!(read(&mut into, 0x10), 5_000);
    // C1 still fires at its time.
    clock.0.store(5_000_000, Ordering::SeqCst);
    into.tick();
    assert_eq!(read(&mut into, 0x00), 0b11);
}

#[test]
fn the_power_manager_keeps_its_registers_and_the_watchdog() {
    let clock = Arc::new(TestClock::default());
    let mut from = PowerManager::new(clock.clone());
    write(&mut from, 0x24, super::PASSWORD | 10);
    write(&mut from, 0x1c, super::PASSWORD | 0x20);
    let mut into = PowerManager::new(clock.clone());
    round_trip(&from, &mut into);
    clock.0.store(1_000_000, Ordering::SeqCst);
    assert_eq!(into.take_action(), Some(super::pm::Action::Reset));
}

#[test]
fn the_mini_uart_keeps_its_settings_and_what_it_received() {
    let line = Arc::new(Level::default());
    let sink = || SerialOut::new(Box::new(std::io::sink()));
    let mut from = Aux::new(sink(), line.clone());
    write(&mut from, 0x44, 1);
    write(&mut from, 0x5c, 0x5a);
    from.receive(b"ab");
    let fresh = Arc::new(Level::default());
    let mut into = Aux::new(sink(), fresh.clone());
    round_trip(&from, &mut into);
    assert!(
        fresh.0.load(Ordering::SeqCst),
        "a byte waits, its interrupt on"
    );
    assert_eq!(read(&mut into, 0x40), u32::from(b'a'));
    assert_eq!(read(&mut into, 0x5c), 0x5a);
}

#[test]
fn the_dma_engine_keeps_its_channels() {
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), 0x1_0000)]).unwrap();
    let lines = || {
        (0..11)
            .map(|_| Arc::new(Level::default()) as Arc<dyn IrqLine>)
            .collect()
    };
    let mut from = Dma::new(memory.clone(), 0x3fff_ffff, lines());
    write(&mut from, 0xff0, 0x7f5);
    write(&mut from, 0x104, 0x8000);
    write(&mut from, 0xb00, 0x1234);
    let mut into = Dma::new(memory, 0x3fff_ffff, lines());
    round_trip(&from, &mut into);
    assert_eq!(read(&mut into, 0xff0), 0x7f5);
}

#[test]
fn the_rng_and_the_register_files_keep_their_registers() {
    let mut from = Rng200::new();
    write(&mut from, 0x10, 0x4_0000);
    write(&mut from, 0x00, 1);
    let mut into = Rng200::new();
    round_trip(&from, &mut into);
    assert_eq!(read(&mut into, 0x10), 0x4_0000);

    let mut from = RegisterFile::new(Kind::Gpio, 0x100, regfile::GPIO_RESET);
    write(&mut from, 0x00, 0x249);
    let mut into = RegisterFile::new(Kind::Gpio, 0x100, regfile::GPIO_RESET);
    round_trip(&from, &mut into);
    assert_eq!(read(&mut into, 0x00), 0x249);
    assert_eq!(into.state_id(), "raspi/regfile-gpio");
    // A file of another size refuses.
    let mut small = RegisterFile::new(Kind::Gpio, 0x80, regfile::GPIO_RESET);
    assert!(small.restore_state(&from.save_state().unwrap()).is_err());
}

#[test]
fn the_mailbox_keeps_its_answers_and_its_channel() {
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), 0x1_0000)]).unwrap();
    let board = || BoardInfo {
        firmware_revision: 1,
        revision: property::revision_code(4096, 3, 0x13, 0),
        serial: 1,
        mac: [0; 6],
        arm_memory: (0, 0x3c00_0000),
        vc_memory: (0x3c00_0000, 0x0400_0000),
        cmdline: String::new(),
        clocks: property::PI4B_CLOCKS,
        dma_channels: 0x7f5,
        expander_outputs: property::PI4B_EXPANDER,
        power_off_pin: Some(5),
        rtc: false,
    };
    let line = Arc::new(Level::default());
    let mut from = Mailbox::new(
        memory.clone(),
        0x3fff_ffff,
        line.clone(),
        Property::new(board()),
    );
    // A request for the board's revision at 0x1000, its answer unread.
    let request: Vec<u8> = [32u32, 0, 0x0001_0002, 4, 0, 0, 0, 0]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    vm_memory::Bytes::write_slice(&memory, &request, GuestAddress(0x1000)).unwrap();
    write(&mut from, 0x1c, 1);
    write(&mut from, 0x20, 0x1008);
    assert!(line.0.load(Ordering::SeqCst));
    let fresh = Arc::new(Level::default());
    let mut into = Mailbox::new(memory, 0x3fff_ffff, fresh.clone(), Property::new(board()));
    round_trip(&from, &mut into);
    assert!(fresh.0.load(Ordering::SeqCst), "the answer waits");
    assert_eq!(read(&mut into, 0x00), 0x1008);
    assert!(!fresh.0.load(Ordering::SeqCst));
}

/// RG7 for B1 (card RC13): the MPHI keeps its registers and its interrupt.
#[test]
fn the_mphi_keeps_its_registers_and_raises_its_interrupt_again() {
    use super::mphi::Mphi;
    let line = Arc::new(Level::default());
    let mut from = Mphi::new(line.clone());
    write(&mut from, 0x4c, 0x55);
    write(&mut from, 0x2c, 1);
    assert!(line.0.load(Ordering::SeqCst));
    let fresh = Arc::new(Level::default());
    let mut into = Mphi::new(fresh.clone());
    round_trip(&from, &mut into);
    assert!(fresh.0.load(Ordering::SeqCst));
    assert_eq!(read(&mut into, 0x4c), 0x55 | 1 << 17);
}

/// RG7 for B1 (card RC13): the legacy controller keeps its enables, its
/// FIQ source and the levels of its inputs, and drives its IRQ again.
#[test]
fn the_legacy_controller_keeps_its_enables_and_drives_its_irq_again() {
    use crate::bcm2836::armctrl::ArmController;
    use parking_lot::Mutex;
    let (irq, fiq) = (Arc::new(Level::default()), Arc::new(Level::default()));
    let from = Arc::new(Mutex::new(ArmController::new(irq.clone(), fiq.clone())));
    // GPU interrupt 9 (the DWC2's) enabled and high; FIQ from GPU 57.
    write(&mut *from.lock(), 0x10, 1 << 9);
    write(&mut *from.lock(), 0x0c, 0x80 | 57);
    ArmController::gpu_line(&from, 9).set_level(true);
    assert!(irq.0.load(Ordering::SeqCst));
    let (irq2, fiq2) = (Arc::new(Level::default()), Arc::new(Level::default()));
    let mut into = ArmController::new(irq2.clone(), fiq2.clone());
    round_trip(&*from.lock(), &mut into);
    assert!(irq2.0.load(Ordering::SeqCst));
    assert!(!fiq2.0.load(Ordering::SeqCst));
    assert_eq!(read(&mut into, 0x04), 1 << 9);
    assert_eq!(read(&mut into, 0x0c), 0x80 | 57);
}

/// RG7 for B1 (card RC13): the ARM-local controller keeps its routes, the
/// mailboxes that carry the IPIs and its local timer, and drives each
/// core's lines again.
#[test]
fn the_local_controller_keeps_its_mailboxes_and_timer_and_drives_the_cores() {
    use crate::bcm2836::local::{CoreLines, LocalController};
    let clock = Arc::new(TestClock::default());
    let lines = |levels: &[Arc<Level>]| -> Vec<CoreLines> {
        (0..4)
            .map(|n| CoreLines {
                irq: levels[2 * n].clone(),
                fiq: levels[2 * n + 1].clone(),
            })
            .collect()
    };
    let levels: Vec<Arc<Level>> = (0..8).map(|_| Default::default()).collect();
    let mut from = LocalController::new(clock.clone(), lines(&levels));
    // Mailbox 0 of core 1 raises its IRQ (an IPI); the local timer runs.
    write(&mut from, 0x54, 0x1);
    write(&mut from, 0x90, 0x2);
    write(&mut from, 0x34, 1 << 28 | 1 << 29 | 1000);
    clock.0.store(30_000, Ordering::SeqCst);
    assert!(levels[2].0.load(Ordering::SeqCst));
    let fresh: Vec<Arc<Level>> = (0..8).map(|_| Default::default()).collect();
    let mut into = LocalController::new(clock.clone(), lines(&fresh));
    round_trip(&from, &mut into);
    assert!(fresh[2].0.load(Ordering::SeqCst), "core 1's IRQ");
    assert!(!fresh[0].0.load(Ordering::SeqCst), "core 0's IRQ");
    assert_eq!(read(&mut into, 0xd0), 0x2);
    assert_eq!(
        read(&mut into, 0x34) & 0x3fff_ffff,
        1 << 28 | 1 << 29 | 1000
    );
    // The timer goes on from its start: 1000 counts at 38.4 MHz have run
    // out, so the flag is up and routed to core 0.
    into.tick();
    assert_ne!(read(&mut into, 0x34) & 1 << 31, 0);
    assert!(fresh[0].0.load(Ordering::SeqCst));
}
