//! The modern virtio-mmio transport (VIRTIO 1.2 §4.2, version 2).
//!
//! [`VirtioMmio`] puts any [`VirtioDevice`] on a 0x200-byte MMIO window with
//! one level-triggered interrupt line. It is the transport of the virtio
//! devices that the Apple M1 machine places beside its own (phase asahi,
//! `hv/docs/plans/phase-asahi/DESIGN.md`, K9 and N26, card Z7), and it has no
//! legacy (version 1) layout: a driver that wants one finds version 2 and
//! no `VIRTIO_F_VERSION_1`-less device.
//!
//! | Offset | Register |
//! |---|---|
//! | `0x000` | MagicValue, "virt" |
//! | `0x004` | Version, 2 |
//! | `0x008` | DeviceID |
//! | `0x00c` | VendorID |
//! | `0x010`, `0x014` | DeviceFeatures, DeviceFeaturesSel |
//! | `0x020`, `0x024` | DriverFeatures, DriverFeaturesSel |
//! | `0x030` to `0x044` | QueueSel, QueueNumMax, QueueNum, QueueReady |
//! | `0x050` | QueueNotify |
//! | `0x060`, `0x064` | InterruptStatus, InterruptACK |
//! | `0x070` | Status |
//! | `0x080` to `0x0a4` | QueueDesc, QueueDriver, QueueDevice, each low and high |
//! | `0x0ac` to `0x0bc` | SHMSel, SHMLen, SHMBase: no shared memory region |
//! | `0x0fc` | ConfigGeneration |
//! | `0x100` | the device configuration |
//!
//! The registers below `0x100` take aligned 4-byte accesses (§4.2.2.2); any
//! other access to them reads 0 and writes nothing. The device configuration
//! takes any width. The interrupt line is high while InterruptStatus has a
//! bit set.
//!
//! A snapshot (card Z5 of phase asahi) is one section: the registers of
//! the transport and the state of its device. A restore resets the device,
//! puts the registers back, gives the device its state (its queue indices
//! among it) and starts it again when the driver had.
//!
//! A transport made [`VirtioMmio::with_access_platform`] (card Z9 of phase
//! asahi) offers `VIRTIO_F_ACCESS_PLATFORM` beside the device's features:
//! its device reaches memory through an IOMMU (§6.1), so the driver gives
//! it bus addresses and not physical ones. The transport keeps that bit to
//! itself: the device is not told of it.
//!
//! Sources: the VIRTIO 1.2 specification, §2, §4.2 and §6.1. Nothing else
//! read.

use std::sync::Arc;

use parking_lot::Mutex;
use virtio_queue::{Queue, QueueT};

use crate::virtio::pci::device_status;
use crate::{
    BusDevice, DeviceError, GuestMemory, IrqLine, Snapshot, VirtioDevice, VirtioInterrupt,
};

/// The size of the register window.
pub const SIZE: u64 = 0x200;

/// "virt".
const MAGIC: u32 = 0x7472_6976;
const VERSION: u32 = 2;
/// The vendor ID: "vmhv", vmlab-hv's own value. The specification leaves
/// it to the device, and Linux matches no driver on it.
pub const VENDOR: u32 = 0x7668_6d76;

/// `VIRTIO_F_VERSION_1`, which a version 2 device offers.
const F_VERSION_1: u64 = 1 << 32;
/// `VIRTIO_F_ACCESS_PLATFORM` (§6.1), offered by a transport whose device
/// is behind an IOMMU.
pub const F_ACCESS_PLATFORM: u64 = 1 << 33;
/// `VIRTIO_F_RING_EVENT_IDX`, applied to the built queues when negotiated.
const F_RING_EVENT_IDX: u64 = 1 << 29;

/// The register offsets (VIRTIO 1.2 §4.2.2).
mod reg {
    pub const MAGIC: u64 = 0x000;
    pub const VERSION: u64 = 0x004;
    pub const DEVICE_ID: u64 = 0x008;
    pub const VENDOR_ID: u64 = 0x00c;
    pub const DEVICE_FEATURES: u64 = 0x010;
    pub const DEVICE_FEATURES_SEL: u64 = 0x014;
    pub const DRIVER_FEATURES: u64 = 0x020;
    pub const DRIVER_FEATURES_SEL: u64 = 0x024;
    pub const QUEUE_SEL: u64 = 0x030;
    pub const QUEUE_NUM_MAX: u64 = 0x034;
    pub const QUEUE_NUM: u64 = 0x038;
    pub const QUEUE_READY: u64 = 0x044;
    pub const QUEUE_NOTIFY: u64 = 0x050;
    pub const INTERRUPT_STATUS: u64 = 0x060;
    pub const INTERRUPT_ACK: u64 = 0x064;
    pub const STATUS: u64 = 0x070;
    pub const QUEUE_DESC_LOW: u64 = 0x080;
    pub const QUEUE_DESC_HIGH: u64 = 0x084;
    pub const QUEUE_DRIVER_LOW: u64 = 0x090;
    pub const QUEUE_DRIVER_HIGH: u64 = 0x094;
    pub const QUEUE_DEVICE_LOW: u64 = 0x0a0;
    pub const QUEUE_DEVICE_HIGH: u64 = 0x0a4;
    pub const SHM_LEN_LOW: u64 = 0x0b0;
    pub const SHM_LEN_HIGH: u64 = 0x0b4;
    pub const SHM_BASE_LOW: u64 = 0x0b8;
    pub const SHM_BASE_HIGH: u64 = 0x0bc;
    pub const CONFIG_GENERATION: u64 = 0x0fc;
    pub const CONFIG: u64 = 0x100;
}

/// InterruptStatus bits (§4.2.2).
const USED_BUFFER: u32 = 1;
const CONFIG_CHANGE: u32 = 2;

/// What the driver wrote of one queue.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct QueueCfg {
    /// 0 until the driver writes QueueNum.
    size: u16,
    desc: u64,
    driver: u64,
    device: u64,
    ready: bool,
}

/// The interrupt state that the transport and the device's handle share.
struct Interrupts {
    /// The activation that the device's handle belongs to: a handle of an
    /// earlier one, on a worker thread, raises nothing after a reset.
    epoch: u64,
    status: u32,
    generation: u32,
    irq: Arc<dyn IrqLine>,
}

impl Interrupts {
    fn raise(&mut self, bits: u32) {
        self.status |= bits;
        self.irq.set_level(true);
    }

    fn ack(&mut self, bits: u32) {
        self.status &= !bits;
        self.irq.set_level(self.status != 0);
    }
}

/// The device's handle of the interrupt line.
struct Handle(Arc<Mutex<Interrupts>>, u64);

impl VirtioInterrupt for Handle {
    fn notify_queue(&self, _queue: u16) {
        let mut int = self.0.lock();
        if int.epoch == self.1 {
            int.raise(USED_BUFFER);
        }
    }

    fn notify_config(&self) {
        let mut int = self.0.lock();
        if int.epoch == self.1 {
            // The generation changes before the interrupt (§2.5.1).
            int.generation = int.generation.wrapping_add(1);
            int.raise(CONFIG_CHANGE);
        }
    }
}

/// The virtio-mmio transport around one virtio device.
pub struct VirtioMmio {
    id: String,
    device: Box<dyn VirtioDevice>,
    mem: GuestMemory,
    int: Arc<Mutex<Interrupts>>,
    status: u8,
    device_features_sel: u32,
    driver_features_sel: u32,
    driver_features: u64,
    /// The set accepted at FEATURES_OK.
    negotiated: Option<u64>,
    queue_sel: u32,
    queues: Vec<QueueCfg>,
    activated: bool,
    /// The device has not confirmed its last reset
    /// ([`VirtioDevice::reset_settled`]): Status reads
    /// `DEVICE_NEEDS_RESET`, not zero.
    unsettled: bool,
    /// The bits that the transport offers beside the device's:
    /// `VIRTIO_F_VERSION_1`, and `VIRTIO_F_ACCESS_PLATFORM` behind an
    /// IOMMU.
    transport_features: u64,
}

impl VirtioMmio {
    /// Put `device` on a transport whose interrupt is `irq`. `id` names it
    /// in the log.
    pub fn new(
        id: impl Into<String>,
        device: Box<dyn VirtioDevice>,
        mem: GuestMemory,
        irq: Arc<dyn IrqLine>,
    ) -> Self {
        let queues = vec![QueueCfg::default(); device.queue_max_sizes().len()];
        Self {
            id: id.into(),
            device,
            mem,
            int: Arc::new(Mutex::new(Interrupts {
                epoch: 0,
                status: 0,
                generation: 0,
                irq,
            })),
            status: 0,
            device_features_sel: 0,
            driver_features_sel: 0,
            driver_features: 0,
            negotiated: None,
            queue_sel: 0,
            queues,
            activated: false,
            unsettled: false,
            transport_features: F_VERSION_1,
        }
    }

    /// The transport of a device behind an IOMMU (card Z9 of phase asahi):
    /// `mem` is the device's bus address space, and the transport offers
    /// `VIRTIO_F_ACCESS_PLATFORM` so that the driver maps its buffers
    /// there (§6.1).
    pub fn with_access_platform(mut self) -> Self {
        self.transport_features |= F_ACCESS_PLATFORM;
        self
    }

    /// The wrapped device.
    pub fn device(&self) -> &dyn VirtioDevice {
        self.device.as_ref()
    }

    fn offered_features(&self) -> u64 {
        self.device.features() | self.transport_features
    }

    /// What the device is told of the negotiated features: not the bits
    /// that only the transport serves.
    fn device_features(&self, negotiated: u64) -> u64 {
        negotiated & !(self.transport_features & !F_VERSION_1)
    }

    /// The selected queue, when QueueSel names one.
    fn selected(&mut self) -> Option<&mut QueueCfg> {
        self.queues.get_mut(self.queue_sel as usize)
    }

    /// The selected queue while it is not ready: its registers change only
    /// then (§4.2.3.2).
    fn writable_queue(&mut self) -> Option<&mut QueueCfg> {
        self.selected().filter(|queue| !queue.ready)
    }

    /// Back to the state before the driver: Status 0 (§4.2.2.1), or a
    /// reset of the machine.
    fn virtio_reset(&mut self) {
        self.status = 0;
        self.device_features_sel = 0;
        self.driver_features_sel = 0;
        self.driver_features = 0;
        self.negotiated = None;
        self.queue_sel = 0;
        self.queues.fill(QueueCfg::default());
        self.activated = false;
        {
            let mut int = self.int.lock();
            int.epoch = int.epoch.wrapping_add(1);
            int.generation = 0;
            int.ack(u32::MAX);
        }
        self.device.reset();
        // A driver frees the rings when it reads Status 0 (§2.4): until the
        // device confirms its reset, Status says DEVICE_NEEDS_RESET.
        self.unsettled = !self.device.reset_settled();
        if self.unsettled {
            self.status = device_status::DEVICE_NEEDS_RESET;
        }
    }

    fn settle(&mut self) {
        if self.unsettled && self.device.reset_settled() {
            self.unsettled = false;
            self.status = 0;
        }
    }

    /// A write of Status (§2.1, §3.1.1).
    fn status_write(&mut self, new: u8) {
        if new == 0 {
            self.virtio_reset();
            return;
        }
        if self.unsettled {
            self.settle();
            if self.unsettled {
                return;
            }
        }
        let keep = device_status::ACKNOWLEDGE
            | device_status::DRIVER
            | device_status::DRIVER_OK
            | device_status::FAILED;
        let mut status = new & keep;
        if new & device_status::FEATURES_OK != 0 {
            if self.negotiated.is_some() {
                status |= device_status::FEATURES_OK;
            } else if !self.activated && self.driver_features & !self.offered_features() == 0 {
                // A driver of version 2 must accept VIRTIO_F_VERSION_1.
                if self.driver_features & F_VERSION_1 != 0 {
                    status |= device_status::FEATURES_OK;
                    self.negotiated = Some(self.driver_features);
                    self.device
                        .ack_features(self.device_features(self.driver_features));
                }
            }
        }
        let activating = status & device_status::DRIVER_OK != 0
            && self.status & device_status::DRIVER_OK == 0
            && !self.activated;
        self.status = status;
        if activating {
            self.activate();
        }
    }

    /// Hand the queues that the driver made ready to the device.
    fn activate(&mut self) {
        let negotiated = self.negotiated.unwrap_or(0);
        let mut queues = Vec::with_capacity(self.queues.len());
        for (cfg, &max) in self.queues.iter().zip(self.device.queue_max_sizes()) {
            let Ok(mut queue) = Queue::new(max) else {
                self.status |= device_status::DEVICE_NEEDS_RESET;
                return;
            };
            if cfg.ready {
                let size = if cfg.size == 0 { max } else { cfg.size };
                queue.set_size(size);
                queue.set_desc_table_address(Some(cfg.desc as u32), Some((cfg.desc >> 32) as u32));
                queue.set_avail_ring_address(
                    Some(cfg.driver as u32),
                    Some((cfg.driver >> 32) as u32),
                );
                queue.set_used_ring_address(
                    Some(cfg.device as u32),
                    Some((cfg.device >> 32) as u32),
                );
                queue.set_event_idx(negotiated & F_RING_EVENT_IDX != 0);
                queue.set_ready(true);
                if !queue.is_valid(&self.mem) {
                    log::warn!("{}: a ready queue is not valid in guest memory", self.id);
                    self.status |= device_status::DEVICE_NEEDS_RESET;
                    return;
                }
            }
            queues.push(queue);
        }
        let epoch = self.int.lock().epoch;
        let handle: Arc<dyn VirtioInterrupt> = Arc::new(Handle(self.int.clone(), epoch));
        match self.device.activate(self.mem.clone(), handle, queues) {
            Ok(()) => self.activated = true,
            Err(error) => {
                log::warn!("{}: the device did not start: {error}", self.id);
                self.status |= device_status::DEVICE_NEEDS_RESET;
            }
        }
    }

    fn register(&mut self, offset: u64) -> u32 {
        let half = |value: u64, select: u32| match select {
            0 => value as u32,
            1 => (value >> 32) as u32,
            _ => 0,
        };
        let queue = self.queues.get(self.queue_sel as usize).copied();
        let max = self
            .device
            .queue_max_sizes()
            .get(self.queue_sel as usize)
            .copied();
        match offset {
            reg::MAGIC => MAGIC,
            reg::VERSION => VERSION,
            reg::DEVICE_ID => self.device.device_type(),
            reg::VENDOR_ID => VENDOR,
            reg::DEVICE_FEATURES => half(self.offered_features(), self.device_features_sel),
            reg::QUEUE_NUM_MAX => max.map_or(0, u32::from),
            reg::QUEUE_READY => queue.is_some_and(|q| q.ready) as u32,
            reg::INTERRUPT_STATUS => self.int.lock().status,
            reg::STATUS => u32::from(self.status),
            reg::QUEUE_DESC_LOW => queue.map_or(0, |q| q.desc as u32),
            reg::QUEUE_DESC_HIGH => queue.map_or(0, |q| (q.desc >> 32) as u32),
            reg::QUEUE_DRIVER_LOW => queue.map_or(0, |q| q.driver as u32),
            reg::QUEUE_DRIVER_HIGH => queue.map_or(0, |q| (q.driver >> 32) as u32),
            reg::QUEUE_DEVICE_LOW => queue.map_or(0, |q| q.device as u32),
            reg::QUEUE_DEVICE_HIGH => queue.map_or(0, |q| (q.device >> 32) as u32),
            // No shared memory region: its length reads as all ones
            // (§4.2.2).
            reg::SHM_LEN_LOW | reg::SHM_LEN_HIGH | reg::SHM_BASE_LOW | reg::SHM_BASE_HIGH => {
                u32::MAX
            }
            reg::CONFIG_GENERATION => self.int.lock().generation,
            _ => 0,
        }
    }

    fn register_write(&mut self, offset: u64, value: u32) {
        match offset {
            reg::DEVICE_FEATURES_SEL => self.device_features_sel = value,
            reg::DRIVER_FEATURES_SEL => self.driver_features_sel = value,
            reg::DRIVER_FEATURES => {
                if self.negotiated.is_some() || self.activated {
                    return;
                }
                let value = u64::from(value);
                match self.driver_features_sel {
                    0 => self.driver_features = (self.driver_features & !0xffff_ffff) | value,
                    1 => {
                        self.driver_features = (self.driver_features & 0xffff_ffff) | (value << 32)
                    }
                    _ => {}
                }
            }
            reg::QUEUE_SEL => self.queue_sel = value,
            reg::QUEUE_NUM => {
                let max = self
                    .device
                    .queue_max_sizes()
                    .get(self.queue_sel as usize)
                    .copied()
                    .unwrap_or(0);
                if let Some(queue) = self.writable_queue()
                    && value.is_power_of_two()
                    && value <= u32::from(max)
                {
                    queue.size = value as u16;
                }
            }
            reg::QUEUE_READY => {
                if let Some(queue) = self.selected() {
                    queue.ready = value & 1 != 0;
                }
            }
            reg::QUEUE_NOTIFY => {
                if self.activated && (value as usize) < self.queues.len() {
                    self.device.queue_notify(value as u16);
                }
            }
            reg::INTERRUPT_ACK => self.int.lock().ack(value),
            reg::STATUS => self.status_write(value as u8),
            reg::QUEUE_DESC_LOW
            | reg::QUEUE_DESC_HIGH
            | reg::QUEUE_DRIVER_LOW
            | reg::QUEUE_DRIVER_HIGH
            | reg::QUEUE_DEVICE_LOW
            | reg::QUEUE_DEVICE_HIGH => {
                let Some(queue) = self.writable_queue() else {
                    return;
                };
                let (field, high) = match offset {
                    reg::QUEUE_DESC_LOW => (&mut queue.desc, false),
                    reg::QUEUE_DESC_HIGH => (&mut queue.desc, true),
                    reg::QUEUE_DRIVER_LOW => (&mut queue.driver, false),
                    reg::QUEUE_DRIVER_HIGH => (&mut queue.driver, true),
                    reg::QUEUE_DEVICE_LOW => (&mut queue.device, false),
                    _ => (&mut queue.device, true),
                };
                let value = u64::from(value);
                *field = if high {
                    (*field & 0xffff_ffff) | (value << 32)
                } else {
                    (*field & !0xffff_ffff) | value
                };
            }
            _ => {}
        }
    }
}

impl BusDevice for VirtioMmio {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        if self.unsettled {
            self.settle();
        }
        data.fill(0);
        if offset >= reg::CONFIG {
            let at = offset - reg::CONFIG;
            let len = self.device.config_len();
            if at < len {
                let count = data.len().min((len - at) as usize);
                self.device.read_config(at, &mut data[..count]);
            }
        } else if data.len() == 4 && offset.is_multiple_of(4) {
            data.copy_from_slice(&self.register(offset).to_le_bytes());
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset >= reg::CONFIG {
            let at = offset - reg::CONFIG;
            let len = self.device.config_len();
            if at < len {
                let count = data.len().min((len - at) as usize);
                self.device.write_config(at, &data[..count]);
            }
        } else if let Ok(bytes) = <[u8; 4]>::try_from(data)
            && offset.is_multiple_of(4)
        {
            self.register_write(offset, u32::from_le_bytes(bytes));
        }
    }
}

impl crate::Resettable for VirtioMmio {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.virtio_reset();
        Ok(())
    }
}

/// The transport and its device in a snapshot.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    status: u8,
    device_features_sel: u32,
    driver_features_sel: u32,
    driver_features: u64,
    negotiated: Option<u64>,
    queue_sel: u32,
    queues: Vec<QueueCfg>,
    activated: bool,
    interrupt_status: u32,
    generation: u32,
    /// The state of the device, as its own snapshot gives it.
    device: Vec<u8>,
}

impl Snapshot for VirtioMmio {
    fn quiesce(&mut self) {
        self.device.quiesce();
    }

    fn resume_snapshot(&mut self) {
        self.device.resume_snapshot();
    }

    fn state_id(&self) -> String {
        format!("virtio-mmio/{}", self.id)
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let int = self.int.lock();
        let saved = Saved {
            status: self.status,
            device_features_sel: self.device_features_sel,
            driver_features_sel: self.driver_features_sel,
            driver_features: self.driver_features,
            negotiated: self.negotiated,
            queue_sel: self.queue_sel,
            queues: self.queues.clone(),
            activated: self.activated,
            interrupt_status: int.status,
            generation: int.generation,
            device: self.device.save_state()?,
        };
        serde_json::to_vec(&saved).map_err(|e| DeviceError::State(format!("{}: {e}", self.id)))
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let saved: Saved = serde_json::from_slice(state)
            .map_err(|e| DeviceError::State(format!("{}: {e}", self.id)))?;
        if saved.queues.len() != self.queues.len() {
            return Err(DeviceError::State(format!(
                "{}: the snapshot has {} queues, and the device {}",
                self.id,
                saved.queues.len(),
                self.queues.len()
            )));
        }
        // A device that is not started, then the registers of the driver.
        self.virtio_reset();
        self.unsettled = false;
        self.status = saved.status;
        self.device_features_sel = saved.device_features_sel;
        self.driver_features_sel = saved.driver_features_sel;
        self.driver_features = saved.driver_features;
        self.negotiated = saved.negotiated;
        self.queue_sel = saved.queue_sel;
        self.queues = saved.queues;
        {
            let mut int = self.int.lock();
            int.generation = saved.generation;
            int.status = 0;
            if saved.interrupt_status != 0 {
                int.raise(saved.interrupt_status);
            }
        }
        if let Some(features) = self.negotiated {
            self.device.ack_features(self.device_features(features));
        }
        // The device takes its queue indices before it starts.
        self.device.restore_state(&saved.device)?;
        if saved.activated && self.status & device_status::DRIVER_OK != 0 {
            self.activate();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
