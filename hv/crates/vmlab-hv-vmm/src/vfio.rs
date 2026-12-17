//! VFIO container, DMA, direct BAR mappings and KVM eventfd routing.

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kvm_bindings::*;
use kvm_ioctls::VmFd;
use parking_lot::Mutex;
use vfio_bindings::bindings::vfio::*;
use vfio_ioctls::{VfioContainer, VfioDevice, VfioDeviceFd, VfioRegionInfoCap};
use vmlab_hv_devices::vfio::{Backend, InterruptMode, VfioPci, mapping_plan};
use vmlab_hv_devices::{BarInfo, BarKind, GuestMemory, MsiMessage};
use vmlab_hv_proto::machine::MachineDescription;
use vmm_sys_util::eventfd::EventFd;

pub(crate) type AssignedDevice = VfioPci<Host>;

pub(crate) fn validate_address(address: &str) -> Result<(), String> {
    let bytes = address.as_bytes();
    if bytes.len() != 12
        || bytes[4] != b':'
        || bytes[7] != b':'
        || bytes[10] != b'.'
        || !bytes
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7 | 10) || b.is_ascii_hexdigit())
        || u8::from_str_radix(&address[8..10], 16).map_or(true, |d| d >= 32)
        || bytes[11] > b'7'
        || !bytes[11].is_ascii_digit()
        || address != address.to_ascii_lowercase()
    {
        return Err(format!(
            "invalid VFIO host PCI address {address:?}; expected dddd:bb:dd.f"
        ));
    }
    Ok(())
}

fn preflight(root: &Path, address: &str) -> Result<PathBuf, String> {
    validate_address(address)?;
    let path = root.join(address);
    let driver = std::fs::read_link(path.join("driver")).map_err(|_| format!("VFIO {address} is not bound to vfio-pci; bind the designated device before starting vmlab-hv"))?;
    if driver.file_name().is_none_or(|name| name != "vfio-pci") {
        return Err(format!(
            "VFIO {address} is bound to {}, not vfio-pci; vmlab-hv never changes driver bindings",
            driver.display()
        ));
    }
    if !path.join("iommu_group").exists() {
        return Err(format!("VFIO {address} has no IOMMU group"));
    }
    Ok(path)
}

pub(crate) fn preflight_machine(desc: &MachineDescription) -> Result<(), String> {
    for device in &desc.vfio {
        preflight(Path::new("/sys/bus/pci/devices"), &device.host)?;
    }
    Ok(())
}

struct Routes {
    vm: Arc<VmFd>,
    msi: BTreeMap<u32, MsiMessage>,
    allocated: BTreeSet<u32>,
}

fn chip(gsi: u32, irqchip: u32, pin: u32) -> kvm_irq_routing_entry {
    kvm_irq_routing_entry {
        gsi,
        type_: KVM_IRQ_ROUTING_IRQCHIP,
        u: kvm_irq_routing_entry__bindgen_ty_1 {
            irqchip: kvm_irq_routing_irqchip { irqchip, pin },
        },
        ..Default::default()
    }
}

impl Routes {
    fn entries(&self) -> Vec<kvm_irq_routing_entry> {
        let mut entries = Vec::new();
        for gsi in 0..24 {
            if gsi < 16 && gsi != 2 {
                entries.push(chip(
                    gsi,
                    if gsi < 8 {
                        KVM_IRQCHIP_PIC_MASTER
                    } else {
                        KVM_IRQCHIP_PIC_SLAVE
                    },
                    gsi % 8,
                ));
            }
            entries.push(chip(
                gsi,
                KVM_IRQCHIP_IOAPIC,
                match gsi {
                    0 => 2,
                    2 => 0,
                    _ => gsi,
                },
            ));
        }
        for (&gsi, msg) in &self.msi {
            entries.push(kvm_irq_routing_entry {
                gsi,
                type_: KVM_IRQ_ROUTING_MSI,
                u: kvm_irq_routing_entry__bindgen_ty_1 {
                    msi: kvm_irq_routing_msi {
                        address_lo: msg.address as u32,
                        address_hi: (msg.address >> 32) as u32,
                        data: msg.data,
                        ..Default::default()
                    },
                },
                ..Default::default()
            });
        }
        entries
    }

    fn commit(&mut self) -> Result<(), String> {
        let entries = self.entries();
        let mut table = KvmIrqRouting::new(entries.len()).map_err(|e| e.to_string())?;
        table.as_mut_slice().copy_from_slice(&entries);
        self.vm
            .set_gsi_routing(&table)
            .map_err(|e| format!("VFIO KVM IRQ routing: {e}"))
    }
}

// A guest can move a BAR through RAM while programming its two dwords.
// Disable direct access for the entire BAR, including sparse mmap areas.
fn direct_bar_base(memory: &GuestMemory, base: Option<u64>, size: u64) -> Option<u64> {
    use vm_memory::{GuestMemoryBackend, GuestMemoryRegion};
    let base = base?;
    let end = base.checked_add(size)?;
    if base < 0x80000000
        || end > 0xfec00000 && base < 1 << 32
        || memory
            .iter()
            .any(|r| base <= r.last_addr().0 && r.start_addr().0 < end)
    {
        return None;
    }
    Some(base)
}

struct Mapping {
    bar: u8,
    offset: u64,
    size: u64,
    host: usize,
    slot: u32,
    // Each ioctl changes one address space, including on partial failure.
    bases: [Option<u64>; 2],
}

impl Mapping {
    fn register(
        &mut self,
        base: Option<u64>,
        mut set_region: impl FnMut(kvm_userspace_memory_region) -> Result<(), kvm_ioctls::Error>,
    ) -> Result<(), String> {
        let mut result = Ok(());
        for (address_space, current) in self.bases.iter_mut().enumerate() {
            if *current == base {
                continue;
            }
            let slot = ((address_space as u32) << 16) | self.slot;
            if current.is_some() {
                let region = kvm_userspace_memory_region {
                    slot,
                    ..Default::default()
                };
                if let Err(error) = set_region(region) {
                    result = Err(format!("removing VFIO BAR KVM slot {slot:#x}: {error}"));
                    continue;
                }
                *current = None;
            }
            if let Some(base) = base {
                let region = kvm_userspace_memory_region {
                    slot,
                    guest_phys_addr: base + self.offset,
                    memory_size: self.size,
                    userspace_addr: self.host as u64,
                    flags: 0,
                };
                set_region(region)
                    .map_err(|error| format!("registering VFIO BAR KVM slot {slot:#x}: {error}"))?;
                *current = Some(base);
            }
        }
        result
    }
}

struct Domain {
    container: Arc<VfioContainer>,
    memory: GuestMemory,
    mapped: Mutex<bool>,
    pam: Option<Arc<Mutex<crate::q35::Pam>>>,
}

pub(crate) trait PamDmaContainer: Send + Sync {
    fn map(&self, request: &vfio_iommu_type1_dma_map) -> Result<(), String>;
    fn unmap(&self, base: u64, size: usize) -> Result<(), String>;
}

impl PamDmaContainer for VfioContainer {
    fn map(&self, request: &vfio_iommu_type1_dma_map) -> Result<(), String> {
        // VFIO_IOMMU_MAP_DMA is _IO(';', 100 + 13). The crate's map
        // helper always requests write access, so supply the flags here.
        // SAFETY: Pam retains the page-aligned ROM and shadow mmaps
        // through unmap, and the kernel copies this request on entry.
        let result = unsafe {
            libc::ioctl(
                self.as_raw_fd(),
                (u64::from(VFIO_TYPE) << 8 | u64::from(VFIO_BASE + 13)) as libc::c_ulong,
                request,
            )
        };
        if result < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }

    fn unmap(&self, base: u64, size: usize) -> Result<(), String> {
        self.vfio_dma_unmap(base, size).map_err(|e| e.to_string())
    }
}

pub(crate) struct PamDma {
    container: Arc<dyn PamDmaContainer>,
    banks: [Option<(u64, bool)>; 13],
}

impl PamDma {
    pub(crate) fn new(container: Arc<dyn PamDmaContainer>) -> Self {
        Self {
            container,
            banks: [None; 13],
        }
    }

    pub(crate) fn map_bank(
        &mut self,
        index: usize,
        host: u64,
        writable: bool,
    ) -> Result<(), String> {
        let (base, size, _, _) = crate::q35::pam_bank(index);
        let current = &mut self.banks[index];
        if *current == Some((host, writable)) {
            return Ok(());
        }
        if current.is_some() {
            self.container
                .unmap(base, size)
                .map_err(|e| format!("unmapping VFIO PAM bank {base:#x}: {e}"))?;
            *current = None;
        }
        self.container
            .map(&vfio_iommu_type1_dma_map {
                argsz: std::mem::size_of::<vfio_iommu_type1_dma_map>() as u32,
                flags: VFIO_DMA_MAP_FLAG_READ | if writable { VFIO_DMA_MAP_FLAG_WRITE } else { 0 },
                vaddr: host,
                iova: base,
                size: size as u64,
            })
            .map_err(|e| format!("mapping VFIO PAM bank {base:#x}: {e}"))?;
        *current = Some((host, writable));
        Ok(())
    }
}

impl Drop for PamDma {
    fn drop(&mut self) {
        for (index, bank) in self.banks.iter().enumerate() {
            let (base, size, _, _) = crate::q35::pam_bank(index);
            if bank.is_some()
                && let Err(error) = self.container.unmap(base, size)
            {
                log::error!("unmapping VFIO PAM bank {base:#x}: {error}");
            }
        }
    }
}

/// What the locked-memory limit allows for a guest that needs `need` bytes
/// pinned: nothing to do, a soft limit to raise, or a refusal in plain words.
/// The type1 IOMMU backend charges every pinned guest page to RLIMIT_MEMLOCK
/// and answers ENOMEM past it, which names neither the limit nor the cure.
fn memlock_plan(need: u64, soft: u64, hard: u64, privileged: bool) -> Result<Option<u64>, String> {
    if privileged || soft >= need {
        return Ok(None);
    }
    if hard >= need {
        return Ok(Some(hard));
    }
    Err(format!(
        "PCI passthrough pins all guest RAM ({} MiB), but this process may lock only {} MiB \
         (RLIMIT_MEMLOCK). Raise the locked-memory limit of the account that runs vmlab to at \
         least the guest RAM (`ulimit -l unlimited`, a `memlock` line in \
         /etc/security/limits.conf, or LimitMEMLOCK=infinity on the service), then restart \
         the vmlab daemons (`vmlab daemon stop`) and start the machine again",
        need.div_ceil(1 << 20),
        hard >> 20
    ))
}

/// Apply [`memlock_plan`] to this process before the first DMA map.
fn ensure_memlock(need: u64) -> Result<(), String> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: limit is a valid rlimit for the kernel to fill.
    if unsafe { libc::getrlimit(libc::RLIMIT_MEMLOCK, &mut limit) } != 0 {
        return Ok(());
    }
    // CAP_IPC_LOCK (bit 14) exempts the process from the limit.
    let privileged = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let line = status.lines().find_map(|l| l.strip_prefix("CapEff:"))?;
            u64::from_str_radix(line.trim(), 16).ok()
        })
        .is_some_and(|caps| caps & (1 << 14) != 0);
    if let Some(soft) = memlock_plan(need, limit.rlim_cur, limit.rlim_max, privileged)? {
        limit.rlim_cur = soft;
        // SAFETY: limit is a valid rlimit; raising the soft limit to the hard
        // limit needs no privilege.
        if unsafe { libc::setrlimit(libc::RLIMIT_MEMLOCK, &limit) } != 0 {
            return Err(format!(
                "raising RLIMIT_MEMLOCK for PCI passthrough: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

impl Domain {
    fn map(&self, pam_bytes: u64) -> Result<(), String> {
        let mut mapped = self.mapped.lock();
        if !*mapped {
            use vm_memory::{GuestMemoryBackend, GuestMemoryRegion};
            ensure_memlock(self.memory.iter().map(|region| region.len()).sum::<u64>() + pam_bytes)?;
            // SAFETY: Domain retains RAM through DMA unmap in Drop.
            unsafe { self.container.vfio_map_guest_memory(&self.memory) }
                .map_err(|e| format!("VFIO guest DMA map: {e}"))?;
            *mapped = true;
        }
        Ok(())
    }
}

impl Drop for Domain {
    fn drop(&mut self) {
        if let Some(pam) = &self.pam {
            pam.lock().detach_dma();
        }
        if *self.mapped.get_mut()
            && let Err(error) = self.container.vfio_unmap_guest_memory(&self.memory)
        {
            log::error!("unmapping VFIO guest DMA: {error}");
        }
    }
}

pub(crate) struct Host {
    /// Whether the kernel can reset this function ([`resets`]).
    resets: bool,
    // Drop the final Domain reference after Host::drop quiesces the devices,
    // while this device fd still keeps the group's IOMMU backend attached.
    domain: Arc<Domain>,
    device: VfioDevice,
    vm: Arc<VmFd>,
    slots: Arc<Mutex<BTreeSet<u32>>>,
    routes: Arc<Mutex<Routes>>,
    mappings: Vec<Mapping>,
    mapped_bars: BTreeSet<u8>,
    mode: InterruptMode,
    events: Vec<EventFd>,
    resample: EventFd,
    gsis: Vec<u32>,
    registered: Vec<bool>,
    messages: Vec<Option<MsiMessage>>,
    pirq: Option<u8>,
}

impl Host {
    fn stop_interrupts(&mut self) -> Result<(), String> {
        if self.mode != InterruptMode::Disabled {
            self.device
                .disable_irq(irq_index(self.mode))
                .map_err(|e| e.to_string())?;
        }
        for (i, &registered) in self.registered.iter().enumerate() {
            if registered {
                self.vm
                    .unregister_irqfd(&self.events[i], self.gsis[i])
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut routes = self.routes.lock();
        for gsi in &self.gsis {
            routes.msi.remove(gsi);
            routes.allocated.remove(gsi);
        }
        routes.commit()?;
        self.events.clear();
        self.registered.clear();
        self.gsis.clear();
        self.mode = InterruptMode::Disabled;
        self.messages.clear();
        Ok(())
    }
}

fn irq_index(mode: InterruptMode) -> u32 {
    match mode {
        InterruptMode::Intx => VFIO_PCI_INTX_IRQ_INDEX,
        InterruptMode::Msi => VFIO_PCI_MSI_IRQ_INDEX,
        InterruptMode::Msix => VFIO_PCI_MSIX_IRQ_INDEX,
        InterruptMode::Disabled => unreachable!("disabled mode has no VFIO IRQ index"),
    }
}

fn event_pending(
    active: InterruptMode,
    requested: InterruptMode,
    events: &[EventFd],
    vector: usize,
) -> bool {
    active == requested
        && events.get(vector).is_some_and(|event| {
            let mut fd = libc::pollfd {
                fd: event.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: fd points to one valid pollfd, and timeout zero cannot block.
            unsafe { libc::poll(&mut fd, 1, 0) > 0 && fd.revents & libc::POLLIN != 0 }
        })
}

impl Backend for Host {
    fn read(&self, region: u8, offset: u64, data: &mut [u8]) {
        if u32::from(region) != VFIO_PCI_ROM_REGION_INDEX {
            self.device.region_read(u32::from(region), data, offset);
            return;
        }
        // The kernel maps the expansion ROM for each read and checks its
        // 0xaa55 signature through the device. With memory decoding off, as
        // it is before the guest enables it, the device answers all-ones and
        // the read fails with ENOMEM. Decode memory for the length of the read.
        let mut command = [0; 2];
        self.device
            .region_read(VFIO_PCI_CONFIG_REGION_INDEX, &mut command, 4);
        let decoding = command[0] & 2 != 0;
        if !decoding {
            self.device.region_write(
                VFIO_PCI_CONFIG_REGION_INDEX,
                &[command[0] | 2, command[1]],
                4,
            );
        }
        self.device.region_read(u32::from(region), data, offset);
        if !decoding {
            self.device
                .region_write(VFIO_PCI_CONFIG_REGION_INDEX, &command, 4);
        }
    }
    fn write(&self, region: u8, offset: u64, data: &[u8]) {
        self.device.region_write(u32::from(region), data, offset);
    }

    fn reset(&mut self) -> Result<(), String> {
        self.stop_interrupts()?;
        if !self.resets {
            return Ok(());
        }
        // VFIO_DEVICE_RESET is _IO(';', 100 + 11), without a pointer argument.
        // SAFETY: the owned fd is a VFIO device, exclusively assigned by its
        // explicit machine-description address. The kernel checks reset scope.
        let result = unsafe {
            libc::ioctl(
                self.device.as_raw_fd(),
                (u64::from(VFIO_TYPE) << 8 | u64::from(VFIO_BASE + 11)) as libc::c_ulong,
            )
        };
        if result < 0 {
            Err(format!(
                "VFIO device reset failed: {}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }

    fn map(&mut self, bar: u8, base: Option<u64>, traps: &[(u64, u64)]) -> Result<(), String> {
        let size = self.device.get_region_size(u32::from(bar));
        let base = direct_bar_base(&self.domain.memory, base, size);
        if !self.mapped_bars.contains(&bar) {
            let flags = self.device.get_region_flags(u32::from(bar));
            if flags & VFIO_REGION_INFO_FLAG_MMAP != 0 {
                let mut areas = vec![(0, size & !4095)];
                for cap in self.device.get_region_caps(u32::from(bar)) {
                    if let VfioRegionInfoCap::SparseMmap(sparse) = cap {
                        areas = sparse.areas.iter().map(|a| (a.offset, a.size)).collect();
                    }
                }
                for (offset, length) in mapping_plan(size, &areas, traps, 4096)? {
                    let slot = {
                        let mut slots = self.slots.lock();
                        let slot = (64..128)
                            .find(|s| !slots.contains(s))
                            .ok_or("VFIO KVM memory slots exhausted")?;
                        slots.insert(slot);
                        slot
                    };
                    let file_offset = self.device.get_region_offset(u32::from(bar)) + offset;
                    // SAFETY: VFIO advertises this page-aligned mmap area. The fd
                    // and mapping remain owned by Host through KVM unregistration.
                    let host = unsafe {
                        libc::mmap(
                            std::ptr::null_mut(),
                            length as usize,
                            libc::PROT_READ | libc::PROT_WRITE,
                            libc::MAP_SHARED,
                            self.device.as_raw_fd(),
                            file_offset as libc::off_t,
                        )
                    };
                    if host == libc::MAP_FAILED {
                        self.slots.lock().remove(&slot);
                        return Err(format!(
                            "VFIO BAR mmap: {}",
                            std::io::Error::last_os_error()
                        ));
                    }
                    self.mappings.push(Mapping {
                        bar,
                        offset,
                        size: length,
                        host: host as usize,
                        slot,
                        bases: [None; 2],
                    });
                }
            }
            self.mapped_bars.insert(bar);
        }
        for mapping in &mut self.mappings {
            if mapping.bar != bar || mapping.bases == [base; 2] {
                continue;
            }
            // SAFETY: the BAR mmap is live until all slots are removed.
            mapping.register(base, |region| unsafe {
                self.vm.set_user_memory_region(region)
            })?;
        }
        Ok(())
    }

    fn pending(&self, mode: InterruptMode, vector: usize) -> bool {
        event_pending(self.mode, mode, &self.events, vector)
    }

    fn interrupts(
        &mut self,
        mode: InterruptMode,
        messages: &[Option<MsiMessage>],
    ) -> Result<(), String> {
        if self.mode == mode && self.messages == messages {
            return Ok(());
        }
        if self.mode != mode {
            self.stop_interrupts()?;
            if mode == InterruptMode::Disabled {
                return Ok(());
            }
            let count = if mode == InterruptMode::Intx {
                1
            } else {
                messages.len()
            };
            self.events = (0..count)
                .map(|_| EventFd::new(libc::EFD_CLOEXEC | libc::EFD_NONBLOCK))
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?;
            self.registered = vec![false; count];
            {
                let mut routes = self.routes.lock();
                for _ in 0..count {
                    let gsi = if mode == InterruptMode::Intx {
                        16 + u32::from(self.pirq.ok_or("missing VFIO INTx pin")?)
                    } else {
                        let gsi = (32..4096)
                            .find(|gsi| !routes.allocated.contains(gsi))
                            .ok_or("VFIO KVM interrupt routes exhausted")?;
                        routes.allocated.insert(gsi);
                        gsi
                    };
                    self.gsis.push(gsi);
                }
            }
            self.mode = mode;
            self.device
                .enable_irq(irq_index(mode), self.events.iter().collect())
                .map_err(|e| e.to_string())?;
            if mode == InterruptMode::Intx {
                self.device
                    .set_irq_resample_fd(VFIO_PCI_INTX_IRQ_INDEX, vec![&self.resample])
                    .map_err(|e| e.to_string())?;
            }
        }
        if mode == InterruptMode::Disabled {
            return Ok(());
        }
        let mut routes = self.routes.lock();
        for (i, &gsi) in self.gsis.iter().enumerate() {
            if self.registered[i] {
                self.vm
                    .unregister_irqfd(&self.events[i], gsi)
                    .map_err(|e| e.to_string())?;
                self.registered[i] = false;
            }
            routes.msi.remove(&gsi);
            if mode != InterruptMode::Intx
                && let Some(Some(message)) = messages.get(i)
            {
                routes.msi.insert(gsi, *message);
            }
        }
        routes.commit()?;
        for (i, &gsi) in self.gsis.iter().enumerate() {
            if mode == InterruptMode::Intx {
                self.vm
                    .register_irqfd_with_resample(&self.events[i], &self.resample, gsi)
                    .map_err(|e| e.to_string())?;
            } else if messages.get(i).is_some_and(Option::is_some) {
                self.vm
                    .register_irqfd(&self.events[i], gsi)
                    .map_err(|e| e.to_string())?;
            } else {
                continue;
            }
            self.registered[i] = true;
        }
        if mode == InterruptMode::Intx {
            self.device
                .unmask_irq(VFIO_PCI_INTX_IRQ_INDEX)
                .map_err(|e| e.to_string())?;
        }
        self.messages = messages.to_vec();
        Ok(())
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.device
            .region_write(VFIO_PCI_CONFIG_REGION_INDEX, &[0, 0], 4);
        let _ = self.stop_interrupts();
        self.device.reset();
        for mapping in &mut self.mappings {
            // SAFETY: this only removes slots still backed by the live BAR mmap.
            if let Err(error) = mapping.register(None, |region| unsafe {
                self.vm.set_user_memory_region(region)
            }) {
                log::error!("{error}");
                continue;
            }
            // SAFETY: no KVM mapping remains and no Rust reference aliases the mmap.
            if unsafe { libc::munmap(mapping.host as *mut libc::c_void, mapping.size as usize) }
                != 0
            {
                log::error!("unmapping VFIO BAR: {}", std::io::Error::last_os_error());
            }
            self.slots.lock().remove(&mapping.slot);
        }
        // VfioDevice can close its fd and detach the group after the BAR
        // mmaps have released their references to the device file.
    }
}

/// Whether the kernel can reset this function by itself
/// (`VFIO_DEVICE_FLAGS_RESET`). The audio function of a graphics card often
/// cannot: it has no function-level reset and shares its bus with the GPU,
/// and `VFIO_DEVICE_RESET` then fails with EINVAL. Such a function is
/// assigned without a reset, as QEMU assigns it.
fn resets(device: &VfioDevice) -> bool {
    let mut info = vfio_device_info {
        argsz: std::mem::size_of::<vfio_device_info>() as u32,
        ..Default::default()
    };
    // VFIO_DEVICE_GET_INFO is _IO(';', 100 + 7); the kernel fills `info` up
    // to its `argsz`.
    // SAFETY: the fd is an open VFIO device and `info` is a valid, correctly
    // sized vfio_device_info for the length of the call.
    let result = unsafe {
        libc::ioctl(
            device.as_raw_fd(),
            (u64::from(VFIO_TYPE) << 8 | u64::from(VFIO_BASE + 7)) as libc::c_ulong,
            &mut info,
        )
    };
    reset_supported(result, info.flags)
}

/// [`resets`] over the ioctl's answer. A failed query keeps the reset, so
/// the failure that matters is the reset's own and names itself.
fn reset_supported(result: libc::c_int, flags: u32) -> bool {
    result < 0 || flags & VFIO_DEVICE_FLAGS_RESET != 0
}

/// Length of the 64-bit PCI window PCI0._CRS must declare for these assigned
/// BARs. Firmware packs 64-bit BARs largest first from the window base, so
/// the assigned ones can push every other device's past the default 32 GiB:
/// a 32 GiB BAR alone fills it. A guest OS that finds a BAR outside the
/// window treats the firmware's placement as a conflict.
pub(crate) fn pci64_window(bars: impl Iterator<Item = BarInfo>) -> u64 {
    let assigned: u64 = bars
        .filter(|bar| matches!(bar.kind, BarKind::Mmio64 { .. }))
        .map(|bar| bar.size)
        .sum();
    vmlab_hv_firmware::acpi::PCI64_SIZE + assigned.div_ceil(1 << 30) * (1 << 30)
}

pub(crate) fn build(
    desc: &MachineDescription,
    kvm: &crate::kvm::KvmVm,
    memory: &GuestMemory,
    pam: Option<Arc<Mutex<crate::q35::Pam>>>,
) -> Result<Vec<Arc<Mutex<AssignedDevice>>>, String> {
    if desc.vfio.is_empty() {
        return Ok(Vec::new());
    }
    let paths = desc
        .vfio
        .iter()
        .map(|d| preflight(Path::new("/sys/bus/pci/devices"), &d.host))
        .collect::<Result<Vec<_>, _>>()?;
    let fd = kvm
        .vm
        .create_device(&mut kvm_create_device {
            type_: kvm_device_type_KVM_DEV_TYPE_VFIO,
            ..Default::default()
        })
        .map_err(|e| e.to_string())?;
    let handle = Arc::new(VfioDeviceFd::new_from_kvm(fd));
    let routes = Arc::new(Mutex::new(Routes {
        vm: kvm.vm.clone(),
        msi: BTreeMap::new(),
        allocated: BTreeSet::new(),
    }));
    let slots = Arc::new(Mutex::new(BTreeSet::new()));
    let domain = Arc::new(Domain {
        container: Arc::new(VfioContainer::new(Some(handle)).map_err(|e| e.to_string())?),
        memory: memory.clone(),
        mapped: Mutex::new(false),
        pam,
    });
    let mut devices = Vec::new();
    for (description, path) in desc.vfio.iter().zip(paths) {
        let device = VfioDevice::new(&path, domain.container.clone(), false).map_err(|e| {
            format!(
                "VFIO {}: {e}; check IOMMU group viability and permissions",
                description.host
            )
        })?;
        let mut config = vec![0; device.get_region_size(VFIO_PCI_CONFIG_REGION_INDEX) as usize];
        device.region_read(VFIO_PCI_CONFIG_REGION_INDEX, &mut config, 0);
        if config.len() < 64 {
            return Err("VFIO config region is too small".into());
        }
        let mut bars = Vec::new();
        let mut index = 0;
        while index < 6 {
            let value =
                u32::from_le_bytes(config[16 + index * 4..20 + index * 4].try_into().unwrap());
            let size = device.get_region_size(index as u32);
            if size != 0 {
                let kind = if value & 1 != 0 {
                    BarKind::Io
                } else if value & 6 == 4 {
                    BarKind::Mmio64 {
                        prefetchable: value & 8 != 0,
                    }
                } else {
                    BarKind::Mmio32
                };
                bars.push(BarInfo {
                    index: index as u8,
                    size,
                    kind,
                });
            }
            index += if value & 1 == 0 && value & 6 == 4 {
                2
            } else {
                1
            };
        }
        let rom = device.get_region_size(VFIO_PCI_ROM_REGION_INDEX);
        if rom != 0 {
            bars.push(BarInfo {
                index: 6,
                size: rom,
                kind: BarKind::Mmio32,
            });
        }
        let pin = config[0x3d];
        let resets = resets(&device);
        if !resets {
            log::info!(
                "VFIO {}: the kernel has no reset for this function, so it keeps its state \
                 across a guest reset",
                description.host
            );
        }
        let host = Host {
            resets,
            device,
            domain: domain.clone(),
            vm: kvm.vm.clone(),
            slots: slots.clone(),
            routes: routes.clone(),
            mappings: Vec::new(),
            mapped_bars: BTreeSet::new(),
            mode: InterruptMode::Disabled,
            events: Vec::new(),
            resample: EventFd::new(libc::EFD_CLOEXEC | libc::EFD_NONBLOCK)
                .map_err(|e| e.to_string())?,
            gsis: Vec::new(),
            registered: Vec::new(),
            messages: Vec::new(),
            pirq: crate::q35::pirq(description.pci.device, pin),
        };
        devices.push(Arc::new(Mutex::new(VfioPci::new(host, bars, config)?)));
    }
    // Every assigned function is reset with bus mastering disabled before
    // publishing any guest RAM in their shared IOMMU domain.
    domain.map(if domain.pam.is_some() {
        crate::q35::ALIAS_SIZE as u64
    } else {
        0
    })?;
    if let Some(pam) = &domain.pam {
        pam.lock()
            .attach_dma(PamDma::new(domain.container.clone()))
            .map_err(|e| e.to_string())?;
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_over_high_ram_removes_both_slots_until_relocated() {
        let high = 1 << 32;
        let memory = GuestMemory::from_ranges(&[(vm_memory::GuestAddress(high), 8192)]).unwrap();
        let place = |base| direct_bar_base(&memory, Some(base), 8192);
        let mut mapping = Mapping {
            bar: 0,
            offset: 4096,
            size: 4096,
            host: 0,
            slot: 64,
            bases: [Some(high + 16384); 2],
        };
        let mut changes = Vec::new();
        for base in [high, high + 8192] {
            mapping
                .register(place(base), |region| {
                    changes.push((region.slot, region.guest_phys_addr, region.memory_size));
                    Ok(())
                })
                .unwrap();
        }
        let smm = (1 << 16) | 64;
        assert_eq!(
            changes,
            [
                (64, 0, 0),
                (smm, 0, 0),
                (64, high + 12288, 4096),
                (smm, high + 12288, 4096),
            ]
        );
        assert_eq!(place(0x8000_0000), Some(0x8000_0000));
        assert_eq!(place(0xfec0_0000), None);
        assert_eq!(place(u64::MAX - 8191), None);
    }

    #[test]
    fn bar_cleanup_retries_only_the_slot_that_remains_registered() {
        let mut mapping = Mapping {
            bar: 0,
            offset: 0,
            size: 4096,
            host: 0,
            slot: 64,
            bases: [Some(1 << 32); 2],
        };
        let smm_slot = (1 << 16) | 64;
        let mut removed = Vec::new();
        let result = mapping.register(None, |region| {
            assert_eq!(region.memory_size, 0);
            if region.slot == smm_slot {
                return Err(kvm_ioctls::Error::new(libc::ENOMEM));
            }
            removed.push(region.slot);
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(mapping.bases, [None, Some(1 << 32)]);
        mapping
            .register(None, |region| {
                assert_eq!(region.memory_size, 0);
                removed.push(region.slot);
                Ok(())
            })
            .unwrap();
        assert_eq!(removed, [64, smm_slot]);
        assert_eq!(mapping.bases, [None; 2]);
    }

    #[test]
    fn intx_or_msi_events_never_set_msix_pending_bits() {
        let events = [EventFd::new(libc::EFD_CLOEXEC | libc::EFD_NONBLOCK).unwrap()];
        events[0].write(1).unwrap();
        assert!(!event_pending(
            InterruptMode::Intx,
            InterruptMode::Msix,
            &events,
            0
        ));
        assert!(!event_pending(
            InterruptMode::Msi,
            InterruptMode::Msix,
            &events,
            0
        ));
        assert!(event_pending(
            InterruptMode::Msix,
            InterruptMode::Msix,
            &events,
            0
        ));
        assert!(!event_pending(
            InterruptMode::Msix,
            InterruptMode::Msix,
            &events,
            1
        ));
        assert_eq!(events[0].read().unwrap(), 1);
        assert!(!event_pending(
            InterruptMode::Msix,
            InterruptMode::Msix,
            &events,
            0
        ));
    }

    #[test]
    fn firmware_bar_sizing_and_relocation_reach_the_vfio_mapping_backend() {
        use crate::pci::PciRoot;
        use vmlab_hv_devices::PciDevice;
        type Maps = Arc<Mutex<Vec<Option<u64>>>>;
        struct Mock(Maps);
        impl Backend for Mock {
            fn read(&self, _: u8, _: u64, bytes: &mut [u8]) {
                bytes.fill(0);
            }
            fn write(&self, _: u8, _: u64, _: &[u8]) {}
            fn map(&mut self, _: u8, base: Option<u64>, _: &[(u64, u64)]) -> Result<(), String> {
                self.0.lock().push(base);
                Ok(())
            }
            fn interrupts(
                &mut self,
                _: InterruptMode,
                _: &[Option<MsiMessage>],
            ) -> Result<(), String> {
                Ok(())
            }
            fn pending(&self, _: InterruptMode, _: usize) -> bool {
                false
            }
            fn reset(&mut self) -> Result<(), String> {
                Ok(())
            }
        }
        let maps = Arc::new(Mutex::new(Vec::new()));
        let mut config = vec![0; 256];
        config[..4].copy_from_slice(&0x1234_8086u32.to_le_bytes());
        config[0x10] = 4;
        let device = Arc::new(Mutex::new(
            VfioPci::new(
                Mock(maps.clone()),
                vec![BarInfo {
                    index: 0,
                    size: 0x8000,
                    kind: BarKind::Mmio64 {
                        prefetchable: false,
                    },
                }],
                config,
            )
            .unwrap(),
        ));
        let mut root = PciRoot::q35(1 << 32);
        root.add_device_at(6, 0, device.clone()).unwrap();
        root.config_write(0, 6, 0, 0x10, &u32::MAX.to_le_bytes());
        assert_eq!(root.config_read(0, 6, 0, 4), 0xffff8004);
        assert_eq!(*maps.lock().last().unwrap(), None);
        root.config_write(0, 6, 0, 0x10, &0u32.to_le_bytes());
        root.config_write(0, 6, 0, 0x14, &1u32.to_le_bytes());
        assert_eq!(device.lock().config_read(4), 4);
        assert_eq!(*maps.lock().last().unwrap(), None);
        root.config_write(0, 6, 0, 4, &2u16.to_le_bytes());
        assert_eq!(*maps.lock().last().unwrap(), Some(1 << 32));
        root.config_write(0, 6, 0, 0x14, &2u32.to_le_bytes());
        assert_eq!(*maps.lock().last().unwrap(), Some(2 << 32));
        root.config_write(0, 6, 0, 4, &0u16.to_le_bytes());
        assert_eq!(*maps.lock().last().unwrap(), None);
    }

    #[test]
    fn a_short_locked_memory_limit_is_raised_or_refused_in_plain_words() {
        let gib = 1u64 << 30;
        assert_eq!(memlock_plan(16 * gib, u64::MAX, u64::MAX, false), Ok(None));
        assert_eq!(memlock_plan(16 * gib, 16 * gib, 16 * gib, false), Ok(None));
        assert_eq!(memlock_plan(16 * gib, 8 << 20, 8 << 20, true), Ok(None));
        assert_eq!(
            memlock_plan(16 * gib, 8 << 20, u64::MAX, false),
            Ok(Some(u64::MAX))
        );
        let error = memlock_plan(16 * gib, 8 << 20, 8 << 20, false).unwrap_err();
        assert!(error.contains("16384 MiB"), "{error}");
        assert!(error.contains("only 8 MiB"), "{error}");
        assert!(error.contains("RLIMIT_MEMLOCK"), "{error}");
        assert!(error.contains("ulimit -l unlimited"), "{error}");
    }

    #[test]
    fn a_function_the_kernel_cannot_reset_is_assigned_without_one() {
        assert!(reset_supported(
            0,
            VFIO_DEVICE_FLAGS_RESET | VFIO_DEVICE_FLAGS_PCI
        ));
        assert!(!reset_supported(0, VFIO_DEVICE_FLAGS_PCI));
        assert!(reset_supported(-1, 0));
    }

    #[test]
    fn the_64_bit_pci_window_grows_by_the_assigned_64_bit_bars() {
        let bar = |index, size, kind| BarInfo { index, size, kind };
        let wide = BarKind::Mmio64 { prefetchable: true };
        assert_eq!(pci64_window(std::iter::empty()), 32 << 30);
        // An RTX 5090: 64 MiB of registers, 32 GiB and 32 MiB prefetchable,
        // an I/O BAR and the ROM.
        let gpu = [
            bar(0, 64 << 20, BarKind::Mmio32),
            bar(1, 32 << 30, wide),
            bar(3, 32 << 20, wide),
            bar(5, 0x80, BarKind::Io),
            bar(6, 512 << 10, BarKind::Mmio32),
        ];
        assert_eq!(pci64_window(gpu.into_iter()), 65 << 30);
    }

    #[test]
    fn addresses_are_canonical_and_cannot_escape_sysfs() {
        assert!(validate_address("0000:65:00.0").is_ok());
        for address in [
            "65:00.0",
            "0000:65:20.0",
            "0000:65:00.8",
            "0000:AA:00.0",
            "../../../tmp",
            "0000:65:00.a",
        ] {
            assert!(validate_address(address).is_err(), "{address}");
        }
    }

    #[test]
    fn preflight_refuses_missing_driver_and_never_changes_bindings() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("0000:65:00.0");
        std::fs::create_dir(&device).unwrap();
        assert!(
            preflight(dir.path(), "0000:65:00.0")
                .unwrap_err()
                .contains("not bound to vfio-pci")
        );
        std::os::unix::fs::symlink("/sys/bus/pci/drivers/nvidia", device.join("driver")).unwrap();
        assert!(
            preflight(dir.path(), "0000:65:00.0")
                .unwrap_err()
                .contains("never changes driver bindings")
        );
        assert_eq!(
            std::fs::read_link(device.join("driver")).unwrap(),
            Path::new("/sys/bus/pci/drivers/nvidia")
        );
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn routing_preserves_the_q35_timer_and_all_isa_routes() {
        if !Path::new("/dev/kvm").exists() {
            eprintln!("SKIP VFIO IRQ routes: /dev/kvm absent");
            return;
        }
        let kvm = crate::kvm::KvmVm::new().unwrap();
        let mut routes = Routes {
            vm: kvm.vm.clone(),
            msi: BTreeMap::from([(
                32,
                MsiMessage {
                    address: 0xfee0_0000,
                    data: 0x40,
                },
            )]),
            allocated: BTreeSet::from([32]),
        };
        let entries = routes.entries();
        assert_eq!(entries.len(), 40);
        assert!(
            entries
                .iter()
                .any(|e| e.gsi == 32 && e.type_ == KVM_IRQ_ROUTING_MSI)
        );
        let mut pins = BTreeSet::new();
        for entry in &entries {
            if entry.type_ == KVM_IRQ_ROUTING_IRQCHIP {
                // SAFETY: type_ selects the irqchip union member.
                let target = unsafe { entry.u.irqchip };
                assert!(pins.insert((target.irqchip, target.pin)));
                if entry.gsi == 0 && target.irqchip == KVM_IRQCHIP_IOAPIC {
                    assert_eq!(target.pin, 2);
                }
            }
        }
        routes.commit().unwrap();
        let event = EventFd::new(libc::EFD_CLOEXEC).unwrap();
        kvm.vm.register_irqfd(&event, 32).unwrap();
        event.write(1).unwrap();
        kvm.vm.unregister_irqfd(&event, 32).unwrap();
    }
}
