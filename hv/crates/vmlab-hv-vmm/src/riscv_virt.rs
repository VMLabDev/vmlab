//! The riscv64 `virt` machine (phase 3b, DESIGN.md V1 and V3, card C7):
//! the memory map of QEMU's `virt,acpi=off`, its device tree, the reset
//! ROM, the two flash banks, fw_cfg over MMIO, the PLIC, the CLINT, the
//! goldfish RTC, the SiFive test device, the 16550 over MMIO, the eight
//! empty virtio-mmio slots, and the PCI host with its ECAM, whose virtio
//! functions interrupt through the four INTx lines on PLIC 32 to 35, with
//! a 2D virtio-gpu and the xHCI of the USB tablet and keyboard when the
//! description names them (card #1442, R2 of DESIGN.md V4). Its
//! harts run on the emulator (`vcpu::emulated::riscv64`), so the machine
//! needs no KVM.
//!
//! The firmware path is OpenSBI in M-mode at the base of RAM, started by
//! the reset ROM, then EDK2 `RISCV_VIRT` in S-mode from the first flash
//! bank, with its variables in the second (DESIGN.md F4, F5). A write of
//! the test device powers the machine off or resets it in place.
//!
//! Sources read (DESIGN.md, "Sources and licences"): L10, the map, the
//! tree, the reset ROM with its `fw_dynamic_info` record, and the fw_cfg
//! items of a running QEMU 11.1.3 (`docs/hwref/riscv-virt-machine.json`),
//! and L2 for the encodings of the ROM. OpenSBI's documentation (L4) was
//! not needed: the record is pinned by what QEMU hands OpenSBI. No QEMU
//! source was read.

mod fw_cfg;
pub mod rom;
mod snapshot;
pub mod tree;

use std::sync::Arc;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_devices::pflash::cfi::{self, CfiFlash};
use vmlab_hv_devices::riscv::clint::{self, Clint, ClintRegisters};
use vmlab_hv_devices::riscv::goldfish_rtc::{self, GoldfishRtc};
use vmlab_hv_devices::riscv::plic::{self, Plic, PlicRegisters};
use vmlab_hv_devices::riscv::sifive_test::{self, Action, SifiveTest};
use vmlab_hv_devices::riscv::uart::{self, Uart};
use vmlab_hv_devices::riscv::virtio_mmio::{self, EmptySlot};
use vmlab_hv_devices::serial::{HostSocket, Serial, SerialOut};
use vmlab_hv_devices::{BusDevice, DeviceError, IrqLine, MsiSink, PciSnapshot, Resettable};
use vmlab_hv_firmware::fw_cfg::{self as fw_cfg_device, FwCfgMmio};
use vmlab_hv_proto::control::ShutdownReason;
use vmlab_hv_proto::machine::{
    Accel, Arch, Boot, DiskBus, DisplayDevice, FirmwareKind, Machine, MachineDescription, NicModel,
};
use vmlab_hv_tcg_rv64::{Privilege, State};

use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::factory::{DeviceFactory, PciWiring};
use crate::layout::MemLayout;
use crate::memory::GuestRam;
use crate::pci::{PciEcam, PciRoot};
use crate::snapshot::{DeviceNode, DiskNode, SnapshotRegistry};
use crate::vcpu::emulated::riscv64::Rv64Vcpu;
use crate::vcpu::guest_bus::GuestBus;
use crate::vcpu::{VcpuBackend, VcpuHost};
use crate::virt::{HostBridge, MachineClock, NoMsi, Tee};
use crate::vm::{ExitReason, Vm, VmShared};

/// The guest-physical addresses and the interrupts of the machine (M1).
pub mod map {
    pub const TEST_BASE: u64 = 0x10_0000;
    pub const RTC_BASE: u64 = 0x10_1000;
    pub const CLINT_BASE: u64 = 0x200_0000;
    pub const PCI_PIO_BASE: u64 = 0x300_0000;
    pub const PCI_PIO_SIZE: u64 = 0x1_0000;
    /// The platform bus of QEMU, empty: only the tree names it.
    pub const PLATFORM_BUS_BASE: u64 = 0x400_0000;
    pub const PLATFORM_BUS_SIZE: u64 = 0x200_0000;
    pub const PLIC_BASE: u64 = 0xc00_0000;
    /// What `riscv,ndev` says: sources 1 to 95.
    pub const PLIC_SOURCES: u32 = 95;
    pub const UART_BASE: u64 = 0x1000_0000;
    /// The 16550's window in the tree. The registers are its first eight
    /// bytes.
    pub const UART_SIZE: u64 = 0x100;
    /// The clock of the 16550, as the tree gives it.
    pub const UART_CLOCK: u32 = 0x38_4000;
    pub const VIRTIO_MMIO_BASE: u64 = 0x1000_1000;
    pub const VIRTIO_MMIO_STRIDE: u64 = 0x1000;
    pub const VIRTIO_MMIO_COUNT: u64 = 8;
    pub const FW_CFG_BASE: u64 = 0x1010_0000;
    /// The two flash banks: the firmware code, then its variables.
    pub const FLASH_BASE: u64 = 0x2000_0000;
    pub const FLASH_BANK: u64 = 32 << 20;
    pub const ECAM_BASE: u64 = 0x3000_0000;
    pub const ECAM_SIZE: u64 = 0x1000_0000;
    pub const PCI_MMIO32_BASE: u64 = 0x4000_0000;
    pub const PCI_MMIO32_SIZE: u64 = 0x4000_0000;
    pub const RAM_BASE: u64 = 0x8000_0000;
    pub const PCI_MMIO64_BASE: u64 = 0x4_0000_0000;
    pub const PCI_MMIO64_SIZE: u64 = 0x4_0000_0000;

    /// The PLIC sources.
    pub const VIRTIO_MMIO_SOURCE: u32 = 1;
    pub const UART_SOURCE: usize = 10;
    pub const RTC_SOURCE: usize = 11;
    /// INTA to INTD of the PCI host: sources 32 to 35.
    pub const PCI_INTX_SOURCE: usize = 32;
}

/// The least RAM of the machine.
const MIN_RAM_MIB: u64 = 64;
/// The most: RAM ends below the 64-bit window of the PCI host.
const MAX_RAM_MIB: u64 = (map::PCI_MMIO64_BASE - map::RAM_BASE) >> 20;
/// The most harts, the number of the aarch64 machine (DESIGN.md V4).
const MAX_HARTS: u32 = 8;

/// What a caller may replace in a machine: the window boot lockstep runs
/// the machine on its own inputs (DESIGN.md O3).
#[derive(Default)]
pub struct Options {
    /// Wrap the machine as the harts see it.
    pub host: Option<crate::virt::HostWrapper>,
    /// The bytes of `rng-seed` in place of fresh ones: a boot that is to
    /// be the same twice.
    pub rng_seed: Option<[u8; 32]>,
}

/// The parts of a built machine whose vCPU threads do not run yet.
pub struct Assembled {
    pub shared: Arc<VmShared>,
    pub vcpus: Vec<Arc<Mutex<Rv64Vcpu>>>,
    pub ram: GuestRam,
}

/// What the machine puts into memory at power-on and at each reset.
struct Images {
    /// (address, bytes): the reset ROM, the SBI firmware and the tree.
    loads: Vec<(u64, Vec<u8>)>,
}

/// The emulated riscv64 half of a machine: what `VmShared` asks it for.
pub struct RiscvVirt {
    pub(crate) vcpus: Vec<Arc<Mutex<Rv64Vcpu>>>,
    clock: Arc<MachineClock>,
    clint: Arc<Clint>,
    plic: Arc<Mutex<Plic>>,
    rtc: Arc<Mutex<GoldfishRtc>>,
    uart: Arc<Mutex<Uart>>,
    /// The host end of the 16550 as a socket, and the bytes from it that
    /// the receive FIFO has not taken yet.
    console: Option<(HostSocket, Mutex<Vec<u8>>)>,
    /// The time of the machine at the last advance of the 16550.
    uart_ns: Mutex<u64>,
    test: Arc<Mutex<SifiveTest>>,
    fw_cfg: Arc<Mutex<FwCfgMmio>>,
    /// The bank of the firmware variables.
    flash: Arc<Mutex<CfiFlash>>,
    bridge: Arc<Mutex<HostBridge>>,
    functions: Vec<Arc<Mutex<dyn PciSnapshot>>>,
    /// The BARs of the PCI root at power-on.
    bars: Vec<(u8, Vec<(u64, bool)>)>,
    images: Images,
}

fn invalid(message: impl Into<String>) -> VmmError {
    VmmError::InvalidMachine(message.into())
}

/// Static checks of a description of a riscv64 `virt` machine.
pub fn validate(desc: &MachineDescription) -> Result<(), VmmError> {
    if desc.arch != Arch::Riscv64 || desc.machine != Machine::Virt {
        return Err(invalid("arch riscv64 requires machine=virt"));
    }
    if desc.accel != Accel::Tcg {
        return Err(invalid(
            "a riscv64 machine runs on the emulator: accel must be tcg",
        ));
    }
    if desc.vcpus == 0 || desc.vcpus > MAX_HARTS {
        return Err(invalid(format!(
            "the riscv64 virt machine requires vcpus in 1..={MAX_HARTS}"
        )));
    }
    if desc.memory_mib < MIN_RAM_MIB || desc.memory_mib > MAX_RAM_MIB {
        return Err(invalid(format!(
            "memory_mib {} is out of range for riscv64 virt ({MIN_RAM_MIB} to {MAX_RAM_MIB} MiB)",
            desc.memory_mib
        )));
    }
    crate::clock::rtc_base(desc.rtc_base.as_deref())?;
    // What the machine does not present in 3b (DESIGN.md V4), each by name.
    let unsupported = [
        (!desc.vfio.is_empty(), "vfio"),
        (desc.balloon.is_some(), "balloon"),
        (desc.virtual_display.is_some(), "virtual_display"),
        (desc.window_display.is_some(), "window_display"),
        (desc.usb.is_some(), "usb"),
        (desc.audio.is_some(), "audio"),
        (desc.ahci_pci.is_some(), "ahci_pci"),
        (!desc.shares.is_empty(), "shares"),
        (desc.tpm.is_some(), "tpm"),
        (desc.floppy.is_some(), "floppy"),
        (desc.applesmc.is_some(), "applesmc"),
        (!desc.hyperv.is_empty(), "hyperv"),
        (desc.cpu_model.is_some(), "cpu_model"),
        (!desc.serial_log_port.is_com1(), "serial_log_port"),
    ];
    if let Some((_, name)) = unsupported.iter().find(|(set, _)| *set) {
        return Err(invalid(format!(
            "`{name}` is not a part of the riscv64 virt machine"
        )));
    }
    // The display is a 2D virtio-gpu without VGA, as on the aarch64 `virt`
    // machine (DESIGN.md table of V4, R2): no legacy VGA to decode, no ROM
    // and no host GPU behind it.
    if let Some(display) = &desc.display
        && (display.device != DisplayDevice::VirtioGpu
            || display.gpu.is_some()
            || display.render_node.is_some()
            || display.render_device.is_some()
            || display.rom.is_some()
            || display.vram_bytes != vmlab_hv_proto::machine::default_gpu_vram_bytes())
    {
        return Err(invalid(
            "the display of riscv64 virt is a 2D virtio-gpu, with no ROM and no GPU acceleration",
        ));
    }
    // There is no PS/2 controller: a keyboard is a USB one on the xHCI of
    // the tablet.
    if desc.usb_keyboard && desc.tablet.is_none() {
        return Err(invalid("usb_keyboard requires the xHCI of the tablet"));
    }
    for disk in &desc.disks {
        if disk.bus != DiskBus::Virtio
            || disk.port.is_some()
            || disk
                .path
                .as_ref()
                .is_none_or(|path| path.as_os_str().is_empty())
        {
            return Err(invalid(format!(
                "disk `{}`: a riscv64 virt disk is a virtio-blk disk with an image",
                disk.id
            )));
        }
    }
    if desc.nics.iter().any(|nic| nic.model != NicModel::Virtio) {
        return Err(invalid("a riscv64 virt NIC is a virtio-net NIC"));
    }
    // One port may be the 16550 itself: `com1` names the first serial
    // port of a machine.
    let mut uarts = desc.ports.iter().filter(|port| !port.transport.is_virtio());
    if uarts
        .next()
        .is_some_and(|port| port.transport.com_port().is_none_or(|com| !com.is_com1()))
        || uarts.next().is_some()
    {
        return Err(invalid(
            "a riscv64 virt port is a virtio-serial port, or one `com1` port for the 16550",
        ));
    }
    let Boot::Firmware {
        firmware,
        code,
        vars,
        sbi,
        secure_boot,
        ..
    } = &desc.boot
    else {
        return Err(invalid(
            "the riscv64 virt machine boots its firmware: OpenSBI and EDK2",
        ));
    };
    if *firmware != FirmwareKind::RiscvVirt {
        return Err(invalid("the firmware of riscv64 virt is riscv_virt"));
    }
    if *secure_boot {
        return Err(invalid("riscv64 virt has no secure boot"));
    }
    let sbi = sbi
        .as_ref()
        .ok_or_else(|| invalid("riscv_virt requires the SBI firmware in `sbi`"))?;
    let vars = vars
        .as_ref()
        .ok_or_else(|| invalid("riscv_virt requires a writable vars path"))?;
    for (what, path) in [
        ("firmware code", code),
        ("firmware vars", vars),
        ("SBI firmware", sbi),
    ] {
        if !path.is_file() {
            return Err(invalid(format!("{what} {} does not exist", path.display())));
        }
    }
    for file in &desc.fw_cfg {
        fw_cfg_device::validate_extra_file_name(&file.name).map_err(invalid)?;
    }
    Ok(())
}

fn read_image(path: &std::path::Path, what: &str, limit: u64) -> Result<Vec<u8>, VmmError> {
    let data =
        std::fs::read(path).map_err(|e| invalid(format!("{what} {}: {e}", path.display())))?;
    if data.is_empty() || data.len() as u64 > limit {
        return Err(invalid(format!(
            "{what} {} has {} bytes, and 1 to {limit} fit",
            path.display(),
            data.len()
        )));
    }
    Ok(data)
}

/// Fresh bytes for `rng-seed`.
fn rng_seed() -> [u8; 32] {
    let mut seed = [0u8; 32];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { libc::getrandom(seed.as_mut_ptr().cast(), seed.len(), 0) };
    if n != seed.len() as isize {
        log::warn!("riscv64 virt: getrandom failed: the rng-seed is zero");
    }
    seed
}

/// Build the machine and its vCPU threads. With `paused` the harts stay
/// parked until the `resume` command.
pub fn build(
    desc: &MachineDescription,
    factory: &dyn DeviceFactory,
    paused: bool,
) -> Result<Vm, VmmError> {
    let parts = assemble(desc, factory, Options::default())?;
    let vcpus = parts
        .vcpus
        .into_iter()
        .enumerate()
        .map(|(id, vcpu)| (id as u8, vcpu))
        .collect();
    let mut vm = Vm::from_emulated(parts.shared, vcpus, parts.ram)?;
    if !paused {
        vm.start();
    }
    Ok(vm)
}

/// Build the machine without its vCPU threads.
pub fn assemble(
    desc: &MachineDescription,
    factory: &dyn DeviceFactory,
    options: Options,
) -> Result<Assembled, VmmError> {
    validate(desc)?;
    let harts = desc.vcpus as usize;
    let ram_size = desc.memory_mib << 20;
    let Boot::Firmware {
        code,
        vars,
        sbi,
        bootorder,
        ..
    } = &desc.boot
    else {
        unreachable!("validated");
    };

    // The reset ROM and the first flash bank are memory that a hart reads
    // and does not write. The RAM follows.
    let layout = MemLayout {
        regions: vec![
            (rom::RESET_VECTOR, rom::ROM_SIZE),
            (map::FLASH_BASE, map::FLASH_BANK),
            (map::RAM_BASE, ram_size),
        ],
        ram: ram_size,
        mmio64_base: map::PCI_MMIO64_BASE,
        mmio64_size: map::PCI_MMIO64_SIZE,
    };
    let ram = GuestRam::for_machine(layout, desc)?;

    // The images of a boot: the SBI firmware at the base of RAM, the tree
    // at the end, and the ROM that starts the one with the other.
    let sbi = read_image(
        sbi.as_ref().expect("validated"),
        "SBI firmware",
        ram_size / 2,
    )?;
    let dtb = tree::build(&tree::Tree {
        harts: harts as u8,
        ram_size,
        rng_seed: options.rng_seed.unwrap_or_else(rng_seed),
    });
    let dtb_at = rom::dtb_address(ram_size, dtb.len());
    if map::RAM_BASE + sbi.len() as u64 > dtb_at {
        return Err(invalid(
            "the SBI firmware and the device tree do not fit the RAM",
        ));
    }
    let images = Images {
        loads: vec![
            (
                rom::RESET_VECTOR,
                rom::bytes(dtb_at, map::RAM_BASE, map::FLASH_BASE),
            ),
            (map::RAM_BASE, sbi),
            (dtb_at, dtb),
        ],
    };

    // The firmware code in the first bank, erased bytes after it.
    let code = read_image(code, "firmware code", map::FLASH_BANK)?;
    ram.mem
        .write_slice(
            &vec![0xff; map::FLASH_BANK as usize],
            GuestAddress(map::FLASH_BASE),
        )
        .and_then(|()| ram.mem.write_slice(&code, GuestAddress(map::FLASH_BASE)))
        .map_err(|e| VmmError::Memory(format!("loading the firmware code: {e}")))?;

    let mut mmio_bus = MmioBus::new();
    let mut on_bus = |base: u64, len: u64, device: Arc<Mutex<dyn BusDevice>>| {
        mmio_bus
            .register(base, len, device)
            .map_err(VmmError::Other)
    };

    // The bus of the harts needs the host, which needs the devices: the
    // harts are made after the devices, and the CLINT and the PLIC drive
    // their lines through late lines (software, timer, machine external,
    // supervisor external).
    let late: Vec<[Arc<crate::virt::LateLine>; 4]> =
        (0..harts).map(|_| Default::default()).collect();

    let clock = Arc::new(MachineClock::new(clint::FREQUENCY));
    let clint = Clint::new(
        clock.clone(),
        late.iter()
            .map(|[software, timer, _, _]| clint::HartLines {
                software: software.clone(),
                timer: timer.clone(),
            })
            .collect(),
    );
    on_bus(
        map::CLINT_BASE,
        clint::SIZE,
        Arc::new(Mutex::new(ClintRegisters(clint.clone()))),
    )?;
    let plic = Plic::new(
        late.iter()
            .flat_map(|[_, _, machine, supervisor]| {
                [
                    machine.clone() as Arc<dyn IrqLine>,
                    supervisor.clone() as Arc<dyn IrqLine>,
                ]
            })
            .collect(),
    );
    on_bus(
        map::PLIC_BASE,
        plic::SIZE,
        Arc::new(Mutex::new(PlicRegisters(plic.clone()))),
    )?;

    let log =
        crate::serial_log::CappedLog::open(&desc.serial_log, crate::serial_log::SERIAL_LOG_CAP)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "uart",
                reason: format!("cannot open serial log {}: {e}", desc.serial_log.display()),
            })?;
    // The 16550 writes the serial log. A `com1` port is its host end as a
    // socket too.
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(log)];
    let mut console = None;
    if let Some(port) = desc.ports.iter().find(|port| !port.transport.is_virtio()) {
        let socket = HostSocket::bind(&port.socket).map_err(|e| {
            VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
        })?;
        outputs.push(Box::new(socket.output()));
        console = Some((socket, Mutex::new(Vec::new())));
    }
    let uart = Arc::new(Mutex::new(Uart::new(Serial::new(
        "uart",
        SerialOut::new(Box::new(Tee(outputs))),
        Plic::input(&plic, map::UART_SOURCE),
    ))));
    on_bus(map::UART_BASE, uart::SIZE, uart.clone())?;

    let epoch = crate::clock::rtc_base(desc.rtc_base.as_deref())?;
    let rtc = Arc::new(Mutex::new(GoldfishRtc::new(
        (epoch.max(0) as u64).saturating_mul(1_000_000_000),
        clock.clone(),
        Plic::input(&plic, map::RTC_SOURCE),
    )));
    on_bus(map::RTC_BASE, goldfish_rtc::SIZE, rtc.clone())?;

    let test = Arc::new(Mutex::new(SifiveTest::new()));
    on_bus(map::TEST_BASE, sifive_test::SIZE, test.clone())?;

    for slot in 0..map::VIRTIO_MMIO_COUNT {
        on_bus(
            map::VIRTIO_MMIO_BASE + slot * map::VIRTIO_MMIO_STRIDE,
            virtio_mmio::SIZE,
            Arc::new(Mutex::new(EmptySlot)),
        )?;
    }

    let mut firmware = vmlab_hv_firmware::FwCfg::new(ram.device_mem.clone());
    let uuid = vmlab_hv_firmware::smbios::machine_uuid(&desc.name);
    for (key, data) in fw_cfg::numeric_items(harts as u8, uuid) {
        firmware
            .add_numeric(key, data)
            .map_err(VmmError::InvalidMachine)?;
    }
    let files =
        fw_cfg::files(harts as u8, ram_size, bootorder, uuid).map_err(VmmError::InvalidMachine)?;
    for (name, data) in files {
        firmware
            .add_file(&name, data, false)
            .map_err(VmmError::InvalidMachine)?;
    }
    crate::builder::add_fw_cfg_files(&mut firmware, desc)?;
    let fw_cfg = Arc::new(Mutex::new(FwCfgMmio(firmware)));
    on_bus(map::FW_CFG_BASE, fw_cfg_device::MMIO_SIZE, fw_cfg.clone())?;

    // The bank of the variables.
    let vars = vars.as_ref().expect("validated");
    let flash = CfiFlash::open_sized(vars, true, map::FLASH_BANK as usize).map_err(|e| {
        VmmError::DeviceUnavailable {
            device: "pflash",
            reason: format!("firmware vars {}: {e}", vars.display()),
        }
    })?;
    let flash = Arc::new(Mutex::new(flash));
    on_bus(
        map::FLASH_BASE + map::FLASH_BANK,
        map::FLASH_BANK,
        flash.clone(),
    )?;
    debug_assert!(map::FLASH_BANK as usize <= cfi::BANK_SIZE);

    // The PCI host. The firmware, or the kernel, places the BARs.
    let pci_root = Arc::new(Mutex::new(PciRoot::virt(map::PCI_MMIO64_BASE)));
    pci_root
        .lock()
        .set_mmio64_window(map::PCI_MMIO64_BASE, map::PCI_MMIO64_SIZE);
    on_bus(
        map::ECAM_BASE,
        map::ECAM_SIZE,
        Arc::new(Mutex::new(PciEcam::new(pci_root.clone()))),
    )?;
    let bridge = Arc::new(Mutex::new(HostBridge::new()));
    pci_root
        .lock()
        .add_device_at(0, 0, bridge.clone())
        .map_err(VmmError::Other)?;
    // There is no MSI controller (M1): every function interrupts through
    // the INTx line of its slot.
    let no_msi: Arc<dyn MsiSink> = Arc::new(NoMsi);
    let mut next_slot = 1u8;
    let mut functions: Vec<Arc<Mutex<dyn PciSnapshot>>> = Vec::new();
    let mut place = |address: Option<vmlab_hv_proto::machine::PciAddress>,
                     vectors: u16|
     -> Result<(u8, u8, PciWiring), VmmError> {
        let (slot, function) = match address {
            Some(address) if address.bus == 0 => (address.device, address.function),
            Some(_) => return Err(invalid("a riscv64 virt function sits on bus 0")),
            None => {
                let slot = next_slot;
                next_slot += 1;
                (slot, 0)
            }
        };
        if slot == 0 || slot >= 32 || function >= 8 {
            return Err(invalid("a riscv64 virt function takes a slot in 1..=31"));
        }
        next_slot = next_slot.max(slot + 1);
        // Pin INTA of a slot is one of the four lines of the host, by the
        // slot (the `interrupt-map` of the tree). Each function holds its
        // own handle of the PLIC's input, so that a line shared by several
        // functions is high while any of them holds it (R4).
        let source = map::PCI_INTX_SOURCE + usize::from(slot) % 4;
        Ok((
            slot,
            function,
            PciWiring {
                msi: no_msi.clone(),
                intx: Some(Plic::input(&plic, source)),
                transitional: true,
                msix_vectors: vectors,
                doorbells: None,
            },
        ))
    };
    let unavailable = |what: String| {
        move |e: crate::error::DeviceUnavailable| VmmError::DeviceUnavailable {
            device: e.device,
            reason: format!("{what}: {}", e.reason),
        }
    };
    let mut disks = Vec::new();
    for disk in &desc.disks {
        let (slot, function, wiring) = place(disk.pci, (desc.vcpus + 1) as u16)?;
        let built = factory
            .virtio_blk(disk, &ram.device_mem, wiring)
            .map_err(unavailable(format!("disk `{}`", disk.id)))?;
        pci_root
            .lock()
            .add_device_at(slot, function, built.pci.function.clone())
            .map_err(VmmError::Other)?;
        functions.extend(built.pci.snapshot);
        disks.push(DiskNode {
            id: disk.id.clone(),
            writable: !disk.read_only,
            vmstate: disk.vmstate,
            image: built.disk,
        });
    }
    let virtio_ports: Vec<_> = desc
        .ports
        .iter()
        .filter(|port| port.transport.is_virtio())
        .cloned()
        .collect();
    if !virtio_ports.is_empty() {
        let (slot, function, wiring) = place(desc.console_pci, 2)?;
        let built = factory
            .virtio_console(&virtio_ports, &ram.device_mem, wiring)
            .map_err(unavailable("virtio-console ports".into()))?;
        pci_root
            .lock()
            .add_device_at(slot, function, built.function.clone())
            .map_err(VmmError::Other)?;
        functions.extend(built.snapshot);
    }
    for nic in &desc.nics {
        let (slot, function, wiring) = place(nic.pci, 2 * nic.attachment.queue_pairs() + 2)?;
        let built = factory
            .virtio_net(nic, &ram.device_mem, wiring)
            .map_err(unavailable(format!("nic {}", nic.mac)))?;
        pci_root
            .lock()
            .add_device_at(slot, function, built.function.clone())
            .map_err(VmmError::Other)?;
        functions.extend(built.snapshot);
    }
    // The display and the xHCI of the tablet and the keyboard follow the
    // NICs, as on the aarch64 machine (DESIGN.md V4, R2). Both interrupt
    // through the INTx line of their slot.
    let mut video = None;
    if let Some(display) = &desc.display {
        let (slot, function, wiring) = place(Some(display.pci), 3)?;
        let gpu = Arc::new(Mutex::new(
            vmlab_hv_devices::display::virtio_gpu::VirtioGpu::new(
                "gpu",
                ram.device_mem.clone(),
                Some(wiring.msi),
                wiring.intx,
            )
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "virtio-gpu",
                reason: e.to_string(),
            })?,
        ));
        pci_root
            .lock()
            .add_device_at(slot, function, gpu.clone())
            .map_err(VmmError::Other)?;
        functions.push(gpu.clone());
        video = Some(crate::display::Video::Gpu(gpu));
    }
    let mut xhci = None;
    if let Some(address) = desc.tablet {
        let (slot, function, wiring) = place(Some(address), 1)?;
        let controller = crate::builder::input_xhci(
            address,
            ram.device_mem.clone(),
            wiring.msi,
            wiring.intx,
            desc.usb_keyboard,
        )?;
        pci_root
            .lock()
            .add_device_at(slot, function, controller.clone())
            .map_err(VmmError::Other)?;
        functions.push(controller.clone());
        xhci = Some(controller);
    }
    let bars = pci_root.lock().save_bar_states();

    let shared = VmShared::emulated(
        IoBus::new(),
        mmio_bus,
        pci_root,
        (
            (
                map::PCI_MMIO32_BASE,
                map::PCI_MMIO32_BASE + map::PCI_MMIO32_SIZE,
            ),
            (
                map::PCI_MMIO64_BASE,
                map::PCI_MMIO64_BASE + map::PCI_MMIO64_SIZE,
            ),
        ),
    );
    *shared.vga.lock() = video;
    *shared.xhci.lock() = xhci;
    shared.set_reset_description(desc.clone());
    crate::snapshot::remove_stale_checkpoints(&disks).map_err(|error| {
        VmmError::Other(format!("cleaning stale rollback checkpoints: {error}"))
    })?;
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: crate::builder::machine_digest(desc),
        disks,
        nodes: functions.iter().cloned().map(DeviceNode::Virtio).collect(),
    }));

    // The harts, on the memory and the bus of the machine.
    let host: Arc<dyn VcpuHost> = shared.clone();
    let host = match options.host {
        Some(wrap) => wrap(host),
        None => host,
    };
    let bus = GuestBus::with_roms(
        ram.mem.clone(),
        host,
        harts,
        &[
            (rom::RESET_VECTOR, rom::ROM_SIZE),
            (map::FLASH_BASE, map::FLASH_BANK),
        ],
    )
    .map_err(VmmError::Other)?;
    let mut vcpus = Vec::with_capacity(harts);
    for (id, [software, timer, machine, supervisor]) in late.iter().enumerate() {
        let mut vcpu = Rv64Vcpu::new(id as u8, bus.clone(), reset_state());
        vcpu.set_clint(clint.clone());
        let hart = vcpu.lines();
        let _ = software.0.set(hart.software);
        let _ = timer.0.set(hart.timer);
        let _ = machine.0.set(hart.machine_external);
        let _ = supervisor.0.set(hart.supervisor_external);
        vcpus.push(Arc::new(Mutex::new(vcpu)));
    }
    // The levels that the devices set before the harts were there.
    clint.tick();

    let machine = Arc::new(RiscvVirt {
        vcpus: vcpus.clone(),
        clock,
        clint,
        plic,
        rtc,
        uart,
        console,
        uart_ns: Mutex::new(0),
        test,
        fw_cfg,
        flash,
        bridge,
        functions,
        bars,
        images,
    });
    machine.power_on(&ram)?;
    shared
        .riscv
        .set(machine)
        .map_err(|_| VmmError::Other("the machine has a riscv64 half already".into()))?;
    Ok(Assembled { shared, vcpus, ram })
}

/// The state of a hart at reset: M-mode at the reset vector.
fn reset_state() -> State {
    State {
        pc: rom::RESET_VECTOR,
        privilege: Privilege::Machine,
        ..State::default()
    }
}

impl RiscvVirt {
    /// The end of a run: the JIT line of each hart, and with
    /// `VMLAB_HV_BOOT_INSTRUCTIONS` its instruction count (phase 3c C1).
    pub(crate) fn report_end(&self) {
        let instructions = std::env::var_os("VMLAB_HV_BOOT_INSTRUCTIONS").is_some();
        for vcpu in &self.vcpus {
            vcpu.lock().report_end(instructions);
        }
    }

    pub(crate) fn vcpus(&self) -> usize {
        self.vcpus.len()
    }

    /// Put the images of the boot in place and every hart at the reset
    /// vector. Every hart starts, as on QEMU: OpenSBI picks the one that
    /// boots. The threads of the harts are parked, or do not run yet.
    fn power_on(&self, ram: &GuestRam) -> Result<(), VmmError> {
        for (address, bytes) in &self.images.loads {
            ram.mem
                .write_slice(bytes, GuestAddress(*address))
                .map_err(|e| VmmError::Memory(format!("loading the boot images: {e}")))?;
        }
        for vcpu in &self.vcpus {
            vcpu.lock()
                .set_state(&crate::vcpu::VcpuState::Riscv64(Box::new(reset_state())))
                .map_err(VmmError::Other)?;
        }
        Ok(())
    }

    /// Reset the machine in place. Every vCPU thread is parked.
    pub(crate) fn reset(&self, shared: &VmShared) -> Result<(), String> {
        let ram = shared.ram().ok_or("reset has no guest RAM")?;
        let device = |e: DeviceError| e.to_string();
        self.plic.lock().reset().map_err(device)?;
        ClintRegisters(self.clint.clone()).reset().map_err(device)?;
        self.uart.lock().reset().map_err(device)?;
        self.rtc.lock().reset().map_err(device)?;
        self.test.lock().reset().map_err(device)?;
        self.fw_cfg.lock().rewind();
        self.flash.lock().reset().map_err(device)?;
        self.bridge.lock().reset().map_err(device)?;
        for function in &self.functions {
            function.lock().reset().map_err(device)?;
        }
        shared
            .pci_root
            .lock()
            .restore_bar_states(&self.bars)
            .map_err(|e| format!("PCI root: {e}"))?;
        self.power_on(&ram).map_err(|e| e.to_string())
    }

    pub(crate) fn clock_running(&self, running: bool) {
        self.clock.set_running(running);
    }

    /// What the events thread of the machine does each millisecond.
    pub(crate) fn poll(&self, _shared: &VmShared) -> Result<(), String> {
        self.rtc.lock().tick();
        self.clint.tick();
        let now = self.clock.now_ns();
        let elapsed = {
            let mut last = self.uart_ns.lock();
            let elapsed = now.saturating_sub(*last);
            *last = now;
            elapsed
        };
        let mut uart = self.uart.lock();
        uart.advance(elapsed);
        if let Some((socket, pending)) = &self.console {
            // What the receive FIFO does not take waits for the next poll.
            let mut pending = pending.lock();
            if pending.is_empty() {
                let mut bytes = [0u8; 32];
                let count = socket.read(&mut bytes);
                pending.extend_from_slice(&bytes[..count]);
            }
            let taken = uart.input(&pending);
            pending.drain(..taken);
        }
        drop(uart);
        self.flash
            .lock()
            .sync_due()
            .map_err(|e| format!("firmware vars: {e}"))
    }

    pub(crate) fn flush(&self) -> Result<(), String> {
        self.flash.lock().flush().map_err(|e| e.to_string())
    }

    /// The offset of `address` in the I/O port window of the PCI host.
    fn pio(address: u64) -> Option<u16> {
        address
            .checked_sub(map::PCI_PIO_BASE)
            .filter(|offset| *offset < map::PCI_PIO_SIZE)
            .map(|offset| offset as u16)
    }

    /// A read of the bus by a hart. `false`: nothing decodes the address.
    pub(crate) fn mmio_read(&self, shared: &VmShared, address: u64, data: &mut [u8]) -> bool {
        if shared.pci_window(address) {
            // A read that no BAR takes ends in a master abort: all ones.
            if !PciRoot::read_mmio(&shared.pci_root, address, data) {
                data.fill(0xff);
            }
            return true;
        }
        if let Some(port) = Self::pio(address) {
            if !PciRoot::read_io(&shared.pci_root, port, data) {
                data.fill(0xff);
            }
            return true;
        }
        if shared.mmio_bus().covers(address) {
            shared.mmio_bus().read(address, data);
            return true;
        }
        data.fill(0);
        false
    }

    pub(crate) fn mmio_write(&self, shared: &VmShared, address: u64, data: &[u8]) -> bool {
        if shared.pci_window(address) {
            PciRoot::write_mmio(&shared.pci_root, address, data);
            return true;
        }
        if let Some(port) = Self::pio(address) {
            PciRoot::write_io(&shared.pci_root, port, data);
            return true;
        }
        if !shared.mmio_bus().covers(address) {
            return false;
        }
        shared.mmio_bus().write(address, data);
        // The test device asks; the machine does, at once.
        let action = self.test.lock().take_action();
        match action {
            Some(Action::PowerOff) => {
                shared.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
            }
            Some(Action::Reset) => shared.request_reset(),
            Some(Action::Fail(code)) => shared.request_exit(ExitReason::Error(format!(
                "the guest failed with {code} through the test device"
            ))),
            None => {}
        }
        true
    }
}

#[cfg(test)]
mod tests;
