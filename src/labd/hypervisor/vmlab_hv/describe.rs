//! The launch `vmlab-hv` reads: a [`MachineDescription`] composed from the
//! typed launch (ADR-0020). Pure, so the shape is pinned by tests rather
//! than by booting.
//!
//! A container's guest side is the one QEMU's micro-VM argv served before
//! QEMU was removed (phase 3d C16) — `guest/cinit` finds its rootfs and
//! scratch disk by the virtio-blk order and the kernel command line, and its
//! two channels by port name — so [`container`] keeps that device order. A
//! VM's guest is a template that may have been built under QEMU, which has
//! to find the same hardware at the same addresses (HV-D30), so [`vm`]
//! places every PCI device in the slot QEMU's q35, pc or `virt` gave the
//! same machine.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use vmlab_disk::shared;
use vmlab_hv_proto::MachineDescription;
use vmlab_hv_proto::machine::{
    Accel, AppleDcpEndpoint, AppleSmc, Arch, Audio, AudioDevice, Boot, ComPort, CpuPolicy, Disk,
    DiskBus, DiskFormat, Display, DisplayDevice, FirmwareKind, FsShare, FwCfgFile, FwCfgSource,
    GpuMode, HyperV, Machine, MsrPolicy, Nic, NicAttachment, NicModel, PciAddress, PitTicks,
    SerialPort, SerialTransport, Tpm, VfioDevice, VirtualDisplay, WindowDisplay,
};
use vmlab_hv_proto::machine::{AppleMonitors, AppleRootRamDisk};

use crate::config::model::GpuMode as VmGpuMode;

use crate::profiles::AgentTransport;
use crate::qemu::container::{ContainerVmPaths, kernel_cmdline};
use crate::qemu::{NicBackend, ResolvedContainer, ResolvedVm, VmPaths};

/// vmlab-hv's name for the macos profile's CPU: `Skylake-Client-v4` with
/// that profile's edits (-hle, -rtm, vendor, kvm), from the captured CPUID.
const MACOS_HV_CPU_MODEL: &str = "Skylake-Client-v4";

/// The window slots of a VM's window device (apps console U1): 15 windows
/// of 1920x1080 fit the default 256MiB.
pub(crate) const WINDOW_DEVICE_SLOTS: u32 = 32;

/// The disk whose snapshot carries RAM and device state: the scratch disk,
/// the container's only writable one, as under QEMU.
pub(crate) const VMSTATE_DISK: &str = "scratch";

/// The disk a VM's snapshots carry RAM and device state on: its primary,
/// as QMP `snapshot-save` is asked to under QEMU (§7.3).
pub(crate) const VM_VMSTATE_DISK: &str = "disk0";

/// The disk id of a VM's first CD-ROM, `cdroms[0]`, which is its install
/// CD-ROM when it has one: the drive `eject_cdrom()` empties through the
/// control protocol's `eject_media`.
pub(crate) const INSTALL_CDROM_ID: &str = "cd0";

/// The ports of the AHCI function that holds the CD-ROMs of an aarch64 VM.
const VIRT_AHCI_PORTS: usize = 6;

/// The host files a VM's description names beyond its own disks: firmware
/// and option ROMs, found by [`super::HostRoms::probe`] — a host probe, so
/// [`vm`] stays a function of what it is handed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HostRoms {
    /// SeaBIOS (`bios-256k.bin`).
    pub seabios: Option<PathBuf>,
    /// SeaVGABIOS for std VGA (`vgabios-stdvga.bin`).
    pub vgabios_std: Option<PathBuf>,
    /// SeaVGABIOS for virtio-vga (`vgabios-virtio.bin`).
    pub vgabios_virtio: Option<PathBuf>,
    /// SeaVGABIOS for the legacy Cirrus adapter.
    pub vgabios_cirrus: Option<PathBuf>,
    /// vmlab-hv's reproducible iPXE build for `1af4:1000` (HV phase-2 D16).
    /// Absent leaves the NICs without an option ROM — no network boot, which
    /// a disk-booting template never asks for.
    pub ipxe_virtio: Option<PathBuf>,
    /// The same build for a VM on OVMF: the combined legacy and EFI image
    /// (`virtio-net.rom`), as QEMU's `efi-virtio.rom` is, else the EFI one.
    pub ipxe_virtio_efi: Option<PathBuf>,
}

/// The QEMU `-rtc base=` form the resolver writes — UTC without a zone — as
/// the RFC 3339 instant the description wants.
fn rtc_base(kind: &str, name: &str, base: &Option<String>) -> Result<Option<String>> {
    match base {
        None => Ok(None),
        Some(base) if base == "localtime" => Ok(Some(base.clone())),
        Some(base) => match chrono::NaiveDateTime::parse_from_str(base, "%Y-%m-%dT%H:%M:%S") {
            Ok(at) => Ok(Some(
                at.and_utc()
                    .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            )),
            Err(_) => bail!(
                "{kind} \"{name}\": clock base `{base}` is not a UTC date-time vmlab-hv can start at"
            ),
        },
    }
}

/// The machine description for one container micro-VM. Refuses what
/// validation refuses too (PRD §22), as the last word before a spawn.
pub(crate) fn container(
    lab: &str,
    resolved: &ResolvedContainer,
    paths: &ContainerVmPaths,
) -> Result<MachineDescription> {
    if resolved.arch != "x86_64" {
        bail!(
            "container \"{}\": vmlab-hv runs x86_64 only so far, and this is {} (PRD §22)",
            resolved.name,
            resolved.arch
        );
    }
    let rtc_base = rtc_base("container", &resolved.name, &resolved.rtc_base)?;
    let disk = |id: &str, path: &Path, format, read_only, vmstate| Disk {
        pci: None,
        bus: DiskBus::Virtio,
        port: None,
        channel: None,
        unit: None,
        cdrom: false,
        id: id.into(),
        path: Some(path.to_path_buf()),
        format,
        read_only,
        vmstate,
        synced_by_maker: false,
    };
    Ok(MachineDescription {
        virtual_display: None,
        window_display: None,
        fw_cfg: Vec::new(),
        // A guest reset happens in place, as under QEMU.
        exit_on_reset: false,
        ksm: false,
        machine: Machine::Microvm,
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
        cpu: CpuPolicy::Host,
        hyperv: Vec::new(),
        display: None,
        tablet: None,
        tpm: None,
        console_pci: None,
        ahci_pci: None,
        // The marker `kill_lab_orphans` knows a QEMU by, so the process
        // title and logs name the lab and machine the same way.
        name: format!("vmlab:{lab}/{}", resolved.name),
        arch: Arch::X86_64,
        accel: Accel::Kvm,
        vcpus: resolved.cpus,
        memory_mib: resolved.memory >> 20,
        boot: Boot::Kernel {
            kernel: paths.kernel.clone(),
            initrd: Some(paths.initrd.clone()),
            cmdline: kernel_cmdline(&resolved.arch),
            dtb: None,
        },
        // vda then vdb: the order `vmlab.root=`/`vmlab.scratch=` name.
        disks: vec![
            disk("rootfs", &paths.rootfs_image, DiskFormat::Raw, true, false),
            disk(
                VMSTATE_DISK,
                &paths.scratch_disk,
                DiskFormat::Qcow2,
                false,
                true,
            ),
        ],
        nics: paths
            .nics
            .iter()
            .map(|(mac, socket, mtu)| Nic {
                model: NicModel::Virtio,
                rom: None,
                pci: None,
                mac: mac.to_string(),
                mtu: *mtu,
                attachment: NicAttachment::StreamVnet {
                    socket: socket.clone(),
                    queue_pairs: crate::net::framing::queue_pairs(resolved.cpus),
                },
            })
            .collect(),
        serial_log: paths.serial_log.clone(),
        serial_log_port: ComPort::Com1,
        ports: vec![
            SerialPort {
                transport: SerialTransport::Virtio,
                name: "vmlab.ctl.0".into(),
                socket: paths.ctl_sock.clone(),
            },
            SerialPort {
                transport: SerialTransport::Virtio,
                name: vmlab_agent_proto::PORT_NAME.into(),
                socket: paths.agent_sock.clone(),
            },
        ],
        // A container's volumes are the host virtiofsd's, over vhost-user,
        // which is started read-only where a volume is.
        shares: paths
            .volumes
            .iter()
            .map(|(tag, socket)| FsShare {
                pci: None,
                tag: tag.clone(),
                socket: Some(socket.clone()),
                path: None,
                read_only: false,
            })
            .collect(),
        // A container micro-VM has no sound card.
        audio: None,
        vfio: Vec::new(),
        usb: None,
        rtc_base,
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
    })
}

/// q35's HDA function, where real ICH9 places it (HV phase-2 D11).
const HDA: PciAddress = PciAddress {
    bus: 0,
    device: 0x1b,
    function: 0,
};

/// The host audio node a VM's sound card plays into (hv-audio D7):
/// `vmlab.<lab>.<machine>`, which `wpctl status` and pavucontrol list.
pub(crate) fn audio_node_name(lab: &str, machine: &str) -> String {
    format!("vmlab.{lab}.{machine}")
}

/// The sound card a VM with `audio = true` gets (§11): HDA, which Windows
/// and Linux both drive with no guest driver installed. Linux would take
/// virtio-snd once vmlab-hv ships it (hv-audio D2); the pinned vmlab-hv
/// refuses that device, so every guest gets HDA for now.
fn audio(lab: &str, resolved: &ResolvedVm) -> Option<Audio> {
    resolved.audio.then(|| Audio {
        pci: Some(HDA),
        device: AudioDevice::Hda,
        microphone: resolved.microphone,
        node_name: audio_node_name(lab, &resolved.name),
        node_description: format!("vmlab {lab}/{}", resolved.name),
    })
}

/// Bus-zero slots in the order QEMU's q35 hands them out: an unaddressed
/// `-device` takes the lowest free slot, from 1 (the host bridge holds 0,
/// the ICH9 functions 0x1f).
struct Slots(u8);

impl Slots {
    fn next(&mut self) -> PciAddress {
        let at = PciAddress {
            bus: 0,
            device: self.0,
            function: 0,
        };
        self.0 += 1;
        at
    }
}

/// The ICH9 AHCI controller, fixed at 00:1f.2 on q35.
const AHCI: PciAddress = PciAddress {
    bus: 0,
    device: 0x1f,
    function: 2,
};

/// SeaBIOS's device path for a virtio-blk disk at `at` — the `bootorder`
/// entry QEMU writes for a `bootindex`.
/// The fw_cfg file of a VM's own boot logo, which vmlab's EDK2 builds
/// (OVMF, AAVMF, RISCV_VIRT) show in place of the logo compiled into them
/// (card #2888). None without one: the firmware shows its own, and the
/// description stays the one an online snapshot was taken under.
fn boot_logo_fw_cfg(paths: &VmPaths) -> Option<FwCfgFile> {
    paths.boot_logo.as_ref().map(|path| FwCfgFile {
        name: crate::qemu::bootsplash::EDK2_FW_CFG.into(),
        source: FwCfgSource::File { path: path.clone() },
    })
}

fn virtio_boot_path(at: PciAddress) -> String {
    match at.function {
        0 => format!("/pci@i0cf8/scsi@{:x}/disk@0,0", at.device),
        f => format!("/pci@i0cf8/scsi@{:x},{f:x}/disk@0,0", at.device),
    }
}

/// SeaBIOS's device path for the drive on AHCI port `port`.
fn ahci_boot_path(port: u8) -> String {
    format!(
        "/pci@i0cf8/pci8086,2922@{:x},{:x}/drive@{port:x}/disk@0",
        AHCI.device, AHCI.function
    )
}

/// The PIIX3 IDE function at 00:01.1, with two units per channel.
fn ide_boot_path(slot: u8) -> String {
    format!(
        "/pci@i0cf8/ide@1,1/drive@{:x}/disk@{:x}",
        slot / 2,
        slot % 2
    )
}

/// The Hyper-V enlightenments `hyperv = true` gives a VM (§5.2), in QEMU's
/// spelling, which vmlab-hv's names follow: Windows reads its clock from the
/// reference TSC page instead of an emulated timer, and takes fewer exits for
/// interrupts, timers, TLB flushes and IPIs.
const HYPERV_FLAGS: &str = "hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-vpindex,hv-runtime,\
                            hv-time,hv-synic,hv-stimer,hv-frequencies,hv-reset,hv-tlbflush,\
                            hv-ipi";

/// Added to [`HYPERV_FLAGS`] where the host's KVM virtualises the APIC
/// (§5.2): `hv-avic` tells Windows not to use AutoEOI, which KVM cannot do in
/// hardware, so APICv/AVIC stays on and an end-of-interrupt stops being an
/// exit.
const HYPERV_APICV_FLAG: &str = "hv-avic";

/// The enlightenments a `hyperv` VM gets: [`HYPERV_FLAGS`], name for name,
/// and `avic` with them where the host virtualises the APIC
/// ([`HYPERV_APICV_FLAG`]).
fn hyperv_list(resolved: &ResolvedVm, apic_virtualization: bool) -> Result<Vec<HyperV>> {
    if !resolved.hyperv || resolved.cpu_model.is_some() {
        return Ok(Vec::new());
    }
    let mut flags: Vec<&str> = HYPERV_FLAGS.split(',').collect();
    if apic_virtualization {
        flags.push(HYPERV_APICV_FLAG);
    }
    flags
        .into_iter()
        .map(|flag| {
            // `hv-spinlocks=0x1fff` names `spinlocks`; vmlab-hv fixes the count.
            let name = flag.trim().trim_start_matches("hv-");
            let name = name.split('=').next().unwrap_or(name);
            serde_json::from_value(serde_json::Value::String(name.to_string()))
                .map_err(|_| anyhow::anyhow!("vmlab-hv has no Hyper-V enlightenment `{name}`"))
        })
        .collect()
}

/// The machine description for one VM: q35 or pc on SeaBIOS or OVMF, as QEMU
/// runs the same resolved machine (§22, phases 2 and 4). Refuses whatever
/// validation refuses too, as the last word before a spawn, and what only the
/// launch knows, including a host without its firmware or invalid TAP queues.
pub(crate) fn vm(
    lab: &str,
    resolved: &ResolvedVm,
    paths: &VmPaths,
    accel: crate::qemu::Accel,
    roms: &HostRoms,
) -> Result<MachineDescription> {
    let name = &resolved.name;
    if resolved.root_ramdisk.is_some()
        && (paths.macos_boot.is_none()
            || !crate::config::model::is_macos_m1(resolved.board, resolved.profile.as_deref()))
    {
        bail!("vm \"{name}\": root_ramdisk requires a macos-m1 template with a boot set");
    }
    if let Some(board) = resolved.board {
        return board_machine(lab, resolved, board, paths, accel);
    }
    if crate::config::hypervisor::riscv_guest(&resolved.arch) {
        return riscv_virt(lab, resolved, paths, accel);
    }
    if crate::config::hypervisor::emulated_guest(&resolved.arch) {
        return virt(lab, resolved, paths, accel);
    }
    if crate::qemu::qemu_arch(&resolved.arch) != "x86_64" {
        bail!(
            "vm \"{name}\": vmlab-hv runs x86_64, aarch64 and riscv64 guests only so far, and \
             this is {} (PRD §22)",
            resolved.arch
        );
    }
    if accel != crate::qemu::Accel::Kvm {
        bail!("vm \"{name}\": vmlab-hv runs under KVM only, and KVM is not usable here (PRD §22)");
    }
    let pc = resolved.machine == "pc" || resolved.machine.starts_with("pc-i440fx");
    if !pc && !resolved.machine.starts_with("q35") {
        bail!(
            "vm \"{name}\": vmlab-hv describes q35 and pc machines, and this is `{}` (PRD §22)",
            resolved.machine
        );
    }
    let ovmf = resolved.firmware == Some(crate::profiles::FirmwareKind::Ovmf);
    // A macOS guest (HV macOS phase): VMware SVGA, a USB keyboard, the
    // pinned Skylake model with VMware's frequency leaf, the MSRs XNU touches
    // answered by vmlab-hv, an SMBIOS baseboard and the Apple SMC serving the host's key.
    let macos = crate::config::hypervisor::is_macos(resolved);
    let display_device = match resolved.display_device.as_deref() {
        // QEMU's q35 adds a std VGA of its own where nothing names one.
        None | Some("VGA") => DisplayDevice::StdVga,
        Some("virtio-vga") => DisplayDevice::VirtioVga,
        Some("vmware-svga") if macos => DisplayDevice::VmwareSvga,
        Some("cirrus-vga") if pc => DisplayDevice::CirrusVga,
        Some(other) => {
            bail!(
                "vm \"{name}\": vmlab-hv presents std VGA and virtio-vga only, not `{other}` (PRD §22)"
            )
        }
    };
    // OVMF: the CODE image vmlab's firmware lookup chose for this VM's
    // secure-boot setting, and the VM's own VARS copy — never the template's
    // — exactly as QEMU's two pflash drives get them.
    let firmware = if ovmf {
        let (Some(code), Some(vars)) = (&paths.firmware_code, &paths.ovmf_vars) else {
            bail!("vm \"{name}\": OVMF needs its CODE image and the VM's own VARS file");
        };
        (FirmwareKind::Ovmf, code.clone(), Some(vars.clone()))
    } else {
        let Some(seabios) = paths.seabios_code.as_ref().or(roms.seabios.as_ref()) else {
            bail!(
                "vm \"{name}\": vmlab-hv boots it on SeaBIOS, and this host has no bios-256k.bin — \
                 install SeaBIOS (the `seabios` package), or put it under the host config's \
                 `firmware_dir`/x86_64/"
            );
        };
        (FirmwareKind::Seabios, seabios.clone(), None)
    };
    let Some(serial_log) = &paths.serial_log else {
        bail!("vm \"{name}\": vmlab-hv needs a serial log path");
    };

    let mut fw_cfg = Vec::new();
    if ovmf {
        fw_cfg.extend(boot_logo_fw_cfg(paths));
        if let Some((width, height)) = paths.firmware_resolution {
            for (name, dimension) in [
                ("opt/vmlab/gop-width", width),
                ("opt/vmlab/gop-height", height),
            ] {
                fw_cfg.push(FwCfgFile {
                    name: name.into(),
                    source: FwCfgSource::Inline {
                        bytes: dimension.to_string().into_bytes(),
                    },
                });
            }
        }
    } else if let Some(splash) = &paths.bootsplash {
        fw_cfg.push(FwCfgFile {
            name: "bootsplash.jpg".into(),
            source: FwCfgSource::File {
                path: splash.clone(),
            },
        });
        let delay: u16 = if paths.seabios_code.is_some() {
            0
        } else {
            1000
        };
        fw_cfg.push(FwCfgFile {
            name: "etc/boot-menu-wait".into(),
            source: FwCfgSource::Inline {
                bytes: delay.to_le_bytes().to_vec(),
            },
        });
    }

    // `virgl` and `vulkan` are the one display adapter, a virtio-vga
    // accelerated on the host render node the lab daemon resolved, as
    // QEMU's `virtio-vga-gl`; `passthrough` hands over the declared host GPU
    // as a vfio device beside the VM's own display.
    let gpu = resolved.gpu.as_ref().map(|g| g.mode);
    let accelerated = match gpu {
        Some(VmGpuMode::Virgl) => Some(GpuMode::Virgl),
        Some(VmGpuMode::Vulkan) => Some(GpuMode::Venus),
        Some(VmGpuMode::Passthrough) | None => None,
        Some(VmGpuMode::Agx) => bail!(
            "vm \"{name}\": gpu mode = \"agx\" is the GPU of the Apple M1 machine \
             (board = \"j274\") only"
        ),
    };
    let render_node = match (accelerated, &paths.gpu_render_node) {
        (None, _) => None,
        (Some(_), Some(node)) => Some(node.clone()),
        (Some(_), None) => bail!(
            "vm \"{name}\": vmlab-hv renders its GPU on a host render node, and none was resolved"
        ),
    };
    let passthrough = match (gpu, &paths.gpu_passthrough) {
        (Some(VmGpuMode::Passthrough), Some(host)) => Some(host.clone()),
        (Some(VmGpuMode::Passthrough), None) => {
            bail!("vm \"{name}\": gpu passthrough needs a host GPU (PRD §5.2)")
        }
        _ => None,
    };

    // pc reserves slot 1 for the PIIX functions; q35 starts at slot 1.
    let mut slots = Slots(if pc { 2 } else { 1 });
    // The default VGA is created with the machine, ahead of every `-device`
    // — unless the GL adapter, a VGA device itself, stands in for it.
    let default_vga =
        (resolved.display_device.is_none() && accelerated.is_none()).then(|| slots.next());

    // The agent's virtio-serial controller is the first `-device`.
    let agent = resolved.agent_transport == AgentTransport::VirtioSerial;
    let console_pci = agent.then(|| slots.next());
    let ports = if resolved.agent_transport.has_channel() {
        vec![SerialPort {
            transport: if agent {
                SerialTransport::Virtio
            } else {
                SerialTransport::Com1
            },
            name: vmlab_agent_proto::PORT_NAME.into(),
            socket: paths.agent_sock.clone(),
        }]
    } else {
        Vec::new()
    };

    // Disks: disk0 (the primary) then the extras, each `bootindex` 50+i;
    // IDE/AHCI disks take slots from 0, and the CD-ROMs carry on after them.
    let mut disks = Vec::new();
    let mut boot: Vec<(usize, String)> = Vec::new();
    let all_disks = std::iter::once(paths.primary_disk.as_path())
        .chain(paths.extra_disks.iter().map(|(_, p)| p.as_path()));
    let mut storage_slots = 0u8;
    for (i, path) in all_disks.enumerate() {
        let (pci, bus, port, at) = match resolved.disk_bus {
            crate::profiles::DiskBus::Virtio => {
                let pci = slots.next();
                (Some(pci), DiskBus::Virtio, None, virtio_boot_path(pci))
            }
            // On q35 an `ide-hd` sits on an AHCI port, whichever the profile
            // calls it.
            crate::profiles::DiskBus::Ide | crate::profiles::DiskBus::Sata => {
                let port = storage_slots;
                storage_slots += 1;
                if pc {
                    (None, DiskBus::Ide, None, ide_boot_path(port))
                } else {
                    (None, DiskBus::Ahci, Some(port), ahci_boot_path(port))
                }
            }
        };
        boot.push((50 + i, at));
        // `disk0`, `disk1`…: the node names QMP snapshots address under
        // QEMU, so a snapshot's disks are named alike on either.
        let id = format!("disk{i}");
        disks.push(Disk {
            channel: (bus == DiskBus::Ide).then(|| (storage_slots - 1) / 2),
            unit: (bus == DiskBus::Ide).then(|| (storage_slots - 1) % 2),
            pci,
            bus,
            port,
            cdrom: false,
            vmstate: id == VM_VMSTATE_DISK,
            synced_by_maker: false,
            id,
            path: Some(path.to_path_buf()),
            format: DiskFormat::Qcow2,
            read_only: false,
        });
    }
    for (i, iso) in paths.cdroms.iter().enumerate() {
        let port = storage_slots;
        storage_slots += 1;
        boot.push((
            i,
            if pc {
                ide_boot_path(port)
            } else {
                ahci_boot_path(port)
            },
        ));
        disks.push(Disk {
            channel: pc.then_some(port / 2),
            unit: pc.then_some(port % 2),
            pci: None,
            bus: if pc { DiskBus::Ide } else { DiskBus::Ahci },
            port: (!pc).then_some(port),
            cdrom: true,
            id: format!("cd{i}"),
            path: Some(iso.clone()),
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        });
    }
    if storage_slots > if pc { 4 } else { 6 } {
        bail!(
            "vm \"{name}\": {} has {} storage slots, and this VM needs {storage_slots}",
            if pc { "pc IDE" } else { "q35 AHCI" },
            if pc { 4 } else { 6 }
        );
    }
    if !pc && paths.floppy.is_some() {
        bail!("vm \"{name}\": vmlab-hv supports a floppy drive only on pc (PRD §22)");
    }
    let mut nics = Vec::new();
    for (index, nic) in paths.nics.iter().enumerate() {
        let model = match resolved.nic_model.as_str() {
            m if m.starts_with("virtio-net") => NicModel::Virtio,
            "e1000" if pc => NicModel::E1000,
            "pcnet" if pc => NicModel::Pcnet,
            other => bail!("vm \"{name}\": vmlab-hv cannot describe NIC model `{other}`"),
        };
        let attachment = match &nic.backend {
            // An emulated pc NIC has one queue and no virtio-net header, and
            // macOS's AppleVirtIO drives a transitional, single-queue
            // virtio-net, so both take the plain stream (vm.rs agrees);
            // any other virtio-net takes the vnet stream.
            NicBackend::Stream { sock } if macos || model != NicModel::Virtio => {
                NicAttachment::Stream {
                    socket: sock.clone(),
                }
            }
            NicBackend::Stream { sock } => NicAttachment::StreamVnet {
                socket: sock.clone(),
                queue_pairs: crate::net::framing::queue_pairs(resolved.cpus),
            },
            NicBackend::TapQueues { .. } if model != NicModel::Virtio => {
                bail!(
                    "vm \"{name}\": vmlab-hv attaches an emulated pc NIC by stream socket only, not a TAP"
                )
            }
            NicBackend::TapQueues { .. } if macos => {
                bail!(
                    "vm \"{name}\": vmlab-hv attaches a macOS guest's NIC by stream socket only, not a TAP"
                )
            }
            NicBackend::TapQueues { tap_fds, vhost_fds } => {
                let pairs = crate::net::framing::queue_pairs(resolved.cpus);
                if tap_fds.len() != usize::from(pairs)
                    || (!vhost_fds.is_empty() && vhost_fds.len() != tap_fds.len())
                {
                    bail!(
                        "vm \"{name}\": TAP and vhost-net queue counts do not match its {pairs} virtio queue pairs"
                    );
                }
                // The AF_XDP redirect and host punt carry raw Ethernet,
                // without the checksum/GSO metadata a capable TAP can carry.
                NicAttachment::TapRaw { queue_pairs: pairs }
            }
        };
        let pci = slots.next();
        if ovmf && paths.firmware_boot_hints {
            boot.push((90 + index, format!("/pci@i0cf8/ethernet@{:x}", pci.device)));
        }
        nics.push(Nic {
            model,
            rom: if model != NicModel::Virtio {
                None
            } else if ovmf {
                roms.ipxe_virtio_efi.clone()
            } else {
                roms.ipxe_virtio.clone()
            },
            pci: Some(pci),
            mac: nic.mac.to_string(),
            mtu: nic.mtu.filter(|m| *m != 1500 && model == NicModel::Virtio),
            attachment,
        });
    }
    boot.sort_by_key(|(index, _)| *index);

    // The passed-through GPU, then the VM's own display device, as the
    // argv orders `vfio-pci` and the `display` device. vmlab-hv takes only
    // a function already bound to vfio-pci; vmlab binds nothing. The card's
    // other functions (its HDMI/DP audio) share its guest slot under the
    // function number each has on the host, so the guest finds one
    // multi-function card as the host does.
    let mut vfio: Vec<VfioDevice> = Vec::new();
    if let Some(host) = passthrough {
        let pci = slots.next();
        vfio.push(VfioDevice { host, pci });
        for sibling in &paths.gpu_passthrough_functions {
            let function = sibling
                .rsplit_once('.')
                .and_then(|(_, f)| f.parse::<u8>().ok())
                .filter(|f| (1..8).contains(f) && vfio.iter().all(|v| v.pci.function != *f));
            let Some(function) = function else {
                bail!(
                    "vm \"{name}\": {sibling} cannot go to the guest with its GPU: it needs \
                     a function number of its own from 1 to 7"
                );
            };
            vfio.push(VfioDevice {
                host: sibling.clone(),
                pci: PciAddress { function, ..pci },
            });
        }
    }
    let display_pci = default_vga.unwrap_or_else(|| slots.next());
    let display_device = if accelerated.is_some() {
        DisplayDevice::VirtioVga
    } else {
        display_device
    };
    let rom = match display_device {
        DisplayDevice::StdVga => roms.vgabios_std.clone(),
        DisplayDevice::VirtioVga => roms.vgabios_virtio.clone(),
        DisplayDevice::CirrusVga => roms.vgabios_cirrus.clone(),
        // OVMF drives it through its GOP; no legacy VGA BIOS.
        DisplayDevice::VmwareSvga => None,
        // The aarch64 `virt` machine's device, never chosen here.
        DisplayDevice::VirtioGpu => None,
        // The displays of the raspi and the Apple M1 machines, never
        // chosen here.
        DisplayDevice::Bcm2835Fb | DisplayDevice::AppleBootFb => None,
    };
    // The tablet's xHCI (HV phase-2 D6) takes the slot after the display,
    // where QEMU's `-usb` puts its ICH9 UHCI/EHCI at 1d.x instead. Under
    // `usb = true` it is also the passthrough controller, `usbx`, which
    // QEMU adds in the same place and hangs the tablet on too.
    let tablet = Some(if pc {
        PciAddress {
            bus: 0,
            device: 1,
            function: 2,
        }
    } else {
        slots.next()
    });
    let usb = if pc {
        resolved.usb.then(|| slots.next())
    } else {
        tablet.filter(|_| resolved.usb)
    };

    // virtio-fs shares last, as the argv's `vhost-user-fs-pci` devices, but
    // served by vmlab-hv's own device on the host directory: no virtiofsd.
    let shares = paths
        .hypervisor_shares
        .iter()
        .map(|share| FsShare {
            pci: Some(slots.next()),
            tag: share.tag.clone(),
            socket: None,
            path: Some(share.host.clone()),
            read_only: share.readonly,
        })
        .collect();
    let virtual_display = resolved.gpu.as_ref().filter(|gpu| gpu.virtual_display).map(|gpu| {
        if gpu.mode != VmGpuMode::Passthrough {
            bail!("vm \"{name}\": virtual_display requires gpu mode = \"passthrough\"");
        }
        let memory_bytes = gpu.virtual_display_memory.unwrap_or_else(VirtualDisplay::default_memory_bytes);
        if !VirtualDisplay::valid_memory_bytes(memory_bytes) {
            bail!("vm \"{name}\": invalid virtual_display_memory; use a power of two of at least 128MiB");
        }
        Ok(VirtualDisplay { pci: slots.next(), memory_bytes })
    }).transpose()?;
    // The window device of the apps console: a second device of the same
    // model, version 2, in the slot after everything else, so a VM that
    // gains it keeps every other device where it was. It has nothing to do
    // with a GPU, so any `gpu {}` mode, or none, may sit beside it (L1).
    let window_display = resolved
        .window_device
        .map(|memory_bytes| {
            if pc {
                bail!("vm \"{name}\": window_device = true needs vmlab-hv's q35 machine");
            }
            if !WindowDisplay::valid_memory_bytes(memory_bytes, WINDOW_DEVICE_SLOTS) {
                bail!(
                    "vm \"{name}\": invalid window_device_memory; use a power of two of at least 64MiB"
                );
            }
            Ok(WindowDisplay {
                pci: slots.next(),
                memory_bytes,
                slots: WINDOW_DEVICE_SLOTS,
            })
        })
        .transpose()?;
    let balloon = resolved.balloon.then(|| vmlab_hv_proto::machine::Balloon {
        pci: Some(slots.next()),
        target_mib: None,
    });
    if slots.0 >= 0x1b {
        bail!("vm \"{name}\": more PCI devices than q35's bus 0 has slots for under vmlab-hv");
    }

    let tsc_khz = if resolved.tsc.is_some() {
        let hz = paths.tsc_hz.ok_or_else(|| {
            anyhow::anyhow!(
                "vm \"{name}\": tsc = \"host\" needs the pinned TSC frequency (PRD §5.2)"
            )
        })?;
        if hz == 0 || !hz.is_multiple_of(1000) {
            bail!("vm \"{name}\": pinned TSC frequency {hz} Hz must be positive and a whole kHz");
        }
        Some(u32::try_from(hz / 1000).map_err(|_| {
            anyhow::anyhow!("vm \"{name}\": pinned TSC frequency {hz} Hz exceeds KVM's range")
        })?)
    } else {
        None
    };
    Ok(MachineDescription {
        virtual_display,
        window_display,
        fw_cfg,
        // A guest reset happens in place, as under QEMU: the process, its
        // sockets and every connection to them stay (PRD §22).
        exit_on_reset: false,
        ksm: false,
        machine: if pc { Machine::Pc } else { Machine::Q35 },
        // vmlab-hv names the macos profile's QEMU CPU string by its base
        // model; every other declared model passes as written.
        gic: None,
        dcp_callbacks: Vec::new(),
        cpu_model: if macos {
            Some(MACOS_HV_CPU_MODEL.to_string())
        } else {
            resolved.cpu_model.clone()
        },
        invtsc: tsc_khz.is_some(),
        tsc_khz,
        vmware_cpuid_freq: macos,
        msr_policy: if macos {
            MsrPolicy::Macos
        } else {
            MsrPolicy::Fault
        },
        applesmc: if resolved.apple_smc {
            let key = paths
                .apple_smc_osk
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!(crate::config::host::APPLE_SMC_OSK_REQUIRED))?;
            Some(AppleSmc {
                osk: key.expose().to_string(),
            })
        } else {
            None
        },
        usb_keyboard: macos && resolved.input == crate::config::model::InputDevices::Usb,
        smbios_type2: resolved.apple_smc,
        pit_ticks: match resolved.pit_ticks {
            crate::profiles::PitTicks::Replay => PitTicks::Replay,
            crate::profiles::PitTicks::Discard => PitTicks::Discard,
        },
        cpu: if resolved.nested {
            CpuPolicy::Nested
        } else {
            CpuPolicy::Host
        },
        hyperv: hyperv_list(resolved, paths.apic_virtualization)?,
        // Both named rather than left beside the control socket, so the
        // paths every consumer looks for are the ones this machine has.
        display: Some(Display {
            device: display_device,
            gpu: accelerated,
            vram_bytes: resolved
                .gpu
                .as_ref()
                .map_or_else(vmlab_hv_proto::machine::default_gpu_vram_bytes, |gpu| {
                    gpu.vram_bytes()
                }),
            render_node,
            render_device: None,
            pci: display_pci,
            rom,
            socket: Some(paths.display_sock.clone()),
            vnc_socket: Some(paths.vnc_sock.clone()),
        }),
        tablet,
        // The swtpm vmlab started before the spawn, as QEMU's `tpm-tis`.
        tpm: paths.tpm_sock.clone().map(|socket| Tpm { socket }),
        console_pci,
        ahci_pci: (!pc).then_some(AHCI),
        name: format!("vmlab:{lab}/{name}"),
        arch: Arch::X86_64,
        accel: Accel::Kvm,
        vcpus: resolved.cpus,
        memory_mib: resolved.memory >> 20,
        boot: Boot::Firmware {
            boot_menu: !ovmf && paths.bootsplash.is_some() && paths.seabios_code.is_none(),
            firmware: firmware.0,
            code: firmware.1,
            vars: firmware.2,
            // The secure-boot build needs SMM and an SMM-only store, also
            // when it boots in setup mode (`secure_boot_capable`).
            secure_boot: ovmf && resolved.secure_boot_firmware,
            // OVMF uses host paths for selective connection. Its bundled
            // build retains the guest's persistent BootOrder.
            bootorder: if !ovmf || paths.firmware_boot_hints {
                boot.into_iter().map(|(_, at)| at).collect()
            } else {
                Vec::new()
            },
            sbi: None,
        },
        disks,
        nics,
        serial_log: serial_log.clone(),
        serial_log_port: if resolved.agent_transport == AgentTransport::IsaSerial {
            ComPort::Com2
        } else {
            ComPort::Com1
        },
        ports,
        shares,
        audio: audio(lab, resolved),
        vfio,
        usb,
        rtc_base: rtc_base("vm", name, &resolved.rtc_base)?,
        floppy: paths.floppy.clone(),
        balloon,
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
    })
}

/// The machine description for an aarch64 VM: vmlab-hv's emulated `virt`
/// machine on AAVMF (§22, phase 3d). Its template was built under QEMU's
/// `virt`, so each PCI function takes the slot QEMU's argv gave it
/// ([`crate::qemu::build_args`]): the agent's virtio-serial controller, the
/// disks, the CD-ROMs, the NICs, the display — a 2D virtio-gpu, QEMU's
/// `virtio-gpu-pci`, when the VM names one — and the xHCI of the tablet,
/// which `usb = true` makes the passthrough controller too. The CD-ROMs are
/// drives of one AHCI function in the slot of the first, where QEMU has
/// read-only virtio-blk, so that they eject (#1226). `virt` has no PS/2
/// controller, so the xHCI always carries a USB keyboard too, where QEMU
/// adds `usb-kbd` under `input = "usb"` only. `audio` is a virtio-snd after
/// the shares. A VM with no display device runs headless on its PL011
/// serial console. What [`vmlab_refusals`] refuses (any other display
/// device among it) is refused again here, as the last word before a spawn.
///
/// [`vmlab_refusals`]: crate::config::hypervisor::vmlab_refusals
fn virt(
    lab: &str,
    resolved: &ResolvedVm,
    paths: &VmPaths,
    accel: crate::qemu::Accel,
) -> Result<MachineDescription> {
    let name = &resolved.name;
    if accel != crate::qemu::Accel::Tcg {
        bail!(
            "vm \"{name}\": vmlab-hv runs an aarch64 guest on its emulator, not under KVM \
             (PRD §22)"
        );
    }
    let why = crate::config::hypervisor::vmlab_vm_launch_refusals(
        resolved,
        !paths.nics.is_empty(),
        paths.floppy.is_some(),
    );
    if !why.is_empty() {
        bail!("{}", why.join("\n"));
    }
    let (Some(code), Some(vars)) = (&paths.firmware_code, &paths.ovmf_vars) else {
        bail!("vm \"{name}\": AAVMF needs its CODE image and the VM's own VARS file");
    };
    let Some(serial_log) = &paths.serial_log else {
        bail!("vm \"{name}\": vmlab-hv needs a serial log path");
    };
    if paths.tpm_sock.is_some() {
        bail!("vm \"{name}\": vmlab-hv's aarch64 `virt` machine has no TPM yet (PRD §22)");
    }
    let mut slots = Slots(1);
    let agent = resolved.agent_transport == AgentTransport::VirtioSerial;
    let console_pci = agent.then(|| slots.next());
    let ports = if agent {
        vec![SerialPort {
            transport: SerialTransport::Virtio,
            name: vmlab_agent_proto::PORT_NAME.into(),
            socket: paths.agent_sock.clone(),
        }]
    } else {
        Vec::new()
    };
    // `disk0`, `disk1`…, then `cd0`…: the node names QMP snapshots address
    // under QEMU, so a snapshot's disks are named alike on either.
    let mut disks = Vec::new();
    let all_disks = std::iter::once(paths.primary_disk.as_path())
        .chain(paths.extra_disks.iter().map(|(_, p)| p.as_path()));
    for (i, path) in all_disks.enumerate() {
        let id = format!("disk{i}");
        disks.push(Disk {
            channel: None,
            unit: None,
            pci: Some(slots.next()),
            bus: DiskBus::Virtio,
            port: None,
            cdrom: false,
            vmstate: id == VM_VMSTATE_DISK,
            synced_by_maker: false,
            id,
            path: Some(path.to_path_buf()),
            format: DiskFormat::Qcow2,
            read_only: false,
        });
    }
    // The CD-ROMs are ATAPI drives on the ports of one AHCI function, which
    // eject and change their media (#1226). The function takes the slot of
    // the first, and each further one keeps its slot empty, so that every
    // function after them sits where QEMU's argv put it.
    if paths.cdroms.len() > VIRT_AHCI_PORTS {
        bail!(
            "vm \"{name}\": {} CD-ROMs, and the AHCI of vmlab-hv's `virt` machine has \
             {VIRT_AHCI_PORTS} ports",
            paths.cdroms.len()
        );
    }
    let mut ahci_pci = None;
    for (i, iso) in paths.cdroms.iter().enumerate() {
        let slot = slots.next();
        ahci_pci.get_or_insert(slot);
        disks.push(Disk {
            channel: None,
            unit: None,
            pci: None,
            bus: DiskBus::Ahci,
            port: Some(i as u8),
            cdrom: true,
            id: format!("cd{i}"),
            path: Some(iso.clone()),
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        });
    }
    let mut nics = Vec::new();
    for nic in &paths.nics {
        let pairs = crate::net::framing::queue_pairs(resolved.cpus);
        let attachment = match &nic.backend {
            NicBackend::Stream { sock } => NicAttachment::StreamVnet {
                socket: sock.clone(),
                queue_pairs: pairs,
            },
            // TAP queues served in userspace (#1227): a vhost-net backend
            // would write guest RAM past the emulator's translated-code
            // tracking, so an emulated machine is handed none.
            NicBackend::TapQueues { tap_fds, vhost_fds } => {
                if !vhost_fds.is_empty() {
                    bail!(
                        "vm \"{name}\": vmlab-hv's emulated aarch64 machine takes TAP queues \
                         without vhost-net"
                    );
                }
                if tap_fds.len() != usize::from(pairs) {
                    bail!(
                        "vm \"{name}\": TAP queue count does not match its {pairs} virtio queue pairs"
                    );
                }
                NicAttachment::TapRaw { queue_pairs: pairs }
            }
        };
        nics.push(Nic {
            model: NicModel::Virtio,
            rom: None,
            pci: Some(slots.next()),
            mac: nic.mac.to_string(),
            mtu: nic.mtu.filter(|m| *m != 1500),
            attachment,
        });
    }
    let display = resolved.display_device.as_ref().map(|_| Display {
        device: DisplayDevice::VirtioGpu,
        gpu: None,
        vram_bytes: vmlab_hv_proto::machine::default_gpu_vram_bytes(),
        render_node: None,
        render_device: None,
        pci: slots.next(),
        rom: None,
        socket: Some(paths.display_sock.clone()),
        vnc_socket: Some(paths.vnc_sock.clone()),
    });
    let tablet = Some(slots.next());
    // `usb = true` makes the xHCI of the tablet the controller of USB
    // passthrough too, `usbx`, as on q35.
    let usb = tablet.filter(|_| resolved.usb);
    // virtio-fs shares last, as the argv's `vhost-user-fs-pci` devices, but
    // served by vmlab-hv's own device on the host directory (#1227).
    let shares = paths
        .hypervisor_shares
        .iter()
        .map(|share| FsShare {
            pci: Some(slots.next()),
            tag: share.tag.clone(),
            socket: None,
            path: Some(share.host.clone()),
            read_only: share.readonly,
        })
        .collect::<Vec<_>>();
    // The sound card is virtio-snd, in the slot after the shares: QEMU runs
    // no sound card on `virt`, so no template knows another slot.
    let audio = resolved.audio.then(|| Audio {
        pci: Some(slots.next()),
        device: AudioDevice::VirtioSnd,
        microphone: resolved.microphone,
        node_name: audio_node_name(lab, name),
        node_description: format!("vmlab {lab}/{name}"),
    });
    if resolved.window_device.is_some() {
        bail!("vm \"{name}\": window_device = true is for Windows guests on q35, not `virt`");
    }
    if slots.0 > 32 {
        bail!("vm \"{name}\": more PCI devices than `virt`'s bus 0 has slots for under vmlab-hv");
    }
    Ok(MachineDescription {
        virtual_display: None,
        window_display: None,
        fw_cfg: boot_logo_fw_cfg(paths).into_iter().collect(),
        exit_on_reset: false,
        ksm: false,
        machine: Machine::Virt,
        // The GICv3 with its ITS above 8 vCPUs (phase-aarch64-v8x
        // DESIGN.md V8). Up to 8 the field stays absent, which vmlab-hv
        // reads as the GICv2: the description, and with it the digest an
        // online snapshot is restored against, is the one it always was.
        gic: Some(crate::config::hypervisor::virt_gic(resolved.cpus))
            .filter(|gic| *gic != vmlab_hv_proto::machine::GicVersion::V2),
        dcp_callbacks: Vec::new(),
        // The CPU model that the VM's `cpu_model` names (phase-aarch64-v8x
        // B3, Q1 O1). The default, `vmlab-v8.0`, stays absent, as it always
        // was, so the description of an existing machine and the digest of
        // its online snapshots do not change (HV-D30). vmlab-hv records the
        // model in an online snapshot and refuses its restore under another.
        cpu_model: resolved
            .cpu_model
            .clone()
            .filter(|model| model != crate::config::hypervisor::VIRT_DEFAULT_CPU_MODEL),
        invtsc: false,
        tsc_khz: None,
        vmware_cpuid_freq: false,
        msr_policy: MsrPolicy::Fault,
        applesmc: None,
        usb_keyboard: true,
        smbios_type2: false,
        pit_ticks: PitTicks::Replay,
        // QEMU's `-cpu max` under TCG ignores `nested`, and so does this.
        cpu: CpuPolicy::Host,
        hyperv: Vec::new(),
        display,
        tablet,
        tpm: None,
        console_pci,
        ahci_pci,
        name: format!("vmlab:{lab}/{name}"),
        arch: Arch::Aarch64,
        accel: Accel::Tcg,
        vcpus: resolved.cpus,
        memory_mib: resolved.memory >> 20,
        boot: Boot::Firmware {
            boot_menu: false,
            firmware: FirmwareKind::Aavmf,
            code: code.clone(),
            vars: Some(vars.clone()),
            secure_boot: resolved.secure_boot_firmware,
            // Under UEFI the guest's own boot order decides, as under QEMU.
            bootorder: Vec::new(),
            sbi: None,
        },
        disks,
        nics,
        serial_log: serial_log.clone(),
        serial_log_port: ComPort::Com1,
        ports,
        shares,
        audio,
        vfio: Vec::new(),
        usb,
        rtc_base: rtc_base("vm", name, &resolved.rtc_base)?,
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
    })
}

/// The machine description for a riscv64 VM: vmlab-hv's emulated riscv64
/// `virt` machine (§22, phase 3b DESIGN.md H3), OpenSBI in M-mode from
/// `sbi`, then vmlab's EDK2 `RISCV_VIRT` from the first flash bank with the
/// VM's own variables in the second. Its template was built under QEMU's
/// `virt,acpi=off`, so each PCI function takes the slot QEMU's argv gave it
/// ([`crate::qemu::build_args`]): the agent's virtio-serial controller, the
/// disks, the CD-ROMs as read-only virtio-blk, then the NICs, each on the
/// INTx line of its slot. The display — a 2D virtio-gpu, QEMU's
/// `virtio-gpu-pci`, when the VM names one — and the xHCI of the USB tablet
/// and keyboard follow them, as on the aarch64 machine (#1442, DESIGN.md
/// V4, R2). A VM with no display device runs headless on its 16550 serial
/// console. What
/// [`vmlab_refusals`] refuses is refused again here, as the last word before
/// a spawn.
///
/// [`vmlab_refusals`]: crate::config::hypervisor::vmlab_refusals
fn riscv_virt(
    lab: &str,
    resolved: &ResolvedVm,
    paths: &VmPaths,
    accel: crate::qemu::Accel,
) -> Result<MachineDescription> {
    let name = &resolved.name;
    if accel != crate::qemu::Accel::Tcg {
        bail!(
            "vm \"{name}\": vmlab-hv runs riscv64 guests on its emulator, not under KVM \
             (PRD §22)"
        );
    }
    let why = crate::config::hypervisor::vmlab_vm_launch_refusals(
        resolved,
        !paths.nics.is_empty(),
        paths.floppy.is_some(),
    );
    if !why.is_empty() {
        bail!("{}", why.join("\n"));
    }
    let (Some(code), Some(vars)) = (&paths.firmware_code, &paths.ovmf_vars) else {
        bail!("vm \"{name}\": EDK2 RISCV_VIRT needs its CODE image and the VM's own VARS file");
    };
    let Some(sbi) = &paths.sbi_firmware else {
        bail!("vm \"{name}\": the riscv64 `virt` machine needs its SBI firmware (OpenSBI)");
    };
    let Some(serial_log) = &paths.serial_log else {
        bail!("vm \"{name}\": vmlab-hv needs a serial log path");
    };
    if paths.tpm_sock.is_some() || !paths.hypervisor_shares.is_empty() {
        bail!(
            "vm \"{name}\": vmlab-hv's riscv64 `virt` machine has no TPM and no virtio-fs \
             (PRD §22, phase 3b)"
        );
    }
    let mut slots = Slots(1);
    let agent = resolved.agent_transport == AgentTransport::VirtioSerial;
    let console_pci = agent.then(|| slots.next());
    let ports = if agent {
        vec![SerialPort {
            transport: SerialTransport::Virtio,
            name: vmlab_agent_proto::PORT_NAME.into(),
            socket: paths.agent_sock.clone(),
        }]
    } else {
        Vec::new()
    };
    // `disk0`, `disk1`…, then `cd0`…: the node names QMP snapshots address
    // under QEMU, so a snapshot's disks are named alike on either.
    let mut disks = Vec::new();
    let all_disks = std::iter::once(paths.primary_disk.as_path())
        .chain(paths.extra_disks.iter().map(|(_, p)| p.as_path()));
    for (i, path) in all_disks.enumerate() {
        let id = format!("disk{i}");
        disks.push(Disk {
            channel: None,
            unit: None,
            pci: Some(slots.next()),
            bus: DiskBus::Virtio,
            port: None,
            cdrom: false,
            vmstate: id == VM_VMSTATE_DISK,
            synced_by_maker: false,
            id,
            path: Some(path.to_path_buf()),
            format: DiskFormat::Qcow2,
            read_only: false,
        });
    }
    for (i, iso) in paths.cdroms.iter().enumerate() {
        disks.push(Disk {
            channel: None,
            unit: None,
            pci: Some(slots.next()),
            bus: DiskBus::Virtio,
            port: None,
            cdrom: true,
            id: format!("cd{i}"),
            path: Some(iso.clone()),
            format: DiskFormat::Raw,
            read_only: true,
            vmstate: false,
            synced_by_maker: false,
        });
    }
    let mut nics = Vec::new();
    for nic in &paths.nics {
        let pairs = crate::net::framing::queue_pairs(resolved.cpus);
        let attachment = match &nic.backend {
            NicBackend::Stream { sock } => NicAttachment::StreamVnet {
                socket: sock.clone(),
                queue_pairs: pairs,
            },
            // TAP queues served in userspace, as on aarch64 (#1227): a
            // vhost-net backend would write guest RAM past the emulator's
            // translated-code tracking.
            NicBackend::TapQueues { tap_fds, vhost_fds } => {
                if !vhost_fds.is_empty() {
                    bail!(
                        "vm \"{name}\": vmlab-hv's emulated riscv64 machine takes TAP queues \
                         without vhost-net"
                    );
                }
                if tap_fds.len() != usize::from(pairs) {
                    bail!(
                        "vm \"{name}\": TAP queue count does not match its {pairs} virtio queue pairs"
                    );
                }
                NicAttachment::TapRaw { queue_pairs: pairs }
            }
        };
        nics.push(Nic {
            model: NicModel::Virtio,
            rom: None,
            pci: Some(slots.next()),
            mac: nic.mac.to_string(),
            mtu: nic.mtu.filter(|m| *m != 1500),
            attachment,
        });
    }
    let display = resolved.display_device.as_ref().map(|_| Display {
        device: DisplayDevice::VirtioGpu,
        gpu: None,
        vram_bytes: vmlab_hv_proto::machine::default_gpu_vram_bytes(),
        render_node: None,
        render_device: None,
        pci: slots.next(),
        rom: None,
        socket: Some(paths.display_sock.clone()),
        vnc_socket: Some(paths.vnc_sock.clone()),
    });
    // The xHCI of the tablet and the keyboard, the machine's only input.
    let tablet = Some(slots.next());
    if slots.0 > 32 {
        bail!("vm \"{name}\": more PCI devices than `virt`'s bus 0 has slots for under vmlab-hv");
    }
    Ok(MachineDescription {
        virtual_display: None,
        window_display: None,
        fw_cfg: boot_logo_fw_cfg(paths).into_iter().collect(),
        exit_on_reset: false,
        ksm: false,
        machine: Machine::Virt,
        gic: None,
        dcp_callbacks: Vec::new(),
        cpu_model: None,
        invtsc: false,
        tsc_khz: None,
        vmware_cpuid_freq: false,
        msr_policy: MsrPolicy::Fault,
        applesmc: None,
        usb_keyboard: true,
        smbios_type2: false,
        pit_ticks: PitTicks::Replay,
        cpu: CpuPolicy::Host,
        hyperv: Vec::new(),
        display,
        tablet,
        tpm: None,
        console_pci,
        ahci_pci: None,
        name: format!("vmlab:{lab}/{name}"),
        arch: Arch::Riscv64,
        accel: Accel::Tcg,
        vcpus: resolved.cpus,
        memory_mib: resolved.memory >> 20,
        boot: Boot::Firmware {
            boot_menu: false,
            firmware: FirmwareKind::RiscvVirt,
            code: code.clone(),
            vars: Some(vars.clone()),
            secure_boot: false,
            // Under UEFI the guest's own boot order decides, as under QEMU.
            bootorder: Vec::new(),
            sbi: Some(sbi.clone()),
        },
        disks,
        nics,
        serial_log: serial_log.clone(),
        serial_log_port: ComPort::Com1,
        ports,
        shares: Vec::new(),
        audio: None,
        vfio: Vec::new(),
        usb: None,
        rtc_base: rtc_base("vm", name, &resolved.rtc_base)?,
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
    })
}

/// The callbacks that the display coprocessor leads with on a macOS machine
/// with a GPU (phase macos-m1, card #3019): the list with which Apple's
/// display driver of 13.5 reaches the desktop (`MS7-REPORT.md` and the
/// reports of cards #2828 and #3002), in the order in which the model makes
/// them. The names are those of m1n1 v1.9.9.
const MACOS_DCP_CALLBACKS: [&str; 36] = [
    "D108", "D109", "D110", "D111", "D112", "D113", "D100", "D206", "D207", "D121", "D122", "D574",
    "D120", "D000", "D001", "D577", "D126", "D127", "D128", "D576", "D552", "D561", "D563", "D565",
    "D567", "D102", "D104", "D107", "D413", "D414", "D415", "D404", "D406", "D300", "D002", "D589",
];

/// The endpoints of the display coprocessor beside its own four, on the same
/// machine. Not all eleven: with `dpdev` or `hdcp` the guest's kernel panics
/// about 100 s after the start (stop W1 of `MS7-REPORT.md`).
const MACOS_DCP_ENDPOINTS: [AppleDcpEndpoint; 5] = [
    AppleDcpEndpoint::Test,
    AppleDcpEndpoint::Dcpexpert,
    AppleDcpEndpoint::Dpavctrl,
    AppleDcpEndpoint::DcpavPower,
    AppleDcpEndpoint::Dpsac,
];

/// The boot of macOS on the Apple M1 machine (phase macos-m1, A1, A2):
/// vmlab-hv's boot stage enters the kernel collection of the boot set that
/// the VM's template carries, with the user's tree, the static trust cache
/// and the SEP firmware, as the restore image holds them. A template whose
/// boot set lacks a file is refused.
fn macos_boot(
    name: &str,
    resolved: &ResolvedVm,
    set: &crate::template::macos::BootSet,
) -> Result<Boot> {
    let missing = set.missing();
    if !missing.is_empty() {
        let names: Vec<String> = missing.iter().map(|p| p.display().to_string()).collect();
        bail!(
            "vm \"{name}\": the macOS template lacks its boot set: {} — rebuild it from the \
             restore image (phase macos-m1, A2)",
            names.join(", ")
        );
    }
    let root_ramdisk = if let Some(root) = &resolved.root_ramdisk {
        let dir = set
            .kernelcache
            .parent()
            .context("missing macOS boot set directory")?;
        let dir = shared::real_path(dir)
            .with_context(|| format!("vm \"{name}\": cannot resolve the boot set directory"))?;
        let file = |field: &str, path: &Path| -> Result<PathBuf> {
            let label = format!("vm \"{name}\": root_ramdisk {field} {}", path.display());
            let target = shared::real_path(&dir.join(path))
                .with_context(|| format!("{label} cannot be resolved in {}", dir.display()))?;
            if path.is_absolute() || !target.starts_with(&dir) {
                bail!("{label} must be inside the boot set directory");
            }
            if !target.is_file() {
                bail!("{label} is not a regular file");
            }
            shared::open(&target).with_context(|| format!("{label} is not readable"))?;
            Ok(target)
        };
        Some(AppleRootRamDisk {
            image: file("image", &root.image)?,
            trust_cache: file("trust_cache", &root.trust_cache)?,
        })
    } else {
        None
    };
    Ok(Boot::AppleKernelCollection {
        kernelcache: set.kernelcache.clone(),
        trust_cache: set.trust_cache.clone(),
        sep_firmware: set.sep_firmware.clone(),
        device_tree: Some(set.device_tree.clone()),
        stop_at_unknown: false,
        root_ramdisk,
        monitors: set
            .monitors
            .clone()
            .map(|[sptm, txm]| AppleMonitors { sptm, txm }),
        // The GPU model chooses its interface by it (card #3261). Without
        // it the files are of 13.5.
        release: match set.release {
            crate::template::macos::Version::V13_5 => None,
            later => Some(later.name().to_string()),
        },
        cmdline: String::new(),
    })
}

/// A Raspberry Pi VM (phase raspi RV1): vmlab-hv's `raspi` machine of the
/// board, on its emulator. The board decides the map, the devices and the
/// CPU, so the description names little else: the SD card (the VM's one
/// disk, carrying an online snapshot's machine state on group B2), the
/// board's own NIC on a stream socket, the firmware's framebuffer, the
/// PL011 console as the serial log, and the agent on the mini UART (`com2`,
/// RV3). vmlab-hv's firmware stage boots the card's boot partition at
/// power-on and at each reset (`board_firmware`). The board has no clock
/// chip on B1 and B2, so the RTC start is not described: `clock = "host"`
/// sets the time through the agent (RV5).
///
/// A `board = "j274"` VM is vmlab-hv's `apple` machine (phase asahi N27,
/// card Z15) in the same shape: its one disk is the namespace of the ANS2,
/// its internal storage; its boot is the stage that loads the VM's m1n1
/// Mach-O in place of iBoot (B3), with the payloads appended to it; its CPU
/// is `apple-m1` at EL2, where the chip starts; its NIC is the LAN7800 in
/// type C port 0 (Z14), and the Mac mini's own Broadcom port when it boots
/// a macOS boot set (card #3277); its display the boot framebuffer with a USB
/// keyboard and tablet beside the adapter (Z17); the console is its first
/// serial port and the agent rides the second (`com2`), which the guest's
/// tree names in `/chosen/vmlab,agent-uart`. Its clock is the host's,
/// through the SMC (Z12), so the RTC start is not described either.
fn board_machine(
    lab: &str,
    resolved: &ResolvedVm,
    board: crate::config::model::Board,
    paths: &VmPaths,
    accel: crate::qemu::Accel,
) -> Result<MachineDescription> {
    let name = &resolved.name;
    let b = board.as_str();
    let phase = board.phase();
    if accel != crate::qemu::Accel::Tcg {
        bail!(
            "vm \"{name}\": vmlab-hv runs a board = \"{b}\" machine on its emulator, not under \
             KVM ({phase})"
        );
    }
    let machine = board.machine();
    let apple = board.is_apple();
    let why = crate::config::hypervisor::vmlab_vm_launch_refusals(
        resolved,
        !paths.nics.is_empty(),
        paths.floppy.is_some(),
    );
    if !why.is_empty() {
        bail!("{}", why.join("\n"));
    }
    if !paths.extra_disks.is_empty() || !paths.cdroms.is_empty() {
        bail!(
            "vm \"{name}\": a board = \"{b}\" machine has one disk, {} ({phase})",
            board.disk()
        );
    }
    if paths.tpm_sock.is_some() {
        bail!("vm \"{name}\": a board = \"{b}\" machine has no TPM ({phase})");
    }
    let boot = match (apple, &paths.macos_boot, &paths.m1n1) {
        (false, _, _) => Boot::BoardFirmware {},
        // macOS (phase macos-m1, A1, A7): the boot set its template carries,
        // entered by vmlab-hv's boot stage in iBoot's place, and never m1n1.
        (true, Some(_), Some(m1n1)) => bail!(
            "vm \"{name}\": a macOS machine boots the macOS boot set of its template, not an \
             m1n1 Mach-O — remove `m1n1 = \"{}\"` (phase macos-m1, A1, A7)",
            m1n1.display()
        ),
        (true, Some(set), None) => macos_boot(name, resolved, set)?,
        (true, None, Some(m1n1)) => Boot::Kernel {
            kernel: m1n1.clone(),
            initrd: None,
            cmdline: String::new(),
            dtb: None,
        },
        (true, None, None) => bail!(
            "vm \"{name}\": a board = \"{b}\" machine boots an m1n1 Mach-O: set `m1n1` \
             (phase asahi B3)"
        ),
    };
    if !paths.hypervisor_shares.is_empty() {
        bail!(
            "vm \"{name}\": a board = \"{b}\" machine has no virtio-fs device; its shares ride \
             SMB (`transport = \"smb\"`, PRD §7.5)"
        );
    }
    let Some(serial_log) = &paths.serial_log else {
        bail!("vm \"{name}\": vmlab-hv needs a serial log path");
    };
    // The M1's own GPU (GS1-GPU.md GF18, GF19): `gpu = "agx"` beside the
    // boot framebuffer, rendering on the render node of the host GPU the lab
    // daemon picked. Validation refuses every other mode on a board.
    let (gpu, render_node) = match resolved.gpu.as_ref().map(|g| g.mode) {
        None => (None, None),
        Some(VmGpuMode::Agx) if apple => match &paths.gpu_render_node {
            Some(node) => (Some(GpuMode::Agx), Some(node.clone())),
            None => bail!(
                "vm \"{name}\": the M1's GPU renders on a host GPU's render node, and none was \
                 resolved"
            ),
        },
        Some(mode) => bail!(
            "vm \"{name}\": a board = \"{b}\" machine takes no gpu mode = \"{}\" ({phase})",
            mode.as_str()
        ),
    };
    // com1 is the PL011, the console, which the serial log is; com2 the
    // mini UART that the firmware stage names in `/chosen/vmlab,agent-uart`.
    // On the Apple machine com1 is the first serial port and com2 the
    // second, which m1n1's variable names there.
    let ports = if resolved.agent_transport == AgentTransport::BoardUart {
        vec![SerialPort {
            transport: SerialTransport::Com2,
            name: vmlab_agent_proto::PORT_NAME.into(),
            socket: paths.agent_sock.clone(),
        }]
    } else {
        Vec::new()
    };
    let disks = vec![Disk {
        channel: None,
        unit: None,
        pci: None,
        bus: if apple {
            DiskBus::AppleNvme
        } else {
            DiskBus::Sd
        },
        port: None,
        cdrom: false,
        id: VM_VMSTATE_DISK.into(),
        path: Some(paths.primary_disk.clone()),
        format: DiskFormat::Qcow2,
        read_only: false,
        vmstate: board.snapshots(),
        synced_by_maker: paths.synced_by_build,
    }];
    let macos = matches!(boot, Boot::AppleKernelCollection { .. });
    let nics = match paths.nics.as_slice() {
        [] => Vec::new(),
        [nic] => {
            let NicBackend::Stream { sock } = &nic.backend else {
                bail!(
                    "vm \"{name}\": the NIC of a board = \"{b}\" machine attaches by stream \
                     socket only, not a TAP"
                );
            };
            // The board's NIC is a 1500-byte Ethernet, as an emulated pc
            // NIC is: a NAT segment's jumbo MTU is not described for it.
            vec![Nic {
                model: board.nic_model(macos),
                rom: None,
                pci: None,
                mac: nic.mac.to_string(),
                mtu: None,
                attachment: NicAttachment::Stream {
                    socket: sock.clone(),
                },
            }]
        }
        _ => bail!("vm \"{name}\": a board = \"{b}\" machine has one NIC, its own"),
    };
    // The CLPC's PMP device name from the host config (card #2915), for
    // macOS alone: a secret of the user's, which the launch hands over
    // through the private pipe (`MachineDescription::has_secrets`).
    let apple_pmp_clpc_name = macos.then(|| paths.apple_pmp_clpc_name.clone()).flatten();
    // The value that the display driver of 27.3.1 asks for (card #3267).
    let apple_dcp_interface = macos.then(|| paths.apple_dcp_interface.clone()).flatten();
    let apple_sep_state = macos.then(|| paths.apple_sep_state.clone()).flatten();
    let apple_sep_session = macos.then(|| paths.apple_sep_session.clone()).flatten();
    // Card #3019: with the GPU, Apple's display driver runs, and it needs
    // the two lists of the display coprocessor. Without it the machine is
    // the one it was: the boot framebuffer with the kernel's console.
    let (dcp_callbacks, apple_dcp_endpoints) = if macos && gpu.is_some() {
        (
            MACOS_DCP_CALLBACKS.map(String::from).to_vec(),
            MACOS_DCP_ENDPOINTS.to_vec(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    // Card #3429: the USB sound device behind the hub of the keyboard and
    // the tablet. The refusals above leave `audio` to macOS alone.
    let audio = resolved.audio.then(|| Audio {
        pci: None,
        device: AudioDevice::Usb,
        microphone: resolved.microphone,
        node_name: audio_node_name(lab, name),
        node_description: format!("vmlab {lab}/{name}"),
    });
    Ok(MachineDescription {
        fw_cfg: Vec::new(),
        exit_on_reset: false,
        ksm: false,
        vfio: Vec::new(),
        machine,
        cpu: CpuPolicy::Host,
        // The M1's own cores, at EL2, where the chip starts its boot stage.
        cpu_model: apple.then(|| "apple-m1".to_string()),
        gic: None,
        dcp_callbacks,
        invtsc: false,
        tsc_khz: None,
        vmware_cpuid_freq: false,
        msr_policy: MsrPolicy::Fault,
        applesmc: None,
        // The Apple machine's keyboard and tablet are USB devices in type C
        // port 0 (Z17); its tablet takes no PCI address.
        usb_keyboard: apple,
        smbios_type2: false,
        hyperv: Vec::new(),
        pit_ticks: PitTicks::Replay,
        display: Some(Display {
            device: if apple {
                DisplayDevice::AppleBootFb
            } else {
                DisplayDevice::Bcm2835Fb
            },
            gpu,
            vram_bytes: vmlab_hv_proto::machine::default_gpu_vram_bytes(),
            render_node,
            render_device: None,
            pci: PciAddress {
                bus: 0,
                device: 0,
                function: 0,
            },
            rom: None,
            socket: Some(paths.display_sock.clone()),
            vnc_socket: Some(paths.vnc_sock.clone()),
        }),
        virtual_display: None,
        window_display: None,
        tablet: apple.then_some(PciAddress {
            bus: 0,
            device: 0,
            function: 0,
        }),
        usb: None,
        tpm: None,
        console_pci: None,
        ahci_pci: None,
        name: format!("vmlab:{lab}/{name}"),
        arch: Arch::Aarch64,
        accel: Accel::Tcg,
        vcpus: resolved.cpus,
        memory_mib: resolved.memory >> 20,
        boot,
        disks,
        nics,
        serial_log: serial_log.clone(),
        serial_log_port: ComPort::Com1,
        ports,
        shares: Vec::new(),
        audio,
        rtc_base: None,
        floppy: None,
        balloon: None,
        apple_dcp_endpoints,
        apple_typec_host: None,
        apple_usb2_phy_gate: false,
        apple_usb2_repeater_gate: false,
        apple_pmp_clpc_name,
        apple_dcp_interface,
        apple_sep_state,
        apple_sep_session,
        template_stores: Vec::new(),
        guest_files: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qemu::resolve::testing::resolved_container as resolved;
    use std::path::PathBuf;

    fn paths() -> ContainerVmPaths {
        ContainerVmPaths {
            kernel: "/assets/x86_64/vmlinuz".into(),
            initrd: "/assets/x86_64/initramfs.img".into(),
            rootfs_image: "/cache/oci/sha256-ab/rootfs.sqfs".into(),
            scratch_disk: "/lab/.vmlab/containers/web/scratch.qcow2".into(),
            nics: vec![
                (
                    "52:54:00:00:00:07".parse().unwrap(),
                    PathBuf::from("/run/l/web/nic0.sock"),
                    None,
                ),
                (
                    "52:54:00:00:00:08".parse().unwrap(),
                    PathBuf::from("/run/l/web/nic1.sock"),
                    Some(9000),
                ),
            ],
            ctl_sock: "/run/l/web/ctl.sock".into(),
            agent_sock: "/run/l/web/agent.sock".into(),
            serial_log: "/logs/l/web/console.log".into(),
            volumes: vec![("data".into(), "/run/l/web/virtiofs0.sock".into())],
        }
    }

    #[test]
    fn a_container_is_described_device_for_device() {
        let r = resolved(
            r#"container "web" { image = "nginx" cpus = 2 memory = 512MiB }"#,
            "x86_64",
        );
        let d = container("lab1", &r, &paths()).unwrap();
        assert!(d.balloon.is_none());
        assert!(d.fw_cfg.is_empty());
        assert_eq!(d.name, "vmlab:lab1/web");
        assert_eq!((d.arch, d.accel), (Arch::X86_64, Accel::Kvm));
        assert_eq!((d.vcpus, d.memory_mib), (2, 512));
        let Boot::Kernel {
            kernel,
            initrd,
            cmdline,
            ..
        } = &d.boot
        else {
            panic!("a container boots its kernel: {:?}", d.boot)
        };
        assert_eq!(kernel, &PathBuf::from("/assets/x86_64/vmlinuz"));
        assert_eq!(
            initrd.as_deref(),
            Some(std::path::Path::new("/assets/x86_64/initramfs.img"))
        );
        // The QEMU path's command line, word for word: cinit reads it.
        assert_eq!(cmdline, &kernel_cmdline("x86_64"));
        assert!(cmdline.contains("vmlab.root=/dev/vda vmlab.scratch=/dev/vdb"));

        // vda is the read-only squashfs, vdb the scratch qcow2 that carries
        // the vmstate — the one writable disk.
        let disks: Vec<_> = d
            .disks
            .iter()
            .map(|d| (d.id.as_str(), d.format, d.read_only, d.vmstate))
            .collect();
        assert_eq!(
            disks,
            vec![
                ("rootfs", DiskFormat::Raw, true, false),
                ("scratch", DiskFormat::Qcow2, false, true),
            ]
        );

        assert_eq!(d.nics.len(), 2);
        assert_eq!(d.nics[0].mac, "52:54:00:00:00:07");
        assert_eq!(d.nics[0].mtu, None);
        assert_eq!(d.nics[1].mtu, Some(9000));
        assert_eq!(
            d.nics[1].attachment,
            NicAttachment::StreamVnet {
                socket: "/run/l/web/nic1.sock".into(),
                queue_pairs: 2,
            }
        );

        let ports: Vec<_> = d.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(ports, vec!["vmlab.ctl.0", "vmlab.agent.0"]);
        assert_eq!(d.ports[1].socket, PathBuf::from("/run/l/web/agent.sock"));
        assert_eq!(
            d.shares,
            vec![FsShare {
                pci: None,
                tag: "data".into(),
                socket: Some("/run/l/web/virtiofs0.sock".into()),
                path: None,
                read_only: false,
            }]
        );
        assert_eq!(d.serial_log, PathBuf::from("/logs/l/web/console.log"));
        assert_eq!(d.rtc_base, None);
    }

    /// The description is the file vmlab-hv parses with
    /// `deny_unknown_fields`, so it has to survive its own round trip.
    #[test]
    fn the_description_round_trips_as_json() {
        let r = resolved(
            r#"container "web" { image = "nginx" cpus = 1 memory = 256MiB }"#,
            "x86_64",
        );
        let d = container("l", &r, &paths()).unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert!(d.fw_cfg.is_empty());
        assert!(
            serde_json::from_str::<serde_json::Value>(&json)
                .unwrap()
                .get("fw_cfg")
                .is_none()
        );
        let back: MachineDescription = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
    }

    #[test]
    fn a_fixed_clock_starts_the_rtc_at_that_utc_instant() {
        let r = resolved(
            r#"container "web" { image = "nginx" cpus = 1 memory = 256MiB clock = "2020-01-02T03:04:05+02:00" }"#,
            "x86_64",
        );
        let d = container("l", &r, &paths()).unwrap();
        assert_eq!(d.rtc_base.as_deref(), Some("2020-01-02T01:04:05Z"));
    }

    #[test]
    fn another_arch_is_refused() {
        let r = resolved(
            r#"container "web" { image = "nginx" cpus = 1 memory = 256MiB }"#,
            "aarch64",
        );
        let err = container("l", &r, &paths()).unwrap_err().to_string();
        assert!(err.contains("x86_64 only"), "{err}");
    }

    // -- VMs (phases 2a and 2b) ------------------------------------------

    use crate::qemu::resolve::testing::resolved_vm;
    use crate::qemu::{Accel as QemuAccel, NicSpec};

    /// Named apart so a return type is not read as a hand-built struct
    /// literal (`qemu::resolve`'s `resolution_is_never_mirrored`).
    type Resolved = ResolvedVm;

    fn roms() -> HostRoms {
        HostRoms {
            seabios: Some("/usr/share/qemu/bios-256k.bin".into()),
            vgabios_std: Some("/usr/share/qemu/vgabios-stdvga.bin".into()),
            vgabios_virtio: Some("/usr/share/qemu/vgabios-virtio.bin".into()),
            vgabios_cirrus: Some("/usr/share/qemu/vgabios-cirrus.bin".into()),
            ipxe_virtio: Some("/fw/x86_64/1af41000.rom".into()),
            ipxe_virtio_efi: Some("/fw/x86_64/virtio-net.rom".into()),
        }
    }

    fn vm_paths() -> VmPaths {
        VmPaths {
            agent_sock: "/run/l/v/agent.sock".into(),
            vnc_sock: "/run/l/v/vnc.sock".into(),
            display_sock: "/run/l/v/display.sock".into(),
            primary_disk: "/lab/.vmlab/vms/v/disk0.qcow2".into(),
            serial_log: Some("/logs/l/v/serial.log".into()),
            nics: vec![NicSpec {
                mac: "52:54:00:00:00:01".parse().unwrap(),
                mtu: None,
                backend: NicBackend::Stream {
                    sock: "/run/l/v/nic0.sock".into(),
                },
            }],
            ..Default::default()
        }
    }

    /// A VM declared with `body` beside its scratch disk, resolved against
    /// the shipped profiles and `extra`.
    fn declared(body: &str, extra: Option<crate::profiles::Profile>) -> Resolved {
        let mut profiles: Vec<_> = [
            "linux-modern",
            "linux-generic",
            "windows-legacy",
            "windows-xp",
            "windows-9x",
            "templeos",
            "windows-10",
            "windows-11",
            "macos",
        ]
        .iter()
        .map(|n| {
            crate::profiles::ProfileSet::shipped()
                .unwrap()
                .get(n)
                .unwrap()
                .clone()
        })
        .collect();
        profiles.extend(extra);
        let v = crate::qemu::resolve::testing::vm(&format!(
            "vm \"t\" {{ template = \"scratch\" arch = \"x86_64\" disk = 10GiB {body} }}"
        ));
        crate::qemu::resolve_vm(&v, None, &crate::profiles::ProfileSet::of(profiles)).unwrap()
    }

    /// An aarch64 VM declared with `body`, resolved against the shipped
    /// profiles.
    fn aarch64(body: &str) -> Resolved {
        let v = crate::qemu::resolve::testing::vm(&format!(
            "vm \"t\" {{ template = \"scratch\" arch = \"aarch64\" disk = 10GiB {body} }}"
        ));
        crate::qemu::resolve_vm(&v, None, &crate::profiles::ProfileSet::shipped().unwrap()).unwrap()
    }

    fn aavmf_paths() -> VmPaths {
        VmPaths {
            firmware_code: Some("/fw/aarch64/AAVMF_CODE.fd".into()),
            ovmf_vars: Some("/lab/.vmlab/vms/v/AAVMF_VARS.fd".into()),
            extra_disks: vec![("data".into(), "/lab/.vmlab/vms/v/disk1.qcow2".into())],
            cdroms: vec!["/lab/.vmlab/vms/v/seed.iso".into()],
            ..vm_paths()
        }
    }

    /// phase-aarch64-v8x V8: the controller follows the vCPU count — the
    /// GICv3 with its ITS above 8, up to vmlab's limit of 32 (V9). Up to 8
    /// the description carries no `gic` key at all, which vmlab-hv reads as
    /// the GICv2, so the description of an existing machine and the digest
    /// its online snapshots are restored against do not change (HV-D30).
    #[test]
    fn an_aarch64_vm_gets_its_gic_from_its_vcpu_count() {
        use vmlab_hv_proto::machine::GicVersion;
        for (cpus, gic) in [
            (1, None),
            (8, None),
            (9, Some(GicVersion::V3)),
            (16, Some(GicVersion::V3)),
            (32, Some(GicVersion::V3)),
        ] {
            let r = aarch64(&format!(r#"profile = "linux-modern" cpus = {cpus}"#));
            let d = vm("l", &r, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap();
            assert_eq!((d.vcpus, d.gic), (cpus, gic));
            let json = serde_json::to_value(&d).unwrap();
            assert_eq!(
                json.get("gic").is_some(),
                gic.is_some(),
                "{cpus} vCPUs: {json}"
            );
        }
    }

    /// phase-aarch64-v8x Q1 O1: `cpu_model` names the CPU model of the
    /// `virt` machine. Without one, or with the default `vmlab-v8.0`, the
    /// description carries no `cpu_model` key, as before the setting
    /// existed; `vmlab-v8.5` goes into the description by its name.
    #[test]
    fn an_aarch64_vm_names_its_cpu_model_and_the_default_stays_absent() {
        for (extra, model) in [
            ("", None),
            (r#"cpu_model = "vmlab-v8.0""#, None),
            (r#"cpu_model = "vmlab-v8.5""#, Some("vmlab-v8.5")),
        ] {
            let r = aarch64(&format!(r#"profile = "linux-modern" cpus = 2 {extra}"#));
            let d = vm("l", &r, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap();
            assert_eq!(d.cpu_model.as_deref(), model, "{extra}");
            let json = serde_json::to_value(&d).unwrap();
            assert_eq!(
                json.get("cpu_model").and_then(|m| m.as_str()),
                model,
                "{extra}: {json}"
            );
        }
    }

    /// Phase 3d: an aarch64 VM is vmlab-hv's emulated `virt` machine on
    /// AAVMF, each function in the slot QEMU's `virt` argv gave it — the
    /// agent's virtio-serial 00:01.0, the disks, the CD-ROM as read-only
    /// virtio-blk, the NIC, then the 2D virtio-gpu and the xHCI of the
    /// tablet and the keyboard (#1225).
    #[test]
    fn an_aarch64_vm_is_the_emulated_virt_machine_in_qemus_slots() {
        let r = aarch64(r#"profile = "linux-modern" cpus = 2"#);
        assert_eq!(r.display_device.as_deref(), Some("virtio-gpu-pci"));
        let d = vm("l", &r, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(
            (d.machine, d.arch, d.accel),
            (Machine::Virt, Arch::Aarch64, Accel::Tcg)
        );
        assert_eq!((d.vcpus, d.name.as_str()), (2, "vmlab:l/t"));
        assert_eq!(d.console_pci, at(1));
        let slots: Vec<_> = d
            .disks
            .iter()
            .map(|disk| (disk.id.as_str(), disk.pci))
            .collect();
        assert_eq!(slots, [("disk0", at(2)), ("disk1", at(3)), ("cd0", None)]);
        assert!(
            d.disks[..2]
                .iter()
                .all(|disk| disk.bus == DiskBus::Virtio && !disk.cdrom)
        );
        assert!(d.disks[0].vmstate && !d.disks[0].read_only);
        // The CD-ROM is an AHCI drive in the slot QEMU gave its virtio-blk
        // disk, which ejects (#1226).
        let cd = &d.disks[2];
        assert!(cd.read_only && cd.cdrom && !cd.vmstate && cd.format == DiskFormat::Raw);
        assert_eq!((cd.bus, cd.port), (DiskBus::Ahci, Some(0)));
        assert_eq!(d.ahci_pci, at(4));
        assert_eq!(d.audio, None);
        assert_eq!(d.nics[0].pci, at(5));
        assert!(matches!(
            d.nics[0].attachment,
            NicAttachment::StreamVnet { .. }
        ));
        assert!(d.nics[0].rom.is_none());
        let display = d.display.as_ref().expect("display");
        assert_eq!(display.device, DisplayDevice::VirtioGpu);
        assert_eq!(Some(display.pci), at(6));
        assert!(display.gpu.is_none() && display.rom.is_none() && display.render_node.is_none());
        assert_eq!(
            display.socket.as_deref(),
            Some(Path::new("/run/l/v/display.sock"))
        );
        assert_eq!((d.tablet, d.usb_keyboard, d.usb), (at(7), true, None));
        // No display device: headless, and the xHCI takes the slot after
        // the NIC.
        let mut headless = r.clone();
        headless.display_device = None;
        let h = vm("l", &headless, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert!(h.display.is_none());
        assert_eq!(h.tablet, at(6));
        assert!(d.shares.is_empty());
        // A share is the in-process virtio-fs device after the xHCI, and a
        // TAP NIC takes its queues without vhost-net (#1227).
        let mut attached = aavmf_paths();
        attached.hypervisor_shares = vec![crate::qemu::HypervisorShare {
            tag: "work".into(),
            host: "/lab/work".into(),
            readonly: true,
        }];
        attached.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![10, 11],
            vhost_fds: vec![],
        };
        let a = vm("l", &r, &attached, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(a.shares.len(), 1);
        let share = &a.shares[0];
        assert_eq!((share.pci, share.tag.as_str()), (at(8), "work"));
        assert_eq!(
            (
                share.socket.as_deref(),
                share.path.as_deref(),
                share.read_only
            ),
            (None, Some(Path::new("/lab/work")), true)
        );
        assert_eq!(
            a.nics[0].attachment,
            NicAttachment::TapRaw { queue_pairs: 2 }
        );
        // `usb = true` makes the tablet's xHCI the passthrough controller,
        // and `audio` is a virtio-snd after the shares on the VM's own host
        // node (#1226).
        let mut sound = r.clone();
        sound.usb = true;
        sound.audio = true;
        sound.microphone = true;
        let s = vm("l", &sound, &attached, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!((s.tablet, s.usb), (at(7), at(7)));
        let audio = s.audio.expect("audio");
        assert_eq!(
            (audio.pci, audio.device, audio.microphone),
            (at(9), AudioDevice::VirtioSnd, true)
        );
        assert_eq!(audio.node_name, "vmlab.l.t");
        // A second CD-ROM is the next port of the same AHCI, and keeps its
        // slot empty: the NIC stays where QEMU put it.
        let mut two = aavmf_paths();
        two.cdroms.push("/lab/seed.iso".into());
        let t = vm("l", &r, &two, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(t.ahci_pci, at(4));
        assert_eq!(t.disks[3].port, Some(1));
        assert_eq!(t.nics[0].pci, at(6));
        two.cdroms = (0..7).map(|i| format!("/lab/{i}.iso").into()).collect();
        let error = vm("l", &r, &two, QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(format!("{error}").contains("6 ports"), "{error}");
        assert_eq!(d.ports[0].name, vmlab_agent_proto::PORT_NAME);
        let Boot::Firmware {
            firmware,
            code,
            vars,
            bootorder,
            ..
        } = &d.boot
        else {
            panic!("{:?}", d.boot)
        };
        assert_eq!(*firmware, FirmwareKind::Aavmf);
        assert_eq!(code, Path::new("/fw/aarch64/AAVMF_CODE.fd"));
        assert_eq!(
            vars.as_deref(),
            Some(Path::new("/lab/.vmlab/vms/v/AAVMF_VARS.fd"))
        );
        assert!(bootorder.is_empty());
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            d
        );
    }

    /// What the emulated machine cannot take is refused before a spawn: KVM,
    /// a vhost-net backend of a TAP, a TPM, a missing VARS file.
    #[test]
    fn what_an_aarch64_launch_cannot_describe_is_refused() {
        let r = aarch64(r#"profile = "linux-modern""#);
        let refused =
            |paths: &VmPaths, accel| vm("l", &r, paths, accel, &roms()).unwrap_err().to_string();
        assert!(refused(&aavmf_paths(), QemuAccel::Kvm).contains("emulator"));
        let mut tap = aavmf_paths();
        tap.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![3],
            vhost_fds: vec![4],
        };
        assert!(refused(&tap, QemuAccel::Tcg).contains("without vhost-net"));
        let no_vars = VmPaths {
            ovmf_vars: None,
            ..aavmf_paths()
        };
        assert!(refused(&no_vars, QemuAccel::Tcg).contains("VARS"));
        let tpm = aarch64(r#"profile = "linux-modern" tpm = true"#);
        let err = vm("l", &tpm, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(err.to_string().contains("TPM"), "{err}");
    }

    /// A riscv64 VM declared with `body`, resolved against the shipped
    /// profiles.
    fn riscv64(body: &str) -> Resolved {
        let v = crate::qemu::resolve::testing::vm(&format!(
            "vm \"t\" {{ template = \"scratch\" arch = \"riscv64\" disk = 10GiB {body} }}"
        ));
        crate::qemu::resolve_vm(&v, None, &crate::profiles::ProfileSet::shipped().unwrap()).unwrap()
    }

    fn riscv_paths() -> VmPaths {
        VmPaths {
            firmware_code: Some("/fw/riscv64/RISCV_VIRT_CODE.fd".into()),
            ovmf_vars: Some("/lab/.vmlab/vms/v/OVMF_VARS.fd".into()),
            sbi_firmware: Some("/fw/riscv64/fw_dynamic.bin".into()),
            extra_disks: vec![("data".into(), "/lab/.vmlab/vms/v/disk1.qcow2".into())],
            cdroms: vec!["/lab/.vmlab/vms/v/seed.iso".into()],
            ..vm_paths()
        }
    }

    /// Phase 3b (H3): a riscv64 VM is vmlab-hv's emulated riscv64 `virt`
    /// machine with OpenSBI and vmlab's EDK2, each PCI function in the slot
    /// of QEMU's argv — the agent's virtio-serial at 1, the disks, the
    /// CD-ROM as read-only virtio-blk, then the NIC, the display (a 2D
    /// virtio-gpu) and the xHCI of the tablet and keyboard (#1442).
    #[test]
    fn a_riscv64_vm_is_the_emulated_riscv_virt_machine_in_qemus_slots() {
        let r = riscv64(r#"profile = "linux-modern" cpus = 2 memory = 2GiB"#);
        assert_eq!(r.machine, "virt,acpi=off");
        let d = vm("l", &r, &riscv_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(
            (d.machine, d.arch, d.accel, d.vcpus, d.memory_mib),
            (Machine::Virt, Arch::Riscv64, Accel::Tcg, 2, 2048)
        );
        assert_eq!(d.name, "vmlab:l/t");
        let Boot::Firmware {
            firmware,
            code,
            vars,
            sbi,
            secure_boot,
            ..
        } = &d.boot
        else {
            panic!("a riscv64 VM boots its firmware: {:?}", d.boot)
        };
        assert_eq!(*firmware, FirmwareKind::RiscvVirt);
        assert_eq!(code, Path::new("/fw/riscv64/RISCV_VIRT_CODE.fd"));
        assert_eq!(
            vars.as_deref(),
            Some(Path::new("/lab/.vmlab/vms/v/OVMF_VARS.fd"))
        );
        assert_eq!(
            sbi.as_deref(),
            Some(Path::new("/fw/riscv64/fw_dynamic.bin"))
        );
        assert!(!secure_boot);
        assert_eq!(d.console_pci, at(1));
        let disks: Vec<_> = d
            .disks
            .iter()
            .map(|d| (d.id.as_str(), d.pci, d.bus, d.cdrom, d.read_only, d.vmstate))
            .collect();
        assert_eq!(
            disks,
            vec![
                ("disk0", at(2), DiskBus::Virtio, false, false, true),
                ("disk1", at(3), DiskBus::Virtio, false, false, false),
                ("cd0", at(4), DiskBus::Virtio, true, true, false),
            ]
        );
        assert_eq!(d.nics.len(), 1);
        assert_eq!(d.nics[0].pci, at(5));
        assert_eq!(d.nics[0].model, NicModel::Virtio);
        assert_eq!(
            d.nics[0].attachment,
            NicAttachment::StreamVnet {
                socket: "/run/l/v/nic0.sock".into(),
                queue_pairs: 2,
            }
        );
        assert_eq!(d.ports.len(), 1);
        assert_eq!(d.ports[0].name, vmlab_agent_proto::PORT_NAME);
        assert!(r.display_device.is_some(), "the profile names a display");
        let display = d.display.as_ref().expect("display");
        assert_eq!(display.device, DisplayDevice::VirtioGpu);
        assert_eq!(Some(display.pci), at(6));
        assert!(display.gpu.is_none() && display.rom.is_none() && display.render_node.is_none());
        assert_eq!(
            display.socket.as_deref(),
            Some(Path::new("/run/l/v/display.sock"))
        );
        assert_eq!((d.tablet, d.usb_keyboard, d.usb), (at(7), true, None));
        assert!(d.ahci_pci.is_none() && d.gic.is_none());
        // No display device: headless, and the xHCI takes the slot after
        // the NIC.
        let mut headless = r.clone();
        headless.display_device = None;
        let h = vm("l", &headless, &riscv_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert!(h.display.is_none());
        assert_eq!(h.tablet, at(6));
        assert!(d.shares.is_empty() && d.audio.is_none() && d.tpm.is_none());
        assert_eq!(d.serial_log_port, ComPort::Com1);
        // The description vmlab-hv reads round-trips.
        let json = serde_json::to_string(&d).unwrap();
        let back: MachineDescription = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
    }

    /// What the riscv64 machine cannot take is refused before a spawn: KVM,
    /// vhost-net, a missing VARS or SBI firmware, virtio-fs shares, and what
    /// validation refuses (a TPM, more than eight vCPUs).
    #[test]
    fn what_a_riscv64_launch_cannot_describe_is_refused() {
        let r = riscv64(r#"profile = "linux-modern""#);
        let refused =
            |paths: &VmPaths, accel| vm("l", &r, paths, accel, &roms()).unwrap_err().to_string();
        assert!(refused(&riscv_paths(), QemuAccel::Kvm).contains("emulator"));
        let mut tap = riscv_paths();
        tap.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![3],
            vhost_fds: vec![4],
        };
        assert!(refused(&tap, QemuAccel::Tcg).contains("without vhost-net"));
        let no_vars = VmPaths {
            ovmf_vars: None,
            ..riscv_paths()
        };
        assert!(refused(&no_vars, QemuAccel::Tcg).contains("VARS"));
        let no_sbi = VmPaths {
            sbi_firmware: None,
            ..riscv_paths()
        };
        assert!(refused(&no_sbi, QemuAccel::Tcg).contains("SBI"));
        let shares = VmPaths {
            hypervisor_shares: vec![crate::qemu::HypervisorShare {
                tag: "s".into(),
                host: "/h".into(),
                readonly: false,
            }],
            ..riscv_paths()
        };
        assert!(refused(&shares, QemuAccel::Tcg).contains("virtio-fs"));
        for body in ["tpm = true", "cpus = 9", "usb = true"] {
            let bad = riscv64(&format!(r#"profile = "linux-modern" {body}"#));
            let err = vm("l", &bad, &riscv_paths(), QemuAccel::Tcg, &roms())
                .unwrap_err()
                .to_string();
            assert!(err.contains("riscv64"), "{body}: {err}");
        }
    }

    /// Phase raspi RV1: a `board = "pi4b"` VM is vmlab-hv's `raspi` machine
    /// of the board, booted by its firmware stage from the VM's one disk as
    /// the SD card, with the board's GENET on the plain stream, the
    /// firmware's framebuffer, the PL011 console and the agent on the mini
    /// UART (com2). The board's defaults fill what the profile leaves: four
    /// vCPUs and 2 GiB.
    #[test]
    fn a_pi4b_vm_is_the_raspi_machine_of_its_board() {
        let r = aarch64(r#"profile = "raspios" board = "pi4b""#);
        assert_eq!(
            (r.cpus, r.memory, r.machine.as_str()),
            (4, 2 << 30, "raspi")
        );
        assert_eq!(r.firmware, None);
        let d = vm("l", &r, &vm_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(
            (d.machine, d.arch, d.accel, d.boot.clone()),
            (
                Machine::Raspi(vmlab_hv_proto::machine::RaspiBoard::Pi4b),
                Arch::Aarch64,
                Accel::Tcg,
                Boot::BoardFirmware {}
            )
        );
        assert_eq!((d.vcpus, d.memory_mib), (4, 2048));
        let [disk] = d.disks.as_slice() else {
            panic!("{:?}", d.disks)
        };
        assert_eq!(
            (disk.bus, disk.id.as_str(), disk.pci, disk.vmstate),
            (DiskBus::Sd, "disk0", None, true)
        );
        let [nic] = d.nics.as_slice() else {
            panic!("{:?}", d.nics)
        };
        assert_eq!((nic.model, nic.pci), (NicModel::Genet, None));
        assert!(matches!(nic.attachment, NicAttachment::Stream { .. }));
        // A NAT segment's jumbo MTU is not described for the board's NIC.
        let mut jumbo = vm_paths();
        jumbo.nics[0].mtu = Some(9000);
        let j = vm("l", &r, &jumbo, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(j.nics[0].mtu, None);
        assert_eq!(
            d.display.as_ref().map(|d| d.device),
            Some(DisplayDevice::Bcm2835Fb)
        );
        let [port] = d.ports.as_slice() else {
            panic!("{:?}", d.ports)
        };
        assert_eq!(port.transport, SerialTransport::Com2);
        assert_eq!(port.name, vmlab_agent_proto::PORT_NAME);
        assert_eq!(
            (d.tablet, d.usb, d.console_pci, d.rtc_base.clone()),
            (None, None, None, None)
        );
        // The boards of B1 take snapshots since RC13; the 3B+'s NIC is its
        // LAN7800, the others' the LAN9514's network function, a USB
        // adapter on the boards without a wired network (Q4).
        for (board, memory, nic) in [
            ("pi3b", 1 << 30, NicModel::Lan9514),
            ("pi3bplus", 1 << 30, NicModel::Lan7800),
            ("pi3aplus", 1 << 29, NicModel::Lan9514),
            ("cm3", 1 << 30, NicModel::Lan9514),
            ("cm3plus", 1 << 30, NicModel::Lan9514),
            ("zero2w", 1 << 29, NicModel::Lan9514),
            // Group B3 since RC17: RP1's Cadence GEM, the agent on RP1's
            // `uart0` (com2); the Pi 500 is made with 8 GiB only.
            ("pi5", 2 << 30, NicModel::CadenceGem),
            ("pi500", 8 << 30, NicModel::CadenceGem),
            ("cm5", 2 << 30, NicModel::CadenceGem),
        ] {
            let r = aarch64(&format!(r#"profile = "raspios" board = "{board}""#));
            assert_eq!(r.memory, memory, "{board}");
            let d = vm("l", &r, &vm_paths(), QemuAccel::Tcg, &roms()).unwrap();
            assert!(d.disks[0].vmstate, "{board}");
            assert_eq!(d.nics[0].model, nic, "{board}");
            assert_eq!(
                d.machine,
                crate::config::model::Board::parse(board).unwrap().machine()
            );
            assert_eq!(d.ports[0].transport, SerialTransport::Com2, "{board}");
        }
    }

    /// Card Z15 (phase asahi N27): a `board = "j274"` VM on the `asahi`
    /// profile is vmlab-hv's `apple` machine: the boot stage loads the VM's
    /// m1n1 Mach-O, the one disk is the ANS2's namespace, the CPU is
    /// `apple-m1`, the NIC the LAN7800 in type C port 0, the display the
    /// boot framebuffer with a USB keyboard and tablet, and the agent rides
    /// the second serial port (com2). The machine's defaults fill what the
    /// profile leaves: four vCPUs and 8 GiB, its smaller size.
    #[test]
    fn a_j274_vm_is_the_apple_machine_booting_its_m1n1() {
        let r = aarch64(r#"profile = "asahi" board = "j274""#);
        assert_eq!(
            (r.cpus, r.memory, r.machine.as_str()),
            (4, 8 << 30, "apple")
        );
        assert_eq!(r.agent_transport, AgentTransport::BoardUart);
        let paths = VmPaths {
            m1n1: Some("/lab/boot/m1n1.macho".into()),
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(
            (d.machine, d.arch, d.accel, d.cpu_model.as_deref()),
            (
                Machine::Apple(vmlab_hv_proto::machine::AppleBoard::J274),
                Arch::Aarch64,
                Accel::Tcg,
                Some("apple-m1")
            )
        );
        assert_eq!(
            d.boot,
            Boot::Kernel {
                kernel: "/lab/boot/m1n1.macho".into(),
                initrd: None,
                cmdline: String::new(),
                dtb: None,
            }
        );
        assert_eq!((d.vcpus, d.memory_mib), (4, 8192));
        let [disk] = d.disks.as_slice() else {
            panic!("{:?}", d.disks)
        };
        assert_eq!(
            (disk.bus, disk.id.as_str(), disk.pci, disk.vmstate),
            (DiskBus::AppleNvme, "disk0", None, true)
        );
        let [nic] = d.nics.as_slice() else {
            panic!("{:?}", d.nics)
        };
        assert_eq!((nic.model, nic.pci), (NicModel::Lan7800, None));
        assert_eq!(
            d.display.as_ref().map(|d| d.device),
            Some(DisplayDevice::AppleBootFb)
        );
        assert!(d.usb_keyboard && d.tablet.is_some());
        let [port] = d.ports.as_slice() else {
            panic!("{:?}", d.ports)
        };
        assert_eq!(
            (port.transport, port.name.as_str()),
            (SerialTransport::Com2, vmlab_agent_proto::PORT_NAME)
        );
        assert_eq!(d.serial_log_port, ComPort::Com1);
        assert_eq!((d.usb, d.rtc_base.clone()), (None, None));
        // Without its Mach-O the machine has nothing to boot.
        let err = vm("l", &r, &vm_paths(), QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(err.to_string().contains("m1n1"), "{err}");
        // Eight cores, the M1's, and 16 GiB are the most it takes.
        let big = aarch64(r#"profile = "asahi" board = "j274" cpus = 8 memory = 16GiB"#);
        let d = vm("l", &big, &paths, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!((d.vcpus, d.memory_mib), (8, 16384));
        for body in ["cpus = 9", "memory = 2GiB", "tpm = true"] {
            let bad = aarch64(&format!(r#"profile = "asahi" board = "j274" {body}"#));
            let err = vm("l", &bad, &paths, QemuAccel::Tcg, &roms())
                .unwrap_err()
                .to_string();
            assert!(err.contains("phase asahi N27"), "{body}: {err}");
        }
    }

    #[test]
    fn root_ramdisk_files_must_be_readable_inside_the_template_boot_set() {
        let dir = tempfile::tempdir().unwrap();
        let boot = dir.path().join("boot");
        std::fs::create_dir(&boot).unwrap();
        let set = crate::template::macos::BootSet::in_dir(&boot);
        for file in set.missing() {
            std::fs::write(file, b"made up").unwrap();
        }
        let r = aarch64(
            r#"profile = "macos-m1" board = "j274"
               root_ramdisk { image = "test.img" trust_cache = "test.cache" }"#,
        );
        let paths = VmPaths {
            macos_boot: Some(set),
            ..vm_paths()
        };
        let describe = || vm("l", &r, &paths, QemuAccel::Tcg, &roms());
        let image = boot.join("test.img");
        let trust_cache = boot.join("test.cache");
        let err = describe().unwrap_err().to_string();
        assert!(err.contains("root_ramdisk image"), "{err}");
        std::fs::write(&image, b"fake disk").unwrap();
        std::fs::create_dir(&trust_cache).unwrap();
        let err = describe().unwrap_err().to_string();
        assert!(err.contains("root_ramdisk trust_cache"), "{err}");
        std::fs::remove_dir(&trust_cache).unwrap();

        let outside = dir.path().join("outside");
        std::fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, &trust_cache).unwrap();
        let err = describe().unwrap_err().to_string();
        assert!(err.contains("inside the boot set"), "{err}");
        std::fs::remove_file(&trust_cache).unwrap();
        std::fs::write(&trust_cache, b"fake cache").unwrap();
        let Boot::AppleKernelCollection { root_ramdisk, .. } = describe().unwrap().boot else {
            panic!("expected a kernel collection")
        };
        assert_eq!(root_ramdisk, Some(AppleRootRamDisk { image, trust_cache }));
    }

    /// Phase macos-m1, A1, A5, A6, A7: a j274 VM on the `macos-m1` profile
    /// boots the macOS boot set of its template through vmlab-hv's boot
    /// stage, on eight cores and 8 GiB, the agent on the second serial port.
    /// An m1n1 beside it and a boot set that lacks a file are refused by
    /// name.
    #[test]
    fn a_macos_m1_vm_boots_the_kernel_collection_of_its_template() {
        let dir = tempfile::tempdir().unwrap();
        let set = crate::template::macos::BootSet::in_dir(dir.path());
        for f in [
            &set.kernelcache,
            &set.device_tree,
            &set.trust_cache,
            &set.sep_firmware,
        ] {
            std::fs::write(f, b"made up").unwrap();
        }
        let r = aarch64(r#"profile = "macos-m1" board = "j274""#);
        assert_eq!((r.cpus, r.memory), (8, 8 << 30));
        assert_eq!(r.agent_transport, AgentTransport::BoardUart);
        let paths = VmPaths {
            macos_boot: Some(set.clone()),
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(d.cpu_model.as_deref(), Some("apple-m1"));
        assert_eq!(
            d.boot,
            Boot::AppleKernelCollection {
                kernelcache: set.kernelcache.clone(),
                trust_cache: set.trust_cache.clone(),
                sep_firmware: set.sep_firmware.clone(),
                device_tree: Some(set.device_tree.clone()),
                stop_at_unknown: false,
                root_ramdisk: None,
                monitors: None,
                release: None,
                cmdline: String::new(),
            }
        );
        // Card #3277: a macOS guest gets the Mac mini's own port, with the
        // MAC of the `nic`, where a Linux guest keeps the LAN7800 (the
        // test above). Without a `nic` the description has none.
        let [nic] = d.nics.as_slice() else {
            panic!("{:?}", d.nics)
        };
        assert_eq!((nic.model, nic.pci), (NicModel::Bcm57762, None));
        assert_eq!(nic.mac, paths.nics[0].mac.to_string());
        let no_nic = VmPaths {
            nics: Vec::new(),
            ..paths.clone()
        };
        let d0 = vm("l", &r, &no_nic, QemuAccel::Tcg, &roms()).unwrap();
        assert!(d0.nics.is_empty());
        let [port] = d.ports.as_slice() else {
            panic!("{:?}", d.ports)
        };
        assert_eq!(port.transport, SerialTransport::Com2);
        assert_eq!(d.apple_pmp_clpc_name, None);
        // TB7 (card #3275): only the build answers flushes before the host
        // synced them, and only of its own disk.
        assert!(d.disks.iter().all(|disk| !disk.synced_by_maker));
        let of_a_build = VmPaths {
            synced_by_build: true,
            ..paths.clone()
        };
        let build = vm("l", &r, &of_a_build, QemuAccel::Tcg, &roms()).unwrap();
        assert!(build.disks.iter().all(|disk| disk.synced_by_maker));
        assert!(!d.has_secrets());

        // Card #2915: the host's PMP device name reaches the description,
        // which then goes through the private pipe; a redacted dump does
        // not hold it. "ZZZ" is a placeholder of ours, not the real name.
        let named = VmPaths {
            apple_pmp_clpc_name: Some(vmlab_hv_proto::machine::ApplePmpName::new("ZZZ")),
            // Card #3267: so does the value of the display firmware.
            apple_dcp_interface: Some(vmlab_hv_proto::machine::AppleDcpInterface::new("12345678")),
            // Card #3678: and the place of the key bags' state.
            apple_sep_state: Some("/lab/.vmlab/vms/v/sep-state".into()),
            // Card #3694: and of the fields for a session.
            apple_sep_session: Some("/lab/.vmlab/vms/v/sep-session".into()),
            ..paths.clone()
        };
        assert!(!format!("{named:?}").contains("ZZZ"));
        assert!(!format!("{named:?}").contains("12345678"));
        let d = vm("l", &r, &named, QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!(
            d.apple_pmp_clpc_name.as_ref().map(|n| n.expose()),
            Some("ZZZ")
        );
        assert_eq!(d.apple_dcp_interface, named.apple_dcp_interface);
        assert_eq!(d.apple_sep_state, named.apple_sep_state);
        assert_eq!(d.apple_sep_session, named.apple_sep_session);
        assert!(d.has_secrets());
        assert!(
            !serde_json::to_string(&d.redacted())
                .unwrap()
                .contains("ZZZ")
        );
        assert!(
            !serde_json::to_string(&d.redacted())
                .unwrap()
                .contains("12345678")
        );

        let both = VmPaths {
            m1n1: Some("/lab/boot/m1n1.macho".into()),
            ..paths.clone()
        };
        let err = vm("l", &r, &both, QemuAccel::Tcg, &roms())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not an m1n1 Mach-O") && err.contains("A7"),
            "{err}"
        );

        // The two monitors of a 27.3.1 template go with the set.
        let release = crate::template::macos::Version::V27_3_1;
        let six = crate::template::macos::BootSet::of_release(dir.path(), release);
        let paths_of_six = VmPaths {
            macos_boot: Some(six.clone()),
            ..paths.clone()
        };
        let boot = |paths| vm("l", &r, paths, QemuAccel::Tcg, &roms()).map(|d| d.boot);
        let err = boot(&paths_of_six).unwrap_err().to_string();
        assert!(err.contains("macos-sptm.im4p, "), "{err}");
        let [sptm, txm] = six.monitors.clone().unwrap();
        for file in [&sptm, &txm] {
            std::fs::write(file, b"made up").unwrap();
        }
        let Boot::AppleKernelCollection {
            monitors, release, ..
        } = boot(&paths_of_six).unwrap()
        else {
            panic!("no kernel collection");
        };
        assert_eq!(monitors, Some(AppleMonitors { sptm, txm }));
        assert_eq!(release.as_deref(), Some("27.3.1"));

        std::fs::remove_file(&set.sep_firmware).unwrap();
        let err = vm("l", &r, &paths, QemuAccel::Tcg, &roms())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("lacks its boot set") && err.contains("macos-sep-firmware"),
            "{err}"
        );
        std::fs::write(&set.sep_firmware, b"made up").unwrap();
    }

    /// Card #3019: a `gpu { mode = "agx" }` on a `macos-m1` VM is the M1's
    /// GPU on the picked render node, with the callbacks and the endpoints
    /// of the display coprocessor that Apple's display driver needs, and
    /// never `dpdev` or `hdcp`. Without the block the machine is the one it
    /// was: no GPU and no list. The keyboard and the tablet are there both
    /// times. Linux on the same machine gets no list.
    #[test]
    fn a_gpu_on_a_macos_m1_vm_brings_the_lists_of_the_display_coprocessor() {
        let dir = tempfile::tempdir().unwrap();
        let set = crate::template::macos::BootSet::in_dir(dir.path());
        for file in set.missing() {
            std::fs::write(file, b"made up").unwrap();
        }
        let paths = VmPaths {
            macos_boot: Some(set),
            gpu_render_node: Some("/dev/dri/renderD129".into()),
            ..vm_paths()
        };
        let describe = |body: &str, paths: &VmPaths| {
            let r = aarch64(&format!(r#"profile = "macos-m1" board = "j274" {body}"#));
            vm("l", &r, paths, QemuAccel::Tcg, &roms())
        };
        let with = describe(r#"gpu { mode = "agx" }"#, &paths).unwrap();
        let display = with.display.as_ref().unwrap();
        assert_eq!(
            (display.device, display.gpu, display.render_node.as_deref()),
            (
                DisplayDevice::AppleBootFb,
                Some(GpuMode::Agx),
                Some(Path::new("/dev/dri/renderD129"))
            )
        );
        assert_eq!(with.dcp_callbacks, MACOS_DCP_CALLBACKS);
        assert_eq!(with.apple_dcp_endpoints, MACOS_DCP_ENDPOINTS);
        for ends_the_boot in [AppleDcpEndpoint::Dpdev, AppleDcpEndpoint::Hdcp] {
            assert!(!with.apple_dcp_endpoints.contains(&ends_the_boot));
        }
        assert!(with.usb_keyboard && with.tablet.is_some());

        // The machine without the block differs in these three alone.
        let without = describe("", &paths).unwrap();
        assert_eq!(without.dcp_callbacks, Vec::<String>::new());
        assert_eq!(without.apple_dcp_endpoints, Vec::new());
        let mut same = with.clone();
        same.dcp_callbacks.clear();
        same.apple_dcp_endpoints.clear();
        let display = same.display.as_mut().unwrap();
        (display.gpu, display.render_node) = (None, None);
        assert_eq!(same, without);

        // Card #3429: `audio = true` adds the USB sound device on the VM's
        // own host node, and changes nothing else. Without it no `audio` is
        // in the description that vmlab-hv reads.
        let sound = describe("audio = true", &paths).unwrap();
        assert_eq!(
            sound.audio,
            Some(Audio {
                pci: None,
                device: AudioDevice::Usb,
                microphone: false,
                node_name: "vmlab.l.t".into(),
                node_description: "vmlab l/t".into(),
            })
        );
        let quiet = MachineDescription {
            audio: None,
            ..sound
        };
        assert_eq!(quiet, without);
        let err = describe("audio = true microphone = true", &paths).unwrap_err();
        assert!(err.to_string().contains("a microphone"), "{err}");
        let linux = aarch64(r#"profile = "asahi" board = "j274" audio = true"#);
        let err = vm("l", &linux, &vm_paths(), QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(err.to_string().contains("only the `macos-m1`"), "{err}");

        let unresolved = VmPaths {
            gpu_render_node: None,
            ..paths.clone()
        };
        let err = describe(r#"gpu { mode = "agx" }"#, &unresolved).unwrap_err();
        assert!(err.to_string().contains("render node"), "{err}");

        let linux = aarch64(r#"profile = "asahi" board = "j274" gpu { mode = "agx" }"#);
        let paths = VmPaths {
            m1n1: Some("/lab/boot/m1n1.macho".into()),
            macos_boot: None,
            ..paths
        };
        let d = vm("l", &linux, &paths, QemuAccel::Tcg, &roms()).unwrap();
        assert!(d.dcp_callbacks.is_empty() && d.apple_dcp_endpoints.is_empty());
    }

    /// Card GZ12 (GS1-GPU.md GF18, GF19): a `gpu { mode = "agx" }` on the
    /// Apple M1 machine is `gpu = "agx"` beside its boot framebuffer, on the
    /// render node of the host GPU the lab daemon picked; without a render
    /// node, or with any other mode, nothing is described. Without a `gpu
    /// {}` the display has no GPU, as before.
    #[test]
    fn an_agx_gpu_on_the_m1_renders_on_the_picked_render_node() {
        let r = aarch64(r#"profile = "asahi" board = "j274" gpu { mode = "agx" }"#);
        let paths = VmPaths {
            m1n1: Some("/lab/boot/m1n1.macho".into()),
            gpu_render_node: Some("/dev/dri/renderD129".into()),
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Tcg, &roms()).unwrap();
        let display = d.display.as_ref().unwrap();
        assert_eq!(
            (display.device, display.gpu, display.render_node.as_deref()),
            (
                DisplayDevice::AppleBootFb,
                Some(GpuMode::Agx),
                Some(std::path::Path::new("/dev/dri/renderD129"))
            )
        );
        assert_eq!(
            display.vram_bytes,
            vmlab_hv_proto::machine::default_gpu_vram_bytes()
        );
        let unresolved = VmPaths {
            gpu_render_node: None,
            ..paths.clone()
        };
        let err = vm("l", &r, &unresolved, QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(err.to_string().contains("render node"), "{err}");
        for mode in ["virgl", "vulkan"] {
            let other = aarch64(&format!(
                r#"profile = "asahi" board = "j274" gpu {{ mode = "{mode}" }}"#
            ));
            let err = vm("l", &other, &paths, QemuAccel::Tcg, &roms())
                .unwrap_err()
                .to_string();
            assert!(err.contains("mode = \"agx\""), "{mode}: {err}");
        }
        let bare = aarch64(r#"profile = "asahi" board = "j274""#);
        let d = vm("l", &bare, &paths, QemuAccel::Tcg, &roms()).unwrap();
        let display = d.display.as_ref().unwrap();
        assert_eq!((display.gpu, display.render_node.as_deref()), (None, None));
        // A Raspberry Pi has no GPU, and an x86 VM is not the M1.
        let pi = aarch64(r#"profile = "raspios" board = "pi4b" gpu { mode = "agx" }"#);
        assert!(vm("l", &pi, &paths, QemuAccel::Tcg, &roms()).is_err());
        let pc = declared(
            r#"profile = "linux-modern" firmware = "seabios" gpu { mode = "agx" }"#,
            None,
        );
        let err = vm("l", &pc, &gpu_paths(), QemuAccel::Kvm, &roms())
            .unwrap_err()
            .to_string();
        assert!(err.contains("j274"), "{err}");
    }

    /// What a board machine cannot take is refused before a spawn: KVM, a
    /// TAP, a CD-ROM, a RAM size the board is not made with.
    #[test]
    fn what_a_board_launch_cannot_describe_is_refused() {
        let r = aarch64(r#"profile = "raspios" board = "pi4b""#);
        let refused =
            |paths: &VmPaths, accel| vm("l", &r, paths, accel, &roms()).unwrap_err().to_string();
        assert!(refused(&vm_paths(), QemuAccel::Kvm).contains("emulator"));
        let mut tap = vm_paths();
        tap.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![3],
            vhost_fds: vec![],
        };
        assert!(refused(&tap, QemuAccel::Tcg).contains("stream socket"));
        let cd = VmPaths {
            cdroms: vec!["/iso/a.iso".into()],
            ..vm_paths()
        };
        assert!(refused(&cd, QemuAccel::Tcg).contains("one disk"));
        let big = aarch64(r#"profile = "raspios" board = "pi400" memory = 2GiB"#);
        let err = vm("l", &big, &vm_paths(), QemuAccel::Tcg, &roms()).unwrap_err();
        assert!(err.to_string().contains("4096MiB"), "{err}");
    }

    /// The `q35-seabios-linux-modern` shape: linux-modern on SeaBIOS, as the
    /// Ubuntu 26.04 and AlmaLinux 10 templates declare it.
    fn seabios_modern() -> Resolved {
        declared(r#"profile = "linux-modern" firmware = "seabios""#, None)
    }

    fn at(device: u8) -> Option<PciAddress> {
        Some(PciAddress {
            bus: 0,
            device,
            function: 0,
        })
    }

    #[test]
    fn balloon_uses_the_next_pci_slot_and_starts_empty() {
        let hw = declared(
            r#"profile = "linux-modern" firmware = "seabios" balloon = true"#,
            None,
        );
        let d = vm("l", &hw, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        let balloon = d.balloon.unwrap();
        assert_eq!(balloon.pci, at(6));
        assert_eq!(balloon.target_mib, None);
    }

    /// vmlab-hv's `docs/hwref/q35-seabios-linux-modern` capture of QEMU's
    /// q35 for the same argv: virtio-serial 00:01.0, virtio-blk 00:02.0,
    /// virtio-net 00:03.0, virtio-vga 00:04.0; the tablet's xHCI takes the
    /// next slot (HV phase-2 D6), as in vmlab-hv's S1 acceptance test.
    #[test]
    fn a_seabios_linux_vm_takes_the_slots_qemu_gives_it() {
        let d = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert!(d.fw_cfg.is_empty());
        assert_eq!(d.machine, Machine::Q35);
        // A guest reset happens in place, as under QEMU.
        assert!(!d.exit_on_reset);
        assert_eq!(d.name, "vmlab:l/t");
        assert_eq!((d.vcpus, d.memory_mib), (2, 4096));
        assert_eq!(d.cpu, CpuPolicy::Host);
        assert_eq!(d.console_pci, at(1));
        assert_eq!(d.disks[0].pci, at(2));
        assert_eq!(d.nics[0].pci, at(3));
        let display = d.display.as_ref().unwrap();
        assert_eq!(display.device, DisplayDevice::VirtioVga);
        assert_eq!(display.pci, at(4).unwrap());
        assert_eq!(
            display.rom.as_deref(),
            Some(Path::new("/usr/share/qemu/vgabios-virtio.bin"))
        );
        assert_eq!(d.tablet, at(5));
        assert_eq!(d.ahci_pci, Some(AHCI));
        // The sockets every consumer looks for, named explicitly.
        assert_eq!(
            display.socket.as_deref(),
            Some(Path::new("/run/l/v/display.sock"))
        );
        assert_eq!(
            display.vnc_socket.as_deref(),
            Some(Path::new("/run/l/v/vnc.sock"))
        );

        // SeaBIOS from the host, booting the disk the capture's bootorder
        // names.
        assert_eq!(
            d.boot,
            Boot::Firmware {
                boot_menu: false,
                firmware: FirmwareKind::Seabios,
                code: "/usr/share/qemu/bios-256k.bin".into(),
                vars: None,
                secure_boot: false,
                bootorder: vec!["/pci@i0cf8/scsi@2/disk@0,0".into()],
                sbi: None,
            }
        );
        // disk0 is the linked clone and carries the vmstate.
        assert_eq!(d.disks.len(), 1);
        assert_eq!(d.disks[0].id, "disk0");
        assert!(d.disks[0].vmstate && !d.disks[0].read_only);
        assert_eq!(d.disks[0].format, DiskFormat::Qcow2);
        assert_eq!(
            d.disks[0].path.as_deref(),
            Some(Path::new("/lab/.vmlab/vms/v/disk0.qcow2"))
        );
        // The agent port, the NIC's MAC, socket and iPXE ROM.
        assert_eq!(d.ports.len(), 1);
        assert_eq!(d.ports[0].name, "vmlab.agent.0");
        assert_eq!(d.nics[0].mac, "52:54:00:00:00:01");
        assert_eq!(d.nics[0].mtu, None);
        assert_eq!(
            d.nics[0].rom.as_deref(),
            Some(Path::new("/fw/x86_64/1af41000.rom"))
        );
        assert!(d.shares.is_empty() && d.tpm.is_none() && d.hyperv.is_empty());
    }

    /// QEMU's q35 creates its default std VGA with the machine, ahead of
    /// every `-device`, so a profile naming no display shifts the rest by
    /// one; one naming `std` puts the VGA in argv order.
    #[test]
    fn std_vga_sits_where_qemu_puts_it() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" display = "std""#,
            None,
        );
        let d = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        let display = d.display.unwrap();
        assert_eq!(display.device, DisplayDevice::StdVga);
        assert_eq!(display.pci, at(4).unwrap());
        assert_eq!(
            display.rom.as_deref(),
            Some(Path::new("/usr/share/qemu/vgabios-stdvga.bin"))
        );

        // A profile that names no display.
        let silent = crate::profiles::Profile {
            name: "silent".into(),
            machine: Some(crate::profiles::Machine::Q35),
            firmware: Some(crate::profiles::FirmwareKind::Seabios),
            ..Default::default()
        };
        let r = declared(r#"profile = "silent""#, Some(silent));
        assert_eq!(r.display_device, None);
        let d = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.display.unwrap().pci, at(1).unwrap());
        assert_eq!(
            (d.console_pci, d.disks[0].pci, d.nics[0].pci, d.tablet),
            (at(2), at(3), at(4), at(5))
        );
    }

    /// AHCI disks take the ports from 0 and the CD-ROMs carry on after
    /// them, as `ide_slot` places them under QEMU; SeaBIOS boots the
    /// install media first (`bootindex` 0…), then the disks (50…).
    #[test]
    fn ahci_disks_cdroms_and_the_boot_order() {
        let sata = crate::profiles::Profile {
            name: "sata".into(),
            machine: Some(crate::profiles::Machine::Q35),
            firmware: Some(crate::profiles::FirmwareKind::Seabios),
            disk_bus: Some(crate::profiles::DiskBus::Sata),
            display: Some("std".into()),
            ..Default::default()
        };
        let r = declared(r#"profile = "sata""#, Some(sata));
        let mut p = vm_paths();
        p.extra_disks = vec![("data".into(), "/lab/.vmlab/vms/v/data.qcow2".into())];
        p.cdroms = vec!["/lab/install.iso".into(), "/lab/.vmlab/media/m.iso".into()];
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        let disks: Vec<_> = d
            .disks
            .iter()
            .map(|d| (d.id.as_str(), d.bus, d.port, d.cdrom, d.pci, d.vmstate))
            .collect();
        assert_eq!(
            disks,
            vec![
                ("disk0", DiskBus::Ahci, Some(0), false, None, true),
                ("disk1", DiskBus::Ahci, Some(1), false, None, false),
                ("cd0", DiskBus::Ahci, Some(2), true, None, false),
                ("cd1", DiskBus::Ahci, Some(3), true, None, false),
            ]
        );
        assert!(d.disks[2].read_only && d.disks[2].format == DiskFormat::Raw);
        // `eject_cdrom()` addresses the install CD-ROM, `cdroms[0]`, by id.
        let install = d.disks.iter().find(|d| d.id == INSTALL_CDROM_ID).unwrap();
        assert_eq!(
            install.path.as_deref(),
            Some(std::path::Path::new("/lab/install.iso"))
        );
        // With no virtio disks the NIC moves up a slot.
        assert_eq!(d.nics[0].pci, at(2));
        let Boot::Firmware { bootorder, .. } = &d.boot else {
            panic!("{:?}", d.boot)
        };
        assert_eq!(
            bootorder,
            &[
                "/pci@i0cf8/pci8086,2922@1f,2/drive@2/disk@0",
                "/pci@i0cf8/pci8086,2922@1f,2/drive@3/disk@0",
                "/pci@i0cf8/pci8086,2922@1f,2/drive@0/disk@0",
                "/pci@i0cf8/pci8086,2922@1f,2/drive@1/disk@0",
            ]
        );
    }

    /// Two virtio disks take consecutive slots; the extras follow disk0 in
    /// the boot order. A jumbo MTU, a fixed clock and `nested` pass through.
    #[test]
    fn virtio_extras_mtu_clock_and_nested() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" nested = true clock = "2020-01-02T03:04:05+02:00""#,
            None,
        );
        let mut p = vm_paths();
        p.extra_disks = vec![("data".into(), "/lab/.vmlab/vms/v/data.qcow2".into())];
        p.nics[0].mtu = Some(9000);
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            (d.disks[0].pci, d.disks[1].pci, d.nics[0].pci),
            (at(2), at(3), at(4))
        );
        assert_eq!(d.nics[0].mtu, Some(9000));
        assert_eq!(d.cpu, CpuPolicy::Nested);
        assert_eq!(d.rtc_base.as_deref(), Some("2020-01-02T01:04:05Z"));
        let Boot::Firmware { bootorder, .. } = &d.boot else {
            panic!()
        };
        assert_eq!(
            bootorder,
            &["/pci@i0cf8/scsi@2/disk@0,0", "/pci@i0cf8/scsi@3/disk@0,0"]
        );
    }

    /// Without an iPXE build the NICs carry no option ROM: no network boot.
    #[test]
    fn no_ipxe_build_means_no_nic_rom() {
        let roms = HostRoms {
            ipxe_virtio: None,
            ..roms()
        };
        let d = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms).unwrap();
        assert_eq!(d.nics[0].rom, None);
    }

    /// What the launch alone knows, refused before a spawn.
    #[test]
    fn what_the_launch_cannot_describe_is_refused() {
        let refused = |r: &ResolvedVm, p: &VmPaths, accel, roms: &HostRoms| {
            format!("{:#}", vm("l", r, p, accel, roms).unwrap_err())
        };
        let ok = seabios_modern();
        // OVMF without the paths the lab daemon assembles for it.
        let ovmf = resolved_vm("linux-modern", "x86_64");
        assert!(refused(&ovmf, &vm_paths(), QemuAccel::Kvm, &roms()).contains("VARS"));
        assert!(refused(&ok, &vm_paths(), QemuAccel::Tcg, &roms()).contains("KVM"));
        let no_bios = HostRoms {
            seabios: None,
            ..roms()
        };
        assert!(refused(&ok, &vm_paths(), QemuAccel::Kvm, &no_bios).contains("bios-256k.bin"));
        let mut tap = vm_paths();
        tap.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![10],
            vhost_fds: vec![],
        };
        assert!(refused(&ok, &tap, QemuAccel::Kvm, &roms()).contains("queue counts"));
        // An emulated pc NIC takes the plain stream only.
        let legacy = resolved_vm("windows-legacy", "x86_64");
        let mut legacy_tap = vm_paths();
        legacy_tap.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![10],
            vhost_fds: vec![],
        };
        assert!(
            refused(&legacy, &legacy_tap, QemuAccel::Kvm, &roms()).contains("stream socket only")
        );
        let qxl = declared(
            r#"profile = "linux-modern" firmware = "seabios" display = "qxl""#,
            None,
        );
        assert!(refused(&qxl, &vm_paths(), QemuAccel::Kvm, &roms()).contains("qxl-vga"));
    }

    /// The file vmlab-hv parses with `deny_unknown_fields`.
    #[test]
    fn a_vm_description_round_trips_as_json() {
        let d = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        let json = serde_json::to_string(&d).unwrap();
        let back: MachineDescription = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
        assert!(json.contains(r#""machine":"q35""#), "{json}");
    }

    #[test]
    fn tap_description_defers_descriptor_installation_until_control_connects() {
        let resolved = seabios_modern();
        let mut paths = vm_paths();
        paths.nics[0].backend = NicBackend::TapQueues {
            tap_fds: vec![10, 11],
            vhost_fds: vec![12, 13],
        };
        let description = vm("l", &resolved, &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            description.nics[0].attachment,
            NicAttachment::TapRaw { queue_pairs: 2 }
        );
        let json = serde_json::to_string(&description).unwrap();
        assert!(!json.contains("tap_fds"));
        let attachment =
            serde_json::to_value(&description).unwrap()["nics"][0]["attachment"].clone();
        assert_eq!(attachment["kind"], "tap_raw");
        assert_eq!(attachment["queue_pairs"], 2);
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            description
        );
    }

    // -- OVMF, secure boot, TPM, Hyper-V (phase 2c) -----------------------

    #[test]
    fn pinned_tsc_description_is_invariant_and_round_trips() {
        for profile in ["linux-modern", "windows-11"] {
            let resolved = declared(&format!(r#"profile = "{profile}" tsc = "host""#), None);
            let mut paths = ovmf_paths(profile == "windows-11");
            paths.tsc_hz = Some(4_291_956_000);
            let desc = vm("l", &resolved, &paths, QemuAccel::Kvm, &roms()).unwrap();
            assert!(desc.invtsc);
            assert_eq!(desc.tsc_khz, Some(4_291_956));
            assert!(!desc.vmware_cpuid_freq);
            assert_eq!(
                serde_json::from_str::<MachineDescription>(&serde_json::to_string(&desc).unwrap())
                    .unwrap(),
                desc
            );
        }
    }

    #[test]
    fn pinned_tsc_description_requires_an_exact_nonzero_khz_pin() {
        let resolved = declared(
            r#"profile = "linux-modern" firmware = "seabios" tsc = "host""#,
            None,
        );
        for hz in [
            None,
            Some(0),
            Some(4_291_956_001),
            Some(u64::from(u32::MAX) * 1000 + 1000),
        ] {
            let mut paths = vm_paths();
            paths.tsc_hz = hz;
            let error = vm("l", &resolved, &paths, QemuAccel::Kvm, &roms()).unwrap_err();
            assert!(
                error.to_string().contains("TSC frequency"),
                "{hz:?}: {error}"
            );
        }
        let mut paths = vm_paths();
        paths.tsc_hz = Some(4_291_956_000);
        let desc = vm("l", &seabios_modern(), &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert!(!desc.invtsc);
        assert_eq!(desc.tsc_khz, None);
    }

    /// The paths the lab daemon assembles for an OVMF VM: the CODE image its
    /// firmware lookup chose, the VM's own VARS copy, and swtpm's socket.
    fn ovmf_paths(tpm: bool) -> VmPaths {
        VmPaths {
            firmware_code: Some("/fw/x86_64/OVMF_CODE_4M.secboot.fd".into()),
            ovmf_vars: Some("/lab/.vmlab/vms/v/OVMF_VARS.fd".into()),
            tpm_sock: tpm.then(|| "/run/l/v/tpm.sock".into()),
            ..vm_paths()
        }
    }

    const QEMU_HYPERV: [HyperV; 12] = [
        HyperV::Relaxed,
        HyperV::Vapic,
        HyperV::Spinlocks,
        HyperV::Vpindex,
        HyperV::Runtime,
        HyperV::Time,
        HyperV::Synic,
        HyperV::Stimer,
        HyperV::Frequencies,
        HyperV::Reset,
        HyperV::Tlbflush,
        HyperV::Ipi,
    ];

    /// Windows 11 with `secure_boot = true`, as QEMU runs it: OVMF's
    /// secure-boot CODE with the VM's own VARS, secure boot on, the TPM on swtpm's socket, QEMU's enlightenments
    /// in QEMU's order, no `bootorder` (OVMF keeps its own), and the EFI iPXE
    /// image on the NIC. The slots are SeaBIOS's: firmware changes none.
    #[test]
    fn windows_11_is_ovmf_secure_boot_tpm_and_hyperv() {
        let r = declared(r#"profile = "windows-11" secure_boot = true"#, None);
        let d = vm("l", &r, &ovmf_paths(true), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            d.boot,
            Boot::Firmware {
                boot_menu: false,
                firmware: FirmwareKind::Ovmf,
                code: "/fw/x86_64/OVMF_CODE_4M.secboot.fd".into(),
                vars: Some("/lab/.vmlab/vms/v/OVMF_VARS.fd".into()),
                secure_boot: true,
                bootorder: Vec::new(),
                sbi: None,
            }
        );
        assert_eq!(
            d.tpm,
            Some(Tpm {
                socket: "/run/l/v/tpm.sock".into()
            })
        );
        assert_eq!(d.hyperv, QEMU_HYPERV.to_vec());
        assert_eq!(
            d.nics[0].rom.as_deref(),
            Some(Path::new("/fw/x86_64/virtio-net.rom"))
        );
        assert_eq!(
            (d.console_pci, d.disks[0].pci, d.nics[0].pci, d.tablet),
            (at(1), at(2), at(3), at(5))
        );
        assert_eq!(d.display.unwrap().pci, at(4).unwrap());
    }

    /// The shipped windows-11 profile keeps UEFI and the TPM but leaves
    /// secure boot off: Windows 11 setup needs firmware that can do it, not
    /// firmware that enforces it. So it boots the secure-boot build, which
    /// needs SMM and the SMM-only store, on a blank store (setup mode);
    /// the plain profile `linux-modern` boots neither.
    #[test]
    fn windows_11_profile_boots_the_secure_boot_build_with_secure_boot_off() {
        let r = declared(r#"profile = "windows-11""#, None);
        assert!(!r.secure_boot && r.secure_boot_firmware);
        let d = vm("l", &r, &ovmf_paths(true), QemuAccel::Kvm, &roms()).unwrap();
        let Boot::Firmware {
            firmware,
            secure_boot,
            ..
        } = d.boot
        else {
            panic!("windows-11 boots firmware")
        };
        assert_eq!(firmware, FirmwareKind::Ovmf);
        assert!(secure_boot, "the secure-boot build runs under SMM");
        assert!(d.tpm.is_some());

        let r = declared(r#"profile = "linux-modern""#, None);
        assert!(!r.secure_boot && !r.secure_boot_firmware);
    }

    /// The macos profile is described as vmlab-hv's macOS P1 acceptance test
    /// describes the template: console 00:01.0, virtio-net 00:02.0 (plain,
    /// single queue), VMware SVGA 00:03.0 without a VGA BIOS, the tablet's
    /// xHCI 00:04.0 with a USB keyboard, AHCI disks, the pinned Skylake model
    /// with VMware's frequency leaf, the `macos` MSR policy, SMBIOS type 2
    /// and the Apple SMC serving the host's key.
    #[test]
    fn macos_is_described_as_the_hypervisors_acceptance_test_boots_it() {
        let r = declared(r#"profile = "macos""#, None);
        let mut paths = ovmf_paths(false);
        paths.tsc_hz = Some(2_995_200_000);
        let key = "FAKE".repeat(16);
        paths.apple_smc_osk = Some(crate::config::host::AppleSmcOsk::parse(key.clone()).unwrap());
        let d = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.cpu_model.as_deref(), Some("Skylake-Client-v4"));
        assert!(d.vmware_cpuid_freq && d.invtsc && d.usb_keyboard && d.smbios_type2);
        assert_eq!(d.tsc_khz, Some(2_995_200));
        assert_eq!(d.msr_policy, MsrPolicy::Macos);
        assert_eq!(
            d.applesmc.as_ref().map(|s| s.osk.as_str()),
            Some(key.as_str())
        );
        assert!(
            !format!("{d:?}").contains(&key),
            "Debug never shows the key"
        );
        assert!(
            !serde_json::to_string(&d.redacted()).unwrap().contains(&key),
            "the redacted dump never holds the key"
        );
        let display = d.display.as_ref().unwrap();
        assert_eq!(display.device, DisplayDevice::VmwareSvga);
        assert_eq!(display.rom, None);
        assert_eq!(
            (d.console_pci, d.nics[0].pci, Some(display.pci), d.tablet),
            (at(1), at(2), at(3), at(4))
        );
        assert_eq!(
            d.nics[0].attachment,
            NicAttachment::Stream {
                socket: "/run/l/v/nic0.sock".into()
            }
        );
        assert_eq!(d.disks[0].bus, DiskBus::Ahci);
        assert!(d.hyperv.is_empty());

        // Without the host key the description is refused, as validation
        // refuses the machine before it gets here.
        paths.apple_smc_osk = None;
        let error = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap_err();
        assert!(error.to_string().contains("host.apple.smc_osk"), "{error}");
        // Another guest gets none of it.
        let linux = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert!(linux.cpu_model.is_none() && linux.applesmc.is_none() && !linux.usb_keyboard);
        assert_eq!(linux.msr_policy, MsrPolicy::Fault);
    }

    #[test]
    fn patched_ovmf_receives_connection_hints() {
        let r = declared(r#"profile = "windows-11""#, None);
        let mut p = ovmf_paths(true);
        p.firmware_boot_hints = true;
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        let Boot::Firmware { bootorder, .. } = d.boot else {
            panic!()
        };
        assert_eq!(
            bootorder,
            ["/pci@i0cf8/scsi@2/disk@0,0", "/pci@i0cf8/ethernet@3"]
        );
    }

    #[test]
    fn ovmf_resolution_is_decimal_inline_fw_cfg_without_a_boot_menu() {
        let r = declared(r#"profile = "windows-11""#, None);
        let mut p = ovmf_paths(true);
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert!(d.fw_cfg.is_empty());
        p.firmware_resolution = Some((1024, 768));
        p.bootsplash = Some("/lab/splash.jpg".into());
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            d.fw_cfg,
            vec![
                FwCfgFile {
                    name: "opt/vmlab/gop-width".into(),
                    source: FwCfgSource::Inline {
                        bytes: b"1024".to_vec()
                    }
                },
                FwCfgFile {
                    name: "opt/vmlab/gop-height".into(),
                    source: FwCfgSource::Inline {
                        bytes: b"768".to_vec()
                    }
                },
            ]
        );
        assert!(matches!(
            d.boot,
            Boot::Firmware {
                boot_menu: false,
                ..
            }
        ));
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            d
        );
    }

    /// Card #2888: a VM's own boot logo reaches vmlab's EDK2 builds as the
    /// fw_cfg file they read it from, on x86_64 OVMF, aarch64 AAVMF and
    /// riscv64 RISCV_VIRT; without one the description carries no file, and
    /// the firmware shows its compiled-in logo.
    #[test]
    fn an_edk2_boot_logo_is_its_fw_cfg_file_on_each_architecture() {
        let logo = FwCfgFile {
            name: "etc/vmlab/boot-logo.bmp".into(),
            source: FwCfgSource::File {
                path: "/lab/.vmlab/vms/v/bootlogo.bmp".into(),
            },
        };
        let with_logo = |mut p: VmPaths| {
            p.boot_logo = Some("/lab/.vmlab/vms/v/bootlogo.bmp".into());
            p
        };

        let x86 = declared(r#"profile = "windows-11""#, None);
        let d = vm("l", &x86, &ovmf_paths(true), QemuAccel::Kvm, &roms()).unwrap();
        assert!(d.fw_cfg.is_empty());
        let mut p = with_logo(ovmf_paths(true));
        let d = vm("l", &x86, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.fw_cfg, vec![logo.clone()]);
        p.firmware_resolution = Some((1024, 768));
        let d = vm("l", &x86, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.fw_cfg[0], logo);
        assert_eq!(d.fw_cfg.len(), 3);

        let arm = aarch64(r#"profile = "linux-modern""#);
        let d = vm("l", &arm, &aavmf_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert!(d.fw_cfg.is_empty());
        let d = vm(
            "l",
            &arm,
            &with_logo(aavmf_paths()),
            QemuAccel::Tcg,
            &roms(),
        )
        .unwrap();
        assert_eq!((d.machine, d.arch), (Machine::Virt, Arch::Aarch64));
        assert_eq!(d.fw_cfg, vec![logo.clone()]);

        let rv = riscv64(r#"profile = "linux-modern""#);
        let d = vm("l", &rv, &riscv_paths(), QemuAccel::Tcg, &roms()).unwrap();
        assert!(d.fw_cfg.is_empty());
        let d = vm("l", &rv, &with_logo(riscv_paths()), QemuAccel::Tcg, &roms()).unwrap();
        assert_eq!((d.machine, d.arch), (Machine::Virt, Arch::Riscv64));
        assert_eq!(d.fw_cfg, vec![logo]);
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            d
        );
    }

    #[test]
    fn seabios_splash_matches_qemu_post_and_stock_delay_settings() {
        let r = declared(r#"profile = "linux-modern" firmware = "seabios""#, None);
        for bundled in [true, false] {
            let mut p = vm_paths();
            p.bootsplash = Some("/lab/with,comma/splash.jpg".into());
            p.seabios_code = bundled.then(|| "/fw/bios-vmlab-q35.bin".into());
            p.firmware_resolution = Some((1024, 768));
            let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
            let delay: u16 = if bundled { 0 } else { 1000 };
            assert_eq!(
                d.fw_cfg,
                vec![
                    FwCfgFile {
                        name: "bootsplash.jpg".into(),
                        source: FwCfgSource::File {
                            path: p.bootsplash.unwrap()
                        }
                    },
                    FwCfgFile {
                        name: "etc/boot-menu-wait".into(),
                        source: FwCfgSource::Inline {
                            bytes: delay.to_le_bytes().to_vec()
                        }
                    },
                ]
            );
            let Boot::Firmware {
                boot_menu, code, ..
            } = d.boot
            else {
                panic!()
            };
            assert_eq!(boot_menu, !bundled);
            assert_eq!(
                code,
                if bundled {
                    PathBuf::from("/fw/bios-vmlab-q35.bin")
                } else {
                    roms().seabios.unwrap()
                }
            );
        }
    }

    /// The APICv/AVIC host adds `avic`, as QEMU's `-cpu` gains `hv-avic`.
    #[test]
    fn avic_follows_the_hosts_apic_virtualization() {
        let r = declared(r#"profile = "windows-10""#, None);
        let mut p = ovmf_paths(false);
        p.apic_virtualization = true;
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        let mut want = QEMU_HYPERV.to_vec();
        want.push(HyperV::Avic);
        assert_eq!(d.hyperv, want);
        // Windows 10: no TPM, no secure boot.
        assert_eq!(d.tpm, None);
        let Boot::Firmware { secure_boot, .. } = d.boot else {
            panic!()
        };
        assert!(!secure_boot);
    }

    /// The QEMU flags are the one list: each maps onto an enlightenment
    /// vmlab-hv knows, so a flag added there cannot be dropped silently here.
    #[test]
    fn every_qemu_enlightenment_maps_onto_vmlab_hv() {
        let r = declared(r#"profile = "windows-10""#, None);
        assert_eq!(hyperv_list(&r, false).unwrap().len(), QEMU_HYPERV.len());
        // A Linux profile asks for none.
        let linux = declared(r#"profile = "linux-modern""#, None);
        assert!(hyperv_list(&linux, true).unwrap().is_empty());
    }

    /// UEFI Linux without secure boot: OVMF's plain CODE, the VM's VARS, no
    /// TPM, no enlightenments; `secure_boot = true` on the VM turns it on.
    #[test]
    fn uefi_linux_with_and_without_secure_boot() {
        let r = declared(r#"profile = "linux-modern""#, None);
        let mut p = ovmf_paths(false);
        p.firmware_code = Some("/fw/x86_64/OVMF_CODE_4M.fd".into());
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        let Boot::Firmware {
            firmware,
            code,
            secure_boot,
            ..
        } = &d.boot
        else {
            panic!()
        };
        assert_eq!(*firmware, FirmwareKind::Ovmf);
        assert_eq!(code, &PathBuf::from("/fw/x86_64/OVMF_CODE_4M.fd"));
        assert!(!secure_boot && d.hyperv.is_empty() && d.tpm.is_none());

        let r = declared(r#"profile = "linux-modern" secure_boot = true"#, None);
        let d = vm("l", &r, &ovmf_paths(false), QemuAccel::Kvm, &roms()).unwrap();
        let Boot::Firmware { secure_boot, .. } = d.boot else {
            panic!()
        };
        assert!(secure_boot);
    }

    // -- phases 2d to 2f -------------------------------------------------

    fn gpu_paths() -> VmPaths {
        VmPaths {
            gpu_render_node: Some("/dev/dri/renderD129".into()),
            ..vm_paths()
        }
    }

    /// `virgl` and `vulkan` are the one display adapter, a virtio-vga
    /// accelerated on the render node the daemon resolved, in the slot the
    /// argv's `virtio-vga-gl` takes; `vulkan` is vmlab-hv's Venus. 2D stays
    /// what it was, and accelerated without a node is refused.
    #[test]
    fn a_paravirtual_gpu_is_an_accelerated_virtio_vga_on_its_render_node() {
        for (mode, want) in [("virgl", GpuMode::Virgl), ("vulkan", GpuMode::Venus)] {
            let r = declared(
                &format!(
                    r#"profile = "linux-modern" firmware = "seabios" gpu {{ mode = "{mode}" }}"#
                ),
                None,
            );
            let d = vm("l", &r, &gpu_paths(), QemuAccel::Kvm, &roms()).unwrap();
            let display = d.display.unwrap();
            assert_eq!(display.device, DisplayDevice::VirtioVga, "{mode}");
            assert_eq!(display.gpu, Some(want), "{mode}");
            assert_eq!(display.vram_bytes, 4 << 30);
            assert_eq!(
                display.render_node.as_deref(),
                Some(Path::new("/dev/dri/renderD129"))
            );
            assert_eq!(display.pci, at(4).unwrap());
            assert!(d.vfio.is_empty());
            // A std-VGA profile's display is replaced by the GL adapter, as
            // in the argv.
            let std = declared(
                &format!(
                    r#"profile = "linux-modern" firmware = "seabios" display = "std" gpu {{ mode = "{mode}" }}"#
                ),
                None,
            );
            let d = vm("l", &std, &gpu_paths(), QemuAccel::Kvm, &roms()).unwrap();
            assert_eq!(d.display.unwrap().device, DisplayDevice::VirtioVga);
        }
        let plain = vm(
            "l",
            &seabios_modern(),
            &gpu_paths(),
            QemuAccel::Kvm,
            &roms(),
        )
        .unwrap();
        let display = plain.display.unwrap();
        assert_eq!((display.gpu, display.render_node), (None, None));

        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" gpu { mode = "virgl" }"#,
            None,
        );
        let err = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap_err();
        assert!(err.to_string().contains("render node"), "{err}");
    }

    #[test]
    fn gpu_vram_reaches_the_machine_description() {
        for mode in ["virgl", "vulkan"] {
            let r = declared(
                &format!(
                    "profile = \"linux-modern\" firmware = \"seabios\" gpu {{ mode = \"{mode}\" vram = 16GiB }}"
                ),
                None,
            );
            let d = vm("l", &r, &gpu_paths(), QemuAccel::Kvm, &roms()).unwrap();
            let display = d.display.unwrap();
            assert_eq!(display.vram_bytes, 16 << 30);
            assert_eq!(
                serde_json::to_value(&display).unwrap()["vram_bytes"],
                16u64 << 30
            );
        }
    }

    /// `passthrough` hands the declared host GPU over as a vfio device in
    /// the slot the argv's `vfio-pci` takes, ahead of the VM's own display.
    #[test]
    fn a_passed_through_gpu_is_a_vfio_device_before_the_display() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" gpu { mode = "passthrough" }"#,
            None,
        );
        let paths = VmPaths {
            gpu_passthrough: Some("0000:05:00.0".into()),
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            d.vfio,
            vec![VfioDevice {
                host: "0000:05:00.0".into(),
                pci: at(4).unwrap(),
            }]
        );
        let display = d.display.unwrap();
        assert_eq!(
            (display.device, display.gpu),
            (DisplayDevice::VirtioVga, None)
        );
        assert_eq!(display.pci, at(5).unwrap());
        assert_eq!(d.tablet, at(6));
        let err = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap_err();
        assert!(err.to_string().contains("needs a host GPU"), "{err}");
    }

    /// The card's other functions go to the guest at the card's own slot,
    /// each under the function number it has on the host, and take no slot
    /// from the display behind them (card #590).
    #[test]
    fn a_passed_through_gpus_other_functions_share_its_guest_slot() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" gpu { mode = "passthrough" }"#,
            None,
        );
        let paths = VmPaths {
            gpu_passthrough: Some("0000:05:00.0".into()),
            gpu_passthrough_functions: vec!["0000:05:00.1".into(), "0000:05:00.3".into()],
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap();
        let slot = at(4).unwrap();
        assert_eq!(
            d.vfio,
            vec![
                VfioDevice {
                    host: "0000:05:00.0".into(),
                    pci: slot,
                },
                VfioDevice {
                    host: "0000:05:00.1".into(),
                    pci: PciAddress {
                        function: 1,
                        ..slot
                    },
                },
                VfioDevice {
                    host: "0000:05:00.3".into(),
                    pci: PciAddress {
                        function: 3,
                        ..slot
                    },
                },
            ]
        );
        assert_eq!(d.display.unwrap().pci, at(5).unwrap());
        for bad in [
            vec!["0000:05:00.0".to_string()],
            vec!["0000:05:00.1".to_string(), "0000:06:00.1".to_string()],
            vec!["nonsense".to_string()],
        ] {
            let paths = VmPaths {
                gpu_passthrough: Some("0000:05:00.0".into()),
                gpu_passthrough_functions: bad,
                ..vm_paths()
            };
            let err = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap_err();
            assert!(err.to_string().contains("cannot go to the guest"), "{err}");
        }
    }

    #[test]
    fn virtual_display_is_opt_in_and_has_a_distinct_pci_slot() {
        let paths = VmPaths {
            gpu_passthrough: Some("0000:05:00.0".into()),
            ..vm_paths()
        };
        let plain = declared(
            r#"profile = "windows-10" firmware = "seabios" gpu { mode = "passthrough" }"#,
            None,
        );
        assert!(
            vm("l", &plain, &paths, QemuAccel::Kvm, &roms())
                .unwrap()
                .virtual_display
                .is_none()
        );
        for (memory, want) in [
            ("", 128 << 20),
            ("virtual_display_memory = 256MiB", 256 << 20),
        ] {
            let resolved = declared(
                &format!(
                    r#"profile = "windows-10" firmware = "seabios" gpu {{ mode = "passthrough" virtual_display = true {memory} }}"#
                ),
                None,
            );
            let description = vm("l", &resolved, &paths, QemuAccel::Kvm, &roms()).unwrap();
            let virtual_display = description.virtual_display.as_ref().unwrap();
            assert_eq!(virtual_display.memory_bytes, want);
            assert_ne!(virtual_display.pci, description.vfio[0].pci);
            assert_ne!(
                virtual_display.pci,
                description.display.as_ref().unwrap().pci
            );
            assert_ne!(Some(virtual_display.pci), description.tablet);
            let back: MachineDescription =
                serde_json::from_value(serde_json::to_value(&description).unwrap()).unwrap();
            assert_eq!(back, description);
        }
    }

    /// The window device (apps console AC4): off by default; on, a
    /// version-2 device of 32 slots in the slot after every other device,
    /// so the rest keep their addresses, beside the monitor device, a
    /// virgl or Venus display, or no `gpu {}` at all.
    #[test]
    fn the_window_device_is_opt_in_last_and_beside_any_gpu_mode() {
        let base = r#"profile = "windows-10" firmware = "seabios""#;
        let without = vm(
            "l",
            &declared(base, None),
            &vm_paths(),
            QemuAccel::Kvm,
            &roms(),
        )
        .unwrap();
        assert_eq!(without.window_display, None);
        let with = vm(
            "l",
            &declared(&format!("{base} window_device = true"), None),
            &vm_paths(),
            QemuAccel::Kvm,
            &roms(),
        )
        .unwrap();
        let windows = with.window_display.clone().unwrap();
        assert_eq!(
            (windows.memory_bytes, windows.slots),
            (256 << 20, WINDOW_DEVICE_SLOTS)
        );
        // Every other device stays where it was.
        let mut same = with.clone();
        same.window_display = None;
        assert_eq!(same, without);
        let mut taken = vec![with.display.as_ref().unwrap().pci];
        taken.extend(with.tablet);
        taken.extend(with.disks.iter().filter_map(|d| d.pci));
        taken.extend(with.nics.iter().filter_map(|n| n.pci));
        taken.extend(with.console_pci);
        assert!(!taken.contains(&windows.pci), "{windows:?} {taken:?}");
        let back: MachineDescription =
            serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(back, with);

        let sized = vm(
            "l",
            &declared(
                &format!("{base} window_device = true window_device_memory = 1GiB"),
                None,
            ),
            &vm_paths(),
            QemuAccel::Kvm,
            &roms(),
        )
        .unwrap();
        assert_eq!(sized.window_display.unwrap().memory_bytes, 1 << 30);

        // Beside the monitor device on a passed-through GPU: two devices of
        // the same model, each in its own slot.
        let paths = VmPaths {
            gpu_passthrough: Some("0000:05:00.0".into()),
            ..vm_paths()
        };
        let both = vm(
            "l",
            &declared(
                &format!(
                    r#"{base} window_device = true gpu {{ mode = "passthrough" virtual_display = true }}"#
                ),
                None,
            ),
            &paths,
            QemuAccel::Kvm,
            &roms(),
        )
        .unwrap();
        let monitor = both.virtual_display.as_ref().unwrap();
        let windows = both.window_display.as_ref().unwrap();
        assert_ne!(monitor.pci, windows.pci);
        assert_ne!(windows.pci, both.vfio[0].pci);

        // Beside virgl and Venus: the accelerated display and the window
        // device in one description.
        for mode in ["virgl", "vulkan"] {
            let paths = VmPaths {
                gpu_render_node: Some("/dev/dri/renderD128".into()),
                ..vm_paths()
            };
            let d = vm(
                "l",
                &declared(
                    &format!(r#"{base} window_device = true gpu {{ mode = "{mode}" }}"#),
                    None,
                ),
                &paths,
                QemuAccel::Kvm,
                &roms(),
            )
            .unwrap();
            let display = d.display.as_ref().unwrap();
            assert!(display.gpu.is_some(), "{mode}");
            assert_ne!(d.window_display.as_ref().unwrap().pci, display.pci);
        }
    }

    /// A pc machine has no window device: vmlab-hv's is q35's.
    #[test]
    fn the_window_device_is_refused_on_pc() {
        let mut r = declared(
            r#"profile = "windows-10" firmware = "seabios" window_device = true"#,
            None,
        );
        r.machine = "pc".into();
        let err = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap_err();
        assert!(err.to_string().contains("q35"), "{err}");
    }

    /// `usb = true`: the tablet's xHCI is also `usbx`, the controller host
    /// devices hot-plug onto — one function, as vmlab-hv requires.
    #[test]
    fn usb_passthrough_shares_the_tablets_xhci() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" usb = true"#,
            None,
        );
        let d = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.tablet, at(5));
        assert_eq!(d.usb, d.tablet);
        let plain = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(plain.usb, None);
    }

    /// virtio-fs shares are vmlab-hv's in-process device on the host
    /// directory — no socket — after the tablet, as the argv's
    /// `vhost-user-fs-pci` devices come last.
    #[test]
    fn shares_are_served_in_process_from_the_host_directory() {
        let paths = VmPaths {
            hypervisor_shares: vec![
                crate::qemu::HypervisorShare {
                    tag: "src".into(),
                    host: "/lab/src".into(),
                    readonly: false,
                },
                crate::qemu::HypervisorShare {
                    tag: "ro".into(),
                    host: "/lab/ro".into(),
                    readonly: true,
                },
            ],
            ..vm_paths()
        };
        let d = vm("l", &seabios_modern(), &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            d.shares,
            vec![
                FsShare {
                    pci: at(6),
                    tag: "src".into(),
                    socket: None,
                    path: Some("/lab/src".into()),
                    read_only: false,
                },
                FsShare {
                    pci: at(7),
                    tag: "ro".into(),
                    socket: None,
                    path: Some("/lab/ro".into()),
                    read_only: true,
                },
            ]
        );
        assert!(d.shares.iter().all(|s| s.backing().is_some()));
    }

    /// `audio = true` is an HDA at 00:1b.0 playing into the host node
    /// `vmlab.<lab>.<machine>`; the microphone follows its own key; no
    /// `audio` is no sound card.
    #[test]
    fn audio_is_hda_on_its_own_host_node() {
        let r = declared(
            r#"profile = "windows-11" audio = true microphone = true"#,
            None,
        );
        let d = vm("lab1", &r, &ovmf_paths(true), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(
            d.audio,
            Some(Audio {
                pci: Some(HDA),
                device: AudioDevice::Hda,
                microphone: true,
                node_name: "vmlab.lab1.t".into(),
                node_description: "vmlab lab1/t".into(),
            })
        );
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" audio = true"#,
            None,
        );
        let d = vm("lab1", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        let audio = d.audio.unwrap();
        assert_eq!((audio.device, audio.microphone), (AudioDevice::Hda, false));
        let quiet = vm("l", &seabios_modern(), &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(quiet.audio, None);
    }

    /// The new sections ride the wire as vmlab-hv reads them.
    #[test]
    fn a_phase_2f_description_round_trips_as_json() {
        let r = declared(
            r#"profile = "linux-modern" firmware = "seabios" usb = true audio = true gpu { mode = "passthrough" }"#,
            None,
        );
        let paths = VmPaths {
            gpu_passthrough: Some("0000:05:00.0".into()),
            hypervisor_shares: vec![crate::qemu::HypervisorShare {
                tag: "s".into(),
                host: "/s".into(),
                readonly: false,
            }],
            ..vm_paths()
        };
        let d = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            d
        );
    }

    fn legacy_pc_shape(profile: &str, model: NicModel, display: DisplayDevice) {
        let r = declared(&format!("profile = \"{profile}\""), None);
        let mut paths = vm_paths();
        paths
            .extra_disks
            .push(("data".into(), "/data.qcow2".into()));
        paths.cdroms = vec!["/install.iso".into(), "/bootstrap.iso".into()];
        paths.floppy = Some("/answer.img".into());
        if profile == "templeos" {
            paths.nics.clear();
        }
        let d = vm("l", &r, &paths, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(r.machine, "pc");
        assert_eq!(d.machine, Machine::Pc);
        assert_eq!(d.ahci_pci, None);
        assert_eq!(
            d.tablet,
            Some(PciAddress {
                bus: 0,
                device: 1,
                function: 2
            })
        );
        assert_eq!(d.disks.len(), 4);
        for (i, disk) in d.disks.iter().enumerate() {
            let (channel, unit) = ((i / 2) as u8, (i % 2) as u8);
            assert_eq!(
                (disk.bus, disk.port, disk.channel, disk.unit),
                (DiskBus::Ide, None, Some(channel), Some(unit))
            );
        }
        let Boot::Firmware { bootorder, .. } = &d.boot else {
            panic!("pc boots firmware")
        };
        assert_eq!(
            bootorder,
            &[
                "/pci@i0cf8/ide@1,1/drive@1/disk@0",
                "/pci@i0cf8/ide@1,1/drive@1/disk@1",
                "/pci@i0cf8/ide@1,1/drive@0/disk@0",
                "/pci@i0cf8/ide@1,1/drive@0/disk@1",
            ]
        );
        assert_eq!(d.floppy, paths.floppy);
        assert!(!bootorder.iter().any(|p| p.contains("floppy")));
        assert_eq!(d.display.as_ref().unwrap().device, display);
        let serial = r.agent_transport == AgentTransport::IsaSerial;
        assert_eq!(
            d.ports[0].transport,
            if serial {
                SerialTransport::Com1
            } else {
                SerialTransport::Virtio
            }
        );
        assert_eq!(
            d.serial_log_port,
            if serial { ComPort::Com2 } else { ComPort::Com1 }
        );
        assert_eq!(d.console_pci, (!serial).then(|| at(2).unwrap()));
        assert_eq!(d.ports[0].socket, paths.agent_sock);
        assert_eq!(d.rtc_base, r.rtc_base);
        if profile != "templeos" {
            assert_eq!(d.nics[0].model, model);
            // One queue and no virtio-net header: the plain stream, no ROM.
            assert!(
                matches!(d.nics[0].attachment, NicAttachment::Stream { .. }),
                "{:?}",
                d.nics[0].attachment
            );
            assert_eq!(d.nics[0].rom, None);
            assert_eq!(d.nics[0].pci, at(if serial { 2 } else { 3 }));
        } else {
            assert!(d.nics.is_empty());
        }
        assert_eq!(!d.hyperv.is_empty(), r.hyperv && r.cpu_model.is_none());
        assert_eq!(
            d.display.as_ref().unwrap().pci,
            at(if profile == "templeos" {
                2
            } else if serial {
                3
            } else {
                4
            })
            .unwrap()
        );
        let json = serde_json::to_string(&d).unwrap();
        assert_eq!(
            serde_json::from_str::<MachineDescription>(&json).unwrap(),
            d
        );
    }

    #[test]
    fn windows_legacy_has_the_pc_shape() {
        legacy_pc_shape("windows-legacy", NicModel::E1000, DisplayDevice::StdVga);
    }

    #[test]
    fn windows_xp_has_the_pc_shape() {
        legacy_pc_shape("windows-xp", NicModel::E1000, DisplayDevice::StdVga);
    }

    #[test]
    fn windows_9x_has_the_pc_shape() {
        legacy_pc_shape("windows-9x", NicModel::Pcnet, DisplayDevice::CirrusVga);
    }

    #[test]
    fn templeos_has_the_pc_shape() {
        legacy_pc_shape("templeos", NicModel::E1000, DisplayDevice::StdVga);
    }

    /// The windows-9x profile reaches vmlab-hv as `pit_ticks = discard`,
    /// which it applies as `KVM_REINJECT_CONTROL` with `pit_reinject = 0`
    /// (card #705). A template's `cpu_model`, which Windows 95 needs and
    /// which takes Hyper-V and its own tick policy away, does not change it.
    /// Every other pc profile keeps KVM's replay and says nothing.
    #[test]
    fn windows_9x_discards_missed_pit_ticks_and_other_pc_profiles_replay_them() {
        for body in [
            r#"profile = "windows-9x""#,
            r#"profile = "windows-9x" cpu_model = "pentium3""#,
        ] {
            let r = declared(body, None);
            let d = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
            assert_eq!(d.pit_ticks, PitTicks::Discard, "{body}");
            assert_eq!(
                serde_json::to_value(&d).unwrap()["pit_ticks"],
                "discard",
                "{body}"
            );
        }
        for profile in ["windows-xp", "windows-legacy", "templeos"] {
            let r = declared(&format!(r#"profile = "{profile}""#), None);
            let d = vm("l", &r, &vm_paths(), QemuAccel::Kvm, &roms()).unwrap();
            assert_eq!(d.pit_ticks, PitTicks::Replay, "{profile}");
            assert!(
                serde_json::to_value(&d).unwrap().get("pit_ticks").is_none(),
                "{profile}"
            );
        }
    }

    #[test]
    fn a_named_pc_cpu_suppresses_hyperv() {
        let r = declared(
            r#"profile = "windows-legacy" cpu_model = "pentium3" hyperv = true"#,
            None,
        );
        let p = vm_paths();
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.cpu_model.as_deref(), Some("pentium3"));
        assert!(d.hyperv.is_empty());
    }

    #[test]
    fn pc_ide_has_four_slots_and_virtio_disks_leave_them_for_cds() {
        let r = declared(r#"profile = "templeos""#, None);
        let mut p = vm_paths();
        p.cdroms = vec![
            "/1.iso".into(),
            "/2.iso".into(),
            "/3.iso".into(),
            "/4.iso".into(),
        ];
        assert!(
            vm("l", &r, &p, QemuAccel::Kvm, &roms())
                .unwrap_err()
                .to_string()
                .contains("4 storage slots")
        );
        let mut profile = crate::profiles::ProfileSet::shipped()
            .unwrap()
            .get("templeos")
            .unwrap()
            .clone();
        profile.name = "temple-virtio".into();
        profile.disk_bus = Some(crate::profiles::DiskBus::Virtio);
        let r = declared(r#"profile = "temple-virtio""#, Some(profile));
        let d = vm("l", &r, &p, QemuAccel::Kvm, &roms()).unwrap();
        assert_eq!(d.disks[0].bus, DiskBus::Virtio);
        assert_eq!((d.disks[1].channel, d.disks[1].unit), (Some(0), Some(0)));
        assert_eq!((d.disks[4].channel, d.disks[4].unit), (Some(1), Some(1)));
    }
}
