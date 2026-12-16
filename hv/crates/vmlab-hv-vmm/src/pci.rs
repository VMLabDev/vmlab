//! The PCI root bus: configuration-space routing and BAR placement.
//!
//! The root owns bus 0 with up to 32 slots. Devices are registered with the
//! [`PciDevice`] trait object from `vmlab-hv-devices` and get consecutive
//! slots starting at 1. The root pre-assigns every BAR an address from one of
//! three windows (32-bit MMIO, 64-bit MMIO, port I/O) and reports it on read;
//! when the guest driver sizes and programs the BAR itself, the programmed
//! address takes over and BAR traffic dispatches there.
//!
//! Configuration space is reachable two ways, as on a real PC: the CF8/CFC
//! port pair via [`PciConfigIo`] and the ECAM (MMCONFIG) window via
//! [`PciEcam`]. BAR register dwords (config offsets 16..40) are owned by the
//! root, never forwarded to the device; everything else is forwarded.
//!
//! PCI BAR traffic does not go through [`crate::bus`]; the VMM dispatches
//! accesses inside the BAR windows directly. BAR resolution holds the root
//! lock, but device service holds only the selected function's lock.

use parking_lot::Mutex;
use std::sync::Arc;

use vmlab_hv_devices::{BarInfo, BarKind, BusDevice, PciDevice};

use crate::layout::{IO_ALLOC_BASE, MMCONFIG_SIZE, MMIO32_BASE, MMIO32_SIZE, MMIO64_SIZE};

/// Number of slots on bus 0.
pub const PCI_SLOTS: usize = 32;

/// Config-space offsets owned by the root: the six BAR dwords.
const BAR_REG_BASE: usize = 4; // dword index of BAR0
const BAR_REG_END: usize = 10; // exclusive

/// One registered PCI function.
#[derive(Clone)]
struct Function {
    dev: Arc<Mutex<dyn PciDevice>>,
    // Serialize config writes through publication without nesting the
    // device and root locks. BAR traffic never takes this lock.
    config_writer: Arc<Mutex<()>>,
    command: u16,
    bars: Vec<BarState>,
    rom: Option<OptionRom>,
}

#[derive(Clone)]
struct OptionRom {
    image: Arc<RomImage>,
    value: u32,
    sizing: bool,
}

/// The bytes behind a ROM BAR. A ROM the device itself carries is read on
/// the guest's first access, not at construction: a passed-through card's
/// flash takes seconds to read, and nothing may hold the control socket back
/// that long. The bytes are kept for the life of the machine.
struct RomImage {
    size: usize,
    bytes: std::sync::OnceLock<Box<[u8]>>,
    device: Option<Arc<Mutex<dyn PciDevice>>>,
}

impl RomImage {
    fn loaded(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            size: bytes.len(),
            bytes: std::sync::OnceLock::from(bytes.into_boxed_slice()),
            device: None,
        })
    }

    fn bytes(&self) -> &[u8] {
        self.bytes.get_or_init(|| {
            let mut bytes = vec![0xff; self.size];
            if let Some(device) = &self.device {
                device.lock().bar_read(6, 0, &mut bytes);
            }
            bytes.into_boxed_slice()
        })
    }
}

impl OptionRom {
    fn read_config(&self) -> u32 {
        if self.sizing {
            !((self.image.size - 1) as u32) & 0xffff_f800
        } else {
            self.value
        }
    }
}

/// Root-side state of one BAR.
#[derive(Clone)]
struct BarState {
    prefetchable: bool,
    info: BarInfo,
    /// First config dword of this BAR.
    dword: usize,
    /// Current address: pre-assigned, or guest-programmed.
    addr: u64,
    /// The guest is sizing this BAR (wrote all-ones).
    sizing: bool,
}

impl BarState {
    /// The low-dword flag bits hardwired for this BAR kind.
    fn flags(&self) -> u32 {
        match self.info.kind {
            BarKind::Io => 0x1,
            BarKind::Mmio32 => {
                if self.prefetchable {
                    8
                } else {
                    0
                }
            }
            BarKind::Mmio64 { prefetchable } => 0x4 | if prefetchable { 0x8 } else { 0 },
        }
    }

    fn is_64bit(&self) -> bool {
        matches!(self.info.kind, BarKind::Mmio64 { .. })
    }
}

/// Window allocator for BAR addresses.
#[derive(Default)]
struct BarAllocator {
    io_next: u16,
    mmio32_next: u64,
    mmio64_next: Option<u64>,
}

impl BarAllocator {
    fn new(mmio64_base: u64) -> Self {
        BarAllocator {
            io_next: IO_ALLOC_BASE,
            mmio32_next: MMIO32_BASE,
            mmio64_next: Some(mmio64_base),
        }
    }

    fn allocate(&mut self, kind: BarKind, size: u64) -> Result<u64, String> {
        if !size.is_power_of_two() || size < 16 {
            return Err(format!("BAR size {size:#x} is not a power of two >= 16"));
        }
        match kind {
            BarKind::Io => {
                let (base, len) = (self.io_next as u64, 0x1_0000u64 - self.io_next as u64);
                if size > len {
                    return Err("port I/O BAR window exhausted".into());
                }
                self.io_next += size as u16;
                Ok(base)
            }
            BarKind::Mmio32 => {
                let end = MMIO32_BASE + MMIO32_SIZE;
                if self.mmio32_next + size > end {
                    return Err("32-bit MMIO BAR window exhausted".into());
                }
                let addr = self.mmio32_next;
                self.mmio32_next += size;
                Ok(addr)
            }
            BarKind::Mmio64 { .. } => {
                let base = self.mmio64_base();
                let end = base + MMIO64_SIZE;
                let next = self.mmio64_next.unwrap();
                if next + size > end {
                    return Err("64-bit MMIO BAR window exhausted".into());
                }
                self.mmio64_next = Some(next + size);
                Ok(next)
            }
        }
    }

    fn mmio64_base(&self) -> u64 {
        self.mmio64_next.unwrap_or(0)
    }
}

/// The PCI root of the machine. Shared behind an `Arc<Mutex<...>>`.
pub struct PciRoot {
    slots: Vec<Option<Function>>,
    alloc: BarAllocator,
    firmware: bool,
    /// An I/O BAR at port 0 decodes (the aarch64 `virt` machine, whose
    /// firmware places the first I/O BAR there). Elsewhere 0 is unassigned.
    io_at_zero: bool,
    /// A memory BAR at PCI address 0 decodes (the PCIe host of the Pi 5,
    /// whose tree puts RP1's peripherals at PCI 0). Elsewhere 0 is
    /// unassigned.
    mmio_at_zero: bool,
    mmio64_end: u64,
    // Cache decoded targets, never register values. Exact addresses retain
    // ROM/BAR overlap priority until a config or topology change invalidates it.
    mmio_cache: [Option<CachedMmioBar>; 4],
}

#[derive(Clone, Copy)]
struct CachedMmioBar {
    address: u64,
    slot: usize,
    bar: u8,
    offset: u64,
}

enum ConfigRead {
    Value(u32),
    Device(Arc<Mutex<dyn PciDevice>>, bool),
}

enum PciTarget {
    Bar {
        dev: Arc<Mutex<dyn PciDevice>>,
        slot: usize,
        bar: u8,
        offset: u64,
    },
    Rom {
        image: Arc<RomImage>,
        offset: usize,
    },
}

impl PciTarget {
    fn location(&self) -> Option<(usize, u8, u64)> {
        if let Self::Bar {
            slot, bar, offset, ..
        } = self
        {
            Some((*slot, *bar, *offset))
        } else {
            None
        }
    }
    fn read(self, data: &mut [u8]) {
        match self {
            Self::Bar {
                dev, bar, offset, ..
            } => dev.lock().bar_read(bar, offset, data),
            Self::Rom { image, offset } => {
                let bytes = image.bytes();
                for (i, byte) in data.iter_mut().enumerate() {
                    *byte = bytes.get(offset + i).copied().unwrap_or(0xff);
                }
            }
        }
    }

    fn write(self, data: &[u8]) {
        if let Self::Bar {
            dev, bar, offset, ..
        } = self
        {
            dev.lock().bar_write(bar, offset, data);
        }
    }
}

impl PciRoot {
    pub(crate) fn read_mmio(root: &Mutex<Self>, addr: u64, data: &mut [u8]) -> bool {
        let start = log::log_enabled!(target: "vmlab_hv_vmm::pci::latency", log::Level::Debug)
            .then(std::time::Instant::now);
        let target = root.lock().decode_mmio(addr);
        let resolved = start.map(|_| std::time::Instant::now());
        if let Some(target) = target {
            let location = target.location();
            target.read(data);
            Self::log_mmio_time(start, resolved, addr, false, location);
            true
        } else {
            false
        }
    }

    pub(crate) fn write_mmio(root: &Mutex<Self>, addr: u64, data: &[u8]) -> bool {
        let start = log::log_enabled!(target: "vmlab_hv_vmm::pci::latency", log::Level::Debug)
            .then(std::time::Instant::now);
        let target = root.lock().decode_mmio(addr);
        let resolved = start.map(|_| std::time::Instant::now());
        if let Some(target) = target {
            let location = target.location();
            target.write(data);
            Self::log_mmio_time(start, resolved, addr, true, location);
            true
        } else {
            false
        }
    }

    fn log_mmio_time(
        start: Option<std::time::Instant>,
        resolved: Option<std::time::Instant>,
        addr: u64,
        write: bool,
        location: Option<(usize, u8, u64)>,
    ) {
        if let (Some(start), Some(resolved)) = (start, resolved) {
            let service = resolved.elapsed();
            let decode = resolved.duration_since(start);
            if service + decode > std::time::Duration::from_millis(1) {
                log::debug!(target: "vmlab_hv_vmm::pci::latency", "PCI MMIO addr={addr:x} write={write} location={location:?} decode_ns={} service_ns={}", decode.as_nanos(), service.as_nanos());
            }
        }
    }

    pub(crate) fn set_mmio64_window(&mut self, base: u64, size: u64) {
        self.mmio64_end = base + size;
    }

    pub(crate) fn mmio64_end(&self) -> u64 {
        self.mmio64_end
    }

    pub fn addresses(&self) -> Vec<(u8, u8)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, f)| f.as_ref().map(|_| ((i / 8) as u8, (i % 8) as u8)))
            .collect()
    }
    /// An empty root with the 64-bit BAR window at `mmio64_base`.
    pub fn new(mmio64_base: u64) -> Self {
        PciRoot {
            slots: (0..PCI_SLOTS * 8).map(|_| None).collect(),
            alloc: BarAllocator::new(mmio64_base),
            mmio64_end: mmio64_base + MMIO64_SIZE,
            firmware: false,
            io_at_zero: false,
            mmio_at_zero: false,
            mmio_cache: [None; 4],
        }
    }

    /// Q35 leaves BAR addresses and command decoding disabled until firmware
    /// programs them. Functions are placed with `add_device_at`.
    pub fn q35(mmio64_base: u64) -> Self {
        Self {
            firmware: true,
            ..Self::new(mmio64_base)
        }
    }

    /// The root of the aarch64 `virt` machine: a Q35 root whose I/O window
    /// starts at port 0, which AAVMF gives to the first I/O BAR (QEMU's
    /// `virt` decodes it there, read from its monitor).
    pub fn virt(mmio64_base: u64) -> Self {
        Self {
            io_at_zero: true,
            ..Self::q35(mmio64_base)
        }
    }

    /// The root behind the PCIe host of the Pi 5: the root of `virt`,
    /// whose memory BARs also decode at PCI address 0, where Linux puts
    /// RP1's peripherals as the `ranges` of its node say (phase raspi,
    /// RC15).
    pub fn raspi5() -> Self {
        Self {
            mmio_at_zero: true,
            ..Self::virt(0)
        }
    }

    /// Place a device on the next free slot (1..31); returns the slot.
    pub fn add_device(&mut self, dev: Arc<Mutex<dyn PciDevice>>) -> Result<u8, String> {
        let slot = self
            .slots
            .iter()
            .enumerate()
            .skip(8)
            .find(|(i, s)| i % 8 == 0 && s.is_none())
            .map(|(i, _)| i)
            .ok_or("no free PCI slot")?;
        self.add_device_at((slot / 8) as u8, 0, dev)?;
        Ok((slot / 8) as u8)
    }

    /// Place a function at a specific bus-zero BDF. No implicit relocation.
    pub fn add_device_at(
        &mut self,
        slot: u8,
        function: u8,
        dev: Arc<Mutex<dyn PciDevice>>,
    ) -> Result<(), String> {
        if slot >= 32 || function >= 8 {
            return Err("PCI device/function out of range".into());
        }
        let index = slot as usize * 8 + function as usize;
        if self.slots[index].is_some() {
            return Err(format!("PCI address 00:{slot:02x}.{function} is occupied"));
        }
        let infos = {
            let d = dev.lock();
            d.bars()
        };
        let mut bars = Vec::new();
        let mut rom = None;
        for info in infos {
            if info.index == 6 {
                if !info.size.is_power_of_two() || info.size < 2048 || info.size > 16 << 20 {
                    return Err("invalid expansion ROM size".into());
                }
                rom = Some(OptionRom {
                    image: Arc::new(RomImage {
                        size: info.size as usize,
                        bytes: std::sync::OnceLock::new(),
                        device: Some(dev.clone()),
                    }),
                    value: 0,
                    sizing: false,
                });
                continue;
            }
            // BAR `i` lives at config dword 4+i; a 64-bit BAR also owns 4+i+1.
            let dword = BAR_REG_BASE + info.index as usize;
            let span = if matches!(info.kind, BarKind::Mmio64 { .. }) {
                2
            } else {
                1
            };
            if dword + span > BAR_REG_END {
                return Err(format!("BAR {} does not fit in config space", info.index));
            }
            if bars.iter().any(|b: &BarState| {
                (b.dword..b.dword + if b.is_64bit() { 2 } else { 1 })
                    .any(|d| (dword..dword + span).contains(&d))
            }) {
                return Err(format!("BAR {} overlaps another BAR", info.index));
            }
            if !info.size.is_power_of_two() || info.size < 4 {
                return Err(format!("invalid BAR size {}", info.size));
            }
            let addr = if self.firmware {
                0
            } else {
                self.alloc.allocate(info.kind, info.size)?
            };
            bars.push(BarState {
                prefetchable: matches!(info.kind, BarKind::Mmio32)
                    && dev.lock().config_read(dword) & 8 != 0,
                info,
                dword,
                addr,
                sizing: false,
            });
        }
        let command = dev.lock().config_read(1) as u16;
        self.slots[index] = Some(Function {
            dev,
            config_writer: Arc::new(Mutex::new(())),
            command,
            bars,
            rom,
        });
        self.mmio_cache.fill(None);
        Ok(())
    }

    /// Attach a PCI expansion ROM. Firmware discovers, sizes and enables it
    /// through the type-zero ROM BAR at 0x30.
    pub fn attach_option_rom(
        &mut self,
        slot: u8,
        function: u8,
        image: &[u8],
    ) -> Result<(), String> {
        if image.len() < 3 || image[..2] != [0x55, 0xaa] || image.len() > 16 * 1024 * 1024 {
            return Err("invalid PCI option ROM signature or size".into());
        }
        let func = self
            .slots
            .get_mut(slot as usize * 8 + function as usize)
            .filter(|_| slot < 32 && function < 8)
            .and_then(Option::as_mut)
            .ok_or("option ROM names an absent PCI function")?;
        if func.rom.is_some() {
            return Err("PCI function already has an option ROM".into());
        }
        let mut bytes = vec![0xff; image.len().max(2048).next_power_of_two()];
        bytes[..image.len()].copy_from_slice(image);
        func.rom = Some(OptionRom {
            image: RomImage::loaded(bytes),
            value: 0,
            sizing: false,
        });
        self.mmio_cache.fill(None);
        Ok(())
    }

    /// Read config dword `reg` of `(bus, slot, function)`.
    pub fn config_read(&mut self, bus: u8, slot: u8, function: u8, reg: usize) -> u32 {
        let target = self.decode_config(bus, slot, function, reg);
        Self::read_target(target, slot, function, reg)
    }

    pub(crate) fn read_config(
        root: &Mutex<Self>,
        bus: u8,
        slot: u8,
        function: u8,
        reg: usize,
    ) -> u32 {
        let target = root.lock().decode_config(bus, slot, function, reg);
        Self::read_target(target, slot, function, reg)
    }

    fn decode_config(&self, bus: u8, slot: u8, function: u8, reg: usize) -> ConfigRead {
        if bus != 0 || function >= 8 || slot as usize >= PCI_SLOTS || reg >= 1024 {
            return ConfigRead::Value(u32::MAX);
        }
        let Some(func) = self.slots[slot as usize * 8 + function as usize].as_ref() else {
            return ConfigRead::Value(u32::MAX);
        };
        if reg == 12
            && let Some(rom) = &func.rom
        {
            return ConfigRead::Value(rom.read_config());
        }
        if let Some(bar) = func.bars.iter().find(|b| b.dword == reg) {
            return ConfigRead::Value(bar_low_read(bar));
        }
        if let Some(bar) = func
            .bars
            .iter()
            .find(|b| b.is_64bit() && b.dword + 1 == reg)
        {
            return ConfigRead::Value(bar_high_read(bar));
        }
        let multifunction = reg == 3
            && function == 0
            && self.slots[slot as usize * 8 + 1..slot as usize * 8 + 8]
                .iter()
                .any(Option::is_some);
        ConfigRead::Device(func.dev.clone(), multifunction)
    }

    fn read_target(target: ConfigRead, slot: u8, function: u8, reg: usize) -> u32 {
        let (dev, multifunction) = match target {
            ConfigRead::Value(value) => return value,
            ConfigRead::Device(dev, multifunction) => (dev, multifunction),
        };
        let mut dev = dev.lock();
        let start = log::log_enabled!(target: "vmlab_hv_vmm::pci::latency", log::Level::Debug)
            .then(std::time::Instant::now);
        let mut value = dev.config_read(reg);
        if let Some(start) =
            start.filter(|start| start.elapsed() > std::time::Duration::from_millis(1))
        {
            log::debug!(target: "vmlab_hv_vmm::pci::latency", "PCI config read slot={slot} function={function} reg={reg} ns={}", start.elapsed().as_nanos());
        }
        if multifunction {
            value |= 0x0080_0000;
        }
        value
    }

    /// Write on an exclusively owned root. Guest accesses use write_config.
    pub fn config_write(&mut self, bus: u8, slot: u8, function: u8, offset: usize, data: &[u8]) {
        let Some(index) = Self::write_index(bus, slot, function, offset, data) else {
            return;
        };
        let Some(func) = self.slots[index].as_mut() else {
            return;
        };
        self.mmio_cache.fill(None);
        let policy = (self.firmware, self.io_at_zero, self.mmio_at_zero);
        Self::apply_config(func, policy, slot, function, offset, data);
    }

    pub(crate) fn write_config(
        root: &Mutex<Self>,
        bus: u8,
        slot: u8,
        function: u8,
        offset: usize,
        data: &[u8],
    ) {
        let Some(index) = Self::write_index(bus, slot, function, offset, data) else {
            return;
        };
        let writer = {
            let root = root.lock();
            let Some(func) = &root.slots[index] else {
                return;
            };
            func.config_writer.clone()
        };
        let _writer = writer.lock();
        // Slots are never removed. Copy the latest state after any earlier
        // writer has published, then run all callbacks outside the root.
        let (mut func, policy) = {
            let root = root.lock();
            let policy = (root.firmware, root.io_at_zero, root.mmio_at_zero);
            (root.slots[index].as_ref().unwrap().clone(), policy)
        };
        Self::apply_config(&mut func, policy, slot, function, offset, data);
        let mut root = root.lock();
        root.slots[index] = Some(func);
        root.mmio_cache.fill(None);
    }

    fn write_index(bus: u8, slot: u8, function: u8, offset: usize, data: &[u8]) -> Option<usize> {
        if bus != 0
            || function >= 8
            || slot as usize >= PCI_SLOTS
            || offset >= 4096
            || data.len() > 4096 - offset
        {
            return None;
        }
        Some(slot as usize * 8 + function as usize)
    }

    fn apply_config(
        func: &mut Function,
        (firmware, io_at_zero, mmio_at_zero): (bool, bool, bool),
        slot: u8,
        function: u8,
        offset: usize,
        data: &[u8],
    ) {
        let start = log::log_enabled!(target: "vmlab_hv_vmm::pci::latency", log::Level::Debug)
            .then(std::time::Instant::now);
        let mut dev = func.dev.lock();
        // Split at dword boundaries so the device API (one dword per call)
        // is honoured even for accesses that straddle.
        let mut offset = offset;
        let mut data = data;
        while !data.is_empty() {
            let reg = offset / 4;
            let within = offset % 4;
            let n = data.len().min(4 - within);
            let chunk = &data[..n];
            if reg == 12
                && let Some(rom) = &mut func.rom
            {
                let mut value = rom.read_config().to_le_bytes();
                value[within..within + n].copy_from_slice(chunk);
                let value = u32::from_le_bytes(value);
                rom.sizing = value & 0xffff_f800 == 0xffff_f800;
                if !rom.sizing {
                    rom.value = value & (!((rom.image.size - 1) as u32) | 1);
                }
                offset += n;
                data = &data[n..];
                continue;
            }
            let is_low = |reg: usize| func.bars.iter().any(|b| b.dword == reg);
            let is_high = |reg: usize| func.bars.iter().any(|b| b.is_64bit() && b.dword + 1 == reg);
            if is_low(reg) {
                let idx = func.bars.iter().position(|b| b.dword == reg).unwrap();
                Self::write_low_dword(&mut func.bars[idx], within, chunk);
            } else if is_high(reg) {
                let idx = func
                    .bars
                    .iter()
                    .position(|b| b.is_64bit() && b.dword + 1 == reg)
                    .unwrap();
                Self::write_high_dword(&mut func.bars[idx], within, chunk);
            } else if reg < 1024 && !(firmware && (BAR_REG_BASE..BAR_REG_END).contains(&reg)) {
                dev.config_write(reg, within as u64, chunk);
            }
            offset += n;
            data = &data[n..];
        }
        func.command = dev.config_read(1) as u16;
        for bar in &func.bars {
            dev.set_bar_address(
                bar.info.index,
                bar_placement(firmware, io_at_zero, mmio_at_zero, func.command, bar),
            );
        }
        if log::log_enabled!(target: "vmlab_hv_vmm::pci::bars", log::Level::Debug) {
            let bars: Vec<String> = func
                .bars
                .iter()
                .map(|bar| {
                    format!(
                        "{}:{:#x}+{:#x}{}",
                        bar.info.index,
                        bar.addr,
                        bar.info.size,
                        if bar.sizing { "?" } else { "" }
                    )
                })
                .collect();
            log::debug!(target: "vmlab_hv_vmm::pci::bars", "PCI 00:{slot:02x}.{function} command={:#06x} bars=[{}] rom={:#x?}", func.command, bars.join(" "), func.rom.as_ref().map(|rom| rom.value));
        }
        if let Some(start) =
            start.filter(|start| start.elapsed() > std::time::Duration::from_millis(1))
        {
            log::debug!(target: "vmlab_hv_vmm::pci::latency", "PCI config write slot={slot} function={function} offset={offset} ns={}", start.elapsed().as_nanos());
        }
    }

    pub(crate) fn take_error(root: &Mutex<Self>) -> Option<String> {
        let devices: Vec<_> = root
            .lock()
            .slots
            .iter()
            .flatten()
            .map(|f| f.dev.clone())
            .collect();
        devices.into_iter().find_map(|dev| dev.lock().take_error())
    }

    /// VGA mappings must see the command and BARs from the same publication.
    pub(crate) fn memory_bar(&self, slot: u8, function: u8, index: usize) -> Option<u64> {
        let func = self
            .slots
            .get(slot as usize * 8 + function as usize)?
            .as_ref()?;
        let bar = func.bars.get(index)?;
        (func.command & 2 != 0 && !bar.sizing).then_some(bar.addr)
    }

    /// Overlay a partial write on the BAR's low dword and interpret it. The
    /// high dword of a 64-bit BAR is preserved: drivers may program the two
    /// dwords in either order.
    fn write_low_dword(bar: &mut BarState, within: usize, chunk: &[u8]) {
        let mut current = bar_low_read(bar).to_le_bytes();
        current[within..within + chunk.len()].copy_from_slice(chunk);
        let value = u32::from_le_bytes(current);
        let addr_bits_mask = match bar.info.kind {
            BarKind::Io => 0xFFFF_FFFCu32,
            _ => 0xFFFF_FFF0u32,
        };
        if value & addr_bits_mask == addr_bits_mask {
            bar.sizing = true;
        } else {
            bar.sizing = false;
            let high = if bar.is_64bit() {
                bar.addr & 0xFFFF_FFFF_0000_0000
            } else {
                0
            };
            bar.addr = (high | u64::from(value & addr_bits_mask)) & !(bar.info.size - 1);
        }
    }

    fn write_high_dword(bar: &mut BarState, within: usize, chunk: &[u8]) {
        let mut current = bar_high_read(bar).to_le_bytes();
        current[within..within + chunk.len()].copy_from_slice(chunk);
        let value = u32::from_le_bytes(current);
        if value == 0xFFFF_FFFF {
            // Stays in sizing until the low dword gets a real address; keep
            // the high half's all-ones read without a separate flag.
            bar.addr &= 0xFFFF_FFFF; // low half unchanged
            bar.sizing = true;
        } else {
            bar.sizing = false;
            bar.addr = ((bar.addr & 0xFFFF_FFFF) | (u64::from(value) << 32)) & !(bar.info.size - 1);
        }
    }

    /// Dispatch an MMIO read inside a BAR window. Returns whether a BAR
    /// covered it.
    pub fn dispatch_mmio_read(&mut self, addr: u64, data: &mut [u8]) -> bool {
        if let Some(target) = self.decode_mmio(addr) {
            target.read(data);
            true
        } else {
            false
        }
    }

    /// Dispatch an MMIO write inside a BAR window.
    pub fn dispatch_mmio_write(&mut self, addr: u64, data: &[u8]) -> bool {
        if let Some(target) = self.decode_mmio(addr) {
            target.write(data);
            true
        } else {
            false
        }
    }

    fn decode_mmio(&mut self, addr: u64) -> Option<PciTarget> {
        let cache_index = (addr >> 2) as usize & 3;
        if let Some(cached) = self.mmio_cache[cache_index].filter(|cached| cached.address == addr) {
            let function = self.slots[cached.slot].as_ref()?;
            return Some(PciTarget::Bar {
                dev: function.dev.clone(),
                slot: cached.slot,
                bar: cached.bar,
                offset: cached.offset,
            });
        }
        for func in self.slots.iter().flatten() {
            let Some(rom) = &func.rom else { continue };
            let base = (rom.value & !0x7ff) as u64;
            if rom.value & 1 != 0
                && base != 0
                && !rom.sizing
                && func.command & 2 != 0
                && addr >= base
                && addr - base < rom.image.size as u64
            {
                return Some(PciTarget::Rom {
                    image: rom.image.clone(),
                    offset: (addr - base) as usize,
                });
            }
        }
        for (slot, function) in self.slots.iter().enumerate() {
            let Some(func) = function.as_ref() else {
                continue;
            };
            if self.firmware && func.command & 2 == 0 {
                continue;
            }
            if let Some(bar) = func.bars.iter().find(|bar| {
                !matches!(bar.info.kind, BarKind::Io)
                    && !bar.sizing
                    && (bar.addr != 0 || self.mmio_at_zero)
                    && bar.addr <= addr
                    && addr - bar.addr < bar.info.size
            }) {
                let offset = addr - bar.addr;
                self.mmio_cache[cache_index] = Some(CachedMmioBar {
                    address: addr,
                    slot,
                    bar: bar.info.index,
                    offset,
                });
                return Some(PciTarget::Bar {
                    dev: func.dev.clone(),
                    slot,
                    bar: bar.info.index,
                    offset,
                });
            }
        }
        None
    }

    /// Dispatch a port-I/O read inside a BAR window.
    pub(crate) fn read_io(root: &Mutex<Self>, port: u16, data: &mut [u8]) -> bool {
        let target = root.lock().decode_io(port);
        target.map(|target| target.read(data)).is_some()
    }

    /// Dispatch a port-I/O write inside a BAR window.
    pub(crate) fn write_io(root: &Mutex<Self>, port: u16, data: &[u8]) -> bool {
        let target = root.lock().decode_io(port);
        target.map(|target| target.write(data)).is_some()
    }

    fn decode_io(&self, port: u16) -> Option<PciTarget> {
        let addr = u64::from(port);
        for (slot, function) in self.slots.iter().enumerate() {
            let Some(func) = function.as_ref() else {
                continue;
            };
            if self.firmware && func.command & 1 == 0 {
                continue;
            }
            for bar in &func.bars {
                if matches!(bar.info.kind, BarKind::Io)
                    && !bar.sizing
                    && (bar.addr != 0 || self.io_at_zero)
                    && bar.addr <= addr
                    && addr - bar.addr < bar.info.size
                {
                    return Some(PciTarget::Bar {
                        dev: func.dev.clone(),
                        slot,
                        bar: bar.info.index,
                        offset: addr - bar.addr,
                    });
                }
            }
        }
        None
    }

    /// Root-side BAR state for snapshots: per occupied slot, the programmed
    /// address and mid-sizing flag of each BAR, in registration order. The
    /// pre-assigned addresses are deterministic for a machine description,
    /// so only the guest-driven part needs saving.
    pub fn save_bar_states(&self) -> Vec<(u8, Vec<(u64, bool)>)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(slot, func)| {
                func.as_ref().map(|f| {
                    (
                        if self.firmware {
                            slot as u8
                        } else {
                            (slot / 8) as u8
                        },
                        f.bars
                            .iter()
                            .map(|b| (b.addr, b.sizing))
                            .chain(f.rom.iter().map(|rom| (rom.value as u64, rom.sizing)))
                            .collect(),
                    )
                })
            })
            .collect()
    }

    /// Restore BAR state saved by [`PciRoot::save_bar_states`]. The slot
    /// and BAR layout must match, which the machine-description digest
    /// guarantees for a compatible snapshot.
    pub fn restore_bar_states(&mut self, saved: &[(u8, Vec<(u64, bool)>)]) -> Result<(), String> {
        self.mmio_cache.fill(None);
        for (slot, bars) in saved {
            let index = if self.firmware {
                *slot as usize
            } else {
                *slot as usize * 8
            };
            let Some(func) = self.slots.get_mut(index).and_then(|s| s.as_mut()) else {
                return Err(format!("saved PCI state names slot {slot}, which is empty"));
            };
            if func.bars.len() + usize::from(func.rom.is_some()) != bars.len() {
                return Err(format!(
                    "saved PCI state for slot {slot} has {} bars, this machine has {}",
                    bars.len(),
                    func.bars.len()
                ));
            }
            for (bar, (addr, sizing)) in func.bars.iter_mut().zip(bars) {
                bar.addr = *addr;
                bar.sizing = *sizing;
            }
            if let Some(rom) = &mut func.rom {
                let (value, sizing) = bars.last().unwrap();
                rom.value = *value as u32;
                rom.sizing = *sizing;
            }
            let mut dev = func.dev.lock();
            func.command = dev.config_read(1) as u16;
            for bar in &func.bars {
                dev.set_bar_address(
                    bar.info.index,
                    bar_placement(
                        self.firmware,
                        self.io_at_zero,
                        self.mmio_at_zero,
                        func.command,
                        bar,
                    ),
                );
            }
        }
        Ok(())
    }
}

/// The address a function is told its BAR is at, or `None` while the root
/// does not decode it: unprogrammed, mid-sizing, or, on a root that firmware
/// programs, with the BAR's decode bit of the command register clear. A
/// function registers kernel-side decoding from this (queue doorbells, direct
/// mappings), so it must not outlive what `decode_mmio` and `decode_io` decode.
/// Port 0 is an address only where `io_at_zero` says so, and memory address
/// 0 only where `mmio_at_zero` does.
fn bar_placement(
    firmware: bool,
    io_at_zero: bool,
    mmio_at_zero: bool,
    command: u16,
    bar: &BarState,
) -> Option<u64> {
    let io = matches!(bar.info.kind, BarKind::Io);
    let enable = if io { 1 } else { 2 };
    ((bar.addr != 0 || io && io_at_zero || !io && mmio_at_zero)
        && !bar.sizing
        && (!firmware || command & enable != 0))
        .then_some(bar.addr)
}

fn bar_low_read(bar: &BarState) -> u32 {
    if bar.sizing {
        let mask = !(bar.info.size - 1) as u32;
        let addr_bits = match bar.info.kind {
            BarKind::Io => mask & 0xFFFF_FFFC,
            _ => mask & 0xFFFF_FFF0,
        };
        addr_bits | bar.flags()
    } else {
        (bar.addr as u32) | bar.flags()
    }
}

fn bar_high_read(bar: &BarState) -> u32 {
    if bar.sizing {
        (!(bar.info.size - 1) >> 32) as u32
    } else {
        (bar.addr >> 32) as u32
    }
}

/// The CF8/CFC configuration port pair, registered on the port-I/O bus at
/// 0xCF8 (covering CF8..D00).
pub struct PciConfigIo {
    root: Arc<Mutex<PciRoot>>,
    address: u32,
}

impl PciConfigIo {
    pub fn new(root: Arc<Mutex<PciRoot>>) -> Self {
        PciConfigIo { root, address: 0 }
    }

    fn bdf(&self) -> (u8, u8, u8, usize) {
        let a = self.address;
        let bus = ((a >> 16) & 0xFF) as u8;
        let slot = ((a >> 11) & 0x1F) as u8;
        let function = ((a >> 8) & 0x7) as u8;
        let reg = ((a >> 2) & 0x3F) as usize;
        (bus, slot, function, reg)
    }
}

impl vmlab_hv_devices::Snapshot for PciConfigIo {
    fn state_id(&self) -> String {
        "pci-config-address".into()
    }
    fn save_state(&self) -> Result<Vec<u8>, vmlab_hv_devices::DeviceError> {
        Ok(self.address.to_le_bytes().to_vec())
    }
    fn restore_state(&mut self, state: &[u8]) -> Result<(), vmlab_hv_devices::DeviceError> {
        self.address = u32::from_le_bytes(state.try_into().map_err(|_| {
            vmlab_hv_devices::DeviceError::State("invalid PCI config address".into())
        })?);
        Ok(())
    }
}

impl BusDevice for PciConfigIo {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        match offset {
            0..=3 => {
                let bytes = self.address.to_le_bytes();
                copy_into(data, &bytes[offset as usize..]);
            }
            4..=7 if self.address & 0x8000_0000 != 0 => {
                let (bus, slot, function, reg) = self.bdf();
                let dword = PciRoot::read_config(&self.root, bus, slot, function, reg);
                let bytes = dword.to_le_bytes();
                copy_into(data, &bytes[(offset - 4) as usize..]);
            }
            _ => data.fill(0xFF),
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        match offset {
            0..=3 => {
                let mut bytes = self.address.to_le_bytes();
                overlay(&mut bytes[offset as usize..], data);
                self.address = u32::from_le_bytes(bytes);
            }
            4..=7 if self.address & 0x8000_0000 != 0 => {
                let (bus, slot, function, reg) = self.bdf();
                // CF8 selects one dword. An access that runs past it, at
                // 0xcfd-0xcff, ends at the dword as the read does.
                let within = (offset - 4) as usize;
                let data = &data[..data.len().min(4 - within)];
                PciRoot::write_config(&self.root, bus, slot, function, reg * 4 + within, data);
            }
            _ => {}
        }
    }
}

/// The ECAM (MMCONFIG) window: 256 MiB at [`MMCONFIG_BASE`], encoding
/// `(bus << 20) | (slot << 15) | (function << 12) | register offset`.
pub struct PciEcam {
    root: Arc<Mutex<PciRoot>>,
}

impl PciEcam {
    pub fn new(root: Arc<Mutex<PciRoot>>) -> Self {
        PciEcam { root }
    }
}

impl BusDevice for PciEcam {
    fn read(&mut self, mut offset: u64, mut data: &mut [u8]) {
        while !data.is_empty() {
            if offset >= MMCONFIG_SIZE {
                data.fill(0xff);
                break;
            }
            let (bus, slot, function, conf_off) = ecam_decode(offset);
            let within = conf_off % 4;
            let len = data.len().min(4 - within);
            let value = PciRoot::read_config(&self.root, bus, slot, function, conf_off / 4);
            let value = value.to_le_bytes();
            data[..len].copy_from_slice(&value[within..within + len]);
            data = &mut data[len..];
            offset += len as u64;
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        if offset >= MMCONFIG_SIZE {
            return;
        }
        let (bus, slot, function, conf_off) = ecam_decode(offset);
        PciRoot::write_config(&self.root, bus, slot, function, conf_off, data);
    }
}

fn ecam_decode(offset: u64) -> (u8, u8, u8, usize) {
    let bus = (offset >> 20) as u8;
    let slot = ((offset >> 15) & 0x1F) as u8;
    let function = ((offset >> 12) & 0x7) as u8;
    let conf_off = (offset & 0xFFF) as usize;
    (bus, slot, function, conf_off)
}

fn copy_into(data: &mut [u8], source: &[u8]) {
    let n = data.len().min(source.len());
    data[..n].copy_from_slice(&source[..n]);
    data[n..].fill(0xFF);
}

fn overlay(target: &mut [u8], source: &[u8]) {
    let n = target.len().min(source.len());
    target[..n].copy_from_slice(&source[..n]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One recorded BAR or config access: register/index, offset, bytes,
    /// write flag.
    type Access = (u8, u64, Vec<u8>, bool);

    /// A minimal PCI function: a vendor dword, two BARs, and a log of BAR
    /// and config traffic.
    struct FakePci {
        bars: Vec<BarInfo>,
        command: u32,
        config_reads: usize,
        bar_log: Mutex<Vec<Access>>,
        config_log: Mutex<Vec<(usize, u64, Vec<u8>)>>,
        bar_gate: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
        config_gate: Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>,
        placements: Vec<(u8, Option<u64>)>,
    }

    impl FakePci {
        fn new(bars: Vec<BarInfo>) -> Arc<Mutex<FakePci>> {
            Arc::new(Mutex::new(FakePci {
                bars,
                command: 0,
                config_reads: 0,
                bar_log: Mutex::new(Vec::new()),
                config_log: Mutex::new(Vec::new()),
                bar_gate: None,
                config_gate: None,
                placements: Vec::new(),
            }))
        }
    }

    impl PciDevice for FakePci {
        fn set_bar_address(&mut self, bar: u8, address: Option<u64>) {
            self.placements.push((bar, address));
        }

        fn config_read(&mut self, reg: usize) -> u32 {
            self.config_reads += 1;
            match reg {
                0 => 0xABCD_1234,
                1 => self.command,
                2 => 0x1000_0000, // class code in the top byte
                _ => 0,
            }
        }

        fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
            if let Some((started, release)) = self.config_gate.take() {
                started.send(()).unwrap();
                release.recv().unwrap();
            }
            self.config_log.lock().push((reg, offset, data.to_vec()));
            if reg == 1 {
                let mut command = self.command.to_le_bytes();
                let offset = offset as usize;
                command[offset..offset + data.len()].copy_from_slice(data);
                self.command = u32::from_le_bytes(command);
            }
        }

        fn bars(&self) -> Vec<BarInfo> {
            self.bars.clone()
        }

        fn bar_read(&mut self, bar: u8, offset: u64, data: &mut [u8]) {
            self.bar_log
                .lock()
                .push((bar, offset, vec![0xAA; data.len()], false));
            data.fill(0xAA);
        }

        fn bar_write(&mut self, bar: u8, offset: u64, data: &[u8]) {
            if let Some((started, release)) = self.bar_gate.take() {
                started.send(()).unwrap();
                release.recv().unwrap();
            }
            self.bar_log.lock().push((bar, offset, data.to_vec(), true));
        }
    }

    fn test_bars() -> Vec<BarInfo> {
        vec![
            BarInfo {
                index: 0,
                size: 0x1000,
                kind: BarKind::Mmio32,
            },
            BarInfo {
                index: 2,
                size: 0x2000,
                kind: BarKind::Mmio64 {
                    prefetchable: false,
                },
            },
        ]
    }

    fn root_with_fake() -> (Arc<Mutex<PciRoot>>, Arc<Mutex<FakePci>>) {
        let dev = FakePci::new(test_bars());
        let mut root = PciRoot::new(0x1_0000_0000);
        root.add_device(dev.clone()).unwrap();
        (Arc::new(Mutex::new(root)), dev)
    }

    #[test]
    fn blocked_config_write_leaves_other_functions_accessible() {
        let (root, device) = root_with_fake();
        root.lock().add_device(FakePci::new(test_bars())).unwrap();
        let mut ecam = PciEcam::new(root.clone());
        let address = 0xc300_0000u32;
        ecam.write((2 << 15) + 16, &address.to_le_bytes());
        let (started, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        device.lock().config_gate = Some((started, released));
        let worker = std::thread::spawn(move || ecam.write((1 << 15) + 4, &[2]));
        let timeout = std::time::Duration::from_secs(2);
        entered.recv_timeout(timeout).unwrap();

        let (finished, done) = std::sync::mpsc::channel();
        let other = {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut ports = PciConfigIo::new(root.clone());
                ports.write(0, &0x8000_1000u32.to_le_bytes());
                let mut id = [0; 4];
                ports.read(4, &mut id);
                let mut bytes = [0; 4];
                assert!(PciRoot::read_mmio(&root, u64::from(address), &mut bytes));
                finished.send((u32::from_le_bytes(id), bytes)).unwrap();
            })
        };
        let result = done.recv_timeout(timeout);
        release.send(()).unwrap();
        worker.join().unwrap();
        other.join().unwrap();
        assert_eq!(result.unwrap(), (0xabcd_1234, [0xaa; 4]));
        assert_eq!(device.lock().command, 2);
    }

    #[test]
    fn blocked_gpu_bar_does_not_delay_another_pci_function() {
        let gpu = FakePci::new(test_bars());
        let audio = FakePci::new(test_bars());
        let mut root = PciRoot::q35(1 << 32);
        for (slot, device, address) in [(3, gpu.clone(), 0xc200_0000u32), (27, audio, 0xc300_0000)]
        {
            root.add_device_at(slot, 0, device).unwrap();
            root.config_write(0, slot, 0, 16, &address.to_le_bytes());
            root.config_write(0, slot, 0, 4, &2u16.to_le_bytes());
        }
        let root = Arc::new(Mutex::new(root));
        let (started, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        gpu.lock().bar_gate = Some((started, released));
        let gpu_worker = {
            let root = root.clone();
            std::thread::spawn(move || assert!(PciRoot::write_mmio(&root, 0xc200_0040, &[1])))
        };
        entered
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (finished, done) = std::sync::mpsc::channel();
        let audio_worker = {
            let root = root.clone();
            std::thread::spawn(move || {
                let mut bytes = [0; 4];
                assert!(PciRoot::read_mmio(&root, 0xc300_0040, &mut bytes));
                finished.send(bytes).unwrap();
            })
        };
        let result = done.recv_timeout(std::time::Duration::from_millis(100));
        release.send(()).unwrap();
        gpu_worker.join().unwrap();
        audio_worker.join().unwrap();
        assert_eq!(
            result.expect("GPU BAR service blocked HDA register access"),
            [0xaa; 4]
        );
    }

    #[test]
    fn blocked_io_bar_does_not_delay_another_pci_function() {
        let io = FakePci::new(vec![BarInfo {
            index: 0,
            size: 0x100,
            kind: BarKind::Io,
        }]);
        let mut root = PciRoot::new(1 << 32);
        root.add_device(io.clone()).unwrap();
        root.add_device(FakePci::new(test_bars())).unwrap();
        let root = Arc::new(Mutex::new(root));
        let (started, entered) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        io.lock().bar_gate = Some((started, released));
        let writer = {
            let root = root.clone();
            std::thread::spawn(move || assert!(PciRoot::write_io(&root, IO_ALLOC_BASE, &[1])))
        };
        entered.recv().unwrap();

        let mut bytes = [0; 4];
        // Check before attempting MMIO so a regression fails without hanging.
        let root_available = root.try_lock().is_some();
        let read = root_available && PciRoot::read_mmio(&root, MMIO32_BASE, &mut bytes);
        release.send(()).unwrap();
        writer.join().unwrap();
        assert!(root_available, "I/O BAR service holds the PCI root lock");
        assert!(read);
        assert_eq!(bytes, [0xaa; 4]);
    }

    #[test]
    fn high_dword_of_a_large_bar_is_size_aligned() {
        let device = FakePci::new(vec![BarInfo {
            index: 0,
            size: 0x4_0000_0000,
            kind: BarKind::Mmio64 { prefetchable: true },
        }]);
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(1, 0, device.clone()).unwrap();
        root.config_write(0, 1, 0, 4, &[2]);
        root.config_write(0, 1, 0, 16, &0x0cu32.to_le_bytes());
        root.config_write(0, 1, 0, 20, &3u32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 5), 0);
        assert_eq!(device.lock().placements.last(), Some(&(0, None)));

        root.config_write(0, 1, 0, 20, &7u32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 5), 4);
        assert_eq!(
            device.lock().placements.last(),
            Some(&(0, Some(0x4_0000_0000)))
        );
    }

    #[test]
    fn bar_assignment_is_reported_with_flags() {
        let (root, dev) = root_with_fake();
        let mut root = root.lock();
        let mut d = dev.lock();
        // BAR0 at the bottom of the 32-bit window, plain MMIO flags.
        assert_eq!(root.config_read(0, 1, 0, 4), MMIO32_BASE as u32);
        // BAR2 (64-bit) at the bottom of the 64-bit window (4 GiB): the low
        // dword is 0 | the 64-bit type flag, the high dword is 1.
        assert_eq!(root.config_read(0, 1, 0, 6), 0x4);
        assert_eq!(root.config_read(0, 1, 0, 7), 1);
        assert_eq!(d.config_read(0), 0xABCD_1234);
    }

    #[test]
    fn bar_sizing_round_trip() {
        let (root, _dev) = root_with_fake();
        let mut root = root.lock();
        // Driver sizes BAR0: write all ones, read back size mask | flags.
        root.config_write(0, 1, 0, 16, &0xFFFF_FFF0u32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 4), 0xFFFF_F000);
        // Driver assigns an address inside the window.
        root.config_write(0, 1, 0, 16, &0xC100_0000u32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 4), 0xC100_0000);
        // 64-bit BAR: size both dwords, then program a >4G address.
        root.config_write(0, 1, 0, 24, &0xFFFF_FFFFu32.to_le_bytes());
        root.config_write(0, 1, 0, 28, &0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 6), 0xFFFF_E004);
        assert_eq!(root.config_read(0, 1, 0, 7), 0xFFFF_FFFF);
        root.config_write(0, 1, 0, 24, &0x2000_0000u32.to_le_bytes());
        root.config_write(0, 1, 0, 28, &2u32.to_le_bytes());
        assert_eq!(root.config_read(0, 1, 0, 6), 0x2000_0004);
        assert_eq!(root.config_read(0, 1, 0, 7), 2);
    }

    #[test]
    fn bar_dispatch_follows_programmed_address() {
        let (root, dev) = root_with_fake();
        let mut root = root.lock();
        // Not programmed yet: dispatches at the pre-assigned address.
        let mut data = [0u8; 2];
        assert!(root.dispatch_mmio_read(MMIO32_BASE + 0x40, &mut data));
        assert_eq!(data, [0xAA, 0xAA]);
        // Program it elsewhere; dispatch follows.
        root.config_write(0, 1, 0, 16, &0xC200_0000u32.to_le_bytes());
        assert!(root.dispatch_mmio_write(0xC200_0000 + 8, &[0x55, 0x66]));
        let log = dev.lock().bar_log.lock().clone();
        assert_eq!(log.last().unwrap(), &(0, 8, vec![0x55, 0x66], true));
        // Outside any BAR: unhandled.
        assert!(!root.dispatch_mmio_read(0xDEAD_0000, &mut data));
    }

    #[test]
    fn repeated_mmio_dispatch_does_not_rescan_pci_config() {
        let device = FakePci::new(test_bars());
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(3, 0, device.clone()).unwrap();
        root.config_write(0, 3, 0, 16, &0xc200_0000u32.to_le_bytes());
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        assert!(root.dispatch_mmio_write(0xc200_0040, &[1, 2]));
        let reads = device.lock().config_reads;
        for _ in 0..16 {
            assert!(root.dispatch_mmio_write(0xc200_0040, &[3, 4]));
            let mut bytes = [0; 2];
            assert!(root.dispatch_mmio_read(0xc200_0040, &mut bytes));
            assert_eq!(bytes, [0xaa; 2]);
        }
        assert_eq!(device.lock().config_reads, reads);
        assert_eq!(device.lock().bar_log.lock().len(), 33);
    }

    #[test]
    fn mmio_dispatch_rechecks_command_sizing_relocation_and_restore() {
        let device = FakePci::new(test_bars());
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(3, 0, device.clone()).unwrap();
        root.config_write(0, 3, 0, 16, &0xc200_0000u32.to_le_bytes());
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        let saved = root.save_bar_states();
        assert!(root.dispatch_mmio_write(0xc200_0040, &[1]));
        root.config_write(0, 3, 0, 4, &[0]);
        assert!(!root.dispatch_mmio_write(0xc200_0040, &[2]));
        root.config_write(0, 3, 0, 4, &[2]);
        assert!(root.dispatch_mmio_write(0xc200_0040, &[3]));
        root.config_write(0, 3, 0, 16, &u32::MAX.to_le_bytes());
        assert!(!root.dispatch_mmio_write(0xc200_0040, &[4]));
        root.config_write(0, 3, 0, 16, &0xc300_0000u32.to_le_bytes());
        assert!(root.dispatch_mmio_write(0xc300_0040, &[5]));
        assert!(!root.dispatch_mmio_write(0xc200_0040, &[6]));
        device.lock().placements.clear();
        root.restore_bar_states(&saved).unwrap();
        assert!(!root.dispatch_mmio_write(0xc300_0040, &[7]));
        assert!(root.dispatch_mmio_write(0xc200_0040, &[8]));
        // A restore tells the function where its BARs are, as a config
        // write does: a function with kernel registrations moves them.
        assert!(device.lock().placements.contains(&(0, Some(0xc200_0000))));
    }

    #[test]
    fn doorbells_follow_the_memory_enable_bit() {
        // A function registers its queue doorbells in the kernel from the
        // address `set_bar_address` gives it. On a q35 root that address
        // must go away with memory decoding, as the userspace dispatch does.
        let device = FakePci::new(test_bars());
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(3, 0, device.clone()).unwrap();
        let last = |device: &Arc<Mutex<FakePci>>| {
            let device = device.lock();
            device
                .placements
                .iter()
                .rev()
                .find(|(bar, _)| *bar == 0)
                .map(|(_, address)| *address)
        };
        root.config_write(0, 3, 0, 16, &0xc200_0000u32.to_le_bytes());
        assert_eq!(last(&device), Some(None));
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        assert_eq!(last(&device), Some(Some(0xc200_0000)));
        let saved = root.save_bar_states();
        root.config_write(0, 3, 0, 4, &0u16.to_le_bytes());
        assert_eq!(last(&device), Some(None));
        assert!(!root.dispatch_mmio_write(0xc200_0040, &[1]));
        // A restore follows the bit the function holds, as a config write.
        root.restore_bar_states(&saved).unwrap();
        assert_eq!(last(&device), Some(None));
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        assert_eq!(last(&device), Some(Some(0xc200_0000)));
        // The I/O enable bit does not place a memory BAR.
        root.config_write(0, 3, 0, 4, &1u16.to_le_bytes());
        assert_eq!(last(&device), Some(None));
    }

    #[test]
    fn a_root_without_firmware_places_bars_whatever_the_command_register() {
        let (root, device) = root_with_fake();
        root.lock().config_write(0, 1, 0, 4, &0u16.to_le_bytes());
        let device = device.lock();
        let (_, address) = device.placements.iter().rev().find(|p| p.0 == 0).unwrap();
        assert!(address.is_some());
    }

    #[test]
    fn an_io_bar_at_port_zero_decodes_on_virt_and_not_on_q35() {
        for (mut root, decodes) in [
            (PciRoot::virt(1 << 32), true),
            (PciRoot::q35(1 << 32), false),
        ] {
            let device = FakePci::new(vec![BarInfo {
                index: 0,
                size: 0x80,
                kind: BarKind::Io,
            }]);
            root.add_device_at(1, 0, device.clone()).unwrap();
            // AAVMF writes 0 to the BAR and enables I/O decode.
            root.config_write(0, 1, 0, 16, &1u32.to_le_bytes());
            root.config_write(0, 1, 0, 4, &1u16.to_le_bytes());
            let root = Mutex::new(root);
            let mut bytes = [0; 2];
            assert_eq!(PciRoot::read_io(&root, 0x10, &mut bytes), decodes);
            let placed = device
                .lock()
                .placements
                .iter()
                .rev()
                .find(|p| p.0 == 0)
                .unwrap()
                .1;
            assert_eq!(placed, decodes.then_some(0));
            // With I/O decode off, port 0 is nothing on either root.
            root.lock().config_write(0, 1, 0, 4, &0u16.to_le_bytes());
            assert!(!PciRoot::read_io(&root, 0x10, &mut bytes));
        }
    }

    #[test]
    fn mmio_dispatch_keeps_rom_priority_over_an_overlapping_bar() {
        let device = FakePci::new(test_bars());
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(3, 0, device.clone()).unwrap();
        root.config_write(0, 3, 0, 16, &0xc200_0000u32.to_le_bytes());
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        let mut bytes = [0; 2];
        assert!(root.dispatch_mmio_read(0xc200_0000, &mut bytes));
        assert_eq!(bytes, [0xaa; 2]);
        root.attach_option_rom(3, 0, &[0x55, 0xaa, 1]).unwrap();
        root.config_write(0, 3, 0, 0x30, &0xc200_0001u32.to_le_bytes());
        assert!(root.dispatch_mmio_read(0xc200_0000, &mut bytes));
        assert_eq!(bytes, [0x55, 0xaa]);
        let writes = device.lock().bar_log.lock().len();
        assert!(root.dispatch_mmio_write(0xc200_0000, &[0; 2]));
        assert_eq!(device.lock().bar_log.lock().len(), writes);
        root.config_write(0, 3, 0, 0x30, &0xc200_0000u32.to_le_bytes());
        assert!(root.dispatch_mmio_read(0xc200_0000, &mut bytes));
        assert_eq!(bytes, [0xaa; 2]);
    }

    #[test]
    fn a_device_rom_is_sized_at_once_and_read_on_the_first_guest_access() {
        let mut bars = test_bars();
        bars.push(BarInfo {
            index: 6,
            size: 0x1_0000,
            kind: BarKind::Mmio32,
        });
        let device = FakePci::new(bars);
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(3, 0, device.clone()).unwrap();
        // Sizing and placement need no byte of the ROM: a passed-through
        // card's flash takes seconds to read.
        root.config_write(0, 3, 0, 0x30, &0xffff_f800u32.to_le_bytes());
        assert_eq!(root.config_read(0, 3, 0, 12), 0xffff_0000);
        root.config_write(0, 3, 0, 0x30, &0xc300_0001u32.to_le_bytes());
        root.config_write(0, 3, 0, 4, &2u16.to_le_bytes());
        assert!(device.lock().bar_log.lock().is_empty());
        let mut bytes = [0; 2];
        assert!(root.dispatch_mmio_read(0xc300_0000, &mut bytes));
        assert_eq!(bytes, [0xaa; 2]);
        assert!(root.dispatch_mmio_read(0xc300_fffe, &mut bytes));
        assert_eq!(bytes, [0xaa; 2]);
        // One read of the whole ROM serves every later access.
        let log = device.lock().bar_log.lock().clone();
        assert_eq!(log.len(), 1);
        assert_eq!((log[0].0, log[0].1, log[0].2.len()), (6, 0, 0x1_0000));
    }

    #[test]
    fn cf8_cfc_routes_config_reads() {
        let (root, _dev) = root_with_fake();
        let root = Arc::try_unwrap(root).ok().unwrap().into_inner();
        let shared = Arc::new(Mutex::new(root));
        let mut cfg = PciConfigIo::new(shared.clone());
        // Address register read-back.
        cfg.write(0, &0x8000_0800u32.to_le_bytes());
        let mut out = [0u8; 4];
        cfg.read(0, &mut out);
        assert_eq!(u32::from_le_bytes(out), 0x8000_0800);
        // Vendor dword of slot 1, reg 0, through CFC.
        cfg.write(0, &0x8000_0800u32.to_le_bytes()); // bus 0, slot 1, fn 0, reg 0
        cfg.read(4, &mut out);
        assert_eq!(u32::from_le_bytes(out), 0xABCD_1234);
        // Empty slot 2 reads all ones.
        cfg.write(0, &0x8000_1000u32.to_le_bytes());
        cfg.read(4, &mut out);
        assert_eq!(u32::from_le_bytes(out), 0xFFFF_FFFF);
        // BAR write through CFC: address register selects dword 4 (BAR0).
        cfg.write(0, &0x8000_0810u32.to_le_bytes());
        cfg.write(4, &0xFFFF_FFF0u32.to_le_bytes());
        assert_eq!(shared.lock().config_read(0, 1, 0, 4), 0xFFFF_F000);
    }

    #[test]
    fn ecam_reads_each_config_dword_once() {
        let (root, device) = root_with_fake();
        let mut ecam = PciEcam::new(root);
        let reads = device.lock().config_reads;
        let mut bytes = [0; 4];
        ecam.read(1 << 15, &mut bytes);
        assert_eq!(device.lock().config_reads - reads, 1);
        assert_eq!(u32::from_le_bytes(bytes), 0xabcd_1234);
        ecam.read((1 << 15) + 3, &mut bytes);
        assert_eq!(device.lock().config_reads - reads, 3);
    }

    #[test]
    fn ecam_reads_config_space() {
        let (root, _dev) = root_with_fake();
        let root = Arc::try_unwrap(root).ok().unwrap().into_inner();
        let mut ecam = PciEcam::new(Arc::new(Mutex::new(root)));
        let mut out = [0u8; 4];
        // Slot 1, function 0, register 0.
        ecam.read((1usize << 15) as u64, &mut out);
        assert_eq!(u32::from_le_bytes(out), 0xABCD_1234);
        // Beyond the window reads 0xFF.
        ecam.read(MMCONFIG_SIZE + 4, &mut out);
        assert_eq!(out, [0xFF; 4]);
        // A BAR write via ECAM reaches the root.
        ecam.write((1usize << 15) as u64 + 16, &0xFFFF_FFF0u32.to_le_bytes());
    }

    #[test]
    fn non_bar_writes_reach_the_device() {
        let (root, dev) = root_with_fake();
        root.lock().config_write(0, 1, 0, 4, &[0x07, 0x00]);
        let log = dev.lock().config_log.lock().clone();
        assert_eq!(log, vec![(1, 0, vec![0x07, 0x00])]);
    }

    #[test]
    fn io_bar_allocation_and_dispatch() {
        let dev = FakePci::new(vec![BarInfo {
            index: 3,
            size: 0x100,
            kind: BarKind::Io,
        }]);
        let mut root = PciRoot::new(0x1_0000_0000);
        root.add_device(dev.clone()).unwrap();
        assert_eq!(root.config_read(0, 1, 0, 7), u32::from(IO_ALLOC_BASE) | 0x1);
        let root = Mutex::new(root);
        let data = [0u8; 1];
        assert!(PciRoot::write_io(&root, IO_ALLOC_BASE + 3, &data));
        assert!(!PciRoot::write_io(&root, 0x3F8, &data));
    }

    #[test]
    fn explicit_functions_extended_config_and_firmware_bars() {
        let mut root = PciRoot::q35(1 << 32);
        let dev = FakePci::new(test_bars());
        root.add_device_at(31, 3, dev.clone()).unwrap();
        root.add_device_at(31, 0, FakePci::new(vec![])).unwrap();
        assert_eq!(root.config_read(0, 31, 0, 3) & 0x0080_0000, 0x0080_0000);
        assert!(root.add_device_at(31, 3, dev.clone()).is_err());
        assert!(root.add_device_at(32, 0, dev.clone()).is_err());
        assert!(root.add_device_at(0, 8, dev.clone()).is_err());
        assert_eq!(root.config_read(0, 31, 3, 4), 0);
        root.config_write(0, 31, 3, 0xffc, &[1, 2, 3, 4]);
        assert_eq!(
            dev.lock().config_log.lock().last().unwrap(),
            &(1023, 0, vec![1, 2, 3, 4])
        );
        assert_eq!(root.config_read(0, 31, 3, 1024), u32::MAX);
        assert_eq!(root.config_read(1, 31, 3, 0), u32::MAX);
        root.config_write(0, 31, 3, 16, &0xc001_ffffu32.to_le_bytes());
        assert_eq!(root.config_read(0, 31, 3, 4), 0xc001_f000);
        let saved = root.save_bar_states();
        root.config_write(0, 31, 3, 16, &0xc002_0000u32.to_le_bytes());
        root.restore_bar_states(&saved).unwrap();
        assert_eq!(root.config_read(0, 31, 3, 4), 0xc001_f000);
    }

    #[test]
    fn cfc_write_does_not_cross_the_dword() {
        let (root, dev) = root_with_fake();
        let mut cfg = PciConfigIo::new(root);
        // Slot 1, register 63: the last dword CF8 can address.
        cfg.write(0, &0x8000_08fcu32.to_le_bytes());
        cfg.write(7, &[1, 2, 3, 4]);
        let log = dev.lock().config_log.lock().clone();
        assert_eq!(log, vec![(63, 3, vec![1])]);
        // Register 4 is a BAR of the fake function. A write that starts in
        // register 3 leaves it alone.
        let bar = cfg.root.lock().config_read(0, 1, 0, 4);
        cfg.write(0, &0x8000_080cu32.to_le_bytes());
        cfg.write(6, &[0xff; 4]);
        let log = dev.lock().config_log.lock().clone();
        assert_eq!(log[1..], [(3, 2, vec![0xff; 2])]);
        assert_eq!(cfg.root.lock().config_read(0, 1, 0, 4), bar);
    }

    #[test]
    fn cf8_disable_bit_and_cfc_location() {
        let (root, _) = root_with_fake();
        let mut io = PciConfigIo::new(root);
        let mut bytes = [0; 4];
        io.write(0, &0x800u32.to_le_bytes());
        io.read(4, &mut bytes);
        assert_eq!(bytes, [0xff; 4]);
        io.write(0, &0x8000_0800u32.to_le_bytes());
        io.read(4, &mut bytes);
        assert_eq!(u32::from_le_bytes(bytes), 0xabcd_1234);
        io.read(8, &mut bytes);
        assert_eq!(bytes, [0xff; 4]);
    }

    #[test]
    fn native_vga_rom_bar_and_prefetchable_framebuffer() {
        let mut root = PciRoot::q35(1 << 32);
        let vga = Arc::new(Mutex::new(
            vmlab_hv_devices::display::StandardVga::new("vga", &[0x55, 0xaa, 1]).unwrap(),
        ));
        root.add_device_at(4, 0, vga).unwrap();
        assert_eq!(root.config_read(0, 4, 0, 4), 8);
        root.config_write(0, 4, 0, 0x30, &u32::MAX.to_le_bytes());
        assert_eq!(root.config_read(0, 4, 0, 12), 0xfffe_0000);
        root.config_write(0, 4, 0, 0x30, &0xfebc_0001u32.to_le_bytes());
        let mut signature = [0; 3];
        assert!(root.dispatch_mmio_read(0xfebc_0000, &mut signature));
        assert_eq!(signature, [0x55, 0xaa, 1]);
        assert!(root.dispatch_mmio_write(0xfebc_0000, &[0; 3]));
        root.config_write(0, 4, 0, 0x30, &0xfebc_0000u32.to_le_bytes());
        assert!(!root.dispatch_mmio_read(0xfebc_0000, &mut signature));
    }
}
