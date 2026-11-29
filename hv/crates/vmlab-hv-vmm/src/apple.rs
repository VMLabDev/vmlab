//! The Apple M1 machine (phase asahi, `hv/docs/plans/phase-asahi/
//! DESIGN.md`, N1 and N5, card Z1): the Mac mini of 2020, board J274 with
//! the T8103 (B1). Card Z1 brings RAM at `0x8_0000_0000` (H1), the boot
//! stage that does the last step of iBoot in its place (H2, B2 to B5), and
//! the serial port (H3). The AIC, the FIQ sources, the power manager with
//! the CPU start block and the watchdog come with card Z2, the CPU model
//! `apple-m1` with Z3, EL2 with Z4 and Z5.
//!
//! The boot stage loads the m1n1 Mach-O that the description names as its
//! kernel (B3, B4), writes the device tree in Apple's format (V4) below it
//! and the boot arguments (V1) above it, and starts the first CPU at the
//! entry point with the MMU off and `x0` at the boot arguments (B5). The
//! CPU is `vmlab-v8.0` at EL1 (E2): m1n1 knows no such part and writes no
//! Apple register on its way to its proxy (M4). One vCPU: m1n1 starts the
//! others through the power manager of card Z2.
//!
//! Every address that no device decodes and that is not RAM reads 0 and
//! ignores a write (tier T3); the first access to each 16K page of it is
//! logged. A real M1 raises an SError there (N29).
//!
//! The layout of RAM that the boot stage writes, from its base:
//!
//! | Offset | What |
//! |---|---|
//! | 4 MiB | The ADT, at most 4 MiB |
//! | 8 MiB | The Mach-O, from its lowest segment to the end of its highest |
//! | after it, 16K-aligned | The boot arguments, in a 16K page |
//! | after that | Free: `top_of_kernel_data`, where m1n1's heap starts |
//! | the top 3 MiB | The framebuffer of the video record, outside `mem_size` |
//!
//! Sources read: W2, m1n1 v1.9.9 (MIT): what it reads of the boot
//! arguments, of the ADT and of the serial port on its way to the proxy
//! (`src/startup.c`, `src/main.c`, `src/uart.c`, `src/firmware.c`,
//! `src/memory.c`, `src/payload.c`, `m1n1.ld`); W4, `t8103.dtsi` of
//! Linux for the address of the serial port. Read for facts, nothing
//! copied. No Apple file and no Apple device tree (D1, V3).

use std::collections::BTreeSet;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::apple::uart::{self, S5lUart};
use vmlab_hv_devices::serial::{HostSocket, SerialOut};
use vmlab_hv_devices::{BusDevice, Resettable};
use vmlab_hv_firmware::apple::adt::{self, Node, cells64};
use vmlab_hv_firmware::apple::boot_args::{self, BootArgs};
use vmlab_hv_firmware::apple::macho;
use vmlab_hv_proto::machine::{Accel, AppleBoard, Arch, Boot, Machine, MachineDescription};
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::timer::Clock;

use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::layout::MemLayout;
use crate::memory::GuestRam;
use crate::pci::PciRoot;
use crate::snapshot::SnapshotRegistry;
use crate::vcpu::VcpuHost;
use crate::vcpu::emulated::EmulatedVcpu;
use crate::vcpu::guest_bus::GuestBus;
use crate::virt::{Images, MachineClock, Tee, Virt};
use crate::vm::{Vm, VmShared};

/// The map of the T8103, as far as card Z1 uses it.
pub mod map {
    /// RAM (W1, and the `memory` node of the Linux tree).
    pub const RAM: u64 = 0x8_0000_0000;
    /// The device range of `/arm-io` in our ADT: from the first device of
    /// the SoC to RAM.
    pub const ARM_IO: u64 = 0x2_0000_0000;
    pub const ARM_IO_SIZE: u64 = RAM - ARM_IO;
    /// The first serial port, `serial@235200000` of `t8103.dtsi`, which
    /// m1n1 also names as the early port of the T8103 (`src/soc.h`).
    pub const UART0: u64 = 0x2_3520_0000;
    /// Where the boot stage writes the ADT and the Mach-O, and how much
    /// room the ADT has.
    pub const ADT: u64 = RAM + (4 << 20);
    pub const ADT_MAX: u64 = 4 << 20;
    pub const IMAGE: u64 = RAM + (8 << 20);
}

/// The RAM sizes of a Mac mini M1 (H1).
pub const RAM_MIB: [u64; 2] = [8192, 16384];

/// What `CNTFRQ_EL0` reads: the 24 MHz reference of Apple silicon (W1).
pub const COUNTER_FREQUENCY: u64 = 24_000_000;

/// A page of the M1: the boot stage aligns what it places to it.
const PAGE: u64 = 0x4000;

/// The framebuffer that the boot stage hands over in the video record of
/// the boot arguments (B4; N23 gives it a scan-out). m1n1 v1.9.9 draws its
/// logo and its console into it whatever the board, and faults with none
/// (finding of card Z1, U1). Its size is vmlab-hv's own: 1024 by 768 at 32
/// bits, at the top of RAM, outside `mem_size`, as a real machine keeps
/// its framebuffer out of the memory it hands on.
pub const FB_WIDTH: u64 = 1024;
pub const FB_HEIGHT: u64 = 768;
pub const FB_DEPTH: u64 = 32;
pub const FB_STRIDE: u64 = FB_WIDTH * 4;
const FB_SIZE: u64 = (FB_STRIDE * FB_HEIGHT).next_multiple_of(PAGE);

/// The largest Mach-O file that the boot stage reads: m1n1 and its
/// payloads.
const MAX_MACHO: u64 = 512 << 20;

/// The strings of V6 that the open software selects by (Q5): the model,
/// which m1n1 tests for "Mac"; the target type, from which it makes the
/// compatible `apple,j274` of the Linux tree that it picks; and the
/// firmware version, which it parses (`src/firmware.c` knows this one as
/// macOS 12.1).
pub const MODEL: &str = "Macmini9,1";
pub const TARGET_TYPE: &str = "J274";
pub const FIRMWARE_VERSION: &str = "iBoot-7429.61.2";
/// The chip number in `/chosen`: m1n1 selects its per-chip paths by it.
pub const CHIP_ID: u32 = 0x8103;
/// The board number in `/chosen`. vmlab-hv's own value (V3, source 4): no
/// open text that this card read fixes it, and m1n1 only prints it on the
/// way to its proxy.
pub const BOARD_ID: u32 = 0x22;

/// The peripherals of the M1 that are not a part of `virt`.
pub struct Peripherals {
    uart: Arc<Mutex<S5lUart>>,
    /// The host end of the serial port, the console.
    console: Option<HostSocket>,
    /// The 16K pages outside RAM and the devices that were accessed: each
    /// is logged once.
    absent: Mutex<BTreeSet<u64>>,
}

impl Peripherals {
    pub(crate) fn reset(&self) -> Result<(), String> {
        self.uart.lock().reset().map_err(|e| e.to_string())
    }

    /// Feed the serial port from its socket.
    pub(crate) fn poll(&self) {
        if let Some(console) = &self.console {
            let mut uart = self.uart.lock();
            let mut bytes = [0u8; uart::FIFO_SIZE];
            let room = uart.can_receive();
            let count = console.read(&mut bytes[..room]);
            uart.receive(&bytes[..count]);
        }
    }

    /// An access that no device decodes: it reads 0 (tier T3), and the
    /// first one to each page is logged.
    pub(crate) fn absent(&self, address: u64, write: bool) -> bool {
        if self.absent.lock().insert(address & !(PAGE - 1)) {
            log::info!(
                "apple: the guest {} {address:#x}, which no device of this machine decodes",
                if write { "writes" } else { "reads" }
            );
        }
        true
    }
}

fn invalid(message: impl Into<String>) -> VmmError {
    VmmError::InvalidMachine(message.into())
}

/// Static checks of a description of an Apple machine.
pub fn validate(desc: &MachineDescription) -> Result<(), VmmError> {
    let Machine::Apple(AppleBoard::J274) = desc.machine else {
        return Err(invalid("not an apple machine"));
    };
    if desc.arch != Arch::Aarch64 {
        return Err(invalid("an apple machine is aarch64"));
    }
    if desc.accel != Accel::Tcg {
        return Err(invalid(
            "an apple machine runs on the emulator: accel must be tcg",
        ));
    }
    if desc.vcpus != 1 {
        return Err(invalid(
            "an apple machine has 1 vCPU until the CPU start block of the power manager \
             (phase asahi, card Z2)",
        ));
    }
    if !RAM_MIB.contains(&desc.memory_mib) {
        return Err(invalid(format!(
            "memory_mib {} is no size of a Mac mini M1: 8192 or 16384",
            desc.memory_mib
        )));
    }
    let unsupported = [
        (!desc.disks.is_empty(), "disks"),
        (!desc.nics.is_empty(), "nics"),
        (desc.display.is_some(), "display"),
        (!desc.shares.is_empty(), "shares"),
        (desc.audio.is_some(), "audio"),
        (desc.tablet.is_some() || desc.usb.is_some(), "usb"),
        (desc.usb_keyboard, "usb_keyboard"),
        (desc.ahci_pci.is_some(), "ahci_pci"),
        (!desc.vfio.is_empty(), "vfio"),
        (desc.virtual_display.is_some(), "virtual_display"),
        (desc.window_display.is_some(), "window_display"),
        (desc.tpm.is_some(), "tpm"),
        (desc.floppy.is_some(), "floppy"),
        (desc.applesmc.is_some(), "applesmc"),
        (!desc.hyperv.is_empty(), "hyperv"),
        (desc.cpu_model.is_some(), "cpu_model"),
        (desc.gic.is_some(), "gic"),
        (!desc.fw_cfg.is_empty(), "fw_cfg"),
        (!desc.serial_log_port.is_com1(), "serial_log_port"),
    ];
    if let Some((_, name)) = unsupported.iter().find(|(set, _)| *set) {
        return Err(invalid(format!(
            "`{name}` is not a part of the Apple M1 machine yet"
        )));
    }
    match desc.ports.as_slice() {
        [] => {}
        [port] if port.transport.com_port().is_some_and(|com| com.is_com1()) => {}
        _ => {
            return Err(invalid(
                "an apple machine has one port, com1: its first serial port",
            ));
        }
    }
    let Boot::Kernel {
        kernel,
        initrd,
        cmdline,
        dtb,
    } = &desc.boot
    else {
        return Err(invalid(
            "an apple machine boots an m1n1 Mach-O, as `kernel` of a kernel boot (B3)",
        ));
    };
    if initrd.is_some() || dtb.is_some() {
        return Err(invalid(
            "an apple machine takes no initrd and no dtb: the payloads are appended to the \
             m1n1 Mach-O, and the boot stage makes the ADT (B3, V4)",
        ));
    }
    if cmdline.len() >= boot_args::CMDLINE_LEN {
        return Err(invalid(format!(
            "the command line of an apple machine is at most {} bytes",
            boot_args::CMDLINE_LEN - 1
        )));
    }
    if !kernel.is_file() {
        return Err(invalid(format!(
            "kernel {} does not exist",
            kernel.display()
        )));
    }
    Ok(())
}

/// The device tree of card Z1 (V4), as a table of nodes. Each value names
/// where it comes from (V3): W4 for an address of the Linux tree, m1n1 for
/// a name or a form that it reads, vmlab-hv for a value of our own.
pub fn tree(desc: &MachineDescription) -> Node {
    let ram = desc.memory_mib << 20;
    let mut cpus = Node::new("cpus");
    for id in 0..desc.vcpus {
        // m1n1 finds the boot CPU by its `state` and takes its `cpu-id`.
        cpus = cpus.with(
            Node::new(&format!("cpu{id}"))
                .u32("cpu-id", id)
                .u32("reg", id)
                .string("state", if id == 0 { "running" } else { "waiting" }),
        );
    }
    // One range, child address 0 at 0x2_0000_0000, in cells of two words:
    // m1n1 maps each range of `/arm-io` as device memory and assumes the
    // cells of two words (`src/memory.c`).
    let mut ranges = Vec::new();
    ranges.extend(cells64(0));
    ranges.extend(cells64(map::ARM_IO));
    ranges.extend(cells64(map::ARM_IO_SIZE));
    let mut reg = Vec::new();
    reg.extend(cells64(map::UART0 - map::ARM_IO));
    reg.extend(cells64(uart::SIZE));
    let chosen = Node::new("chosen")
        .u32("board-id", BOARD_ID)
        .u32("chip-id", CHIP_ID)
        .string("firmware-version", FIRMWARE_VERSION)
        .string("system-firmware-version", FIRMWARE_VERSION)
        .u64("dram-base", map::RAM)
        .u64("dram-size", ram);
    let arm_io = Node::new("arm-io")
        .u32("#address-cells", 2)
        .u32("#size-cells", 2)
        .cells("ranges", &ranges)
        .with(
            Node::new("uart0")
                .string("device_type", "uart")
                .cells("reg", &reg),
        );
    // `/chosen` is the last node of the tree. m1n1's loop over the
    // children of a node (`ADT_FOREACH_CHILD`) reads the header after its
    // last child, and its reader refuses one past the end of the tree with
    // a panic: so the last node is in no node whose children m1n1 walks
    // (`/cpus`, `/arm-io`), and has no children (finding of card Z1, U1).
    Node::new("device-tree")
        .u32("#address-cells", 2)
        .u32("#size-cells", 2)
        .string("model", MODEL)
        .string("target-type", TARGET_TYPE)
        .with(cpus)
        .with(arm_io)
        .with(chosen)
}

/// What the boot stage writes into RAM, and where the CPU starts: a value
/// (ADR-0003, B2).
#[derive(Debug)]
pub struct BootStage {
    pub loads: Vec<(u64, Vec<u8>)>,
    pub entry: u64,
    /// The boot arguments, which `x0` points at.
    pub boot_args: u64,
    pub args: BootArgs,
}

/// Lay out a boot of `file`, an m1n1 Mach-O, with the tree `adt`, in RAM of
/// `ram` bytes.
pub fn boot_stage(file: &[u8], adt: &Node, ram: u64, cmdline: &str) -> Result<BootStage, String> {
    let image = macho::parse(file)?;
    let base = image.base();
    let span = image.end() - base;
    let framebuffer = (map::RAM + ram)
        .checked_sub(FB_SIZE)
        .ok_or("RAM has no room for the framebuffer")?;
    let ram_end = framebuffer;
    let boot_args_at = (map::IMAGE + span).next_multiple_of(PAGE);
    let top = (boot_args_at + boot_args::SIZE as u64).next_multiple_of(PAGE);
    if top > ram_end {
        return Err(format!(
            "the Mach-O spans {span:#x} bytes, more than RAM has room for"
        ));
    }
    let adt = adt::encode(adt)?;
    if adt.len() as u64 > map::ADT_MAX {
        return Err("the ADT is larger than its room of 4 MiB".into());
    }
    // The virtual address of RAM's base, in the addresses of the Mach-O.
    let virt_base = base.wrapping_sub(map::IMAGE - map::RAM);
    let args = BootArgs {
        virt_base,
        phys_base: map::RAM,
        mem_size: framebuffer - map::RAM,
        top_of_kernel_data: top,
        video: boot_args::Video {
            base: framebuffer,
            display: 0,
            stride: FB_STRIDE,
            width: FB_WIDTH,
            height: FB_HEIGHT,
            depth: FB_DEPTH,
        },
        machine_type: 0,
        devtree: (map::ADT - map::RAM).wrapping_add(virt_base),
        devtree_size: adt.len() as u32,
        cmdline: cmdline.to_string(),
        boot_flags: 0,
        mem_size_actual: ram,
    };
    let mut loads = vec![(map::ADT, adt), (boot_args_at, args.encode()?)];
    for segment in image.segments {
        if !segment.bytes.is_empty() {
            loads.push((segment.vmaddr - base + map::IMAGE, segment.bytes));
        }
    }
    Ok(BootStage {
        loads,
        entry: image.entry - base + map::IMAGE,
        boot_args: boot_args_at,
        args,
    })
}

fn images(desc: &MachineDescription) -> Result<Images, VmmError> {
    let Boot::Kernel {
        kernel, cmdline, ..
    } = &desc.boot
    else {
        return Err(invalid("an apple machine boots an m1n1 Mach-O"));
    };
    let length = std::fs::metadata(kernel)
        .map_err(|e| invalid(format!("kernel {}: {e}", kernel.display())))?
        .len();
    if length > MAX_MACHO {
        return Err(invalid(format!(
            "kernel {} is larger than {MAX_MACHO} bytes",
            kernel.display()
        )));
    }
    let file =
        std::fs::read(kernel).map_err(|e| invalid(format!("kernel {}: {e}", kernel.display())))?;
    let stage = boot_stage(&file, &tree(desc), desc.memory_mib << 20, cmdline)
        .map_err(|e| invalid(format!("kernel {}: {e}", kernel.display())))?;
    log::info!(
        "apple: the boot stage loads {} at {:#x}, the ADT at {:#x}, the boot arguments at {:#x}",
        kernel.display(),
        map::IMAGE,
        map::ADT,
        stage.boot_args
    );
    Ok(Images {
        loads: stage.loads,
        entry: stage.entry,
        x0: stage.boot_args,
        secondary: None,
    })
}

/// Build the machine and its vCPU threads.
pub fn build(desc: &MachineDescription, paused: bool) -> Result<Vm, VmmError> {
    let parts = assemble(desc)?;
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
pub fn assemble(desc: &MachineDescription) -> Result<crate::virt::Assembled, VmmError> {
    validate(desc)?;
    let cpus = desc.vcpus as usize;
    let ram_size = desc.memory_mib << 20;
    let layout = MemLayout {
        regions: vec![(map::RAM, ram_size)],
        ram: ram_size,
        mmio64_base: 0,
        mmio64_size: 0,
    };
    let ram = GuestRam::anonymous(layout)?;
    let images = images(desc)?;

    let mut mmio_bus = MmioBus::new();
    // The serial port is the console: the serial log, and com1 as a socket.
    let log =
        crate::serial_log::CappedLog::open(&desc.serial_log, crate::serial_log::SERIAL_LOG_CAP)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "uart",
                reason: format!("cannot open serial log {}: {e}", desc.serial_log.display()),
            })?;
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(log)];
    let mut console = None;
    if let Some(port) = desc.ports.first() {
        let socket = HostSocket::bind(&port.socket).map_err(|e| {
            VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
        })?;
        outputs.push(Box::new(socket.output()));
        console = Some(socket);
    }
    let uart = Arc::new(Mutex::new(S5lUart::new(SerialOut::new(Box::new(Tee(
        outputs,
    ))))));
    mmio_bus
        .register(
            map::UART0,
            uart::SIZE,
            uart.clone() as Arc<Mutex<dyn BusDevice>>,
        )
        .map_err(VmmError::Other)?;

    let clock = Arc::new(MachineClock::new(COUNTER_FREQUENCY));
    let pci_root = Arc::new(Mutex::new(PciRoot::virt(0)));
    let bars = pci_root.lock().save_bar_states();
    let shared = VmShared::emulated(IoBus::new(), mmio_bus, pci_root, ((0, 0), (0, 0)));
    shared.set_reset_description(desc.clone());
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: crate::builder::machine_digest(desc),
        disks: Vec::new(),
        nodes: Vec::new(),
    }));

    let host: Arc<dyn VcpuHost> = shared.clone();
    let bus = GuestBus::with_roms(ram.mem.clone(), host, cpus, &[]).map_err(VmmError::Other)?;
    let mut vcpus = Vec::with_capacity(cpus);
    for id in 0..cpus {
        let mut vcpu = EmulatedVcpu::new(
            id as u8,
            bus.clone(),
            State::reset(0),
            Clock::host(0, COUNTER_FREQUENCY),
        );
        let counter = clock.clone();
        vcpu.set_counter(Arc::new(move || counter.count()), COUNTER_FREQUENCY);
        vcpus.push(Arc::new(Mutex::new(vcpu)));
    }

    let virt = Arc::new(Virt {
        vcpus: vcpus.clone(),
        powered: Mutex::new(vec![false; cpus]),
        clock,
        gic: None,
        ged: None,
        rtc: None,
        uart: None,
        console: None,
        fw_cfg: None,
        flash: None,
        bridge: None,
        functions: Vec::new(),
        bars,
        images: Mutex::new(images),
        audio: None,
        audio_ns: Mutex::new(None),
        model: &vmlab_hv_tcg_aarch64::sysreg::V8_0,
        raspi: None,
        apple: Some(Peripherals {
            uart,
            console,
            absent: Mutex::new(BTreeSet::new()),
        }),
    });
    virt.power_on(&ram)?;
    shared
        .virt
        .set(virt)
        .map_err(|_| VmmError::Other("the machine has a virt half already".into()))?;
    Ok(crate::virt::Assembled { shared, vcpus, ram })
}

#[cfg(test)]
mod tests;
