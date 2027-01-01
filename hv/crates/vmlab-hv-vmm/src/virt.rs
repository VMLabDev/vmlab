//! The aarch64 `virt` machine (phase 3d, F4): the memory map, the device
//! tree, fw_cfg over MMIO, the two flash banks, the GICv2 with its v2m
//! frame or a GICv3 with or without its ITS (phase-aarch64-v8x DESIGN.md
//! V7, V8), the
//! PL011, the PL031, the GED, the PCI host with its ECAM and the virtio
//! functions, the display (a 2D virtio-gpu), the xHCI of the USB tablet and
//! keyboard (#1225), which is the controller of USB passthrough too, a
//! virtio-snd and the CD-ROMs on an AHCI function (#1226), PSCI on `HVC` and
//! `SMC`, reset and
//! power-off. Its vCPUs run on the emulator (`vcpu::emulated`), so the
//! machine needs no KVM.
//!
//! The map is the one of QEMU's `virt` machine, as the ACPI tables of
//! `vmlab-hv-firmware` name it. The firmware starts at the reset vector of
//! the first flash bank, at EL1, and finds the device tree at the base of
//! RAM (DESIGN.md V2).
//!
//! Sources read (phase 3d DESIGN.md, "Sources"): S6, the device tree and the
//! register answers of a running QEMU 11.1.3, and S7, the documents that
//! `tree.rs`, `psci.rs` and the device models name. The Linux arm64 boot
//! protocol (`Documentation/arch/arm64/booting.rst`) for a kernel that is
//! booted without firmware. No QEMU source was read.

pub mod fdt;
pub mod psci;
mod snapshot;
pub mod tree;

use std::sync::{Arc, OnceLock};
use std::time::Instant;

use parking_lot::Mutex;
use vm_memory::{Bytes, GuestAddress};
use vmlab_hv_devices::gic::{self, Gic, V2m};
use vmlab_hv_devices::gicv3::{self, Gicv3};
use vmlab_hv_devices::gicv3_its::{self, Its};
use vmlab_hv_devices::pflash::cfi::{self, CfiFlash};
use vmlab_hv_devices::pl011::{self, Pl011};
use vmlab_hv_devices::pl031::{self, Pl031};
use vmlab_hv_devices::serial::{HostSocket, SerialOut};
use vmlab_hv_devices::{
    BusDevice, DeviceError, IrqLine, MsiMessage, MsiSink, PciSnapshot, Resettable, Snapshot, ged,
};
use vmlab_hv_firmware::fw_cfg::{self, FwCfgMmio};
use vmlab_hv_proto::control::{RunState, ShutdownReason};
use vmlab_hv_proto::machine::{
    Accel, Arch, AudioDevice, Boot, DiskBus, DisplayDevice, FirmwareKind, FsBacking, GicVersion,
    Machine, MachineDescription, NicModel,
};
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::exec::{Sharing, sharing_from_environment};
use vmlab_hv_tcg_aarch64::sysreg::CpuModel;
use vmlab_hv_tcg_aarch64::timer::Clock;

use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::factory::{DeviceFactory, PciWiring};
use crate::layout::MemLayout;
use crate::memory::GuestRam;
use crate::pci::{PciEcam, PciRoot};
use crate::serial_log::SerialLog;
use crate::snapshot::{DeviceNode, DiskNode, SnapshotRegistry};
use crate::vcpu::emulated::{EmulatedVcpu, TimerLines};
use crate::vcpu::guest_bus::GuestBus;
use crate::vcpu::{Hypercall, HypercallOutcome, VcpuHost};
use crate::vm::{ExitReason, Vm, VmShared};

/// The guest-physical addresses and the interrupts of the machine.
pub mod map {
    pub use vmlab_hv_firmware::virt::map::*;

    /// The two flash banks: the firmware code, then its variables.
    pub const FLASH_BASE: u64 = 0;
    pub const FLASH_BANK: u64 = 64 << 20;
    /// PL031, and its interrupt as an SPI.
    pub const RTC_BASE: u64 = 0x0901_0000;
    pub const RTC_SPI: u32 = 2;
    /// The interrupt of the PL011 as an SPI.
    pub const UART_SPI: u32 = 1;
    /// The generic event device of ACPI: the power button.
    pub const GED_BASE: u64 = 0x0908_0000;
    pub const GED_SPI: u32 = 9;
    /// 32 virtio-mmio transports. The device tree and the DSDT name them,
    /// and this machine plugs no device into one: its virtio devices are
    /// PCI functions.
    pub const VIRTIO_MMIO_BASE: u64 = 0x0a00_0000;
    pub const VIRTIO_MMIO_SIZE: u64 = 0x200;
    pub const VIRTIO_MMIO_COUNT: u64 = 32;
    pub const VIRTIO_MMIO_SPI: u32 = 16;
    /// The windows of the PCI host: 32-bit memory, I/O ports and 64-bit
    /// memory.
    pub const PCI_MMIO32_BASE: u64 = 0x1000_0000;
    pub const PCI_MMIO32_SIZE: u64 = 0x2eff_0000;
    pub const PCI_PIO_BASE: u64 = 0x3eff_0000;
    pub const PCI_PIO_SIZE: u64 = 0x1_0000;
    pub const PCI_MMIO64_BASE: u64 = 0x80_0000_0000;
    pub const PCI_MMIO64_SIZE: u64 = 0x80_0000_0000;
    pub const ECAM_SIZE: u64 = 0x1000_0000;
    /// The four interrupt lines of the PCI host, as SPIs from this one.
    pub const PCI_INTX_SPI: u32 = 3;
    /// The shared interrupts of the GIC.
    pub const SPIS: usize = 256;
    /// The interrupts of the timer of a CPU, as interrupt IDs.
    pub const TIMER_PHYSICAL_INTID: usize = 30;
    pub const TIMER_VIRTUAL_INTID: usize = 27;
}

/// The counts of the system counter in a second: what `CNTFRQ_EL0` reads.
pub const COUNTER_FREQUENCY: u64 = 62_500_000;

/// A kernel without the header of an arm64 image is loaded this far above
/// the base of RAM, as one with the header asks for by default.
const KERNEL_OFFSET: u64 = 0x8_0000;
/// An initial RAM disk and the device tree of a kernel boot sit at most
/// this far above the base of RAM.
const BOOT_DATA_OFFSET: u64 = 128 << 20;
/// The least RAM of the machine.
const MIN_RAM_MIB: u64 = 64;

/// The time of the machine: it stands still while the machine is paused.
pub(crate) struct MachineClock {
    state: Mutex<(bool, u64, Instant)>,
    /// The counts of the system counter in a second.
    frequency: u64,
}

impl MachineClock {
    pub(crate) fn new(frequency: u64) -> Self {
        Self {
            state: Mutex::new((false, 0, Instant::now())),
            frequency,
        }
    }

    pub(crate) fn now_ns(&self) -> u64 {
        let (running, base, origin) = *self.state.lock();
        if running {
            base.saturating_add(origin.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64)
        } else {
            base
        }
    }

    pub(crate) fn set_running(&self, running: bool) {
        let mut state = self.state.lock();
        if state.0 == running {
            return;
        }
        if !running {
            state.1 = state
                .1
                .saturating_add(state.2.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64);
        }
        state.0 = running;
        state.2 = Instant::now();
    }

    /// Put the time back to `ns`, as a snapshot restore does. The clock
    /// goes on from there when it runs.
    pub(crate) fn set_now_ns(&self, ns: u64) {
        let mut state = self.state.lock();
        state.1 = ns;
        state.2 = Instant::now();
    }

    /// The system counter.
    pub(crate) fn count(&self) -> u64 {
        (u128::from(self.now_ns()) * u128::from(self.frequency) / 1_000_000_000) as u64
    }

    /// The system counter as an anchor for the CPUs
    /// (`vcpu::emulated::Counter`): its count at an instant of host time.
    /// While the clock runs that is the instant it last started at, the
    /// same for every caller, so that all CPUs count alike. A clock that
    /// stands still gives its count now: no CPU runs then.
    pub(crate) fn anchor(&self) -> (u64, Instant) {
        let (running, base, origin) = *self.state.lock();
        let count = (u128::from(base) * u128::from(self.frequency) / 1_000_000_000) as u64;
        (count, if running { origin } else { Instant::now() })
    }
}

impl pl031::Clock for MachineClock {
    fn now_ns(&self) -> u64 {
        MachineClock::now_ns(self)
    }
}

/// Every byte to each of the writers: the serial log, and the socket of
/// the console.
pub(crate) struct Tee(pub(crate) Vec<Box<dyn std::io::Write + Send>>);

impl std::io::Write for Tee {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        use std::io::ErrorKind;

        let Some((log, sockets)) = self.0.split_first_mut() else {
            return Ok(bytes.len());
        };
        // The log determines the result. Mirror only the accepted prefix,
        // since the UART retries the rest. On a permanent error (e.g. a
        // full disk) the UART discards the bytes, so send them all now.
        let result = log.write(bytes);
        let accepted = match &result {
            Ok(n) => &bytes[..*n],
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {
                return result;
            }
            Err(_) => bytes,
        };
        for socket in sockets {
            // A client that does not read loses output and stops nothing.
            let _ = socket.write_all(accepted);
        }
        result
    }

    fn flush(&mut self) -> std::io::Result<()> {
        for writer in &mut self.0 {
            writer.flush()?;
        }
        Ok(())
    }
}

/// An interrupt line whose far end is made after its near end: the GIC is
/// on the bus before the CPUs exist.
#[derive(Default)]
pub(crate) struct LateLine(pub(crate) OnceLock<Arc<dyn IrqLine>>);

impl IrqLine for LateLine {
    fn set_level(&self, high: bool) {
        if let Some(line) = self.0.get() {
            line.set_level(high);
        }
    }
}

/// The interrupt controller of a machine (phase-aarch64-v8x DESIGN.md V8):
/// a machine has one or the other, and a snapshot holds the state of the
/// one it was taken with.
#[derive(Clone)]
pub(crate) enum Controller {
    V2(Arc<Mutex<Gic>>),
    /// A GICv3, with its ITS or without (QEMU's `its=off`).
    V3(Arc<Mutex<Gicv3>>, Option<Arc<Mutex<Its>>>),
    /// The ARM-local and the legacy controller of a Raspberry Pi of group
    /// B1 (phase raspi RG2), which wires its own lines (`raspi.rs`).
    Bcm2836(
        Arc<Mutex<vmlab_hv_devices::bcm2836::local::LocalController>>,
        Arc<Mutex<vmlab_hv_devices::bcm2836::armctrl::ArmController>>,
    ),
}

impl Controller {
    /// The line of an SPI of a GIC. The `virt` machine has a GIC.
    fn spi_line(&self, spi: u32) -> Arc<dyn IrqLine> {
        match self {
            Self::V2(gic) => Gic::spi_line(gic, spi as usize),
            Self::V3(gic, _) => Gicv3::spi_line(gic, spi as usize),
            Self::Bcm2836(..) => unreachable!("the virt machine has a GIC"),
        }
    }

    fn ppi_line(&self, cpu: usize, intid: usize) -> Arc<dyn IrqLine> {
        match self {
            Self::V2(gic) => Gic::ppi_line(gic, cpu, intid),
            Self::V3(gic, _) => Gicv3::ppi_line(gic, cpu, intid),
            Self::Bcm2836(..) => unreachable!("the virt machine has a GIC"),
        }
    }

    /// The state of the controller in a snapshot, in the order of a
    /// restore. A Raspberry Pi of group B1 has two (RG7, card RC13): the
    /// ARM-local controller, then the legacy controller, which drives the
    /// GPU lines of the first.
    fn snapshot(&self) -> Vec<&Mutex<dyn Snapshot>> {
        match self {
            Self::V2(gic) => vec![&**gic],
            Self::V3(gic, _) => vec![&**gic],
            Self::Bcm2836(local, armctrl) => vec![&**local, &**armctrl],
        }
    }

    /// The ITS of a GICv3 that has one: a snapshot section of its own.
    fn its(&self) -> Option<&Arc<Mutex<Its>>> {
        match self {
            Self::V3(_, its) => its.as_ref(),
            Self::V2(_) | Self::Bcm2836(..) => None,
        }
    }

    fn reset(&self) -> Result<(), DeviceError> {
        match self {
            Self::V2(gic) => gic.lock().reset(),
            Self::V3(gic, its) => {
                // One after the other, the ITS first (`lock_order.rs`).
                if let Some(its) = its {
                    its.lock().reset()?;
                }
                Gicv3::lock(gic).reset()
            }
            Self::Bcm2836(local, armctrl) => {
                armctrl.lock().reset()?;
                local.lock().reset()
            }
        }
    }

    fn gicv3(&self) -> bool {
        matches!(self, Self::V3(..))
    }
}

/// The MSI sink of a machine with a GICv3. With its ITS each PCI function
/// has a sink of its own that carries its DeviceID (`msi_of` in
/// `assemble`). Without it, QEMU's `its=off`, the machine has no MSI
/// controller and its guest uses INTx, so a message reaches nothing
/// (DESIGN.md V7).
pub(crate) struct NoMsi;

impl MsiSink for NoMsi {
    fn signal(&self, _msg: MsiMessage) {}
}

/// The controller of a description: its `gic`, else a GICv2 up to 8 vCPUs
/// and a GICv3 with its ITS above (DESIGN.md V7, V8).
pub fn gic_version(desc: &MachineDescription) -> GicVersion {
    desc.gic.unwrap_or(
        if desc.vcpus > u32::from(vmlab_hv_firmware::virt::max_vcpus(false)) {
            GicVersion::V3
        } else {
            GicVersion::V2
        },
    )
}

/// Whether the controller of a description is a GICv3, with its ITS or
/// without.
pub fn gicv3(desc: &MachineDescription) -> bool {
    matches!(gic_version(desc), GicVersion::V3 | GicVersion::V3NoIts)
}

/// Whether the machine of a description has the ITS of a GICv3.
pub fn its(desc: &MachineDescription) -> bool {
    gic_version(desc) == GicVersion::V3
}

/// The 32 virtio-mmio transports with no device behind them. Each answers
/// with its magic, its version and its vendor, and a device ID of 0, which
/// tells a driver that the slot is empty (VIRTIO 1.2, 4.2.2).
struct EmptyTransports;

impl BusDevice for EmptyTransports {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value: u32 = match (offset % map::VIRTIO_MMIO_SIZE) & !3 {
            0x000 => 0x7472_6976,
            0x004 => 1,
            0x00c => 0x554d_4551,
            _ => 0,
        };
        let bytes = value.to_le_bytes();
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = bytes
                .get((offset as usize & 3) + index)
                .copied()
                .unwrap_or(0);
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

/// The function 00:00.0 of the PCI host: a host bridge without a BAR. Its
/// identity and what a guest can write of it are what QEMU's `virt` shows
/// over qtest: the command bits 0x507, the cache line size and the
/// interrupt line.
pub(crate) struct HostBridge {
    pub(crate) registers: [u32; 16],
}

impl HostBridge {
    /// For each register that a guest can write, the bits that it can.
    const WRITABLE: [(usize, u32); 3] = [(1, 0x507), (3, 0xff), (15, 0xff)];

    pub(crate) fn new() -> Self {
        let mut registers = [0; 16];
        // Red Hat's generic PCIe host bridge, class 06 00.
        registers[0] = 0x0008_1b36;
        registers[2] = 0x0600_0000;
        registers[11] = 0x1100_1af4;
        Self { registers }
    }
}

impl vmlab_hv_devices::PciDevice for HostBridge {
    fn config_read(&mut self, reg: usize) -> u32 {
        self.registers.get(reg).copied().unwrap_or(0)
    }

    fn config_write(&mut self, reg: usize, offset: u64, data: &[u8]) {
        let Some((_, writable)) = Self::WRITABLE.iter().find(|(index, _)| *index == reg) else {
            return;
        };
        let mut bytes = self.registers[reg].to_le_bytes();
        for (index, byte) in data.iter().enumerate() {
            if let Some(slot) = bytes.get_mut(offset as usize + index) {
                *slot = *byte;
            }
        }
        let value = u32::from_le_bytes(bytes);
        self.registers[reg] = (self.registers[reg] & !writable) | (value & writable);
    }

    fn bars(&self) -> Vec<vmlab_hv_devices::BarInfo> {
        Vec::new()
    }

    fn bar_read(&mut self, _bar: u8, _offset: u64, data: &mut [u8]) {
        data.fill(0xff);
    }

    fn bar_write(&mut self, _bar: u8, _offset: u64, _data: &[u8]) {}
}

impl Resettable for HostBridge {
    fn reset(&mut self) -> Result<(), vmlab_hv_devices::DeviceError> {
        *self = Self::new();
        Ok(())
    }
}

/// What the machine puts into RAM at power-on and at each reset.
pub(crate) struct Images {
    /// (address, bytes): the device tree, and the kernel and the initial
    /// RAM disk of a boot without firmware.
    pub(crate) loads: Vec<(u64, Vec<u8>)>,
    /// Where the first CPU starts, and what it finds in X0.
    pub(crate) entry: u64,
    pub(crate) x0: u64,
    /// Where the other CPUs wait at power-on, when they do not start off:
    /// the spin table of a Raspberry Pi (phase raspi, RK6).
    pub(crate) secondary: Option<Secondary>,
    /// What the boot stage leaves set in the first CPU beyond its reset
    /// state, at each power-on: SPRR and GXF on for a macOS kernel
    /// collection on the Apple M1 (phase macos-m1, LE3).
    pub(crate) entry_state: Option<fn(&mut State)>,
}

/// The other CPUs of a machine whose firmware leaves them in a loop of its
/// own: each starts at `entry` with X1 at its release address.
pub(crate) struct Secondary {
    pub(crate) entry: u64,
    /// The release address of each CPU, by its number.
    pub(crate) release: Vec<u64>,
}

/// What a caller may replace in a machine: the boot lockstep runs our
/// machine on the firmware inputs of its leader (DESIGN.md O4).
#[derive(Default)]
pub struct Options {
    /// The device tree, in place of the one of `tree.rs`.
    pub dtb: Option<Vec<u8>>,
    /// Wrap the machine as the vCPUs see it: the lockstep takes the device
    /// reads of its leader there.
    pub host: Option<HostWrapper>,
    /// The CPU, in place of the one of the product (DESIGN.md G2): the
    /// lockstep runs the CPU of its leader.
    pub model: Option<&'static CpuModel>,
    /// The interrupt of a PMU in the ACPI tables, for a leader that has
    /// one. The product has none (DESIGN.md V5).
    pub performance_interrupt: Option<u32>,
    /// The fw_cfg files, in directory order, in place of the generated
    /// ones.
    pub fw_cfg_files: Option<Vec<(String, Vec<u8>)>>,
}

pub type HostWrapper = Box<dyn FnOnce(Arc<dyn VcpuHost>) -> Arc<dyn VcpuHost>>;

/// The parts of a built machine whose vCPU threads do not run yet.
pub struct Assembled {
    pub shared: Arc<VmShared>,
    pub vcpus: Vec<Arc<Mutex<EmulatedVcpu>>>,
    pub ram: GuestRam,
}

impl Assembled {
    /// Reset the machine in place, for a caller that runs the vCPUs itself
    /// and holds none of them.
    pub fn reset(&self) -> Result<(), String> {
        let virt = self
            .shared
            .virt
            .get()
            .ok_or("the machine is no virt machine")?;
        virt.reset_with(&self.shared, &self.ram)
    }
}

/// The emulated aarch64 half of a machine: what `VmShared` asks it for.
/// The `virt` machine fills every part. A Raspberry Pi (`raspi.rs`) has no
/// RTC, GED, fw_cfg or PCI bridge, and brings its own peripherals.
pub struct Virt {
    pub(crate) vcpus: Vec<Arc<Mutex<EmulatedVcpu>>>,
    /// For each CPU, whether it is on.
    pub(crate) powered: Mutex<Vec<bool>>,
    pub(crate) clock: Arc<MachineClock>,
    /// The interrupt controller. The Apple M1 has none before its AIC
    /// (phase asahi, card Z2).
    pub(crate) gic: Option<Controller>,
    pub(crate) ged: Option<Arc<Mutex<ged::Ged>>>,
    pub(crate) rtc: Option<Arc<Mutex<Pl031>>>,
    /// The PL011. The Apple M1 has its own serial port in `apple`.
    pub(crate) uart: Option<Arc<Mutex<Pl011>>>,
    /// The host end of the PL011 as a socket, when the machine has one.
    pub(crate) console: Option<HostSocket>,
    pub(crate) fw_cfg: Option<Arc<Mutex<FwCfgMmio>>>,
    /// The bank of the firmware variables.
    pub(crate) flash: Option<Arc<Mutex<CfiFlash>>>,
    pub(crate) bridge: Option<Arc<Mutex<HostBridge>>>,
    pub(crate) functions: Vec<Arc<Mutex<dyn PciSnapshot>>>,
    /// The BARs of the PCI root at power-on.
    pub(crate) bars: Vec<(u8, Vec<(u64, bool)>)>,
    /// Behind a lock: a firmware stage of the machine's own makes them
    /// again at each reset (phase raspi, RF9).
    pub(crate) images: Mutex<Images>,
    /// The sound card, which the poll advances by the time of the machine.
    pub(crate) audio: Option<Arc<Mutex<dyn vmlab_hv_devices::audio::AudioClock>>>,
    /// The time of the machine at the last advance of the sound card.
    pub(crate) audio_ns: Mutex<Option<u64>>,
    /// The CPU model of each vCPU: one for every vCPU, but on the Apple M1
    /// with `apple-m1`, whose two clusters have two core types (phase
    /// asahi C1).
    pub(crate) models: Vec<&'static CpuModel>,
    /// The peripherals of a Raspberry Pi board. Such a machine has no PSCI
    /// but on group B3, the Pi 5 (phase raspi RK6).
    pub(crate) raspi: Option<crate::raspi::Peripherals>,
    /// The peripherals of the Apple M1 (phase asahi). Such a machine has no
    /// PSCI either.
    pub(crate) apple: Option<crate::apple::Peripherals>,
}

fn invalid(message: impl Into<String>) -> VmmError {
    VmmError::InvalidMachine(message.into())
}

/// Static checks of a description of a `virt` machine.
pub fn validate(desc: &MachineDescription) -> Result<(), VmmError> {
    if desc.arch != Arch::Aarch64 || desc.machine != Machine::Virt {
        return Err(invalid(
            "arch aarch64 requires machine=virt, and virt aarch64",
        ));
    }
    if desc.accel != Accel::Tcg {
        return Err(invalid(
            "an aarch64 machine runs on the emulator: accel must be tcg",
        ));
    }
    let gicv3 = gicv3(desc);
    let most = vmlab_hv_firmware::virt::max_vcpus(gicv3);
    if desc.vcpus == 0 || desc.vcpus > u32::from(most) {
        let gic = if gicv3 { "GICv3" } else { "GICv2" };
        return Err(invalid(format!(
            "virt with a {gic} requires vcpus in 1..={most}"
        )));
    }
    if desc.memory_mib < MIN_RAM_MIB || desc.memory_mib > vmlab_hv_firmware::virt::MAX_RAM >> 20 {
        return Err(invalid(format!(
            "memory_mib {} is out of range for virt ({MIN_RAM_MIB} MiB to 255 GiB)",
            desc.memory_mib
        )));
    }
    crate::clock::rtc_base(desc.rtc_base.as_deref())?;
    let unsupported = [
        (!desc.vfio.is_empty(), "vfio"),
        (desc.balloon.is_some(), "balloon"),
        (desc.virtual_display.is_some(), "virtual_display"),
        (desc.window_display.is_some(), "window_display"),
        (desc.tpm.is_some(), "tpm"),
        (desc.floppy.is_some(), "floppy"),
        (desc.applesmc.is_some(), "applesmc"),
        (!desc.hyperv.is_empty(), "hyperv"),
        (!desc.serial_log_port.is_com1(), "serial_log_port"),
    ];
    if let Some((_, name)) = unsupported.iter().find(|(set, _)| *set) {
        return Err(invalid(format!(
            "`{name}` is not a part of the aarch64 virt machine yet"
        )));
    }
    // The CPU model by its name (B3 of phase-aarch64-v8x).
    if let Some(name) = desc.cpu_model.as_deref()
        && vmlab_hv_tcg_aarch64::sysreg::model_named(name).is_none()
    {
        return Err(invalid(format!(
            "cpu_model {name} is not a CPU of the aarch64 virt machine: vmlab-v8.0, vmlab-v8.5, vmlab-v8.5-pauth or vmlab-v8.5-bti"
        )));
    }
    // The display is a 2D virtio-gpu without VGA, as QEMU's
    // `virtio-gpu-pci` on its `virt` machine: there is no legacy VGA to
    // decode, and no host GPU behind it.
    if let Some(display) = &desc.display
        && (display.device != DisplayDevice::VirtioGpu
            || display.gpu.is_some()
            || display.render_node.is_some()
            || display.render_device.is_some()
            || display.rom.is_some()
            || display.vram_bytes != vmlab_hv_proto::machine::default_gpu_vram_bytes())
    {
        return Err(invalid(
            "the display of virt is a 2D virtio-gpu, with no ROM and no GPU acceleration",
        ));
    }
    // One xHCI carries the tablet, the keyboard and the ports of USB
    // passthrough, as on q35.
    if let (Some(tablet), Some(usb)) = (desc.tablet, desc.usb)
        && tablet != usb
    {
        return Err(invalid(
            "the tablet and usb functions must share one xHCI controller",
        ));
    }
    // There is no PS/2 controller: a keyboard is a USB one on the xHCI.
    if desc.usb_keyboard && desc.tablet.or(desc.usb).is_none() {
        return Err(invalid("usb_keyboard requires an xHCI in tablet or usb"));
    }
    // The sound of virt is virtio-snd: an HDA is a chipset function of q35.
    if let Some(audio) = &desc.audio
        && audio.device != AudioDevice::VirtioSnd
    {
        return Err(invalid("the sound card of virt is virtio-snd"));
    }
    // A CD-ROM is an ATAPI drive on a port of the AHCI function, which
    // ejects and changes its medium. Every other disk is virtio-blk, or
    // the namespace of an NVMe function of its own, whose serial number is
    // the disk's id.
    let mut ports = std::collections::BTreeSet::new();
    for disk in &desc.disks {
        let fits = match disk.bus {
            DiskBus::Virtio => !disk.cdrom && disk.path.is_some() && disk.port.is_none(),
            DiskBus::Ahci => {
                disk.cdrom
                    && disk.read_only
                    && !disk.vmstate
                    && disk.pci.is_none()
                    && disk.port.is_some_and(|port| port < 6 && ports.insert(port))
            }
            DiskBus::Nvme => {
                !disk.cdrom
                    && disk.path.is_some()
                    && disk.port.is_none()
                    && (1..=20).contains(&disk.id.len())
                    && disk.id.bytes().all(|b| (0x20..0x7f).contains(&b))
            }
            DiskBus::Ide | DiskBus::Sd | DiskBus::AppleNvme => false,
        };
        if !fits
            || disk
                .path
                .as_ref()
                .is_some_and(|path| path.as_os_str().is_empty())
        {
            return Err(invalid(format!(
                "disk `{}`: a virt disk is a virtio-blk disk with an image, an NVMe disk with \
                 an image and an id of 1 to 20 printable ASCII bytes, or a read-only \
                 CD-ROM on a unique AHCI port in 0..6, with or without a medium",
                disk.id
            )));
        }
    }
    if !ports.is_empty() && desc.ahci_pci.is_none() {
        return Err(invalid("an AHCI CD-ROM requires ahci_pci"));
    }
    for nic in &desc.nics {
        if nic.model != NicModel::Virtio {
            return Err(invalid("a virt NIC is a virtio-net NIC"));
        }
        // A TAP NIC is served in this process, whose writes into guest RAM
        // move the write generations of the emulator. Its queues come over
        // the control socket, which refuses a vhost-net backend here
        // (`NetBackendRegistry::install`): the kernel writes guest RAM past
        // those generations.
    }
    // A share is the in-process virtio-fs device, for the same reason: an
    // external virtiofsd writes guest RAM from another process.
    for share in &desc.shares {
        if !matches!(share.backing(), Some(FsBacking::Directory(_))) {
            return Err(invalid(format!(
                "share `{}`: a virt share is served in process (`path`), not by an \
                 external virtiofsd (`socket`)",
                share.tag
            )));
        }
    }
    // One port may be the PL011 itself: `com1` names the first serial port
    // of a machine.
    let mut uarts = desc.ports.iter().filter(|port| !port.transport.is_virtio());
    if uarts
        .next()
        .is_some_and(|port| port.transport.com_port().is_none_or(|com| !com.is_com1()))
        || uarts.next().is_some()
    {
        return Err(invalid(
            "a virt port is a virtio-serial port, or one `com1` port for the PL011",
        ));
    }
    let image = match &desc.boot {
        Boot::Kernel {
            kernel,
            initrd,
            dtb,
            ..
        } => {
            if dtb.is_some() {
                return Err(invalid(
                    "a virt kernel boot takes no dtb: the machine makes its tree",
                ));
            }
            if !desc.fw_cfg.is_empty() {
                return Err(invalid("fw_cfg files require firmware boot"));
            }
            if let Some(initrd) = initrd
                && !initrd.is_file()
            {
                return Err(invalid(format!(
                    "initrd {} does not exist",
                    initrd.display()
                )));
            }
            kernel
        }
        Boot::Firmware {
            firmware,
            code,
            vars,
            ..
        } => {
            if *firmware != FirmwareKind::Aavmf {
                return Err(invalid("the firmware of virt is aavmf"));
            }
            let vars = vars
                .as_ref()
                .ok_or_else(|| invalid("AAVMF requires a writable vars path"))?;
            if !vars.is_file() {
                return Err(invalid(format!(
                    "firmware vars {} does not exist",
                    vars.display()
                )));
            }
            for file in &desc.fw_cfg {
                fw_cfg::validate_extra_file_name(&file.name).map_err(invalid)?;
            }
            code
        }
        Boot::BoardFirmware {} => {
            return Err(invalid(
                "board_firmware is the boot of a raspi machine: virt boots a kernel or AAVMF",
            ));
        }
        Boot::AppleKernelCollection { .. } => {
            return Err(invalid(
                "apple_kernel_collection is the boot of an apple machine: virt boots a kernel \
                 or AAVMF",
            ));
        }
    };
    if !image.is_file() {
        return Err(invalid(format!(
            "boot image {} does not exist",
            image.display()
        )));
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

/// The Image inside an EFI zboot kernel, which Alpine and Fedora ship for
/// arm64: a PE file whose header says `zimg` at 4, gives the offset and the
/// size of the compressed Image at 8 and 12, and names the compression at
/// 0x18, as the bytes of the guest asset's kernel show. Firmware runs its
/// stub, which unpacks the Image. A
/// boot without firmware unpacks it here, as a boot loader does. Any other
/// image is returned as it is.
fn unpack_zboot(image: Vec<u8>, limit: u64) -> Result<Vec<u8>, VmmError> {
    if image.get(..2) != Some(b"MZ") || image.get(4..8) != Some(b"zimg") {
        return Ok(image);
    }
    let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
    let (offset, size) = (word(8), word(12));
    let compression = image.get(0x18..0x20).unwrap_or_default();
    let Some(payload) = offset
        .checked_add(size)
        .and_then(|end| image.get(offset..end))
    else {
        return Err(invalid("the zboot kernel names a payload outside its file"));
    };
    if !compression.starts_with(b"gzip\0") {
        return Err(invalid(format!(
            "the zboot kernel is compressed with {:?}, and only gzip is unpacked",
            String::from_utf8_lossy(compression).trim_end_matches('\0')
        )));
    }
    let mut unpacked = Vec::new();
    use std::io::Read;
    flate2::read::GzDecoder::new(payload)
        .take(limit + 1)
        .read_to_end(&mut unpacked)
        .map_err(|e| invalid(format!("unpacking the zboot kernel: {e}")))?;
    if unpacked.len() as u64 > limit {
        return Err(invalid("the unpacked zboot kernel does not fit the RAM"));
    }
    Ok(unpacked)
}

/// Where a kernel image is loaded, above the base of RAM: an image with the
/// arm64 header says so itself.
fn kernel_offset(image: &[u8]) -> u64 {
    let field = |at: usize| {
        image
            .get(at..at + 8)
            .map(|bytes| u64::from_le_bytes(bytes.try_into().unwrap()))
    };
    let magic = image.get(0x38..0x3c) == Some(b"ARM\x64");
    match (magic, field(8), field(16)) {
        // A header whose image size is 0 is from before the field counted.
        (true, Some(offset), Some(size)) if size != 0 => offset,
        _ => KERNEL_OFFSET,
    }
}

/// The RAM contents of a boot, and the entry of the first CPU.
fn images(desc: &MachineDescription, dtb: Option<Vec<u8>>) -> Result<Images, VmmError> {
    let ram_size = desc.memory_mib << 20;
    let mut tree = tree::Tree {
        vcpus: desc.vcpus as u8,
        ram_size,
        bootargs: None,
        initrd: None,
        gicv3: gicv3(desc),
        its: its(desc),
    };
    let Boot::Kernel {
        kernel,
        initrd,
        cmdline,
        ..
    } = &desc.boot
    else {
        // The firmware finds the tree at the base of RAM.
        let dtb = dtb.unwrap_or_else(|| tree::build(&tree));
        return Ok(Images {
            loads: vec![(map::RAM_BASE, dtb)],
            entry: map::FLASH_BASE,
            x0: 0,
            secondary: None,
            entry_state: None,
        });
    };
    let kernel = unpack_zboot(read_image(kernel, "kernel", ram_size)?, ram_size)?;
    let kernel_at = map::RAM_BASE + kernel_offset(&kernel);
    let data_at = map::RAM_BASE + (ram_size / 2).min(BOOT_DATA_OFFSET);
    let mut loads = Vec::new();
    let mut next = data_at;
    if let Some(initrd) = initrd {
        let initrd = read_image(initrd, "initrd", ram_size)?;
        tree.initrd = Some((data_at, data_at + initrd.len() as u64));
        next = (data_at + initrd.len() as u64).next_multiple_of(2 << 20);
        loads.push((data_at, initrd));
    }
    tree.bootargs = Some(cmdline.clone());
    let dtb = dtb.unwrap_or_else(|| tree::build(&tree));
    let end = next + dtb.len() as u64;
    if kernel_at + kernel.len() as u64 > data_at || end > map::RAM_BASE + ram_size {
        return Err(invalid(
            "the kernel, the initrd and the device tree do not fit the RAM",
        ));
    }
    loads.push((kernel_at, kernel));
    loads.push((next, dtb));
    Ok(Images {
        loads,
        entry: kernel_at,
        x0: next,
        secondary: None,
        entry_state: None,
    })
}

/// Build the machine and its vCPU threads. With `paused` the vCPUs stay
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
    let cpus = desc.vcpus as usize;
    let ram_size = desc.memory_mib << 20;
    let platform = vmlab_hv_firmware::virt::Platform {
        vcpus: desc.vcpus as u8,
        ram_size,
        uuid: vmlab_hv_firmware::smbios::machine_uuid(&desc.name),
        performance_interrupt: options.performance_interrupt,
        bootorder: match &desc.boot {
            Boot::Firmware { bootorder, .. } => bootorder.clone(),
            Boot::Kernel { .. } | Boot::BoardFirmware {} | Boot::AppleKernelCollection { .. } => {
                Vec::new()
            }
        },
        gicv3: gicv3(desc),
        its: its(desc),
    };

    // The first flash bank is memory that a CPU reads and does not write.
    // The RAM follows at its base.
    let layout = MemLayout {
        regions: vec![
            (map::FLASH_BASE, map::FLASH_BANK),
            (map::RAM_BASE, ram_size),
        ],
        ram: ram_size,
        mmio64_base: map::PCI_MMIO64_BASE,
        mmio64_size: map::PCI_MMIO64_SIZE,
    };
    let ram = GuestRam::for_machine(layout, desc)?;
    // The lockstep's CPU, else the model that the description names, else
    // the CPU of the product (`vmlab-v8.0`).
    let model = options.model.or_else(|| {
        desc.cpu_model
            .as_deref()
            .and_then(vmlab_hv_tcg_aarch64::sysreg::model_named)
    });
    let images = images(desc, options.dtb)?;

    let mut mmio_bus = MmioBus::new();
    let mut on_bus = |base: u64, len: u64, device: Arc<Mutex<dyn BusDevice>>| {
        mmio_bus
            .register(base, len, device)
            .map_err(VmmError::Other)
    };

    // The interrupt controller, with the lines of CPUs that come later.
    let late: Vec<[Arc<LateLine>; 2]> = (0..cpus).map(|_| Default::default()).collect();
    let lines = late
        .iter()
        .map(|[irq, fiq]| gic::CpuLines {
            irq: irq.clone(),
            fiq: fiq.clone(),
        })
        .collect();
    let (gic, msi): (Controller, Arc<dyn MsiSink>) = match gic_version(desc) {
        GicVersion::V2 => {
            let gic = Gic::new("gic", lines, map::SPIS);
            on_bus(
                map::GICD_BASE,
                gic::DISTRIBUTOR_SIZE,
                Arc::new(Mutex::new(gic::Distributor(gic.clone()))),
            )?;
            on_bus(
                map::GICC_BASE,
                gic::CPU_INTERFACE_SIZE,
                Arc::new(Mutex::new(gic::CpuInterface(gic.clone()))),
            )?;
            let v2m = V2m::new(
                gic.clone(),
                map::V2M_BASE,
                u32::from(map::V2M_SPI_BASE),
                u32::from(map::V2M_SPI_COUNT),
            );
            on_bus(
                map::V2M_BASE,
                gic::V2M_SIZE,
                Arc::new(Mutex::new(v2m.clone())),
            )?;
            (Controller::V2(gic), Arc::new(v2m))
        }
        version @ (GicVersion::V3 | GicVersion::V3NoIts) => {
            let gic = Gicv3::new("gicv3", lines, map::SPIS);
            on_bus(
                map::GICD_BASE,
                gicv3::DISTRIBUTOR_SIZE,
                Arc::new(Mutex::new(gicv3::Distributor(gic.clone()))),
            )?;
            on_bus(
                map::GICR_BASE,
                gicv3::Redistributors::size(cpus),
                Arc::new(Mutex::new(gicv3::Redistributors(gic.clone()))),
            )?;
            let its = (version == GicVersion::V3).then(|| {
                Arc::new(Mutex::new(Its::new(
                    "gicv3-its",
                    gic.clone(),
                    ram.device_mem.clone(),
                )))
            });
            if let Some(its) = &its {
                on_bus(map::ITS_BASE, gicv3_its::SIZE, its.clone())?;
            }
            (Controller::V3(gic, its), Arc::new(NoMsi))
        }
    };
    // The sink of the messages of the function at `slot` and `function` of
    // bus 0: behind an ITS its requester ID is its DeviceID (the `msi-map`
    // of the device tree and the IORT), else the machine's one sink.
    let its = gic.its().map(|its| its.lock().clone());
    let msi_of = |slot: u8, function: u8| -> Arc<dyn MsiSink> {
        match &its {
            Some(its) => Arc::new(its.sink(
                map::ITS_BASE + gicv3_its::TRANSLATER,
                u32::from(slot) << 3 | u32::from(function),
            )),
            None => msi.clone(),
        }
    };
    let spi = |spi: u32| gic.spi_line(spi);

    let serial_log = SerialLog::of(desc, "pl011")?;
    // The PL011 writes the serial log. A `com1` port is its host end as a
    // socket too: the client reads what the log gets, and what it sends
    // the guest receives.
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(serial_log.clone())];
    let mut console = None;
    if let Some(port) = desc.ports.iter().find(|port| !port.transport.is_virtio()) {
        let socket = HostSocket::bind(&port.socket).map_err(|e| {
            VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
        })?;
        outputs.push(Box::new(socket.output()));
        console = Some(socket);
    }
    let uart = Arc::new(Mutex::new(Pl011::new(
        "pl011",
        SerialOut::new(Box::new(Tee(outputs))),
        spi(map::UART_SPI),
    )));
    on_bus(map::UART_BASE, pl011::SIZE, uart.clone())?;

    let clock = Arc::new(MachineClock::new(COUNTER_FREQUENCY));
    let rtc = Arc::new(Mutex::new(Pl031::new(
        "pl031",
        crate::clock::rtc_base(desc.rtc_base.as_deref())? as u32,
        clock.clone(),
        spi(map::RTC_SPI),
    )));
    on_bus(map::RTC_BASE, pl031::SIZE, rtc.clone())?;

    let ged = Arc::new(Mutex::new(ged::Ged::new("ged", spi(map::GED_SPI))));
    on_bus(map::GED_BASE, ged::SIZE, ged.clone())?;

    on_bus(
        map::VIRTIO_MMIO_BASE,
        map::VIRTIO_MMIO_COUNT * map::VIRTIO_MMIO_SIZE,
        Arc::new(Mutex::new(EmptyTransports)),
    )?;

    let mut firmware = match options.fw_cfg_files {
        Some(files) => {
            vmlab_hv_firmware::FwCfg::for_virt_files(ram.device_mem.clone(), &platform, files)
        }
        None => vmlab_hv_firmware::FwCfg::for_virt(ram.device_mem.clone(), &platform),
    }
    .map_err(VmmError::InvalidMachine)?;
    crate::builder::add_fw_cfg_files(&mut firmware, desc)?;
    let fw_cfg = Arc::new(Mutex::new(FwCfgMmio(firmware)));
    on_bus(map::FW_CFG_BASE, fw_cfg::MMIO_SIZE, fw_cfg.clone())?;

    // The flash banks of a firmware boot.
    let mut flash = None;
    if let Boot::Firmware { code, vars, .. } = &desc.boot {
        let code = read_image(code, "firmware code", map::FLASH_BANK)?;
        ram.mem
            .write_slice(
                &vec![0xff; map::FLASH_BANK as usize],
                GuestAddress(map::FLASH_BASE),
            )
            .and_then(|()| ram.mem.write_slice(&code, GuestAddress(map::FLASH_BASE)))
            .map_err(|e| VmmError::Memory(format!("loading the firmware code: {e}")))?;
        let vars = vars.as_ref().expect("validated");
        let bank = CfiFlash::open(vars, true).map_err(|e| VmmError::DeviceUnavailable {
            device: "pflash",
            reason: format!("firmware vars {}: {e}", vars.display()),
        })?;
        let bank = Arc::new(Mutex::new(bank));
        on_bus(
            map::FLASH_BASE + map::FLASH_BANK,
            cfi::BANK_SIZE as u64,
            bank.clone(),
        )?;
        flash = Some(bank);
    }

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
    let mut next_slot = 1u8;
    let mut functions: Vec<Arc<Mutex<dyn PciSnapshot>>> = Vec::new();
    let mut place = |address: Option<vmlab_hv_proto::machine::PciAddress>,
                     vectors: u16|
     -> Result<(u8, u8, PciWiring), VmmError> {
        let (slot, function) = match address {
            Some(address) if address.bus == 0 => (address.device, address.function),
            Some(_) => return Err(invalid("a virt function sits on bus 0")),
            None => {
                let slot = next_slot;
                next_slot += 1;
                (slot, 0)
            }
        };
        if slot == 0 || slot >= 32 || function >= 8 {
            return Err(invalid("a virt function takes a slot in 1..=31"));
        }
        next_slot = next_slot.max(slot + 1);
        // Pin INTA of a slot is one of the four lines of the host, by the
        // slot (the `interrupt-map` of the device tree).
        let line = map::PCI_INTX_SPI + u32::from(slot) % 4;
        // QEMU's virt presents a virtio function on its root bus as a
        // transitional one (1af4:1000 to 1af4:103f, with an I/O BAR, read
        // from its monitor). AAVMF's driver of a modern-only function wants
        // a subsystem ID of 0x40 or more, so it would bind none of ours.
        Ok((
            slot,
            function,
            PciWiring {
                msi: msi_of(slot, function),
                intx: Some(spi(line)),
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
    for disk in desc.disks.iter().filter(|disk| disk.bus == DiskBus::Virtio) {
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
    // Each NVMe disk: a controller of its own, its one namespace on the
    // image.
    for disk in desc.disks.iter().filter(|disk| disk.bus == DiskBus::Nvme) {
        let (slot, function, wiring) = place(disk.pci, 1)?;
        let intx = wiring.intx.expect("a virt function has its INTx line");
        let image =
            crate::factory::open_image(disk).map_err(unavailable(format!("disk `{}`", disk.id)))?;
        let nvme = vmlab_hv_devices::nvme::Nvme::new(
            format!("nvme-{}", disk.id),
            ram.device_mem.clone(),
            intx,
            wiring.msi,
            Box::new(crate::factory::SharedDisk(image.clone())),
            &disk.id,
        )
        .map_err(|e| VmmError::Other(format!("disk `{}`: {e}", disk.id)))?;
        let nvme = Arc::new(Mutex::new(nvme));
        pci_root
            .lock()
            .add_device_at(slot, function, nvme.clone())
            .map_err(VmmError::Other)?;
        functions.push(nvme);
        disks.push(DiskNode {
            id: disk.id.clone(),
            writable: !disk.read_only,
            vmstate: disk.vmstate,
            image,
        });
    }
    // The CD-ROMs: ATAPI drives on the ports of one AHCI function, in the
    // slot of the first, which eject and change their media.
    let mut optical = Vec::new();
    if let Some(address) = desc.ahci_pci {
        let (slot, function, wiring) = place(Some(address), 1)?;
        let intx = wiring.intx.expect("a virt function has its INTx line");
        let ahci = Arc::new(Mutex::new(vmlab_hv_devices::ahci::Ahci::new(
            "ahci",
            ram.device_mem.clone(),
            intx,
            wiring.msi,
        )));
        for disk in desc.disks.iter().filter(|disk| disk.bus == DiskBus::Ahci) {
            let port = usize::from(disk.port.expect("validated"));
            let image = disk
                .path
                .as_ref()
                .map(|_| crate::factory::open_image(disk))
                .transpose()
                .map_err(unavailable(format!("CD-ROM `{}`", disk.id)))?;
            ahci.lock()
                .attach_cdrom(
                    port,
                    image.as_ref().map(|image| {
                        Box::new(crate::factory::SharedDisk(image.clone()))
                            as Box<dyn vmlab_disk::DiskImage>
                    }),
                )
                .map_err(|e| VmmError::Other(format!("CD-ROM `{}`: {e}", disk.id)))?;
            optical.push((
                disk.id.clone(),
                crate::vm::OpticalSlot::Ahci {
                    controller: ahci.clone(),
                    port,
                },
            ));
            if let Some(image) = image {
                disks.push(DiskNode {
                    id: disk.id.clone(),
                    writable: false,
                    vmstate: false,
                    image,
                });
            }
        }
        pci_root
            .lock()
            .add_device_at(slot, function, ahci.clone())
            .map_err(VmmError::Other)?;
        functions.push(ahci);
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
    // NICs, as they follow them in QEMU's argv.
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
    // One xHCI carries the tablet, the keyboard and the ports that USB
    // passthrough plugs host devices into.
    let mut xhci = None;
    if let Some(address) = desc.tablet.or(desc.usb) {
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
    // virtio-snd, a modern virtio function (virtio-snd has no transitional
    // identity), paced by the clock of the machine in `Virt::poll`.
    let mut audio = None;
    let mut sound = None;
    if let Some(section) = &desc.audio {
        let host = crate::audio::host(section);
        sound = Some(crate::audio::ways(section, &host));
        let (slot, function, wiring) = place(section.pci, 5)?;
        let (snd, device) = vmlab_hv_devices::virtio::sound::VirtioSnd::new_shared(
            "virtio-snd",
            host,
            section.microphone,
        );
        let snd_function = Arc::new(Mutex::new(
            vmlab_hv_devices::virtio::pci::VirtioPciDevice::new(
                "virtio-snd",
                Box::new(device),
                ram.device_mem.clone(),
                Some(wiring.msi),
                wiring.intx,
            ),
        ));
        pci_root
            .lock()
            .add_device_at(slot, function, snd_function.clone())
            .map_err(VmmError::Other)?;
        functions.push(snd_function);
        let clock: Arc<Mutex<dyn vmlab_hv_devices::audio::AudioClock>> = snd;
        audio = Some(clock);
    }
    // The virtio-fs shares come last, as they do in QEMU's argv. virtio-fs
    // has no transitional identity: the function is a modern one, as QEMU's
    // `vhost-user-fs-pci` is, which the guest's kernel binds and AAVMF
    // does not need.
    for share in &desc.shares {
        let (slot, function, mut wiring) = place(share.pci, 2)?;
        wiring.transitional = false;
        let built = factory
            .fs_share(share, &ram.device_mem, wiring)
            .map_err(unavailable(format!("share `{}`", share.tag)))?;
        pci_root
            .lock()
            .add_device_at(slot, function, built.function.clone())
            .map_err(VmmError::Other)?;
        functions.extend(built.snapshot);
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
    let _ = shared.serial_log.set(serial_log);
    *shared.vga.lock() = video;
    *shared.sound.lock() = sound;
    *shared.xhci.lock() = xhci;
    shared
        .usb_hotplug
        .store(desc.usb.is_some(), std::sync::atomic::Ordering::SeqCst);
    *shared.optical.lock() = optical;
    shared.set_reset_description(desc.clone());
    crate::snapshot::remove_stale_checkpoints(&disks).map_err(|error| {
        VmmError::Other(format!("cleaning stale rollback checkpoints: {error}"))
    })?;
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: crate::builder::machine_digest(desc),
        disks,
        nodes: functions.iter().cloned().map(DeviceNode::Virtio).collect(),
    }));

    // The CPUs, on the memory and the bus of the machine.
    let host: Arc<dyn VcpuHost> = shared.clone();
    let host = match options.host {
        Some(wrap) => wrap(host),
        None => host,
    };
    let bus = GuestBus::with_roms(
        ram.mem.clone(),
        host,
        cpus,
        &[(map::FLASH_BASE, map::FLASH_BANK)],
    )
    .map_err(VmmError::Other)?;
    let mut vcpus = Vec::with_capacity(cpus);
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(cpus));
    for (id, lines) in late.iter().enumerate() {
        let mut vcpu = EmulatedVcpu::new(
            id as u8,
            bus.clone(),
            State::reset(0),
            Clock::host(0, COUNTER_FREQUENCY),
        );
        if cpus > 1 {
            vcpu.set_shootdown(shootdown.clone());
        }
        let counter = clock.clone();
        vcpu.set_counter(Arc::new(move || counter.anchor()), COUNTER_FREQUENCY);
        vcpu.set_timer_lines(TimerLines {
            physical: gic.ppi_line(id, map::TIMER_PHYSICAL_INTID),
            virtual_: gic.ppi_line(id, map::TIMER_VIRTUAL_INTID),
        });
        // The CPU interface of a GICv3 is system registers that the machine
        // adds to the core (DESIGN.md V3).
        if let Controller::V3(gic, _) = &gic {
            let gic = gic.clone();
            vcpu.cpu().hooks.register = Some(Arc::new(move |state, encoding, write| {
                Gicv3::lock(&gic).system_register(id, state.context.el, encoding, write)
            }));
        }
        let cpu_lines = vcpu.lines();
        let _ = lines[0].0.set(cpu_lines.irq);
        let _ = lines[1].0.set(cpu_lines.fiq);
        vcpus.push(Arc::new(Mutex::new(vcpu)));
    }
    if sharing_from_environment() == Sharing::All {
        EmulatedVcpu::share_code(&vcpus, &bus).log();
    }

    let virt = Arc::new(Virt {
        vcpus: vcpus.clone(),
        powered: Mutex::new(vec![false; cpus]),
        clock,
        gic: Some(gic),
        ged: Some(ged),
        rtc: Some(rtc),
        uart: Some(uart),
        console,
        fw_cfg: Some(fw_cfg),
        flash,
        bridge: Some(bridge),
        functions,
        bars,
        images: Mutex::new(images),
        audio,
        audio_ns: Mutex::new(None),
        models: vec![model.unwrap_or(&vmlab_hv_tcg_aarch64::sysreg::V8_0); cpus],
        raspi: None,
        apple: None,
    });
    virt.power_on(&ram)?;
    shared
        .virt
        .set(virt)
        .map_err(|_| VmmError::Other("the machine has a virt half already".into()))?;
    Ok(Assembled { shared, vcpus, ram })
}

impl Virt {
    pub(crate) fn report_boot_counts(&self) {
        if let Some(apple) = &self.apple {
            apple.report_stall();
        }
        let instructions = std::env::var_os("VMLAB_HV_BOOT_INSTRUCTIONS").is_some();
        if instructions || std::env::var_os("VMLAB_HV_BOOT_BLOCK_COUNTS").is_some() {
            for vcpu in &self.vcpus {
                vcpu.lock().report_boot_counts(instructions);
            }
        }
    }

    pub(crate) fn vcpus(&self) -> usize {
        self.vcpus.len()
    }

    /// The backend of the vCPU `id`, for the debug port.
    pub(crate) fn vcpu(&self, id: u8) -> Option<Arc<Mutex<EmulatedVcpu>>> {
        self.vcpus.get(usize::from(id)).cloned()
    }

    pub(crate) fn powered(&self, id: u8) -> bool {
        self.powered
            .lock()
            .get(usize::from(id))
            .copied()
            .unwrap_or(false)
    }

    /// The state of the CPU `id` when it starts at `entry` with `x0`: EL1
    /// with every interrupt masked and the MMU off.
    pub(crate) fn start_state(&self, id: usize, entry: u64, x0: u64) -> State {
        // A CPU with EL2 starts there, as the real chip starts its boot
        // stage (phase asahi E1, card Z5: `apple-m1`, with HCR_EL2.E2H
        // reading as one). The others start at EL1.
        let model = self.models[id];
        let mut state = if model
            .extensions
            .contains(vmlab_hv_tcg_aarch64::sysreg::Extensions::EL2)
        {
            State::reset_at_el2(entry, model)
        } else {
            State::reset_as(entry, model)
        };
        // The architecture leaves the flags of a reset unknown. The CPU of
        // QEMU starts with Z set (the first record of the boot lockstep),
        // and so does this one (DESIGN.md P2).
        state.set_nzcv(0b0100);
        state.set_x(0, x0);
        // The affinity of the CPU: its number at level 0 under a GICv2, 16
        // to a cluster under a GICv3.
        // A Raspberry Pi gives its own: the Pi 5 numbers its CPUs at level 1
        // (phase raspi RD4, the `reg` of its CPU nodes).
        let gicv3 = self.gic.as_ref().is_some_and(Controller::gicv3);
        state.system.regs[vmlab_hv_tcg_aarch64::sysreg::reg::MPIDR_EL1] |= match &self.raspi {
            Some(raspi) => raspi.affinity(id),
            None => vmlab_hv_firmware::virt::cpu_affinity(id as u64, gicv3),
        };
        // The Apple M1 gives each CPU the part number and the affinity of
        // its core (phase asahi, card Z2).
        if self.apple.is_some() {
            crate::apple::cpu::identify(&mut state, id);
        }
        // ID_AA64PFR0_EL1.GIC: the system register interface of a GICv3.
        if gicv3 {
            state.system.regs[vmlab_hv_tcg_aarch64::sysreg::index("ID_AA64PFR0_EL1")] |= 1 << 24;
        }
        // What the firmware of the board writes into CNTFRQ_EL0 (V4 of 3d,
        // RK5 of phase raspi): the frequency of the system counter.
        state.system.regs[vmlab_hv_tcg_aarch64::sysreg::position("CNTFRQ_EL0")] =
            self.clock.frequency;
        // VPIDR_EL2 and VMPIDR_EL2 start as the identity of the CPU, which
        // a guest at EL1 reads by MIDR_EL1 and MPIDR_EL1 until its
        // hypervisor writes them (phase asahi E9).
        if state.has_el2() {
            use vmlab_hv_tcg_aarch64::sysreg::reg;
            state.system.regs[reg::VPIDR_EL2] = state.system.regs[reg::MIDR_EL1];
            state.system.regs[reg::VMPIDR_EL2] = state.system.regs[reg::MPIDR_EL1];
        }
        state
    }

    /// Put the RAM contents of the boot in place, the first CPU at its
    /// entry and every other CPU off. The threads of the vCPUs are parked,
    /// or do not run yet.
    pub(crate) fn power_on(&self, ram: &GuestRam) -> Result<(), VmmError> {
        let images = self.images.lock();
        for (address, bytes) in &images.loads {
            ram.mem
                .write_slice(bytes, GuestAddress(*address))
                .map_err(|e| VmmError::Memory(format!("loading the boot images: {e}")))?;
        }
        let mut powered = self.powered.lock();
        for (id, vcpu) in self.vcpus.iter().enumerate() {
            let state = match (id, &images.secondary) {
                (0, _) => {
                    let mut state = self.start_state(id, images.entry, images.x0);
                    if let Some(entry_state) = images.entry_state {
                        entry_state(&mut state);
                    }
                    state
                }
                (_, Some(secondary)) => {
                    let mut state = self.start_state(id, secondary.entry, 0);
                    state.set_x(1, secondary.release.get(id).copied().unwrap_or(0));
                    state
                }
                (_, None) => self.start_state(id, 0, 0),
            };
            vcpu.lock().reset(state);
            // A secondary CPU of a spin table waits parked until its
            // release address is written (`release_secondaries`).
            powered[id] = id == 0;
        }
        Ok(())
    }

    /// Reset the machine in place. Every vCPU thread is parked.
    pub(crate) fn reset(&self, shared: &VmShared) -> Result<(), String> {
        let ram = shared.ram().ok_or("reset has no guest RAM")?;
        self.reset_with(shared, &ram)
    }

    fn reset_with(&self, shared: &VmShared, ram: &GuestRam) -> Result<(), String> {
        let device = |e: vmlab_hv_devices::DeviceError| e.to_string();
        if let Some(gic) = &self.gic {
            gic.reset().map_err(device)?;
        }
        if let Some(uart) = &self.uart {
            uart.lock().reset().map_err(device)?;
        }
        if let Some(apple) = &self.apple {
            apple.reset()?;
        }
        if let Some(rtc) = &self.rtc {
            rtc.lock().reset().map_err(device)?;
        }
        if let Some(ged) = &self.ged {
            ged.lock().reset().map_err(device)?;
        }
        if let Some(fw_cfg) = &self.fw_cfg {
            fw_cfg.lock().rewind();
        }
        if let Some(flash) = &self.flash {
            flash.lock().reset().map_err(device)?;
        }
        if let Some(bridge) = &self.bridge {
            bridge.lock().reset().map_err(device)?;
        }
        if let Some(raspi) = &self.raspi {
            raspi.reset()?;
            // The firmware stage runs again: a guest update may have
            // written a new kernel to its boot partition (RF9).
            if let Some(images) = raspi.restage(shared)? {
                *self.images.lock() = images;
            }
        }
        for function in &self.functions {
            function.lock().reset().map_err(device)?;
        }
        shared
            .pci_root
            .lock()
            .restore_bar_states(&self.bars)
            .map_err(|e| format!("PCI root: {e}"))?;
        self.power_on(ram).map_err(|e| e.to_string())
    }

    pub(crate) fn clock_running(&self, running: bool) {
        // The vCPUs can still run here, and a pause waits for the GPU's job:
        // the clock stops after that wait. A guest that reads a clock which
        // stands, and then goes on from there, sees time run back.
        if let (Some(apple), false) = (&self.apple, running) {
            apple.hold_gpu(true);
        }
        self.clock.set_running(running);
        if let (Some(apple), true) = (&self.apple, running) {
            apple.hold_gpu(false);
        }
        if let Some(audio) = &self.audio {
            audio.lock().set_paused(!running);
        }
    }

    /// The guest sleeps with its RAM kept. The system counter of an Apple M1
    /// goes on: XNU calls it a clock that ticks during sleep
    /// (`HAS_CONTINUOUS_HWCLOCK` of `pexpert/arm64/H13.h`), and takes the
    /// time asleep from it at the wake (`clock_wakeup_calendar_hwclock` of
    /// `osfmk/kern/clock.c`; card #3118). Every other machine stops its
    /// clock.
    pub(crate) fn clock_sleeps(&self) {
        self.clock_running(self.apple.is_some());
    }

    /// Start each secondary CPU of a spin table whose release address is
    /// no longer 0. It starts in the stub, which reads the address and goes
    /// there: the wait of the stub is done here, parked, and not as a loop
    /// of `WFE` that the emulator would run without end (`WFE` is a `NOP`).
    fn release_secondaries(&self, shared: &VmShared) {
        let images = self.images.lock();
        let Some(secondary) = &images.secondary else {
            return;
        };
        let Some(ram) = shared.ram() else {
            return;
        };
        let mut powered = self.powered.lock();
        let mut woke = false;
        for (id, address) in secondary.release.iter().enumerate().skip(1) {
            if powered.get(id) != Some(&false) {
                continue;
            }
            let mut entry = [0u8; 8];
            if ram
                .mem
                .read_slice(&mut entry, GuestAddress(*address))
                .is_ok()
                && u64::from_le_bytes(entry) != 0
            {
                powered[id] = true;
                woke = true;
            }
        }
        drop(powered);
        drop(images);
        if woke {
            shared.wake_parked();
        }
    }

    /// Start the CPU `id`, which is off, at `entry`: the CPU start block of
    /// the Apple M1 (phase asahi H6). A CPU that runs already goes on.
    fn start_cpu(&self, shared: &VmShared, id: usize, entry: u64) {
        let mut powered = self.powered.lock();
        if powered.get(id) != Some(&false) {
            log::info!("vmlab-hv: CPU {id} runs already, and goes on");
            return;
        }
        // The CPU is off: its thread is parked, and holds its backend for no
        // longer than that.
        self.vcpus[id].lock().start(self.start_state(id, entry, 0));
        if let Some(apple) = &self.apple {
            apple.cores.start_core(id);
        }
        powered[id] = true;
        drop(powered);
        shared.wake_parked();
    }

    /// Take every CPU off for the sleep of the Apple M1 (card #3095), once
    /// each that is on is on its way down. A wake on another thread takes
    /// the timer back before it powers the first CPU, so this never puts a
    /// machine that wakes to sleep again.
    pub(crate) fn power_down(&self, apple: &crate::apple::Peripherals) -> bool {
        let mut powered = self.powered.lock();
        let down = apple.sleeps(&powered);
        if down {
            powered.fill(false);
            // With the state still locked: a wake that comes next finds the
            // watchdog stopped, and lets it go on (card #3118).
            apple.watchdog_stopped(true);
        }
        down
    }

    /// The machine wakes from its sleep (card #3095): the first CPU starts
    /// at its reset address, and starts the others itself.
    pub(crate) fn wake(&self, shared: &VmShared) {
        if let Some(apple) = &self.apple {
            apple.watchdog_stopped(false);
            self.start_cpu(shared, 0, apple.wake());
        }
    }

    /// Give the sound card the time of the machine since the last call.
    /// The clock stands still while the machine is paused, and a snapshot
    /// load puts it back: then the card waits for the next call.
    fn advance_audio(&self) {
        let Some(audio) = &self.audio else {
            return;
        };
        let now = self.clock.now_ns();
        let mut last = self.audio_ns.lock();
        let elapsed = last.map_or(0, |last| now.saturating_sub(last));
        *last = Some(now);
        if elapsed == 0 {
            return;
        }
        // A host stream that fails stops that stream, and the device tells
        // the guest. It never stops the machine.
        if let Err(e) = audio
            .lock()
            .advance(std::time::Duration::from_nanos(elapsed))
        {
            log::warn!("vmlab-hv: audio stream error: {e}");
        }
    }

    /// The USB controllers of the Apple machine.
    pub(crate) fn xhci(&self) -> &[Arc<Mutex<vmlab_hv_devices::usb::XhciController>>] {
        self.apple.as_ref().map_or(&[], |apple| apple.xhci())
    }

    /// What the events thread of the machine does each millisecond.
    pub(crate) fn poll(&self, shared: &VmShared) -> Result<(), String> {
        if let Some(rtc) = &self.rtc {
            rtc.lock().tick();
        }
        self.release_secondaries(shared);
        if let Some(raspi) = &self.raspi {
            match raspi.poll() {
                Some(vmlab_hv_devices::bcm2835::pm::Action::Reset) => shared.request_reset(),
                Some(vmlab_hv_devices::bcm2835::pm::Action::PowerOff) => {
                    shared.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown))
                }
                None => {}
            }
        }
        self.advance_audio();
        // Not while a snapshot operation has the machine (card #1519, F10
        // of Z16-REPORT.md): a load puts the clock back before it restores
        // the watchdog, and the watchdog, counting from the later time it
        // still holds, bit at each poll until its state came back. The
        // machine is stopped then: nothing of the guest waits on a poll.
        if let Some(apple) = &self.apple
            && shared.status() == RunState::Suspended
        {
            // The chip is off (card #3095): only a wake is looked for.
            if !shared.snapshot_busy() {
                if apple.usb_wakes() {
                    log::info!("apple: a USB device wakes the machine");
                    shared.wake_guest();
                } else if apple.alarm_wakes() {
                    log::info!("apple: the alarm of the clock wakes the machine");
                    shared.wake_guest();
                }
            }
        } else if let Some(apple) = &self.apple
            && !shared.snapshot_busy()
        {
            let events = apple.poll();
            for (id, entry) in events.starts {
                self.start_cpu(shared, id, entry);
            }
            if events.power_off {
                shared.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown));
            } else if events.reset {
                shared.request_reset();
            } else if events.sleep && shared.suspend_guest_when(|| self.power_down(apple)) {
                log::info!("apple: the chip is powered down, and RAM stays on");
            }
        }
        if let (Some(console), Some(uart)) = (&self.console, &self.uart) {
            // What the receive FIFO has room for. The rest waits in the
            // socket.
            let mut uart = uart.lock();
            let mut bytes = [0u8; 32];
            let room = uart.can_receive().min(bytes.len());
            let count = console.read(&mut bytes[..room]);
            uart.receive(&bytes[..count]);
        }
        if let Some(flash) = &self.flash {
            flash
                .lock()
                .sync_due()
                .map_err(|e| format!("firmware vars: {e}"))?;
        }
        Ok(())
    }

    pub(crate) fn flush(&self) -> Result<(), String> {
        match &self.flash {
            Some(flash) => flash.lock().flush().map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// Press the power button: the guest hears of it through the GED. A
    /// Raspberry Pi has no power button.
    pub(crate) fn power_button(&self) {
        match &self.ged {
            Some(ged) => ged.lock().power_down(),
            None => log::warn!("vmlab-hv: this machine has no power button"),
        }
    }

    /// The offset of `address` in the I/O port window of the PCI host.
    fn pio(address: u64) -> Option<u16> {
        address
            .checked_sub(map::PCI_PIO_BASE)
            .filter(|offset| *offset < map::PCI_PIO_SIZE)
            .map(|offset| offset as u16)
    }

    /// A read of the bus by a CPU. `false`: nothing decodes the address.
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
            if let Some(apple) = &self.apple {
                apple.touched(address, false);
            }
            shared.mmio_bus().read(address, data);
            return true;
        }
        data.fill(0);
        // A peripheral of a Raspberry Pi that is not modelled (tier T3)
        // reads 0, and so does any address of an Apple M1 that no device
        // decodes.
        self.raspi
            .as_ref()
            .is_some_and(|raspi| raspi.absent(address, false))
            || self
                .apple
                .as_ref()
                .is_some_and(|apple| apple.absent(address, false))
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
        if shared.mmio_bus().covers(address) {
            if let Some(apple) = &self.apple {
                apple.touched(address, true);
            }
            shared.mmio_bus().write(address, data);
            return true;
        }
        self.raspi
            .as_ref()
            .is_some_and(|raspi| raspi.absent(address, true))
            || self
                .apple
                .as_ref()
                .is_some_and(|apple| apple.absent(address, true))
    }

    /// Serve a call of the guest: PSCI, on both conduits.
    pub(crate) fn hypercall(
        &self,
        shared: &VmShared,
        id: u8,
        call: &Hypercall,
    ) -> HypercallOutcome {
        // A Raspberry Pi of groups B1 and B2 has no PSCI, and no EL2 or EL3
        // to take a call: `HVC` and `SMC` are undefined. The Pi 5 of group
        // B3 has PSCI on `SMC` (phase raspi RK6, its tree's `/psci`).
        // Neither has the Apple M1 (phase asahi B7).
        // `HVC` stays undefined there: the board has no EL2.
        if self.apple.is_some()
            || self
                .raspi
                .as_ref()
                .is_some_and(|raspi| !raspi.psci() || call.conduit != crate::vcpu::Conduit::Smc)
        {
            return HypercallOutcome::Refused;
        }
        let function = call.arguments[0] as u32;
        let mut arguments = [call.arguments[1], call.arguments[2], call.arguments[3]];
        // The Pi 5 names its CPUs at affinity level 1: the target of a call
        // becomes the number that `psci::decide` reads.
        if let Some(raspi) = &self.raspi
            && psci::takes_affinity(function)
        {
            arguments[0] = raspi.psci_target(arguments[0]);
        }
        // The call returns in X0 and keeps X1 to X3.
        let kept = [call.arguments[1], call.arguments[2], call.arguments[3]];
        let returns = |value: u64| HypercallOutcome::Return([value, kept[0], kept[1], kept[2]]);
        let mut powered = self.powered.lock();
        match psci::decide(function, arguments, &powered) {
            psci::Action::Return(value) => returns(value),
            psci::Action::Off => {
                powered[usize::from(id)] = false;
                returns(psci::SUCCESS)
            }
            psci::Action::On {
                cpu,
                entry,
                context,
            } => {
                // The CPU is off: its thread is parked, or is on its way
                // there, and holds its backend for no longer than that.
                let target = usize::from(cpu);
                self.vcpus[target]
                    .lock()
                    .start(self.start_state(target, entry, context));
                powered[target] = true;
                drop(powered);
                shared.wake_parked();
                returns(psci::SUCCESS)
            }
            psci::Action::SystemOff => {
                drop(powered);
                shared.request_exit(ExitReason::Shutdown(ShutdownReason::GuestShutdown));
                returns(psci::SUCCESS)
            }
            psci::Action::SystemReset => {
                drop(powered);
                shared.request_reset();
                returns(psci::SUCCESS)
            }
        }
    }
}

#[cfg(test)]
mod tests;
