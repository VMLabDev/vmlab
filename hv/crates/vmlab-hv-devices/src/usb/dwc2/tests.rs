//! The DWC2 driven as Linux's `dwc_otg` drives it in buffer DMA mode: the
//! board's hub on the root port, a keyboard and the LAN9514's network
//! function behind it. And the steps of the upstream `dwc2` driver's host
//! init that `dwc_otg` does not take (card RC13b).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use vm_memory::{Bytes, GuestAddress};

use super::Dwc2;
use crate::pl031::Clock;
use crate::qtest_oracle::Line;
use crate::usb::net::Connection;
use crate::usb::net::smsc95xx::Smsc95xx;
use crate::usb::{Hub, Keyboard, LAN9514_HUB};
use crate::{BusDevice, GuestMemory, Resettable, Snapshot};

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
fn masking_a_pending_host_channel_drops_the_interrupt_until_unmasked() {
    let mut host = Host::new();
    host.write(0x008, 1); // GAHBCFG global interrupt enable
    host.write(0x018, 1 << 25); // GINTMSK host channel interrupt
    host.write(0x418, 1); // HAINTMSK channel 0
    host.write(Host::channel(0, 0x0c), 1 << 1); // HCINTMSK channel halted
    host.write(Host::channel(0, 0x00), 3 << 30); // halt channel 0
    assert!(host.line.high());

    host.write(0x418, 0);
    assert_eq!(host.read(0x014) & (1 << 25), 0);
    assert!(!host.line.high());
    assert_eq!(host.read(0x414), 1);
    assert_eq!(host.read(Host::channel(0, 0x08)), 1 << 1);

    // An older snapshot could retain HCHINT after masking the channel.
    host.dwc2.gintsts |= 1 << 25;
    let saved = host.dwc2.save_state().unwrap();
    host.dwc2.restore_state(&saved).unwrap();
    assert_eq!(host.read(0x014) & (1 << 25), 0);
    assert!(!host.line.high());

    host.write(0x418, 1);
    assert_ne!(host.read(0x014) & (1 << 25), 0);
    assert!(host.line.high());
    host.clear(0);
    assert!(!host.line.high());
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

/// The DWC2 as Linux's upstream `dwc2` driver brings it up (card RC13b):
/// Ubuntu's `config.txt` says `dtoverlay=dwc2`, and that driver runs the
/// controller in place of `dwc_otg`. The steps are those of its own log
/// (`dwc2.dyndbg=+p`) on the Pi 3B under Ubuntu Server 26.04.1, in order:
/// the identity it reads, the core reset, the forced host mode, the FIFO
/// flushes and sizes, `HCFG`, the port's power and reset with the value
/// it logs, then the hub enumerated with the transfer size and packet
/// count capped at what `GHWCFG3` gives.
#[test]
fn the_upstream_dwc2_driver_brings_the_host_up() {
    let mut host = Host::new();
    // Release 2.94a. GHWCFG2's operating mode is 6, a host-only core, so
    // the driver forces `dr_mode` from `otg` to host ("Configuration
    // mismatch. dr_mode forced to host") and never asks the ID pin.
    assert_eq!(host.read(0x040), 0x4f54_294a);
    assert_eq!(host.read(0x048) & 0x7, 6);
    // GHWCFG3: a 15-bit transfer size and an 8-bit packet count. The
    // driver's BCM2835 defaults, 65535 and 511, are capped to these
    // ("dwc2_check_params: Invalid parameter").
    let hwcfg3 = host.read(0x04c);
    let max_transfer = (1u32 << ((hwcfg3 & 0xf) + 11)) - 1;
    let max_packets = (1u32 << (((hwcfg3 >> 4) & 0x7) + 4)) - 1;
    assert_eq!((max_transfer, max_packets), (32767, 255));
    // The core soft reset is done at once, with the AHB master idle.
    host.write(0x010, 1);
    assert_eq!(host.read(0x010), 1 << 31);
    // GUSBCFG's ForceHstMode: the driver waits for GINTSTS.CurMod to read
    // host, which it does at once; the bit stays as written.
    let gusbcfg = host.read(0x00c);
    host.write(0x00c, gusbcfg | 1 << 29);
    assert_eq!(host.read(0x00c), gusbcfg | 1 << 29);
    assert_eq!(host.read(0x014) & 1, 1);
    // The flush of every transmit FIFO and of the receive FIFO.
    host.write(0x010, 0x10 << 6 | 1 << 5);
    assert_eq!(host.read(0x010) & 0x37, 0);
    host.write(0x010, 1 << 4);
    assert_eq!(host.read(0x010) & 0x37, 0);
    // HCFG.FSLSPClkSel = 1, then the FIFO sizes the driver logs, read
    // back as it reads them ("initial grxfsiz=00000400", "new ...").
    assert_eq!(host.read(0x400), 0x200);
    host.write(0x400, 0x201);
    assert_eq!(host.read(0x400), 0x201);
    for (offset, initial, new) in [
        (0x024, 0x0000_0400, 0x0000_0306),
        (0x028, 0x0400_0000, 0x0400_0306),
        (0x100, 0x01f4_0000, 0x01f4_0706),
    ] {
        assert_eq!(host.read(offset), initial, "{offset:#x}");
        host.write(offset, new);
        assert_eq!(host.read(offset), new, "{offset:#x}");
    }
    // DMA, INCR4 bursts and the global interrupt; the mask it logs.
    host.write(0x008, 1 << 5 | 3 << 1 | 1);
    host.write(0x018, 0xf300_0806);
    host.write(0x418, 0xff);
    host.write(0x014, 1 << 28);
    // Port power: the connection raises the port interrupt
    // ("gintsts=05000029" less the start of a frame, which no poll set).
    host.write(0x440, 1 << 12);
    assert!(host.line.high());
    assert_eq!(host.read(0x014) & 0x0500_0021, 0x0500_0021);
    host.write(0x440, 1 << 12 | 1 << 1);
    assert!(!host.line.high());
    // The port reset reads as the driver logs it: "hprt0=00001101".
    host.write(0x440, 1 << 12 | 1 << 8);
    assert_eq!(host.read(0x440), 0x1101);
    host.write(0x440, 1 << 12);
    // Enabled at high speed, its change raising the port interrupt.
    assert_eq!(host.read(0x440), 0x100d);
    assert!(host.line.high());
    host.write(0x440, 1 << 12 | 1 << 3);
    assert!(!host.line.high());
    let hub = host.enumerate(1);
    assert_eq!(&hub[8..12], &[0x24, 0x04, 0x14, 0x95]);
    // A transfer at the capped size and count runs whole: a control IN of
    // 255 packets of 64 bytes asks for 16320 bytes, and the hub's 18-byte
    // device descriptor moves in one packet.
    host.mem
        .write_slice(&[0x80, 6, 0, 1, 0, 0, 18, 0], GuestAddress(0x1000))
        .unwrap();
    assert_eq!(host.transfer(0, 1, 0, false, 0, 8, 3, 0x1000), 0x3);
    host.clear(0);
    let hcchar = 64 | 1 << 15 | 1 << 22;
    let size = 255 * 64;
    host.write(Host::channel(0, 0x0c), 0x7ff);
    host.write(Host::channel(0, 0x10), 2 << 29 | max_packets << 19 | size);
    host.write(Host::channel(0, 0x14), BUS + 0x2000);
    host.write(Host::channel(0, 0x00), hcchar | 1 << 31);
    assert_eq!(host.read(Host::channel(0, 0x08)), 0x3);
    let hctsiz = host.read(Host::channel(0, 0x10));
    assert_eq!(hctsiz & 0x7_ffff, size - 18);
    assert_eq!((hctsiz >> 19) & 0x3ff, max_packets - 1);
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
