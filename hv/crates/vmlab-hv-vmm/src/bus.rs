//! Dispatch of guest port-I/O and MMIO accesses to bus devices.

use parking_lot::Mutex;
use std::sync::Arc;

use vmlab_hv_devices::BusDevice;

/// A bus region: `[base, base+len)` routed to one device.
struct Region {
    base: u64,
    len: u64,
    dev: Arc<Mutex<dyn BusDevice>>,
}

type IoTarget = (Arc<Mutex<dyn BusDevice>>, u64);

/// Port-I/O bus. Unhandled reads fill with `0xFF` and unhandled writes are
/// dropped, matching x86 convention.
#[derive(Default)]
pub struct IoBus {
    regions: Mutex<Vec<Region>>,
}

impl IoBus {
    pub fn new() -> Self {
        IoBus::default()
    }

    /// Register `dev` for port range `[base, base+len)`.
    pub fn register(
        &mut self,
        base: u16,
        len: u16,
        dev: Arc<Mutex<dyn BusDevice>>,
    ) -> Result<(), String> {
        let (base, len) = (base as u64, len as u64);
        let regions = self.regions.get_mut();
        if regions
            .iter()
            .any(|r| base < r.base + r.len && r.base < base + len)
        {
            return Err(format!(
                "port I/O range [{base:#x}, {:#x}) overlaps an existing device",
                base + len
            ));
        }
        regions.push(Region { base, len, dev });
        Ok(())
    }

    /// Whether a registered device decodes `port`.
    pub fn covers(&self, port: u16) -> bool {
        let port = port as u64;
        self.regions
            .lock()
            .iter()
            .any(|r| r.base <= port && port < r.base + r.len)
    }

    /// The device and offset that decode all of `[port, port+len)`, looked
    /// up under the region lock and dispatched outside it.
    fn target(&self, port: u64, len: usize) -> Option<IoTarget> {
        let end = port + len as u64;
        self.regions
            .lock()
            .iter()
            .find(|r| {
                r.base <= port && port < r.base + r.len && end <= (r.base + r.len).min(0x10000)
            })
            .map(|r| (r.dev.clone(), port - r.base))
    }

    /// A multi-byte access that one region does not decode whole is split
    /// into byte lanes, each to the device that decodes it (or open bus).
    pub fn read(&self, port: u16, data: &mut [u8]) {
        let port = port as u64;
        if let Some((dev, offset)) = self.target(port, data.len()) {
            dev.lock().read(offset, data);
            return;
        }
        for (i, byte) in data.iter_mut().enumerate() {
            *byte = 0xff;
            if let Some((dev, offset)) = self.target(port + i as u64, 1) {
                dev.lock().read(offset, std::slice::from_mut(byte));
            }
        }
    }

    pub fn write(&self, port: u16, data: &[u8]) {
        let port = port as u64;
        if let Some((dev, offset)) = self.target(port, data.len()) {
            dev.lock().write(offset, data);
            return;
        }
        for (i, byte) in data.iter().enumerate() {
            if let Some((dev, offset)) = self.target(port + i as u64, 1) {
                dev.lock().write(offset, std::slice::from_ref(byte));
            }
        }
    }

    /// Read a batch of accesses to a single FIFO port (e.g. REP INSW).
    pub fn read_fifo(&self, port: u16, data: &mut [u8]) {
        match self.target(u64::from(port), 1) {
            Some((dev, offset)) => dev.lock().read(offset, data),
            None => data.fill(0xff),
        }
    }

    /// Write a batch of accesses to a single FIFO port (e.g. REP OUTSW).
    pub fn write_fifo(&self, port: u16, data: &[u8]) {
        if let Some((dev, offset)) = self.target(u64::from(port), 1) {
            dev.lock().write(offset, data);
        }
    }
}

/// MMIO bus, same dispatch over 64-bit addresses.
#[derive(Default)]
pub struct MmioBus {
    regions: Vec<Region>,
}

impl MmioBus {
    pub fn new() -> Self {
        MmioBus::default()
    }

    /// Register `dev` for address range `[base, base+len)`.
    pub fn register(
        &mut self,
        base: u64,
        len: u64,
        dev: Arc<Mutex<dyn BusDevice>>,
    ) -> Result<(), String> {
        self.check_overlap(base, len)?;
        self.regions.push(Region { base, len, dev });
        Ok(())
    }

    /// Remove the region exactly covering `[base, base+len)`, if present.
    pub fn unregister(&mut self, base: u64, len: u64) {
        self.regions.retain(|r| !(r.base == base && r.len == len));
    }

    /// Drop every region pointing at this device address (used when a BAR is
    /// reprogrammed).
    pub fn unregister_dev(&mut self, dev: &Arc<Mutex<dyn BusDevice>>) {
        self.regions.retain(|r| !Arc::ptr_eq(&r.dev, dev));
    }

    /// Whether a registered device decodes `addr`.
    pub fn covers(&self, addr: u64) -> bool {
        self.regions
            .iter()
            .any(|r| r.base <= addr && addr < r.base + r.len)
    }

    fn check_overlap(&self, base: u64, len: u64) -> Result<(), String> {
        if self
            .regions
            .iter()
            .any(|r| base < r.base + r.len && r.base < base + len)
        {
            return Err(format!(
                "MMIO range [{base:#x}, {:#x}) overlaps an existing device",
                base + len
            ));
        }
        Ok(())
    }

    pub fn read(&self, addr: u64, data: &mut [u8]) {
        let Some(region) = self
            .regions
            .iter()
            .find(|r| r.base <= addr && addr < r.base + r.len)
        else {
            data.fill(0xFF);
            return;
        };
        let offset = addr - region.base;
        let mut dev = region.dev.lock();
        dev.read(offset, data);
    }

    pub fn write(&self, addr: u64, data: &[u8]) {
        let Some(region) = self
            .regions
            .iter()
            .find(|r| r.base <= addr && addr < r.base + r.len)
        else {
            return;
        };
        let offset = addr - region.base;
        let mut dev = region.dev.lock();
        dev.write(offset, data);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 8-byte scratch device recording writes.
    struct Scratch {
        bytes: [u8; 16],
    }

    impl BusDevice for Scratch {
        fn read(&mut self, offset: u64, data: &mut [u8]) {
            for (i, b) in data.iter_mut().enumerate() {
                let idx = (offset as usize + i).min(self.bytes.len() - 1);
                *b = self.bytes[idx];
            }
        }

        fn write(&mut self, offset: u64, data: &[u8]) {
            for (i, b) in data.iter().enumerate() {
                let idx = (offset as usize + i).min(self.bytes.len() - 1);
                self.bytes[idx] = *b;
            }
        }
    }

    fn scratch() -> Arc<Mutex<Scratch>> {
        Arc::new(Mutex::new(Scratch { bytes: [0; 16] }))
    }

    #[test]
    fn io_dispatch_and_unhandled() {
        let mut bus = IoBus::new();
        let dev: Arc<Mutex<dyn BusDevice>> = scratch();
        bus.register(0x3F8, 8, dev.clone()).unwrap();
        bus.write(0x3F9, &[1, 2, 3]);
        let mut out = [0u8; 3];
        bus.read(0x3F8, &mut out);
        assert_eq!(out, [0, 1, 2]);
        // Outside the device range (even within the exit) reads 0xFF.
        let mut far = [0u8; 2];
        bus.read(0x400, &mut far);
        assert_eq!(far, [0xFF, 0xFF]);
    }

    #[test]
    fn io_overlap_rejected() {
        let mut bus = IoBus::new();
        bus.register(0x100, 8, scratch()).unwrap();
        assert!(bus.register(0x105, 4, scratch()).is_err());
        assert!(bus.register(0x108, 4, scratch()).is_ok());
        // Wrapping a device is also an overlap.
        assert!(bus.register(0xF8, 0x20, scratch()).is_err());
    }

    #[test]
    fn io_splits_access_across_regions_and_holes() {
        let mut bus = IoBus::new();
        let first = scratch();
        let second = scratch();
        bus.register(0x70, 8, first.clone()).unwrap();
        bus.register(0x79, 2, second.clone()).unwrap();
        bus.write(0x77, &[1, 2, 3, 4]);
        assert_eq!(first.lock().bytes[7..9], [1, 0]);
        assert_eq!(second.lock().bytes[..2], [3, 4]);
        let mut data = [0; 4];
        bus.read(0x77, &mut data);
        assert_eq!(data, [1, 0xff, 3, 4]);
    }

    #[test]
    fn io_fifo_batch_stays_on_one_device() {
        let mut bus = IoBus::new();
        bus.register(0x1f0, 8, scratch()).unwrap();
        let written = [0x5a; 16];
        bus.write_fifo(0x1f0, &written);
        let mut read = [0; 16];
        bus.read_fifo(0x1f0, &mut read);
        assert_eq!(read, written);
    }

    #[test]
    fn blocked_port_device_does_not_hold_the_bus() {
        use std::sync::mpsc::{Receiver, Sender, channel};

        struct Blocked(Sender<()>, Receiver<()>);
        impl BusDevice for Blocked {
            fn read(&mut self, _: u64, _: &mut [u8]) {
                self.0.send(()).unwrap();
                self.1.recv().unwrap();
            }

            fn write(&mut self, offset: u64, _: &[u8]) {
                self.read(offset, &mut []);
            }
        }

        for write in [false, true] {
            let (started, entered) = channel();
            let (release, released) = channel();
            let mut bus = IoBus::new();
            bus.register(0x1f0, 1, Arc::new(Mutex::new(Blocked(started, released))))
                .unwrap();
            bus.register(0x300, 2, scratch()).unwrap();
            let bus = Arc::new(bus);
            let worker = {
                let bus = bus.clone();
                std::thread::spawn(move || {
                    if write {
                        bus.write(0x1f0, &[1]);
                    } else {
                        bus.read(0x1f0, &mut [0]);
                    }
                })
            };
            entered.recv().unwrap();

            // Check before dispatch so a regression fails without hanging.
            let available = bus.regions.try_lock().is_some();
            let mut bytes = [0; 2];
            if available {
                bus.write(0x301, &[42]);
                bus.read(0x300, &mut bytes);
            }
            release.send(()).unwrap();
            worker.join().unwrap();
            assert!(available, "device callback held the port bus lock");
            assert_eq!(bytes, [0, 42]);
        }
    }

    #[test]
    fn mmio_unregister_dev() {
        let mut bus = MmioBus::new();
        let dev: Arc<Mutex<dyn BusDevice>> = scratch();
        bus.register(0x1000, 0x100, dev.clone()).unwrap();
        bus.unregister_dev(&dev);
        // Re-registering the same range must now succeed.
        bus.register(0x1000, 0x100, dev).unwrap();
    }

    #[test]
    fn mmio_unhandled_read_fills_ff() {
        let bus = MmioBus::new();
        let mut out = [0u8; 4];
        bus.read(0xDEAD_BEEF, &mut out);
        assert_eq!(out, [0xFF; 4]);
        // Writes to nowhere are dropped, not errors.
        bus.write(0xDEAD_BEEF, &[1, 2, 3]);
    }
}
