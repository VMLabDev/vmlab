//! Building a [`Vm`] from a [`MachineDescription`] and a [`DeviceFactory`].

use parking_lot::Mutex;
use std::path::Path;
use std::sync::Arc;

use vmlab_hv_devices::{IrqLine, MsiSink};
use vmlab_hv_proto::machine::{
    Accel, Arch, Boot, DiskBus, DisplayDevice, FirmwareKind, Machine, MachineDescription, NicModel,
    PciAddress,
};

use crate::acpi::{self, AcpiConfig};
use crate::bus::{IoBus, MmioBus};
use crate::e820;
use crate::error::VmmError;
use crate::factory::DeviceFactory;
use crate::kvm::{KvmIrqLine, KvmMsiSink, KvmVm};
use crate::layout::{MMCONFIG_BASE, MMCONFIG_SIZE, MemLayout};
use crate::loader;
use crate::memory::{GuestRam, register_memslots};
use crate::pci::{PciConfigIo, PciEcam, PciRoot};
use crate::pm::{PM_BLOCK_LEN, PM1A_EVT_BASE, PmDevice, SCI_GSI, SleepSignal};
use crate::serial_log::SerialLog;
use crate::snapshot::{DeviceNode, DiskNode, SnapshotRegistry};
use crate::vm::{Vm, VmShared};

/// Static checks that do not need KVM; each error names what is wrong.
pub fn validate(desc: &MachineDescription) -> Result<(), VmmError> {
    // The DCP is a part of the Apple M1 machine alone (phase macos-m1,
    // card YC2).
    if !desc.dcp_callbacks.is_empty() && !matches!(desc.machine, Machine::Apple(_)) {
        return Err(VmmError::InvalidMachine(
            "`dcp_callbacks` is a setting of the apple machine".into(),
        ));
    }
    if !desc.apple_dcp_endpoints.is_empty() && !matches!(desc.machine, Machine::Apple(_)) {
        return Err(VmmError::InvalidMachine(
            "apple_dcp_endpoints names endpoints of the display coprocessor of an apple machine \
             only"
                .into(),
        ));
    }
    // The CLPC's PMP device name (card #2915) is for macOS on the Apple
    // M1 machine; the error says only that it is set, never the value.
    if desc.apple_pmp_clpc_name.is_some()
        && !(matches!(desc.machine, Machine::Apple(_))
            && matches!(desc.boot, Boot::AppleKernelCollection { .. }))
    {
        return Err(VmmError::InvalidMachine(
            "apple_pmp_clpc_name is set, and it is a setting of macOS on an apple machine only"
                .into(),
        ));
    }
    // So is the value that the display driver of 27.3.1 asks for (card #3267).
    if desc.apple_dcp_interface.is_some()
        && !(matches!(desc.machine, Machine::Apple(_))
            && matches!(desc.boot, Boot::AppleKernelCollection { .. }))
    {
        return Err(VmmError::InvalidMachine(
            "apple_dcp_interface is set, and it is a setting of macOS on an apple machine only"
                .into(),
        ));
    }
    if desc.apple_sep_state.is_some()
        && !(matches!(desc.machine, Machine::Apple(_))
            && matches!(desc.boot, Boot::AppleKernelCollection { .. }))
    {
        return Err(VmmError::InvalidMachine(
            "apple_sep_state is set, and it is a setting of macOS on an apple machine only".into(),
        ));
    }
    if desc.apple_sep_session.is_some() && desc.apple_sep_state.is_none() {
        return Err(VmmError::InvalidMachine(
            "apple_sep_session is set, and it needs apple_sep_state".into(),
        ));
    }
    if desc.apple_typec_host.is_some() && !matches!(desc.machine, Machine::Apple(_)) {
        return Err(VmmError::InvalidMachine(
            "apple_typec_host names a type C port of an apple machine only".into(),
        ));
    }
    if matches!(desc.machine, Machine::Raspi(_)) {
        return crate::raspi::validate(desc);
    }
    if matches!(desc.machine, Machine::Apple(_)) {
        return crate::apple::validate(desc);
    }
    if desc.arch == Arch::Riscv64 {
        return crate::riscv_virt::validate(desc);
    }
    // The aarch64 machine has its own checks: nothing of an x86 chipset
    // applies to it.
    if desc.arch == Arch::Aarch64 || desc.machine == Machine::Virt {
        return crate::virt::validate(desc);
    }
    if matches!(desc.boot, Boot::BoardFirmware {}) {
        return Err(VmmError::InvalidMachine(
            "board_firmware is the boot of a raspi machine only".into(),
        ));
    }
    if matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        return Err(VmmError::InvalidMachine(
            "apple_kernel_collection is the boot of an apple machine only".into(),
        ));
    }
    // A device tree is a part of a Raspberry Pi's direct boot alone.
    if matches!(desc.boot, Boot::Kernel { dtb: Some(_), .. }) {
        return Err(VmmError::InvalidMachine(
            "a kernel boot takes a dtb on a raspi machine only".into(),
        ));
    }
    if desc.gic.is_some() {
        return Err(VmmError::InvalidMachine(
            "`gic` is a setting of the aarch64 virt machine".into(),
        ));
    }
    validate_fw_cfg(desc)?;
    if let Some(display) = &desc.virtual_display
        && (desc.machine != Machine::Q35
            || !vmlab_hv_proto::machine::VirtualDisplay::valid_memory_bytes(display.memory_bytes)
            || desc.display.as_ref().is_some_and(|d| d.gpu.is_some()))
    {
        return Err(VmmError::InvalidMachine("virtual_display requires q35, power-of-two memory sufficient for three 3840x2160 frames, and no virgl/Venus acceleration".into()));
    }
    if let Some(windows) = &desc.window_display
        && (desc.machine != Machine::Q35
            || desc.display.is_none()
            || !vmlab_hv_proto::machine::WindowDisplay::valid_memory_bytes(
                windows.memory_bytes,
                windows.slots,
            ))
    {
        return Err(VmmError::InvalidMachine("window_display requires q35, a display, 1 to 32 slots, and power-of-two memory that holds the slot table and two 3840x2160 buffers".into()));
    }
    let mut hosts = std::collections::BTreeSet::new();
    for device in &desc.vfio {
        crate::vfio::validate_address(&device.host).map_err(VmmError::InvalidMachine)?;
        if !hosts.insert(&device.host) {
            return Err(VmmError::InvalidMachine(
                "duplicate VFIO host address".into(),
            ));
        }
    }
    if desc.arch != Arch::X86_64 {
        return Err(VmmError::InvalidMachine(format!(
            "arch {:?} is not supported: vmlab-hv builds x86_64 and aarch64 machines",
            desc.arch
        )));
    }
    if desc.accel != Accel::Kvm {
        return Err(VmmError::InvalidMachine(format!(
            "accel {:?} is not supported: an x86_64 machine runs on KVM only",
            desc.accel
        )));
    }
    if desc.vcpus == 0 || desc.vcpus > 255 {
        return Err(VmmError::InvalidMachine(
            "vcpus must be in 1..=255 (xAPIC topology)".into(),
        ));
    }
    if let Some(display) = &desc.display {
        if display.device == vmlab_hv_proto::machine::DisplayDevice::VirtioGpu {
            return Err(VmmError::InvalidMachine(
                "virtio-gpu without VGA is the display of the aarch64 virt machine; \
                 an x86 machine takes virtio-vga"
                    .into(),
            ));
        }
        if display.device == vmlab_hv_proto::machine::DisplayDevice::Bcm2835Fb {
            return Err(VmmError::InvalidMachine(
                "bcm2835-fb is the display of the raspi machines".into(),
            ));
        }
        if display.device == vmlab_hv_proto::machine::DisplayDevice::AppleBootFb {
            return Err(VmmError::InvalidMachine(
                "apple-boot-fb is the display of the apple machine".into(),
            ));
        }
        if display.gpu == Some(vmlab_hv_proto::machine::GpuMode::Agx) {
            return Err(VmmError::InvalidMachine(
                "gpu agx is the GPU of the apple machine".into(),
            ));
        }
        if display.render_device.is_some() {
            return Err(VmmError::InvalidMachine(
                "render_device is the host device of the apple machine's agx GPU".into(),
            ));
        }
        vmlab_hv_proto::machine::validate_gpu_vram_bytes(display.vram_bytes)
            .map_err(VmmError::InvalidMachine)?;
        if display.gpu.is_none()
            && display.vram_bytes != vmlab_hv_proto::machine::default_gpu_vram_bytes()
        {
            return Err(VmmError::InvalidMachine(
                "vram_bytes requires GPU acceleration".into(),
            ));
        }
        if display.device != vmlab_hv_proto::machine::DisplayDevice::VirtioVga
            && (display.gpu.is_some() || display.render_node.is_some())
        {
            return Err(VmmError::InvalidMachine(
                "GPU acceleration requires virtio-vga".into(),
            ));
        }
        if display.gpu.is_some() != display.render_node.is_some() {
            return Err(VmmError::InvalidMachine(
                "gpu and render_node must be specified together".into(),
            ));
        }
    }
    MemLayout::new(desc.memory_mib).map_err(VmmError::InvalidMachine)?;
    crate::clock::rtc_base(desc.rtc_base.as_deref())?;
    validate_legacy_features(desc)?;
    for disk in &desc.disks {
        if (disk.path.is_none()
            && !(matches!(disk.bus, DiskBus::Ahci | DiskBus::Ide) && disk.cdrom))
            || disk
                .path
                .as_ref()
                .is_some_and(|path| path.as_os_str().is_empty())
            || (disk.cdrom && disk.vmstate)
        {
            return Err(VmmError::InvalidMachine(format!(
                "disk `{}` requires an image path; only a non-vmstate CD-ROM may be empty",
                disk.id
            )));
        }
    }
    if desc.machine == Machine::Microvm
        && (!desc.vfio.is_empty()
            || desc.display.is_some()
            || desc.tablet.is_some()
            || desc.tpm.is_some()
            || desc.ahci_pci.is_some()
            || desc.console_pci.is_some()
            || desc.disks.iter().any(|disk| {
                disk.bus != DiskBus::Virtio
                    || disk.cdrom
                    || disk.port.is_some()
                    || disk.pci.is_some()
            })
            || desc.nics.iter().any(|nic| nic.pci.is_some())
            || desc.shares.iter().any(|share| share.pci.is_some())
            || desc.audio.is_some()
            || desc.balloon.is_some_and(|balloon| balloon.pci.is_some()))
    {
        return Err(VmmError::InvalidMachine(
            "q35 devices and explicit PCI addresses require machine=q35".into(),
        ));
    }
    if let Some(balloon) = desc.balloon {
        // VFIO maps all of guest RAM into the IOMMU and pins it: a page
        // the balloon hands back stays pinned, and one the guest touches
        // again is a new page the device would not reach (`vfio.rs`).
        if !desc.vfio.is_empty() {
            return Err(VmmError::InvalidMachine(
                "`balloon` cannot run with VFIO passthrough: VFIO pins all of guest RAM".into(),
            ));
        }
        if balloon
            .target_mib
            .is_some_and(|target| target > desc.memory_mib)
        {
            return Err(VmmError::InvalidMachine(format!(
                "`balloon` target_mib is more than memory_mib {}",
                desc.memory_mib
            )));
        }
    }
    let image = match (&desc.machine, &desc.boot) {
        (Machine::Microvm, Boot::Kernel { kernel, .. }) => kernel,
        (
            Machine::Q35 | Machine::Pc,
            Boot::Firmware {
                firmware,
                code,
                vars,
                secure_boot,
                ..
            },
        ) => {
            if *firmware == FirmwareKind::Seabios && (vars.is_some() || *secure_boot) {
                return Err(VmmError::InvalidMachine(
                    "SeaBIOS does not support vars or secure_boot".into(),
                ));
            }
            if *firmware == FirmwareKind::Ovmf && vars.is_none() {
                return Err(VmmError::InvalidMachine(
                    "OVMF requires a writable vars path".into(),
                ));
            }
            if let Some(vars) = vars
                && !vars.is_file()
            {
                return Err(VmmError::InvalidMachine(format!(
                    "firmware vars {} does not exist",
                    vars.display()
                )));
            }
            validate_q35_devices(desc)?;
            code
        }
        _ => {
            return Err(VmmError::InvalidMachine(
                "microvm requires kernel boot; q35 and pc require firmware boot".into(),
            ));
        }
    };
    if !image.is_file() {
        return Err(VmmError::InvalidMachine(format!(
            "boot image {} does not exist",
            image.display()
        )));
    }
    Ok(())
}

fn validate_fw_cfg(desc: &MachineDescription) -> Result<(), VmmError> {
    use vmlab_hv_proto::machine::FwCfgSource;
    if !desc.fw_cfg.is_empty() && !matches!(desc.boot, Boot::Firmware { .. }) {
        return Err(VmmError::InvalidMachine(
            "fw_cfg requires firmware boot".into(),
        ));
    }
    let mut names = std::collections::BTreeSet::new();
    for file in &desc.fw_cfg {
        vmlab_hv_firmware::fw_cfg::validate_extra_file_name(&file.name)
            .map_err(VmmError::InvalidMachine)?;
        if !names.insert(&file.name) {
            return Err(VmmError::InvalidMachine(format!(
                "duplicate fw_cfg file {}",
                file.name
            )));
        }
        let size = match &file.source {
            FwCfgSource::Inline { bytes } => bytes.len() as u64,
            FwCfgSource::File { path } => {
                let metadata = std::fs::metadata(path).map_err(|error| {
                    VmmError::InvalidMachine(format!(
                        "fw_cfg file {} ({}): {error}",
                        file.name,
                        path.display()
                    ))
                })?;
                if !metadata.is_file() {
                    return Err(VmmError::InvalidMachine(format!(
                        "fw_cfg file {} requires a regular host file",
                        file.name
                    )));
                }
                metadata.len()
            }
        };
        if size > u32::MAX as u64 {
            return Err(VmmError::InvalidMachine(format!(
                "fw_cfg file {} exceeds u32 length",
                file.name
            )));
        }
    }
    Ok(())
}

pub(crate) fn add_fw_cfg_files(
    device: &mut vmlab_hv_firmware::FwCfg,
    desc: &MachineDescription,
) -> Result<(), VmmError> {
    use std::io::Read;
    use vmlab_hv_proto::machine::FwCfgSource;
    for file in &desc.fw_cfg {
        let data = match &file.source {
            FwCfgSource::Inline { bytes } => bytes.clone(),
            FwCfgSource::File { path } => {
                let mut data = Vec::new();
                std::fs::File::open(path)
                    .and_then(|input| input.take(u32::MAX as u64 + 1).read_to_end(&mut data))
                    .map_err(|error| {
                        VmmError::InvalidMachine(format!(
                            "fw_cfg file {} ({}): {error}",
                            file.name,
                            path.display()
                        ))
                    })?;
                data
            }
        };
        device
            .add_file(&file.name, data, false)
            .map_err(VmmError::InvalidMachine)?;
    }
    Ok(())
}

fn validate_q35_devices(desc: &MachineDescription) -> Result<(), VmmError> {
    let mut used = std::collections::BTreeSet::from([(0, 0)]);
    if desc.machine == Machine::Pc {
        used.extend([(1, 0), (1, 1), (1, 2), (1, 3)]);
    }
    let mut add = |address: Option<PciAddress>, name: &str| -> Result<(), VmmError> {
        let a = address.ok_or_else(|| {
            VmmError::InvalidMachine(format!("q35 {name} requires an explicit PCI address"))
        })?;
        if a.bus != 0 || a.device >= 32 || a.function >= 8 || !used.insert((a.device, a.function)) {
            return Err(VmmError::InvalidMachine(format!(
                "invalid or duplicate PCI address for {name}: {a:?}"
            )));
        }
        Ok(())
    };
    let mut ports = std::collections::BTreeSet::new();
    for device in &desc.vfio {
        add(Some(device.pci), "VFIO")?;
    }
    for disk in &desc.disks {
        match disk.bus {
            DiskBus::Virtio => {
                if disk.cdrom || disk.port.is_some() {
                    return Err(VmmError::InvalidMachine(format!(
                        "virtio disk {} cannot have cdrom or an AHCI port",
                        disk.id
                    )));
                }
                add(disk.pci, &disk.id)?;
            }
            DiskBus::Ahci => {
                if disk.pci.is_some() || disk.port.is_none_or(|p| p >= 6 || !ports.insert(p)) {
                    return Err(VmmError::InvalidMachine(format!(
                        "AHCI disk {} requires a unique port in 0..6 and uses ahci_pci",
                        disk.id
                    )));
                }
                if disk.cdrom && !disk.read_only {
                    return Err(VmmError::InvalidMachine("CD-ROM must be read_only".into()));
                }
            }
            DiskBus::Ide => {}
            DiskBus::Sd => {
                return Err(VmmError::InvalidMachine(format!(
                    "disk {}: an SD card is a disk of a raspi machine",
                    disk.id
                )));
            }
            DiskBus::Nvme => {
                return Err(VmmError::InvalidMachine(format!(
                    "disk {}: an NVMe disk is a disk of a virt machine",
                    disk.id
                )));
            }
            DiskBus::AppleNvme => {
                return Err(VmmError::InvalidMachine(format!(
                    "disk {}: an apple_nvme disk is the ANS2 of an apple machine",
                    disk.id
                )));
            }
        }
    }
    if !ports.is_empty() && desc.ahci_pci.is_none() {
        return Err(VmmError::InvalidMachine(
            "AHCI disks require ahci_pci".into(),
        ));
    }
    if let Some(a) = desc.ahci_pci {
        if (a.bus, a.device, a.function) != (0, 31, 2) {
            return Err(VmmError::InvalidMachine(
                "q35 AHCI must be at 00:1f.2".into(),
            ));
        }
        add(Some(a), "AHCI")?;
    }
    if desc.ports.iter().any(|port| port.transport.is_virtio()) {
        add(desc.console_pci, "virtio-serial")?;
    }
    for nic in &desc.nics {
        add(nic.pci, "NIC")?;
    }
    for share in &desc.shares {
        if share.backing().is_none() {
            return Err(VmmError::InvalidMachine(format!(
                "share `{}` must set exactly one of `socket` (external virtiofsd) \
                 and `path` (in-process)",
                share.tag
            )));
        }
        add(share.pci, &share.tag)?;
    }
    if let Some(display) = &desc.display {
        add(Some(display.pci), "display")?;
    }
    if let Some(display) = &desc.virtual_display {
        add(Some(display.pci), "virtual_display")?;
    }
    if let Some(windows) = &desc.window_display {
        add(Some(windows.pci), "window_display")?;
    }
    if let Some(tablet) = desc.tablet
        && desc.machine != Machine::Pc
    {
        add(Some(tablet), "tablet")?;
    }
    // The tablet and the passthrough controller are one xHCI function.
    match (desc.tablet, desc.usb) {
        (Some(tablet), Some(usb)) if tablet != usb => {
            return Err(VmmError::InvalidMachine(
                "the tablet and usb functions must share one xHCI controller".into(),
            ));
        }
        (None, Some(usb)) => add(Some(usb), "usb")?,
        _ => {}
    }
    if let Some(audio) = &desc.audio {
        match audio.device {
            vmlab_hv_proto::machine::AudioDevice::Hda => {
                // D11: q35's HDA sits at 00:1b.0, where real ICH9 places it.
                if audio
                    .pci
                    .is_none_or(|a| (a.bus, a.device, a.function) != (0, 0x1b, 0))
                {
                    return Err(VmmError::InvalidMachine("q35 HDA sits at 00:1b.0".into()));
                }
                add(audio.pci, "audio")?;
            }
            // virtio-snd is a plain virtio function: any free slot the
            // description names, like a NIC or a console.
            vmlab_hv_proto::machine::AudioDevice::VirtioSnd => {
                add(audio.pci, "audio")?;
            }
            vmlab_hv_proto::machine::AudioDevice::Usb => {
                return Err(VmmError::InvalidMachine(
                    "the USB sound device is the Apple M1 machine's: q35 has hda and virtio_snd"
                        .into(),
                ));
            }
        }
    }
    if let Some(balloon) = desc.balloon {
        add(balloon.pci, "balloon")?;
    }
    for reserved in [(31, 0), (31, 3)] {
        if used.contains(&reserved) {
            return Err(VmmError::InvalidMachine(format!(
                "PCI address 00:{:02x}.{} is reserved for the chipset",
                reserved.0, reserved.1
            )));
        }
    }
    Ok(())
}

/// The virtio-balloon of a KVM machine, asking from boot for the part of
/// `memory_mib` above its `target_mib`. It serves its queues on the vCPU
/// thread that kicks them: it registers no doorbell.
fn build_balloon(
    memory_mib: u64,
    balloon: vmlab_hv_proto::machine::Balloon,
    mem: &vmlab_hv_devices::GuestMemory,
    wiring: crate::factory::PciWiring,
) -> Arc<Mutex<vmlab_hv_devices::virtio::pci::VirtioPciDevice>> {
    use vmlab_hv_devices::virtio::balloon::{BALLOON_PAGE, Balloon};
    let keep = balloon.target_mib.unwrap_or(memory_mib).min(memory_mib);
    let pages = ((memory_mib - keep) << 20) / BALLOON_PAGE;
    let device = Balloon::new("balloon0", u32::try_from(pages).unwrap_or(u32::MAX));
    let mut transport = vmlab_hv_devices::virtio::pci::VirtioPciDevice::new(
        "balloon0",
        Box::new(device),
        mem.clone(),
        Some(wiring.msi),
        wiring.intx,
    );
    if let Some(doorbells) = wiring.doorbells {
        transport.set_queue_doorbells(doorbells);
    }
    Arc::new(Mutex::new(transport))
}

fn validate_legacy_features(desc: &MachineDescription) -> Result<(), VmmError> {
    use vmlab_hv_proto::machine::DisplayDevice;
    let invalid = |reason: &str| Err(VmmError::InvalidMachine(reason.into()));
    let pc = desc.machine == Machine::Pc;
    if let Some(model) = desc.cpu_model.as_deref()
        && !(model == "host"
            || (pc && model == "pentium3")
            || (desc.machine == Machine::Q35 && model == "Skylake-Client-v4"))
    {
        return invalid("cpu_model must be host, pentium3 (pc), or Skylake-Client-v4 (q35)");
    }
    if desc.tsc_khz == Some(0) {
        return invalid("tsc_khz must be positive");
    }
    if desc.machine != Machine::Q35
        && (desc.applesmc.is_some()
            || desc.usb_keyboard
            || desc.smbios_type2
            || desc.vmware_cpuid_freq
            || desc.invtsc
            || desc.tsc_khz.is_some()
            || !desc.msr_policy.is_fault())
    {
        return invalid("macOS platform features require machine=q35");
    }
    if desc.usb_keyboard && desc.tablet.or(desc.usb).is_none() {
        return invalid("usb_keyboard requires an xHCI PCI address in tablet or usb");
    }
    if let Some(smc) = &desc.applesmc {
        vmlab_hv_devices::applesmc::AppleSmc::new(&smc.osk).map_err(|_| {
            VmmError::InvalidMachine(
                "applesmc requires exactly 64 printable ASCII characters".into(),
            )
        })?;
    }
    if desc.vmware_cpuid_freq && !desc.hyperv.is_empty() {
        return invalid("vmware_cpuid_freq cannot share the Hyper-V CPUID range");
    }
    if let Some(floppy) = &desc.floppy {
        if !pc {
            return invalid("floppy requires machine=pc");
        }
        let size = std::fs::metadata(floppy).map(|metadata| metadata.len());
        if !size
            .as_ref()
            .is_ok_and(|size| vmlab_hv_devices::floppy::MediaKind::for_size(*size).is_some())
        {
            return Err(VmmError::InvalidMachine(format!(
                "floppy {} must be a raw 1.44 MB (1474560-byte) or 2.88 MB (2949120-byte) image{}",
                floppy.display(),
                size.map_or_else(|e| format!(": {e}"), |size| format!(", not {size} bytes"))
            )));
        }
    }
    if pc {
        if !matches!(
            desc.boot,
            Boot::Firmware {
                firmware: FirmwareKind::Seabios,
                ..
            }
        ) {
            return invalid("pc requires SeaBIOS firmware boot");
        }
        if desc
            .tablet
            .is_some_and(|tablet| (tablet.bus, tablet.device, tablet.function) != (0, 1, 2))
        {
            return invalid("the pc tablet sits on the PIIX3 UHCI at 00:01.2");
        }
        if desc.usb.is_some() {
            return invalid("host USB passthrough requires the q35 xHCI");
        }
        for nic in &desc.nics {
            if nic.model == NicModel::Virtio {
                return invalid("pc NICs are e1000 or pcnet; virtio-net is a q35 device");
            }
            if matches!(
                nic.model,
                NicModel::Genet
                    | NicModel::Lan9514
                    | NicModel::Lan7800
                    | NicModel::CadenceGem
                    | NicModel::Bcm57762
            ) {
                return invalid(
                    "pc NICs are e1000 or pcnet; GENET, LAN9514, LAN7800 and the Cadence GEM are \
                     the Raspberry Pi's NICs, the BCM57762 the Mac mini's",
                );
            }
            if !matches!(
                nic.attachment,
                vmlab_hv_proto::machine::NicAttachment::Stream { .. }
            ) {
                return invalid("e1000 and pcnet use the stream attachment");
            }
            if nic.pci.is_none() {
                return invalid("a pc NIC requires a PCI address");
            }
        }
        if desc.ahci_pci.is_some() || desc.disks.iter().any(|disk| disk.bus == DiskBus::Ahci) {
            return invalid("pc uses PIIX IDE, not q35 AHCI");
        }
        if desc.display.as_ref().is_some_and(|display| {
            !matches!(
                display.device,
                DisplayDevice::StdVga | DisplayDevice::CirrusVga
            )
        }) {
            return invalid("pc requires std-vga or cirrus-vga");
        }
        if desc.audio.is_some() || desc.tpm.is_some() || !desc.vfio.is_empty() {
            return invalid("audio, TPM and VFIO require machine=q35");
        }
    } else if desc.nics.iter().any(|nic| nic.model != NicModel::Virtio) {
        return invalid("e1000 and pcnet require machine=pc");
    }
    if !pc
        && desc
            .display
            .as_ref()
            .is_some_and(|display| display.device == DisplayDevice::CirrusVga)
    {
        return invalid("Cirrus requires machine=pc");
    }
    let mut slots = std::collections::BTreeSet::new();
    for disk in &desc.disks {
        if disk.bus == DiskBus::Ide {
            if !pc {
                return invalid("IDE requires machine=pc; IDE on q35 is unsupported");
            }
            if disk.channel.is_none_or(|channel| channel > 1)
                || disk.unit.is_none_or(|unit| unit > 1)
                || disk.pci.is_some()
                || disk.port.is_some()
            {
                return invalid("IDE requires channel and unit in 0..=1, without pci or port");
            }
            if !slots.insert((disk.channel.unwrap(), disk.unit.unwrap())) {
                return invalid("duplicate IDE slot; at most four IDE devices are supported");
            }
            if disk.cdrom && !disk.read_only {
                return invalid("CD-ROM must be read_only");
            }
        } else if disk.channel.is_some() || disk.unit.is_some() {
            return invalid("channel and unit require an IDE disk");
        }
    }
    let mut coms = std::collections::BTreeSet::from([desc.serial_log_port.io_base()]);
    let mut sockets = std::collections::BTreeSet::new();
    for port in &desc.ports {
        if !sockets.insert(&port.socket) {
            return invalid("duplicate serial socket path");
        }
        if let Some(com) = port.transport.com_port() {
            if !pc {
                return invalid("ISA serial agent ports require machine=pc");
            }
            if !coms.insert(com.io_base()) {
                return invalid("serial port is occupied by the log or another agent");
            }
        }
    }
    if pc && !coms.contains(&0x3f8) {
        return invalid("a COM2 serial log requires a COM1 agent socket on pc");
    }
    if !pc && !desc.serial_log_port.is_com1() {
        return invalid("selectable serial log ports require machine=pc");
    }
    Ok(())
}

fn hid_serial(address: PciAddress, prefix: u32, connector: u8) -> String {
    format!(
        "{prefix}-0000:{:02x}:{:02x}.{}-{connector}",
        address.bus, address.device, address.function
    )
}

/// The xHCI that carries the absolute tablet at `address`, and with
/// `keyboard` a USB keyboard ahead of it, as QEMU's `usb-kbd` and
/// `usb-tablet` take the first two ports in that order.
pub(crate) fn input_xhci(
    address: PciAddress,
    mem: vmlab_hv_devices::GuestMemory,
    msi: Arc<dyn vmlab_hv_devices::MsiSink>,
    intx: Option<Arc<dyn vmlab_hv_devices::IrqLine>>,
    keyboard: bool,
) -> Result<Arc<Mutex<vmlab_hv_devices::usb::XhciController>>, VmmError> {
    use vmlab_hv_devices::usb::{KEYBOARD_PORT, Keyboard, TABLET_PORT, Tablet, XhciController};
    let device = |e: vmlab_hv_devices::DeviceError| VmmError::Other(e.to_string());
    let mut controller = XhciController::new("xhci", mem, msi, intx);
    controller.detach(TABLET_PORT).map_err(device)?;
    controller
        .attach(
            TABLET_PORT + u8::from(keyboard),
            Box::new(Tablet::new(hid_serial(
                address,
                28754,
                if keyboard { 2 } else { 1 },
            ))),
        )
        .map_err(device)?;
    if keyboard {
        controller
            .attach(
                KEYBOARD_PORT,
                Box::new(Keyboard::new(hid_serial(address, 68284, 1))),
            )
            .map_err(device)?;
    }
    Ok(Arc::new(Mutex::new(controller)))
}

/// Build the whole machine. With `paused`, the vCPUs stay parked until the
/// `resume` command (`--paused`, the `-S` equivalent).
pub fn build(
    desc: &MachineDescription,
    factory: &dyn DeviceFactory,
    paused: bool,
) -> Result<Vm, VmmError> {
    // Before the first file is opened.
    for store in &desc.template_stores {
        vmlab_disk::shared::protect(store);
    }
    if matches!(desc.machine, Machine::Raspi(_)) {
        return crate::raspi::build(desc, paused);
    }
    if matches!(desc.machine, Machine::Apple(_)) {
        return crate::apple::build(desc, paused);
    }
    if desc.arch == Arch::Riscv64 {
        return crate::riscv_virt::build(desc, factory, paused);
    }
    if desc.arch == Arch::Aarch64 || desc.machine == Machine::Virt {
        return crate::virt::build(desc, factory, paused);
    }
    validate(desc)?;
    crate::vfio::preflight_machine(desc).map_err(VmmError::InvalidMachine)?;
    let kvm = KvmVm::new()?;
    crate::hyperv::configure_vm(&kvm.kvm, &kvm.vm, &desc.hyperv)?;
    // The PIT exists since `KvmVm::new`, and no vCPU has run yet.
    if desc.pit_ticks == vmlab_hv_proto::machine::PitTicks::Discard {
        crate::kvm::discard_missed_pit_ticks(
            &kvm.kvm,
            &kvm.vm,
            "PIT reinjection control for pit_ticks=discard",
        )?;
    }
    if desc.vcpus as usize > kvm.max_vcpus() {
        return Err(VmmError::InvalidMachine(format!(
            "vcpus {} exceeds the host KVM limit {}",
            desc.vcpus,
            kvm.max_vcpus()
        )));
    }

    let q35 = desc.machine == Machine::Q35;
    let pc = desc.machine == Machine::Pc;
    let pc_com2 = pc
        && (!desc.serial_log_port.is_com1()
            || desc
                .ports
                .iter()
                .any(|port| port.transport == vmlab_hv_proto::machine::SerialTransport::Com2));
    let firmware_machine = q35 || pc;
    let ovmf = matches!(
        desc.boot,
        Boot::Firmware {
            firmware: FirmwareKind::Ovmf,
            ..
        }
    );
    let mut layout = if pc {
        MemLayout::pc(desc.memory_mib)
    } else if q35 {
        MemLayout::q35(desc.memory_mib)
    } else {
        MemLayout::new(desc.memory_mib)
    }
    .map_err(VmmError::InvalidMachine)?;
    if let Some(display) = &desc.display
        && display.gpu.is_some()
    {
        layout.reserve_gpu_aperture(display.vram_bytes);
        let bits = kvm.physical_address_bits(desc.cpu_model.as_deref());
        if layout.mmio64_base + layout.mmio64_size > (1u64 << bits.min(63)) {
            return Err(VmmError::InvalidMachine(
                "GPU aperture and RAM exceed the guest physical address width".into(),
            ));
        }
    }
    let physical_low_end = layout.low_ram_top();
    let secure_smm = matches!(
        desc.boot,
        Boot::Firmware {
            firmware: FirmwareKind::Ovmf,
            secure_boot: true,
            ..
        }
    );
    if secure_smm {
        if physical_low_end < 128 << 20 {
            return Err(VmmError::InvalidMachine(
                "secure OVMF requires at least 128 MiB RAM".into(),
            ));
        }
        layout.regions[1].1 -= u64::from(crate::smm::TSEG_MIB) << 20;
        layout.regions[0] = (0, 0x30000);
        layout.regions.insert(1, (0x50000, 0x50000));
    }
    let mut ram = if pc {
        GuestRam::pc(layout.clone(), kvm.vm.clone())?
    } else {
        GuestRam::for_machine(layout.clone(), desc)?
    };
    register_memslots(&kvm.vm, &ram)?;
    if firmware_machine {
        if !kvm.kvm.check_extension(kvm_ioctls::Cap::X86Smm) {
            return Err(VmmError::KvmCap("x86 SMM for SeaBIOS initialization"));
        }
        crate::memory::register_smm_memslots(&kvm.vm, &ram)?;
    }

    // Platform: e820, ACPI, kernel.
    let boot = if let Boot::Kernel {
        kernel,
        initrd,
        cmdline,
        ..
    } = &desc.boot
    {
        let e820_map = e820::build_e820(&layout);
        let acpi = acpi::install(
            &ram.mem,
            &AcpiConfig {
                vcpus: desc.vcpus,
                layout: &layout,
            },
        )?;
        Some(loader::load(
            &ram.mem,
            kernel,
            initrd.as_deref(),
            cmdline,
            &e820_map,
            Some(acpi.rsdp),
            layout.low_ram_top(),
        )?)
    } else {
        None
    };

    // Buses and the PCI root.
    let mut io_bus = IoBus::new();
    let mut mmio_bus = MmioBus::new();
    let pci_root = Arc::new(Mutex::new(if firmware_machine {
        PciRoot::q35(layout.mmio64_base)
    } else {
        PciRoot::new(layout.mmio64_base)
    }));
    pci_root
        .lock()
        .set_mmio64_window(layout.mmio64_base, layout.mmio64_size);
    let config_io = Arc::new(Mutex::new(PciConfigIo::new(pci_root.clone())));
    io_bus
        .register(0xCF8, 8, config_io.clone())
        .map_err(VmmError::Other)?;
    if !firmware_machine {
        mmio_bus
            .register(
                MMCONFIG_BASE,
                MMCONFIG_SIZE,
                Arc::new(Mutex::new(PciEcam::new(pci_root.clone()))),
            )
            .map_err(VmmError::Other)?;
    }

    // Devices, in the machine description's order. Each built device also
    // hands back its snapshot handle; the registry keeps them in machine
    // order for snapshot orchestration.
    let vm_fd = kvm.vm.clone();
    let msi: Arc<dyn MsiSink> = Arc::new(KvmMsiSink::new(vm_fd.clone()));
    let chipset = if pc {
        Some(crate::chipset::Chipset::pc(
            vm_fd.clone(),
            &layout,
            crate::clock::rtc_base(desc.rtc_base.as_deref())?,
            ram.a20.as_ref().unwrap().clone(),
        )?)
    } else if q35 {
        Some(crate::chipset::Chipset::new(
            vm_fd.clone(),
            &layout,
            crate::clock::rtc_base(desc.rtc_base.as_deref())?,
            secure_smm,
        )?)
    } else {
        None
    };
    if let Some(chipset) = &chipset {
        if pc {
            chipset.lpc.lock().configure_piix4_legacy_io(pc_com2, false);
        }
        chipset
            .rtc
            .lock()
            .set_memory_layout(physical_low_end, layout.ram - physical_low_end);
    }
    let pirqs = chipset
        .as_ref()
        .map(|c| c.pirqs.clone())
        .unwrap_or_else(|| {
            crate::q35::PirqRouter::new(std::array::from_fn(|gsi| {
                Arc::new(KvmIrqLine::new(vm_fd.clone(), gsi as u32)) as Arc<dyn IrqLine>
            }))
        });
    let isa_irq = |id, gsi| -> Arc<dyn IrqLine> {
        chipset.as_ref().map_or_else(
            || Arc::new(KvmIrqLine::new(vm_fd.clone(), gsi)) as Arc<dyn IrqLine>,
            |chipset| chipset.irq_source(id, gsi),
        )
    };
    let doorbell_vm = kvm.vm.clone();
    let wiring = |address: Option<PciAddress>,
                  vectors: u16,
                  transitional: bool|
     -> Result<crate::factory::PciWiring, VmmError> {
        Ok(crate::factory::PciWiring {
            msi: msi.clone(),
            intx: if firmware_machine {
                Some(
                    crate::q35::PirqRouter::line(
                        &pirqs,
                        address.ok_or_else(|| {
                            VmmError::InvalidMachine("missing PCI address".into())
                        })?,
                        1,
                    )
                    .map_err(VmmError::Other)?,
                )
            } else {
                None
            },
            msix_vectors: vectors,
            transitional: firmware_machine && transitional,
            doorbells: Some(Box::new(crate::kvm::KvmDoorbells::new(doorbell_vm.clone()))),
        })
    };
    let place = |function: Arc<Mutex<dyn vmlab_hv_devices::PciDevice>>,
                 address: Option<PciAddress>|
     -> Result<(), VmmError> {
        let mut root = pci_root.lock();
        if firmware_machine {
            let address = address.ok_or_else(|| {
                VmmError::InvalidMachine("q35 function requires PCI address".into())
            })?;
            root.add_device_at(address.device, address.function, function)
                .map_err(VmmError::Other)
        } else {
            root.add_device(function)
                .map(|_| ())
                .map_err(VmmError::Other)
        }
    };
    let mut snap_disks = Vec::new();
    let mut snap_nodes = vec![DeviceNode::Plain(config_io)];
    let mut pflash = None;
    if firmware_machine {
        let inventory = Arc::new(Mutex::new(
            vmlab_hv_devices::chipset::cpu::CpuInventory::new(desc.vcpus),
        ));
        io_bus
            .register(0xcd8, 12, inventory.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Plain(inventory));
    }
    // The UART writes it, and the debug port of the firmware.
    let serial_log = SerialLog::of(desc, "serial-16550a")?;
    // Capture ordinary RAM before the firmware views add PAM and SMRAM.
    let ordinary_ram = ram.mem.clone();
    let mch = if let Boot::Firmware {
        firmware,
        code,
        vars,
        secure_boot,
        ..
    } = &desc.boot
    {
        let image = std::fs::read(code)
            .map_err(|e| VmmError::Other(format!("reading firmware {}: {e}", code.display())))?;
        let first_slot = layout.regions.len() as u32;
        let debug_port = crate::q35::DebugPort(serial_log.clone());
        io_bus
            .register(0x402, 1, Arc::new(Mutex::new(debug_port)))
            .map_err(VmmError::Other)?;
        ram.firmware_rom = Some(if *firmware == FirmwareKind::Ovmf {
            let flash = Arc::new(Mutex::new(
                vmlab_hv_devices::pflash::Pflash::open(code, vars.as_ref().unwrap(), *secure_boot)
                    .map_err(|e| VmmError::Other(e.to_string()))?,
            ));
            mmio_bus
                .register(
                    vmlab_hv_devices::pflash::BASE,
                    vmlab_hv_devices::pflash::SIZE as u64,
                    flash.clone(),
                )
                .map_err(VmmError::Other)?;
            snap_nodes.push(DeviceNode::Resettable(flash.clone()));
            pflash = Some(flash);
            crate::q35::map_pflash_code(&kvm.vm, &image, first_slot)?
        } else {
            crate::q35::map_bios(&kvm.vm, &image, first_slot)?
        });
        if let Some(a20) = &ram.a20 {
            a20.lock()
                .attach_rom(ram.firmware_rom.as_ref().unwrap().clone(), first_slot)?;
        }
        let pam = Arc::new(Mutex::new(if secure_smm {
            crate::q35::Pam::with_isolated_smram(&image, kvm.vm.clone(), first_slot + 1)?
        } else {
            crate::q35::Pam::new(&image, Some(kvm.vm.clone()), first_slot + 1)?
        }));
        crate::q35::attach_firmware_memory(&mut ram, &pam.lock(), secure_smm)?;
        mmio_bus
            .register(0xc0000, 0x40000, pam.clone())
            .map_err(VmmError::Other)?;
        if let Some(a20) = &ram.a20 {
            a20.lock().attach_pam(pam.clone());
        }
        let mut mch = if pc {
            crate::q35::Mch::i440fx(pam, layout.ram)
        } else {
            crate::q35::Mch::new(pam)
        };
        if secure_smm {
            let control = crate::smm::SmramControl::new(physical_low_end, crate::smm::TSEG_MIB)?;
            let mut geometry = control.clone();
            geometry.write_config(0x9e, 7);
            geometry.write_config(0x9d, 8);
            let memory = Arc::new(Mutex::new(crate::smm::Smram::new(
                kvm.vm.clone(),
                &geometry.ranges(),
                first_slot + 15,
            )?));
            memory.lock().apply_control(&control)?;
            let control = Arc::new(Mutex::new(control));
            snap_nodes.push(DeviceNode::Plain(control.clone()));
            snap_nodes.push(DeviceNode::Plain(memory.clone()));
            mch = mch.with_smm(control, memory);
        }
        let mch = Arc::new(Mutex::new(mch));
        pci_root
            .lock()
            .add_device_at(0, 0, mch.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Plain(mch.clone()));
        Some(mch)
    } else {
        None
    };
    let vfio_pam = mch.as_ref().map(|mch| mch.lock().pam.clone());
    let vfio = crate::vfio::build(desc, &kvm, &ordinary_ram, vfio_pam).map_err(VmmError::Other)?;
    for (device, config) in vfio.iter().zip(&desc.vfio) {
        place(device.clone(), Some(config.pci))?;
    }
    if let Some(chipset) = &chipset {
        snap_nodes.push(DeviceNode::Plain(Arc::new(Mutex::new(
            crate::chipset::ChipsetRegisters(chipset.clone()),
        ))));
        if let Some(bridge) = &chipset.bridge {
            pci_root
                .lock()
                .add_device_at(1, 0, bridge.clone())
                .map_err(VmmError::Other)?;
            pci_root
                .lock()
                .add_device_at(1, 3, chipset.lpc.clone())
                .map_err(VmmError::Other)?;
            snap_nodes.push(DeviceNode::Plain(bridge.clone()));
        } else {
            pci_root
                .lock()
                .add_device_at(31, 0, chipset.lpc.clone())
                .map_err(VmmError::Other)?;
            pci_root
                .lock()
                .add_device_at(31, 3, chipset.smbus.clone())
                .map_err(VmmError::Other)?;
        }
        mmio_bus
            .register(0xfed00000, 0x400, chipset.hpet.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.extend([
            DeviceNode::Plain(chipset.lpc.clone()),
            DeviceNode::Plain(chipset.smbus.clone()),
            DeviceNode::Resettable(chipset.rtc.clone()),
            DeviceNode::Plain(chipset.ps2.clone()),
            DeviceNode::Plain(chipset.hpet.clone()),
            DeviceNode::Plain(chipset.isa.clone()),
        ]);
    }

    if !firmware_machine {
        let rtc = Arc::new(Mutex::new(crate::clock::KvmRtc::new(
            desc.memory_mib << 20,
            crate::clock::rtc_base(desc.rtc_base.as_deref())?,
            Arc::new(KvmIrqLine::new(vm_fd.clone(), 8)),
            vm_fd.clone(),
        )?));
        io_bus
            .register(0x70, 8, rtc.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Resettable(rtc));
    }

    let mut serials = Vec::new();
    let irq4 = isa_irq(
        6 + u32::from(!desc.serial_log_port.is_com1()),
        desc.serial_log_port.irq(),
    );
    let serial =
        factory
            .serial(serial_log.clone(), irq4)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: e.device,
                reason: format!("serial (COM1): {}", e.reason),
            })?;
    io_bus
        .register(desc.serial_log_port.io_base(), 8, serial.device)
        .map_err(VmmError::Other)?;
    if let Some(node) = serial.snapshot {
        snap_nodes.push(DeviceNode::Plain(node));
    }
    if let Some(clock) = serial.clock {
        serials.push(clock);
    }
    for port in desc.ports.iter().filter(|port| !port.transport.is_virtio()) {
        let com = port.transport.com_port().unwrap();
        let serial = Arc::new(Mutex::new(
            vmlab_hv_devices::serial::Serial::socket(
                format!("serial-{:?}", com),
                &port.socket,
                isa_irq(6 + u32::from(!com.is_com1()), com.irq()),
            )
            .map_err(|error| {
                VmmError::Other(format!("serial socket {}: {error}", port.socket.display()))
            })?,
        ));
        io_bus
            .register(com.io_base(), 8, serial.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Resettable(serial.clone()));
        serials.push(serial);
    }

    let virtual_display = if let Some(config) = &desc.virtual_display {
        let mut device = vmlab_hv_devices::vdisplay::Device::new(config.memory_bytes)
            .map_err(|e| VmmError::Other(format!("creating virtual display: {e}")))?;
        device.set_mapper(Box::new(crate::vdisplay::Mapping::new(
            vm_fd.clone(),
            device.region.clone(),
            device.doorbell.clone(),
            crate::vdisplay::MONITOR_SLOT,
        )));
        let device = Arc::new(Mutex::new(device));
        place(device.clone(), Some(config.pci))?;
        snap_nodes.push(DeviceNode::Resettable(device.clone()));
        Some(device)
    } else {
        None
    };
    let window_display = if let Some(config) = &desc.window_display {
        let mut device =
            vmlab_hv_devices::vdisplay::Device::new_windows(config.memory_bytes, config.slots)
                .map_err(|e| VmmError::Other(format!("creating window display: {e}")))?;
        device.set_mapper(Box::new(crate::vdisplay::Mapping::new(
            vm_fd.clone(),
            device.region.clone(),
            device.doorbell.clone(),
            crate::vdisplay::WINDOWS_SLOT,
        )));
        let device = Arc::new(Mutex::new(device));
        place(device.clone(), Some(config.pci))?;
        snap_nodes.push(DeviceNode::Resettable(device.clone()));
        Some(device)
    } else {
        None
    };
    let vga = if let Some(display) = &desc.display {
        let rom = load_vga_rom(display.device, display.rom.as_deref())?;
        Some(if display.device == DisplayDevice::VirtioVga {
            let transport = wiring(Some(display.pci), 3, false)?;
            let vga = Arc::new(Mutex::new(
                vmlab_hv_devices::display::virtio_vga::VirtioVga::new(
                    "vga",
                    rom.as_deref().unwrap_or_default(),
                    ram.device_mem.clone(),
                    Some(transport.msi),
                    transport.intx,
                )
                .map_err(|e| VmmError::Other(e.to_string()))?,
            ));
            if let Some(mode) = display.gpu {
                let mode = match mode {
                    vmlab_hv_proto::machine::GpuMode::Virgl => {
                        vmlab_hv_devices::virtio::gpu::GpuMode::Virgl
                    }
                    vmlab_hv_proto::machine::GpuMode::Venus => {
                        vmlab_hv_devices::virtio::gpu::GpuMode::Venus
                    }
                    vmlab_hv_proto::machine::GpuMode::Agx => {
                        return Err(VmmError::InvalidMachine(
                            "gpu agx is the GPU of the apple machine".into(),
                        ));
                    }
                };
                let node = display.render_node.clone().ok_or_else(|| {
                    VmmError::Other("GPU acceleration requires render_node".into())
                })?;
                let mapper = Arc::new(crate::gpu::Aperture::new(
                    vm_fd.clone(),
                    kvm.kvm.get_nr_memslots() as u32,
                    display.vram_bytes,
                    layout.ram_top(),
                ));
                vga.lock()
                    .enable_3d(mode, node, mapper)
                    .map_err(|e| VmmError::Other(e.to_string()))?;
            } else if !desc.vfio.is_empty() {
                // Yttrium matches revision 1 and requires 3D. The
                // display-only driver also matches by vendor and device.
                // Give the 2D console beside an assigned GPU revision 2.
                vga.lock().set_pci_revision(2);
            }
            if let Some(doorbells) = transport.doorbells {
                vga.lock().set_queue_doorbells(doorbells);
            }
            place(vga.clone(), Some(display.pci))?;
            snap_nodes.push(DeviceNode::Resettable(vga.clone()));
            crate::display::Video::Virtio(vga)
        } else if display.device == DisplayDevice::CirrusVga {
            let vga = Arc::new(Mutex::new(
                vmlab_hv_devices::display::cirrus::CirrusVga::new(
                    "vga",
                    rom.as_deref().unwrap_or_default(),
                )
                .map_err(|e| VmmError::Other(e.to_string()))?,
            ));
            place(vga.clone(), Some(display.pci))?;
            snap_nodes.push(DeviceNode::Resettable(vga.clone()));
            crate::display::Video::Cirrus(vga)
        } else {
            let device = if display.device == DisplayDevice::VmwareSvga {
                vmlab_hv_devices::display::StandardVga::new_vmware("vga", rom.as_deref())
            } else {
                vmlab_hv_devices::display::StandardVga::new(
                    "vga",
                    rom.as_deref().unwrap_or_default(),
                )
            }
            .map_err(|e| VmmError::Other(e.to_string()))?;
            let vga = Arc::new(Mutex::new(device));
            place(vga.clone(), Some(display.pci))?;
            snap_nodes.push(DeviceNode::Resettable(vga.clone()));
            crate::display::Video::Standard(vga)
        })
    } else {
        None
    };
    if let Some(config) = &desc.applesmc {
        let smc = Arc::new(Mutex::new(
            vmlab_hv_devices::applesmc::AppleSmc::new(&config.osk)
                .map_err(|e| VmmError::Other(e.to_string()))?,
        ));
        io_bus
            .register(0x300, 0x20, smc.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Resettable(smc));
    }
    let add_pci = |_root: &Arc<Mutex<PciRoot>>,
                   built: Result<crate::factory::BuiltPci, crate::error::DeviceUnavailable>,
                   what: String|
     -> Result<crate::factory::BuiltPci, VmmError> {
        let built = built.map_err(|e| VmmError::DeviceUnavailable {
            device: e.device,
            reason: format!("{what}: {}", e.reason),
        })?;
        Ok(built)
    };

    let ide = if pc {
        let ide = Arc::new(Mutex::new(vmlab_hv_devices::ide::Ide::new(
            "piix3-ide",
            ram.device_mem.clone(),
            [isa_irq(8, 14), isa_irq(9, 15)],
        )));
        pci_root
            .lock()
            .add_device_at(1, 1, ide.clone())
            .map_err(VmmError::Other)?;
        for (channel, task, control) in [(0, 0x1f0, 0x3f6), (1, 0x170, 0x376)] {
            io_bus
                .register(
                    task,
                    8,
                    Arc::new(Mutex::new(vmlab_hv_devices::ide::IdePorts::new(
                        ide.clone(),
                        channel,
                        false,
                    ))),
                )
                .map_err(VmmError::Other)?;
            io_bus
                .register(
                    control,
                    1,
                    Arc::new(Mutex::new(vmlab_hv_devices::ide::IdePorts::new(
                        ide.clone(),
                        channel,
                        true,
                    ))),
                )
                .map_err(VmmError::Other)?;
        }
        snap_nodes.push(DeviceNode::Virtio(ide.clone()));
        Some(ide)
    } else {
        None
    };
    // The 82078-style floppy controller on ISA DMA channel 2 and IRQ 6.
    // pc always has it, as QEMU's does: drive A is empty unless the
    // description inserts a medium. The medium is not a snapshot disk:
    // like a physical floppy, its contents stay as they are when a
    // snapshot loads (raw images have no internal snapshots).
    let floppy = if pc {
        let chipset = chipset.as_ref().unwrap();
        chipset.isa.lock().set_memory(ram.device_mem.clone());
        let mut controller =
            vmlab_hv_devices::floppy::Floppy::new("floppy", chipset.isa.clone(), isa_irq(10, 6));
        if let Some(path) = &desc.floppy {
            let image = vmlab_disk::open(path, vmlab_disk::Format::Raw, false).map_err(|e| {
                VmmError::DeviceUnavailable {
                    device: "floppy",
                    reason: format!("floppy {}: {e}", path.display()),
                }
            })?;
            controller
                .insert(0, image)
                .map_err(|e| VmmError::InvalidMachine(e.to_string()))?;
        }
        let floppy = Arc::new(Mutex::new(controller));
        // 0x3f6 between the two windows belongs to the primary IDE channel.
        for (base, length, offset) in [(0x3f0, 6, 0), (0x3f7, 1, 7)] {
            io_bus
                .register(
                    base,
                    length,
                    Arc::new(Mutex::new(vmlab_hv_devices::floppy::FloppyPorts::new(
                        floppy.clone(),
                        offset,
                    ))),
                )
                .map_err(VmmError::Other)?;
        }
        *chipset.floppy.lock() = Some(floppy.clone());
        snap_nodes.push(DeviceNode::Resettable(floppy.clone()));
        Some(floppy)
    } else {
        None
    };
    let ahci = if let Some(address) = desc.ahci_pci {
        let transport = wiring(Some(address), 1, false)?;
        let ahci = Arc::new(Mutex::new(vmlab_hv_devices::ahci::Ahci::new(
            "ahci",
            ram.device_mem.clone(),
            transport.intx.unwrap(),
            transport.msi,
        )));
        place(ahci.clone(), Some(address))?;
        snap_nodes.push(DeviceNode::Virtio(ahci.clone()));
        Some(ahci)
    } else {
        None
    };
    let mut optical = Vec::new();
    for disk in &desc.disks {
        if disk.bus == DiskBus::Ide {
            let image = disk
                .path
                .as_ref()
                .map(|_| crate::factory::open_image(disk))
                .transpose()
                .map_err(|error| VmmError::Other(error.to_string()))?;
            let mut controller = ide.as_ref().unwrap().lock();
            let channel = disk.channel.unwrap() as usize;
            let unit = disk.unit.unwrap() as usize;
            if disk.cdrom {
                controller.attach_cdrom(
                    channel,
                    unit,
                    image.as_ref().map(|image| {
                        Box::new(crate::factory::SharedDisk(image.clone()))
                            as Box<dyn vmlab_disk::DiskImage>
                    }),
                )
            } else {
                controller.attach_disk(
                    channel,
                    unit,
                    Box::new(crate::factory::SharedDisk(image.as_ref().unwrap().clone())),
                )
            }
            .map_err(|error| VmmError::Other(format!("IDE {}: {error}", disk.id)))?;
            if disk.cdrom {
                optical.push((
                    disk.id.clone(),
                    crate::vm::OpticalSlot::Ide {
                        controller: ide.clone().unwrap(),
                        channel,
                        unit,
                    },
                ));
            }
            if let Some(image) = image {
                snap_disks.push(DiskNode {
                    id: disk.id.clone(),
                    writable: !disk.read_only,
                    vmstate: disk.vmstate,
                    image,
                });
            }
            continue;
        }
        if disk.bus == DiskBus::Ahci {
            if disk.cdrom {
                optical.push((
                    disk.id.clone(),
                    crate::vm::OpticalSlot::Ahci {
                        controller: ahci.clone().unwrap(),
                        port: disk.port.unwrap() as usize,
                    },
                ));
            }
            if disk.cdrom && disk.path.is_none() {
                ahci.as_ref()
                    .unwrap()
                    .lock()
                    .attach_cdrom(disk.port.unwrap() as usize, None)
                    .map_err(|e| VmmError::Other(format!("empty AHCI CD-ROM {}: {e}", disk.id)))?;
                continue;
            }
            let image =
                crate::factory::open_image(disk).map_err(|e| VmmError::DeviceUnavailable {
                    device: e.device,
                    reason: e.reason,
                })?;
            let port = disk.port.unwrap() as usize;
            let controller = ahci.as_ref().unwrap();
            let attach = if disk.cdrom {
                controller.lock().attach_cdrom(
                    port,
                    Some(Box::new(crate::factory::SharedDisk(image.clone()))),
                )
            } else {
                controller
                    .lock()
                    .attach_disk(port, Box::new(crate::factory::SharedDisk(image.clone())))
            };
            attach.map_err(|e| VmmError::Other(format!("AHCI port {port}: {e}")))?;
            snap_disks.push(DiskNode {
                id: disk.id.clone(),
                writable: !disk.read_only,
                vmstate: disk.vmstate,
                image,
            });
            continue;
        }
        let blk = factory
            .virtio_blk(
                disk,
                &ram.device_mem,
                wiring(disk.pci, (desc.vcpus + 1) as u16, true)?,
            )
            .map_err(|e| VmmError::DeviceUnavailable {
                device: e.device,
                reason: format!(
                    "disk `{}` (/dev/vd{}): {}",
                    disk.id,
                    disk_index_letter(disk, &desc.disks),
                    e.reason
                ),
            })?;
        place(blk.pci.function.clone(), disk.pci)?;
        if let Some(node) = blk.pci.snapshot {
            snap_nodes.push(DeviceNode::Virtio(node));
        }
        snap_disks.push(DiskNode {
            id: disk.id.clone(),
            writable: !disk.read_only,
            vmstate: disk.vmstate,
            image: blk.disk,
        });
    }
    // One multiport console with the named ports.
    let virtio_ports: Vec<_> = desc
        .ports
        .iter()
        .filter(|port| port.transport.is_virtio())
        .cloned()
        .collect();
    if !virtio_ports.is_empty() {
        let built = add_pci(
            &pci_root,
            factory.virtio_console(
                &virtio_ports,
                &ram.device_mem,
                wiring(desc.console_pci, 2, true)?,
            ),
            "virtio-console ports".to_string(),
        )?;
        place(built.function.clone(), desc.console_pci)?;
        if let Some(node) = built.snapshot {
            snap_nodes.push(DeviceNode::Virtio(node));
        }
    }
    let mut balloon_node = None;
    if let Some(balloon) = desc.balloon {
        let node = build_balloon(
            desc.memory_mib,
            balloon,
            &ram.device_mem,
            wiring(balloon.pci, 5, false)?,
        );
        place(node.clone(), balloon.pci)?;
        balloon_node = Some(node.clone());
        snap_nodes.push(DeviceNode::Virtio(node));
    }
    // One NIC per interface. e1000 and PCnet are pc's emulated models; the
    // rest is virtio-net.
    for nic in desc.nics.iter().filter(|nic| nic.model != NicModel::Virtio) {
        let address = nic
            .pci
            .ok_or_else(|| VmmError::InvalidMachine("a pc NIC requires a PCI address".into()))?;
        let mac = parse_nic_mac(&nic.mac)?;
        let vmlab_hv_proto::machine::NicAttachment::Stream { socket } = &nic.attachment else {
            return Err(VmmError::InvalidMachine(
                "e1000 and pcnet use the stream attachment".into(),
            ));
        };
        let intx = wiring(Some(address), 1, false)?
            .intx
            .ok_or_else(|| VmmError::InvalidMachine("pc NIC without an INTx line".into()))?;
        let id = format!("nic-{}", nic.mac);
        let unavailable = |e: std::io::Error| VmmError::DeviceUnavailable {
            device: "nic",
            reason: format!("nic {}: {e}", nic.mac),
        };
        let (function, node): (SharedFunction, SharedSnapshot) = match nic.model {
            NicModel::E1000 => {
                let dev = Arc::new(Mutex::new(
                    vmlab_hv_devices::nic::e1000::E1000::new(id, mac, ram.device_mem.clone(), intx)
                        .map_err(unavailable)?,
                ));
                vmlab_hv_devices::nic::e1000::E1000::start(&dev, socket.clone());
                (dev.clone(), dev)
            }
            _ => {
                let dev = Arc::new(Mutex::new(
                    vmlab_hv_devices::nic::pcnet::Pcnet::new(id, mac, ram.device_mem.clone(), intx)
                        .map_err(unavailable)?,
                ));
                vmlab_hv_devices::nic::pcnet::Pcnet::start(&dev, socket.clone());
                (dev.clone(), dev)
            }
        };
        place(function, Some(address))?;
        if let Some(rom) = &nic.rom {
            let image = std::fs::read(rom).map_err(|e| VmmError::DeviceUnavailable {
                device: "nic",
                reason: format!("option ROM {}: {e}", rom.display()),
            })?;
            pci_root
                .lock()
                .attach_option_rom(address.device, address.function, &image)
                .map_err(VmmError::Other)?;
        }
        snap_nodes.push(DeviceNode::Virtio(node));
    }
    for nic in desc.nics.iter().filter(|nic| nic.model == NicModel::Virtio) {
        let built = add_pci(
            &pci_root,
            factory.virtio_net(
                nic,
                &ram.device_mem,
                wiring(nic.pci, 2 * nic.attachment.queue_pairs() + 2, true)?,
            ),
            format!("nic {}", nic.mac),
        )?;
        place(built.function.clone(), nic.pci)?;
        if let Some(node) = built.snapshot {
            snap_nodes.push(DeviceNode::Virtio(node));
        }
    }
    // In-process shares still use the switchable device view.
    for share in &desc.shares {
        let backend_mem;
        let mem = if let Some(mch) = &mch
            && share.socket.is_some()
        {
            backend_mem = mch.lock().pam.lock().vhost_user_memory(&ordinary_ram)?;
            &backend_mem
        } else {
            &ram.device_mem
        };
        let built = add_pci(
            &pci_root,
            factory.fs_share(share, mem, wiring(share.pci, 2, false)?),
            format!("share `{}`", share.tag),
        )?;
        place(built.function.clone(), share.pci)?;
        if let Some(node) = built.snapshot {
            snap_nodes.push(DeviceNode::Virtio(node));
        }
    }

    // ACPI PM1a block on IRQ 9.
    let sleep_signal = Arc::new(SleepSignal::default());
    let sci: Arc<dyn IrqLine> = Arc::new(KvmIrqLine::new(vm_fd, SCI_GSI));
    let pm = Arc::new(Mutex::new(PmDevice::new(sci, sleep_signal.sink())));
    if !firmware_machine {
        io_bus
            .register(PM1A_EVT_BASE, PM_BLOCK_LEN, pm.clone())
            .map_err(VmmError::Other)?;
    }
    // pc's tablet rides the PIIX3 UHCI at 00:01.2 (D6), on PIRQD as its
    // interrupt pin D swizzles.
    if pc && let Some(address) = desc.tablet {
        let intx = crate::q35::PirqRouter::line(&pirqs, address, 4).map_err(VmmError::Other)?;
        let mut controller =
            vmlab_hv_devices::usb::UhciController::new("uhci", ram.device_mem.clone(), intx);
        controller
            .attach(
                1,
                Box::new(vmlab_hv_devices::usb::Tablet::full_speed(hid_serial(
                    address, 28754, 1,
                ))),
            )
            .map_err(|e| VmmError::Other(e.to_string()))?;
        let uhci = Arc::new(Mutex::new(controller));
        pci_root
            .lock()
            .add_device_at(1, 2, uhci.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Virtio(uhci.clone()));
        *chipset.as_ref().unwrap().uhci.lock() = Some(uhci);
    }
    // One xHCI carries the absolute tablet and the host passthrough ports:
    // `tablet` places it for input, `usb` (vmlab's `usb = true`, the
    // controller it names `usbx`) additionally enables hot-plug.
    let xhci_address = match (desc.tablet, desc.usb) {
        _ if pc => None,
        (Some(tablet), Some(usb)) if tablet != usb => {
            return Err(VmmError::DeviceUnavailable {
                device: "usb controller",
                reason: "the tablet and usb functions must share one xHCI".into(),
            });
        }
        (tablet, usb) => tablet.or(usb),
    };
    let xhci = if let Some(address) = xhci_address {
        let transport = wiring(Some(address), 1, false)?;
        let xhci = input_xhci(
            address,
            ram.device_mem.clone(),
            transport.msi,
            transport.intx,
            desc.usb_keyboard,
        )?;
        place(xhci.clone(), Some(address))?;
        snap_nodes.push(DeviceNode::Virtio(xhci.clone()));
        Some(xhci)
    } else {
        None
    };
    let mut sound = None;
    if let Some(section) = &desc.audio {
        // The host backend is picked per machine from the description's
        // node identity; capture opens only when the microphone is on.
        let host = crate::audio::host(section);
        sound = Some(crate::audio::ways(section, &host));
        match section.device {
            vmlab_hv_proto::machine::AudioDevice::Hda => {
                let interrupt = wiring(section.pci, 1, false)?;
                let hda = Arc::new(Mutex::new(vmlab_hv_devices::hda::Hda::new(
                    "hda",
                    ram.device_mem.clone(),
                    host,
                    interrupt.msi,
                    interrupt.intx,
                    section.microphone,
                )));
                place(hda.clone(), section.pci)?;
                snap_nodes.push(DeviceNode::Plain(hda.clone()));
                chipset
                    .as_ref()
                    .expect("audio requires the q35 chipset")
                    .audio
                    .lock()
                    .replace(hda.clone());
            }
            vmlab_hv_proto::machine::AudioDevice::VirtioSnd => {
                // One device shared two ways: the transport owns the
                // PCI-facing handle, the chipset clock paces completions
                // through the other side of the same mutex.
                let (snd, pci_device) = vmlab_hv_devices::virtio::sound::VirtioSnd::new_shared(
                    "virtio-snd",
                    host,
                    section.microphone,
                );
                let interrupt = wiring(section.pci, 5, true)?;
                let function = Arc::new(Mutex::new(
                    vmlab_hv_devices::virtio::pci::VirtioPciDevice::new(
                        "virtio-snd",
                        Box::new(pci_device),
                        ram.device_mem.clone(),
                        Some(interrupt.msi),
                        interrupt.intx,
                    ),
                ));
                place(function.clone(), section.pci)?;
                snap_nodes.push(DeviceNode::Virtio(function.clone()));
                chipset
                    .as_ref()
                    .expect("audio requires the q35 chipset")
                    .audio
                    .lock()
                    .replace(snd);
            }
            vmlab_hv_proto::machine::AudioDevice::Usb => {
                unreachable!("validation refuses the USB sound device outside the Apple M1")
            }
        }
    }
    let tpm = if let Some(tpm) = &desc.tpm {
        let device = Arc::new(Mutex::new(
            vmlab_hv_devices::tpm::TpmTis::connect(&tpm.socket, None)
                .map_err(|e| VmmError::Other(e.to_string()))?,
        ));
        mmio_bus
            .register(
                vmlab_hv_devices::tpm::MMIO_BASE,
                vmlab_hv_devices::tpm::MMIO_SIZE,
                device.clone(),
            )
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Resettable(device.clone()));
        Some(device)
    } else {
        None
    };
    let mut smi_fwcfg = None;
    if let Boot::Firmware {
        bootorder,
        boot_menu,
        ..
    } = &desc.boot
    {
        let mut ram_regions = vec![(0, physical_low_end)];
        ram_regions.extend(
            layout
                .regions
                .iter()
                .filter(|(base, _)| *base >= 1 << 32)
                .copied(),
        );
        let platform = vmlab_hv_firmware::Platform {
            applesmc: desc.applesmc.is_some(),
            amd_hypertransport: kvm.amd_hypertransport(desc.cpu_model.as_deref()),
            vcpus: desc.vcpus as u16,
            max_cpus: desc.vcpus as u16,
            ram_regions,
            pci_devices: pci_root
                .lock()
                .addresses()
                .into_iter()
                .map(|(device, function)| vmlab_hv_firmware::PciDevice {
                    device,
                    function,
                    vga: desc.display.as_ref().is_some_and(|d| {
                        d.device == vmlab_hv_proto::machine::DisplayDevice::StdVga
                            && d.pci.device == device
                            && d.pci.function == function
                    }),
                })
                .collect(),
            ecam_base: if ovmf { 0xe0000000 } else { 0xb0000000 },
            pci64_base: Some(if ovmf {
                kvm.ovmf_pci64_base(desc.cpu_model.as_deref())
            } else {
                kvm.seabios_pci64_base(layout.ram_top() > 1 << 32)
            }),
            pci64_size: crate::vfio::pci64_window(
                vfio.iter()
                    .flat_map(|device| vmlab_hv_devices::PciDevice::bars(&*device.lock())),
            ),
            tpm: tpm.is_some(),
            smm: secure_smm,
        };
        let mut options = vmlab_hv_firmware::FirmwareOptions {
            boot_menu: *boot_menu,
            bootorder: if pc && bootorder.is_empty() {
                crate::pc::bootorder(&desc.disks)
            } else {
                bootorder.clone()
            },
            nographic: desc.display.is_none(),
            ..Default::default()
        };
        use vmlab_hv_firmware::smbios::{machine_uuid, swap_uuid_fields};
        options.smbios.uuid = swap_uuid_fields(machine_uuid(&desc.name));
        options.smbios.baseboard = desc.smbios_type2;
        // Nested VMX needs IA32_FEATURE_CONTROL locked with VMX allowed,
        // which the firmware writes from this file, as on QEMU (#2508).
        options.feature_control =
            kvm.feature_control(desc.vcpus, desc.cpu, desc.cpu_model.as_deref())?;
        if pc || desc.cpu_model.is_some() {
            options.smbios.processor_id =
                kvm.processor_id(desc.vcpus, desc.cpu, desc.cpu_model.as_deref())?;
        }
        let mut fw_cfg = if pc {
            let platform = vmlab_hv_firmware::pc::Platform {
                vcpus: platform.vcpus,
                max_cpus: platform.max_cpus,
                ram_regions: platform.ram_regions,
                pci_devices: platform
                    .pci_devices
                    .into_iter()
                    .map(|device| {
                        let mut device = vmlab_hv_firmware::pc::PciDevice::from(device);
                        // The display is never hotpluggable: std-VGA carries
                        // that through its `vga` flag, Cirrus has no flag.
                        if desc.display.as_ref().is_some_and(|display| {
                            (display.pci.device, display.pci.function)
                                == (device.device, device.function)
                        }) {
                            device.hotplug = false;
                        }
                        device
                    })
                    .collect(),
                pci64_base: if layout.ram_top() > 1 << 32 {
                    platform.pci64_base
                } else {
                    None
                },
                com2: pc_com2,
                physical_address_bits: kvm.physical_address_bits(desc.cpu_model.as_deref()),
            };
            vmlab_hv_firmware::FwCfg::for_pc(ram.device_mem.clone(), &platform, &options)
        } else {
            vmlab_hv_firmware::FwCfg::for_platform(ram.device_mem.clone(), &platform, &options)
        }
        .map_err(VmmError::Other)?;
        add_fw_cfg_files(&mut fw_cfg, desc)?;
        let fw_cfg = Arc::new(Mutex::new(if pc {
            crate::smm::SmiFwCfg::without_negotiation(fw_cfg, ram.device_mem.clone())
        } else {
            crate::smm::SmiFwCfg::new(fw_cfg, ram.device_mem.clone()).map_err(VmmError::Other)?
        }));
        io_bus
            .register(0x510, 0xc, fw_cfg.clone())
            .map_err(VmmError::Other)?;
        snap_nodes.push(DeviceNode::Plain(fw_cfg.clone()));
        smi_fwcfg = Some(fw_cfg);
    }

    if pc {
        let mut disks = [None; 4];
        let mut translations = [None; 4];
        for disk in desc
            .disks
            .iter()
            .filter(|disk| disk.bus == DiskBus::Ide && !disk.cdrom)
        {
            let image = snap_disks.iter().find(|image| image.id == disk.id).unwrap();
            let drive = (disk.channel.unwrap() * 2 + disk.unit.unwrap()) as usize;
            let mut image = image.image.lock();
            let sectors = image.size() / 512;
            let mut mbr = [0; 512];
            let mbr = image.read_at(0, &mut mbr).ok().map(|()| &mbr);
            disks[drive] = Some(sectors);
            translations[drive] = Some(vmlab_hv_devices::chipset::rtc::ChsTranslation::for_disk(
                sectors, mbr,
            ));
        }
        let rtc = &chipset.as_ref().unwrap().rtc;
        rtc.lock().set_disk_translations(translations);
        let cd_first = desc.disks.iter().any(|disk| disk.cdrom);
        rtc.lock().configure_pc(
            disks,
            cd_first,
            desc.vcpus as u8,
            floppy
                .as_ref()
                .map_or(0, |floppy| floppy.lock().cmos_drive_types()),
        );
    }
    if let Some(a20) = &ram.a20 {
        snap_nodes.push(DeviceNode::Plain(a20.clone()));
    }

    let shared = VmShared::new(
        kvm,
        io_bus,
        mmio_bus,
        pci_root,
        pm,
        sleep_signal,
        layout.mmio64_base,
    );
    let _ = shared.serial_log.set(serial_log);
    *shared.mch.lock() = mch;
    *shared.serials.lock() = serials;
    *shared.vfio.lock() = vfio;
    let _ = shared
        .irq_wiring
        .set(crate::chipset::IrqWiring::new(pirqs, chipset.as_deref()));
    *shared.chipset.lock() = chipset;
    *shared.vga.lock() = vga;
    *shared.sound.lock() = sound;
    *shared.virtual_display.lock() = virtual_display;
    *shared.window_display.lock() = window_display;
    if let Some(node) = balloon_node {
        crate::control::BalloonControl::install(&shared, node, desc.memory_mib);
    }
    *shared.xhci.lock() = xhci;
    *shared.optical.lock() = optical;
    shared
        .usb_hotplug
        .store(desc.usb.is_some(), std::sync::atomic::Ordering::SeqCst);
    *shared.pflash.lock() = pflash;
    *shared.tpm.lock() = tpm;
    *shared.smi_fwcfg.lock() = smi_fwcfg;
    *shared.msr_policy.lock() = desc.msr_policy;
    crate::macos::configure_msrs(&shared.kvm, desc.msr_policy)?;
    shared.set_reset_description(desc.clone());
    crate::snapshot::remove_stale_checkpoints(&snap_disks).map_err(|error| {
        VmmError::Other(format!("cleaning stale rollback checkpoints: {error}"))
    })?;
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: machine_digest(desc),
        disks: snap_disks,
        nodes: snap_nodes,
    }));

    // vCPUs: the BSP enters the kernel's 64-bit entry; the APs stay in
    // reset state until the kernel's INIT-SIPI-SIPI wakes them.
    let mut vcpu_fds = Vec::with_capacity(desc.vcpus as usize);
    for id in 0..desc.vcpus {
        let mut vcpu = shared.kvm.create_vcpu_with_model(
            id as u8,
            desc.vcpus,
            desc.cpu,
            desc.cpu_model.as_deref(),
        )?;
        crate::hyperv::configure_vcpu(&shared.kvm.kvm, &vcpu, desc.cpu, &desc.hyperv)?;
        crate::macos::configure_tsc(&shared.kvm.kvm, &vcpu, desc, id == 0)?;
        if id == 0
            && let Some(boot) = &boot
        {
            loader::init_vcpu(&mut vcpu, boot)?;
        }
        vcpu_fds.push((id as u8, vcpu));
    }

    let mut vm = Vm::from_parts(shared, vcpu_fds, ram)?;
    if !paused {
        vm.start();
    }
    Ok(vm)
}

/// `a`, `b`, ... for a disk's guest device name, for error messages only.
fn disk_index_letter(
    disk: &vmlab_hv_proto::machine::Disk,
    disks: &[vmlab_hv_proto::machine::Disk],
) -> char {
    let idx = disks.iter().position(|d| d.id == disk.id).unwrap_or(0);
    (b'a' + idx.min(25) as u8) as char
}

/// The snapshot identity a restore refuses to cross (D32), shared with
/// vmlab through the description itself.
pub(crate) fn machine_digest(desc: &MachineDescription) -> [u8; 32] {
    desc.snapshot_digest()
}

/// A PCI function and its snapshot view, the same device behind both.
type SharedFunction = Arc<Mutex<dyn vmlab_hv_devices::PciDevice>>;
type SharedSnapshot = Arc<Mutex<dyn vmlab_hv_devices::PciSnapshot>>;
/// `aa:bb:cc:dd:ee:ff` as six bytes.
pub(crate) fn parse_nic_mac(text: &str) -> Result<[u8; 6], VmmError> {
    let parts: Vec<u8> = text
        .split(':')
        .map(|part| u8::from_str_radix(part, 16))
        .collect::<Result<_, _>>()
        .map_err(|_| VmmError::InvalidMachine(format!("invalid NIC MAC `{text}`")))?;
    parts
        .try_into()
        .map_err(|_| VmmError::InvalidMachine(format!("invalid NIC MAC `{text}`")))
}

fn load_vga_rom(device: DisplayDevice, path: Option<&Path>) -> Result<Option<Vec<u8>>, VmmError> {
    let path = match (device, path) {
        (_, Some(path)) => path,
        (
            DisplayDevice::VmwareSvga
            | DisplayDevice::VirtioGpu
            | DisplayDevice::Bcm2835Fb
            | DisplayDevice::AppleBootFb,
            None,
        ) => {
            return Ok(None);
        }
        (DisplayDevice::StdVga, None) => Path::new("/usr/share/qemu/vgabios-stdvga.bin"),
        (DisplayDevice::CirrusVga, None) => Path::new("/usr/share/qemu/vgabios-cirrus.bin"),
        (DisplayDevice::VirtioVga, None) => Path::new("/usr/share/qemu/vgabios-virtio.bin"),
    };
    std::fs::read(path)
        .map(Some)
        .map_err(|e| VmmError::Other(format!("reading VGA ROM {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    #[test]
    fn vmware_svga_without_a_rom_has_no_expansion_bar_and_can_reset() {
        use vmlab_hv_devices::display::{ROM_BAR, StandardVga};
        use vmlab_hv_devices::{PciDevice, Resettable};

        let rom = load_vga_rom(DisplayDevice::VmwareSvga, None).unwrap();
        assert!(rom.is_none());
        let mut device = StandardVga::new_vmware("vga", rom.as_deref()).unwrap();
        assert_eq!(device.pci_identity(), 0x0405_15ad);
        assert!(device.bars().iter().all(|bar| bar.index != ROM_BAR));
        device.config_write(0x30 / 4, 0, &u32::MAX.to_le_bytes());
        assert_eq!(device.config_read(0x30 / 4), 0);
        device.reset().unwrap();
        assert_eq!(device.pci_identity(), 0x0405_15ad);
        assert!(device.bars().iter().all(|bar| bar.index != ROM_BAR));
    }

    #[test]
    fn vmware_svga_loads_an_explicit_rom() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("vmware.bin");
        assert!(load_vga_rom(DisplayDevice::VmwareSvga, Some(&path)).is_err());
        let rom = [0x55, 0xaa, 1];
        std::fs::write(&path, rom).unwrap();
        assert_eq!(
            load_vga_rom(DisplayDevice::VmwareSvga, Some(&path)).unwrap(),
            Some(rom.to_vec())
        );
    }

    #[test]
    fn fw_cfg_validates_and_loads_immutable_launch_inputs() {
        use vmlab_hv_proto::machine::{FwCfgFile, FwCfgSource};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("splash.jpg");
        std::fs::write(&path, b"launch bytes").unwrap();
        let mut machine = desc();
        machine.fw_cfg = vec![
            FwCfgFile {
                name: "bootsplash.jpg".into(),
                source: FwCfgSource::File { path: path.clone() },
            },
            FwCfgFile {
                name: "opt/vmlab/gop-width".into(),
                source: FwCfgSource::Inline {
                    bytes: b"1024".to_vec(),
                },
            },
        ];
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("firmware boot")
        );
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: path.clone(),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        validate_fw_cfg(&machine).unwrap();
        let mem =
            vmlab_hv_devices::GuestMemory::from_ranges(&[(Default::default(), 0x10000)]).unwrap();
        let mut device = vmlab_hv_firmware::FwCfg::new(mem.clone());
        add_fw_cfg_files(&mut device, &machine).unwrap();
        use vmlab_hv_devices::Snapshot;
        let saved = device.save_state().unwrap();
        std::fs::write(&path, b"edited bytes").unwrap();
        device.restore_state(&saved).unwrap();
        assert_eq!(
            device.file("bootsplash.jpg"),
            Some(b"launch bytes".as_slice())
        );
        assert_eq!(device.file("opt/vmlab/gop-width"), Some(b"1024".as_slice()));
        let mut changed = vmlab_hv_firmware::FwCfg::new(mem);
        add_fw_cfg_files(&mut changed, &machine).unwrap();
        assert!(changed.restore_state(&saved).is_err());
        machine.fw_cfg[1].name = "bootsplash.jpg".into();
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("duplicate")
        );
        machine.fw_cfg[1].name = "etc/smi/features-ok".into();
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("reserved")
        );
        machine.fw_cfg[1].name = "x".repeat(56);
        assert!(validate_fw_cfg(&machine).is_err());
        machine.fw_cfg.pop();
        std::fs::remove_file(&path).unwrap();
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("splash.jpg")
        );
        std::fs::create_dir(&path).unwrap();
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("regular host file")
        );
        std::fs::remove_dir(&path).unwrap();
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(u32::MAX as u64 + 1).unwrap();
        assert!(
            validate_fw_cfg(&machine)
                .unwrap_err()
                .to_string()
                .contains("u32 length")
        );
    }

    #[test]
    fn vfio_requires_q35_unique_host_and_unoccupied_guest_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let mut machine = desc();
        machine.vfio.push(vmlab_hv_proto::machine::VfioDevice {
            host: "0000:65:00.0".into(),
            pci: PciAddress {
                bus: 0,
                device: 6,
                function: 0,
            },
        });
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("machine=q35")
        );
        machine.machine = Machine::Q35;
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: tiny_bzimage(dir.path()),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        validate(&machine).unwrap();
        machine.vfio.push(machine.vfio[0].clone());
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("duplicate VFIO host")
        );
        machine.vfio[1].host = "0000:65:00.1".into();
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("duplicate PCI address")
        );
        // Another function of the card shares its guest slot.
        machine.vfio[1].pci.function = 1;
        validate(&machine).unwrap();
        machine.vfio.pop();
        machine.vfio[0].pci.device = 31;
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("reserved for the chipset")
        );
    }
    /// The window device of the apps console sits beside a virgl or Venus
    /// display, where the monitor device does not (apps console AC4, K8),
    /// and it is part of the machine an online snapshot restores against.
    #[test]
    fn the_window_device_takes_any_display_and_is_in_the_snapshot_digest() {
        let dir = tempfile::tempdir().unwrap();
        let mut machine = desc();
        machine.machine = Machine::Q35;
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: tiny_bzimage(dir.path()),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        let at = |device| PciAddress {
            bus: 0,
            device,
            function: 0,
        };
        machine.window_display = Some(vmlab_hv_proto::machine::WindowDisplay {
            pci: at(6),
            memory_bytes: 256 << 20,
            slots: 32,
        });
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("window_display requires q35, a display")
        );
        let without = {
            let mut m = machine.clone();
            m.window_display = None;
            m
        };
        for gpu in [serde_json::Value::Null, "virgl".into(), "venus".into()] {
            let render_node = if gpu.is_null() {
                serde_json::Value::Null
            } else {
                "/dev/dri/renderD130".into()
            };
            machine.display = Some(
                serde_json::from_value(serde_json::json!({
                    "device": "virtio-vga", "gpu": gpu, "render_node": render_node,
                    "pci": {"bus": 0, "device": 4, "function": 0}, "rom": null,
                }))
                .unwrap(),
            );
            validate(&machine).unwrap_or_else(|e| panic!("{gpu}: {e}"));
            // The monitor device still refuses an accelerated display.
            if !gpu.is_null() {
                let mut monitor = machine.clone();
                monitor.virtual_display = Some(vmlab_hv_proto::machine::VirtualDisplay {
                    pci: at(5),
                    memory_bytes: 128 << 20,
                });
                assert!(
                    validate(&monitor)
                        .unwrap_err()
                        .to_string()
                        .contains("no virgl/Venus")
                );
            }
        }
        let mut both = machine.clone();
        both.display.as_mut().unwrap().gpu = None;
        both.display.as_mut().unwrap().render_node = None;
        both.virtual_display = Some(vmlab_hv_proto::machine::VirtualDisplay {
            pci: at(5),
            memory_bytes: 128 << 20,
        });
        validate(&both).unwrap();
        // A snapshot taken without the device does not restore with it.
        let mut plain = without.clone();
        plain.display = machine.display.clone();
        assert_ne!(machine_digest(&plain), machine_digest(&machine));
        machine.window_display.as_mut().unwrap().slots = 1;
        validate(&machine).unwrap();
        machine.window_display.as_mut().unwrap().slots = 33;
        assert!(validate(&machine).is_err());
    }

    #[test]
    fn tablet_serial_uses_the_explicit_controller_address() {
        assert_eq!(
            super::hid_serial(
                vmlab_hv_proto::machine::PciAddress {
                    bus: 0,
                    device: 5,
                    function: 0,
                },
                28754,
                1
            ),
            "28754-0000:00:05.0-1"
        );
        assert_eq!(
            super::hid_serial(
                vmlab_hv_proto::machine::PciAddress {
                    bus: 0,
                    device: 26,
                    function: 2,
                },
                28754,
                1
            ),
            "28754-0000:00:1a.2-1"
        );
    }
    use super::*;
    use vmlab_hv_proto::machine::{Boot, Disk, DiskFormat, MachineDescription};

    /// A snapshot taken under one PIT tick policy restores under the other:
    /// the policy is not in the digest a restore compares.
    #[test]
    fn pit_tick_policy_is_outside_the_snapshot_digest() {
        let mut machine = desc();
        let replay = machine_digest(&machine);
        machine.pit_ticks = vmlab_hv_proto::machine::PitTicks::Discard;
        assert_eq!(machine_digest(&machine), replay);
        machine.vcpus += 1;
        assert_ne!(machine_digest(&machine), replay);
    }

    #[test]
    fn ksm_marks_only_eligible_guest_regions_and_preserves_snapshot_identity() {
        use vmlab_hv_proto::machine::{AppleBoard, FsShare, VfioDevice};

        let check = |machine: &MachineDescription, expected: bool| {
            let ram = GuestRam::for_machine(MemLayout::q35(8).unwrap(), machine).unwrap();
            crate::memory::assert_mapping_flag(&ram, "mg", expected);
        };
        let mut machine = desc();
        machine.machine = Machine::Q35;
        check(&machine, false);
        let digest = machine_digest(&machine);
        machine.ksm = true;
        assert_eq!(digest, machine_digest(&machine));
        check(&machine, true);
        assert!(machine.ksm_warning().is_none());
        machine.vfio.push(VfioDevice {
            host: "0000:65:00.0".into(),
            pci: PciAddress {
                bus: 0,
                device: 6,
                function: 0,
            },
        });
        check(&machine, false);
        let warning = machine.ksm_warning().unwrap();
        assert!(warning.contains("test") && warning.contains("VFIO"));
        machine.vfio.clear();
        machine.shares.push(FsShare {
            pci: None,
            tag: "data".into(),
            socket: None,
            path: Some("/data".into()),
            read_only: true,
        });
        for model in [
            Machine::Q35,
            Machine::Microvm,
            Machine::Pc,
            Machine::Apple(AppleBoard::J274),
        ] {
            machine.machine = model;
            check(&machine, false);
            let warning = machine.ksm_warning().unwrap();
            assert!(warning.contains("test") && warning.contains("memfd"));
        }
        machine.machine = Machine::Virt;
        check(&machine, true);
        machine.machine = Machine::Pc;
        machine.ksm = false;
        assert!(machine.ksm_warning().is_none());
    }

    fn desc() -> MachineDescription {
        MachineDescription {
            virtual_display: None,
            window_display: None,
            fw_cfg: vec![],
            exit_on_reset: false,
            ksm: false,
            vfio: vec![],
            machine: Default::default(),
            cpu: Default::default(),
            gic: None,
            dcp_callbacks: Vec::new(),
            cpu_model: None,
            invtsc: false,
            tsc_khz: None,
            vmware_cpuid_freq: false,
            msr_policy: Default::default(),
            applesmc: None,
            usb_keyboard: false,
            smbios_type2: false,
            pit_ticks: Default::default(),
            floppy: None,
            balloon: None,
            apple_dcp_endpoints: Vec::new(),
            apple_typec_host: None,
            apple_usb2_phy_gate: false,
            apple_usb2_repeater_gate: false,
            apple_pmp_clpc_name: None,
            apple_dcp_interface: None,
            apple_sep_state: None,
            apple_sep_session: None,
            template_stores: Vec::new(),
            guest_files: None,
            serial_log_port: Default::default(),
            hyperv: vec![],
            display: None,
            tablet: None,
            usb: None,
            tpm: None,
            console_pci: None,
            ahci_pci: None,
            name: "test".into(),
            arch: Arch::X86_64,
            accel: Accel::Kvm,
            vcpus: 1,
            memory_mib: 256,
            boot: Boot::Kernel {
                kernel: "/kernel".into(),
                initrd: None,
                cmdline: "console=ttyS0".into(),
                dtb: None,
            },
            disks: vec![],
            nics: vec![],
            serial_log: "/tmp/serial.log".into(),
            ports: vec![],
            shares: vec![],
            audio: None,
            rtc_base: None,
        }
    }

    /// Card #2915: the CLPC's PMP device name is refused off macOS on the
    /// apple machine, and the error says that it is set and never shows
    /// it. "ZZZ" is a placeholder of ours, not the real name.
    #[test]
    fn the_pmp_clpc_name_is_refused_off_the_macos_boot_of_an_apple_machine() {
        use vmlab_hv_proto::machine::{AppleBoard, ApplePmpName};
        let mut machine = desc();
        machine.apple_pmp_clpc_name = Some(ApplePmpName::new("ZZZ"));
        for board in [Machine::Microvm, Machine::Apple(AppleBoard::J274)] {
            machine.machine = board;
            let error = validate(&machine).unwrap_err().to_string();
            assert!(
                error.contains("apple_pmp_clpc_name is set") && !error.contains("ZZZ"),
                "{error}"
            );
        }
    }

    /// Card #3267: so is the value of the display firmware. The number is a
    /// placeholder of ours.
    #[test]
    fn the_dcp_interface_is_refused_off_the_macos_boot_of_an_apple_machine() {
        use vmlab_hv_proto::machine::{AppleBoard, AppleDcpInterface};
        let mut machine = desc();
        machine.apple_dcp_interface = Some(AppleDcpInterface::new("12345678"));
        for board in [Machine::Microvm, Machine::Apple(AppleBoard::J274)] {
            machine.machine = board;
            let error = validate(&machine).unwrap_err().to_string();
            assert!(
                error.contains("apple_dcp_interface is set") && !error.contains("12345678"),
                "{error}"
            );
        }
    }

    /// Card #3678: so is the file of the key bags.
    #[test]
    fn the_sep_state_is_refused_off_the_macos_boot_of_an_apple_machine() {
        let mut machine = desc();
        machine.apple_sep_state = Some("sep-state.json".into());
        for board in [
            Machine::Microvm,
            Machine::Apple(vmlab_hv_proto::machine::AppleBoard::J274),
        ] {
            machine.machine = board;
            let error = validate(&machine).unwrap_err().to_string();
            assert!(error.contains("apple_sep_state is set"), "{error}");
        }
        // Card #3694: and the data for a session is of no use without it.
        machine.apple_sep_state = None;
        machine.apple_sep_session = Some("sep-session".into());
        let error = validate(&machine).unwrap_err().to_string();
        assert!(error.contains("needs apple_sep_state"), "{error}");
    }

    /// The virtio-balloon of card #2293: microvm places it, q35 and pc
    /// need its address, and VFIO passthrough refuses it by name.
    #[test]
    fn a_balloon_is_validated_on_the_kvm_machines() {
        use vmlab_hv_proto::machine::{Balloon, PciAddress, VfioDevice};
        let error = |machine: &MachineDescription| validate(machine).unwrap_err().to_string();
        let at = PciAddress {
            bus: 0,
            device: 6,
            function: 0,
        };
        let mut machine = desc();
        machine.balloon = Some(Balloon {
            pci: None,
            target_mib: Some(128),
        });
        // A microvm takes it; the only error left is the missing kernel.
        assert!(
            error(&machine).contains("does not exist"),
            "{}",
            error(&machine)
        );
        machine.balloon = Some(Balloon {
            pci: None,
            target_mib: Some(512),
        });
        assert!(error(&machine).contains("`balloon` target_mib is more than memory_mib"));
        machine.balloon = Some(Balloon {
            pci: Some(at),
            target_mib: None,
        });
        assert!(error(&machine).contains("explicit PCI addresses require machine=q35"));

        let mut q35 = desc();
        q35.machine = Machine::Q35;
        q35.boot = serde_json::from_value(serde_json::json!({
            "kind": "firmware", "firmware": "seabios", "code": "/no/bios.bin"
        }))
        .unwrap();
        q35.balloon = Some(Balloon {
            pci: None,
            target_mib: None,
        });
        assert!(error(&q35).contains("q35 balloon requires an explicit PCI address"));
        q35.balloon = Some(Balloon {
            pci: Some(at),
            target_mib: None,
        });
        assert!(error(&q35).contains("does not exist"), "{}", error(&q35));
        q35.vfio = vec![VfioDevice {
            host: "0000:01:00.0".into(),
            pci: PciAddress {
                bus: 0,
                device: 7,
                function: 0,
            },
        }];
        assert!(
            error(&q35).contains("`balloon` cannot run with VFIO passthrough"),
            "{}",
            error(&q35)
        );
    }

    /// The target the description gives is the balloon's `num_pages`.
    #[test]
    fn the_balloon_asks_for_the_memory_above_its_target() {
        use vmlab_hv_devices::PciDevice as _;
        let mem =
            vmlab_hv_devices::GuestMemory::from_ranges(&[(vm_memory::GuestAddress(0), 1 << 20)])
                .unwrap();
        let wiring = || crate::factory::PciWiring {
            msi: Arc::new(NoMsi),
            intx: None,
            transitional: false,
            msix_vectors: 5,
            doorbells: None,
        };
        let balloon = |target_mib| vmlab_hv_proto::machine::Balloon {
            pci: None,
            target_mib,
        };
        let pages = |node: &Arc<Mutex<vmlab_hv_devices::virtio::pci::VirtioPciDevice>>| {
            let mut word = [0u8; 4];
            node.lock().device().read_config(0, &mut word);
            u32::from_le_bytes(word)
        };
        let node = super::build_balloon(1024, balloon(Some(768)), &mem, wiring());
        assert_eq!(pages(&node), 256 << 8);
        // A virtio device: vendor 0x1af4, modern id 0x1040 + 5.
        assert_eq!(node.lock().config_read(0), 0x1045_1af4);
        let node = super::build_balloon(1024, balloon(None), &mem, wiring());
        assert_eq!(pages(&node), 0);
    }

    struct NoMsi;

    impl vmlab_hv_devices::MsiSink for NoMsi {
        fn signal(&self, _: vmlab_hv_devices::MsiMessage) {}
    }

    #[test]
    fn gpu_configuration_requires_virtio_vga_and_a_render_node() {
        let mut machine = desc();
        machine.display = Some(
            serde_json::from_value(serde_json::json!({
                "device": "std-vga", "gpu": "virgl", "render_node": "/dev/dri/renderD130",
                "pci": {"bus": 0, "device": 4, "function": 0}, "rom": null,
            }))
            .unwrap(),
        );
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("requires virtio-vga")
        );
        let display = machine.display.as_mut().unwrap();
        display.device = vmlab_hv_proto::machine::DisplayDevice::VirtioVga;
        display.render_node = None;
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("specified together")
        );
        let display = machine.display.as_mut().unwrap();
        display.gpu = None;
        display.render_node = Some("/dev/dri/renderD130".into());
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("specified together")
        );
    }

    /// `render_device` is the host device of the apple machine's `agx`
    /// (card GZ11b of phase asahi): an x86 machine refuses it.
    #[test]
    fn the_software_render_device_is_refused_by_the_x86_machines() {
        let mut machine = desc();
        machine.display = Some(
            serde_json::from_value(serde_json::json!({
                "device": "virtio-vga", "gpu": "virgl", "render_device": "software",
                "pci": {"bus": 0, "device": 4, "function": 0}, "rom": null,
            }))
            .unwrap(),
        );
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("render_device is the host device of the apple machine")
        );
    }

    /// `agx` is the GPU of the Apple M1 (card GZ2 of phase asahi): an x86
    /// machine refuses it, also on virtio-vga with a render node.
    #[test]
    fn the_agx_gpu_is_refused_by_the_x86_machines() {
        let mut machine = desc();
        machine.display = Some(
            serde_json::from_value(serde_json::json!({
                "device": "virtio-vga", "gpu": "agx", "render_node": "/dev/dri/renderD129",
                "pci": {"bus": 0, "device": 4, "function": 0}, "rom": null,
            }))
            .unwrap(),
        );
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("gpu agx is the GPU of the apple machine")
        );
    }

    #[test]
    fn gpu_vram_is_validated_and_part_of_snapshot_identity() {
        let mut machine = desc();
        machine.display = Some(
            serde_json::from_value(serde_json::json!({
                "device": "virtio-vga", "gpu": "venus", "render_node": "/dev/dri/renderD130",
                "pci": {"bus": 0, "device": 4, "function": 0}, "rom": null,
            }))
            .unwrap(),
        );
        let original = machine_digest(&machine);
        machine.display.as_mut().unwrap().vram_bytes = 16 << 30;
        let selected = machine_digest(&machine);
        assert_ne!(original, selected);
        let bytes = crate::snapshot::format::encode_header_sections(
            crate::snapshot::format::RUN_PAUSED,
            "test",
            &original,
            &[],
        );
        let (header, _) = crate::snapshot::format::decode_header(&bytes).unwrap();
        assert_ne!(header.digest, selected);
        for size in [0, 128 << 20, 3 << 30, 512 << 30] {
            machine.display.as_mut().unwrap().vram_bytes = size;
            assert!(
                validate(&machine)
                    .unwrap_err()
                    .to_string()
                    .contains("vram_bytes")
            );
        }
        let display = machine.display.as_mut().unwrap();
        display.vram_bytes = 16 << 30;
        display.gpu = None;
        display.render_node = None;
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("requires GPU acceleration")
        );
    }

    #[test]
    fn microvm_rejects_q35_devices_before_building() {
        let mut machine = desc();
        machine.ahci_pci = Some(PciAddress {
            bus: 0,
            device: 31,
            function: 2,
        });
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("machine=q35")
        );
        machine.ahci_pci = None;
        machine.disks.push(Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: DiskBus::Ahci,
            port: Some(0),
            cdrom: false,
            id: "disk0".into(),
            path: Some("/disk".into()),
            format: DiskFormat::Raw,
            read_only: false,
            vmstate: false,
            synced_by_maker: false,
        });
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("machine=q35")
        );
    }

    #[test]
    fn only_ahci_cdroms_can_omit_the_image_path() {
        let dir = tempfile::tempdir().unwrap();
        let mut machine = desc();
        machine.machine = Machine::Q35;
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: tiny_bzimage(dir.path()),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        machine.ahci_pci = Some(PciAddress {
            bus: 0,
            device: 31,
            function: 2,
        });
        machine.disks.push(Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: DiskBus::Ahci,
            port: Some(2),
            cdrom: true,
            id: "cdrom0".into(),
            path: None,
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        });
        validate(&machine).unwrap();
        machine.disks[0].cdrom = false;
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("requires an image path")
        );
        machine.disks[0].cdrom = true;
        machine.disks[0].vmstate = true;
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("requires an image path")
        );
    }

    #[test]
    fn rejects_unsupported_arch_and_accel() {
        let mut d = desc();
        d.arch = Arch::Riscv64;
        let err = validate(&d).unwrap_err().to_string();
        assert!(err.contains("riscv64 requires machine=virt"), "{err}");

        // An aarch64 machine is the `virt` machine, checked by its module.
        let mut d = desc();
        d.arch = Arch::Aarch64;
        let err = validate(&d).unwrap_err().to_string();
        assert!(err.contains("virt"), "{err}");

        let mut d = desc();
        d.accel = Accel::Tcg;
        let err = validate(&d).unwrap_err().to_string();
        assert!(err.contains("KVM"), "{err}");
    }

    #[test]
    fn rejects_zero_vcpus_and_bad_memory() {
        let mut d = desc();
        d.vcpus = 0;
        assert!(validate(&d).unwrap_err().to_string().contains("vcpus"));

        let mut d = desc();
        d.memory_mib = 1;
        assert!(validate(&d).unwrap_err().to_string().contains("memory"));
    }

    #[test]
    fn rejects_missing_kernel_naming_the_path() {
        let err = validate(&desc()).unwrap_err().to_string();
        assert!(err.contains("/kernel"), "{err}");
    }

    #[test]
    fn audio_is_a_q35_hda_at_00_1b_0() {
        use vmlab_hv_proto::machine::{Audio, AudioDevice};

        fn section(device: AudioDevice, pci: Option<PciAddress>) -> Audio {
            Audio {
                pci,
                device,
                microphone: true,
                node_name: "vmlab.lab.machine".into(),
                node_description: "a machine".into(),
            }
        }
        const HDA_SLOT: PciAddress = PciAddress {
            bus: 0,
            device: 0x1b,
            function: 0,
        };

        // The microvm keeps phase 1's shape: no audio at all.
        let mut machine = desc();
        machine.audio = Some(section(AudioDevice::Hda, None));
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("machine=q35")
        );

        // q35 wants an explicit address, HDA exactly at ICH9's 00:1b.0 (D11).
        let dir = tempfile::tempdir().unwrap();
        let mut machine = desc();
        machine.machine = Machine::Q35;
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: tiny_bzimage(dir.path()),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        machine.audio = Some(section(AudioDevice::Hda, None));
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("00:1b.0"),
            "an address-less audio section must name the fixed slot"
        );
        machine.audio = Some(section(
            AudioDevice::Hda,
            Some(PciAddress {
                bus: 0,
                device: 5,
                function: 0,
            }),
        ));
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("00:1b.0")
        );
        machine.audio = Some(section(AudioDevice::Hda, Some(HDA_SLOT)));
        validate(&machine).unwrap();

        // virtio-snd landed: a plain virtio function that takes the
        // address the description names, like a NIC.
        machine.audio = Some(section(AudioDevice::Usb, None));
        let error = super::validate(&machine).unwrap_err().to_string();
        assert!(error.contains("Apple M1"), "{error}");
        machine.audio = Some(section(AudioDevice::VirtioSnd, None));
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("requires an explicit PCI address")
        );
        let slot = PciAddress {
            bus: 0,
            device: 5,
            function: 0,
        };
        machine.audio = Some(section(AudioDevice::VirtioSnd, Some(slot)));
        validate(&machine).unwrap();
        // It may not take a chipset slot, and the microvm still has none
        // of this.
        machine.audio = Some(section(
            AudioDevice::VirtioSnd,
            Some(PciAddress {
                bus: 0,
                device: 31,
                function: 3,
            }),
        ));
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("reserved for the chipset")
        );
        let mut microvm = desc();
        microvm.audio = Some(section(AudioDevice::VirtioSnd, Some(slot)));
        assert!(validate(&microvm).is_err());
    }

    /// The smallest bzImage `linux-loader` accepts.
    fn tiny_bzimage(dir: &std::path::Path) -> std::path::PathBuf {
        let mut image = vec![0u8; 0x4000];
        image[0x1FE] = 0x55;
        image[0x1FF] = 0xAA;
        image[0x202..0x206].copy_from_slice(b"HdrS");
        image[0x206..0x208].copy_from_slice(&0x0208u16.to_le_bytes());
        image[0x211] = 0x01; // LOADED_HIGH
        image[0x1F1] = 4; // setup_sects
        image[0x214..0x218].copy_from_slice(&0x20_0000u32.to_le_bytes());
        let path = dir.join("vmlinuz");
        std::fs::write(&path, image).unwrap();
        path
    }

    #[test]
    #[cfg_attr(vmlab_ci_no_kvm, ignore = "requires KVM and/or local guest assets")]
    fn build_fails_clearly_when_devices_are_missing() {
        // /dev/kvm is needed; without it the device error cannot be reached.
        if !std::path::Path::new("/dev/kvm").exists() {
            eprintln!("skipping: /dev/kvm is not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut d = desc();
        d.boot = Boot::Kernel {
            kernel: dir.path().join("broken-vmlinuz"),
            initrd: None,
            cmdline: String::new(),
            dtb: None,
        };
        d.serial_log = dir.path().join("serial.log");
        std::fs::write(dir.path().join("broken-vmlinuz"), b"not a bzImage").unwrap();
        d.disks = vec![Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: Default::default(),
            port: None,
            cdrom: false,
            id: "rootfs".into(),
            path: Some("/disk.raw".into()),
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        }];
        // The kernel is not a bzImage, so the failure names the kernel
        // before the missing device models are reached.
        let Err(err) = build(&d, &crate::factory::NoDevices, true) else {
            panic!("a non-bzImage kernel must fail the build");
        };
        let err = err.to_string();
        assert!(err.contains("bzImage"), "{err}");

        // With a loadable kernel and no disks the serial device is the first
        // thing asked of the factory: the failure names COM1, not a panic.
        d.disks.clear();
        d.boot = Boot::Kernel {
            kernel: tiny_bzimage(dir.path()),
            initrd: None,
            cmdline: String::new(),
            dtb: None,
        };
        let Err(err) = build(&d, &crate::factory::NoDevices, true) else {
            panic!("building without device models must fail");
        };
        let err = err.to_string();
        assert!(err.contains("serial") && err.contains("COM1"), "{err}");
    }
    /// T1 and T2 of `docs/plans/machine-install/DESIGN.md`: the stores that
    /// the description names are protected before the first disk is opened.
    #[test]
    fn a_disk_in_a_template_store_of_the_description_has_its_rules() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("store");
        let version = store.join("x86_64/t/1");
        std::fs::create_dir_all(&version).unwrap();
        let secret = dir.path().join("secret");
        std::fs::write(&secret, [7; 512]).unwrap();
        let (base, clone) = (version.join("disk.qcow2"), dir.path().join("clone.qcow2"));
        std::os::unix::fs::symlink(&secret, &base).unwrap();
        vmlab_disk::ops::create_qcow2(&clone, 512, Some(&base), Some("raw")).unwrap();
        let disk = Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: Default::default(),
            port: None,
            cdrom: false,
            id: "disk0".into(),
            path: Some(clone),
            format: DiskFormat::Qcow2,
            read_only: false,
            vmstate: false,
            synced_by_maker: false,
        };
        crate::factory::open_image(&disk).unwrap();

        let mut d = desc();
        d.template_stores = vec![store];
        d.boot = Boot::Kernel {
            kernel: dir.path().join("none"),
            initrd: None,
            cmdline: String::new(),
            dtb: None,
        };
        build(&d, &crate::factory::NoDevices, true).err().unwrap();
        let why = crate::factory::open_image(&disk).err().unwrap();
        assert!(why.to_string().contains("is a link"), "{why}");
    }

    #[test]
    fn usb_and_tablet_must_share_one_controller() {
        let dir = tempfile::tempdir().unwrap();
        let mut machine = desc();
        machine.machine = Machine::Q35;
        machine.boot = Boot::Firmware {
            firmware: FirmwareKind::Seabios,
            boot_menu: false,
            code: tiny_bzimage(dir.path()),
            vars: None,
            secure_boot: false,
            bootorder: vec![],
            sbi: None,
        };
        machine.tablet = Some(PciAddress {
            bus: 0,
            device: 5,
            function: 0,
        });
        machine.usb = Some(PciAddress {
            bus: 0,
            device: 6,
            function: 0,
        });
        assert!(
            validate(&machine)
                .unwrap_err()
                .to_string()
                .contains("one xHCI controller")
        );
        machine.usb = machine.tablet;
        validate(&machine).unwrap();
    }
}
