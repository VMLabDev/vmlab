use std::sync::{Arc, Mutex};

use vm_memory::{Bytes, GuestAddress};

use crate::{BusDevice, GuestMemory, MsiMessage, MsiSink, PciDevice, Snapshot};

use super::{PointerEvent, XhciController, ring::Trb};

mod audio;
mod clocks;

#[derive(Default)]
struct Interrupts(Mutex<Vec<MsiMessage>>);
impl MsiSink for Interrupts {
    fn signal(&self, message: MsiMessage) {
        self.0.lock().unwrap().push(message);
    }
}

struct Driver {
    hc: XhciController,
    mem: GuestMemory,
    irq: Arc<Interrupts>,
    command: u64,
    event: u64,
    control: u64,
    interrupt: u64,
    slot: u32,
}

#[test]
fn event_ring_setup_does_not_dma_before_the_table_base_is_programmed() {
    let mut driver = Driver::new();
    driver.hc.config_write(1, 0, &6u16.to_le_bytes());
    driver.write(0x40, 2);
    driver.write(0x1028, 1);
    driver.write(0x1038, 0x3008);
    assert_eq!(
        driver.read(0x44) & 0x1000,
        0,
        "halted event-ring configuration caused HCE"
    );
    driver.mem64(0x2000, 0x3000);
    driver.mem32(0x2008, 16);
    driver.write(0x1030, 0x2000);
    driver.write(0x1034, 0);
    driver.write(0x103c, 0);
    driver.write(0x40, 5);
    assert_eq!(
        driver.read(0x44) & 0x1001,
        0,
        "configured controller did not run"
    );
}

impl Driver {
    fn new() -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x100000)]).unwrap();
        Self::with_memory(mem)
    }
    fn with_memory(mem: GuestMemory) -> Self {
        let irq = Arc::new(Interrupts::default());
        let hc = XhciController::new("xhci0", mem.clone(), irq.clone(), None);
        Self {
            hc,
            mem,
            irq,
            command: 0x1000,
            event: 0x3000,
            control: 0x7000,
            interrupt: 0x8000,
            slot: 0,
        }
    }
    fn write(&mut self, off: u64, v: u32) {
        self.hc.bar_write(0, off, &v.to_le_bytes());
    }
    fn read(&mut self, off: u64) -> u32 {
        let mut b = [0; 4];
        self.hc.bar_read(0, off, &mut b);
        u32::from_le_bytes(b)
    }
    fn mem32(&self, addr: u64, value: u32) {
        self.mem
            .write_slice(&value.to_le_bytes(), GuestAddress(addr))
            .unwrap();
    }
    fn mem64(&self, addr: u64, value: u64) {
        self.mem
            .write_slice(&value.to_le_bytes(), GuestAddress(addr))
            .unwrap();
    }
    fn trb(&self, addr: u64, p: u64, status: u32, ctrl: u32) {
        Trb {
            parameter: p,
            status,
            control: ctrl | 1,
        }
        .write(&self.mem, addr)
        .unwrap();
    }
    fn start(&mut self) {
        self.hc.config_write(1, 0, &6u16.to_le_bytes());
        self.write(0x40, 2);
        assert_eq!(self.read(0x40), 0);
        assert_eq!(self.read(0x44), 1);
        self.hc.config_write(0x90 / 4, 3, &[0x80]);
        self.write(0x3000, 0xfee00000);
        self.write(0x3008, 0x40);
        self.write(0x300c, 0);
        self.mem64(0x2000, 0x3000);
        self.mem32(0x2008, 256);
        self.write(0x1028, 1);
        self.write(0x1030, 0x2000);
        self.write(0x1038, 0x3000);
        self.write(0x1020, 2);
        self.write(0x58, 0x1001);
        self.write(0x70, 0x4000);
        self.write(0x78, 64);
        self.write(0x40, 5);
        assert_eq!(self.read(0x44) & 1, 0);
    }
    fn event(&mut self, kind: u32) -> Trb {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while kind == 32 && Trb::read(&self.mem, self.event).unwrap().control & 1 == 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "transfer event timed out"
            );
            std::thread::sleep(std::time::Duration::from_micros(125));
            self.hc.poll();
        }
        let t = Trb::read(&self.mem, self.event).unwrap();
        assert_eq!(t.control & 1, 1, "event missing at {:#x}", self.event);
        assert_eq!(t.kind(), kind);
        self.event += 16;
        self.write(0x1020, 3);
        self.write(0x44, 8);
        self.write(0x1038, self.event as u32 | 8);
        t
    }
    fn command(&mut self, kind: u32, p: u64, flags: u32) -> Trb {
        self.trb(self.command, p, 0, (kind << 10) | flags);
        self.command += 16;
        self.write(0x2000, 0);
        self.event(33)
    }
    fn enumerate(&mut self) {
        self.start();
        self.write(0x480, 0x210);
        assert_eq!(self.event(34).parameter, 5 << 24);
        let t = self.command(9, 0, 0);
        assert_eq!(t.status >> 24, 1);
        self.slot = t.control >> 24;
        self.mem64(0x4000 + u64::from(self.slot) * 8, 0x5000);
        self.mem32(0x6004, 3);
        self.mem32(0x6020, (3 << 20) | (1 << 27));
        self.mem32(0x6024, 5 << 16);
        self.mem32(0x6044, (4 << 3) | (64 << 16));
        self.mem64(0x6048, 0x7001);
        assert_eq!(self.command(11, 0x6000, self.slot << 24).status >> 24, 1);
        let mut ctx = [0; 16];
        self.mem.read_slice(&mut ctx, GuestAddress(0x5000)).unwrap();
        assert_eq!(
            u32::from_le_bytes(ctx[12..].try_into().unwrap()),
            (2 << 27) | self.slot
        );
    }
    fn control(&mut self, setup: [u8; 8], buffer_len: u32) -> Vec<Trb> {
        let data = setup[0] & 0x80 != 0;
        self.trb(
            self.control,
            u64::from_le_bytes(setup),
            8,
            (2 << 10)
                | 64
                | if buffer_len > 0 {
                    if data { 3 << 16 } else { 2 << 16 }
                } else {
                    0
                },
        );
        self.control += 16;
        if buffer_len > 0 {
            self.trb(
                self.control,
                0x9000,
                buffer_len,
                (3 << 10) | 4 | if data { 1 << 16 } else { 0 },
            );
            self.control += 16;
        }
        self.trb(
            self.control,
            0,
            0,
            (4 << 10) | 32 | if data { 0 } else { 1 << 16 },
        );
        self.control += 16;
        self.write(0x2000 + u64::from(self.slot) * 4, 1);
        let mut events = Vec::new();
        if data && buffer_len > u32::from(u16::from_le_bytes([setup[6], setup[7]])) {
            events.push(self.event(32));
        }
        events.push(self.event(32));
        events
    }
    fn configure(&mut self) {
        self.control([0, 9, 1, 0, 0, 0, 0, 0], 0);
        self.mem32(0x6000, 0);
        self.mem32(0x6004, 9);
        self.mem32(0x6020, (3 << 20) | (3 << 27));
        self.mem32(0x6084, (7 << 3) | (8 << 16));
        self.mem64(0x6088, 0x8001);
        assert_eq!(self.command(12, 0x6000, self.slot << 24).status >> 24, 1);
    }
    fn queue_report(&mut self) {
        self.trb(self.interrupt, 0xa000, 8, (1 << 10) | 32 | 4);
        self.interrupt += 16;
        self.write(0x2000 + u64::from(self.slot) * 4, 3);
    }
    fn report(&self) -> [u8; 6] {
        let mut b = [0; 6];
        self.mem.read_slice(&mut b, GuestAddress(0xa000)).unwrap();
        b
    }
}

#[test]
fn event_data_td_completes_without_requesting_a_usb_report() {
    let mut d = Driver::new();
    d.hc.detach(5).unwrap();
    d.hc.attach(5, Box::new(super::Keyboard::new("test-keyboard")))
        .unwrap();
    d.enumerate();
    d.configure();
    d.trb(0x8000, 0xfeed, 0, (7 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    let event = Trb::read(&d.mem, d.event).unwrap();
    assert_eq!(event.kind(), 32, "Event Data TD waited for a USB report");
    assert_eq!(event.parameter, 0xfeed);
    assert_eq!(event.status, 1 << 24);
    assert_ne!(event.control & 4, 0);
    d.event(32);
    d.hc.inject_key("a", true).unwrap();
    d.trb(0x8010, 0xa000, 8, (1 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    assert_eq!(d.event(32).parameter, 0x8010);
    assert_eq!(d.report()[2], 4);
}

/// The firmware's USB stack (EDK2 XhciDxe, UsbBusDxe and UsbKbDxe, which
/// OpenCore's picker reads through): it resets the controller, enables no
/// interrupt, enumerates a root port only when the port reports a change,
/// selects the boot protocol and reads the event ring on a timer.
#[test]
fn boot_protocol_report_reaches_a_polling_driver_after_controller_reset() {
    let mut d = Driver::new();
    d.hc.detach(5).unwrap();
    d.hc.attach(5, Box::new(super::Keyboard::new("test-keyboard")))
        .unwrap();
    d.hc.config_write(1, 0, &6u16.to_le_bytes());
    d.write(0x40, 2);
    d.mem64(0x2000, 0x3000);
    d.mem32(0x2008, 256);
    d.write(0x1028, 1);
    d.write(0x1030, 0x2000);
    d.write(0x1038, 0x3000);
    d.write(0x58, 0x1001);
    d.write(0x70, 0x4000);
    d.write(0x78, 64);
    d.write(0x40, 1);
    let port = d.read(0x480);
    assert_eq!(port & 1, 1, "the keyboard is connected");
    assert_ne!(
        port & (1 << 17),
        0,
        "a reset controller reports its connected device as a connect change"
    );
    // Clear the change, reset the port, and clear the reset change.
    d.write(0x480, (port & 0x0e00_c3e0) | (1 << 17));
    assert_eq!(d.read(0x480) & (1 << 17), 0);
    d.write(0x480, (port & 0x0e00_c3e0) | 0x10);
    let port = d.read(0x480);
    assert_eq!(
        port & 0x20_0003,
        0x20_0003,
        "the port reset enabled the port"
    );
    d.write(0x480, (port & 0x0e00_c3e0) | (1 << 21));
    assert_eq!(d.event(34).parameter, 5 << 24);
    let t = d.command(9, 0, 0);
    assert_eq!(t.status >> 24, 1);
    d.slot = t.control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 5 << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
    // Interface descriptor: a boot-interface keyboard.
    d.control([0x80, 6, 0, 2, 0, 0, 34, 0], 34);
    let mut config = [0; 34];
    d.mem.read_slice(&mut config, GuestAddress(0x9000)).unwrap();
    assert_eq!(&config[14..17], &[3, 1, 1]);
    d.configure();
    // GET_PROTOCOL reports the report protocol; SET_PROTOCOL selects boot.
    d.control([0xa1, 3, 0, 0, 0, 0, 1, 0], 1);
    let mut protocol = [0xff; 1];
    d.mem
        .read_slice(&mut protocol, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(protocol, [1]);
    assert_eq!(
        d.control([0x21, 11, 0, 0, 0, 0, 0, 0], 0)[0].status >> 24,
        1
    );
    d.control([0xa1, 3, 0, 0, 0, 0, 1, 0], 1);
    d.mem
        .read_slice(&mut protocol, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(protocol, [0]);
    // SET_IDLE(0), then the keyboard LEDs.
    assert_eq!(
        d.control([0x21, 10, 0, 0, 0, 0, 0, 0], 0)[0].status >> 24,
        1
    );
    d.mem.write_slice(&[0], GuestAddress(0x9000)).unwrap();
    assert_eq!(d.control([0x21, 9, 0, 2, 0, 0, 1, 0], 1)[0].status >> 24, 1);
    // The asynchronous interrupt transfer the driver leaves queued.
    d.trb(0x8000, 0xa000, 8, (1 << 10) | 32 | 4);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    assert_eq!(Trb::read(&d.mem, d.event).unwrap().control, 0);
    d.hc.inject_key("down", true).unwrap();
    let event = d.event(32);
    assert_eq!(event.parameter, 0x8000);
    assert_eq!(event.status, 1 << 24);
    let mut report = [0xff; 8];
    d.mem.read_slice(&mut report, GuestAddress(0xa000)).unwrap();
    assert_eq!(report, [0, 0, 81, 0, 0, 0, 0, 0]);
    d.hc.inject_key("down", false).unwrap();
    d.trb(0x8010, 0xa000, 8, (1 << 10) | 32 | 4);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    assert_eq!(d.event(32).parameter, 0x8010);
    d.mem.read_slice(&mut report, GuestAddress(0xa000)).unwrap();
    assert_eq!(report, [0; 8]);
    assert!(
        d.irq.0.lock().unwrap().is_empty(),
        "the polling driver enabled no interrupt"
    );
    // A machine reset leaves the same connect change for the next boot.
    crate::Resettable::reset(&mut d.hc).unwrap();
    assert_eq!(d.read(0x480) & 0x2_0001, 0x2_0001);
}

#[test]
fn interrupt_keyboard_reports_wait_for_the_endpoint_service_interval() {
    let mut d = Driver::new();
    d.hc.detach(5).unwrap();
    d.hc.attach(5, Box::new(super::Keyboard::new("test-keyboard")))
        .unwrap();
    d.enumerate();
    d.mem32(0x6080, 9 << 16);
    d.configure();
    d.hc.inject_key("a", true).unwrap();
    d.hc.inject_key("a", false).unwrap();
    d.trb(0x8000, 0xa000, 8, (1 << 10) | 32);
    d.trb(0x8010, 0xa100, 8, (1 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    assert_eq!(d.event(32).parameter, 0x8000);
    assert_eq!(d.report()[2], 4);
    assert_eq!(
        Trb::read(&d.mem, d.event).unwrap().control,
        0,
        "two interrupt reports completed in one service interval"
    );
    let state = d.hc.save_state().unwrap();
    d.hc.restore_state(&state).unwrap();
    d.hc.poll();
    assert_eq!(Trb::read(&d.mem, d.event).unwrap().control, 0);
    std::thread::sleep(std::time::Duration::from_millis(80));
    d.hc.poll();
    assert_eq!(d.event(32).parameter, 0x8010);
    let mut released = [1; 8];
    d.mem
        .read_slice(&mut released, GuestAddress(0xa100))
        .unwrap();
    assert_eq!(released, [0; 8]);
}

#[test]
fn p4_enumerate_descriptors_and_receive_tablet_input() {
    let mut d = Driver::new();
    d.enumerate();
    d.control([0x80, 6, 0, 1, 0, 0, 18, 0], 18);
    let mut descriptor = [0; 18];
    d.mem
        .read_slice(&mut descriptor, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(&descriptor[8..12], &[0x27, 6, 1, 0]);
    d.control([0x81, 6, 0, 0x22, 0, 0, 74, 0], 74);
    let mut report_desc = [0; 74];
    d.mem
        .read_slice(&mut report_desc, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(report_desc, super::TABLET_REPORT_DESCRIPTOR);
    d.configure();
    d.queue_report();
    assert_eq!(
        Trb::read(&d.mem, d.event).unwrap().control,
        0,
        "NAK must not complete the queued report"
    );
    d.hc.inject_pointer(PointerEvent {
        x: 32767,
        y: 1234,
        buttons: 0x19,
        wheel: -3,
    })
    .unwrap();
    let event = d.event(32);
    assert_eq!(event.status >> 24, 13);
    assert_eq!(event.status & 0xff_ffff, 2);
    assert_eq!((event.control >> 16) & 31, 3);
    assert_eq!(d.report(), [0x19, 255, 127, 0xd2, 4, 253]);
    let irq = d.irq.0.lock().unwrap();
    assert!(irq.len() >= 5);
    assert!(
        irq.iter()
            .all(|m| m.address == 0xfee00000 && m.data == 0x40)
    );
}

#[test]
fn windows_control_data_event_completes_before_the_status_stage_is_queued() {
    let mut d = Driver::new();
    d.enumerate();
    // Windows ends Setup+Data with Event Data, then queues Status after its event.
    d.trb(
        0x7000,
        u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 64, 0]),
        8,
        0x30840,
    );
    d.trb(0x7010, 0x9000, 64, 0x10c12);
    d.trb(0x7020, 0xfeed, 0, (7 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 1);
    let event = d.event(32);
    assert_eq!(event.status >> 24, 1, "Windows descriptor TD was rejected");
    assert_eq!(event.control & 4, 4);
    assert_eq!(event.parameter, 0xfeed);
    assert_eq!(event.status & 0xff_ffff, 18);
    let mut descriptor = [0; 18];
    d.mem
        .read_slice(&mut descriptor, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(&descriptor[8..12], &[0x27, 6, 1, 0]);
    let snapshot = d.hc.save_state().unwrap();
    d.hc.restore_state(&snapshot).unwrap();
    d.trb(0x7030, 0, 0, (4 << 10) | 16);
    d.trb(0x7040, 0xbeef, 0, (7 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 1);
    let event = d.event(32);
    assert_eq!(event.status >> 24, 1);
    assert_eq!(event.parameter, 0xbeef);
    assert_eq!(event.status & 0xff_ffff, 0);
}

#[test]
fn pcie_device_control_matches_qtest_read_only_bits() {
    let mut d = Driver::new();
    for value in [0x100u32, 0xffff] {
        d.hc.config_write(0xa8 / 4, 0, &value.to_le_bytes());
        assert_eq!(d.hc.config_read(0xa8 / 4), 0);
    }
}

#[test]
fn pci_identity_bar_probe_and_readonly_registers() {
    let mut d = Driver::new();
    assert_eq!(d.hc.config_read(0), 0x000d1b36);
    assert_eq!(d.hc.config_read(2), 0x0c033001);
    assert_eq!(d.hc.config_read(11), 0x11001af4);
    d.hc.config_write(4, 0, &u32::MAX.to_le_bytes());
    assert_eq!(d.hc.config_read(4), 0xffffc004);
    d.hc.config_write(5, 0, &u32::MAX.to_le_bytes());
    assert_eq!(d.hc.config_read(5), u32::MAX);
    d.write(0, 0);
    assert_eq!(d.read(0), 0x01000040);
    assert_eq!(d.read(4), (8 << 24) | (16 << 8) | 64);
    assert_eq!((d.hc.config_read(0x90 / 4) >> 16) & 0x7ff, 15);
    assert_eq!(d.hc.config_read(0x100 / 4), 0);
    assert_eq!(d.hc.config_read(0xffc / 4), 0);
    assert_eq!(d.hc.config_read(0x1000 / 4), u32::MAX);
    d.hc.config_write(1, 0, &0x0107u16.to_le_bytes());
    assert_eq!(d.hc.config_read(1) & 0x0107, 0x0107);
    assert_eq!(d.read(0x28), 0x405);
    assert_eq!(d.read(0x38), 0x401);
    d.hc.write(u64::MAX, &[1; 16]);
    let mut bytes = [0; 8];
    d.hc.read(u64::MAX, &mut bytes);
    assert_eq!(bytes, [0; 8]);
}

#[test]
fn snapshot_restores_queued_input_and_pending_interrupt_transfer() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.hc.inject_pointer(PointerEvent {
        x: 10,
        y: 20,
        buttons: 1,
        wheel: 2,
    })
    .unwrap();
    let state = d.hc.save_state().unwrap();
    let ram = {
        let mut b = vec![0; 0x100000];
        d.mem.read_slice(&mut b, GuestAddress(0)).unwrap();
        b
    };
    let command = d.command;
    let event = d.event;
    let control = d.control;
    let interrupt = d.interrupt;
    d.queue_report();
    d.event(32);
    assert_eq!(d.report(), [1, 10, 0, 20, 0, 2]);
    d.hc.inject_pointer(PointerEvent::default()).unwrap();
    d.mem.write_slice(&ram, GuestAddress(0)).unwrap();
    d.hc.restore_state(&state).unwrap();
    d.command = command;
    d.event = event;
    d.control = control;
    d.interrupt = interrupt;
    d.queue_report();
    d.event(32);
    assert_eq!(d.report(), [1, 10, 0, 20, 0, 2]);
    d.queue_report();
    let state = d.hc.save_state().unwrap();
    d.hc.restore_state(&state).unwrap();
    d.hc.inject_pointer(PointerEvent {
        x: 21,
        ..PointerEvent::default()
    })
    .unwrap();
    d.event(32);
    assert_eq!(d.report(), [0, 21, 0, 0, 0, 0]);
    assert!(d.hc.restore_state(&state[..state.len() - 1]).is_err());
}

#[test]
fn msix_masks_latch_pba_and_unmask_sends_once() {
    let mut d = Driver::new();
    d.start();
    d.write(0x300c, 1);
    d.trb(d.command, 0, 0, 23 << 10);
    d.command += 16;
    d.write(0x2000, 0);
    assert!(d.irq.0.lock().unwrap().is_empty());
    assert_eq!(d.read(0x3800), 1);
    d.write(0x300c, 0);
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    assert_eq!(d.read(0x3800), 0);
    d.write(0x300c, 0);
    d.hc.poll();
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    d.event(33);
    d.hc.config_write(0x90 / 4, 3, &[0xc0]);
    d.trb(d.command, 0, 0, 23 << 10);
    d.command += 16;
    d.write(0x2000, 0);
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    assert_eq!(d.read(0x3800), 1);
    let snapshot = d.hc.save_state().unwrap();
    d.hc.restore_state(&snapshot).unwrap();
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    d.hc.config_write(0x90 / 4, 3, &[0x80]);
    assert_eq!(d.irq.0.lock().unwrap().len(), 2);
    d.event(33);
    d.write(0x40, 2);
    assert_eq!(
        d.read(0x3000),
        0xfee00000,
        "HC reset must preserve the PCI MSI-X table"
    );
}

#[test]
fn command_links_toggle_cycle_and_ignore_unowned_trbs() {
    let mut d = Driver::new();
    d.start();
    d.trb(0x1000, 0, 0, 23 << 10);
    d.trb(0x1010, 0x1100, 0, (6 << 10) | 2);
    Trb {
        parameter: 0,
        status: 0,
        control: 23 << 10,
    }
    .write(&d.mem, 0x1100)
    .unwrap();
    d.trb(0x1110, 0, 0, 23 << 10);
    d.write(0x2000, 0);
    assert_eq!(d.event(33).parameter, 0x1000);
    assert_eq!(d.event(33).parameter, 0x1100);
    assert_eq!(Trb::read(&d.mem, d.event).unwrap().control, 0);
    d.write(0x40, 0);
    let mut d = Driver::new();
    d.start();
    Trb {
        parameter: 0,
        status: 0,
        control: 23 << 10,
    }
    .write(&d.mem, 0x1000)
    .unwrap();
    d.write(0x2000, 0);
    assert_eq!(Trb::read(&d.mem, 0x3000).unwrap().control, 0);
}

#[test]
fn event_ring_wraps_segments_and_preserves_ownership_when_full() {
    let mut d = Driver::new();
    d.start();
    d.mem32(0x2008, 16);
    d.mem64(0x2010, 0x3400);
    d.mem32(0x2018, 16);
    d.write(0x1028, 2);
    d.write(0x1030, 0x2000);
    for n in 0..40 {
        d.trb(0x1000 + n * 16, 0, 0, 23 << 10);
    }
    d.write(0x2000, 0);
    assert_eq!(
        Trb::read(&d.mem, 0x34f0).unwrap().control,
        0,
        "full ring must leave its reserved entry untouched"
    );
    for n in 0..40u64 {
        let index = n % 32;
        let addr = if index < 16 {
            0x3000 + index * 16
        } else {
            0x3400 + (index - 16) * 16
        };
        let t = Trb::read(&d.mem, addr).unwrap();
        assert_eq!(t.kind(), 33);
        assert_eq!(t.control & 1, u32::from(n < 32));
        assert_eq!(t.parameter, 0x1000 + n * 16);
        let next = (index + 1) % 32;
        let ptr = if next < 16 {
            0x3000 + next * 16
        } else {
            0x3400 + (next - 16) * 16
        };
        d.write(0x1020, 3);
        d.write(0x1038, ptr as u32 | 8);
        d.hc.poll();
    }
}

#[test]
fn scatter_gather_link_and_event_data_deliver_one_report() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.trb(0x8000, 0xa000, 2, (1 << 10) | 16);
    d.trb(0x8010, 0x8100, 0, 6 << 10);
    d.trb(0x8100, 0xb000, 4, (1 << 10) | 16);
    d.trb(0x8110, 0x123456789abcdef0, 0, (7 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    d.hc.inject_pointer(PointerEvent {
        x: 0x1234,
        y: 0x5678,
        buttons: 2,
        wheel: 3,
    })
    .unwrap();
    let t = d.event(32);
    assert_eq!(t.status, (1 << 24) | 6);
    assert_eq!(t.control & 4, 4);
    assert_eq!(t.parameter, 0x123456789abcdef0);
    let mut first = [0; 2];
    let mut second = [0; 4];
    d.mem.read_slice(&mut first, GuestAddress(0xa000)).unwrap();
    d.mem.read_slice(&mut second, GuestAddress(0xb000)).unwrap();
    assert_eq!(first, [2, 0x34]);
    assert_eq!(second, [0x12, 0x78, 0x56, 3]);
}

#[test]
fn disabled_root_port_blocks_a_pending_transfer() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.queue_report();
    d.write(0x480, 2);
    d.hc.inject_pointer(PointerEvent {
        x: 42,
        y: 0,
        buttons: 1,
        wheel: 0,
    })
    .unwrap();
    assert_eq!(d.event(32).status >> 24, 6);
}

#[test]
fn pending_transfer_cannot_follow_a_reused_root_port() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.queue_report();
    // Replace the tablet between polls while its interrupt TD is NAKed.
    d.hc.detach(5).unwrap();
    let transfers = Arc::new(Mutex::new(Vec::new()));
    d.hc.attach(
        5,
        Box::new(Recorder {
            transfers: transfers.clone(),
            dropped: Arc::default(),
        }),
    )
    .unwrap();
    d.write(0x480, 0x210);
    for _ in 0..3 {
        assert_eq!(d.event(34).parameter, 5 << 24);
    }
    assert_ne!(d.read(0x480) & 2, 0);
    assert_eq!(d.event(32).status >> 24, 6);
    assert!(transfers.lock().unwrap().is_empty());
    assert_eq!(address_behind(&mut d, 5, 0, 0xb000, 0xc000), 1);
}

#[test]
fn controller_reset_clears_tablet_configuration_and_reports() {
    use super::{SetupPacket, UsbTransfer};

    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.hc.inject_pointer(PointerEvent {
        x: 42,
        y: 0,
        buttons: 1,
        wheel: 0,
    })
    .unwrap();
    d.write(0x40, 2);
    // Inspect the device before a port reset can clear its state.
    let mut tablet = d.hc.detach(5).unwrap();
    let get = SetupPacket::from_bytes([0x80, 8, 0, 0, 0, 0, 1, 0]);
    assert_eq!(tablet.control(get, &[]), UsbTransfer::Ack(vec![0]));
    let set = SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]);
    assert_eq!(tablet.control(set, &[]), UsbTransfer::Ack(vec![]));
    assert_eq!(tablet.transfer(0x81, &[], 8), UsbTransfer::Nak);
}

#[test]
fn address_device_rejects_addressed_and_configured_slots() {
    let mut d = Driver::new();
    d.enumerate();
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 19);
    d.configure();
    d.mem32(0x6004, 3);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 19);
}

#[test]
fn stall_reset_endpoint_set_dequeue_stop_and_deconfigure() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.control([0x80, 0xff, 0, 0, 0, 0, 0, 0], 0);
    // The unknown request stalls EP0 and reports the offending Setup TRB.
    let state = d.mem.read_obj::<u32>(GuestAddress(0x5020)).unwrap();
    assert_eq!(u32::from_le(state) & 7, 2);
    assert_eq!(
        d.command(15, 0, (d.slot << 24) | (1 << 16)).status >> 24,
        19
    );
    assert_eq!(d.command(14, 0, (d.slot << 24) | (1 << 16)).status >> 24, 1);
    assert_eq!(
        d.command(16, d.control | 1, (d.slot << 24) | (1 << 16))
            .status
            >> 24,
        1
    );
    d.control([0x80, 8, 0, 0, 0, 0, 1, 0], 1);
    assert_eq!(d.command(15, 0, (d.slot << 24) | (3 << 16)).status >> 24, 1);
    assert_eq!(
        d.command(16, 0x8201, (d.slot << 24) | (3 << 16)).status >> 24,
        1
    );
    assert_eq!(
        d.command(12, u64::MAX, (d.slot << 24) | 0x200).status >> 24,
        1,
        "deconfigure ignores the input pointer"
    );
    assert_eq!(d.command(10, 0, d.slot << 24).status >> 24, 1);
    assert_eq!(d.command(17, 0, d.slot << 24).status >> 24, 11);
}

#[test]
fn invalid_dma_and_cyclic_links_halt_without_host_panics() {
    let mut d = Driver::new();
    d.start();
    d.write(0x40, 0);
    d.write(0x58, 0xfffff001);
    d.write(0x40, 5);
    d.write(0x2000, 0);
    assert_ne!(d.read(0x44) & 0x1001, 0);
    assert_eq!(d.read(0x40) & 1, 0);
    d.write(0x40, 2);
    assert_eq!(d.read(0x44), 1);
    let mut d = Driver::new();
    d.start();
    d.trb(0x1000, 0x1000, 0, 6 << 10);
    d.write(0x2000, 0);
    assert_ne!(d.read(0x44) & 0x1000, 0);
}

#[test]
fn slot_limit_bad_commands_and_snapshot_topology_are_rejected() {
    let mut d = Driver::new();
    d.start();
    d.write(0x78, 1);
    assert_eq!(d.command(9, 0, 0).status >> 24, 1);
    assert_eq!(d.command(9, 0, 0).status >> 24, 9);
    assert_eq!(d.command(10, 0, 65 << 24).status >> 24, 11);
    assert_eq!(d.command(63, 0, 1 << 24).status >> 24, 5);
    let state = d.hc.save_state().unwrap();
    let tablet = d.hc.detach(5).unwrap();
    assert!(d.hc.restore_state(&state).is_err());
    assert!(d.hc.attach(1, Box::new(super::Tablet::default())).is_err());
    d.hc.attach(5, tablet).unwrap();
    d.hc.restore_state(&state).unwrap();
    assert!(d.hc.detach(0).is_err());
    assert!(d.hc.detach(9).is_err());
}

#[test]
fn command_and_event_dma_above_four_gib() {
    let high = 1u64 << 32;
    let mem =
        GuestMemory::from_ranges(&[(GuestAddress(0), 0x100000), (GuestAddress(high), 0x100000)])
            .unwrap();
    let mut d = Driver::with_memory(mem);
    d.start();
    d.command += high;
    d.event += high;
    d.mem64(high + 0x2000, high + 0x3000);
    d.mem32(high + 0x2008, 256);
    d.write(0x1030, 0x2000);
    d.write(0x1034, 1);
    d.write(0x103c, 1);
    d.write(0x1038, 0x3000);
    d.write(0x58, 0x1001);
    d.write(0x5c, 1);
    let event = d.command(9, 0, 0);
    assert_eq!(event.parameter, high + 0x1000);
    assert_eq!(event.status >> 24, 1);
    d.write(0x70, 0x4000);
    d.write(0x74, 1);
    d.mem64(high + 0x4008, high + 0x5000);
    d.mem32(high + 0x6004, 3);
    d.mem32(high + 0x6020, (3 << 20) | (1 << 27));
    d.mem32(high + 0x6024, 5 << 16);
    d.mem32(high + 0x6044, (4 << 3) | (64 << 16));
    d.mem64(high + 0x6048, high + 0x7001);
    d.write(0x480, 0x210);
    d.event(34);
    assert_eq!(d.command(11, high + 0x6000, 1 << 24).status >> 24, 1);
    let ctx = d.mem.read_obj::<u32>(GuestAddress(high + 0x500c)).unwrap();
    assert_eq!(u32::from_le(ctx), (2 << 27) | 1);
    d.trb(
        high + 0x7000,
        u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 18, 0]),
        8,
        (2 << 10) | 64 | (3 << 16),
    );
    d.trb(high + 0x7010, high + 0x9000, 18, (3 << 10) | (1 << 16));
    d.trb(high + 0x7020, 0, 0, (4 << 10) | 32);
    d.write(0x2004, 1);
    assert_eq!(d.event(32).status >> 24, 1);
    let mut bytes = [0; 18];
    d.mem
        .read_slice(&mut bytes, GuestAddress(high + 0x9000))
        .unwrap();
    assert_eq!(&bytes[8..12], &[0x27, 6, 1, 0]);
}

#[test]
fn stopped_nak_reports_transfer_before_command_completion() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.queue_report();
    d.trb(d.command, 0, 0, (15 << 10) | (d.slot << 24) | (3 << 16));
    d.command += 16;
    d.write(0x2000, 0);
    let stopped = d.event(32);
    assert_eq!(stopped.status >> 24, 26);
    assert_eq!(stopped.parameter, 0x8000);
    assert_eq!(d.event(33).status >> 24, 1);
    assert_eq!(
        d.command(16, 0x8101, (d.slot << 24) | (3 << 16)).status >> 24,
        1
    );
    d.trb(0x8100, 0xa000, 6, (1 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    d.hc.inject_pointer(PointerEvent {
        x: 42,
        ..PointerEvent::default()
    })
    .unwrap();
    assert_eq!(d.event(32).status >> 24, 1);
    assert_eq!(d.report(), [0, 42, 0, 0, 0, 0]);
}

#[test]
fn truncated_snapshot_is_atomic_and_reset_clears_controller_state() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.write(0x40, 0);
    let snapshot = d.hc.save_state().unwrap();
    for len in [0, 1, 7, 8, 15, 16, 100, 2000, snapshot.len() - 1] {
        assert!(d.hc.restore_state(&snapshot[..len]).is_err());
        assert_eq!(d.hc.save_state().unwrap(), snapshot);
    }
    d.write(0x40, 2);
    assert_eq!(d.read(0x78), 0);
    assert_eq!(d.read(0x58), 0);
    assert_eq!(d.read(0x1030), 0);
    assert_eq!(d.read(0x1020), 0);
}

#[test]
fn system_reset_clears_pci_slots_and_msix_and_keeps_the_tablet() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    d.hc.config_write(1, 0, &7u16.to_le_bytes());
    crate::Resettable::reset(&mut d.hc).unwrap();
    assert_eq!(d.hc.config_read(1) & 0xffff, 0);
    assert_eq!(d.read(0x78), 0);
    assert_eq!(d.read(0x1020), 0);
    assert!(!d.hc.port_free(super::TABLET_PORT));
    assert_eq!(d.read(0x300c), 1);
}

#[test]
fn tablet_motion_burst_preserves_button_wheel_edges_and_final_position() {
    use super::{SetupPacket, Tablet, UsbDevice, UsbTransfer};
    let mut tablet = Tablet::default();
    tablet.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    let mut expected = Vec::new();
    for group in 0..20 {
        for offset in 0..1000 {
            tablet
                .inject_pointer(PointerEvent {
                    x: group * 1000 + offset,
                    y: offset,
                    ..PointerEvent::default()
                })
                .unwrap();
        }
        let x = group * 1000 + 999;
        for (buttons, wheel) in [(1, 0), (1, 1), (0, 0), (0, -1)] {
            tablet
                .inject_pointer(PointerEvent {
                    x,
                    y: 999,
                    buttons,
                    wheel,
                })
                .unwrap();
            expected.push((buttons, x, 999, wheel));
        }
    }
    tablet
        .inject_pointer(PointerEvent {
            x: 32767,
            y: 12345,
            ..PointerEvent::default()
        })
        .unwrap();
    let snapshot = tablet.save_state().unwrap();
    tablet.restore_state(&snapshot).unwrap();
    let mut observed = Vec::new();
    let mut buttons = 0;
    let mut final_position = (0, 0);
    let mut count = 0;
    while let UsbTransfer::Ack(report) = tablet.transfer(0x81, &[], 8) {
        count += 1;
        let x = u16::from_le_bytes([report[1], report[2]]);
        let y = u16::from_le_bytes([report[3], report[4]]);
        let wheel = report[5] as i8;
        if report[0] != buttons || wheel != 0 {
            observed.push((report[0], x, y, wheel));
        }
        buttons = report[0];
        final_position = (x, y);
    }
    assert_eq!(observed, expected);
    assert_eq!(final_position, (32767, 12345));
    assert!(count <= 101, "motion backlog: {count} reports");
}

#[test]
fn tablet_full_of_transitions_retries_without_losing_the_pending_event() {
    use super::{SetupPacket, Tablet, UsbDevice, UsbTransfer};
    let mut tablet = Tablet::default();
    tablet.control(SetupPacket::from_bytes([0, 9, 1, 0, 0, 0, 0, 0]), &[]);
    let event = PointerEvent {
        wheel: 1,
        ..PointerEvent::default()
    };
    for _ in 0..1024 {
        tablet.inject_pointer(event).unwrap();
    }
    assert!(
        matches!(tablet.inject_pointer(event), Err(crate::DeviceError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert!(matches!(tablet.transfer(0x81, &[], 8), UsbTransfer::Ack(_)));
    tablet.inject_pointer(event).unwrap();
    for _ in 0..1024 {
        assert!(
            matches!(tablet.transfer(0x81, &[], 8), UsbTransfer::Ack(report) if report[5] == 1)
        );
    }
    assert!(matches!(tablet.transfer(0x81, &[], 8), UsbTransfer::Nak));
}

#[test]
fn tablet_class_requests_idle_and_snapshot_preserve_input() {
    use super::{SetupPacket, Tablet, UsbDevice, UsbTransfer};
    let mut t = Tablet::default();
    let setup = |b| SetupPacket::from_bytes(b);
    assert!(matches!(
        t.control(setup([0, 9, 1, 0, 0, 0, 0, 0]), &[]),
        UsbTransfer::Ack(_)
    ));
    assert!(matches!(
        t.control(setup([0x21, 10, 0, 1, 0, 0, 0, 0]), &[]),
        UsbTransfer::Ack(_)
    ));
    assert!(matches!(t.control(setup([0xa1,2,0,0,0,0,1,0]),&[]),UsbTransfer::Ack(b) if b==[1]));
    t.inject_pointer(PointerEvent {
        x: u16::MAX,
        y: 0x1234,
        buttons: u8::MAX,
        wheel: i8::MIN,
    })
    .unwrap();
    let state = t.save_state().unwrap();
    assert!(matches!(t.transfer(0x81,&[],8),UsbTransfer::Ack(b) if b==[31,255,127,0x34,0x12,129]));
    t.restore_state(&state).unwrap();
    assert!(matches!(t.transfer(0x81,&[],8),UsbTransfer::Ack(b) if b==[31,255,127,0x34,0x12,129]));
    std::thread::sleep(std::time::Duration::from_millis(6));
    assert!(matches!(t.transfer(0x81,&[],8),UsbTransfer::Ack(b) if b==[31,255,127,0x34,0x12,0]));
    assert!(matches!(
        t.control(setup([2, 3, 0, 0, 0x81, 0, 0, 0]), &[]),
        UsbTransfer::Ack(_)
    ));
    assert!(matches!(t.transfer(0x81, &[], 8), UsbTransfer::Stall));
    t.reset();
    assert!(matches!(t.transfer(0x81, &[], 8), UsbTransfer::Nak));
}

#[test]
fn msix_acknowledgement_does_not_reassert_an_empty_event_ring() {
    let mut d = Driver::new();
    d.start();
    for command in 0..2 {
        d.trb(d.command, 0, 0, 23 << 10);
        d.command += 16;
        d.write(0x2000, 0);
        assert_eq!(d.irq.0.lock().unwrap().len(), command + 1);
        assert_eq!(d.read(0x1020) & 1, 0);
        d.event += 16;
        d.write(0x44, 8);
        d.write(0x1038, d.event as u32 | 8);
        d.hc.poll();
        assert_eq!(d.irq.0.lock().unwrap().len(), command + 1);
        assert_eq!(d.read(0x1038) & 8, 0);
    }
}

#[test]
fn draining_events_added_while_busy_does_not_latch_a_phantom_interrupt() {
    let mut d = Driver::new();
    d.start();
    for _ in 0..2 {
        d.trb(d.command, 0, 0, 23 << 10);
        d.command += 16;
        d.write(0x2000, 0);
    }
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    d.event += 32;
    d.write(0x44, 8);
    d.write(0x1038, d.event as u32 | 8);
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    assert_eq!(d.read(0x1038) & 8, 0);
    d.trb(d.command, 0, 0, 23 << 10);
    d.write(0x2000, 0);
    assert_eq!(d.irq.0.lock().unwrap().len(), 2);
}

#[test]
fn secondary_interrupter_routes_tablet_dma_masks_and_snapshot_independently() {
    let mut d = Driver::new();
    d.enumerate();
    d.configure();
    let index = 15;
    let runtime = 0x1020 + index * 32;
    let vector = 0x3000 + index * 16;
    d.mem64(0xb000, 0xc000);
    d.mem32(0xb008, 256);
    d.write(runtime + 8, 1);
    d.write(runtime + 16, 0xb000);
    d.write(runtime + 24, 0xc000);
    d.write(runtime, 2);
    d.write(vector, 0xfee01000);
    d.write(vector + 8, 0x55);
    d.trb(
        d.interrupt,
        0xa000,
        8 | ((index as u32) << 22),
        (1 << 10) | 32,
    );
    d.hc.inject_pointer(PointerEvent {
        x: 123,
        y: 456,
        buttons: 1,
        wheel: 0,
    })
    .unwrap();
    let before = d.irq.0.lock().unwrap().len();
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    assert_eq!(Trb::read(&d.mem, 0xc000).unwrap().kind(), 32);
    assert_eq!(d.read(0x3800), 1 << index);
    assert_eq!(d.irq.0.lock().unwrap().len(), before);
    let saved = d.hc.save_state().unwrap();
    d.hc.restore_state(&saved).unwrap();
    d.write(vector + 12, 0);
    let messages = d.irq.0.lock().unwrap();
    assert_eq!(messages.len(), before + 1);
    assert_eq!(
        messages.last(),
        Some(&MsiMessage {
            address: 0xfee01000,
            data: 0x55
        })
    );
    drop(messages);
    assert_eq!(d.read(0x3800), 0);
    assert_eq!(d.read(runtime + 24) & 8, 8);
    d.write(0x44, 8);
    d.write(runtime + 24, 0xc018);
    assert_eq!(d.read(runtime + 24) & 8, 0);
    assert_eq!(d.read(0x1020) & 1, 0);
}

#[test]
fn interrupt_moderation_delays_delivery_until_counter_expires() {
    let mut d = Driver::new();
    d.start();
    d.write(0x1024, (40000 << 16) | 40000);
    d.trb(d.command, 0, 0, 23 << 10);
    d.write(0x2000, 0);
    assert!(d.irq.0.lock().unwrap().is_empty());
    assert!(d.read(0x1024) >> 16 > 0);
    std::thread::sleep(std::time::Duration::from_millis(12));
    d.hc.poll();
    assert_eq!(d.irq.0.lock().unwrap().len(), 1);
    d.event(33);
    // A driver can clear the live counter without changing the interval.
    d.hc.bar_write(0, 0x1026, &[0, 0]);
    assert_eq!(d.read(0x1024) & 0xffff, 40000);
    assert_eq!(d.read(0x1024) >> 16, 0);
}

/// A host-passthrough-style isochronous IN sink: one control endpoint plus
/// isochronous IN endpoint 3, recording what `transfer_iso` received. The
/// recorder is shared with the test because the controller owns the device.
struct IsoSink {
    iso_calls: Arc<Mutex<Vec<(u8, usize, u32)>>>,
    address: Option<u16>,
}

impl IsoSink {
    fn new() -> Self {
        IsoSink {
            iso_calls: Arc::new(Mutex::new(Vec::new())),
            address: None,
        }
    }
}

impl super::UsbDevice for IsoSink {
    fn speed(&self) -> super::UsbSpeed {
        super::UsbSpeed::High
    }
    fn reset(&mut self) {}
    fn control(&mut self, setup: crate::usb::SetupPacket, _data: &[u8]) -> super::UsbTransfer {
        match (setup.request_type & 0x60, setup.request) {
            (0x00, 5) => {
                // SET_ADDRESS
                self.address = Some(setup.value);
                super::UsbTransfer::Ack(Vec::new())
            }
            (0x00, 9) => super::UsbTransfer::Ack(Vec::new()), // SET_CONFIGURATION
            _ => super::UsbTransfer::Stall,
        }
    }
    fn transfer(&mut self, _endpoint: u8, _data: &[u8], _max_length: usize) -> super::UsbTransfer {
        super::UsbTransfer::Stall
    }
    fn transfer_iso(
        &mut self,
        endpoint: u8,
        _data: &[u8],
        max_length: usize,
        packet_size: u32,
    ) -> super::UsbTransfer {
        self.iso_calls
            .lock()
            .unwrap()
            .push((endpoint, max_length, packet_size));
        super::UsbTransfer::Ack(vec![0x5a; 1024])
    }
    fn is_host_backed(&self) -> bool {
        true
    }
}

impl crate::Snapshot for IsoSink {
    fn state_id(&self) -> String {
        "iso-sink".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, crate::DeviceError> {
        Ok(Vec::new())
    }
    fn restore_state(&mut self, _bytes: &[u8]) -> Result<(), crate::DeviceError> {
        Ok(())
    }
}

/// A hot-plugged isochronous device is enumerated, configured and polled
/// through the guest interface: the isoch TRB's payload reaches the guest
/// and the backend sees the endpoint's negotiated packet size.
#[test]
fn p4_isochronous_transfer_reaches_a_host_backend() {
    let mut d = Driver::new();
    let sink = IsoSink::new();
    let iso_calls = sink.iso_calls.clone();
    d.hc.attach(6, Box::new(sink)).unwrap();
    assert!(d.hc.has_host_devices());

    d.start();
    // Port reset on root port 6, then the port-status-change event.
    d.write(0x490, 0x210);
    assert_eq!(d.event(34).parameter, 6 << 24);

    // Enable a slot and address the device through port 6.
    let t = d.command(9, 0, 0);
    assert_eq!(t.status >> 24, 1);
    d.slot = t.control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 3); // add: slot + default control endpoint
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 6 << 16); // route: root port 6
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);

    // Configure the slot with isochronous IN endpoint 3 (DCI 7, EP type 5,
    // max packet 1024).
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 0x81); // slot context + DCI 7
    d.mem32(0x6100, 0);
    d.mem32(0x6104, (5 << 3) | (1024 << 16));
    d.mem64(0x6108, 0x8001);
    assert_eq!(
        d.command(12, 0x6000, d.slot << 24).status >> 24,
        1,
        "isochronous endpoint context must be accepted"
    );

    // One isochronous TRB carrying 1024 bytes.
    d.trb(0x8000, 0xa000, 1024, (5 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 7);
    let event = d.event(32);
    assert_eq!(event.status >> 24, 1, "isoch transfer completes");
    assert_eq!((event.control >> 16) & 31, 7);
    let mut payload = [0; 1024];
    d.mem
        .read_slice(&mut payload, GuestAddress(0xa000))
        .unwrap();
    assert!(payload.iter().all(|&b| b == 0x5a));
    // The backend saw the endpoint address, the TD length and the endpoint
    // context's packet size.
    assert_eq!(*iso_calls.lock().unwrap(), [(0x83, 1024, 1024)]);

    // A lost host device is reported so the machine can detach it.
    assert_eq!(d.hc.lost_ports(), Vec::<u8>::new());
}

/// A backend that keeps every transfer in flight and records which
/// endpoints the controller asked for and which it reported as dropped.
struct Recorder {
    transfers: Arc<Mutex<Vec<u8>>>,
    dropped: Arc<Mutex<Vec<u8>>>,
}

impl super::UsbDevice for Recorder {
    fn speed(&self) -> super::UsbSpeed {
        super::UsbSpeed::High
    }
    fn reset(&mut self) {}
    fn control(&mut self, setup: crate::usb::SetupPacket, _data: &[u8]) -> super::UsbTransfer {
        match (setup.request_type & 0x60, setup.request) {
            // SET_ADDRESS and SET_CONFIGURATION.
            (0x00, 5 | 9) => super::UsbTransfer::Ack(Vec::new()),
            // GET_DESCRIPTOR stays in flight, on endpoint 0.
            (0x00, 6) => {
                self.transfers.lock().unwrap().push(0);
                super::UsbTransfer::Nak
            }
            _ => super::UsbTransfer::Stall,
        }
    }
    fn transfer(&mut self, endpoint: u8, _data: &[u8], _max_length: usize) -> super::UsbTransfer {
        self.transfers.lock().unwrap().push(endpoint);
        super::UsbTransfer::Nak
    }
    fn endpoint_dropped(&mut self, endpoint: u8) {
        self.dropped.lock().unwrap().push(endpoint);
    }
    fn is_host_backed(&self) -> bool {
        true
    }
}

impl crate::Snapshot for Recorder {
    fn state_id(&self) -> String {
        "recorder".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, crate::DeviceError> {
        Ok(Vec::new())
    }
    fn restore_state(&mut self, _bytes: &[u8]) -> Result<(), crate::DeviceError> {
        Ok(())
    }
}

/// F9 of docs/reviews/usb.md. A transfer is in flight on bulk IN endpoint 1
/// (DCI 3) of a backend on root port 6. Every way the guest can end that
/// endpoint must reach the backend as `endpoint_dropped(0x81)`, or the old
/// transfer's result answers the first TD the guest queues afterwards.
#[test]
fn every_endpoint_teardown_reaches_the_backend() {
    type Teardown = fn(&mut Driver);
    let teardowns: [(&str, Teardown); 6] = [
        ("Disable Slot", |d| {
            assert_eq!(d.command(10, 0, d.slot << 24).status >> 24, 1);
        }),
        ("Configure Endpoint with the drop flag", |d| {
            d.mem32(0x6000, 1 << 3);
            d.mem32(0x6004, 1);
            assert_eq!(d.command(12, 0x6000, d.slot << 24).status >> 24, 1);
        }),
        ("Configure Endpoint with DC", |d| {
            assert_eq!(d.command(12, 0, (d.slot << 24) | 0x200).status >> 24, 1);
        }),
        ("a port reset", |d| d.write(0x490, 0x210)),
        ("HCRST", |d| d.write(0x40, 2)),
        ("a machine reset", |d| {
            crate::Resettable::reset(&mut d.hc).unwrap()
        }),
    ];
    for (name, teardown) in teardowns {
        let mut d = Driver::new();
        let transfers = Arc::new(Mutex::new(Vec::new()));
        let dropped = Arc::new(Mutex::new(Vec::new()));
        d.hc.attach(
            6,
            Box::new(Recorder {
                transfers: transfers.clone(),
                dropped: dropped.clone(),
            }),
        )
        .unwrap();
        d.start();
        d.write(0x490, 0x210);
        assert_eq!(d.event(34).parameter, 6 << 24);
        let t = d.command(9, 0, 0);
        assert_eq!(t.status >> 24, 1);
        d.slot = t.control >> 24;
        d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
        d.mem32(0x6000, 0);
        d.mem32(0x6004, 3);
        d.mem32(0x6020, (3 << 20) | (1 << 27));
        d.mem32(0x6024, 6 << 16);
        d.mem32(0x6044, (4 << 3) | (64 << 16));
        d.mem64(0x6048, 0x7001);
        assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
        // Bulk IN endpoint 1: DCI 3, endpoint type 6, ring at 0x8000.
        d.mem32(0x6000, 0);
        d.mem32(0x6004, 9);
        d.mem32(0x6084, (6 << 3) | (512 << 16));
        d.mem64(0x6088, 0x8001);
        assert_eq!(d.command(12, 0x6000, d.slot << 24).status >> 24, 1);
        // One Normal TRB; the backend NAKs, so the transfer stays in flight.
        d.trb(0x8000, 0xa000, 64, (1 << 10) | 32);
        d.write(0x2000 + u64::from(d.slot) * 4, 3);
        d.hc.poll();
        assert!(
            transfers.lock().unwrap().contains(&0x81),
            "{name}: the transfer never reached the backend"
        );
        // Only what the teardown itself reports counts.
        dropped.lock().unwrap().clear();

        teardown(&mut d);
        assert!(
            dropped.lock().unwrap().contains(&0x81),
            "{name} left the backend's transfer on endpoint 0x81 in flight: saw {:02x?}",
            dropped.lock().unwrap()
        );
    }
}

/// A backend for review usb-2.md F15: its bulk IN transfer stays in flight
/// until the test sets `ready`, which stands for a URB the host kernel has
/// completed. From then on the four bytes come out of the next call.
struct Finisher {
    ready: Arc<Mutex<Option<super::UsbTransfer>>>,
    started: Arc<Mutex<u32>>,
}

impl super::UsbDevice for Finisher {
    fn speed(&self) -> super::UsbSpeed {
        super::UsbSpeed::High
    }
    fn reset(&mut self) {}
    fn control(&mut self, setup: crate::usb::SetupPacket, _data: &[u8]) -> super::UsbTransfer {
        match (setup.request_type & 0x60, setup.request) {
            (0x00, 5 | 9) => super::UsbTransfer::Ack(Vec::new()),
            _ => super::UsbTransfer::Stall,
        }
    }
    fn transfer(&mut self, _endpoint: u8, _data: &[u8], _max_length: usize) -> super::UsbTransfer {
        *self.started.lock().unwrap() += 1;
        super::UsbTransfer::Nak
    }
    fn endpoint_stopped(&mut self, _endpoint: u8) -> super::UsbTransfer {
        self.ready
            .lock()
            .unwrap()
            .take()
            .unwrap_or(super::UsbTransfer::Nak)
    }
    fn is_host_backed(&self) -> bool {
        true
    }
}

impl crate::Snapshot for Finisher {
    fn state_id(&self) -> String {
        "finisher".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, crate::DeviceError> {
        Ok(Vec::new())
    }
    fn restore_state(&mut self, _bytes: &[u8]) -> Result<(), crate::DeviceError> {
        Ok(())
    }
}

type FinisherHandles = (Arc<Mutex<Option<super::UsbTransfer>>>, Arc<Mutex<u32>>);

/// A [`Finisher`] on root port 6 with two 64-byte TDs on its bulk IN
/// endpoint 1 (DCI 3, ring at 0x8000, buffers at 0xa000 and 0xa100). The
/// first is in flight in the backend. Returns the result the backend will
/// have finished, for the test to set, and how many transfers it started.
fn bulk_in_in_flight(d: &mut Driver) -> FinisherHandles {
    let ready = Arc::new(Mutex::new(None));
    let started = Arc::new(Mutex::new(0));
    d.hc.attach(
        6,
        Box::new(Finisher {
            ready: ready.clone(),
            started: started.clone(),
        }),
    )
    .unwrap();
    configure_bulk(d, 3);
    // Two Normal TRBs with IOC and ISP.
    d.trb(0x8000, 0xa000, 64, (1 << 10) | 32 | 4);
    d.trb(0x8010, 0xa100, 64, (1 << 10) | 32 | 4);
    d.write(0x2000 + u64::from(d.slot) * 4, 3);
    d.hc.poll();
    assert!(*started.lock().unwrap() > 0, "no transfer in flight");
    (ready, started)
}

/// Address the high-speed device on port 6 and configure one bulk endpoint.
fn configure_bulk(d: &mut Driver, dci: u32) {
    configure_endpoint(d, dci, if dci & 1 == 0 { 2 } else { 6 });
}

fn configure_endpoint(d: &mut Driver, dci: u32, kind: u32) {
    d.start();
    d.write(0x490, 0x210);
    assert_eq!(d.event(34).parameter, 6 << 24);
    let t = d.command(9, 0, 0);
    assert_eq!(t.status >> 24, 1);
    d.slot = t.control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 6 << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 1 | (1 << dci));
    let context = 0x6020 + u64::from(dci) * 32;
    d.mem32(context + 4, (kind << 3) | (512 << 16));
    d.mem64(context + 8, 0x8001);
    assert_eq!(d.command(12, 0x6000, d.slot << 24).status >> 24, 1);
}

#[test]
fn iso_in_and_out_retire_eight_intervals_in_one_poll() {
    use super::host::fake::{Completion, FakeUsbFs};

    for (dci, kind, fake) in [(7, 5, FakeUsbFs::new()), (6, 1, FakeUsbFs::with_iso_out())] {
        let mut d = Driver::new();
        let host = super::HostUsbDevice::new("iso", Box::new(fake.clone())).unwrap();
        d.hc.attach(6, Box::new(host)).unwrap();
        configure_endpoint(&mut d, dci, kind);
        for i in 0..8u64 {
            d.trb(0x8000 + i * 16, 0xa000 + i * 4, 4, (5 << 10) | 32);
            if dci == 6 {
                d.mem32(0xa000 + i * 4, i as u32);
            }
        }
        d.write(0x2000 + u64::from(d.slot) * 4, dci);
        d.hc.poll();
        let submitted = fake.submitted_payloads();
        assert_eq!(submitted.len(), 8);
        for (i, (_, bytes)) in submitted.iter().enumerate() {
            if dci == 6 {
                assert_eq!(bytes.as_slice(), (i as u32).to_le_bytes());
            }
            fake.complete_with(if i == 2 {
                Completion::Error(-libc::EPROTO)
            } else {
                Completion::Data(vec![i as u8; 4])
            });
        }
        fake.run_irq();
        d.hc.poll();
        for i in 0..8u64 {
            let event = Trb::read(&d.mem, d.event + i * 16).unwrap();
            assert_eq!(event.parameter, 0x8000 + i * 16);
            assert_eq!(event.status >> 24, if i == 2 { 4 } else { 1 });
            if dci == 7 && i != 2 {
                let mut bytes = [0; 4];
                d.mem
                    .read_slice(&mut bytes, GuestAddress(0xa000 + i * 4))
                    .unwrap();
                assert_eq!(bytes, [i as u8; 4]);
            }
        }
    }
}

#[test]
fn pending_out_never_rereads_guest_payload() {
    use super::host::fake::{Completion, FakeUsbFs};

    let mut d = Driver::new();
    let fake = FakeUsbFs::new();
    let host = super::HostUsbDevice::new("bulk", Box::new(fake.clone())).unwrap();
    d.hc.attach(6, Box::new(host)).unwrap();
    configure_bulk(&mut d, 4);
    let doorbell = 0x2000 + u64::from(d.slot) * 4;
    d.trb(0x8000, 0xa000, 64, (1 << 10) | 32);
    d.write(doorbell, 4);
    assert_eq!(fake.submitted_payloads().len(), 1);
    // Poison the DMA address after submission. Any retry reading it fails.
    d.mem64(0x8000, u64::MAX);
    d.hc.poll();
    d.write(doorbell, 4);
    fake.complete_with(Completion::Data(vec![0; 64]));
    fake.run_irq();
    d.hc.poll();
    assert_eq!(Trb::read(&d.mem, d.event).unwrap().status >> 24, 1);
}

#[test]
fn host_urb_status_and_out_length_reach_the_transfer_event() {
    use super::host::fake::{Completion, FakeUsbFs};

    for (dci, completion, code, residual) in [
        (3, Completion::Stall, 6, 64),
        (3, Completion::Error(-libc::EOVERFLOW), 3, 64),
        (3, Completion::Error(-libc::EPROTO), 4, 64),
        (3, Completion::Error(-libc::ETIMEDOUT), 4, 64),
        (4, Completion::Data(vec![0; 17]), 13, 47),
        (4, Completion::Data(vec![0; 64]), 1, 0),
    ] {
        let mut d = Driver::new();
        let fake = FakeUsbFs::new();
        let host = super::HostUsbDevice::new("bulk", Box::new(fake.clone())).unwrap();
        d.hc.attach(6, Box::new(host)).unwrap();
        configure_bulk(&mut d, dci);
        d.trb(0x8000, 0xa000, 64, (1 << 10) | 32);
        d.write(0x2000 + u64::from(d.slot) * 4, dci);
        fake.complete_with(completion);
        fake.run_irq();
        let event = d.event(32);
        assert_eq!(event.parameter, 0x8000);
        assert_eq!(event.status, (code << 24) | residual);
        if dci == 3 {
            assert_eq!(bulk_in_state(&d), 2);
        }
    }
}

/// The state of the endpoint with DCI 3 in the output device context.
fn bulk_in_state(d: &Driver) -> u32 {
    let mut word = [0; 4];
    d.mem
        .read_slice(&mut word, GuestAddress(0x5000 + 3 * 32))
        .unwrap();
    u32::from_le_bytes(word) & 7
}

/// Review usb-2.md F15. The backend has finished the transfer of the TD at
/// the dequeue pointer and the poll has not collected it when the guest
/// issues Stop Endpoint. The data reaches guest memory with a Transfer
/// Event for that TD, ahead of the Stopped event for the next TD, and no
/// transfer is started for that next TD.
#[test]
fn stop_endpoint_delivers_a_finished_backend_transfer() {
    let mut d = Driver::new();
    let (ready, started) = bulk_in_in_flight(&mut d);
    let before = *started.lock().unwrap();
    *ready.lock().unwrap() = Some(super::UsbTransfer::Ack(b"abcd".to_vec()));

    d.trb(d.command, 0, 0, (15 << 10) | (d.slot << 24) | (3 << 16));
    d.command += 16;
    d.write(0x2000, 0);
    let transferred = d.event(32);
    assert_eq!(transferred.parameter, 0x8000);
    assert_eq!(
        transferred.status >> 24,
        13,
        "the finished transfer was not reported as a short packet"
    );
    assert_eq!(transferred.status & 0xff_ffff, 60, "the residual");
    let mut data = [0; 4];
    d.mem.read_slice(&mut data, GuestAddress(0xa000)).unwrap();
    assert_eq!(&data, b"abcd");
    let stopped = d.event(32);
    assert_eq!(stopped.status >> 24, 26);
    assert_eq!(stopped.parameter, 0x8010);
    assert_eq!(stopped.status & 0xff_ffff, 64);
    assert_eq!(d.event(33).status >> 24, 1);
    assert_eq!(bulk_in_state(&d), 3, "the endpoint is stopped");
    assert_eq!(
        *started.lock().unwrap(),
        before,
        "the stop started a transfer"
    );
}

#[test]
fn command_ring_abort_does_not_replay_a_completed_command() {
    let mut d = Driver::new();
    let (_ready, _started) = bulk_in_in_flight(&mut d);
    let retired = d.command;
    let stop = retired + 16;
    assert_eq!(d.command(23, 0, 0).parameter, retired);

    // The guest's low dword stops the command ring before the high dword
    // of the same abort request reaches the controller.
    d.write(0x58, stop as u32 | 4);
    assert_eq!(d.read(0x58) & 8, 0);
    let stopped_ring = d.event(33);
    assert_eq!(stopped_ring.status >> 24, 24);
    assert_eq!(stopped_ring.parameter, stop);
    d.write(0x5c, 0);

    d.trb(stop, 0, 0, (15 << 10) | (d.slot << 24) | (3 << 16));
    d.write(0x2000, 0);
    let completion = Trb::read(&d.mem, d.event).unwrap();
    assert_eq!(
        completion.kind(),
        32,
        "Stop Endpoint must run before any further command completion"
    );
    let stopped_transfer = d.event(32);
    assert_eq!(stopped_transfer.status >> 24, 26);
    let completion = d.event(33);
    assert_eq!(completion.parameter, stop);
    assert_eq!(completion.status >> 24, 1);
    assert_eq!(bulk_in_state(&d), 3);
}

#[test]
fn command_ring_abort_keeps_the_wrapped_cycle_for_stop_endpoint() {
    let mut d = Driver::new();
    let (_ready, _started) = bulk_in_in_flight(&mut d);
    let base = 0x1000;
    d.trb(d.command, base, 0, (6 << 10) | 2);
    d.write(0x2000, 0);

    // The command ring is now waiting at its base with consumer cycle 0.
    // Give it one command and then split the abort while the next is idle.
    Trb {
        control: 23 << 10,
        ..Trb::default()
    }
    .write(&d.mem, base)
    .unwrap();
    d.write(0x2000, 0);
    assert_eq!(d.event(33).parameter, base);
    let stop = base + 16;
    d.write(0x58, stop as u32 | 4);
    assert_eq!(d.event(33).status >> 24, 24);
    d.write(0x5c, 0);

    Trb {
        control: (15 << 10) | (d.slot << 24) | (3 << 16),
        ..Trb::default()
    }
    .write(&d.mem, stop)
    .unwrap();
    d.write(0x2000, 0);
    let stopped_transfer = Trb::read(&d.mem, d.event).unwrap();
    assert_eq!(stopped_transfer.control & 1, 1, "Stop Endpoint stalled");
    assert_eq!(d.event(32).status >> 24, 26);
    let completion = d.event(33);
    assert_eq!(completion.parameter, stop);
    assert_eq!(completion.status >> 24, 1);
}

/// F15: a transfer that finished with a stall halts the endpoint, and Stop
/// Endpoint on a halted endpoint is a Context State Error (xHCI 4.6.9).
#[test]
fn stop_endpoint_reports_a_finished_stall() {
    let mut d = Driver::new();
    let (ready, _started) = bulk_in_in_flight(&mut d);
    *ready.lock().unwrap() = Some(super::UsbTransfer::Stall);

    d.trb(d.command, 0, 0, (15 << 10) | (d.slot << 24) | (3 << 16));
    d.command += 16;
    d.write(0x2000, 0);
    let stalled = d.event(32);
    assert_eq!(stalled.parameter, 0x8000);
    assert_eq!(stalled.status >> 24, 6);
    assert_eq!(d.event(33).status >> 24, 19);
    assert_eq!(bulk_in_state(&d), 2, "the endpoint is halted");
}

/// A [`Recorder`] on root port 6, addressed, with a GET_DESCRIPTOR on its
/// control endpoint (DCI 1) that the backend keeps in flight. Returns what
/// the backend was told was dropped, emptied of what the setup reported.
fn control_transfer_in_flight(d: &mut Driver) -> Arc<Mutex<Vec<u8>>> {
    let transfers = Arc::new(Mutex::new(Vec::new()));
    let dropped = Arc::new(Mutex::new(Vec::new()));
    d.hc.attach(
        6,
        Box::new(Recorder {
            transfers: transfers.clone(),
            dropped: dropped.clone(),
        }),
    )
    .unwrap();
    d.start();
    d.write(0x490, 0x210);
    assert_eq!(d.event(34).parameter, 6 << 24);
    let t = d.command(9, 0, 0);
    assert_eq!(t.status >> 24, 1);
    d.slot = t.control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 6 << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
    // GET_DESCRIPTOR(Device): Setup, Data IN, Status.
    d.trb(
        0x7000,
        u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 18, 0]),
        8,
        (2 << 10) | 64 | (3 << 16),
    );
    d.trb(0x7010, 0x9000, 18, (3 << 10) | (1 << 16));
    d.trb(0x7020, 0, 0, (4 << 10) | 32);
    d.write(0x2000 + u64::from(d.slot) * 4, 1);
    d.hc.poll();
    assert!(
        transfers.lock().unwrap().contains(&0),
        "the control transfer never reached the backend"
    );
    dropped.lock().unwrap().clear();
    dropped
}

/// F8 of docs/reviews/usb.md. A backend keeps the control transfer under
/// endpoint address 0. Stop Endpoint and Set TR Dequeue Pointer on the
/// control endpoint (DCI 1), which is what a Linux guest does after a
/// control timeout, must reach the backend as `endpoint_dropped(0)`: under
/// any other address the old URB stays and answers the next request.
#[test]
fn stopping_the_control_endpoint_discards_its_transfer() {
    let mut d = Driver::new();
    let dropped = control_transfer_in_flight(&mut d);

    // Stop Endpoint. The TD in flight is reported stopped first.
    d.trb(d.command, 0, 0, (15 << 10) | (d.slot << 24) | (1 << 16));
    d.command += 16;
    d.write(0x2000, 0);
    assert_eq!(d.event(32).status >> 24, 26);
    assert_eq!(d.event(33).status >> 24, 1);
    assert_eq!(
        *dropped.lock().unwrap(),
        [0],
        "Stop Endpoint on the control endpoint"
    );

    dropped.lock().unwrap().clear();
    assert_eq!(
        d.command(16, 0x7101, (d.slot << 24) | (1 << 16)).status >> 24,
        1
    );
    assert_eq!(
        *dropped.lock().unwrap(),
        [0],
        "Set TR Dequeue Pointer on the control endpoint"
    );
}

/// F8: Reset Device ends the control endpoint's transfer too.
#[test]
fn resetting_the_device_discards_the_control_transfer() {
    let mut d = Driver::new();
    let dropped = control_transfer_in_flight(&mut d);
    assert_eq!(d.command(17, 0, d.slot << 24).status >> 24, 1);
    assert!(
        dropped.lock().unwrap().contains(&0),
        "Reset Device left the control transfer in flight: saw {:02x?}",
        dropped.lock().unwrap()
    );
}

/// Bulk endpoints on every DCI from 2 to 31 of the tablet's slot, each with
/// its transfer ring at `hostile_ring(dci)`.
fn configure_thirty_endpoints(d: &mut Driver) {
    d.enumerate();
    d.control([0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 0xffff_fffd);
    d.mem32(0x6020, (3 << 20) | (31 << 27));
    for dci in 2..32u64 {
        let context = 0x6000 + (dci + 1) * 32;
        let kind = if dci % 2 == 0 { 2 } else { 6 };
        d.mem32(context + 4, (kind << 3) | (512 << 16));
        d.mem64(context + 8, hostile_ring(dci) | 1);
    }
    assert_eq!(d.command(12, 0x6000, d.slot << 24).status >> 24, 1);
}

fn hostile_ring(dci: u64) -> u64 {
    0x20000 + dci * 0x1000
}

/// A ring that never runs dry and never reports: one No Op TRB without IOC,
/// then a Link TRB back to it without the toggle bit.
fn endless_ring(d: &Driver, ring: u64) {
    d.trb(ring, 0, 0, 8 << 10);
    d.trb(ring + 16, ring, 0, 6 << 10);
}

/// F11 of docs/reviews/usb.md. Thirty endpoints whose rings never run dry
/// and never raise an event: the per-endpoint limits let one poll walk 256
/// TDs on each. One poll reads a fixed amount of guest memory for the whole
/// controller, whatever the guest queued.
#[test]
fn one_poll_handles_a_bounded_number_of_tds() {
    let mut d = Driver::new();
    configure_thirty_endpoints(&mut d);
    for dci in 2..32 {
        endless_ring(&d, hostile_ring(dci));
    }
    for dci in 2..32 {
        d.write(0x2000 + u64::from(d.slot) * 4, dci as u32);
    }
    super::dma_probe::take();
    d.hc.poll();
    let reads = super::dma_probe::take();
    assert!(
        reads <= 2048,
        "one poll read guest memory {reads} times for 30 endless rings"
    );
    assert_eq!(d.read(0x44) & 0x1001, 0, "the controller still runs");
}

/// The other half of F11's limit: an endpoint whose ring never runs dry
/// takes a whole poll's reads, so the poll after it starts behind it. Every
/// endpoint but the last loops; the last has one TD, and it completes.
#[test]
fn a_looping_endpoint_does_not_starve_the_others() {
    let mut d = Driver::new();
    configure_thirty_endpoints(&mut d);
    for dci in 2..31 {
        endless_ring(&d, hostile_ring(dci));
    }
    // One No Op TRB with IOC on the last endpoint, and nothing behind it.
    d.trb(hostile_ring(31), 0, 0, (8 << 10) | 32);
    for dci in 2..32 {
        d.write(0x2000 + u64::from(d.slot) * 4, dci as u32);
    }
    let served = |d: &Driver| Trb::read(&d.mem, d.event).unwrap().control & 1 != 0;
    let mut polls = 0;
    while !served(&d) {
        polls += 1;
        assert!(polls <= 64, "the last endpoint was never served");
        d.hc.poll();
    }
    let event = d.event(32);
    assert_eq!(event.parameter, hostile_ring(31));
    assert_eq!(event.status >> 24, 1);
}

/// A TD that a whole poll's reads cannot walk gets no further by waiting:
/// it ends as a TRB Error and halts its endpoint, as a TD of too many TRBs
/// does. Here 200 chained TRBs sit five Link TRBs apart.
#[test]
fn a_td_one_whole_poll_cannot_walk_is_refused() {
    let mut d = Driver::new();
    configure_thirty_endpoints(&mut d);
    let ring = hostile_ring(2);
    for n in 0..200u64 {
        let at = ring + n * 96;
        d.trb(at, 0xa000, 8, (1 << 10) | 16);
        for link in 1..6 {
            d.trb(at + link * 16, at + (link + 1) * 16, 0, 6 << 10);
        }
    }
    d.write(0x2000 + u64::from(d.slot) * 4, 2);
    d.hc.poll();
    let event = d.event(32);
    assert_eq!(event.parameter, ring);
    assert_eq!(event.status >> 24, 5, "TRB Error");
    let state = d
        .mem
        .read_obj::<u32>(GuestAddress(0x5000 + 2 * 32))
        .unwrap();
    assert_eq!(u32::from_le(state) & 7, 2, "the endpoint is halted");
    assert_eq!(d.read(0x44) & 0x1001, 0, "the controller still runs");
}

/// Configure Endpoint for one bulk IN endpoint (endpoint 2 IN, DCI 5) with
/// the given dwords 0 and 1 of its context. Returns the completion code.
fn configure_bulk_in(d: &mut Driver, dword0: u32, dword1: u32) -> u32 {
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 0x21); // slot context + DCI 5
    d.mem32(0x6020, (3 << 20) | (5 << 27));
    d.mem32(0x60c0, dword0);
    d.mem32(0x60c4, dword1);
    d.mem64(0x60c8, 0xb001);
    d.command(12, 0x6000, d.slot << 24).status >> 24
}

/// Review usb-2.md F16: Max Burst Size is bits 8 to 15 of dword 1 of an
/// endpoint context. A guest writes `bMaxBurst` of a SuperSpeed endpoint
/// there, up to 15, and the endpoint is configured.
#[test]
fn a_superspeed_burst_endpoint_is_configured() {
    for burst in [0u32, 3, 4, 15] {
        let mut d = Driver::new();
        d.enumerate();
        d.configure();
        assert_eq!(
            configure_bulk_in(&mut d, 0, (6 << 3) | (burst << 8) | (1024 << 16)),
            1,
            "Max Burst Size {burst}"
        );
        let state = d
            .mem
            .read_obj::<u32>(GuestAddress(0x5000 + 5 * 32))
            .unwrap();
        assert_eq!(u32::from_le(state) & 7, 1, "the endpoint is running");
    }
}

/// Review usb-2.md F16: MaxPStreams is bits 10 to 14 of dword 0. The
/// controller advertises no streams, so an endpoint that asks for them is
/// refused, and its stream context array is never walked as a ring.
#[test]
fn a_streams_endpoint_is_refused() {
    for streams in [1u32, 4, 31] {
        let mut d = Driver::new();
        d.enumerate();
        d.configure();
        assert_eq!(
            configure_bulk_in(&mut d, streams << 10, (6 << 3) | (1024 << 16)),
            5,
            "MaxPStreams {streams}"
        );
        let state = d
            .mem
            .read_obj::<u32>(GuestAddress(0x5000 + 5 * 32))
            .unwrap();
        assert_eq!(u32::from_le(state) & 7, 0, "the endpoint stays disabled");
    }
}

/// The VL805 of the Pi 4B (raspi RC5) is this controller with its own IDs,
/// and a reset of the controller keeps them.
#[test]
fn a_controller_presented_as_another_keeps_that_identity_across_a_reset() {
    use crate::Resettable;
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x1000)]).unwrap();
    let mut hc = XhciController::new("vl805", mem, Arc::new(Interrupts::default()), None);
    assert_eq!(hc.config_read(0), 0x000d_1b36);
    hc.present_as(super::PciIdentity {
        id: 0x3483_1106,
        revision: 1,
        subsystem: 0x3483_1106,
        endpoint: true,
    });
    for _ in 0..2 {
        assert_eq!(hc.config_read(0), 0x3483_1106);
        assert_eq!(hc.config_read(2), 0x0c03_3001, "class 0c0330, revision 1");
        assert_eq!(hc.config_read(11), 0x3483_1106);
        assert_eq!(
            hc.config_read(0xa0 / 4) >> 20 & 0xf,
            0,
            "a PCI Express Endpoint"
        );
        // A write to the IDs is ignored.
        hc.config_write(0, 0, &0xffff_ffffu32.to_le_bytes());
        hc.reset().unwrap();
    }
}

/// A keyboard that the guest suspended with remote wakeup enabled wakes
/// its port when a key comes: the port goes from U3 to Resume with a link
/// state change, as Linux's autosuspend of a HID device needs (raspi
/// RC5: Raspberry Pi OS suspends the keyboard of the VL805). Without
/// remote wakeup enabled the port stays suspended.
#[test]
fn a_suspended_keyboard_with_remote_wakeup_resumes_its_port_on_a_key() {
    use super::{KEYBOARD_PORT, Keyboard, SetupPacket, UsbDevice};
    for enabled in [true, false] {
        let mut driver = Driver::new();
        let mut keyboard = Keyboard::new("kbd");
        if enabled {
            // SET_FEATURE(DEVICE_REMOTE_WAKEUP).
            keyboard.control(
                SetupPacket {
                    request_type: 0,
                    request: 3,
                    value: 1,
                    index: 0,
                    length: 0,
                },
                &[],
            );
        }
        // The port of the controller's default tablet.
        let _ = driver.hc.detach(KEYBOARD_PORT);
        driver.hc.attach(KEYBOARD_PORT, Box::new(keyboard)).unwrap();
        driver.hc.config_write(1, 0, &6u16.to_le_bytes());
        driver.write(0x40, 1);
        let portsc = 0x440 + (u64::from(KEYBOARD_PORT) - 1) * 16;
        // Clear the connect change, then suspend: U3 with LWS.
        driver.write(portsc, 0x200 | (1 << 17));
        driver.write(portsc, 0x200 | (1 << 16) | (3 << 5));
        driver.write(portsc, 0x200 | (1 << 22));
        assert_eq!(driver.read(portsc) >> 5 & 15, 3);
        driver.hc.inject_key("a", true).unwrap();
        let value = driver.read(portsc);
        if enabled {
            assert_eq!(value >> 5 & 15, 15, "resume: {value:#x}");
            assert_ne!(value & (1 << 22), 0, "a link state change: {value:#x}");
        } else {
            assert_eq!(value >> 5 & 15, 3, "still suspended: {value:#x}");
        }
    }
}

/// A keyboard with remote wakeup in its suspended root port, and the
/// controller running or stopped; the driver and the port's register.
fn suspended_keyboard(running: bool) -> (Driver, u64) {
    use super::{KEYBOARD_PORT, Keyboard, SetupPacket, UsbDevice};
    let mut driver = Driver::new();
    let mut keyboard = Keyboard::new("kbd");
    keyboard.control(
        SetupPacket {
            request_type: 0,
            request: 3,
            value: 1,
            index: 0,
            length: 0,
        },
        &[],
    );
    let _ = driver.hc.detach(KEYBOARD_PORT);
    driver.hc.attach(KEYBOARD_PORT, Box::new(keyboard)).unwrap();
    driver.hc.config_write(1, 0, &6u16.to_le_bytes());
    driver.write(0x40, 1);
    let portsc = 0x440 + (u64::from(KEYBOARD_PORT) - 1) * 16;
    driver.write(portsc, 0x200 | (1 << 17));
    driver.write(portsc, 0x200 | (1 << 16) | (3 << 5));
    driver.write(portsc, 0x200 | (1 << 22));
    driver.write(0x40, u32::from(running));
    (driver, portsc)
}

/// Card #3095: a machine that sleeps stopped its controller, and a key of a
/// suspended keyboard asks for the wake. The port is then in Resume. Card
/// #3105: a controller that still runs puts the port there at the key, and
/// the key asks for the wake all the same, until the guest takes the port
/// back to U0.
#[test]
fn a_key_of_a_suspended_keyboard_asks_for_the_wake_of_the_machine() {
    for running in [false, true] {
        let (mut driver, portsc) = suspended_keyboard(running);
        assert!(!driver.hc.wakes_machine());
        driver.hc.inject_key("a", true).unwrap();
        let state = if running { 15 } else { 3 };
        assert_eq!(driver.read(portsc) >> 5 & 15, state, "running: {running}");
        assert!(driver.hc.wakes_machine(), "running: {running}");
        assert_eq!(driver.read(portsc) >> 5 & 15, 15);
        driver.write(portsc, 0x200 | (1 << 16));
        assert!(!driver.hc.wakes_machine(), "the port is in U0");
    }
}

/// Card #3105, stop G680: a guest that puts its machine to sleep stops the
/// controller and saves its state. After the wake it writes the registers
/// again, the event ring's table among them, restores the state and goes on
/// (xHCI 4.23.2). The next event is then behind the last one, and not at the
/// start of the ring, where the guest looks for none. A snapshot between the
/// two keeps what was saved.
#[test]
fn a_restored_controller_goes_on_in_its_event_ring() {
    for snapshot in [false, true] {
        let mut driver = Driver::new();
        driver.enumerate();
        let place = driver.event;
        assert!(place > 0x3000 + 16, "events came before the sleep");
        driver.write(0x40, 0);
        driver.write(0x40, 1 << 8);
        assert_eq!(driver.read(0x40) & (3 << 8), 0, "the bit reads 0");
        assert_eq!(driver.read(0x44) & 0x700, 0, "saved, with no error");
        if snapshot {
            let saved = driver.hc.save_state().unwrap();
            driver.write(0x40, 2);
            driver.hc.restore_state(&saved).unwrap();
        }
        driver.write(0x1028, 1);
        driver.write(0x1030, 0x2000);
        driver.write(0x1034, 0);
        driver.write(0x1038, place as u32);
        driver.write(0x103c, 0);
        // The command ring goes on at a pointer of 64 bytes.
        driver.command = driver.command.next_multiple_of(64);
        driver.write(0x58, driver.command as u32 | 1);
        driver.write(0x40, 1 << 9);
        assert_eq!(driver.read(0x44) & 0x701, 1, "restored, with no error");
        driver.write(0x40, 5);
        // A no-op command: `event` looks for its answer at `place`.
        assert_eq!(driver.command(23, 0, 0).status >> 24, 1);
        assert_eq!(driver.event, place + 16);
        // The device behind its slot still answers.
        driver.configure();
    }
}

/// Card #3105: with nothing saved, a restore is a restore error (xHCI
/// 5.4.2), which the guest clears, and a reset of the controller drops what
/// was saved.
#[test]
fn a_restore_with_nothing_saved_is_a_restore_error() {
    let mut driver = Driver::new();
    driver.start();
    driver.write(0x40, 1 << 9);
    assert_eq!(driver.read(0x44) & (1 << 10), 0, "not while it runs");
    driver.write(0x40, 0);
    driver.write(0x40, 1 << 9);
    assert_eq!(driver.read(0x44) & (1 << 10), 1 << 10);
    driver.write(0x44, 1 << 10);
    assert_eq!(driver.read(0x44) & (1 << 10), 0);
    driver.write(0x40, 1 << 8);
    driver.write(0x40, 2);
    driver.write(0x40, 1 << 9);
    assert_eq!(driver.read(0x44) & (1 << 10), 1 << 10);
}

/// The CM4's xHCI behind an MMIO front end (phase raspi RG4, card RC7):
/// no guest reaches its command register, so memory decoding and bus
/// mastering are on, and stay on across a reset; without them the
/// controller would run no ring.
#[test]
fn a_platform_controller_masters_the_bus_without_a_command_register_write() {
    use crate::Resettable;
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x1_0000)]).unwrap();
    let mut hc = XhciController::new("xhci", mem, Arc::new(Interrupts::default()), None);
    assert_eq!(hc.config_read(1) & 0x6, 0);
    hc.as_platform_device();
    assert_eq!(hc.config_read(1) & 0x6, 0x6);
    hc.reset().unwrap();
    assert_eq!(hc.config_read(1) & 0x6, 0x6, "kept across a reset");
}

/// Address Device on `port` and the route string `route` for a new slot
/// whose output context is at `output` and whose control ring is at
/// `ring`; the completion code.
fn address_behind(d: &mut Driver, port: u32, route: u32, output: u64, ring: u64) -> u32 {
    let t = d.command(9, 0, 0);
    assert_eq!(t.status >> 24, 1);
    d.slot = t.control >> 24;
    d.control = ring;
    d.mem64(0x4000 + u64::from(d.slot) * 8, output);
    d.mem32(0x6000, 0);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27) | route);
    d.mem32(0x6024, port << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, ring | 1);
    d.command(11, 0x6000, d.slot << 24).status >> 24
}

/// Asahi Z17's F2: the keyboard and the tablet behind a hub in one root
/// port. The xHCI reaches each through the route string of its Slot
/// Context once the hub has enabled its port: Address Device, control
/// transfers and the keyboard's reports. A route to an empty or disabled
/// hub port fails Address Device, a second slot on the same route is a
/// context error, and the display's input finds both devices on the hub.
#[test]
fn a_keyboard_and_a_tablet_behind_a_hub_are_reached_by_their_route_strings() {
    let mut d = Driver::new();
    d.hc.detach(5).unwrap();
    let mut hub = super::Hub::new(super::LAN7515_HUB);
    hub.attach(1, Box::new(super::Keyboard::new("k"))).unwrap();
    hub.attach(2, Box::new(super::Tablet::new("t"))).unwrap();
    d.hc.attach(6, Box::new(hub)).unwrap();
    assert!(d.hc.has_keyboard());
    d.start();
    d.write(0x490, 0x210);
    assert_eq!(d.event(34).parameter, 6 << 24);
    // The hub: configured, its ports 1 and 2 powered and reset.
    assert_eq!(address_behind(&mut d, 6, 0, 0x5000, 0x7000), 1);
    let hub_slot = d.slot;
    d.control([0, 9, 1, 0, 0, 0, 0, 0], 0);
    // Port 1 powered but not reset: its device is not reachable yet.
    d.control([0x23, 3, 8, 0, 1, 0, 0, 0], 0);
    let hub_ring = d.control;
    assert_eq!(address_behind(&mut d, 6, 1, 0x5400, 0xb000), 4);
    assert_eq!(d.command(10, 0, d.slot << 24).status >> 24, 1);
    d.slot = hub_slot;
    d.control = hub_ring;
    for port in [1, 2] {
        d.control([0x23, 3, 8, 0, port, 0, 0, 0], 0);
        d.control([0x23, 3, 4, 0, port, 0, 0, 0], 0);
    }
    // Hub port 3 is empty.
    assert_eq!(address_behind(&mut d, 6, 3, 0x5400, 0xb000), 4);
    assert_eq!(d.command(10, 0, d.slot << 24).status >> 24, 1);

    // The tablet on hub port 2: its device descriptor.
    assert_eq!(address_behind(&mut d, 6, 2, 0x5800, 0xc000), 1);
    d.control([0x80, 6, 0, 1, 0, 0, 18, 0], 18);
    let mut descriptor = [0; 18];
    d.mem
        .read_slice(&mut descriptor, GuestAddress(0x9000))
        .unwrap();
    assert_eq!(&descriptor[8..12], &[0x27, 6, 1, 0]);
    // A second slot on the same route.
    assert_eq!(address_behind(&mut d, 6, 2, 0x5c00, 0xd000), 19);
    assert_eq!(d.command(10, 0, d.slot << 24).status >> 24, 1);

    // The keyboard on hub port 1: configured, and a key reaches its
    // interrupt endpoint.
    assert_eq!(address_behind(&mut d, 6, 1, 0x5400, 0xb000), 1);
    d.control([0x80, 6, 0, 2, 0, 0, 18, 0], 18);
    d.mem
        .read_slice(&mut descriptor, GuestAddress(0x9000))
        .unwrap();
    // The interface's protocol: a boot keyboard.
    assert_eq!(descriptor[16], 1);
    d.configure();
    d.queue_report();
    d.hc.inject_key("a", true).unwrap();
    assert_eq!(d.event(32).parameter, 0x8000);
    assert_eq!(d.report()[2], 4);
    // The tablet takes the display's pointer through the hub.
    d.hc.inject_pointer(PointerEvent {
        x: 1,
        y: 2,
        buttons: 0,
        wheel: 0,
    })
    .unwrap();
}

/// A bus in front of the controller's memory for the test below: bus
/// address `SHIFT + n` is address `n` of the memory, and an address below
/// `SHIFT` does not translate.
struct Shifted {
    mem: GuestMemory,
    accesses: std::sync::atomic::AtomicUsize,
}

const SHIFT: u64 = 0x40_0000;

impl super::BusMemory for Shifted {
    fn read(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.accesses
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        address >= SHIFT
            && self
                .mem
                .read_slice(bytes, GuestAddress(address - SHIFT))
                .is_ok()
    }

    fn write(&self, address: u64, bytes: &[u8]) -> bool {
        self.accesses
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        address >= SHIFT
            && self
                .mem
                .write_slice(bytes, GuestAddress(address - SHIFT))
                .is_ok()
    }
}

/// A controller that the machine gave a bus does every DMA on it (phase
/// macos-m1, MC7d): the segment table of the event ring, the command ring
/// and the event of a No Op command are found at bus addresses, which the
/// memory the controller was made with does not hold, and an address that
/// the bus does not translate is a host controller error, as a failed
/// access of that memory is.
#[test]
fn a_controller_with_a_bus_does_its_dma_through_the_bus() {
    let mut d = Driver::new();
    let bus = Arc::new(Shifted {
        mem: d.mem.clone(),
        accesses: Default::default(),
    });
    d.hc.set_bus(bus.clone());
    let start = |d: &mut Driver, commands: u64| {
        d.hc.config_write(1, 0, &6u16.to_le_bytes());
        d.write(0x40, 2);
        d.mem64(0x2000, SHIFT + 0x3000);
        d.mem32(0x2008, 256);
        d.write(0x1028, 1);
        d.write(0x1030, (SHIFT + 0x2000) as u32);
        d.write(0x1038, (SHIFT + 0x3000) as u32);
        d.write(0x58, commands as u32 | 1);
        d.write(0x70, (SHIFT + 0x4000) as u32);
        d.write(0x78, 64);
        d.write(0x40, 1);
        // A No Op command (type 23), then the doorbell of the command ring.
        d.trb(0x1000, 0, 0, 23 << 10);
        d.write(0x2000, 0);
    };
    start(&mut d, SHIFT + 0x1000);
    let event = Trb::read(&d.mem, 0x3000).unwrap();
    assert_eq!(event.kind(), 33, "the command completion");
    assert_eq!(event.status >> 24, 1, "success");
    assert_eq!(event.parameter, SHIFT + 0x1000, "the command's bus address");
    assert!(bus.accesses.load(std::sync::atomic::Ordering::Relaxed) >= 3);
    assert_eq!(d.read(0x44) & 0x1001, 0, "the controller runs");

    // The command ring at an address that the bus does not translate.
    start(&mut d, 0x1000);
    assert_eq!(
        d.read(0x44) & 0x1001,
        0x1001,
        "halted with a host controller error"
    );
}

/// The host of one type C receptacle (phase macos-m1, MC7d): two root
/// ports, the USB 2 one first, as the two port nodes below `usb-drd<n>` of
/// the J293's tree number them (`port` = 1 for the high speed node and 2
/// for the SuperSpeed node). The structural parameters and the two
/// protocol capabilities (xHCI 5.3.3 and 7.2) say so, a USB 2 device goes
/// into root port 1 alone, and a reset keeps the layout.
#[test]
fn a_type_c_host_has_one_usb2_root_port_and_one_usb3_root_port() {
    use crate::Resettable;
    let mut d = Driver::new();
    assert_eq!(d.read(4) >> 24, 8, "qemu-xhci's eight");
    assert!(
        d.hc.as_type_c_host().is_err(),
        "the tablet of root port 5 has no port in the layout"
    );
    let tablet = d.hc.detach(super::TABLET_PORT).unwrap();
    d.hc.as_type_c_host().unwrap();
    for pass in ["before a reset", "after a reset"] {
        assert_eq!(d.read(4) >> 24, 2, "{pass}");
        // Each capability: the major revision in the top byte of the
        // first word, the first port and the count of ports in the third.
        assert_eq!(d.read(0x20) >> 24, 2, "{pass}");
        assert_eq!(d.read(0x28) & 0xffff, (1 << 8) | 1, "{pass}");
        assert_eq!(d.read(0x30) >> 24, 3, "{pass}");
        assert_eq!(d.read(0x38) & 0xffff, (1 << 8) | 2, "{pass}");
        d.hc.reset().unwrap();
    }
    assert!(d.hc.attach(3, Box::new(super::Tablet::default())).is_err());
    assert!(
        d.hc.attach(2, Box::new(super::Tablet::default())).is_err(),
        "a USB 2 device in the USB 3 root port"
    );
    assert_eq!(d.read(0x440) & 1, 0, "root port 1 is empty");
    d.hc.attach(super::TYPE_C_USB2_PORT, tablet).unwrap();
    let port = d.read(0x440);
    assert_eq!(port & 1, 1, "connected");
    assert_eq!((port >> 5) & 15, 0, "a USB 2 port with a device is in U0");
    assert!(!d.hc.port_free(super::TYPE_C_USB2_PORT));
    assert!(d.hc.port_free(2));
}

/// A level line that keeps what it was last set to.
#[derive(Default)]
struct Level(std::sync::atomic::AtomicBool);
impl crate::IrqLine for Level {
    fn set_level(&self, high: bool) {
        self.0.store(high, std::sync::atomic::Ordering::SeqCst);
    }
}
impl Level {
    fn high(&self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// A controller whose secondary interrupters have lines of their own
/// (phase macos-m1, MC7d): the host of a DWC3 has one interrupt output
/// for each interrupter, the four interrupts of `usb-drd<n>` in the
/// J293's tree. The structural parameters report the interrupters with a
/// line, the event of a TD whose interrupter target is 1 (xHCI 4.11.2:
/// the target field of the TRB) raises the second line and not the first,
/// the line falls when the driver has taken the event, and a reset of the
/// controller lowers it.
#[test]
fn an_event_for_a_secondary_interrupter_raises_the_line_of_that_interrupter() {
    use crate::Resettable;
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x100000)]).unwrap();
    let lines: Vec<Arc<Level>> = (0..3).map(|_| Arc::new(Level::default())).collect();
    let mut hc = XhciController::new(
        "xhci0",
        mem.clone(),
        Arc::new(Interrupts::default()),
        Some(lines[0].clone()),
    );
    hc.set_interrupter_lines(vec![lines[1].clone(), lines[2].clone()]);
    let mut d = Driver::with_memory(mem);
    d.hc = hc;
    assert_eq!((d.read(4) >> 8) & 0x7ff, 3, "the interrupters with a line");
    // The driver's start with no MSI-X: the event ring of interrupter 0
    // at 0x3000 and the one of interrupter 1 at 0xb000.
    d.hc.config_write(1, 0, &6u16.to_le_bytes());
    d.write(0x40, 2);
    d.mem64(0x2000, 0x3000);
    d.mem32(0x2008, 256);
    d.mem64(0x2100, 0xb000);
    d.mem32(0x2108, 16);
    for (bank, table, ring) in [(0x1020, 0x2000, 0x3000), (0x1040, 0x2100, 0xb000)] {
        d.write(bank + 8, 1);
        d.write(bank + 0x10, table);
        d.write(bank + 0x18, ring);
        d.write(bank, 2);
    }
    d.write(0x58, 0x1001);
    d.write(0x70, 0x4000);
    d.write(0x78, 64);
    d.write(0x40, 5);
    // The tablet of root port 5 gets a slot and an address, with every
    // event on interrupter 0.
    d.write(0x480, 0x210);
    assert_eq!(d.event(34).parameter, 5 << 24);
    let t = d.command(9, 0, 0);
    d.slot = t.control >> 24;
    d.mem64(0x4000 + u64::from(d.slot) * 8, 0x5000);
    d.mem32(0x6004, 3);
    d.mem32(0x6020, (3 << 20) | (1 << 27));
    d.mem32(0x6024, 5 << 16);
    d.mem32(0x6044, (4 << 3) | (64 << 16));
    d.mem64(0x6048, 0x7001);
    assert_eq!(d.command(11, 0x6000, d.slot << 24).status >> 24, 1);
    assert!(!lines[0].high(), "interrupter 0 has no event left");
    assert!(!lines[1].high());

    // GET_DESCRIPTOR(device), the status stage with interrupter target 1.
    let queue = |d: &mut Driver, at: u64| {
        d.trb(
            at,
            u64::from_le_bytes([0x80, 6, 0, 1, 0, 0, 18, 0]),
            8,
            (2 << 10) | 64 | (3 << 16),
        );
        d.trb(at + 16, 0x9000, 18, (3 << 10) | (1 << 16));
        d.trb(at + 32, 0, 1 << 22, (4 << 10) | 32);
        d.write(0x2000 + u64::from(d.slot) * 4, 1);
    };
    queue(&mut d, 0x7000);
    let event = Trb::read(&d.mem, 0xb000).unwrap();
    assert_eq!(event.kind(), 32, "a transfer event in the second ring");
    assert_eq!(event.status >> 24, 1);
    assert!(lines[1].high(), "the line of interrupter 1");
    assert!(!lines[0].high(), "not the one of interrupter 0");
    assert!(!lines[2].high());
    // The driver takes the event: the dequeue pointer with the busy bit.
    d.write(0x1058, 0xb010 | 8);
    assert!(!lines[1].high(), "taken");

    queue(&mut d, 0x7030);
    assert!(lines[1].high());
    d.hc.reset().unwrap();
    assert!(!lines[1].high(), "a reset lowers every line");
}

/// A root port with a reset time (phase macos-m1, MC7e, Y22) holds its
/// reset: the write of Port Reset leaves the bit at 1 and the port
/// disabled with no change reported (xHCI 4.19.5: the bit is 1 until the
/// reset has ended), a second write of the bit while the reset runs
/// starts no second reset, and after the time the port is enabled with
/// one reset change and one port status change event. The driver of
/// macOS 13.5 writes the bit again when the change comes before the 50 ms
/// of a root port's reset (USB 2.0 7.1.7.5): in run `b1`, 3796 resets
/// and as many events in 45 ms against a port that completed each one
/// inside the write. A reset of the controller ends a port's reset.
#[test]
fn a_root_port_with_a_reset_time_holds_its_reset_and_reports_one_change() {
    use std::time::Duration;
    const PORTSC: u64 = 0x480;
    const PR: u32 = 1 << 4;
    const PED: u32 = 1 << 1;
    const PRC: u32 = 1 << 21;
    let present = |d: &Driver| Trb::read(&d.mem, d.event).unwrap().control & 1 == 1;
    let mut d = Driver::new();
    d.hc.set_port_reset_time(Duration::from_millis(30));
    d.start();
    d.write(PORTSC, 0x200 | PR);
    let port = d.read(PORTSC);
    assert_eq!(port & (PR | PED | PRC), PR, "the reset runs");
    d.write(PORTSC, 0x200 | PR);
    d.hc.poll();
    assert_eq!(d.read(PORTSC) & (PR | PED | PRC), PR, "still the first");
    assert!(!present(&d), "no event while the reset runs");

    std::thread::sleep(Duration::from_millis(40));
    d.hc.poll();
    assert_eq!(d.read(PORTSC) & (PR | PED | PRC), PED | PRC, "ended");
    assert_eq!(d.event(34).parameter, 5 << 24);
    d.hc.poll();
    assert!(!present(&d), "one event for the two writes");

    // The driver clears the change and resets the port once more: a
    // whole reset again.
    d.write(PORTSC, 0x200 | PRC);
    d.write(PORTSC, 0x200 | PR);
    assert_eq!(d.read(PORTSC) & (PR | PED | PRC), PR);
    // A reset of the controller, in the middle of it.
    d.write(0x40, 2);
    assert_eq!(d.read(PORTSC) & PR, 0, "the controller's reset ends it");
    std::thread::sleep(Duration::from_millis(40));
    d.hc.poll();
    assert_eq!(
        d.read(PORTSC) & (PED | PRC),
        0,
        "and nothing completes later"
    );
}
/// A controller with a larger BAR (phase macos-m1, MC7f, stop G4) decodes
/// the whole of it: its own registers where they were, and after them
/// bytes that read 0 and take no write. The driver of macOS 13.5 takes
/// the xHCI behind the PCIe host of a J274 for the part that the tree
/// names, and reads and writes three words of it from 0x8094 to 0x80ec
/// before it starts the controller (run `f1`: the offsets are from our
/// model's log of that run). With the 16 KiB BAR those accesses left the
/// kernel's mapping of the BAR, two pages on, into whatever the kernel
/// mapped there.
#[test]
fn a_controller_with_a_larger_bar_decodes_all_of_it_and_keeps_nothing_past_its_registers() {
    use super::BAR_SIZE;
    const VENDOR: [u64; 3] = [0x8094, 0x80c0, 0x80ec];
    const SIZE: u64 = 0x1_0000;
    let mut d = Driver::new();
    assert_eq!(d.hc.bars()[0].size, BAR_SIZE, "qemu-xhci's size");
    for refused in [0, BAR_SIZE / 2, SIZE + 0x4000] {
        assert!(d.hc.set_bar_size(refused).is_err(), "{refused:#x}");
    }
    assert_eq!(d.hc.bars()[0].size, BAR_SIZE);
    d.hc.set_bar_size(SIZE).unwrap();
    assert_eq!(d.hc.bars()[0].size, SIZE);
    for offset in VENDOR {
        assert!(offset + 4 <= SIZE && offset >= BAR_SIZE, "{offset:#x}");
    }
    let before = d.hc.save_state().unwrap();
    // The capability registers are where they were.
    assert_eq!(d.read(0) & 0xff, 0x40, "CAPLENGTH");
    for offset in VENDOR.into_iter().chain([BAR_SIZE, SIZE - 4]) {
        let mut word = [0xa5u8; 4];
        d.hc.bar_read(0, offset, &mut word);
        assert_eq!(word, [0; 4], "{offset:#x} reads 0");
        d.hc.bar_write(0, offset, &[0xff; 4]);
        d.hc.bar_read(0, offset, &mut word);
        assert_eq!(word, [0; 4], "{offset:#x} keeps nothing");
    }
    // An access that crosses the end of the registers stops there.
    let mut tail = [0xa5u8; 8];
    d.hc.bar_read(0, BAR_SIZE - 4, &mut tail);
    assert_eq!(tail[4..], [0; 4]);
    assert_eq!(
        d.hc.save_state().unwrap(),
        before,
        "no state past the registers"
    );
    // The size is the machine's choice, not state: a reset keeps it.
    d.write(0x40, 2);
    assert_eq!(d.hc.bars()[0].size, SIZE);
}
