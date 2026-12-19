//! The Raspberry Pi machines (phase raspi, `hv/docs/plans/phase-raspi/
//! DESIGN.md`, RG1). The first board is the Pi 4B of group B2: a BCM2711
//! with four Cortex-A72 cores, its GIC-400, its PL011, the aux block with
//! the mini UART, the system timer, the VideoCore mailbox, the power
//! manager, the RNG200, the EMMC2 with the machine's SD card and the
//! radio's SDHCI without one (card RC2), the framebuffer of the firmware
//! with the memory copies of the DMA engine that its console uses (RD7,
//! card RC4), the PCIe host with the VL805 xHCI behind it, which carries
//! a USB keyboard and tablet (card RC5), the GENET network device with its
//! PHY on the machine's one NIC (card RC6), the SoC's DWC2, which
//! `dtoverlay=dwc2` turns on, with the CM4's USB port on it when the tree
//! leaves the SoC's xHCI off (card #1562), and the register files of tier
//! T2 (RD2). Every
//! other address of the peripheral range reads 0 and ignores a write (tier
//! T3); the first access to each page of it is logged.
//!
//! The vCPUs run on the emulator, as on `virt`, and the machine is a
//! `Virt` with a board of its own: no RTC, no GED, no fw_cfg, no PSCI, and
//! its one PCI host is the BCM2711's (`pcie.rs`), not an ECAM. It boots in
//! one of two ways. `Boot::BoardFirmware` runs the firmware stage of
//! `vmlab_hv_firmware::raspi` (RF, card RC3) over the machine's one disk,
//! the SD card, at power-on and again at each reset: the kernel, the initial
//! RAM disk and the edited tree that the card's `config.txt` names.
//! `Boot::Kernel` with a device tree loads the kernel and the tree as they
//! are (RF8): the kernel at 0x20_0000 and the tree at 0x0800_0000, where
//! QEMU's `raspi4b` puts them, so that the boot lockstep compares the same
//! addresses. The first CPU enters the kernel at EL1
//! (RK2). The others start in a stub of the machine's own at address 0,
//! which reads the CPU's release address of the spin table of the tree
//! (`0xd8 + 8 * n`) and jumps to what the kernel wrote there (RK6). The
//! wait before it is the machine's: a CPU stays parked until its release
//! address is not 0, as `WFE` is a `NOP` on the emulator and a loop of it
//! would take a host core. The tree reserves that page (`/memreserve/`).
//!
//! The second board is the Pi 3B of group B1 (card RC10): a BCM2837 with
//! four Cortex-A53 cores, whose interrupts are the two controllers of the
//! BCM2836 family (`vmlab_hv_devices::bcm2836`, RG2) in place of a GIC: the
//! legacy controller takes the interrupts of the peripherals, and the
//! ARM-local controller takes its output, the timers and the IPIs and
//! drives each core. The peripherals that the two groups share sit at the
//! B1 base 0x3f00_0000 (the map of RD3): the system timer, the DMA engine,
//! the mailbox with the framebuffer, the power manager, the PL011, the aux
//! block with the mini UART, the clock manager and the GPIO files, and the
//! radio's SDHCI with no card, and SDHOST with the machine's SD card, whose
//! blocks the DMA engine moves through DREQ 13 (card RC11). The DWC2 at
//! 0x3f98_0000 has the LAN9514's hub on its root port, with the network
//! function, the USB keyboard and the tablet behind it, and the MPHI beside
//! it (RC12). The RNG and the thermal sensor's file complete the map
//! (RC13). A direct boot loads its kernel and its tree where the Pi 4B's
//! do, and its counter runs at 19.2 MHz (RK5).
//!
//! The other boards of B1 (card RC13) are the Pi 3B's machine with their
//! own table: the RAM sizes, the revision code, the tree that the firmware
//! stage loads, and the USB devices on the DWC2 (`b1_usb`): the 3B+ has
//! its LAN7800 behind two LAN7515 hubs, and the 3A+, the CM3, the CM3+ and
//! the Zero 2 W, which have no wired network, get the LAN9514's network
//! function as a USB adapter behind a generic hub (Q4). Every board takes
//! snapshots (RG7): group B2 since RC7, group B1 since RC13, group B3 since
//! RC17.
//!
//! The third board is the Pi 5 of group B3 (card RC14): a BCM2712 with
//! four Cortex-A76 cores (the `cortex-a76` model, RK4) and its GIC-400,
//! above 64 GiB of address space (the map of RD4: `/soc` is bus 0 at
//! 0x10_0000_0000), with its RAM from 0 without a hole. It has the debug
//! PL011 as its console, the system timer, the mailbox with the RTC tags,
//! the power manager, the RNG200, the SDHCI of the SD card in its brcmstb
//! form (its second register range, `cfg`, a register file), the radio's
//! SDHCI with no card, and the register files of tier T2 that the probes of
//! its drivers read: the two `brcmstb-gpio` blocks, the two pin
//! controllers, the level-2 interrupt controllers, the DVP clock, the reset
//! controllers and the AVS monitor. Its secondary CPUs start through PSCI on
//! `SMC`, which `virt/psci.rs` serves, and each CPU's MPIDR names it at
//! affinity level 1 (`reg` of its CPU nodes: 0x000, 0x100, 0x200, 0x300).
//! Its PCIe host is the BCM2712's (`pcie.rs`, card RC15) with RP1 behind
//! it, a PCI function whose BAR 1 the tree puts at PCI 0 and the CPU's
//! 0x1f_0000_0000, and whose MSI-X messages reach the GIC through the
//! host's inbound window to the MIP (`mip.rs`); RP1 has its system
//! information, its MSI-X configuration and the register files of tier T2
//! of its clocks and GPIO banks (`vmlab_hv_devices::rp1`). In RP1's BAR 1
//! are its network, the Cadence GEM with its PHY on the machine's one NIC,
//! its two DWC3 hosts, the xHCI core behind a DWC3 front end (RG4) with
//! the USB keyboard and tablet on the first, and its PL011 `uart0`, the
//! agent's port on com2 (card RC16); their DMA reaches RAM at PCI
//! 0x10_0000_0000, where the tree's `dma-ranges` put it. The Pi 500 and the
//! CM5 (card RC17) are the Pi 5's machine with their own table: the RAM
//! sizes, the revision code, the tree that the firmware stage loads, the
//! debug PL011's line on the Pi 500's D0 stepping of the BCM2712 (SPI 120),
//! and the CM5's PHY at MDIO address 0. With a display, the framebuffer of
//! the mailbox (RD7) is in the stage's 64 MiB below the first gigabyte, as
//! on the other groups (RC17). The SoC's own DWC2, which the tree leaves
//! disabled and `dtoverlay=dwc2` turns on, is the DWC2 of the Pi 3B (RC12)
//! with nothing on its root port (card #1527).
//!
//! Sources read: RS3 (the device tree `bcm2711-rpi-4-b.dtb`: the map, its
//! `ranges` and the GIC interrupt numbers), RS1 *from memory* (the low
//! peripheral mode of the BCM2711), RS6 (QEMU's `raspi4b`: where it
//! loads a kernel and a tree, and its EL1 boot with `has_el2=off`), the
//! Linux arm64 boot protocol for the entry state and the spin table; for the
//! Pi 3B, RS3 (the tree `bcm2710-rpi-3-b.dtb`: the map, the `ranges` and
//! `dma-ranges` of `/soc`, the interrupt specifiers of each device, the
//! spin table at 0xd8, the DMA channel mask and the names of the
//! expander's pins) and RS6 (QEMU's `raspi3b`: its controllers over qtest);
//! for the Pi 5, RS3 (the tree `bcm2712-rpi-5-b.dtb` of Raspberry Pi OS
//! 2026-10-06: the map, the `ranges` of `/soc`, the interrupt specifiers,
//! the `reg` of the CPUs and `/psci`) and RS7 (Linux's `sdhci-brcmstb.c`,
//! `rtc-rpi.c` and `bcm2835-pm.c`, read for which registers their probes
//! touch, Q2).

use std::collections::BTreeSet;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::bcm2835::{
    aux::{self, Aux},
    dma::{self, Dma},
    framebuffer::{self, Framebuffer},
    mailbox::{self, Mailbox},
    mphi::{self, Mphi},
    pm::{self, Action, PowerManager},
    property::{self, BoardInfo, Property},
    regfile::{self, Kind, RegisterFile},
    rng::{self, Rng},
    rng200::{self, Rng200},
    systimer::{self, SystemTimer},
};
use vmlab_hv_devices::bcm2836::armctrl::{self, ArmController};
use vmlab_hv_devices::bcm2836::local::{self, CoreLines, LocalController, Timer};
use vmlab_hv_devices::gic::{self, Gic};
use vmlab_hv_devices::nic::genet::{self, Genet};
use vmlab_hv_devices::pl011::{self, Pl011};
use vmlab_hv_devices::rp1::Rp1;
use vmlab_hv_devices::sd::card::SdCard;
use vmlab_hv_devices::sd::sdhci::{self, DmaWindow, Sdhci};
use vmlab_hv_devices::sd::sdhost::{self, Sdhost};
use vmlab_hv_devices::serial::{HostSocket, SerialOut};
use vmlab_hv_devices::usb::dwc2::{self, Dwc2};
use vmlab_hv_devices::usb::net::{Connection, lan78xx::Lan78xx, smsc95xx::Smsc95xx};
use vmlab_hv_devices::usb::{
    Hub, Keyboard, LAN7515_HUB, LAN9514_HUB, PciIdentity, Tablet, UsbDevice, XhciController,
};
use vmlab_hv_devices::{BusDevice, IrqLine, Resettable};
use vmlab_hv_firmware::raspi as stage;
use vmlab_hv_proto::machine::{
    Accel, Arch, Boot, DiskBus, DisplayDevice, Machine, MachineDescription, NicAttachment,
    NicModel, PciAddress, RaspiBoard,
};
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::sysreg::CpuModel;
use vmlab_hv_tcg_aarch64::timer::Clock;

use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::layout::MemLayout;
use crate::memory::GuestRam;
use crate::pci::PciRoot;
use crate::snapshot::{DeviceNode, DiskNode, SnapshotRegistry};
use crate::vcpu::VcpuHost;
use crate::vcpu::emulated::{EmulatedVcpu, TimerLines};
use crate::vcpu::guest_bus::GuestBus;
use crate::virt::{Images, LateLine, MachineClock, Secondary, Tee, Virt};
use crate::vm::{Vm, VmShared};

/// The addresses and the interrupts of the Pi 4B, as the ARM sees them in
/// the low peripheral mode of the BCM2711 (the `ranges` of `/soc`: bus
/// 0x7e00_0000 is 0xfe00_0000, bus 0x7c00_0000 is 0xfc00_0000, bus
/// 0x4000_0000 is 0xff80_0000).
pub mod map {
    /// The peripherals, up to the end of the first 4 GiB. RAM stops below.
    pub const PERIPHERAL_BASE: u64 = 0xfc00_0000;
    pub const PERIPHERAL_END: u64 = 0x1_0000_0000;
    /// RAM above the peripherals, on the boards with more than 3.9 GiB.
    pub const HIGH_RAM_BASE: u64 = 0x1_0000_0000;
    pub const SYSTEM_TIMER: u64 = 0xfe00_3000;
    pub const DMA: u64 = 0xfe00_7000;
    /// The AXI bridges of the power manager, its `asb` range (card RC9).
    pub const ASB: u64 = 0xfe00_a000;
    /// Its second block on the BCM2711, the `rpivid_asb` range.
    pub const RPIVID_ASB: u64 = 0xfec1_1000;
    pub const MAILBOX: u64 = 0xfe00_b880;
    pub const PM: u64 = 0xfe10_0000;
    pub const CPRMAN: u64 = 0xfe10_1000;
    pub const RNG: u64 = 0xfe10_4000;
    pub const GPIO: u64 = 0xfe20_0000;
    pub const UART0: u64 = 0xfe20_1000;
    pub const AUX: u64 = 0xfe21_5000;
    pub const MMCNR: u64 = 0xfe30_0000;
    /// The EMMC2, the SDHCI of the SD card slot (RD2, card RC2).
    pub const EMMC2: u64 = 0xfe34_0000;
    /// GENET v5, the wired NIC (RD2, card RC6).
    pub const GENET: u64 = 0xfd58_0000;
    pub const AVS: u64 = 0xfd5d_2000;
    /// The PCIe host's registers, and the CPU's side of its outbound
    /// window (the `ranges` of `pcie@7d500000`: 1 GiB at PCI 0xc000_0000).
    pub const PCIE: u64 = 0xfd50_0000;
    pub const PCIE_WINDOW: u64 = 0x6_0000_0000;
    pub const PCIE_WINDOW_SIZE: u64 = 1 << 30;
    pub const ARM_LOCAL: u64 = 0xff80_0000;
    pub const GICD: u64 = 0xff84_1000;
    pub const GICC: u64 = 0xff84_2000;
    /// The interrupts as SPIs of the GIC (the device tree's numbers).
    pub const SYSTEM_TIMER_SPI: u32 = 64;
    pub const MAILBOX_SPI: u32 = 33;
    pub const AUX_SPI: u32 = 93;
    pub const UART0_SPI: u32 = 121;
    /// The interrupts of the DMA channels 0 to 10: 80 to 87 for channels 0
    /// to 7, then two channels on each of 87 and 88 (the tree's
    /// `interrupts` of `dma-controller@7e007000`).
    pub const DMA_SPIS: [u32; 11] = [80, 81, 82, 83, 84, 85, 86, 87, 87, 88, 88];
    /// The alias of RAM in the bus addresses that the firmware answers with:
    /// the uncached alias of the ARM's view (`dma-ranges` of `/soc`).
    pub const BUS_RAM_ALIAS: u32 = 0xc000_0000;
    /// The line of the EMMC2 and of the radio's SDHCI: the tree gives both
    /// the same.
    pub const EMMC2_SPI: u32 = 126;
    /// GENET's two level-2 interrupt controllers, `INTRL2_0` and `INTRL2_1`.
    pub const GENET_SPI: [u32; 2] = [157, 158];
    /// INTA of the functions behind the PCIe host (its `interrupt-map`),
    /// and the line of its MSI controller.
    pub const PCIE_INTA_SPI: u32 = 143;
    pub const PCIE_MSI_SPI: u32 = 148;
    /// The xHCI of the SoC, the USB host of the CM4 with `otg_mode=1`
    /// (`xhci@7e9c0000` under `/scb` of `bcm2711-rpi-cm4.dtb`: bus
    /// 0x7e9c_0000 through the `ranges` of `/scb`, 1 MiB, SPI 176; card
    /// RC7, RG4).
    pub const SOC_XHCI: u64 = 0xfe9c_0000;
    pub const SOC_XHCI_SIZE: u64 = 0x10_0000;
    pub const SOC_XHCI_SPI: u32 = 176;
    /// The SoC's DWC2 (`usb@7e980000`, `brcm,bcm2835-usb`, SPI 73 of the
    /// trees of the Pi 4B, the 400 and the CM4; card #1562). The trees leave
    /// it disabled and `dtoverlay=dwc2` turns it on (Ubuntu's `[all]`, and
    /// `dr_mode=host` under its `[cm4]`). It is the DWC2 model of the Pi 3B
    /// (RC12), with no MPHI: the BCM2711's node has one register range. Its
    /// DMA goes through the `dma-ranges` of `/soc`, the alias of
    /// [`BUS_RAM_ALIAS`] that [`BUS_RAM_MASK`] takes off.
    pub const DWC2: u64 = 0xfe98_0000;
    pub const DWC2_SPI: u32 = 73;
    /// The `dma-ranges` of `emmc2bus` in the tree of the Pi 4B: the EMMC2
    /// sees the first GiB of RAM at bus address 0xc000_0000.
    pub const EMMC2_DMA_BUS: u64 = 0xc000_0000;
    pub const EMMC2_DMA_SIZE: u64 = 1 << 30;
    /// The GIC-400 of the BCM2711 has 192 SPIs: `GICD_TYPER` of QEMU's
    /// `raspi4b` says 224 interrupt IDs (a finding of the boot lockstep).
    pub const SPIS: usize = 192;
    pub const TIMER_PHYSICAL_INTID: usize = 30;
    pub const TIMER_VIRTUAL_INTID: usize = 27;
    /// Where a direct boot loads the kernel and the device tree.
    pub const KERNEL: u64 = 0x20_0000;
    pub const DTB: u64 = 0x0800_0000;
    /// Where a direct boot loads an initial RAM disk, and its largest size.
    pub const INITRD: u64 = 0x0a00_0000;
    pub const INITRD_MAX: u64 = 256 << 20;
    /// The stub of the secondary CPUs, and the release address of CPU 0
    /// of the spin table: CPU n waits on the word at `RELEASE + 8 * n`.
    pub const STUB: u64 = 0;
    pub const RELEASE: u64 = 0xd8;
    /// The VideoCore sees the RAM of the ARM through an alias: the bits of
    /// a bus address that name RAM.
    pub const BUS_RAM_MASK: u32 = 0x3fff_ffff;
}

/// Each block of the map that a device of this machine decodes: base and
/// size. The rest of the peripheral range is tier T3.
pub const DEVICES: &[(u64, u64)] = &[
    (map::SYSTEM_TIMER, systimer::SIZE),
    (map::DMA, dma::SIZE),
    (map::ASB, 0x100),
    (map::RPIVID_ASB, 0x100),
    (map::MAILBOX, mailbox::SIZE),
    (map::PM, pm::SIZE),
    (map::CPRMAN, 0x2000),
    (map::RNG, rng200::SIZE),
    (map::GPIO, 0x100),
    (map::UART0, pl011::SIZE),
    (map::AUX, aux::SIZE),
    (map::MMCNR, sdhci::SIZE),
    (map::EMMC2, sdhci::SIZE),
    (map::GENET, genet::SIZE),
    (map::DWC2, dwc2::SIZE),
    (map::AVS, 0xf00),
    (map::PCIE, pcie::SIZE),
    (map::PCIE_WINDOW, map::PCIE_WINDOW_SIZE),
    (map::ARM_LOCAL, 0x100),
    (map::GICD, gic::DISTRIBUTOR_SIZE),
    (map::GICC, gic::CPU_INTERFACE_SIZE),
];

/// The addresses and the interrupts of the Pi 3B (group B1, RD3), as the
/// ARM sees them: bus 0x7e00_0000 is 0x3f00_0000 (the `ranges` of `/soc`),
/// and the ARM-local block is at 0x4000_0000. An interrupt of a peripheral
/// is an input of the legacy controller: a GPU interrupt, 0 to 31 in bank 1
/// of the tree and 32 to 63 in bank 2, or an ARM interrupt of bank 0.
pub mod b1 {
    pub const PERIPHERAL_BASE: u64 = 0x3f00_0000;
    /// The peripherals, then the ARM-local block.
    pub const PERIPHERAL_END: u64 = 0x4004_0000;
    pub const SYSTEM_TIMER: u64 = 0x3f00_3000;
    /// The MPHI, the second register range of the USB node (RC12).
    pub const MPHI: u64 = 0x3f00_6000;
    pub const DMA: u64 = 0x3f00_7000;
    pub const ASB: u64 = 0x3f00_a000;
    pub const ARMCTRL: u64 = 0x3f00_b200;
    pub const MAILBOX: u64 = 0x3f00_b880;
    pub const PM: u64 = 0x3f10_0000;
    pub const CPRMAN: u64 = 0x3f10_1000;
    /// The RNG and the temperature sensor of the BCM2837 (RD3, card RC13).
    pub const RNG: u64 = 0x3f10_4000;
    pub const THERMAL: u64 = 0x3f21_2000;
    pub const GPIO: u64 = 0x3f20_0000;
    pub const UART0: u64 = 0x3f20_1000;
    pub const AUX: u64 = 0x3f21_5000;
    /// SDHOST, the controller of the SD card (RD3, card RC11), and the bus
    /// address of its data port, which the DMA engine moves blocks through.
    pub const SDHOST: u64 = 0x3f20_2000;
    pub const SDHOST_DATA_BUS: u32 = 0x7e20_2040;
    /// The Arasan SDHCI of the radio, with no card (RD3, RU4).
    pub const MMCNR: u64 = 0x3f30_0000;
    /// The DWC2 USB host with the board's hub on its root port (RC12).
    pub const DWC2: u64 = 0x3f98_0000;
    pub const LOCAL: u64 = 0x4000_0000;
    /// The DWC2's interrupt ("usb", `<1 9>` of the tree) and the MPHI's
    /// ("soft", `<2 0>`): GPU interrupts 9 and 32.
    pub const DWC2_GPU: u32 = 9;
    pub const MPHI_GPU: u32 = 32;
    /// The system timer's four compares: GPU interrupts 0 to 3.
    pub const SYSTEM_TIMER_GPU: u32 = 0;
    /// The DMA channels 0 to 10: GPU interrupts 16 to 26; 11 to 14 share
    /// GPU interrupt 27 (`dma11` to `dma14` of the tree).
    pub const DMA_GPU: u32 = 16;
    pub const DMA_SHARED_GPU: u32 = 27;
    /// SDHOST: GPU interrupt 56 (`<2 24>` of the tree).
    pub const SDHOST_GPU: u32 = 56;
    pub const AUX_GPU: u32 = 29;
    pub const UART0_GPU: u32 = 57;
    pub const MMCNR_GPU: u32 = 62;
    /// The ARM mailbox: ARM interrupt 1 (`<0 1>` of the tree).
    pub const MAILBOX_ARM: u32 = 1;
}

/// Each block of the map of the Pi 3B that a device decodes.
pub const B1_DEVICES: &[(u64, u64)] = &[
    (b1::SYSTEM_TIMER, systimer::SIZE),
    (b1::DMA, dma::SIZE),
    (b1::ASB, 0x100),
    (b1::ARMCTRL, armctrl::SIZE),
    (b1::MAILBOX, mailbox::SIZE),
    (b1::PM, pm::SIZE),
    (b1::CPRMAN, 0x2000),
    (b1::RNG, rng::SIZE),
    (b1::THERMAL, 0x100),
    (b1::GPIO, 0x100),
    (b1::UART0, pl011::SIZE),
    (b1::AUX, aux::SIZE),
    (b1::SDHOST, sdhost::SIZE),
    (b1::MMCNR, sdhci::SIZE),
    (b1::MPHI, mphi::SIZE),
    (b1::DWC2, dwc2::SIZE),
    (b1::LOCAL, local::SIZE),
];

/// The addresses and the interrupts of the Pi 5 (group B3, RD4), as the
/// ARM sees them: `/soc` maps bus 0 to 0x10_0000_0000 (its `ranges`), and
/// `/axi` maps its bus 0x10_0000_0000 to the same place.
pub mod b3 {
    pub const PERIPHERAL_BASE: u64 = 0x10_0000_0000;
    /// The peripherals, the PCIe windows and RP1 behind them.
    pub const PERIPHERAL_END: u64 = 0x20_0000_0000;
    /// The three IOMMUs of the BCM2712 (`brcm,bcm2712-iommu`, under
    /// `/axi`) and their shared cache (`brcm,bcm2712-iommuc`).
    pub const IOMMU: [u64; 3] = [0x10_0000_5100, 0x10_0000_5200, 0x10_0000_5280];
    pub const IOMMUC: u64 = 0x10_0000_5b00;
    /// The reset of the PCIe and SATA PHYs (`brcm,bcm7216-pcie-sata-rescal`).
    pub const RESCAL: u64 = 0x10_0011_9500;
    /// The SDHCI of the SD card (`mmc@fff000`, `sdio1`): its standard
    /// registers, and its `cfg` range.
    pub const SDIO1: u64 = 0x10_00ff_f000;
    pub const SDIO1_CFG: u64 = 0x10_00ff_f400;
    pub const SDIO1_CFG_SIZE: u64 = 0x200;
    /// The SDHCI of the radio (`mmc@1100000` under `/axi`), with no card.
    pub const MMCNR: u64 = 0x10_0110_0000;
    /// `brcm,brcmstb-reset`.
    pub const RESET: u64 = 0x10_0150_4318;
    pub const SYSTEM_TIMER: u64 = 0x10_7c00_3000;
    pub const MAILBOX: u64 = 0x10_7c01_3880;
    /// The DVP clock and reset (`brcm,brcm2711-dvp`).
    pub const DVP: u64 = 0x10_7c70_0000;
    /// The debug PL011, the console (`serial10` of the tree).
    pub const UART10: u64 = 0x10_7d00_1000;
    /// The power manager and its watchdog (`brcm,bcm2712-pm`).
    pub const PM: u64 = 0x10_7d20_0000;
    pub const RNG: u64 = 0x10_7d20_8000;
    /// The level-2 interrupt controller of the CPU (`brcm,l2-intc`) and the
    /// three `brcm,bcm7271-l2-intc`.
    pub const L2_CPU: u64 = 0x10_7d50_3000;
    pub const L2_GIO: u64 = 0x10_7d50_8380;
    pub const L2_GIO_2: u64 = 0x10_7d50_8400;
    pub const L2_AON: u64 = 0x10_7d51_7000;
    /// The pin controllers, and the two `brcmstb-gpio` banks.
    pub const PINCTRL: u64 = 0x10_7d50_4100;
    pub const GPIO: u64 = 0x10_7d50_8500;
    pub const PINCTRL_AON: u64 = 0x10_7d51_0700;
    pub const GPIO_AON: u64 = 0x10_7d51_7c00;
    /// The AVS monitor with the thermal sensor.
    pub const AVS: u64 = 0x10_7d54_2000;
    pub const GICD: u64 = 0x10_7fff_9000;
    pub const GICC: u64 = 0x10_7fff_a000;
    /// The PCIe host of RP1 (`pcie@1000120000`, `pcie2`), and the two
    /// MIPs (`msi-controller@1000130000` and `@1000131000`).
    pub const PCIE: u64 = 0x10_0012_0000;
    pub const MIP0: u64 = 0x10_0013_0000;
    pub const MIP1: u64 = 0x10_0013_1000;
    /// The `ranges` of the host: RP1's 32-bit window (CPU
    /// 0x1f_0000_0000, 4 GiB, at PCI 0) and the 64-bit one (CPU
    /// 0x1c_0000_0000, 12 GiB, at PCI 0x4_0000_0000).
    pub const PCIE_WINDOW: u64 = 0x1f_0000_0000;
    pub const PCIE_WINDOW_SIZE: u64 = 0x1_0000_0000;
    pub const PCIE_WINDOW64: u64 = 0x1c_0000_0000;
    pub const PCIE_WINDOW64_SIZE: u64 = 0x3_0000_0000;
    /// The `msi-ranges` and `brcm,msi-offset` of each MIP: MIP0's vectors
    /// 0 to 63 are SPIs 128 to 191, MIP1's 8 to 15 SPIs 255 to 262.
    pub const MIP0_SPI: u32 = 128;
    pub const MIP0_VECTORS: (usize, usize) = (0, 64);
    pub const MIP1_SPI: u32 = 247;
    pub const MIP1_VECTORS: (usize, usize) = (8, 8);
    /// The interrupts as SPIs of the GIC (the device tree's numbers).
    pub const SYSTEM_TIMER_SPI: u32 = 64;
    pub const MAILBOX_SPI: u32 = 33;
    pub const UART10_SPI: u32 = 121;
    /// The debug PL011's line on the D0 stepping of the BCM2712, the Pi
    /// 500's (`interrupts` of `serial@7d001000` in `bcm2712-rpi-500.dtb`).
    pub const UART10_SPI_D0: u32 = 120;
    pub const SDIO1_SPI: u32 = 273;
    pub const MMCNR_SPI: u32 = 274;
    /// The SoC's DWC2 (`usb@480000`, `brcm,bcm2835-usb`, SPI 73), the
    /// board's USB-C port. The tree leaves it disabled; `dtoverlay=dwc2`
    /// turns it on (Ubuntu's `[all]`, the `[cm5]` section of Raspberry Pi
    /// OS). It is the DWC2 model of the Pi 3B (RC12) with no device on its
    /// root port: the port of a board powered through it has none. Its
    /// parent's `dma-ranges` map bus addresses to the ARM's one to one, and
    /// `HCDMA` holds 32 bits, so its DMA reaches the first 4 GiB of RAM.
    pub const DWC2: u64 = 0x10_0048_0000;
    pub const DWC2_SPI: u32 = 73;
    pub const DWC2_BUS_MASK: u32 = u32::MAX;
    /// The GIC-400 of the BCM2712: the highest SPI of the tree is 276 (the
    /// Bluetooth UART), so 288 SPIs, interrupt IDs up to 319.
    pub const SPIS: usize = 288;
}

/// Each block of the map of the Pi 5 that a device decodes.
pub const B3_DEVICES: &[(u64, u64)] = &[
    (b3::IOMMU[0], 0x80),
    (b3::IOMMU[1], 0x80),
    (b3::IOMMU[2], 0x80),
    (b3::IOMMUC, 0x80),
    (b3::RESCAL, 0x10),
    (b3::DWC2, dwc2::SIZE),
    (b3::SDIO1, sdhci::SIZE),
    (b3::SDIO1_CFG, b3::SDIO1_CFG_SIZE),
    (b3::MMCNR, sdhci::SIZE),
    (b3::RESET, 0x30),
    (b3::SYSTEM_TIMER, systimer::SIZE),
    (b3::MAILBOX, mailbox::SIZE),
    (b3::DVP, 0x10),
    (b3::UART10, pl011::SIZE),
    (b3::PM, pm::SIZE),
    (b3::RNG, rng200::SIZE),
    (b3::L2_CPU, 0x30),
    (b3::L2_GIO, 0x10),
    (b3::L2_GIO_2, 0x10),
    (b3::L2_AON, 0x10),
    (b3::PINCTRL, 0x30),
    (b3::GPIO, 0x40),
    (b3::PINCTRL_AON, 0x20),
    (b3::GPIO_AON, 0x40),
    (b3::AVS, 0xf00),
    (b3::GICD, gic::DISTRIBUTOR_SIZE),
    (b3::GICC, gic::CPU_INTERFACE_SIZE),
    (b3::PCIE, pcie::SIZE),
    (b3::MIP0, mip::SIZE),
    (b3::MIP1, mip::SIZE),
    (b3::PCIE_WINDOW, b3::PCIE_WINDOW_SIZE),
    (b3::PCIE_WINDOW64, b3::PCIE_WINDOW64_SIZE),
];

/// Whether a device of the Pi 4B decodes `address`.
pub fn models(address: u64) -> bool {
    models_on(RaspiBoard::Pi4b, address)
}

/// Whether a device of `board` decodes `address`: the boot lockstep ends
/// where the leader reads a device that this machine lacks (RO2).
pub fn models_on(board: RaspiBoard, address: u64) -> bool {
    let within = |devices: &[(u64, u64)]| {
        devices
            .iter()
            .any(|(base, size)| (*base..base + size).contains(&address))
    };
    match board {
        RaspiBoard::Pi4b | RaspiBoard::Pi400 => within(DEVICES),
        RaspiBoard::Cm4 => within(DEVICES) || within(&[(map::SOC_XHCI, map::SOC_XHCI_SIZE)]),
        RaspiBoard::Pi5 | RaspiBoard::Pi500 | RaspiBoard::Cm5 => within(B3_DEVICES),
        _ => within(B1_DEVICES),
    }
}

/// The NIC model of a board (RD2, RD3, Q4): the GENET of group B2, the
/// LAN7800 of the 3B+, and the LAN9514's network function of the other
/// boards of B1, a USB adapter on the boards without a wired network, and
/// RP1's Cadence GEM on the boards of B3 (RC16, RC17).
pub fn nic_model(board: RaspiBoard) -> Option<NicModel> {
    match board {
        RaspiBoard::Pi4b | RaspiBoard::Pi400 | RaspiBoard::Cm4 => Some(NicModel::Genet),
        RaspiBoard::Pi3bplus => Some(NicModel::Lan7800),
        RaspiBoard::Pi3b
        | RaspiBoard::Pi3aplus
        | RaspiBoard::Cm3
        | RaspiBoard::Cm3plus
        | RaspiBoard::Zero2w => Some(NicModel::Lan9514),
        RaspiBoard::Pi5 | RaspiBoard::Pi500 | RaspiBoard::Cm5 => Some(NicModel::CadenceGem),
    }
}

/// Whether a board is of group B2, the BCM2711: the Pi 4B, the Pi 400 and
/// the CM4 share its map, its devices and its CPU (RD2, card RC7).
pub fn is_b2(board: RaspiBoard) -> bool {
    matches!(
        board,
        RaspiBoard::Pi4b | RaspiBoard::Pi400 | RaspiBoard::Cm4
    )
}

/// Whether a board is of group B3, the BCM2712: the Pi 5 (RD4, card RC14),
/// the Pi 500 and the CM5 share its map, its devices and its CPU (RC17).
pub fn is_b3(board: RaspiBoard) -> bool {
    matches!(board, RaspiBoard::Pi5 | RaspiBoard::Pi500 | RaspiBoard::Cm5)
}

/// The board of a description of a Raspberry Pi machine.
fn board_of(desc: &MachineDescription) -> Option<RaspiBoard> {
    match desc.machine {
        Machine::Raspi(board) => Some(board),
        _ => None,
    }
}

/// The name of a board in a message.
fn board_name(board: RaspiBoard) -> &'static str {
    match board {
        RaspiBoard::Pi4b => "Pi 4B",
        RaspiBoard::Pi400 => "Pi 400",
        RaspiBoard::Cm4 => "CM4",
        RaspiBoard::Pi3b => "Pi 3B",
        RaspiBoard::Pi3bplus => "Pi 3B+",
        RaspiBoard::Pi3aplus => "Pi 3A+",
        RaspiBoard::Cm3 => "CM3",
        RaspiBoard::Cm3plus => "CM3+",
        RaspiBoard::Zero2w => "Zero 2 W",
        RaspiBoard::Pi5 => "Pi 5",
        RaspiBoard::Pi500 => "Pi 500",
        RaspiBoard::Cm5 => "CM5",
    }
}

/// The range of addresses whose devices are the board's: an access there
/// that no device decodes is tier T3.
fn peripheral_range(board: RaspiBoard) -> (u64, u64) {
    if is_b2(board) {
        (map::PERIPHERAL_BASE, map::PERIPHERAL_END)
    } else if is_b3(board) {
        (b3::PERIPHERAL_BASE, b3::PERIPHERAL_END)
    } else {
        (b1::PERIPHERAL_BASE, b1::PERIPHERAL_END)
    }
}

/// What `CNTFRQ_EL0` reads on groups B2 and B3: the 54 MHz crystal (RK5,
/// and `clk-osc` of the Pi 5's tree). QEMU's `raspi4b` reads 62.5 MHz; the
/// board 54 MHz.
pub const COUNTER_FREQUENCY: u64 = 54_000_000;

/// What `CNTFRQ_EL0` reads on group B1: the 19.2 MHz crystal (RK5), which
/// the tree of the Pi 3B names as `clk-osc`.
pub const B1_COUNTER_FREQUENCY: u64 = 19_200_000;

/// The counter frequency of a board.
pub fn counter_frequency(board: RaspiBoard) -> u64 {
    if is_b2(board) || is_b3(board) {
        COUNTER_FREQUENCY
    } else {
        B1_COUNTER_FREQUENCY
    }
}

/// The RAM sizes that a Pi 4B is made with (Q6): its revision code holds
/// the size.
pub const PI4B_RAM_MIB: [u64; 4] = [1024, 2048, 4096, 8192];

/// The Pi 400 is made with 4 GiB (its revision code `c03130`).
pub const PI400_RAM_MIB: [u64; 1] = [4096];

/// The CM4 is made with 1, 2, 4 or 8 GiB (`a03140` to `d03140`).
pub const CM4_RAM_MIB: [u64; 4] = [1024, 2048, 4096, 8192];

/// The Pi 3B is made with 1 GiB (RD3), and so are the 3B+, the CM3 and
/// the CM3+.
pub const PI3B_RAM_MIB: [u64; 1] = [1024];

/// The 3A+ and the Zero 2 W are made with 512 MiB (RD3).
pub const PI3APLUS_RAM_MIB: [u64; 1] = [512];

/// The Pi 5 is made with 2, 4, 8 or 16 GiB (RD4), and so is the CM5.
pub const PI5_RAM_MIB: [u64; 4] = [2048, 4096, 8192, 16384];

/// The Pi 500 is made with 8 GiB (its revision code `d04190`, RC17).
pub const PI500_RAM_MIB: [u64; 1] = [8192];

/// The RAM sizes that a board is made with (Q6).
pub fn ram_sizes(board: RaspiBoard) -> &'static [u64] {
    match board {
        RaspiBoard::Pi4b => &PI4B_RAM_MIB,
        RaspiBoard::Pi400 => &PI400_RAM_MIB,
        RaspiBoard::Cm4 => &CM4_RAM_MIB,
        RaspiBoard::Pi3b | RaspiBoard::Pi3bplus | RaspiBoard::Cm3 | RaspiBoard::Cm3plus => {
            &PI3B_RAM_MIB
        }
        RaspiBoard::Pi3aplus | RaspiBoard::Zero2w => &PI3APLUS_RAM_MIB,
        RaspiBoard::Pi5 | RaspiBoard::Cm5 => &PI5_RAM_MIB,
        RaspiBoard::Pi500 => &PI500_RAM_MIB,
    }
}

/// The memory that the VideoCore keeps at the top of the first gigabyte
/// (`gpu_mem`), out of `/memory`, on a direct boot (RF8). The firmware
/// stage takes it from `config.txt`.
const GPU_MEM: u32 = 64 << 20;

/// The secondary CPUs' loop: wait, read the release address in X1, go
/// when it is not zero, with X0 and X1 cleared (the Linux arm64 boot
/// protocol of the spin table).
const STUB_CODE: [u32; 6] = [
    0xd503_205f, // wfe
    0xf940_0022, // ldr x2, [x1]
    0xb4ff_ffc2, // cbz x2, the wfe
    0xaa1f_03e0, // mov x0, xzr
    0xaa1f_03e1, // mov x1, xzr
    0xd61f_0040, // br x2
];

const MAX_DTB: u64 = 2 << 20;

/// The CPU of a board (RK1, RK2, RK4): the Cortex-A72 of group B2, the
/// Cortex-A53 of the Pi 3B, the Cortex-A76 of the Pi 5.
pub fn cpu_model(board: RaspiBoard) -> &'static CpuModel {
    if is_b2(board) {
        &vmlab_hv_tcg_aarch64::sysreg::CORTEX_A72
    } else if is_b3(board) {
        &vmlab_hv_tcg_aarch64::sysreg::CORTEX_A76
    } else {
        &vmlab_hv_tcg_aarch64::sysreg::CORTEX_A53
    }
}

/// Whether a board's secondary CPUs wait in the spin table of the machine's
/// stub (RK6): B1 and B2. The Pi 5's start through PSCI.
fn spin_table(board: RaspiBoard) -> bool {
    !is_b3(board)
}

/// The peripherals of a board that are not a part of `virt`, and what the
/// machine does with them each millisecond and at a reset.
pub struct Peripherals {
    board: RaspiBoard,
    systimer: Arc<Mutex<SystemTimer>>,
    mailbox: Arc<Mutex<Mailbox>>,
    /// The DMA engine of B1 and B2. The Pi 5's DMA engines are tier T3.
    dma: Option<Arc<Mutex<Dma>>>,
    pm: Arc<Mutex<PowerManager>>,
    /// The aux block with the mini UART of B1 and B2. The Pi 5 has none.
    aux: Option<Arc<Mutex<Aux>>>,
    /// The RNG200 of the Pi 4B and the Pi 5.
    rng: Option<Arc<Mutex<Rng200>>>,
    /// The RNG of the BCM2837, on group B1 (RC13).
    b1_rng: Option<Arc<Mutex<Rng>>>,
    /// The EMMC2 of the Pi 4B, and the SDHCI of the Pi 5's SD card.
    emmc2: Option<Arc<Mutex<Sdhci>>>,
    /// SDHOST of the Pi 3B.
    sdhost: Option<Arc<Mutex<Sdhost>>>,
    mmcnr: Arc<Mutex<Sdhci>>,
    /// The NIC of the Pi 4B, connected to the switch when the machine has a
    /// NIC. The Pi 3B's network function is behind the DWC2's hub (RC12).
    genet: Option<Arc<Mutex<Genet>>>,
    pcie: Option<Arc<Mutex<pcie::BrcmPcie>>>,
    /// The Pi 5's MIPs and RP1 behind its host (RC15).
    mips: Vec<Arc<Mutex<mip::Mip>>>,
    rp1: Option<Arc<Mutex<Rp1>>>,
    /// The SoC's xHCI of the CM4 behind its MMIO front end (RG4). The
    /// VL805 of the Pi 4B and the Pi 400 is a function of the PCI root.
    soc_xhci: Option<Arc<Mutex<XhciController>>>,
    /// The peripherals of the Pi 5 in RP1's BAR 1 (RC16): the GEM, the two
    /// DWC3 hosts and `uart0`, which a reset of the machine resets.
    rp1_parts: Vec<Arc<Mutex<dyn Resettable>>>,
    /// The xHCI of RP1's second DWC3 host, which the poll serves; the
    /// first, with the keyboard and the tablet, is the machine's xHCI.
    rp1_xhci: Option<Arc<Mutex<XhciController>>>,
    /// RP1's `uart0`, the Pi 5's agent port (RF6), fed from `agent`.
    agent_uart: Option<Arc<Mutex<Pl011>>>,
    files: Vec<Arc<Mutex<RegisterFile>>>,
    /// The DWC2 of the Pi 3B with its hub, and the MPHI beside it (RC12);
    /// the DWC2 of group B3 with its root port empty (card #1527); the
    /// DWC2 of group B2, with the CM4's hub (card #1562).
    dwc2: Option<Arc<Mutex<Dwc2>>>,
    mphi: Option<Arc<Mutex<Mphi>>>,
    /// The ARM-local controller of the Pi 3B, whose local timer the poll
    /// advances.
    local: Option<Arc<Mutex<LocalController>>>,
    /// The range of the board's peripherals.
    range: (u64, u64),
    /// The host end of the agent's port: the mini UART of B1 and B2, RP1's
    /// `uart0` on the Pi 5.
    agent: Option<HostSocket>,
    /// The pages of the peripheral range that are not modelled and were
    /// accessed: each is logged once.
    absent: Mutex<BTreeSet<u64>>,
    /// The firmware stage that a reset runs again (RF9), on a machine that
    /// boots through it.
    stage: Option<Stage>,
}
/// The inputs of the firmware stage: the SD card and the board.
#[derive(Clone)]
struct Stage {
    /// The image of the EMMC2's card: a reset reads what the guest wrote.
    card: crate::factory::SharedImage,
    board: stage::Board,
    vcpus: u64,
}

impl Stage {
    /// Run the stage: the RAM contents of the boot, and what the mailbox
    /// reports of it. It reads the card through the image the EMMC2 has.
    fn run(&self) -> Result<(Images, stage::Prepared), VmmError> {
        let mut disk = crate::factory::SharedDisk(self.card.clone());
        let mut board = self.board.clone();
        board.seed = seed();
        let prepared = stage::prepare(&mut disk, &board)
            .map_err(|e| invalid(format!("the firmware stage: {e}")))?;
        for line in &prepared.log.honoured {
            log::info!("raspi firmware stage: {line}");
        }
        for line in &prepared.log.ignored {
            log::info!("raspi firmware stage: ignored: {line}");
        }
        let spin = self.board.model.spin_table();
        let mut loads = if spin { boot_loads() } else { Vec::new() };
        loads.extend(prepared.loads.iter().cloned());
        let images = Images {
            loads,
            entry: prepared.entry,
            x0: prepared.dtb,
            secondary: spin.then(|| secondaries(self.vcpus)),
            entry_state: None,
        };
        Ok((images, prepared))
    }
}

/// `kaslr-seed` and `rng-seed` from the host's entropy. Without
/// `/dev/urandom` the seed comes from the clock: the guest boots, with a
/// guessable layout.
fn seed() -> [u8; 72] {
    use std::io::Read;
    let mut seed = [0u8; 72];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .is_err()
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        for (i, b) in seed.iter_mut().enumerate() {
            *b = (now >> (8 * (i % 16))) as u8 ^ i as u8;
        }
    }
    seed
}

/// The stub of the secondary CPUs and their release addresses, which
/// start at 0: the CPUs wait (RK6).
fn boot_loads() -> Vec<(u64, Vec<u8>)> {
    let stub: Vec<u8> = STUB_CODE
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .collect();
    vec![(map::STUB, stub), (map::RELEASE, vec![0; 32])]
}

fn secondaries(vcpus: u64) -> Secondary {
    Secondary {
        entry: map::STUB,
        release: (0..vcpus).map(|cpu| map::RELEASE + 8 * cpu).collect(),
    }
}

impl Peripherals {
    pub(crate) fn reset(&self) -> Result<(), String> {
        let device = |e: vmlab_hv_devices::DeviceError| e.to_string();
        self.systimer.lock().reset().map_err(device)?;
        self.mailbox.lock().reset().map_err(device)?;
        if let Some(dma) = &self.dma {
            dma.lock().reset().map_err(device)?;
        }
        self.pm.lock().reset().map_err(device)?;
        if let Some(aux) = &self.aux {
            aux.lock().reset().map_err(device)?;
        }
        if let Some(rng) = &self.rng {
            rng.lock().reset().map_err(device)?;
        }
        if let Some(rng) = &self.b1_rng {
            rng.lock().reset().map_err(device)?;
        }
        if let Some(emmc2) = &self.emmc2 {
            emmc2.lock().reset().map_err(device)?;
        }
        if let Some(sdhost) = &self.sdhost {
            sdhost.lock().reset().map_err(device)?;
        }
        self.mmcnr.lock().reset().map_err(device)?;
        if let Some(genet) = &self.genet {
            genet.lock().reset().map_err(device)?;
        }
        if let Some(pcie) = &self.pcie {
            pcie.lock().reset();
        }
        for mip in &self.mips {
            mip.lock().reset();
        }
        if let Some(rp1) = &self.rp1 {
            rp1.lock().reset().map_err(device)?;
        }
        if let Some(xhci) = &self.soc_xhci {
            xhci.lock().reset().map_err(device)?;
        }
        for part in &self.rp1_parts {
            part.lock().reset().map_err(device)?;
        }
        for file in &self.files {
            file.lock().reset().map_err(device)?;
        }
        if let Some(dwc2) = &self.dwc2 {
            dwc2.lock().reset().map_err(device)?;
        }
        if let Some(mphi) = &self.mphi {
            mphi.lock().reset().map_err(device)?;
        }
        Ok(())
    }

    /// Run the firmware stage again at a reset (RF9): `None` on a machine
    /// that boots directly (RF8), whose images do not change. The CM4's
    /// USB port goes to the host that the new tree turns on (card #1562).
    pub(crate) fn restage(&self, shared: &VmShared) -> Result<Option<Images>, String> {
        let Some(stage) = &self.stage else {
            return Ok(None);
        };
        let (images, prepared) = stage.run().map_err(|e| e.to_string())?;
        if self.board == RaspiBoard::Cm4 {
            let on_dwc2 = cm4_port_on_dwc2(self.board, &prepared.tree);
            let (xhci, dwc2) = cm4_port(&self.soc_xhci, &self.dwc2, on_dwc2);
            *shared.xhci.lock() = xhci;
            *shared.dwc2.lock() = dwc2;
        }
        self.mailbox.lock().property_mut().set_boot(
            prepared.cmdline,
            prepared.arm_memory,
            prepared.vc_memory,
        );
        Ok(Some(images))
    }

    /// Whether the machine takes snapshots: every board does, group B2
    /// since RC7, group B1 since RC13 and group B3 since RC17 (RG7).
    pub(crate) fn snapshots(&self) -> Result<(), String> {
        Ok(())
    }

    /// Whether the board has PSCI on `SMC`: the Pi 5 (RK6).
    pub(crate) fn psci(&self) -> bool {
        is_b3(self.board)
    }

    /// The affinity fields of the MPIDR of CPU `id`: its number at level 0
    /// on B1 and B2, as the `reg` of their CPU nodes; at level 1 on the Pi
    /// 5, with the MT bit of the Cortex-A76 (its tree's `reg` 0x000 to
    /// 0x300).
    pub(crate) fn affinity(&self, id: usize) -> u64 {
        if is_b3(self.board) {
            1 << 24 | (id as u64) << 8
        } else {
            id as u64
        }
    }

    /// The MPIDR of a PSCI call's target on the Pi 5 as `psci::decide`
    /// reads it, the CPU at level 0: a target that names no CPU of the
    /// board stays one that names none.
    pub(crate) fn psci_target(&self, affinity: u64) -> u64 {
        if !is_b3(self.board) {
            return affinity;
        }
        if affinity & 0xff_0000_00ff == 0 && (affinity >> 8) & 0xff < 16 {
            (affinity >> 8) & 0xff
        } else {
            u64::MAX
        }
    }

    /// Fire the timers, go on with the DMA channels that wait for a DREQ,
    /// drain and feed the mini UART, and say what the power manager, or the
    /// power-off pin of a Pi 400, asks for.
    pub(crate) fn poll(&self) -> Option<Action> {
        self.systimer.lock().tick();
        if let Some(dma) = &self.dma {
            dma.lock().poll();
        }
        if let Some(local) = &self.local {
            local.lock().tick();
        }
        if let Some(dwc2) = &self.dwc2 {
            dwc2.lock().advance();
        }
        if let Some(aux) = &self.aux {
            aux.lock().transmit();
        }
        if let Some((agent, aux)) = self.agent.as_ref().zip(self.aux.as_ref()) {
            let mut aux = aux.lock();
            let mut bytes = [0u8; 8];
            let room = aux.can_receive().min(bytes.len());
            let count = agent.read(&mut bytes[..room]);
            aux.receive(&bytes[..count]);
        }
        if let Some(uart) = &self.agent_uart {
            uart.lock().transmit();
        }
        if let Some((agent, uart)) = self.agent.as_ref().zip(self.agent_uart.as_ref()) {
            let mut uart = uart.lock();
            let mut bytes = [0u8; 16];
            let room = uart.can_receive().min(bytes.len());
            let count = agent.read(&mut bytes[..room]);
            uart.receive(&bytes[..count]);
        }
        if let Some(xhci) = &self.rp1_xhci {
            xhci.lock().poll();
        }
        if self.mailbox.lock().property_mut().take_power_off() {
            return Some(Action::PowerOff);
        }
        self.pm.lock().take_action()
    }

    /// An access that no device decodes: `true` when it is in the
    /// peripheral range, where it reads 0 (tier T3).
    pub(crate) fn absent(&self, address: u64, write: bool) -> bool {
        if !(self.range.0..self.range.1).contains(&address) {
            return false;
        }
        if self.absent.lock().insert(address & !0xfff) {
            log::info!(
                "raspi: the guest {} {address:#x}, which no device of this machine decodes",
                if write { "writes" } else { "reads" }
            );
        }
        true
    }

    /// The mailbox tags that the guest sent (RU5).
    pub fn mailbox_tags(&self) -> Vec<u32> {
        self.mailbox
            .lock()
            .property()
            .seen()
            .iter()
            .copied()
            .collect()
    }
}

/// One interrupt input that several devices drive: high while any is.
struct SharedLine {
    output: Arc<dyn IrqLine>,
    levels: Mutex<u32>,
}

/// The part of a [`SharedLine`] that one device drives.
struct SharedInput {
    line: Arc<SharedLine>,
    bit: u32,
}

impl IrqLine for SharedInput {
    fn set_level(&self, high: bool) {
        let mut levels = self.line.levels.lock();
        if high {
            *levels |= self.bit;
        } else {
            *levels &= !self.bit;
        }
        self.line.output.set_level(*levels != 0);
    }
}

/// `count` inputs onto `output`.
fn shared(output: Arc<dyn IrqLine>, count: u32) -> Vec<Arc<dyn IrqLine>> {
    let line = Arc::new(SharedLine {
        output,
        levels: Mutex::new(0),
    });
    (0..count)
        .map(|index| {
            Arc::new(SharedInput {
                line: line.clone(),
                bit: 1 << index,
            }) as Arc<dyn IrqLine>
        })
        .collect()
}

fn invalid(message: impl Into<String>) -> VmmError {
    VmmError::InvalidMachine(message.into())
}

/// Static checks of a description of a Raspberry Pi machine.
pub fn validate(desc: &MachineDescription) -> Result<(), VmmError> {
    let Some(board) = board_of(desc) else {
        return Err(invalid("not a raspi machine"));
    };
    let name = board_name(board);
    if desc.arch != Arch::Aarch64 {
        return Err(invalid("a raspi machine is aarch64"));
    }
    if desc.accel != Accel::Tcg {
        return Err(invalid(
            "a raspi machine runs on the emulator: accel must be tcg",
        ));
    }
    if desc.vcpus == 0 || desc.vcpus > 4 {
        return Err(invalid(format!("a {name} has 1 to 4 vCPUs")));
    }
    let sizes = ram_sizes(board);
    if !sizes.contains(&desc.memory_mib) {
        let sizes: Vec<String> = sizes.iter().map(u64::to_string).collect();
        return Err(invalid(format!(
            "memory_mib {} is no size of a {name}: {}",
            desc.memory_mib,
            sizes.join(", ")
        )));
    }
    // One disk, the SD card in the slot of the EMMC2 or of SDHOST (RD5).
    match desc.disks.as_slice() {
        [] => {}
        [disk] => {
            if disk.bus != DiskBus::Sd
                || disk.cdrom
                || disk.path.is_none()
                || disk.pci.is_some()
                || disk.port.is_some()
                || disk.channel.is_some()
                || disk.unit.is_some()
            {
                return Err(invalid(format!(
                    "disk `{}`: the disk of a {name} is its SD card, `bus = \"sd\"` with an \
                     image and no CD-ROM, PCI address, port, channel or unit",
                    disk.id
                )));
            }
        }
        _ => return Err(invalid(format!("a {name} has one disk, its SD card"))),
    }
    let unsupported = [
        (!desc.shares.is_empty(), "shares"),
        (desc.balloon.is_some(), "balloon"),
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
        (!desc.fw_cfg.is_empty(), "fw_cfg"),
        (!desc.serial_log_port.is_com1(), "serial_log_port"),
    ];
    if let Some((_, field)) = unsupported.iter().find(|(set, _)| *set) {
        return Err(invalid(format!(
            "`{field}` is not a part of the {name} machine yet"
        )));
    }
    // One NIC, on the stream attachment that e1000 and PCnet use: the
    // GENET of group B2 (RC6), RP1's Cadence GEM on group B3 (RC16), the
    // LAN7800 of the 3B+, and the LAN9514's network function of the other
    // boards of B1: the Pi 3B's own, and the USB adapter of the boards
    // without a wired network (RC12, Q4).
    let nic_name = match nic_model(board) {
        Some(NicModel::Genet) => "its GENET: `model = \"genet\"`",
        Some(NicModel::CadenceGem) => "RP1's Cadence GEM: `model = \"cadence_gem\"`",
        Some(NicModel::Lan7800) => "its LAN7800: `model = \"lan7800\"`",
        _ => "the LAN9514's network function: `model = \"lan9514\"`",
    };
    match desc.nics.as_slice() {
        [] => {}
        [nic] => {
            if Some(nic.model) != nic_model(board) {
                return Err(invalid(format!("the NIC of a {name} is {nic_name}")));
            }
            if nic.pci.is_some() || nic.rom.is_some() || nic.mtu.is_some_and(|mtu| mtu != 1500) {
                return Err(invalid(format!(
                    "the NIC of a {name} has no PCI address, no option ROM and an MTU of 1500"
                )));
            }
            if !matches!(nic.attachment, NicAttachment::Stream { .. }) {
                return Err(invalid(format!(
                    "the NIC of a {name} uses the stream attachment"
                )));
            }
            crate::builder::parse_nic_mac(&nic.mac)?;
        }
        _ => return Err(invalid(format!("a {name} has one NIC, {nic_name}"))),
    }
    // The display is the framebuffer of the firmware (RD7).
    if let Some(display) = &desc.display
        && (display.device != DisplayDevice::Bcm2835Fb
            || display.gpu.is_some()
            || display.render_node.is_some()
            || display.render_device.is_some()
            || display.rom.is_some()
            || display.vram_bytes != vmlab_hv_proto::machine::default_gpu_vram_bytes()
            || display.pci
                != (PciAddress {
                    bus: 0,
                    device: 0,
                    function: 0,
                }))
    {
        return Err(invalid(
            "the display of a raspi machine is `bcm2835-fb` at pci 00:00.0, with no ROM and \
             no GPU acceleration",
        ));
    }
    // com1 is the PL011, the console; com2 the agent's port: the mini UART,
    // or RP1's `uart0` on the Pi 5 (RC16).
    let mut seen = BTreeSet::new();
    for port in &desc.ports {
        let Some(com) = port.transport.com_port() else {
            return Err(invalid(
                "a raspi port is `com1` (the console's PL011) or `com2` (the agent's UART)",
            ));
        };
        if !seen.insert(com.io_base()) {
            return Err(invalid("a raspi machine has one com1 and one com2"));
        }
    }
    let (kernel, initrd, cmdline, dtb) = match &desc.boot {
        Boot::BoardFirmware {} => {
            // The SD card image: one disk, which the firmware stage reads.
            let [disk] = desc.disks.as_slice() else {
                return Err(invalid(
                    "a raspi machine that boots through its firmware stage has one disk, its SD \
                     card image",
                ));
            };
            // Its bus, its path and no CD-ROM are checked above.
            let path = disk.path.as_ref().expect("checked above");
            if !path.is_file() {
                return Err(invalid(format!(
                    "the SD card image {} does not exist",
                    path.display()
                )));
            }
            return Ok(());
        }
        Boot::Kernel {
            kernel,
            initrd,
            cmdline,
            dtb,
        } => (kernel, initrd, cmdline, dtb),
        Boot::Firmware { .. } | Boot::AppleKernelCollection { .. } => {
            return Err(invalid(
                "a raspi machine boots through its firmware stage (`board_firmware`) or a \
                 kernel with its device tree (RF8)",
            ));
        }
    };
    let Some(dtb) = dtb else {
        return Err(invalid(
            "a raspi kernel boot needs `dtb`: without one the machine boots through its \
             firmware stage (`board_firmware`)",
        ));
    };
    if !cmdline.is_empty() {
        return Err(invalid(
            "a raspi boot with a device tree loads the tree as it is: its command line is in \
             the tree, so `cmdline` is empty",
        ));
    }
    let initrd = initrd.as_ref().map(|path| (path, "initrd"));
    for (path, what) in [(kernel, "kernel"), (dtb, "dtb")].into_iter().chain(initrd) {
        if !path.is_file() {
            return Err(invalid(format!("{what} {} does not exist", path.display())));
        }
    }
    Ok(())
}

/// The RAM contents of a direct boot (RF8) and the entry of each CPU.
fn images(desc: &MachineDescription, board: RaspiBoard) -> Result<Images, VmmError> {
    let Boot::Kernel {
        kernel,
        dtb: Some(dtb),
        ..
    } = &desc.boot
    else {
        return Err(invalid(
            "a raspi machine boots a kernel with its device tree",
        ));
    };
    let raw =
        std::fs::read(kernel).map_err(|e| invalid(format!("kernel {}: {e}", kernel.display())))?;
    let name = kernel.display().to_string();
    let (kernel, offset, _) =
        stage::kernel_image(raw, &name).map_err(|e| invalid(e.to_string()))?;
    let dtb = std::fs::read(dtb).map_err(|e| invalid(format!("dtb {}: {e}", dtb.display())))?;
    if dtb.len() as u64 > MAX_DTB || dtb.get(..4) != Some(&[0xd0, 0x0d, 0xfe, 0xed]) {
        return Err(invalid(
            "the dtb is no flattened device tree of at most 2 MiB",
        ));
    }
    let kernel_at = map::KERNEL + offset;
    if kernel_at + kernel.len() as u64 > map::DTB {
        return Err(invalid("the kernel reaches the device tree at 0x0800_0000"));
    }
    let spin = spin_table(board);
    let mut loads = if spin { boot_loads() } else { Vec::new() };
    // An initial RAM disk loads at `map::INITRD`, and the tree's `/chosen`
    // gets where it is, as the firmware stage writes it (RF8, RC12).
    let dtb = match &desc.boot {
        Boot::Kernel {
            initrd: Some(path), ..
        } => {
            let initrd = std::fs::read(path)
                .map_err(|e| invalid(format!("initrd {}: {e}", path.display())))?;
            if initrd.len() as u64 > map::INITRD_MAX {
                return Err(invalid("the initrd is larger than 256 MiB"));
            }
            let mut tree = stage::tree::Tree::parse(&dtb).map_err(|e| invalid(e.to_string()))?;
            let chosen = tree.root.child_or_new("chosen");
            chosen.set("linux,initrd-start", map::INITRD.to_be_bytes().to_vec());
            chosen.set(
                "linux,initrd-end",
                (map::INITRD + initrd.len() as u64).to_be_bytes().to_vec(),
            );
            loads.push((map::INITRD, initrd));
            let dtb = tree.to_blob();
            if dtb.len() as u64 > MAX_DTB {
                return Err(invalid("the dtb with the initrd is larger than 2 MiB"));
            }
            dtb
        }
        _ => dtb,
    };
    loads.extend([(kernel_at, kernel), (map::DTB, dtb)]);
    Ok(Images {
        loads,
        entry: kernel_at,
        x0: map::DTB,
        secondary: spin.then(|| secondaries(desc.vcpus as u64)),
        entry_state: None,
    })
}

/// What a caller may replace in a machine: the boot lockstep runs it on
/// its leader's device reads and CPU (DESIGN.md RO2, O4 of 3d).
#[derive(Default)]
pub struct Options {
    pub host: Option<crate::virt::HostWrapper>,
    pub model: Option<&'static CpuModel>,
    /// The frequency of the counter, in place of the board's 54 MHz: the
    /// leader of the lockstep, QEMU's `raspi4b`, counts at 62.5 MHz.
    pub counter_frequency: Option<u64>,
}

/// Build the machine and its vCPU threads.
pub fn build(desc: &MachineDescription, paused: bool) -> Result<Vm, VmmError> {
    let parts = assemble(desc, Options::default())?;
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

/// The board as the mailbox tells it.
fn board_info(desc: &MachineDescription, board: RaspiBoard) -> BoardInfo {
    let below_1g = (desc.memory_mib << 20).min(1 << 30) as u32;
    let mut info = BoardInfo {
        // The date of the firmware that the measurements used (RM1).
        firmware_revision: 1_795_632_315,
        // A Pi 4B 1.5 made by Sony UK.
        revision: property::revision_code(desc.memory_mib, 3, 0x11, 5),
        serial: 0x1000_0000_7a6b_0001,
        // The OUI of Raspberry Pi Trading.
        mac: [0xdc, 0xa6, 0x32, 0x7a, 0x6b, 0x01],
        arm_memory: (0, below_1g - GPU_MEM),
        vc_memory: (below_1g - GPU_MEM, GPU_MEM),
        cmdline: String::new(),
        clocks: property::PI4B_CLOCKS,
        // `brcm,dma-channel-mask` of the board's tree.
        dma_channels: 0x7f5,
        expander_outputs: property::PI4B_EXPANDER,
        power_off_pin: None,
        rtc: false,
    };
    match board {
        // A Pi 400 1.0 made by Sony UK (type 0x13): 0xc03130. Its tree's
        // `gpio-poweroff` is pin 5 of the expander, GLOBAL_SHUTDOWN.
        RaspiBoard::Pi400 => {
            info.revision = property::revision_code(desc.memory_mib, 3, 0x13, 0);
            info.power_off_pin = Some(5);
        }
        // A CM4 1.0 made by Sony UK (type 0x14): 0xa03140 to 0xd03140.
        RaspiBoard::Cm4 => {
            info.revision = property::revision_code(desc.memory_mib, 3, 0x14, 0);
            info.expander_outputs = property::CM4_EXPANDER;
        }
        // A Pi 5 1.0 made by Sony UK (BCM2712, type 0x17): 0xb04170 to
        // 0xe04170. Its MAC is of the OUI of Raspberry Pi Trading that the
        // Pi 5 uses; its clocks those of RD1; it has no expander, and its
        // firmware has the real-time clock (RV5). `brcm,dma-channel-mask`
        // of its first DMA engine.
        // The Pi 500 (type 0x19, `d04190`) and the CM5 (type 0x18, `b04180`
        // to `e04180`), each a 1.0 made by Sony UK, are the Pi 5's (RC17).
        RaspiBoard::Pi5 | RaspiBoard::Pi500 | RaspiBoard::Cm5 => {
            let board_type = match board {
                RaspiBoard::Pi500 => 0x19,
                RaspiBoard::Cm5 => 0x18,
                _ => 0x17,
            };
            info.revision = property::revision_code(desc.memory_mib, 4, board_type, 0);
            info.mac = [0x2c, 0xcf, 0x67, 0x7a, 0x6b, 0x01];
            info.clocks = property::PI5_CLOCKS;
            info.dma_channels = 0x3f;
            info.expander_outputs = &[];
            info.rtc = true;
        }
        _ => {}
    }
    if !is_b2(board) && !is_b3(board) {
        // The revision codes of the boards of B1, each made by Sony UK, from
        // the documentation of revision codes (the processor field is 2,
        // the BCM2837, on every one, the RP3A0 of the Zero 2 W included): a
        // Pi 3B 1.2 (0xa02082), a 3B+ 1.3 (0xa020d3), a 3A+ 1.0 (0x9020e0),
        // a CM3 1.0 (0xa020a0), a CM3+ 1.0 (0xa02100), a Zero 2 W 1.0
        // (0x902120).
        let (board_type, revision) = match board {
            RaspiBoard::Pi3bplus => (0x0d, 3),
            RaspiBoard::Pi3aplus => (0x0e, 0),
            RaspiBoard::Cm3 => (0x0a, 0),
            RaspiBoard::Cm3plus => (0x10, 0),
            RaspiBoard::Zero2w => (0x12, 0),
            _ => (0x08, 2),
        };
        info.revision = property::revision_code(desc.memory_mib, 2, board_type, revision);
        // The network function takes its MAC from the OUI of the Raspberry
        // Pi Foundation, as on the boards of B1.
        info.mac = [0xb8, 0x27, 0xeb, 0x7a, 0x6b, 0x01];
        info.clocks = property::PI3B_CLOCKS;
        info.dma_channels = 0x7f35;
        info.expander_outputs = property::PI3B_EXPANDER;
    }
    // The board's MAC is its NIC's: what the mailbox reports and what the
    // firmware stage writes into `local-mac-address`, which the guest's
    // driver takes before its registers (RC16: the GEM's `macb` does).
    if let Some(mac) = desc
        .nics
        .first()
        .and_then(|nic| crate::builder::parse_nic_mac(&nic.mac).ok())
    {
        info.mac = mac;
    }
    info
}

/// The board as the firmware stage knows it.
fn stage_board(
    desc: &MachineDescription,
    board: RaspiBoard,
    info: &BoardInfo,
    ram: &[(u64, u64)],
) -> Result<stage::Board, VmmError> {
    let model = match board {
        RaspiBoard::Pi4b => stage::Model::Pi4b,
        RaspiBoard::Pi400 => stage::Model::Pi400,
        RaspiBoard::Cm4 => stage::Model::Cm4,
        RaspiBoard::Pi3b => stage::Model::Pi3b,
        RaspiBoard::Pi3bplus => stage::Model::Pi3bplus,
        RaspiBoard::Pi3aplus => stage::Model::Pi3aplus,
        RaspiBoard::Cm3 => stage::Model::Cm3,
        RaspiBoard::Cm3plus => stage::Model::Cm3plus,
        RaspiBoard::Zero2w => stage::Model::Zero2w,
        RaspiBoard::Pi5 => stage::Model::Pi5,
        RaspiBoard::Pi500 => stage::Model::Pi500,
        RaspiBoard::Cm5 => stage::Model::Cm5,
    };
    Ok(stage::Board {
        model,
        memory_mib: desc.memory_mib,
        vcpus: desc.vcpus,
        revision: info.revision,
        serial: info.serial,
        mac: info.mac,
        ram: ram.to_vec(),
        seed: [0; 72],
    })
}

/// The VL805 of the Pi 4B: the xHCI with the VL805's IDs, a USB keyboard
/// on its first port and the tablet on its second, as on `virt` (RD2, RD7:
/// the input of the board's desktop).
fn vl805(
    mem: vmlab_hv_devices::GuestMemory,
    msi: Arc<pcie::Msi>,
    inta: Arc<dyn IrqLine>,
) -> Result<Arc<Mutex<XhciController>>, VmmError> {
    let address = vmlab_hv_proto::machine::PciAddress {
        bus: 1,
        device: 0,
        function: 0,
    };
    let controller = crate::builder::input_xhci(address, mem, msi, Some(inta), true)?;
    controller.lock().present_as(VL805);
    Ok(controller)
}

/// The IDs of the VL805: VIA Labs' 3483, its subsystem the same.
pub const VL805: PciIdentity = PciIdentity {
    id: 0x3483_1106,
    revision: 1,
    subsystem: 0x3483_1106,
    endpoint: true,
};

/// The interrupt line of each DMA channel: two channels on one SPI share
/// one line, so that the engine raises it while either interrupts.
fn dma_lines(spi: impl Fn(u32) -> Arc<dyn IrqLine>) -> Vec<Arc<dyn IrqLine>> {
    let mut lines: Vec<(u32, Arc<dyn IrqLine>)> = Vec::new();
    for number in map::DMA_SPIS {
        let line = match lines.iter().find(|(known, _)| *known == number) {
            Some((_, line)) => line.clone(),
            None => spi(number),
        };
        lines.push((number, line));
    }
    lines.into_iter().map(|(_, line)| line).collect()
}

/// The interrupt lines of the peripherals that both groups have, by the
/// board's wiring.
struct Lines {
    system_timer: [Arc<dyn IrqLine>; 4],
    mailbox: Arc<dyn IrqLine>,
    /// The mini UART's, on B1 and B2.
    aux: Option<Arc<dyn IrqLine>>,
    uart0: Arc<dyn IrqLine>,
    /// The DMA engine's, on B1 and B2.
    dma: Option<Vec<Arc<dyn IrqLine>>>,
    mmcnr: Arc<dyn IrqLine>,
    /// The line of SDHOST, on the Pi 3B.
    sdhost: Option<Arc<dyn IrqLine>>,
}

/// What puts a device on the bus at a base, with a size.
type OnBus<'a> = dyn FnMut(u64, u64, Arc<Mutex<dyn BusDevice>>) -> Result<(), VmmError> + 'a;

/// The GIC of the Pi 4B, and the line of its EMMC2.
type GicParts = (Arc<Mutex<Gic>>, Arc<dyn IrqLine>);

/// The interrupt controller of a board, the lines of its peripherals, and
/// the timer lines and the IRQ and FIQ of each CPU.
struct Interrupts {
    controller: crate::virt::Controller,
    lines: Lines,
    /// The physical and the virtual timer line of each CPU.
    timers: Vec<TimerLines>,
    /// What the Pi 4B's own devices need: the line of the EMMC2 (shared
    /// with the radio's SDHCI) and the GIC's SPIs.
    gic: Option<GicParts>,
    local: Option<Arc<Mutex<LocalController>>>,
    /// The line of the DWC2, of the Pi 3B and of group B3, and the line of
    /// the MPHI beside it on the Pi 3B (B3 has no MPHI).
    usb: Option<UsbLines>,
}

/// The line of a DWC2, and the line of the MPHI beside it where the board
/// has one.
type UsbLines = (Arc<dyn IrqLine>, Option<Arc<dyn IrqLine>>);

/// The GIC-400 of the Pi 4B, and its wiring (RD2).
fn gic_interrupts(
    on_bus: &mut OnBus<'_>,
    late: &[[Arc<LateLine>; 2]],
) -> Result<Interrupts, VmmError> {
    let gic = Gic::new(
        "gic",
        late.iter()
            .map(|[irq, fiq]| gic::CpuLines {
                irq: irq.clone(),
                fiq: fiq.clone(),
            })
            .collect(),
        map::SPIS,
    );
    let spi = |spi: u32| Gic::spi_line(&gic, spi as usize);
    on_bus(
        map::GICD,
        gic::DISTRIBUTOR_SIZE,
        Arc::new(Mutex::new(gic::Distributor(gic.clone()))),
    )?;
    on_bus(
        map::GICC,
        gic::CPU_INTERFACE_SIZE,
        Arc::new(Mutex::new(gic::CpuInterface(gic.clone()))),
    )?;
    // The radio's SDHCI and the EMMC2 share one SPI.
    let sd = shared(spi(map::EMMC2_SPI), 2);
    let lines = Lines {
        system_timer: std::array::from_fn(|index| spi(map::SYSTEM_TIMER_SPI + index as u32)),
        mailbox: spi(map::MAILBOX_SPI),
        aux: Some(spi(map::AUX_SPI)),
        uart0: spi(map::UART0_SPI),
        dma: Some(dma_lines(spi)),
        mmcnr: sd[1].clone(),
        sdhost: None,
    };
    let timers = (0..late.len())
        .map(|id| TimerLines {
            physical: Gic::ppi_line(&gic, id, map::TIMER_PHYSICAL_INTID),
            virtual_: Gic::ppi_line(&gic, id, map::TIMER_VIRTUAL_INTID),
        })
        .collect();
    let dwc2 = spi(map::DWC2_SPI);
    Ok(Interrupts {
        controller: crate::virt::Controller::V2(gic.clone()),
        lines,
        timers,
        gic: Some((gic, sd[0].clone())),
        local: None,
        usb: Some((dwc2, None)),
    })
}

/// The GIC-400 of the Pi 5, and its wiring (RD4): the line of its SD
/// card's SDHCI is its own, not shared with the radio's.
fn b3_interrupts(
    on_bus: &mut OnBus<'_>,
    late: &[[Arc<LateLine>; 2]],
    board: RaspiBoard,
) -> Result<Interrupts, VmmError> {
    let gic = Gic::new(
        "gic",
        late.iter()
            .map(|[irq, fiq]| gic::CpuLines {
                irq: irq.clone(),
                fiq: fiq.clone(),
            })
            .collect(),
        b3::SPIS,
    );
    let spi = |spi: u32| Gic::spi_line(&gic, spi as usize);
    on_bus(
        b3::GICD,
        gic::DISTRIBUTOR_SIZE,
        Arc::new(Mutex::new(gic::Distributor(gic.clone()))),
    )?;
    on_bus(
        b3::GICC,
        gic::CPU_INTERFACE_SIZE,
        Arc::new(Mutex::new(gic::CpuInterface(gic.clone()))),
    )?;
    let lines = Lines {
        system_timer: std::array::from_fn(|index| spi(b3::SYSTEM_TIMER_SPI + index as u32)),
        mailbox: spi(b3::MAILBOX_SPI),
        aux: None,
        uart0: spi(if board == RaspiBoard::Pi500 {
            b3::UART10_SPI_D0
        } else {
            b3::UART10_SPI
        }),
        dma: None,
        mmcnr: spi(b3::MMCNR_SPI),
        sdhost: None,
    };
    let timers = (0..late.len())
        .map(|id| TimerLines {
            physical: Gic::ppi_line(&gic, id, map::TIMER_PHYSICAL_INTID),
            virtual_: Gic::ppi_line(&gic, id, map::TIMER_VIRTUAL_INTID),
        })
        .collect();
    let sdio1 = spi(b3::SDIO1_SPI);
    let dwc2 = spi(b3::DWC2_SPI);
    Ok(Interrupts {
        controller: crate::virt::Controller::V2(gic.clone()),
        lines,
        timers,
        gic: Some((gic, sdio1)),
        local: None,
        usb: Some((dwc2, None)),
    })
}

/// The two controllers of the Pi 3B, and its wiring (RD3, RG2): the
/// peripherals on the legacy controller, whose IRQ and FIQ are the GPU
/// lines of the ARM-local controller, which takes the timers of each core
/// (the tree's lines 1 and 3 for the non-secure physical and the virtual
/// timer) and drives the IRQ and the FIQ of each CPU.
fn b1_interrupts(
    on_bus: &mut OnBus<'_>,
    late: &[[Arc<LateLine>; 2]],
    clock: Arc<MachineClock>,
) -> Result<Interrupts, VmmError> {
    let local = Arc::new(Mutex::new(LocalController::new(
        clock,
        late.iter()
            .map(|[irq, fiq]| CoreLines {
                irq: irq.clone(),
                fiq: fiq.clone(),
            })
            .collect(),
    )));
    let armctrl = Arc::new(Mutex::new(ArmController::new(
        LocalController::gpu_irq_line(&local),
        LocalController::gpu_fiq_line(&local),
    )));
    on_bus(b1::LOCAL, local::SIZE, local.clone())?;
    on_bus(b1::ARMCTRL, armctrl::SIZE, armctrl.clone())?;
    let gpu = |number: u32| ArmController::gpu_line(&armctrl, number);
    let lines = Lines {
        system_timer: std::array::from_fn(|index| gpu(b1::SYSTEM_TIMER_GPU + index as u32)),
        mailbox: ArmController::arm_line(&armctrl, b1::MAILBOX_ARM),
        aux: Some(gpu(b1::AUX_GPU)),
        uart0: gpu(b1::UART0_GPU),
        dma: Some({
            let shared = gpu(b1::DMA_SHARED_GPU);
            (0..dma::BCM2835_CHANNELS as u32)
                .map(|channel| match channel {
                    0..=10 => gpu(b1::DMA_GPU + channel),
                    _ => shared.clone(),
                })
                .collect()
        }),
        mmcnr: gpu(b1::MMCNR_GPU),
        sdhost: Some(gpu(b1::SDHOST_GPU)),
    };
    let timers = (0..late.len())
        .map(|id| TimerLines {
            physical: LocalController::timer_line(&local, id, Timer::NonSecurePhysical),
            virtual_: LocalController::timer_line(&local, id, Timer::Virtual),
        })
        .collect();
    let usb = (gpu(b1::DWC2_GPU), Some(gpu(b1::MPHI_GPU)));
    Ok(Interrupts {
        controller: crate::virt::Controller::Bcm2836(local.clone(), armctrl),
        lines,
        timers,
        gic: None,
        local: Some(local),
        usb: Some(usb),
    })
}

/// Build the machine without its vCPU threads.
pub fn assemble(
    desc: &MachineDescription,
    options: Options,
) -> Result<crate::virt::Assembled, VmmError> {
    validate(desc)?;
    let board = board_of(desc).ok_or_else(|| invalid("not a raspi machine"))?;
    let range = peripheral_range(board);
    let cpus = desc.vcpus as usize;
    let ram_size = desc.memory_mib << 20;
    let low = ram_size.min(range.0);
    let mut regions = vec![(0, low)];
    if ram_size > low {
        regions.push((map::HIGH_RAM_BASE, ram_size - low));
    }
    let ram_regions = regions.clone();
    let layout = MemLayout {
        regions,
        ram: ram_size,
        mmio64_base: 0,
        mmio64_size: 0,
    };
    let ram = GuestRam::for_machine(layout, desc)?;
    // The SD card, which the firmware stage reads and the EMMC2 holds.
    let card_image = match desc.disks.first() {
        Some(disk) => {
            Some(
                crate::factory::open_image(disk).map_err(|e| VmmError::DeviceUnavailable {
                    device: "sd",
                    reason: e.reason,
                })?,
            )
        }
        None => None,
    };
    let mut info = board_info(desc, board);
    // Whether the CM4's USB port is on its DWC2 this boot (card #1562).
    let mut port_on_dwc2 = false;
    let (images, stage) = match (&desc.boot, &card_image) {
        (Boot::BoardFirmware {}, Some(card)) => {
            let stage = Stage {
                card: card.clone(),
                board: stage_board(desc, board, &info, &ram_regions)?,
                vcpus: desc.vcpus as u64,
            };
            let (images, prepared) = stage.run()?;
            info.cmdline = prepared.cmdline;
            info.arm_memory = prepared.arm_memory;
            info.vc_memory = prepared.vc_memory;
            port_on_dwc2 = cm4_port_on_dwc2(board, &prepared.tree);
            (images, Some(stage))
        }
        (Boot::BoardFirmware {}, None) => unreachable!("validated: one disk"),
        _ => (images(desc, board)?, None),
    };

    let mut mmio_bus = MmioBus::new();
    let mut on_bus = |base: u64, len: u64, device: Arc<Mutex<dyn BusDevice>>| {
        mmio_bus
            .register(base, len, device)
            .map_err(VmmError::Other)
    };

    let frequency = options
        .counter_frequency
        .unwrap_or_else(|| counter_frequency(board));
    let clock = Arc::new(MachineClock::new(frequency));
    let late: Vec<[Arc<LateLine>; 2]> = (0..cpus).map(|_| Default::default()).collect();
    let interrupts = if is_b2(board) {
        gic_interrupts(&mut on_bus, &late)?
    } else if is_b3(board) {
        b3_interrupts(&mut on_bus, &late, board)?
    } else {
        b1_interrupts(&mut on_bus, &late, clock.clone())?
    };
    // The address of each shared peripheral on this board.
    let at = |b2: u64, b1: u64, b3: u64| {
        if is_b2(board) {
            b2
        } else if is_b3(board) {
            b3
        } else {
            b1
        }
    };

    // The PL011 is the console: the serial log, and com1 as a socket.
    let log =
        crate::serial_log::CappedLog::open(&desc.serial_log, crate::serial_log::SERIAL_LOG_CAP)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "pl011",
                reason: format!("cannot open serial log {}: {e}", desc.serial_log.display()),
            })?;
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(log)];
    let mut console = None;
    let mut agent = None;
    for port in &desc.ports {
        let socket = HostSocket::bind(&port.socket).map_err(|e| {
            VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
        })?;
        if port.transport.com_port().is_some_and(|com| com.is_com1()) {
            outputs.push(Box::new(socket.output()));
            console = Some(socket);
        } else {
            agent = Some(socket);
        }
    }
    let lines = interrupts.lines;
    let uart = Arc::new(Mutex::new(Pl011::new(
        "pl011",
        SerialOut::new(Box::new(Tee(outputs))),
        lines.uart0,
    )));
    on_bus(
        at(map::UART0, b1::UART0, b3::UART10),
        pl011::SIZE,
        uart.clone(),
    )?;

    // The mini UART of B1 and B2: its socket when the machine has com2,
    // else nowhere.
    let aux = match lines.aux {
        Some(line) => {
            let agent_out: Box<dyn std::io::Write + Send> = match &agent {
                Some(socket) => Box::new(socket.output()),
                None => Box::new(std::io::sink()),
            };
            let aux = Arc::new(Mutex::new(Aux::new(SerialOut::new(agent_out), line)));
            on_bus(at(map::AUX, b1::AUX, 0), aux::SIZE, aux.clone())?;
            Some(aux)
        }
        None => None,
    };

    let systimer = Arc::new(Mutex::new(SystemTimer::new(
        clock.clone(),
        lines.system_timer,
    )));
    on_bus(
        at(map::SYSTEM_TIMER, b1::SYSTEM_TIMER, b3::SYSTEM_TIMER),
        systimer::SIZE,
        systimer.clone(),
    )?;

    // The framebuffer, on a machine with a display: the scan-out of the
    // frame protocol reads it.
    let board_info = info;
    let board_mac = board_info.mac;
    let framebuffer = desc.display.as_ref().map(|_| {
        Arc::new(Mutex::new(Framebuffer::new(
            ram.device_mem.clone(),
            map::BUS_RAM_MASK,
            map::BUS_RAM_ALIAS,
            board_info.vc_memory,
            framebuffer::DEFAULT_SIZE,
        )))
    });
    let property = match &framebuffer {
        Some(framebuffer) => Property::with_framebuffer(board_info, framebuffer.clone()),
        None => Property::new(board_info),
    };
    let mailbox = Arc::new(Mutex::new(Mailbox::new(
        ram.device_mem.clone(),
        map::BUS_RAM_MASK,
        lines.mailbox,
        property,
    )));
    on_bus(
        at(map::MAILBOX, b1::MAILBOX, b3::MAILBOX),
        mailbox::SIZE,
        mailbox.clone(),
    )?;

    let dma = match lines.dma {
        Some(dma_lines) => {
            let dma = Arc::new(Mutex::new(Dma::new(
                ram.device_mem.clone(),
                map::BUS_RAM_MASK,
                dma_lines,
            )));
            on_bus(at(map::DMA, b1::DMA, 0), dma::SIZE, dma.clone())?;
            Some(dma)
        }
        None => None,
    };

    let mut disks = Vec::new();
    // SDHOST of the Pi 3B, with the SD card when the machine has one; the
    // DMA engine moves its blocks through DREQ 13.
    let (sdhost, card_image) = match (lines.sdhost, &dma) {
        (Some(line), Some(dma)) => {
            let card = sd_card(desc, card_image, &mut disks)?;
            let sdhost = Arc::new(Mutex::new(Sdhost::new("sdhost", line, card)));
            on_bus(b1::SDHOST, sdhost::SIZE, sdhost.clone())?;
            dma.lock()
                .attach(sdhost::DREQ, b1::SDHOST_DATA_BUS, sdhost.clone());
            (Some(sdhost), None)
        }
        _ => (None, card_image),
    };

    let pm = Arc::new(Mutex::new(PowerManager::new(clock.clone())));
    on_bus(at(map::PM, b1::PM, b3::PM), pm::SIZE, pm.clone())?;

    // The radio's SDHCI has no card and no radio behind it: its commands
    // time out at once (RU4: as a register file that never interrupts,
    // each command of Linux's `mmc-bcm2835` waited 10 s).
    let mmcnr = Arc::new(Mutex::new(Sdhci::new(
        "mmcnr",
        ram.device_mem.clone(),
        lines.mmcnr,
        None,
        None,
    )));
    on_bus(
        at(map::MMCNR, b1::MMCNR, b3::MMCNR),
        sdhci::SIZE,
        mmcnr.clone(),
    )?;

    let mut files = Vec::new();
    let mut file_blocks = if is_b3(board) {
        b3_files()
    } else {
        vec![
            (
                at(map::CPRMAN, b1::CPRMAN, 0),
                0x2000,
                Kind::Cprman,
                regfile::CPRMAN_RESET,
            ),
            (
                at(map::GPIO, b1::GPIO, 0),
                0x100,
                Kind::Gpio,
                regfile::GPIO_RESET,
            ),
        ]
    };
    if is_b2(board) {
        file_blocks.push((map::AVS, 0xf00, Kind::Avs, &[][..]));
        file_blocks.push((map::ARM_LOCAL, 0x100, Kind::Plain, &[][..]));
        file_blocks.push((map::ASB, 0x100, Kind::Asb, &[][..]));
        file_blocks.push((map::RPIVID_ASB, 0x100, Kind::RpividAsb, &[][..]));
    } else if !is_b3(board) {
        file_blocks.push((b1::THERMAL, 0x100, Kind::Thermal, &[][..]));
    }
    for (base, size, kind, reset) in file_blocks {
        let mut file = RegisterFile::new(kind, size, reset);
        // The Pi 5 has several files of one kind: each is named by its
        // address in a snapshot (RG7, RC17).
        if is_b3(board) {
            file = file.named(format!("{base:x}"));
        }
        let file = Arc::new(Mutex::new(file));
        on_bus(base, size, file.clone())?;
        files.push(file);
    }
    // Older B1 snapshots predate the ASB block and restore its reset state.
    let b1_asb = if !is_b2(board) && !is_b3(board) {
        let asb = Arc::new(Mutex::new(RegisterFile::new(Kind::Asb, 0x100, &[])));
        on_bus(b1::ASB, 0x100, asb.clone())?;
        Some(asb)
    } else {
        None
    };

    // The RNG of group B1, which `/dev/hwrng` reads: the first boot of
    // Raspberry Pi OS takes its new disk ID from it (RC13).
    let b1_rng = if is_b2(board) || is_b3(board) {
        None
    } else {
        let rng = Arc::new(Mutex::new(Rng::new()));
        on_bus(b1::RNG, rng::SIZE, rng.clone())?;
        Some(rng)
    };

    // The DWC2 of the Pi 3B with the board's USB devices, and the MPHI
    // that its driver wakes its slow handler with (RC12); the DWC2 of group
    // B3 with its root port empty (card #1527); the DWC2 of group B2, with
    // the CM4's IO board hub on its root port and the root port of the Pi
    // 4B and the 400 empty (card #1562).
    let (dwc2, mphi) = match interrupts.usb {
        Some((usb_line, soft_line)) => {
            let mphi = match soft_line {
                Some(soft_line) => {
                    let mphi = Arc::new(Mutex::new(Mphi::new(soft_line)));
                    on_bus(b1::MPHI, mphi::SIZE, mphi.clone())?;
                    Some(mphi)
                }
                None => None,
            };
            let (base, bus_mask) = if is_b3(board) {
                (b3::DWC2, b3::DWC2_BUS_MASK)
            } else {
                (at(map::DWC2, b1::DWC2, 0), map::BUS_RAM_MASK)
            };
            let mut host = Dwc2::new(
                "dwc2",
                ram.device_mem.clone(),
                bus_mask,
                usb_line,
                clock.clone(),
            );
            let devices = if board == RaspiBoard::Cm4 {
                Some(cm4_usb()?)
            } else if !is_b2(board) && !is_b3(board) {
                Some(b1_usb(desc, board, board_mac)?)
            } else {
                None
            };
            if let Some(devices) = devices {
                host.attach(devices)
                    .map_err(|e| VmmError::Other(e.to_string()))?;
            }
            let dwc2 = Arc::new(Mutex::new(host));
            on_bus(base, dwc2::SIZE, dwc2.clone())?;
            (Some(dwc2), mphi)
        }
        None => (None, None),
    };

    // The RNG200 and the SD card's SDHCI of the Pi 5.
    let (b3, card_image) = match (&interrupts.gic, is_b3(board)) {
        (Some((gic, line)), true) => {
            let devices = b3_devices(
                desc,
                &ram,
                gic,
                line.clone(),
                card_image,
                agent.as_ref(),
                &mut on_bus,
                &mut disks,
                board,
            )?;
            (Some(devices), None)
        }
        _ => (None, card_image),
    };
    let b2 = match interrupts.gic.filter(|_| is_b2(board)) {
        Some((gic, emmc2_line)) => Some(b2_devices(
            desc,
            board,
            &ram,
            &gic,
            emmc2_line,
            card_image,
            &mut on_bus,
            &mut disks,
        )?),
        None => None,
    };
    drop(on_bus);

    // The devices of the machine that a snapshot keeps besides the
    // interrupt controllers, the PL011, the CPUs and the counter, which
    // `virt/snapshot.rs` keeps (RG7: group B2 since RC7, group B1 since
    // RC13, group B3 since RC17).
    let mut nodes: Vec<DeviceNode> = Vec::new();
    if let Some(devices) = &b3 {
        // The order of a restore: the MIPs and the host before RP1, whose
        // MSI-X messages go through them, and RP1 before its peripherals,
        // so that a line a peripheral drives again finds its level kept.
        nodes.extend([
            DeviceNode::Plain(systimer.clone()),
            DeviceNode::Plain(mailbox.clone()),
            DeviceNode::Plain(pm.clone()),
            DeviceNode::Plain(mmcnr.clone()),
            DeviceNode::Plain(devices.rng.clone()),
            DeviceNode::Plain(devices.sdio1.clone()),
        ]);
        nodes.extend(files.iter().map(|file| DeviceNode::Plain(file.clone())));
        nodes.extend(
            devices
                .mips
                .iter()
                .map(|mip| DeviceNode::Plain(mip.clone())),
        );
        nodes.push(DeviceNode::Plain(devices.pcie.clone()));
        nodes.push(DeviceNode::Plain(devices.rp1.clone()));
        nodes.extend(devices.peripherals.nodes());
        // The SoC's DWC2 (card #1527).
        if let Some(dwc2) = &dwc2 {
            nodes.push(DeviceNode::Plain(dwc2.clone()));
        }
    } else {
        // Groups B1 and B2 have the DMA engine and the aux block: the order
        // is that of the snapshots of RC7.
        let (Some(dma), Some(aux)) = (&dma, &aux) else {
            unreachable!("groups B1 and B2 have their DMA engine and their aux block");
        };
        nodes.extend([
            DeviceNode::Plain(systimer.clone()),
            DeviceNode::Plain(mailbox.clone()),
            DeviceNode::Plain(dma.clone()),
            DeviceNode::Plain(pm.clone()),
            DeviceNode::Plain(aux.clone()),
            DeviceNode::Plain(mmcnr.clone()),
        ]);
        nodes.extend(files.iter().map(|file| DeviceNode::Plain(file.clone())));
        if let Some(asb) = b1_asb {
            nodes.push(DeviceNode::NewResettable(asb.clone()));
            files.push(asb);
        }
        if let Some(sdhost) = &sdhost {
            nodes.push(DeviceNode::Plain(sdhost.clone()));
        }
        if let Some(rng) = &b1_rng {
            nodes.push(DeviceNode::Plain(rng.clone()));
        }
        if let Some(mphi) = &mphi {
            nodes.push(DeviceNode::Plain(mphi.clone()));
        }
        if let Some(dwc2) = &dwc2 {
            nodes.push(DeviceNode::Plain(dwc2.clone()));
        }
    }
    let (pci_root, functions, bars, rng, emmc2, genet, pcie_host, xhci, soc_xhci) = match b2 {
        Some(devices) => {
            nodes.extend([
                DeviceNode::Plain(devices.rng.clone()),
                DeviceNode::Plain(devices.emmc2.clone()),
                DeviceNode::Plain(devices.genet.clone()),
                DeviceNode::Plain(devices.pcie.clone()),
            ]);
            let bars = devices.pci_root.lock().save_bar_states();
            let mut functions: Vec<Arc<Mutex<dyn vmlab_hv_devices::PciSnapshot>>> = Vec::new();
            let (xhci, soc_xhci) = match devices.usb {
                Usb::Vl805(xhci) => {
                    functions.push(xhci.clone());
                    nodes.push(DeviceNode::Virtio(xhci.clone()));
                    (xhci, None)
                }
                Usb::Soc(xhci) => {
                    nodes.push(DeviceNode::Plain(xhci.clone()));
                    (xhci.clone(), Some(xhci))
                }
            };
            (
                devices.pci_root,
                functions,
                bars,
                Some(devices.rng),
                Some(devices.emmc2),
                Some(devices.genet),
                Some(devices.pcie),
                Some(xhci),
                soc_xhci,
            )
        }
        // The Pi 5's root has RP1 on it, which its reset puts back with
        // the root's BARs; the Pi 3B has no PCI host, so its root has
        // nothing on it.
        None => match &b3 {
            Some(devices) => {
                let bars = devices.pci_root.lock().save_bar_states();
                (
                    devices.pci_root.clone(),
                    Vec::new(),
                    bars,
                    Some(devices.rng.clone()),
                    Some(devices.sdio1.clone()),
                    None,
                    Some(devices.pcie.clone()),
                    Some(devices.peripherals.usb[0].clone()),
                    None,
                )
            }
            None => (
                Arc::new(Mutex::new(PciRoot::virt(0))),
                Vec::new(),
                Vec::new(),
                None,
                None,
                None,
                None,
                None,
                None,
            ),
        },
    };
    let shared = VmShared::emulated(IoBus::new(), mmio_bus, pci_root, ((0, 0), (0, 0)));
    // The keyboard and the tablet of the Pi 3B are on its DWC2; those of
    // group B3 are on RP1's first DWC3 host, and its DWC2 has none; those
    // of the Pi 4B and the 400 on the VL805, and its DWC2 has none; those
    // of the CM4 on the host that its tree turns on this boot.
    let (input_xhci, input_dwc2) = if board == RaspiBoard::Cm4 {
        cm4_port(&soc_xhci, &dwc2, port_on_dwc2)
    } else if is_b2(board) || is_b3(board) {
        (xhci, None)
    } else {
        (xhci, dwc2.clone())
    };
    *shared.xhci.lock() = input_xhci;
    *shared.dwc2.lock() = input_dwc2;
    *shared.vga.lock() = framebuffer.map(crate::display::Video::Raspi);
    shared.set_reset_description(desc.clone());
    crate::snapshot::remove_stale_checkpoints(&disks).map_err(|error| {
        VmmError::Other(format!("cleaning stale rollback checkpoints: {error}"))
    })?;
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: crate::builder::machine_digest(desc),
        disks,
        nodes,
    }));

    let host: Arc<dyn VcpuHost> = shared.clone();
    let host = match options.host {
        Some(wrap) => wrap(host),
        None => host,
    };
    let bus = GuestBus::with_roms(ram.mem.clone(), host, cpus, &[]).map_err(VmmError::Other)?;
    let mut vcpus = Vec::with_capacity(cpus);
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(cpus));
    for ((id, lines), timers) in late.iter().enumerate().zip(interrupts.timers) {
        let mut vcpu = EmulatedVcpu::new(
            id as u8,
            bus.clone(),
            State::reset(0),
            Clock::host(0, frequency),
        );
        if cpus > 1 {
            vcpu.set_shootdown(shootdown.clone());
        }
        let counter = clock.clone();
        vcpu.set_counter(Arc::new(move || counter.anchor()), frequency);
        vcpu.set_timer_lines(timers);
        let cpu_lines = vcpu.lines();
        let _ = lines[0].0.set(cpu_lines.irq);
        let _ = lines[1].0.set(cpu_lines.fiq);
        vcpus.push(Arc::new(Mutex::new(vcpu)));
    }

    let virt = Arc::new(Virt {
        vcpus: vcpus.clone(),
        powered: Mutex::new(vec![false; cpus]),
        clock,
        gic: Some(interrupts.controller),
        ged: None,
        rtc: None,
        uart: Some(uart),
        console,
        fw_cfg: None,
        flash: None,
        bridge: None,
        functions,
        bars,
        images: Mutex::new(images),
        audio: None,
        audio_ns: Mutex::new(None),
        models: vec![options.model.unwrap_or_else(|| cpu_model(board)); vcpus.len()],
        raspi: Some(Peripherals {
            board,
            systimer,
            mailbox,
            dma,
            pm,
            aux,
            rng,
            b1_rng,
            emmc2,
            sdhost,
            mmcnr,
            genet,
            pcie: pcie_host,
            mips: b3
                .as_ref()
                .map(|devices| devices.mips.clone())
                .unwrap_or_default(),
            rp1: b3.as_ref().map(|devices| devices.rp1.clone()),
            soc_xhci,
            rp1_parts: b3
                .as_ref()
                .map(|devices| devices.peripherals.parts())
                .unwrap_or_default(),
            rp1_xhci: b3
                .as_ref()
                .map(|devices| devices.peripherals.usb[1].clone()),
            agent_uart: b3.as_ref().map(|devices| devices.peripherals.uart0.clone()),
            files,
            dwc2,
            mphi,
            local: interrupts.local,
            range,
            agent,
            absent: Mutex::new(BTreeSet::new()),
            stage,
        }),
        apple: None,
    });
    virt.power_on(&ram)?;
    shared
        .virt
        .set(virt)
        .map_err(|_| VmmError::Other("the machine has a virt half already".into()))?;
    Ok(crate::virt::Assembled { shared, vcpus, ram })
}

/// The USB devices of a board of group B1 on the DWC2's root port (RD3,
/// Q4). The Pi 3B has the hub of its LAN9514 with the network function on
/// port 1, the keyboard on port 2 and the tablet on port 3. The 3B+ has a
/// LAN7515 hub whose port 1 has the second hub of the LAN7515 with the
/// LAN7800 on its port 1, and the keyboard and the tablet on ports 2 and 3
/// of the first. The 3A+, the Zero 2 W and the CM3 and CM3+ on their IO
/// board have no wired network and no hub on the board: the machine plugs
/// a generic USB 2.0 hub (a USB2514, the hub chip of the LAN7515) with the
/// LAN9514's network function as a USB adapter on its port 1 and the
/// keyboard and the tablet on ports 2 and 3 (Q4). The network function is
/// there without a NIC too, as on the board, with no cable.
fn b1_usb(
    desc: &MachineDescription,
    board: RaspiBoard,
    board_mac: [u8; 6],
) -> Result<Box<dyn UsbDevice>, VmmError> {
    let (mac, socket) = match desc.nics.first() {
        Some(nic) => {
            let NicAttachment::Stream { socket } = &nic.attachment else {
                return Err(invalid(format!(
                    "the NIC of a {} uses the stream attachment",
                    board_name(board)
                )));
            };
            (
                crate::builder::parse_nic_mac(&nic.mac)?,
                Some(socket.clone()),
            )
        }
        None => (board_mac, None),
    };
    let connection = Connection::new(socket).map_err(|e| VmmError::DeviceUnavailable {
        device: "nic",
        reason: format!("the USB network function: {e}"),
    })?;
    let usb = |e: vmlab_hv_devices::DeviceError| VmmError::Other(e.to_string());
    let mut hub = match board {
        RaspiBoard::Pi3bplus => {
            let mut inner = Hub::new(LAN7515_HUB);
            inner
                .attach(1, Box::new(Lan78xx::new(mac, connection)))
                .map_err(usb)?;
            let mut outer = Hub::new(LAN7515_HUB);
            outer.attach(1, Box::new(inner)).map_err(usb)?;
            outer
        }
        RaspiBoard::Pi3b => {
            let mut hub = Hub::new(LAN9514_HUB);
            hub.attach(1, Box::new(Smsc95xx::new(mac, connection)))
                .map_err(usb)?;
            hub
        }
        _ => {
            let mut hub = Hub::new(USB2514_HUB);
            hub.attach(1, Box::new(Smsc95xx::new(mac, connection)))
                .map_err(usb)?;
            hub
        }
    };
    hub.attach(2, Box::new(Keyboard::new("1-1.2")))
        .map_err(usb)?;
    hub.attach(3, Box::new(Tablet::new("1-1.3"))).map_err(usb)?;
    Ok(Box::new(hub))
}

/// The generic USB 2.0 hub that the boards without a hub on the board get
/// (Q4): the USB2514, a four-port hub chip of its own, which is also the hub
/// of the LAN7515 (`usb424,2514`). Its ports are all removable.
pub const USB2514_HUB: vmlab_hv_devices::usb::HubIdentity = vmlab_hv_devices::usb::HubIdentity {
    fixed: 0,
    ..LAN7515_HUB
};

/// The USB devices of the CM4's IO board on the DWC2's root port (card
/// #1562): the board's USB2514 hub (the generic hub of Q4), with the
/// keyboard on its port 1 and the tablet on its port 2. The CM4 has one
/// USB 2.0 port, on the DWC2 or on the SoC's xHCI as `otg_mode` says
/// ([`cm4_port`]); the xHCI has its own keyboard and tablet.
fn cm4_usb() -> Result<Box<dyn UsbDevice>, VmmError> {
    let usb = |e: vmlab_hv_devices::DeviceError| VmmError::Other(e.to_string());
    let mut hub = Hub::new(USB2514_HUB);
    hub.attach(1, Box::new(Keyboard::new("1-1.1")))
        .map_err(usb)?;
    hub.attach(2, Box::new(Tablet::new("1-1.2"))).map_err(usb)?;
    Ok(Box::new(hub))
}

/// Whether a node of the tree is on: no `status`, or `okay`.
fn node_on(tree: &stage::tree::Tree, unit: &str) -> bool {
    tree.paths(|node| node.name == unit)
        .first()
        .and_then(|path| tree.node(path))
        .is_some_and(|node| matches!(node.string("status"), None | Some("okay" | "ok")))
}

/// Whether the CM4's USB port is on its DWC2 for the tree that the firmware
/// stage loads (card #1562): the tree turns the DWC2 on (`dtoverlay=dwc2`,
/// Ubuntu's `config.txt`) and leaves the SoC's xHCI off (no `otg_mode=1`,
/// which turns the xHCI on and the DWC2 off). On every other tree, and on
/// every other board, the port stays where it was before: the xHCI.
fn cm4_port_on_dwc2(board: RaspiBoard, tree: &stage::tree::Tree) -> bool {
    board == RaspiBoard::Cm4 && node_on(tree, stage::DWC2) && !node_on(tree, stage::SOC_XHCI)
}

/// The hosts that the display's keys and pointer reach: an xHCI or a DWC2.
type InputHosts = (Option<Arc<Mutex<XhciController>>>, Option<Arc<Mutex<Dwc2>>>);

/// The host that the display's keys and pointer reach on a CM4: the DWC2
/// when its USB port is on it, else the SoC's xHCI.
fn cm4_port(
    soc_xhci: &Option<Arc<Mutex<XhciController>>>,
    dwc2: &Option<Arc<Mutex<Dwc2>>>,
    on_dwc2: bool,
) -> InputHosts {
    if on_dwc2 && dwc2.is_some() {
        (None, dwc2.clone())
    } else {
        (soc_xhci.clone(), None)
    }
}

/// The USB host of a board of group B2, which carries its keyboard and
/// tablet.
enum Usb {
    /// The VL805 behind the PCIe host: the Pi 4B and the Pi 400.
    Vl805(Arc<Mutex<XhciController>>),
    /// The SoC's xHCI behind an MMIO front end: the CM4 (RG4).
    Soc(Arc<Mutex<XhciController>>),
}

/// The devices that group B2 has and the Pi 3B has not: the RNG200, the
/// EMMC2 with the SD card, GENET, the PCIe host, and the USB host.
struct B2Devices {
    rng: Arc<Mutex<Rng200>>,
    emmc2: Arc<Mutex<Sdhci>>,
    genet: Arc<Mutex<Genet>>,
    pcie: Arc<Mutex<pcie::BrcmPcie>>,
    pci_root: Arc<Mutex<PciRoot>>,
    usb: Usb,
}

#[allow(clippy::too_many_arguments)]
fn b2_devices(
    desc: &MachineDescription,
    board: RaspiBoard,
    ram: &GuestRam,
    gic: &Arc<Mutex<Gic>>,
    emmc2_line: Arc<dyn IrqLine>,
    card_image: Option<crate::factory::SharedImage>,
    on_bus: &mut OnBus<'_>,
    disks: &mut Vec<DiskNode>,
) -> Result<B2Devices, VmmError> {
    let spi = |spi: u32| Gic::spi_line(gic, spi as usize);
    let rng = Arc::new(Mutex::new(Rng200::new()));
    on_bus(map::RNG, rng200::SIZE, rng.clone())?;

    // The EMMC2, with the SD card when the machine has one.
    let card = sd_card(desc, card_image, disks)?;
    let emmc2 = Arc::new(Mutex::new(Sdhci::new(
        "emmc2",
        ram.device_mem.clone(),
        emmc2_line,
        Some(DmaWindow {
            bus: map::EMMC2_DMA_BUS,
            size: map::EMMC2_DMA_SIZE,
        }),
        card,
    )));
    on_bus(map::EMMC2, sdhci::SIZE, emmc2.clone())?;

    // The GENET is always there, as on the board. With the machine's NIC it
    // is connected to the switch; without one it is a port with no cable.
    let (mac, socket) = match desc.nics.first() {
        Some(nic) => {
            let NicAttachment::Stream { socket } = &nic.attachment else {
                return Err(invalid(format!(
                    "the GENET of a {} uses the stream attachment",
                    board_name(board)
                )));
            };
            (
                crate::builder::parse_nic_mac(&nic.mac)?,
                Some(socket.clone()),
            )
        }
        None => (board_info(desc, board).mac, None),
    };
    let genet = Genet::new(
        "genet",
        mac,
        ram.device_mem.clone(),
        [spi(map::GENET_SPI[0]), spi(map::GENET_SPI[1])],
    )
    .map_err(|e| VmmError::DeviceUnavailable {
        device: "nic",
        reason: format!("genet: {e}"),
    })?;
    let mut genet = genet;
    // The CM4's tree has its PHY at MDIO address 0 (`ethernet-phy@0`), the
    // 4B's and the 400's at 1 (RS3, card RC7).
    if board == RaspiBoard::Cm4 {
        genet.set_phy_address(0);
    }
    let genet = Arc::new(Mutex::new(genet));
    if let Some(socket) = socket {
        Genet::start(&genet, socket);
    }
    on_bus(map::GENET, genet::SIZE, genet.clone())?;

    // The PCIe host and the VL805 behind it (RC5). The root's bus 0 is
    // the root port's secondary bus; the CPU reaches it through the
    // host's outbound window, which is no window of `VmShared`.
    let pci_root = Arc::new(Mutex::new(PciRoot::virt(0)));
    let msi = Arc::new(pcie::Msi::new(spi(map::PCIE_MSI_SPI)));
    let outbound = Arc::new(Mutex::new(pcie::Outbounds::default()));
    let pcie_host = Arc::new(Mutex::new(pcie::BrcmPcie::bcm2711(
        pci_root.clone(),
        msi.clone(),
        outbound.clone(),
    )));
    on_bus(map::PCIE, pcie::SIZE, pcie_host.clone())?;
    on_bus(
        map::PCIE_WINDOW,
        map::PCIE_WINDOW_SIZE,
        Arc::new(Mutex::new(pcie::Window::new(
            pci_root.clone(),
            outbound,
            map::PCIE_WINDOW,
        ))),
    )?;
    let usb = match board {
        // The CM4 has no VL805: the PCIe host is there, with nothing
        // behind it, as a CM4 on an IO board with its slot empty. Its USB
        // host is the SoC's xHCI, the same controller as the VL805's,
        // behind an MMIO front end: its registers at the block's base, its
        // interrupt the line of the tree, which the controller drives as
        // the INTx of a function whose MSI-X the guest never turns on, and
        // bus mastering on, as no guest reaches its command register
        // (RG4).
        RaspiBoard::Cm4 => {
            let address = PciAddress {
                bus: 0,
                device: 0,
                function: 0,
            };
            let xhci = crate::builder::input_xhci(
                address,
                ram.device_mem.clone(),
                Arc::new(NoMsi),
                Some(spi(map::SOC_XHCI_SPI)),
                true,
            )?;
            xhci.lock().as_platform_device();
            on_bus(map::SOC_XHCI, map::SOC_XHCI_SIZE, xhci.clone())?;
            Usb::Soc(xhci)
        }
        _ => {
            let xhci = vl805(ram.device_mem.clone(), msi, spi(map::PCIE_INTA_SPI))?;
            pci_root
                .lock()
                .add_device_at(0, 0, xhci.clone())
                .map_err(VmmError::Other)?;
            Usb::Vl805(xhci)
        }
    };
    Ok(B2Devices {
        rng,
        emmc2,
        genet,
        pcie: pcie_host,
        pci_root,
        usb,
    })
}

/// A register file of tier T2: its base, its size, its kind and its
/// values at power-on.
type FileBlock = (u64, u64, Kind, &'static [(u64, u32)]);

/// The devices of the Pi 5 that the other groups have not: the RNG200,
/// the SD card's SDHCI, and the PCIe host with the MIPs and RP1.
struct B3Devices {
    rng: Arc<Mutex<Rng200>>,
    sdio1: Arc<Mutex<Sdhci>>,
    pcie: Arc<Mutex<pcie::BrcmPcie>>,
    pci_root: Arc<Mutex<PciRoot>>,
    mips: Vec<Arc<Mutex<mip::Mip>>>,
    rp1: Arc<Mutex<Rp1>>,
    /// RP1's peripherals (RC16).
    peripherals: Rp1Peripherals,
}

/// The register files of tier T2 of the Pi 5 (RD4): what the probes of
/// their drivers write is kept and read back. The calibration of the PCIe
/// and SATA PHYs reports done at once (`BRCM_RESCAL_STATUS`, bit 0 of the
/// word at 8, read by Linux's `reset-brcmstb-rescal`, RS7). The AVS
/// monitor reads a constant temperature, as on B2. Each IOMMU reads a
/// `DEBUG_INFO` (at 0x38) that its driver's probe takes without a warning
/// (Linux's `bcm2712-iommu.c`, RS7): version 4, 36 bits of virtual and of
/// physical address, big pages of 64K and super pages of 1M (16 and 256
/// pages of 4K), and the bypass of both; no IOMMU translates here, as no
/// device behind one is modelled.
fn b3_files() -> Vec<FileBlock> {
    const RESCAL_DONE: &[(u64, u32)] = &[(0x8, 1)];
    const IOMMU_INFO: &[(u64, u32)] = &[(0x38, 4 | 6 << 4 | 6 << 8 | 4 << 12 | 8 << 20 | 3 << 28)];
    vec![
        (b3::IOMMU[0], 0x80, Kind::Plain, IOMMU_INFO),
        (b3::IOMMU[1], 0x80, Kind::Plain, IOMMU_INFO),
        (b3::IOMMU[2], 0x80, Kind::Plain, IOMMU_INFO),
        (b3::IOMMUC, 0x80, Kind::Plain, &[]),
        (b3::RESCAL, 0x10, Kind::Plain, RESCAL_DONE),
        (b3::SDIO1_CFG, b3::SDIO1_CFG_SIZE, Kind::Plain, &[]),
        (b3::RESET, 0x30, Kind::Plain, &[]),
        (b3::DVP, 0x10, Kind::Plain, &[]),
        (b3::L2_CPU, 0x30, Kind::Plain, &[]),
        (b3::L2_GIO, 0x10, Kind::Plain, &[]),
        (b3::L2_GIO_2, 0x10, Kind::Plain, &[]),
        (b3::L2_AON, 0x10, Kind::Plain, &[]),
        (b3::PINCTRL, 0x30, Kind::Plain, &[]),
        (b3::GPIO, 0x40, Kind::Plain, &[]),
        (b3::PINCTRL_AON, 0x20, Kind::Plain, &[]),
        (b3::GPIO_AON, 0x40, Kind::Plain, &[]),
        (b3::AVS, 0xf00, Kind::Avs, &[]),
    ]
}

/// The devices that the Pi 5 has of its own: the RNG200, the SDHCI of
/// its SD card in the brcmstb form (its `cfg` range is a register file of
/// `b3_files`), and the PCIe host of RP1 with the two MIPs (RC15). The
/// SDHCI's DMA reaches RAM at its own addresses: `/soc` of the Pi 5 has no
/// `dma-ranges`. The root behind the host decodes a BAR at PCI 0, where
/// the tree puts RP1's peripherals; the CPU reaches it through the host's
/// outbound windows, which are no window of `VmShared`.
#[allow(clippy::too_many_arguments)]
fn b3_devices(
    desc: &MachineDescription,
    ram: &GuestRam,
    gic: &Arc<Mutex<Gic>>,
    line: Arc<dyn IrqLine>,
    card_image: Option<crate::factory::SharedImage>,
    agent: Option<&HostSocket>,
    on_bus: &mut OnBus<'_>,
    disks: &mut Vec<DiskNode>,
    board: RaspiBoard,
) -> Result<B3Devices, VmmError> {
    let rng = Arc::new(Mutex::new(Rng200::new()));
    on_bus(b3::RNG, rng200::SIZE, rng.clone())?;
    let card = sd_card(desc, card_image, disks)?;
    let sdio1 = Arc::new(Mutex::new(Sdhci::new(
        "sdio1",
        ram.device_mem.clone(),
        line,
        None,
        card,
    )));
    on_bus(b3::SDIO1, sdhci::SIZE, sdio1.clone())?;

    let spi = |spi: u32| Gic::spi_line(gic, spi as usize);
    let new_mip = |base: u32, (first, count): (usize, usize)| {
        let lines = (first..first + count)
            .map(|vector| spi(base + vector as u32))
            .collect();
        Arc::new(Mutex::new(mip::Mip::new(first, lines)))
    };
    let mip0 = new_mip(b3::MIP0_SPI, b3::MIP0_VECTORS);
    let mip1 = new_mip(b3::MIP1_SPI, b3::MIP1_VECTORS);
    on_bus(b3::MIP0, mip::SIZE, mip0.clone())?;
    on_bus(b3::MIP1, mip::SIZE, mip1.clone())?;
    let inbound = Arc::new(Mutex::new(Vec::new()));
    let router = Arc::new(mip::MsiRouter::new(
        inbound.clone(),
        vec![(b3::MIP0, mip0.clone()), (b3::MIP1, mip1.clone())],
    ));
    let pci_root = Arc::new(Mutex::new(PciRoot::raspi5()));
    let outbound = Arc::new(Mutex::new(pcie::Outbounds::default()));
    let host = Arc::new(Mutex::new(pcie::BrcmPcie::bcm2712(
        pci_root.clone(),
        outbound.clone(),
        inbound,
    )));
    on_bus(b3::PCIE, pcie::SIZE, host.clone())?;
    for (base, size) in [
        (b3::PCIE_WINDOW, b3::PCIE_WINDOW_SIZE),
        (b3::PCIE_WINDOW64, b3::PCIE_WINDOW64_SIZE),
    ] {
        on_bus(
            base,
            size,
            Arc::new(Mutex::new(pcie::Window::new(
                pci_root.clone(),
                outbound.clone(),
                base,
            ))),
        )?;
    }
    let rp1 = Arc::new(Mutex::new(Rp1::new(router)));
    pci_root
        .lock()
        .add_device_at(0, 0, rp1.clone())
        .map_err(VmmError::Other)?;
    let peripherals = rp1_peripherals(desc, board, ram, &rp1, agent)?;
    Ok(B3Devices {
        rng,
        sdio1,
        pcie: host,
        pci_root,
        mips: vec![mip0, mip1],
        rp1,
        peripherals,
    })
}

/// RP1's peripherals in its BAR 1 (RC16): the GEM, the two DWC3 front
/// ends with their xHCIs, and `uart0`. A reset of the machine resets each
/// (`parts`), and a snapshot keeps each (`nodes`, RC17).
struct Rp1Peripherals {
    gem: Arc<Mutex<vmlab_hv_devices::nic::gem::Gem>>,
    dwc3: [Arc<Mutex<vmlab_hv_devices::usb::dwc3::Dwc3>>; 2],
    usb: [Arc<Mutex<XhciController>>; 2],
    uart0: Arc<Mutex<Pl011>>,
}

impl Rp1Peripherals {
    /// What a reset of the machine resets: the DWC3 front ends reset their
    /// xHCIs.
    fn parts(&self) -> Vec<Arc<Mutex<dyn Resettable>>> {
        vec![
            self.gem.clone(),
            self.dwc3[0].clone(),
            self.dwc3[1].clone(),
            self.uart0.clone(),
        ]
    }

    /// The sections of a snapshot, in the order of a restore: each xHCI
    /// core before its front end.
    fn nodes(&self) -> Vec<DeviceNode> {
        vec![
            DeviceNode::Plain(self.gem.clone()),
            DeviceNode::Plain(self.usb[0].clone()),
            DeviceNode::Plain(self.dwc3[0].clone()),
            DeviceNode::Plain(self.usb[1].clone()),
            DeviceNode::Plain(self.dwc3[1].clone()),
            DeviceNode::Plain(self.uart0.clone()),
        ]
    }
}

/// RP1's peripherals of RC16 in its BAR 1, each on the MSI-X vector of its
/// interrupt, their DMA through RP1's view of RAM (`rp1::dma_memory`):
///
/// - the Cadence GEM, always there as on the board; with the machine's NIC
///   it is connected to the switch, without one it is a port with no
///   cable;
/// - the two DWC3 hosts, the xHCI core behind the DWC3 front end (RG4):
///   the first with the USB keyboard and tablet, the input of the
///   machine, the second with no device, as the board's second pair of
///   ports;
/// - the PL011 `uart0`, the agent's port that the firmware stage names
///   (RF6), on the socket of com2 when the machine has one.
fn rp1_peripherals(
    desc: &MachineDescription,
    board: RaspiBoard,
    ram: &GuestRam,
    rp1: &Arc<Mutex<Rp1>>,
    agent: Option<&HostSocket>,
) -> Result<Rp1Peripherals, VmmError> {
    use vmlab_hv_devices::nic::gem::{self, Gem};
    use vmlab_hv_devices::rp1::{self as rp1_map, dma_memory, irq};
    use vmlab_hv_devices::usb::dwc3::{self, Dwc3};
    let dma = dma_memory(&ram.device_mem);
    let lines = rp1.lock().interrupts();
    let (mac, socket) = match desc.nics.first() {
        Some(nic) => {
            let NicAttachment::Stream { socket } = &nic.attachment else {
                return Err(invalid(format!(
                    "the GEM of a {} uses the stream attachment",
                    board_name(board)
                )));
            };
            (
                crate::builder::parse_nic_mac(&nic.mac)?,
                Some(socket.clone()),
            )
        }
        None => (board_info(desc, board).mac, None),
    };
    let mut gem = Gem::new("gem", mac, dma.clone(), lines.line(irq::ETH)).map_err(|e| {
        VmmError::DeviceUnavailable {
            device: "nic",
            reason: format!("gem: {e}"),
        }
    })?;
    // The CM5's tree has its PHY at MDIO address 0 (`ethernet-phy@0`), the
    // Pi 5's and the Pi 500's at 1 (RS3, card RC17).
    if board == RaspiBoard::Cm5 {
        gem.set_phy_address(0);
    }
    let gem = Arc::new(Mutex::new(gem));
    if let Some(socket) = socket {
        Gem::start(&gem, socket);
    }
    let address = PciAddress {
        bus: 1,
        device: 0,
        function: 0,
    };
    let usb0 = crate::builder::input_xhci(
        address,
        dma.clone(),
        Arc::new(NoMsi),
        Some(lines.line(irq::USB0)),
        true,
    )?;
    let mut second =
        XhciController::new("xhci1", dma, Arc::new(NoMsi), Some(lines.line(irq::USB1)));
    second
        .detach(vmlab_hv_devices::usb::TABLET_PORT)
        .map_err(|e| VmmError::Other(e.to_string()))?;
    let usb1 = Arc::new(Mutex::new(second));
    let dwc3_0 = Arc::new(Mutex::new(Dwc3::new(usb0.clone())));
    let dwc3_1 = Arc::new(Mutex::new(Dwc3::new(usb1.clone())));
    let agent_out: Box<dyn std::io::Write + Send> = match agent {
        Some(socket) => Box::new(socket.output()),
        None => Box::new(std::io::sink()),
    };
    // The agent's protocol loses nothing on its port: what the host end
    // does not take waits in the UART's transmit FIFO, which the poll
    // drains (card RC17), as the mini UART's of B1 and B2 does.
    let mut uart0 = Pl011::new(
        "rp1-uart0",
        SerialOut::new(agent_out),
        lines.line(irq::UART0),
    );
    uart0.hold_transmit();
    let uart0 = Arc::new(Mutex::new(uart0));
    let mut function = rp1.lock();
    function.attach(rp1_map::map::UART0, pl011::SIZE, uart0.clone());
    function.attach(rp1_map::map::ETH, gem::SIZE, gem.clone());
    function.attach(rp1_map::map::USB0, dwc3::SIZE, dwc3_0.clone());
    function.attach(rp1_map::map::USB1, dwc3::SIZE, dwc3_1.clone());
    drop(function);
    Ok(Rp1Peripherals {
        gem,
        dwc3: [dwc3_0, dwc3_1],
        usb: [usb0, usb1],
        uart0,
    })
}

/// The SD card of the machine on its image, in the disk registry so that it
/// is flushed when the machine ends; `None` without a disk.
fn sd_card(
    desc: &MachineDescription,
    card_image: Option<crate::factory::SharedImage>,
    disks: &mut Vec<DiskNode>,
) -> Result<Option<SdCard>, VmmError> {
    let Some((disk, image)) = desc.disks.first().zip(card_image) else {
        return Ok(None);
    };
    let card =
        SdCard::new(Box::new(crate::factory::SharedDisk(image.clone()))).map_err(|reason| {
            VmmError::DeviceUnavailable {
                device: "sd",
                reason: format!("disk `{}`: {reason}", disk.id),
            }
        })?;
    disks.push(DiskNode {
        id: disk.id.clone(),
        writable: !disk.read_only,
        vmstate: disk.vmstate,
        image,
    });
    Ok(Some(card))
}

/// The MSI sink of the CM4's xHCI, which no guest can turn on: the MMIO
/// front end has no configuration space for the guest to reach.
struct NoMsi;

impl vmlab_hv_devices::MsiSink for NoMsi {
    fn signal(&self, _: vmlab_hv_devices::MsiMessage) {}
}

pub mod mip;
pub mod pcie;

#[cfg(test)]
mod tests;
