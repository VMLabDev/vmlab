//! The DWC2 driven as Linux's `dwc_otg` drives it in buffer DMA mode: the
//! board's hub on the root port, a keyboard and the LAN9514's network
//! function behind it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::Dwc2;
use crate::pl031::Clock;
use crate::qtest_oracle::Line;
use crate::usb::net::Connection;
use crate::usb::net::smsc95xx::Smsc95xx;
use crate::usb::{Hub, Keyboard, LAN9514_HUB};
use crate::{BusDevice, GuestMemory, Resettable};

#[derive(Default)]
struct TestClock(AtomicU64);

impl Clock for TestClock {
    fn now_ns(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

const BUS: u32 = 0xc000_0000;

struct Host {
    dwc2: Dwc2,
    wire: Arc<parking_lot::Mutex<crate::usb::net::Wire>>,
    mem: GuestMemory,
    line: Arc<Line>,
    clock: Arc<TestClock>,
}

impl Host {
    fn new() -> Self {
        let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
        let line = Arc::new(Line::default());
        let clock = Arc::new(TestClock::default());
        let mut hub = Hub::new(LAN9514_HUB);
        let nic = Smsc95xx::new([2, 0, 0, 0, 0, 1], Connection::new(None).unwrap());
        let wire = nic.connection().wire();
        hub.attach(1, Box::new(nic)).unwrap();
        hub.attach(2, Box::new(Keyboard::new("k"))).unwrap();
        let mut dwc2 = Dwc2::new(
            "dwc2",
            mem.clone(),
            0x3fff_ffff,
            line.clone(),
            clock.clone(),
        );
        dwc2.attach(Box::new(hub)).unwrap();
        Self {
            dwc2,
            wire,
            mem,
            line,
            clock,
        }
    }

    fn read(&mut self, offset: u64) -> u32 {
        let mut data = [0u8; 4];
        self.dwc2.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(&mut self, offset: u64, value: u32) {
        self.dwc2.write(offset, &value.to_le_bytes());
    }

    fn channel(n: u64, offset: u64) -> u64 {
        0x500 + 0x20 * n + offset
    }

    /// Run a transfer on channel `n` and return HCINT, then clear it.
    #[allow(clippy::too_many_arguments)]
    fn transfer(
        &mut self,
        n: u64,
        address: u32,
        endpoint: u32,
        into: bool,
        kind: u32,
        size: u32,
        pid: u32,
        dma: u32,
    ) -> u32 {
        let mps = if endpoint == 0 { 64 } else { 512 };
        let packets = size.div_ceil(mps).max(1);
        let hcchar = mps | endpoint << 11 | u32::from(into) << 15 | kind << 18 | address << 22;
        self.write(Self::channel(n, 0x0c), 0x7ff);
        self.write(Self::channel(n, 0x10), pid << 29 | packets << 19 | size);
        self.write(Self::channel(n, 0x14), BUS + dma);
        self.write(Self::channel(n, 0x00), hcchar | 1 << 31);
        self.read(Self::channel(n, 0x08))
    }

    fn clear(&mut self, n: u64) {
        self.write(Self::channel(n, 0x08), 0x7ff);
    }

    /// A control transfer in its three stages on channel 0.
    fn control(&mut self, address: u32, setup: [u8; 8], data: Option<usize>) -> Vec<u8> {
        self.mem.write_slice(&setup, GuestAddress(0x1000)).unwrap();
        assert_eq!(self.transfer(0, address, 0, false, 0, 8, 3, 0x1000), 0x3);
        self.clear(0);
        let mut reply = Vec::new();
        if let Some(length) = data {
            assert_eq!(
                self.transfer(0, address, 0, true, 0, length as u32, 2, 0x2000),
                0x3
            );
            self.clear(0);
            let left = (self.read(Self::channel(0, 0x10)) & 0x7_ffff) as usize;
            reply = vec![0u8; length - left];
            self.mem
                .read_slice(&mut reply, GuestAddress(0x2000))
                .unwrap();
        }
        assert_eq!(
            self.transfer(0, address, 0, data.is_none(), 0, 0, 2, 0x3000),
            0x3
        );
        self.clear(0);
        reply
    }

    fn enumerate(&mut self, address: u8) -> Vec<u8> {
        let device = self.control(0, [0x80, 6, 0, 1, 0, 0, 18, 0], Some(18));
        self.control(0, [0, 5, address, 0, 0, 0, 0, 0], None);
        self.control(u32::from(address), [0, 9, 1, 0, 0, 0, 0, 0], None);
        device
    }
}

#[test]
fn a_keyboard_behind_the_hub_is_enumerated_and_types() {
    let mut host = Host::new();
    host.write(0x008, 0x21);
    host.write(0x018, 1 << 24 | 1 << 25);
    host.write(0x418, 0xff);
    // The connection on the root port raises the port interrupt.
    assert!(host.line.high());
    assert_eq!(host.read(0x440) & 0x3, 0x3);
    host.write(0x440, 1 << 12 | 1 << 1);
    host.write(0x440, 1 << 12 | 1 << 8);
    host.write(0x440, 1 << 12);
    // Enabled at high speed.
    assert_eq!(host.read(0x440) & 0x6_000d, 0xd);
    host.write(0x440, 1 << 12 | 1 << 3);
    assert!(!host.line.high());

    let hub = host.enumerate(1);
    assert_eq!(&hub[8..12], &[0x24, 0x04, 0x14, 0x95]);
    // Power port 2 and reset it: the keyboard answers at address 0.
    host.control(1, [0x23, 3, 8, 0, 2, 0, 0, 0], None);
    host.control(1, [0x23, 3, 4, 0, 2, 0, 0, 0], None);
    let status = host.control(1, [0xa3, 0, 0, 0, 2, 0, 4, 0], Some(4));
    assert_eq!(status, vec![0x03, 0x05, 0x11, 0x00]);
    // The hub's status change endpoint names port 2.
    assert_eq!(host.transfer(1, 1, 1, true, 3, 1, 0, 0x4000), 0x3);
    host.clear(1);
    let mut bitmap = [0u8];
    host.mem
        .read_slice(&mut bitmap, GuestAddress(0x4000))
        .unwrap();
    assert_eq!(bitmap[0], 1 << 2);
    let keyboard = host.enumerate(2);
    assert_eq!(&keyboard[8..12], &[0x27, 0x06, 0x01, 0x00]);
    // Nothing typed: the interrupt endpoint NAKs and halts.
    assert_eq!(host.transfer(2, 2, 1, true, 3, 8, 0, 0x5000), 0x12);
    assert_eq!(host.read(Host::channel(2, 0x00)) >> 31, 0);
    host.clear(2);
    host.dwc2.inject_key("a", true).unwrap();
    assert_eq!(host.transfer(2, 2, 1, true, 3, 8, 0, 0x5000), 0x3);
    let mut report = [0u8; 8];
    host.mem
        .read_slice(&mut report, GuestAddress(0x5000))
        .unwrap();
    assert_eq!(report, [0, 0, 4, 0, 0, 0, 0, 0]);
    // An address that nobody has: a transaction error.
    assert_eq!(host.transfer(3, 9, 0, false, 0, 8, 3, 0x1000), 0x82);
}

#[test]
fn a_nakd_bulk_in_waits_on_its_channel_until_a_frame_arrives() {
    let mut host = Host::new();
    host.write(0x008, 0x21);
    host.write(0x440, 1 << 12 | 1 << 8);
    host.write(0x440, 1 << 12);
    host.enumerate(1);
    host.control(1, [0x23, 3, 8, 0, 1, 0, 0, 0], None);
    host.control(1, [0x23, 3, 4, 0, 1, 0, 0, 0], None);
    let nic = host.enumerate(3);
    assert_eq!(&nic[8..12], &[0x24, 0x04, 0x00, 0xec]);
    // Receive on.
    host.mem
        .write_slice(&4u32.to_le_bytes(), GuestAddress(0x6000))
        .unwrap();
    host.mem
        .write_slice(&[0x40, 0xa0, 0, 0, 0, 1, 4, 0], GuestAddress(0x1000))
        .unwrap();
    assert_eq!(host.transfer(0, 3, 0, false, 0, 8, 3, 0x1000), 0x3);
    host.clear(0);
    assert_eq!(host.transfer(0, 3, 0, false, 0, 4, 2, 0x6000), 0x3);
    host.clear(0);
    assert_eq!(host.transfer(0, 3, 0, true, 0, 0, 2, 0x3000), 0x3);
    host.clear(0);
    // A bulk IN with nothing received: the channel stays enabled.
    assert_eq!(host.transfer(1, 3, 1, true, 2, 4096, 0, 0x8000), 0);
    assert_eq!(host.read(Host::channel(1, 0x00)) >> 31, 1);
    host.clock.0.fetch_add(1_000_000, Ordering::SeqCst);
    host.dwc2.advance();
    assert_eq!(host.read(Host::channel(1, 0x08)), 0);
    // The start of a frame was seen.
    assert_ne!(host.read(0x014) & (1 << 3), 0);
    let mut frame = vec![0xffu8; 6];
    frame.extend([2, 0, 0, 0, 0, 9, 0x08, 0x06]);
    frame.resize(60, 0xab);
    {
        use crate::nic::LinkClient;
        assert!(host.wire.lock().receive(&frame));
    }
    host.dwc2.advance();
    assert_eq!(host.read(Host::channel(1, 0x08)), 0x3);
    let left = host.read(Host::channel(1, 0x10)) & 0x7_ffff;
    assert_eq!(left, 4096 - (4 + 60 + 4));
    let mut header = [0u8; 4];
    host.mem
        .read_slice(&mut header, GuestAddress(0x8000))
        .unwrap();
    assert_eq!(u32::from_le_bytes(header) >> 16, 64);
    host.clear(1);
    assert_eq!(host.transfer(1, 3, 1, true, 2, 4096, 0, 0x8000), 0);
    // A halt by the driver ends the wait.
    host.write(Host::channel(1, 0x00), 1 << 31 | 1 << 30);
    assert_eq!(host.read(Host::channel(1, 0x08)), 0x2);
    assert_eq!(host.read(Host::channel(1, 0x00)) >> 31, 0);
    host.dwc2.reset().unwrap();
    assert_eq!(host.read(0x440) & 0x7, 0x3);
}

/// RG7 for B1 (card RC13): a snapshot of the DWC2 holds its registers, its
/// channels, and the hub with its devices at their addresses. Restored into
/// a new machine of the same board, the keyboard at address 3 types at
/// once, the network function keeps what the driver set, and a board with
/// other devices refuses the section.
#[test]
fn a_snapshot_brings_the_dwc2_its_hub_and_their_devices_back() {
    use crate::Snapshot;
    let mut host = Host::new();
    host.write(0x008, 0x21);
    host.write(0x018, 1 << 25);
    host.write(0x440, 1 << 12 | 1 << 8);
    host.write(0x440, 1 << 12);
    host.enumerate(1);
    // The network function on port 1 at address 2, the keyboard on port 2
    // at address 3: one port reset at a time, as the hub driver does.
    for (port, address) in [(1u8, 2u8), (2, 3)] {
        host.control(1, [0x23, 3, 8, 0, port, 0, 0, 0], None);
        host.control(1, [0x23, 3, 4, 0, port, 0, 0, 0], None);
        host.control(1, [0x23, 1, 20, 0, port, 0, 0, 0], None);
        host.enumerate(address);
    }
    // The driver writes MAC_CR (0x100) of the network function.
    host.mem
        .write_slice(&0x0c_u32.to_le_bytes(), GuestAddress(0x6000))
        .unwrap();
    host.mem
        .write_slice(&[0x40, 0xa0, 0, 0, 0, 1, 4, 0], GuestAddress(0x1000))
        .unwrap();
    assert_eq!(host.transfer(0, 2, 0, false, 0, 8, 3, 0x1000), 0x3);
    host.clear(0);
    assert_eq!(host.transfer(0, 2, 0, false, 0, 4, 2, 0x6000), 0x3);
    host.clear(0);
    assert_eq!(host.transfer(0, 2, 0, true, 0, 0, 2, 0x3000), 0x3);
    host.clear(0);
    host.clock.0.store(5_000_000, Ordering::SeqCst);
    let saved = host.dwc2.save_state().unwrap();

    let mut back = Host::new();
    back.clock.0.store(5_000_000, Ordering::SeqCst);
    back.dwc2.restore_state(&saved).unwrap();
    assert_eq!(back.dwc2.save_state().unwrap(), saved);
    assert_eq!(back.read(0x008), 0x21);
    assert_eq!(back.read(0x440) & 0x5, 0x5, "the port is still enabled");
    back.dwc2.inject_key("a", true).unwrap();
    assert_eq!(back.transfer(2, 3, 1, true, 3, 8, 0, 0x5000), 0x3);
    let mut report = [0u8; 8];
    back.mem
        .read_slice(&mut report, GuestAddress(0x5000))
        .unwrap();
    assert_eq!(report, [0, 0, 4, 0, 0, 0, 0, 0]);
    let mac_cr = back.control(2, [0xc0, 0xa1, 0, 0, 0, 1, 4, 0], Some(4));
    assert_eq!(mac_cr, 0x0c_u32.to_le_bytes());

    // A hub with no network function on port 1 is another board.
    let mut other = Host::new();
    let mut hub = Hub::new(LAN9514_HUB);
    hub.attach(2, Box::new(Keyboard::new("k"))).unwrap();
    let mut dwc2 = Dwc2::new(
        "dwc2",
        other.mem.clone(),
        0x3fff_ffff,
        other.line.clone(),
        other.clock.clone(),
    );
    dwc2.attach(Box::new(hub)).unwrap();
    other.dwc2 = dwc2;
    assert!(other.dwc2.restore_state(&saved).is_err());
    assert!(other.dwc2.restore_state(&saved[..saved.len() - 1]).is_err());
}
