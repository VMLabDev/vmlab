//! The Apple M1 machine (phase asahi, `hv/docs/plans/phase-asahi/
//! DESIGN.md`, N1 and N5, card Z1): the Mac mini of 2020, board J274 with
//! the T8103 (B1). Card Z1 brings RAM at `0x8_0000_0000` (H1), the boot
//! stage that does the last step of iBoot in its place (H2, B2 to B5), and
//! the serial port (H3). Card Z2 brings the AIC (H4), the FIQ sources of
//! each core with the fast IPI (H5, A2a, `cpu.rs`), the power manager with
//! the CPU start block (H6), the watchdog (H7), the CPU implementation
//! registers (H8) and the register files of H9 and H10, and up to eight
//! vCPUs. Card Z3 brings the CPU model `apple-m1` (N2): a model per vCPU
//! in two core types and the 364 Apple registers of the page "System
//! Register Dumps" (`cpu.rs`, `rows.rs`), asked for with `cpu_model =
//! "apple-m1"`. Card Z5 enters `apple-m1` at EL2 with VHE, HCR_EL2.E2H
//! reading as one (E1), wires the two timers of EL2 to the FIQ line of each
//! core with `VM_TMR_FIQ_ENA_EL2` deciding for the guest timers (A2b), and
//! gives the machine its snapshots: the CPUs, the counter, every device and
//! the Apple registers of the cores, on a disk marked `vmstate`.
//! Card Z7 puts the description's disks and NICs on virtio-mmio transports
//! beside the Apple devices (K9, N26): `/arm-io/virtio0` and on in the
//! ADT, which a development build of m1n1 copies into the Linux tree as
//! `virtio,mmio` nodes on the AIC (M6). It is not the real machine: the
//! faithful disk and network are K1 to K8.
//! Card Z9 brings the DART (K1, N8) and places one, the test DART, at
//! vmlab-hv's own address in front of a test device: a virtio-blk disk of
//! 1 MiB in memory on a virtio-mmio transport whose memory is stream 0 of
//! the DART and which offers `VIRTIO_F_ACCESS_PLATFORM`. Neither is in the
//! ADT, so m1n1 and a guest with the tree of the J274 never see them; a
//! test tree names both (`scripts/asahi-linux.sh`, stage `z9`). Guest RAM
//! is a shared memfd, which the DART's window maps again.
//! Card Z13 brings the five I2C controllers, the port controllers of the
//! two type C ports on the first (N16), and the USB2 block and the pipe
//! handler of each port's type C PHY as register files (N17), with the
//! nodes m1n1 drives them by: the I2C bus with `hpm0` and `hpm1`,
//! `atc-phy`, `usb-drd` and `dart-usb` of each port, and the power manager
//! tables `ps-regs` and `devices` that power them up.
//! Card Z12 brings the SPMI controller with the PMIC at its slave 0xf
//! (N14) and the SMC behind its ASC mailbox with its SRAM (N15), where the
//! Linux tree has them. Neither is in the ADT: m1n1 v1.9.9 drives neither
//! on the T8103. The SMC's `MBSE` resets the machine or powers it off,
//! and its `CLKM` with the PMIC's RTC offset gives the guest the host's
//! clock.
//! Card Z11 brings the machine's internal storage: a disk on `bus =
//! "apple_nvme"` is the namespace of the ANS2 (K5) at the addresses of
//! `t8103.dtsi`, with the ASC and mailbox of its coprocessor and its SART
//! (K4), which Linux and U-Boot find through the tree of the J274. m1n1
//! needs no ADT node for them: it touches the ANS2 only from its proxy.
//! Without such a disk the addresses are absent, as before.
//! Card Z14 brings the DWC3 host of each type C port (N18): the xHCI core
//! behind the DWC3 front end of phase raspi (`usb::dwc3`), at the
//! `dwc3-core` block of `usb@382280000` and `usb@502280000` of mainline's
//! `t8103.dtsi`, with its two DARTs, its DMA through the first one's stream
//! 0. A NIC of the description with the model `lan7800` or `lan9514` is a
//! USB network adapter plugged into a port (N20), the first into port 0
//! and the second into port 1: the function of phase raspi (`usb::net`),
//! on the switch.
//! Card #1529 (Z14's F3) brings what mainline's `phy-apple-atc` and
//! `dwc3-apple` of a distribution kernel drive (`apple::atcphy`): each
//! PHY's `core`, `lpdptx` and `axi2af` blocks, its pipe handler with the
//! lock handshake, the `dwc3-apple` block of each DWC3 as a register file,
//! the eFuse words m1n1 reads, and in each ADT `atc-phy` the tunables m1n1
//! copies into the Linux tree, each one entry that changes nothing.
//! Card #1555 (Z13's F3) gives `pinctrl_ap` the interrupts of its pins
//! (`apple::pinctrl`), so that the port controllers' interrupt on its pin
//! 106 reaches the AIC, and lets the control socket unplug the USB network
//! adapter of a type C port and plug it back (`device_del` and
//! `device_add` of `typec0` or `typec1`): the xHCI core sees it leave or
//! arrive and the port controller raises its interrupt.
//! Card Z17 gives the boot framebuffer of the video record a scan-out
//! (N23): a description's `display` of the device `apple-boot-fb` is a
//! frame source of the native frame protocol that reads it from RAM. With
//! `usb_keyboard` and `tablet`, a USB keyboard and a tablet are in type C
//! port 0 (N19), in the two USB 2 root ports of its xHCI core after the
//! adapter's, and the display's input reaches them.
//! Card Z15 gives the agent its port (N27, `raspi:RV3`): a description's
//! `com2` is the second serial port, `serial@235208000` of `t8103.dtsi` on
//! AIC IRQ 607, with no log, which the trees of the T8103 boards enable.
//! The guest's tree names it in `/chosen/vmlab,agent-uart`, which m1n1
//! writes from its variable `chosen.vmlab,agent-uart` in the payloads.
//! Card Z21 brings the PCIe host (N24, `apple::pcie`): its ECAM, core and
//! three port blocks with the link training and the MSI controller m1n1
//! and `pcie-apple` drive, a DART in front of each port, and with a NIC of
//! the model `bcm57762` the Mac mini's Broadcom function behind port 2
//! (`nic::tg3`), its DMA through stream 1 of the port's DART.
//! Card Z24 brings the display's two DARTs, its memory and the ASC of its
//! coprocessor (I9, I10, `phase-asahi/DESIGN.md`): `dcp_dart` and
//! `disp0_dart` of the fork's `t8103.dtsi` on their shared AIC IRQ 445,
//! the DCP at `dcp@231c00000` with its mailbox on AIC IRQs 427 to 430
//! (`Asc::dcp`, an RTKit coprocessor that answers nothing on its
//! application endpoints yet), and the part of iBoot that m1n1's
//! `dt_set_display` reads: four carveouts below the boot framebuffer,
//! named in `/chosen/carveout-memory-map`, the framebuffer as `/vram`,
//! and tables in both DARTs that map them, which the boot stage writes
//! below the carveouts and leaves the DARTs translating through
//! ([`DisplayMemory`]). The ADT names both DARTs (`dart-dcp`,
//! `dart-disp0`), and m1n1 locks the second.
//! The second display coprocessor of the T8103 (phase macos-m1, card YC3 of
//! MC16, YD7) is on the map too: `dcpext` at `dcp@271c00000` on AIC IRQs
//! 466 to 469, `dart-dcpext` and `dart-dispext0` on AIC IRQ 481, a second
//! instance of the same model with no display connected and no mode
//! (`Asc::dcp_without_display`). The ADT of ours does not name them.
//! Card Z29 names the DCP to m1n1 as a real J274 does (I12): `/arm-io/dcp`
//! with its ASC and a first child for RTKit, the stream of `dart-dcp` in
//! its child `mapper-dcp`, and `/arm-io/disp0` with `external`. m1n1 then
//! boots the DCP's RTKit, sets the display's mode through `disp0-service`
//! on endpoint `0x23` (`apple::afk::disp0`), puts the framebuffer of the
//! video record on it in its 30-bit format, and puts the DCP to sleep
//! before Linux.
//! Card #3095 brings the system sleep of macOS (`apple::s2r`): the timer in
//! `pmgr_mini` that the guest arms last and the wake words at
//! `0x2_3d00_4000`. With the timer armed and every core down without
//! retention the machine is suspended, and a wake starts CPU 0 at its reset
//! address with RAM as it was. The control socket's `resume`, a key and the
//! pointer wake it.
//!
//! The boot stage loads the m1n1 Mach-O that the description names as its
//! kernel (B3, B4), writes the device tree in Apple's format (V4) below it
//! and the boot arguments (V1) above it, and starts the first CPU at the
//! entry point with the MMU off and `x0` at the boot arguments (B5). By
//! default the CPU is `vmlab-v8.0` at EL1 (E2), with the part number and
//! the affinity of an M1 core and the Apple registers that m1n1 and Linux
//! touch as stored rows: the CPU that a hypervisor shows its guest. Under
//! `apple-m1` (`cpu.rs`) it is at EL2, where the real chip starts its boot
//! stage. The other vCPUs start off, at the same level: m1n1 writes each one's reset
//! address into its CPU implementation registers and starts it through the
//! CPU start block of the power manager, and the machine starts it there
//! at its next poll. The reset address of every CPU is the page of the
//! entry, locked, as iBoot leaves it (B5). Card #2755 (MC6t) gives it to
//! the other CPUs too: the open source of macOS's kernel writes no reset
//! address and says that iBoot computes the reset vector from the entry
//! point as its page (T3, `osfmk/arm64/start.s`), and m1n1 expects the
//! same of a chip whose registers are locked (`src/smp.c`). Whether a
//! real M1 has the lock bit set for a CPU that waits is mark D: the model
//! keeps a write of the word whatever the bit says, which is what m1n1
//! needs of the M1, where it writes each reset address itself.
//!
//! The watchdog runs with 120 seconds when the boot hands over (W1), and
//! its bite resets the machine: the boot stage runs again.
//!
//! Every address that no device decodes and that is not RAM reads 0 and
//! ignores a write; the first access to each 16K page of it is logged.
//! Inside the device range of `/arm-io` (from `0x2_0000_0000` to RAM) that
//! is a device of the M1 that the machine lacks (tier T3). Outside that
//! range and RAM the M1 maps nothing, and under `apple-m1` the access also
//! fills the L2 error registers and raises an SError, as W1 says the chip
//! does (card Z22, N29, `cpu::Cores::unmapped`). Under `apple-m1` a `WFI`
//! with `CYC_OVRD` forcing the power down and the state retention off
//! loses the state of the core, which wakes at its reset address (N28).
//!
//! The layout of RAM that the boot stage writes, from its base:
//!
//! | Offset | What |
//! |---|---|
//! | 4 MiB | The ADT, at most 4 MiB |
//! | 8 MiB | The Mach-O, from its lowest segment to the end of its highest |
//! | after it, 16K-aligned | The boot arguments, in a 16K page |
//! | after that | Free: `top_of_kernel_data`, where m1n1's heap starts, to `mem_size` |
//! | below the carveouts, 96 KiB | The display DARTs' tables (Z24), outside `mem_size` |
//! | below the framebuffer, 64 KiB | The four display carveouts (Z24), outside `mem_size` |
//! | the top 3 MiB | The framebuffer of the video record, outside `mem_size`: the display (Z17) |
//!
//! Sources read: W2, m1n1 v1.9.9 (MIT): what it reads of the boot
//! arguments, of the ADT and of the serial port on its way to the proxy
//! (`src/startup.c`, `src/main.c`, `src/uart.c`, `src/firmware.c`,
//! `src/memory.c`, `src/payload.c`, `m1n1.ld`), and for card Z2 what it
//! reads of the nodes of the AIC, the power manager, the watchdog and the
//! CPUs (`src/aic.c`, `src/pmgr.c`, `src/wdt.c`, `src/smp.c`,
//! `src/kboot.c`, `src/cpufreq.c`), for card Z5 what it does at EL2
//! (`src/startup.c`, `src/exception.c`), and for card Z7 its
//! `dt_transfer_virtios` (`src/kboot.c`), and for card Z13 `src/usb.c`,
//! `src/tps6598x.c`, `src/i2c.c` and `src/pmgr.c`; W4, `t8103.dtsi` of
//! Linux for the addresses and the interrupt numbers, and for card Z13
//! `t8103-jxxx.dtsi`, `t8103-pmgr.dtsi`, and mainline's `t8103.dtsi` at
//! `7cd8495c` for the blocks of the type C PHY, for card Z14 its nodes
//! of the DWC3 and their DARTs, and for card Z12 the nodes
//! `spmi@23d0d9300`, `smc@23e400000` and `mbox@23e408000` of
//! `t8103.dtsi`. Read for facts, nothing copied. No
//! Apple file and no Apple device tree (D1, V3).
//!
//! Card #1774 (phase macos-m1, DQ3, DK4) places the output side of the
//! DockChannel UART at the two ranges of `/arm-io/dockchannel-uart`, names
//! the node in our own tree, and sends its bytes to a log of their own
//! beside the serial log ([`dockchannel_log`]).
//!
//! Card #2684 (phase macos-m1, MS1 Q1 O1) places the lock block of the
//! memory controller (`vmlab_hv_devices::apple::amcc`) at the aperture
//! that the boot stage writes into `/chosen/lock-regs/amcc` (V3p): the
//! reading of a real M1. Our own tree of the m1n1 path does not name it.
//!
//! Card #2736 (phase macos-m1, MC6n) places the two DRAM configuration
//! registers of each of the 8 DCS blocks of the memory controller
//! (`amcc::M1_DCS`, `reg` 2 of `/arm-io/mcc`): 16 words of 4 bytes that
//! read the default values of m1n1 v1.9.9 (TR). Nothing else of the DCS
//! blocks is decoded.
//!
//! Card #2738 (phase macos-m1, MC6p) places the two other SPMI
//! controllers of the M1, `nub-spmi1` and `aop-spmi1` of the ADT, with no
//! slave, and gives each of the three its AIC line, the second interrupt
//! of its node (`spmi.rs`, TR). V4 checks the three nodes. A debug log
//! (`Peripherals::touched`) names the first access to each device page.
//!
//! Card #2730 (phase macos-m1, MC6l) adds no device: the lock block
//! answers, in each plane, the words from +0xa000 to +0xa0fc as a real M1
//! holds them after iBoot and keeps a write of one (`amcc::M1_PLANE_WORDS`, TR), among them the
//! word of the 13.5 kext's DSID limits assertion.
//!
//! Card #2723 (phase macos-m1, MC6i, Q14 = O1) places the SEP's block
//! (`vmlab_hv_devices::apple::sep`) at the first range of `/arm-io/sep`:
//! the mailbox and a boot ROM endpoint that answers one request. V4 checks
//! the user's tree against its address. Our own tree does not name it.
//! Card #2814 (MC12g) wires the node's four interrupts to the mailbox and
//! loads the SEP firmware into the `SEPFW` region as a whole Image4.

pub mod cpu;
pub mod kernel_collection;
pub mod macos_tree;
pub mod nvram;
pub mod pcie;
pub mod pciec;
pub mod pmu;
mod rows;
pub mod trace_rows;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use parking_lot::Mutex;
use vmlab_hv_devices::apple::aes::{self, Aes};
use vmlab_hv_devices::apple::agx::late::{self, LATE_LOG, LateWrites};
use vmlab_hv_devices::apple::agx::vulkan::{Node as RenderNode, VulkanRenderer};
use vmlab_hv_devices::apple::agx::{self, Firmware, Sgx};
use vmlab_hv_devices::apple::aic::{self, Aic, AicRegisters};
use vmlab_hv_devices::apple::amcc::{self, AmccLock};
use vmlab_hv_devices::apple::ans::{self, Ans, AnsAsc, AnsNvme};
use vmlab_hv_devices::apple::asc::{self, Asc};
use vmlab_hv_devices::apple::atcphy::{self, AtcCore, Pipehandler, Usb2Phy};
use vmlab_hv_devices::apple::bootfb::{self, BootFramebuffer};
use vmlab_hv_devices::apple::cd321x::Cd321x;
use vmlab_hv_devices::apple::dart::{self, Dart};
use vmlab_hv_devices::apple::dockchannel::{self, DockChannelUart};
use vmlab_hv_devices::apple::i2c::{self, I2cController};
use vmlab_hv_devices::apple::iomfb::{self, lead::Lead};
use vmlab_hv_devices::apple::pinctrl::{self, Pinctrl};
use vmlab_hv_devices::apple::pmgr::{self, PowerManager};
use vmlab_hv_devices::apple::pmic::{self, Pmic};
use vmlab_hv_devices::apple::pmp;
use vmlab_hv_devices::apple::regfile::{self, Cpufreq, RegisterFile};
use vmlab_hv_devices::apple::s2r::{self, SystemSleep};
use vmlab_hv_devices::apple::sart::{self, Sart};
use vmlab_hv_devices::apple::sep::key_bags::KeyBags;
use vmlab_hv_devices::apple::sep::{self, Sep};
use vmlab_hv_devices::apple::smc::{self, Smc, Sram, SramWindow};
use vmlab_hv_devices::apple::spi::nor::Nor;
use vmlab_hv_devices::apple::spi::{self, SpiController};
use vmlab_hv_devices::apple::spmi::{self, SpmiController};
use vmlab_hv_devices::apple::uart::{self, S5lUart};
use vmlab_hv_devices::apple::wdt::{self, Watchdog};
use vmlab_hv_devices::audio::HostAudio;
use vmlab_hv_devices::nic::tg3::Tg3;
use vmlab_hv_devices::serial::{HostSocket, SerialOut};
use vmlab_hv_devices::usb::dwc3::Dwc3;
use vmlab_hv_devices::usb::net::{Connection, lan78xx::Lan78xx, smsc95xx::Smsc95xx};
use vmlab_hv_devices::usb::{
    Hub, Keyboard, PciIdentity, TABLET_PORT, TYPE_C_USB2_PORT, Tablet, UsbAudio, UsbDevice,
    XhciController,
};
use vmlab_hv_devices::virtio::block::Block;
use vmlab_hv_devices::virtio::mmio::{self, VirtioMmio};
use vmlab_hv_devices::virtio::net::{Net, NetConfig};
use vmlab_hv_devices::virtio::worker::QueueWorker;
use vmlab_hv_devices::{BusDevice, DeviceError, IrqLine, Resettable, Snapshot, VirtioDevice};
use vmlab_hv_firmware::apple::adt::{self, Node, cells64};
use vmlab_hv_firmware::apple::boot_args::{self, BootArgs};
use vmlab_hv_firmware::apple::boot_set;
use vmlab_hv_firmware::apple::macho;
use vmlab_hv_proto::control::ErrorCode;
use vmlab_hv_proto::machine::{
    Accel, AppleBoard, Arch, AudioDevice, Boot, ComPort, DiskBus, DisplayDevice, GpuMode, Machine,
    MachineDescription, Nic, NicAttachment, NicModel, PciAddress, RenderDevice,
};
use vmlab_hv_proto::sep_session::SepSession;
use vmlab_hv_tcg_aarch64::State;
use vmlab_hv_tcg_aarch64::exec::{Sharing, sharing_from_environment};
use vmlab_hv_tcg_aarch64::timer::Clock;

use crate::background::Background;
use crate::bus::{IoBus, MmioBus};
use crate::error::VmmError;
use crate::layout::MemLayout;
use crate::memory::GuestRam;
use crate::pci::PciRoot;
use crate::snapshot::{DeviceNode, DiskNode, ResetSnapshot, SnapshotRegistry};
use crate::vcpu::VcpuHost;
use crate::vcpu::emulated::{EmulatedVcpu, TimerLines};
use crate::vcpu::guest_bus::GuestBus;
use crate::virt::{Images, LateLine, MachineClock, Tee, Virt};
use crate::vm::{Vm, VmShared};
use cpu::{CoreFiq, Cores, FiqSource};

/// The map of the T8103, as far as cards Z1 and Z2 use it.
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
    /// The second serial port, `serial@235208000` of `t8103.dtsi`, which
    /// the trees of the T8103 boards enable: the agent's port (card Z15,
    /// N27).
    pub const UART2: u64 = 0x2_3520_8000;
    /// The AIC, `interrupt-controller@23b100000`.
    pub const AIC: u64 = 0x2_3b10_0000;
    /// The two ranges of `/arm-io/dockchannel-uart` on the M1 (card
    /// #1774, DQ3: DS6): the FIFO of channel 0 and the interrupt block.
    pub const DOCKCHANNEL: u64 = 0x2_3d12_8000;
    pub const DOCKCHANNEL_IRQ: u64 = 0x2_3d10_c000;
    /// The SEP's block, the first range of `/arm-io/sep` (card #2723). No
    /// open tree has the node: the address is the `reg` of the J274's
    /// tree as MC6g measured it on the filled tree (mark TR), and V4
    /// refuses a user's tree that says another.
    pub const SEP: u64 = 0x2_4240_0000;
    /// The first of the four interrupts of `/arm-io/sep`, 253 to 256 in
    /// the J274's tree (MC6g, "The node in the filled tree"): the
    /// mailbox's four (card #2814, mark D).
    pub const SEP_IRQ: usize = 253;
    /// The two power manager blocks, `power-management@23b700000` (with
    /// the CPU start block at +0x54000) and `power-management@23d280000`.
    pub const PMGR: u64 = 0x2_3b70_0000;
    pub const PMGR_MINI: u64 = 0x2_3d28_0000;
    /// The wake words of the AOP (card #3095), of the node
    /// `sleep-controller@23b700000` that `apple::s2r` names.
    pub const AOP_WAKE: u64 = 0x2_3d00_4000;
    /// The watchdog, `watchdog@23d2b0000`.
    pub const WDT: u64 = 0x2_3d2b_0000;
    /// The AES accelerator (card MC6y): the first `reg` of `/arm-io/aes`
    /// and its `interrupts` in the tree of the J274 (no open tree has the
    /// node), its DART, and its stream there, the `reg` of the tree's
    /// node `mapper-aes`.
    pub const AES: u64 = 0x2_3500_c000;
    pub const AES_IRQ: usize = 625;
    pub const AES_DART: &str = "dart-sio";
    pub const AES_STREAM: usize = 1;
    /// The DART of the power manager's coprocessor and the stream its
    /// RTKit writes its buffers through (card #2876, MS5d; F6 of MS5c,
    /// measured): the macOS kernel maps the PMP's buffers in the tables of
    /// stream 0 of `dart-pmp` and does not enable the stream in
    /// STREAMS_ENABLE, as for `dart-sio` (stop Y2 of MC6y).
    pub const PMP_DART: &str = "dart-pmp";
    pub const PMP_STREAM: usize = 0;
    /// The DART of the SEP and the stream of the buffers that the control
    /// endpoint sets up (card #3037, TR). It is enabled from power-on as that
    /// of `dart-pmp` is.
    pub const SEP_DART: &str = "dart-sep";
    pub const SEP_STREAM: usize = 0;
    /// The frequency control of the E and the P cluster, from the base that
    /// m1n1 uses (`src/cpufreq.c`); Linux's nodes are 0x20000 above.
    pub const CPUFREQ: [u64; 2] = [0x2_10e0_0000, 0x2_11e0_0000];
    /// The clock generator, `clock-controller@23b044000`.
    pub const NCO: u64 = 0x2_3b04_4000;
    pub const NCO_SIZE: u64 = 0x1_4000;
    /// The interrupts of the groups of `pinctrl_ap`, the first pin
    /// controller (card #1555): one per group, from this one.
    pub const PINCTRL_AP_IRQ: usize = 190;
    /// The pin of `pinctrl_ap` that both port controllers drive, level low
    /// (`t8103-jxxx.dtsi`).
    pub const HPM_PIN: u32 = 106;
    /// The four pin controllers, with their sizes. The first, `pinctrl_ap`,
    /// has the interrupts of its pins (card #1555); the others are register
    /// files.
    pub const PINCTRL: [(u64, u64); 4] = [
        (0x2_3c10_0000, 0x10_0000),
        (0x2_3d1f_0000, 0x4000),
        (0x2_3e82_0000, 0x4000),
        (0x2_4a82_0000, 0x4000),
    ];
    /// The CPU implementation registers of core 0 of each cluster, the
    /// distance between the cores and the size of a block, which the ADT
    /// names in `cpu-impl-reg`. Card #2755 (MC6t): the distance and the
    /// size are values of ours, read on the J293 (`cpu-impl-reg` of
    /// `/cpus/cpu0`, `cpu1` and `cpu4`): the kernel of macOS reads the
    /// property from the user's tree, so a core's block is where a real M1
    /// has it. Before, the cores were 0x1_0000 apart, which only the tree
    /// that vmlab-hv writes for m1n1 named.
    pub const CPU_IMPL: [u64; 2] = [0x2_1005_0000, 0x2_1105_0000];
    pub const CPU_IMPL_STRIDE: u64 = 0x10_0000;
    pub const CPU_IMPL_SIZE: u64 = 0x1_0000;
    /// The interrupts of the AIC (the Linux tree).
    pub const UART0_IRQ: usize = 605;
    pub const UART2_IRQ: usize = 607;
    pub const WDT_IRQ: usize = 338;
    /// Where the boot stage writes the ADT and the Mach-O, and how much
    /// room the ADT has.
    pub const ADT: u64 = RAM + (4 << 20);
    pub const ADT_MAX: u64 = 4 << 20;
    pub const IMAGE: u64 = RAM + (8 << 20);
    /// The virtio-mmio transports of card Z7 (K9): vmlab-hv's own addresses
    /// in `/arm-io` (V3 source 4), one 16K page each, above every device of
    /// `t8103.dtsi` (whose highest is the PCIe host at `0x6_9000_0000`).
    pub const VIRTIO: u64 = 0x7_0000_0000;
    pub const VIRTIO_STRIDE: u64 = 0x4000;
    /// m1n1 copies `/arm-io/virtio0` to `virtio15` and stops at the first
    /// that is missing (`dt_transfer_virtios`).
    pub const VIRTIO_COUNT: usize = 16;
    /// Their interrupts: the last 16 of the AIC's 896, which no node of
    /// `t8103.dtsi` uses (its highest is 704).
    pub const VIRTIO_IRQ: usize = 880;
    /// The ASC of the test coprocessor of card Z8 (K2, K3): vmlab-hv's own
    /// address above the virtio-mmio transports, its mailbox at +0x8000.
    /// No ADT node names it: only a test tree names it to Linux.
    pub const TEST_ASC: u64 = 0x7_1000_0000;
    /// The four interrupts of its mailbox, in the order of a Linux node:
    /// the four below the virtio-mmio transports', which no node of
    /// `t8103.dtsi` uses.
    pub const TEST_ASC_IRQ: usize = VIRTIO_IRQ - 4;
    /// The test DART of card Z9 and the virtio-mmio transport behind it:
    /// vmlab-hv's own addresses above the test coprocessor of Z8, and the
    /// two interrupts of the AIC below its four, which no node of
    /// `t8103.dtsi` uses.
    pub const TEST_DART: u64 = 0x7_1001_0000;
    pub const TEST_DART_IRQ: usize = TEST_ASC_IRQ - 2;
    pub const TEST_VIRTIO: u64 = 0x7_1001_4000;
    pub const TEST_VIRTIO_IRQ: usize = TEST_ASC_IRQ - 1;
    /// The five I2C controllers, `i2c@235010000` to `i2c@235020000`, and
    /// their interrupts (card Z13, N16).
    pub const I2C: u64 = 0x2_3501_0000;
    pub const I2C_STRIDE: u64 = 0x4000;
    pub const I2C_COUNT: usize = 5;
    pub const I2C_IRQ: usize = 627;
    /// The SPI controller of the NOR flash, `spi@235104000` of
    /// `t8103.dtsi` and `spi1` of the ADT, and its interrupt (card #2784,
    /// MC7b; W4 and HM2).
    pub const SPI1: u64 = 0x2_3510_4000;
    pub const SPI1_IRQ: usize = 615;
    /// The pin of `pinctrl_ap` that is the chip select of the flash: the
    /// pin that `function-spi_cs0` of the ADT's `spi1` names (HM2), which
    /// the macOS 13.5 driver lowers around each transfer (TR).
    pub const SPI1_CS_PIN: u32 = 45;
    /// The two pins of `pinctrl_ap` of each I2C bus (W4, `t8103.dtsi`,
    /// `i2c0_pins` to `i2c4_pins`): lines with a pull-up, which the macOS
    /// 13.5 driver reads as pins before its first transfer (card #2757, TR).
    pub const I2C_PINS: [[u32; 2]; I2C_COUNT] =
        [[192, 188], [201, 199], [163, 162], [73, 72], [135, 134]];
    /// The port controllers of the two type C ports on the first I2C bus,
    /// `usb-pd@38` and `usb-pd@3f` of `t8103-jxxx.dtsi`.
    pub const HPM: [u8; 2] = [0x38, 0x3f];
    /// The blocks of the type C PHY of each port that m1n1 writes (card
    /// Z13, N17): `usb2phy` and `pipehandler` of the nodes `phy@383000000`
    /// and `phy@503000000` of mainline's `t8103.dtsi` (W4 at `7cd8495c`).
    pub const USB2PHY: [u64; 2] = [0x3_82a9_0000, 0x5_02a9_0000];
    pub const PIPEHANDLER: [u64; 2] = [0x3_82a8_4000, 0x5_02a8_4000];
    pub const PHY_BLOCK: u64 = 0x4000;
    /// The other three blocks of each type C PHY, which mainline's
    /// `phy-apple-atc` drives (card #1529, Z14's F3): `core`, `lpdptx` and
    /// `axi2af` of the same nodes (W4 at `7cd8495c`).
    pub const ATC_CORE: [u64; 2] = [0x3_8300_0000, 0x5_0300_0000];
    pub const ATC_LPDPTX: [u64; 2] = [0x3_8305_0000, 0x5_0305_0000];
    pub const ATC_AXI2AF: [u64; 2] = [0x3_8000_0000, 0x5_0000_0000];
    /// The DWC3 controllers of the two type C ports (card Z14, N18): the
    /// `dwc3-core` block of `usb@382280000` and `usb@502280000` of
    /// mainline's `t8103.dtsi` (W4 at `7cd8495c`), and its `dwc3-apple`
    /// block, a register file since card #1529, where mainline's
    /// `dwc3-apple` writes its link timers.
    pub const DWC3: [u64; 2] = [0x3_8228_0000, 0x5_0228_0000];
    pub const DWC3_SIZE: u64 = 0xcd00;
    pub const DWC3_APPLE: u64 = 0xcd00;
    pub const DWC3_APPLE_SIZE: u64 = 0x3200;
    pub const DWC3_IRQ: [usize; 2] = [777, 857];
    /// The interrupters of each controller with a line: the node
    /// `usb-drd<n>` of the J293's tree has four interrupts, the lines
    /// from `DWC3_IRQ[n]` on. Mainline's node names the first alone.
    pub const DWC3_INTERRUPTERS: usize = 4;
    /// The two DARTs of each controller, `dwc3_<n>_dart_0` and
    /// `dwc3_<n>_dart_1`, which share one AIC interrupt. The ADT names the
    /// first for m1n1 (Z13).
    pub const DWC3_DART: [u64; 2] = [0x3_82f0_0000, 0x5_02f0_0000];
    pub const DWC3_DART_1: [u64; 2] = [0x3_82f8_0000, 0x5_02f8_0000];
    pub const DWC3_DART_IRQ: [usize; 2] = [781, 861];
    pub const DART_SIZE: u64 = 0x4000;
    /// The SPMI controller with the PMIC on its bus, `spmi@23d0d9300`
    /// (card Z12, N14).
    pub const SPMI: u64 = 0x2_3d0d_9300;
    /// The two other SPMI controllers of the M1, `nub-spmi1` and
    /// `aop-spmi1` of the ADT, with no slave that answers (card #2738,
    /// MC6p): the first `reg` of each node (HM2).
    pub const NUB_SPMI1: u64 = 0x2_3d0e_1300;
    pub const AOP_SPMI1: u64 = 0x2_4a82_9300;
    /// The second `reg` block of each of the three nodes, in the order
    /// `nub-spmi`, `nub-spmi1`, `aop-spmi1` (card #2778, MC6z; HM2): a
    /// second queue that holds nothing (`spmi::SecondQueue`).
    pub const SPMI_QUEUE2: [u64; 3] = [0x2_3d0d_8e00, 0x2_3d0e_0e00, 0x2_4a82_8e00];
    /// The AIC line of each controller: the second entry of `interrupts`
    /// of its node (T1, the SPMI page; HM2 for the numbers).
    pub const SPMI_IRQ: usize = 343;
    pub const NUB_SPMI1_IRQ: usize = 353;
    pub const AOP_SPMI1_IRQ: usize = 319;
    /// The SMC (card Z12, N15): its ASC, `smc@23e400000`, with its
    /// mailbox at +0x8000 (`mbox@23e408000`) on AIC IRQs 400 to 403, and
    /// its SRAM, the second `reg` of the SMC's node in our own tree (a
    /// region of the map only, not of the real tree's node: MC2, D2).
    pub const SMC: u64 = 0x2_3e40_0000;
    pub const SMC_IRQ: usize = 400;
    pub const SMC_SRAM: u64 = 0x2_3fe0_0000;
    /// The power manager's coprocessor (card #2802, GPU YC3, stop G1):
    /// its ASC at the first `reg` of `/arm-io/pmp` in the J274's tree of
    /// 13.5, with its mailbox at +0x8000, on AIC IRQs 511 to 514. The tree
    /// lists the four as 512, 511, 514, 513; the 13.5 kernel boots RTKit
    /// with them in a row from the lowest, in the mailbox's order of
    /// `mailbox.rs`, and polls the receive control without end with them
    /// in the tree's order (mark TR). Only under a macOS kernel collection.
    pub const PMP: u64 = 0x2_3bc0_0000;
    pub const PMP_MBOX_IRQ: usize = 511;
    /// The PMP's SRAM (card #2871): the third `reg` of `/arm-io/pmp` in the
    /// J274's tree of 13.5, 512 KiB, 2 MiB below the power manager. The
    /// page that the firmware's `Configure_Ack` names is in it (T12 of
    /// MC6-REPORT.md). Only under a macOS kernel collection.
    pub const PMP_SRAM: u64 = 0x2_3b50_0000;
    /// The ANS2 of card Z11 (K5): the ASC of its coprocessor
    /// (`nvme@27bcc0000`'s `ans`, with `mbox@277408000` at +0x8000), its
    /// NVMe block, and their interrupts: the four of the mailbox and the
    /// controller's one.
    pub const ANS_ASC: u64 = 0x2_7740_0000;
    pub const ANS_MBOX_IRQ: usize = 583;
    pub const ANS_NVME: u64 = 0x2_7bcc_0000;
    pub const ANS_IRQ: usize = 590;
    /// The SART in front of the coprocessor, `iommu@27bc50000` (K4).
    pub const SART: u64 = 0x2_7bc5_0000;
    /// The GPU of card GZ2 (GS1-GPU.md, GF3): `gpu@206400000`'s `asc`,
    /// with its mailbox `mbox@206408000` at +0x8000 on AIC IRQs 575 to
    /// 578, and its `sgx`.
    pub const GPU_ASC: u64 = 0x2_0640_0000;
    pub const GPU_MBOX_IRQ: usize = 575;
    pub const SGX: u64 = 0x2_0400_0000;
    /// The SEP firmware's range that the ADT's `/chosen/memory-map` names
    /// (card Z16): vmlab-hv's own place in RAM below the ADT, 16 KiB of
    /// zeros. No SEP runs (X4); m1n1's chainloader copies the range to the
    /// next stage and stops without it, and m1n1 reserves it in the Linux
    /// tree when that names a SEP.
    pub const SEPFW: u64 = RAM + (2 << 20);
    pub const SEPFW_SIZE: u64 = 0x4000;
    /// The PCIe host (card Z21, N24): `pcie@690000000` of `t8103.dtsi`,
    /// its ECAM (`config`), its core block (`rc`) and its three port
    /// blocks with their interrupts, and the DART in front of each port
    /// (`pcie0_dart_<n>`) with its interrupt.
    pub const APCIE_CONFIG: u64 = 0x6_9000_0000;
    pub const APCIE_RC: u64 = 0x6_8000_0000;
    pub const APCIE_PORT: [u64; 3] = [0x6_8100_0000, 0x6_8200_0000, 0x6_8300_0000];
    pub const APCIE_PORT_IRQ: [usize; 3] = [695, 698, 701];
    pub const APCIE_DART: [u64; 3] = [0x6_8100_8000, 0x6_8200_8000, 0x6_8300_8000];
    pub const APCIE_DART_IRQ: [usize; 3] = [696, 699, 702];
    /// The blocks that only m1n1 names (W2, `src/pcie.c`): the PHY, the
    /// PHY IP and each port's PHY inside the core block, each port's LTSSM
    /// block, and the AXI block (vmlab-hv's own size, a register file).
    pub const APCIE_PHY: u64 = APCIE_RC + 0x8_0000;
    pub const APCIE_PHY_IP: u64 = APCIE_RC + 0xc_0000;
    pub const APCIE_PORT_PHY: [u64; 3] = [0x6_8008_4000, 0x6_8008_8000, 0x6_8008_c000];
    pub const APCIE_LTSSM: [u64; 3] = [0x6_8101_0000, 0x6_8201_0000, 0x6_8301_0000];
    pub const APCIE_AXI: u64 = 0x6_8c00_0000;
    pub const APCIE_AXI_SIZE: u64 = 0x4000;
    /// The windows of the tree's `ranges`: 64-bit prefetchable memory at
    /// the same PCI address, and 32-bit memory at PCI 0xc000_0000.
    pub const APCIE_MMIO64: u64 = 0x6_a000_0000;
    pub const APCIE_MMIO64_SIZE: u64 = 0x2000_0000;
    pub const APCIE_MMIO32: u64 = 0x6_c000_0000;
    pub const APCIE_MMIO32_SIZE: u64 = 0x4000_0000;
    pub const APCIE_MMIO32_PCI: u64 = 0xc000_0000;
    /// The port of the Broadcom function, `port02` of the J274's tree.
    pub const APCIE_ETHERNET_PORT: usize = 2;
    /// The port with the xHCI of the USB-A sockets behind it (card #2778,
    /// MC6z): `pci-bridge1` of the ADT has the child `pcie-xhci`, and
    /// Linux's `t8103-j274.dts` the same at `port01`.
    pub const APCIE_XHCI_PORT: usize = 1;
    /// The display coprocessor (card Z24, I4): its ASC, `dcp@231c00000` of
    /// the fork's `t8103.dtsi` (W5), with its mailbox at +0x8000
    /// (`mbox@231c08000`) on AIC IRQs 427 to 430.
    pub const DCP: u64 = 0x2_31c0_0000;
    pub const DCP_IRQ: usize = 427;
    /// The display's two DARTs (I9): `dcp_dart`, in front of the DCP, and
    /// `disp0_dart`, in front of the display pipe, on one AIC interrupt.
    pub const DCP_DART: u64 = 0x2_3130_c000;
    pub const DISP0_DART: u64 = 0x2_3130_4000;
    pub const DISP_DART_IRQ: usize = 445;
    /// The second display coprocessor (phase macos-m1, card YC3 of MC16,
    /// YD7): `dcp@271c00000` of the fork's `t8103.dtsi` (W5), named
    /// `dcpext` in the ADT, with its mailbox at +0x8000 on AIC IRQs 466 to
    /// 469. It serves the type C ports, and no display is connected. Its
    /// two DARTs are those of the external display below.
    pub const DCPEXT: u64 = 0x2_71c0_0000;
    pub const DCPEXT_IRQ: usize = 466;
    /// The two DARTs of the external display (card #2757, MC6v):
    /// `dart-dispext0` and `dart-dcpext` of the J274's tree, on one AIC
    /// interrupt. The addresses are the first `reg` of the two nodes, and
    /// the interrupt is **read on the J293** (`interrupts` of both nodes).
    pub const DISPEXT0_DART: u64 = 0x2_7130_4000;
    pub const DCPEXT_DART: u64 = 0x2_7130_c000;
    pub const DISPEXT_DART_IRQ: usize = 481;
    /// The DARTs of the T8103 whose master this machine does not have
    /// (card #2757, MC6v): the name of the node, each register block of the
    /// kind `DART` in its `reg`, and its AIC interrupt. **Read on the
    /// J293** (`reg`, `instance` and `interrupts` of each DART's node, the
    /// tree of the same chip): the 13.5 file of the J274 has the same
    /// nodes, and lacks the J293's `dart-dispdfr`, which is not here. A
    /// block of the kind `SMMU` or `DAPF` has no model.
    pub const IDLE_DARTS: [(&str, &[u64], usize); 14] = [
        ("dart-apciec0", &[0x3_a100_8000], 771),
        ("dart-acio0", &[0x3_81a8_0000], 810),
        ("dart-apciec1", &[0x5_2100_8000], 851),
        ("dart-acio1", &[0x5_01a8_0000], 890),
        ("dart-aop", &[0x2_4a80_8000], 300),
        ("dart-pmp", &[0x2_3b30_0000], 515),
        ("dart-sep", &[0x2_412c_0000], 259),
        ("dart-sio", &[0x2_3500_4000], 635),
        ("dart-scaler", &[0x2_6320_0000], 600),
        ("dart-jpeg0", &[0x2_6500_4000], 592),
        ("dart-jpeg1", &[0x2_6500_c000], 595),
        ("dart-ave", &[0x2_6704_0000, 0x2_6703_0000], 557),
        ("dart-avd", &[0x2_6901_0000], 547),
        (
            "dart-ane",
            &[0x2_6b80_0000, 0x2_6b81_0000, 0x2_6b82_0000],
            417,
        ),
    ];
    /// The PCIe hosts of the two type C ports (card #2768, MC6w): the name
    /// of the node, its ECAM (the first `reg`) and its port's register
    /// block (the third). **Read on the J293**; the 13.5 file of the J274
    /// has the same blocks. Nothing is behind either port.
    pub const IDLE_PCIEC: [(&str, u64, u64); 2] = [
        ("apciec0", 0x3_b000_0000, 0x3_a100_0000),
        ("apciec1", 0x5_3000_0000, 0x5_2100_0000),
    ];
    /// The idle DARTs whose PARAMS1 says access region protection (card
    /// #2768, MC6w): the tree's `dart-options` of the two asks for it, as
    /// on the DARTs of the PCIe ports (card #2757), and the 13.5 kernel
    /// compares the two. Card #2775 adds `dart-acio0` and `dart-acio1`,
    /// whose `dart-options` has the same bit (bit 1 of the word, by the
    /// DARTs that the kernel has compared so far), as have the two DARTs
    /// of each type C port's USB controller.
    pub const IDLE_DART_PROTECTED: [&str; 4] =
        ["dart-apciec0", "dart-apciec1", "dart-acio0", "dart-acio1"];
    /// The idle DARTs with an address filter (card #2768, MC6w): the name
    /// of the node and the count of slices that PARAMS2 of its first block
    /// says. The count is the entries of `filter-data-instance-0` of the
    /// node in the 13.5 tree of the J274 (24 bytes each, the form of
    /// m1n1's `src/dapf.c`), the least that the kernel accepts. The
    /// maximum of the real DART is in no text read (ours).
    pub const IDLE_DART_FILTER_SLICES: [(&str, u8); 3] =
        [("dart-aop", 9), ("dart-ave", 1), ("dart-ane", 3)];
    /// The register block of the kind `SMMU` of a node of idle DARTs that
    /// the 13.5 kernel reads (card #2775, MC6x): the name of the node and
    /// the block, the third `reg` of `dart-ave`. **Read on the J293**
    /// (`reg` and `instance` of the node); the 13.5 file of the J274 has
    /// the same.
    pub const IDLE_SMMU: [(&str, u64); 1] = [("dart-ave", 0x2_6702_0000)];
    /// The page of a CPU's block that the entry `CPMU` of
    /// `pmap-io-ranges` names, below the CPU's implementation registers
    /// (read on the J293).
    pub const CPU_PMU_BELOW_IMPL: u64 = 0x2_0000;
}

/// The power states of `pmgr` that the ADT's power manager tables name for
/// m1n1 (card Z13): a number of vmlab-hv's own, the offset of the state in
/// `pmgr` (the nodes of `t8103-pmgr.dtsi`, W4), its parents by number, and
/// its name.
const PMGR_DEVICES: [(u16, u32, [u16; 2], &str); 11] = [
    (1, 0x1c0, [0, 0], "SIO_BUSIF"),
    (2, 0x1c8, [1, 0], "SIO"),
    (3, 0x1f0, [2, 0], "I2C0"),
    (4, 0x88, [0, 0], "ATC0_USB_AON"),
    (5, 0x420, [0, 0], "ATC0_COMMON"),
    (6, 0x98, [4, 5], "ATC0_USB"),
    (7, 0x90, [0, 0], "ATC1_USB_AON"),
    (8, 0x448, [0, 0], "ATC1_COMMON"),
    (9, 0xa0, [7, 8], "ATC1_USB"),
    // The PCIe host (card Z21): `ps_apcie` and `ps_apcie_gp`.
    (10, 0x348, [0, 0], "APCIE"),
    (11, 0x3e8, [10, 0], "APCIE_GP"),
];
/// The power state of the GPU (card GZ2): `ps_gfx` at 0x3f8 of
/// `t8103-pmgr.dtsi`, which m1n1 turns on by the `clock-gates` of
/// `/arm-io/sgx` before it reads the core mask (`src/kboot_gpu.c`). In the
/// table only with the GPU, so the ADT without one is as before.
const PMGR_GFX_DEVICE: (u16, u32, [u16; 2], &str) = (12, 0x3f8, [0, 0], "GFX");
const PMGR_GFX: u32 = 12;
/// The numbers of the power states of the first I2C controller and of
/// each type C port.
const PMGR_I2C0: u32 = 3;
const PMGR_ATC_USB: [u32; 2] = [6, 9];
/// The power state of the PCIe host, which m1n1 turns on by `clock-gates`.
const PMGR_APCIE_GP: u32 = 11;

/// The power manager's `devices` table in the form that m1n1 reads
/// (`struct pmgr_device` of `src/pmgr.c`, 48 bytes each): the 16-bit number
/// at +26, its two parents at +4, the state at `addr_offset` (+10) in steps
/// of 8 from the base that the first triple of `ps-regs` (+11) gives, and
/// the name at +32. The first byte of a number (+3) is 0 in every entry,
/// so m1n1 takes the numbers as 16 bits.
fn pmgr_devices(gpu: bool) -> Vec<u8> {
    let mut table = Vec::new();
    let gfx = gpu.then_some(PMGR_GFX_DEVICE);
    for (id, offset, parents, name) in PMGR_DEVICES.into_iter().chain(gfx) {
        let mut entry = [0u8; 48];
        entry[4..6].copy_from_slice(&parents[0].to_le_bytes());
        entry[6..8].copy_from_slice(&parents[1].to_le_bytes());
        entry[10] = (offset >> 3) as u8;
        entry[11] = 0;
        entry[26..28].copy_from_slice(&id.to_le_bytes());
        entry[32..32 + name.len()].copy_from_slice(name.as_bytes());
        table.extend_from_slice(&entry);
    }
    table
}

/// The stream of the test DART that the test device is on.
pub const TEST_STREAM: usize = 0;
/// The stream of a DWC3's first DART that its xHCI core does DMA through:
/// `iommus = <&dwc3_<n>_dart_0 0>, <&dwc3_<n>_dart_1 1>` in the Linux
/// tree. The second DART's stream 1 has no device behind it (mark D: no
/// open text says what reaches RAM through it).
pub const DWC3_STREAM: usize = 0;
/// The stream of a DWC3's second DART that its xHCI core does DMA through
/// under a macOS kernel collection (phase macos-m1, MC7d): the `reg` of
/// the one mapper below the tree's `dart-usb<n>`, which `usb-drd<n>` names
/// as its `iommu-parent` (a structural number of the user's tree, the
/// same that m1n1's `src/usb.c` reads there, W2), on the second of the
/// node's two DARTs, which m1n1 takes for its own USB (`dart_init_adt`
/// with instance 1). Linux programs stream 0 of the first DART and stream
/// 1 of the second alike, so the m1n1 path's [`DWC3_STREAM`] holds there.
pub const DWC3_MACOS_STREAM: usize = 1;

/// How long a root port of a type C port's xHCI drives a reset under a
/// macOS kernel collection (phase macos-m1, MC7e): TDRSTR of a root port,
/// USB 2.0 7.1.7.5. The m1n1 path keeps a reset that completes inside the
/// write.
pub const ROOT_PORT_RESET: std::time::Duration = std::time::Duration::from_millis(50);

/// The DMA of an xHCI core or of the Broadcom function through a DART that
/// the macOS kernel sets up:
/// the tables are walked at each access, because that kernel maps a
/// buffer and invalidates nothing (MC6y, Y2). A page that does not
/// translate is in the DART's error register.
struct DartBus {
    dart: Arc<Mutex<Dart>>,
    stream: usize,
}

impl vmlab_hv_devices::usb::BusMemory for DartBus {
    fn read(&self, address: u64, bytes: &mut [u8]) -> bool {
        self.dart.lock().dma_read(self.stream, address, bytes)
    }

    fn write(&self, address: u64, bytes: &[u8]) -> bool {
        self.dart.lock().dma_write(self.stream, address, bytes)
    }
}
/// The size of the test device's disk.
pub const TEST_DISK_SIZE: usize = 1 << 20;

/// The test device and the snapshot registry share this disk's contents.
#[derive(Clone)]
struct TestDisk(Arc<Mutex<Vec<u8>>>);

impl TestDisk {
    fn range(offset: u64, len: usize) -> vmlab_disk::Result<std::ops::Range<usize>> {
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        match start.checked_add(len) {
            Some(end) if end <= TEST_DISK_SIZE => Ok(start..end),
            _ => Err(vmlab_disk::Error::Unsupported(
                "an access past the end of the test disk".into(),
            )),
        }
    }
}

impl vmlab_disk::DiskImage for TestDisk {
    fn size(&self) -> u64 {
        TEST_DISK_SIZE as u64
    }

    fn read_only(&self) -> bool {
        false
    }

    fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> vmlab_disk::Result<()> {
        let range = Self::range(offset, buf.len())?;
        buf.copy_from_slice(&self.0.lock()[range]);
        Ok(())
    }

    fn write_at(&mut self, offset: u64, buf: &[u8]) -> vmlab_disk::Result<()> {
        let range = Self::range(offset, buf.len())?;
        self.0.lock()[range].copy_from_slice(buf);
        Ok(())
    }

    fn flush(&mut self) -> vmlab_disk::Result<()> {
        Ok(())
    }

    fn discard(&mut self, offset: u64, len: u64) -> vmlab_disk::Result<()> {
        let len = usize::try_from(len).unwrap_or(usize::MAX);
        let range = Self::range(offset, len)?;
        self.0.lock()[range].fill(0);
        Ok(())
    }

    fn snapshots(&self) -> vmlab_disk::Result<Vec<vmlab_disk::SnapshotInfo>> {
        Ok(Vec::new())
    }

    fn snapshot_create(&mut self, _: &str, _: u64, _: u64) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported(
            "the test disk has no snapshots".into(),
        ))
    }

    fn snapshot_apply(&mut self, _: &str) -> vmlab_disk::Result<vmlab_disk::SnapshotInfo> {
        Err(vmlab_disk::Error::Unsupported(
            "the test disk has no snapshots".into(),
        ))
    }

    fn snapshot_delete(&mut self, _: &str) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported(
            "the test disk has no snapshots".into(),
        ))
    }

    fn write_vmstate(&mut self, _: u64, _: &[u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported(
            "the test disk has no snapshots".into(),
        ))
    }

    fn read_vmstate(&mut self, _: u64, _: &mut [u8]) -> vmlab_disk::Result<()> {
        Err(vmlab_disk::Error::Unsupported(
            "the test disk has no snapshots".into(),
        ))
    }
}

impl Snapshot for TestDisk {
    fn state_id(&self) -> String {
        "apple/dart-test-disk".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        Ok(self.0.lock().clone())
    }

    fn restore_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        if state.len() != TEST_DISK_SIZE {
            return Err(DeviceError::State(format!(
                "expected {TEST_DISK_SIZE} bytes, got {}",
                state.len()
            )));
        }
        self.0.lock().copy_from_slice(state);
        Ok(())
    }
}

/// The place and the interrupt of virtio-mmio transport `slot`.
pub fn virtio_slot(slot: usize) -> (u64, usize) {
    (
        map::VIRTIO + slot as u64 * map::VIRTIO_STRIDE,
        map::VIRTIO_IRQ + slot,
    )
}

/// The RAM sizes of a Mac mini M1 (H1).
pub const RAM_MIB: [u64; 2] = [8192, 16384];

/// What `CNTFRQ_EL0` reads: the 24 MHz reference of Apple silicon (W1).
pub const COUNTER_FREQUENCY: u64 = 24_000_000;

/// The code region of the JIT of each `apple-m1` CPU, twice
/// `REGION_BYTES`. A boot of macOS runs about 540 MB of distinct code on
/// each busy vCPU in its first 95 s, and with 256 MiB half of the blocks
/// that were compiled from 60 to 75 s had been compiled before (card #2980).
/// The region takes host memory only where code was written, so this costs
/// up to 256 MiB more for each vCPU, and only once the guest ran that much.
pub const M1_CODE_BYTES: usize = 512 << 20;

/// A page of the M1: the boot stage aligns what it places to it.
const PAGE: u64 = 0x4000;

/// The log target of [`Peripherals::touched`].
const TOUCH: &str = "vmlab_hv_vmm::apple::touch";

/// The framebuffer that the boot stage hands over in the video record of
/// the boot arguments (B4; card Z17 gives it a scan-out, N23). m1n1 v1.9.9 draws its
/// logo and its console into it whatever the board, and faults with none
/// (finding of card Z1, U1). Its size is vmlab-hv's own: 1024 by 768 at 32
/// bits, at the top of RAM, outside `mem_size`, as a real machine keeps
/// its framebuffer out of the memory it hands on.
pub const FB_WIDTH: u64 = 1024;
pub const FB_HEIGHT: u64 = 768;
pub const FB_DEPTH: u64 = 32;
pub const FB_STRIDE: u64 = FB_WIDTH * 4;
const FB_SIZE: u64 = (FB_STRIDE * FB_HEIGHT).next_multiple_of(PAGE);

/// Where the boot framebuffer is in RAM of `ram` bytes: its top
/// [`FB_SIZE`] bytes.
pub fn framebuffer_base(ram: u64) -> Option<u64> {
    (map::RAM + ram).checked_sub(FB_SIZE)
}

/// The size of the panic region of a macOS boot (V3o, card DQ2), which
/// `/pram` `reg` names and `/chosen` `embedded-panic-log-size` gives the
/// kernel as the most it writes there. vmlab-hv's own value: four of the
/// kernel's 16 KiB pages, room for the header, the panic string, the
/// backtraces of eight CPUs and the list of loaded kernel extensions that
/// a macOS panic log appends, taken from the top of RAM so that it costs
/// the kernel 64 KiB of its memory.
pub const PANIC_SIZE: u64 = 4 * PAGE;

/// Where the panic region is in RAM of `ram` bytes: the [`PANIC_SIZE`]
/// bytes right below the framebuffer, outside `mem_size`, as iBoot keeps
/// its panic region out of the memory it hands on.
pub fn panic_base(ram: u64) -> Option<u64> {
    framebuffer_base(ram)?
        .checked_sub(PANIC_SIZE)
        .filter(|base| *base >= map::RAM)
}

/// Whether the machine has the GPU of card GZ2: a display with `gpu =
/// "agx"`.
pub fn has_agx(desc: &MachineDescription) -> bool {
    desc.display
        .as_ref()
        .is_some_and(|display| display.gpu == Some(GpuMode::Agx))
}

/// Whether the machine has the GPU's `sgx` and the coprocessor behind
/// `gfx-asc`: with `gpu = "agx"`, and under every macOS kernel collection
/// (GPU YC4b, card #2829, stop G7). The user's tree has both nodes
/// whatever the description says, the fills of V3w and V3ae name the
/// regions and write `pre-loaded` on the coprocessor's nub from the boot
/// stage's own memory, and since the power manager's coprocessor answers
/// (card #2802) Apple's GPU driver goes on to start the GPU's. Without a
/// device there, RTBuddy of the 13.5 kernel waits 20 s for its first
/// message and panics (measured, mark TR: MS7-REPORT.md, "GPU YC4b").
/// Without `gpu = "agx"` the firmware has the renderer that draws
/// nothing, and no host device is opened.
pub fn has_gpu_coprocessor(desc: &MachineDescription) -> bool {
    has_agx(desc) || matches!(desc.boot, Boot::AppleKernelCollection { .. })
}

/// The room of the three UAT regions of the GPU (GF2): a page each, the
/// sizes of vmlab-hv's own (V3) that hold what the driver needs: the
/// handoff structure, the first table of the kernel's half, and the
/// context table of 64 pairs.
pub const GPU_REGIONS_SIZE: u64 = 3 * PAGE;

/// Where the GPU's UAT regions are in RAM of `ram` bytes: below the
/// display memory of card Z24, outside `mem_size`, where iBoot keeps them
/// out of the memory it hands on. m1n1 names them in the Linux tree's
/// reserved memory and adds them to its RAM map (`dt_set_gpu`,
/// `dt_set_memory`).
pub fn gpu_regions(ram: u64) -> Option<agx::Regions> {
    let base = DisplayMemory::of(ram)?
        .tables
        .checked_sub(GPU_REGIONS_SIZE)?;
    if base < map::RAM {
        return None;
    }
    Some(agx::Regions {
        handoff: base,
        pagetables: base + PAGE,
        ttbs: base + 2 * PAGE,
    })
}

/// The GPU's UAT regions of the machine `desc` in RAM of `ram` bytes: under
/// a macOS kernel collection the regions that the boot stage keeps for
/// that kernel ([`IbootMemory`], GPU YC2, card #2765), which the fills of
/// V3w name in the user's tree, and else those of [`gpu_regions`].
pub fn agx_regions(desc: &MachineDescription, ram: u64) -> Option<agx::Regions> {
    match desc.boot {
        Boot::AppleKernelCollection { .. } => Some(IbootMemory::of(ram)?.agx_regions()),
        _ => gpu_regions(ram),
    }
}

/// The GPU's operating points in the ADT's `perf-states` (GF2): each a
/// frequency in Hz and a voltage in mV, of vmlab-hv's own (V3). m1n1 needs
/// seven in one table on the T8103 and writes them into the Linux tree's
/// `opp-table-gpu` with the power it computes from them. None is measured
/// on a chip.
pub const GPU_PERF_STATES: [(u32, u32); 7] = [
    (0, 400),
    (400_000_000, 600),
    (525_000_000, 640),
    (700_000_000, 690),
    (900_000_000, 780),
    (1_100_000_000, 860),
    (1_250_000_000, 930),
];

/// `/arm-io/sgx` as m1n1 reads it (`src/kboot_gpu.c`): its `reg`, its
/// power state, the operating points, and the three regions as the
/// `-base` and `-size` of each, which m1n1 turns into the Linux tree's
/// `uat-handoff`, `uat-pagetables` and `uat-ttbs`.
fn sgx_node(regions: agx::Regions) -> Node {
    let states: Vec<u8> = GPU_PERF_STATES
        .iter()
        .flat_map(|(freq, volt)| freq.to_le_bytes().into_iter().chain(volt.to_le_bytes()))
        .collect();
    Node::new("sgx")
        .cells("reg", &arm_io_reg(map::SGX, agx::SGX_SIZE))
        .u32("clock-gates", PMGR_GFX)
        .u32("perf-state-count", GPU_PERF_STATES.len() as u32)
        .u32("perf-state-table-count", 1)
        .bytes("perf-states", &states)
        .bytes("perf-states-sram", &states)
        .u64("gfx-handoff-base", regions.handoff)
        .u64("gfx-handoff-size", PAGE)
        .u64("gfx-shared-region-base", regions.pagetables)
        .u64("gfx-shared-region-size", PAGE)
        .u64("gpu-region-base", regions.ttbs)
        .u64("gpu-region-size", PAGE)
}

/// The carveouts of iBoot's display memory that m1n1 v1.9.9 reads for the
/// T8103 (card Z24, I10; `disp_reserved_regions_t8103` of `src/kboot.c`):
/// the number of the region in `/chosen/carveout-memory-map`, and the
/// streams of [`DISPLAY_STREAMS`] that map it: `dcp_dart`'s 0, `disp0_dart`'s
/// 0 and `disp0_dart`'s 4 (the PIO DMA). One 16K page each: the sizes are
/// vmlab-hv's own (V3 source 4), and the regions hold nothing for a DCP of
/// Rust (I8).
pub const CARVEOUTS: [(u32, [bool; 3]); 4] = [
    (50, [true, false, false]),
    (57, [true, false, false]),
    (94, [true, true, false]),
    (95, [true, false, true]),
];
/// The size of each carveout.
pub const CARVEOUT_SIZE: u64 = PAGE;
/// The streams that the boot stage leaves translating (I9): the DART and
/// the stream that the Linux tree's `iommus` names for the DCP, the
/// display subsystem and its PIO DMA.
pub const DISPLAY_STREAMS: [(u64, usize); 3] = [
    (map::DCP_DART, 0),
    (map::DISP0_DART, 0),
    (map::DISP0_DART, 4),
];
/// The streams that map the boot framebuffer, `/vram`: m1n1's
/// `disp_reserved_regions_vram` maps it in the DCP's and the display's.
const VRAM_STREAMS: [bool; 3] = [true, true, false];
/// The bus address of the first carveout in each stream; the carveouts and
/// the framebuffer follow at the distances they have in RAM, so that one
/// region has one bus address in every stream that maps it, as m1n1 wants
/// for the framebuffer (`src/display.c`). vmlab-hv's own value (V3 source
/// 4): the second 32 MiB of the 32-bit window of the tree's `iommus`, one
/// second-level table, away from the last entry of either table, which
/// m1n1's `dart_search` does not read.
pub const DISPLAY_IOVA: u64 = 0x200_0000;

/// What the boot stage puts below the framebuffer for the display (card
/// Z24, I10): a value (ADR-0003).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayMemory {
    /// The first byte the boot stage keeps: the end of `mem_size`. The
    /// tables of [`DISPLAY_STREAMS`] start here, a first-level and a
    /// second-level table of 16K for each, in that order.
    pub tables: u64,
    /// Each carveout: its region number, its address and its size.
    pub carveouts: Vec<(u32, u64, u64)>,
    /// The boot framebuffer, `/vram`.
    pub vram: (u64, u64),
}

impl DisplayMemory {
    /// The display memory of RAM of `ram` bytes, below its framebuffer.
    pub fn of(ram: u64) -> Option<Self> {
        let vram = framebuffer_base(ram)?;
        let first = vram.checked_sub(CARVEOUTS.len() as u64 * CARVEOUT_SIZE)?;
        let tables = first.checked_sub(2 * DISPLAY_STREAMS.len() as u64 * PAGE)?;
        if tables < map::RAM {
            return None;
        }
        let carveouts = CARVEOUTS
            .iter()
            .enumerate()
            .map(|(n, (id, _))| (*id, first + n as u64 * CARVEOUT_SIZE, CARVEOUT_SIZE))
            .collect();
        Some(Self {
            tables,
            carveouts,
            vram: (vram, FB_SIZE),
        })
    }

    /// The bus address of `address`, in every stream that maps it.
    pub fn iova(&self, address: u64) -> u64 {
        DISPLAY_IOVA + (address - self.carveouts[0].1)
    }

    /// The first-level table of stream `n` of [`DISPLAY_STREAMS`].
    pub fn l1(&self, n: usize) -> u64 {
        self.tables + 2 * n as u64 * PAGE
    }

    /// The regions that stream `n` maps: each with its address and size.
    pub fn regions(&self, n: usize) -> Vec<(u64, u64)> {
        let mut regions: Vec<(u64, u64)> = CARVEOUTS
            .iter()
            .zip(&self.carveouts)
            .filter(|((_, streams), _)| streams[n])
            .map(|(_, (_, address, size))| (*address, *size))
            .collect();
        if VRAM_STREAMS[n] {
            regions.push(self.vram);
        }
        regions
    }

    /// The tables as the boot stage writes them: for each stream a
    /// first-level table whose entry for [`DISPLAY_IOVA`] points at the
    /// second-level table after it, which maps each page of the stream's
    /// regions at its bus address, readable and writable (`dart::pte`).
    pub fn loads(&self) -> Vec<(u64, Vec<u8>)> {
        let mut loads = Vec::new();
        for n in 0..DISPLAY_STREAMS.len() {
            let (l1, l2) = (self.l1(n), self.l1(n) + PAGE);
            let mut first = vec![0u8; PAGE as usize];
            let mut second = vec![0u8; PAGE as usize];
            let (index, _) = dart::indices(DISPLAY_IOVA);
            first[index * 8..index * 8 + 8].copy_from_slice(&dart::pte(l2).to_le_bytes());
            for (address, size) in self.regions(n) {
                for page in (address..address + size).step_by(PAGE as usize) {
                    let (_, entry) = dart::indices(self.iova(page));
                    second[entry * 8..entry * 8 + 8]
                        .copy_from_slice(&dart::pte(page).to_le_bytes());
                }
            }
            loads.push((l1, first));
            loads.push((l2, second));
        }
        loads
    }
}

/// The streams of the display's four DARTs for which iBoot keeps a region
/// of page tables, as a macOS kernel finds them (card #2757, MC6v): the
/// DART, the path of its node, the stream and the pages of the region.
/// **Read on the J293** (`pt-region-<n>` of the four nodes): which node
/// has which stream, and 10 pages for a stream 0 and 2 for a stream 4.
/// The order is the order of the six `CARV` entries of the J293's
/// `pmap-io-ranges`.
pub const TABLE_REGIONS: [(u64, &str, usize, u64); 6] = [
    (map::DCP_DART, "/arm-io/dart-dcp", 0, 10),
    (map::DISP0_DART, "/arm-io/dart-disp0", 0, 10),
    (map::DISP0_DART, "/arm-io/dart-disp0", 4, 2),
    (map::DCPEXT_DART, "/arm-io/dart-dcpext", 0, 10),
    (map::DISPEXT0_DART, "/arm-io/dart-dispext0", 0, 10),
    (map::DISPEXT0_DART, "/arm-io/dart-dispext0", 4, 2),
];

/// The DARTs of the display whose PARAMS2 says the lock of CONFIG (phase
/// macos-m1, card #2812, stop D10): `dart-disp0` and `dart-dispext0`, and
/// not the DART of either DCP. Found by tries on the 13.5 kernel (mark
/// TR): its DART driver starts `dart-disp0` when the DCP calls back `D574`
/// (powerUpDART), reads PARAMS1 and PARAMS2, and panics on the lock
/// configuration without the bit; with the bit on `dart-dcpext` too it
/// panics there, on an instance that is not locked. The lock itself stays
/// the software's to set: CONFIG reads 0 at power-on, as before.
pub const DISPLAY_DARTS_WITH_LOCK: [u64; 2] = [map::DISP0_DART, map::DISPEXT0_DART];

/// The streams that iBoot leaves mapped to stream 0 on the display's
/// DARTs, as a macOS kernel finds them in `tree` (card #2804, YC7 of
/// MC16): for each DART of [`TABLE_REGIONS`] whose node has `remap`, the
/// DART and the stream that the property names, a 32-bit integer. The
/// 13.5 kernel compares the REMAP register of the DART with it and panics
/// when they differ (a trace, mark TR). The numbers are the user's tree's.
pub fn dart_remaps(tree: &Node) -> Vec<(u64, usize)> {
    let mut remaps = Vec::new();
    for (base, path, ..) in TABLE_REGIONS {
        let stream = tree
            .at(path)
            .and_then(|node| node.property("remap"))
            .and_then(|bytes| bytes.first_chunk::<4>())
            .map(|word| u32::from_le_bytes(*word) as usize)
            .filter(|stream| *stream < dart::STREAMS);
        if let Some(stream) = stream
            && !remaps.contains(&(base, stream))
        {
            remaps.push((base, stream));
        }
    }
    remaps
}

/// The size of an entry of a node's `filter-data-instance-0` (the form of
/// m1n1's `src/dapf.c`).
const FILTER_ENTRY: usize = 24;

/// The slices of the address filter that PARAMS2 says for each node of
/// [`map::IDLE_DART_FILTER_SLICES`]: the entries that `tree` has for the
/// node, and at least the count of the table. The tree of 27.3.1 has one
/// more for `dart-ane` than the 13.5 tree, and its page table monitor
/// panics where the DART has fewer slices than entries (card #3258,
/// G1460), as the 13.5 kernel does (card #2768).
pub fn filter_slices(tree: &Node) -> Vec<(&'static str, u8)> {
    map::IDLE_DART_FILTER_SLICES
        .into_iter()
        .map(|(name, least)| {
            let entries = tree
                .at(&format!("/arm-io/{name}"))
                .and_then(|node| node.property("filter-data-instance-0"))
                .map_or(0, |data| data.len() / FILTER_ENTRY);
            (name, least.max(u8::try_from(entries).unwrap_or(u8::MAX)))
        })
        .collect()
}

/// The pages of the entry `SMKD` of `pmap-io-ranges` (read on the J293).
pub const SMKD_PAGES: u64 = 16;

/// The pages of the first segment of the GPU coprocessor's firmware, as
/// `segment-ranges` of `/arm-io/gfx-asc` names it (GPU YC2, card #2765;
/// read on the J293). No Apple firmware runs (KX2), so the region is
/// reserved and zeros.
pub const GPU_FIRMWARE_PAGES: u64 = 19;

/// The pages of the code segment, the data segment and the nub's region of
/// the NVMe coprocessor that the fills of V3z name (MC12c, card #2782):
/// numbers of ours. No Apple firmware runs (KX2), so each is reserved and
/// zeros, and the kernel of macOS 13.5 starts the coprocessor with them.
pub const ANS_FIRMWARE_PAGES: [u64; 3] = [1, 2, 4];

/// The pages of the code segment and the data segment of each display
/// coprocessor's firmware that the fills of V3ac name (card #2804, YC7 of
/// MC16): numbers of ours. The nubs have no region. No Apple firmware
/// runs (KX2), so each is reserved and zeros.
pub const DCP_FIRMWARE_PAGES: [u64; 2] = [1, 2];

/// The pages of the code segment and the data segment of the power
/// manager's firmware that the fills of V3ag name (card #3258, G1458), on
/// a boot under the monitors only: numbers of ours. No Apple firmware runs
/// (KX2), so each is reserved and zeros.
pub const PMP_FIRMWARE_PAGES: [u64; 2] = [1, 2];

/// What the boot stage of a macOS kernel collection keeps below the panic
/// region, outside `mem_size`, where iBoot keeps what it hands to the
/// kernel by name (card #2757, MC6v): a value (ADR-0003). From its base
/// up:
///
/// - the region of the entry `SMKD`, zeros;
/// - the six regions of page tables. The first page of a region is the
///   table that TTBR 0 of its stream points at (mark TR: the 13.5 kernel
///   reads TTBR 0 of a stream and panics when it is not the address of
///   `l2-tt-<n>`), and its entry for the DART's `vm-base`, which is 0 in
///   the J274's tree, points at the second page, a table of pages. The
///   two are the tables that `l2-tt-<n>` counts. The rest of a region is
///   free tables, zeros;
/// - the five regions of the entries `GUAT`, zeros: the GPU's regions
///   that the fills of V3w name on `/arm-io/sgx` (GPU YC2, card #2765);
/// - the region of the first segment of the GPU coprocessor's firmware
///   (V3x), zeros and in no entry of `pmap-io-ranges`, as on the J293;
/// - the two segments and the nub's region of the NVMe coprocessor (V3z),
///   zeros and in no entry of `pmap-io-ranges`;
/// - the two segments of the DCP's firmware and then of the second DCP's
///   (V3ac), zeros and in no entry of `pmap-io-ranges`.
///
/// Under the monitors ([`IbootMemory::under_monitors`]) the two segments
/// of the power manager's firmware (V3ag) are below all of it.
///
/// The sizes and the order of the entries are read on the J293. Every
/// address is ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IbootMemory {
    /// The first byte the boot stage keeps: the end of `mem_size`.
    pub base: u64,
    /// The region of `SMKD`: its address and its size.
    pub smkd: (u64, u64),
    /// The region of each stream: its first address and its last plus one.
    pub regions: [(u64, u64); TABLE_REGIONS.len()],
    /// The regions of the GPU, in the order of the entries: address, size
    /// and attributes.
    pub gpu: Vec<(u64, u64, u32)>,
    /// The first segment of the GPU coprocessor's firmware: its address
    /// and its size (V3x).
    pub gpu_firmware: (u64, u64),
    /// The memory of the NVMe coprocessor's firmware (V3z).
    pub ans_firmware: macos_tree::LoadedFirmware,
    /// The memory of the firmware of the DCP and of the second DCP (V3ac):
    /// two segments each, and no region.
    pub dcp_firmware: [macos_tree::LoadedFirmware; 2],
    /// The memory of the power manager's firmware (V3ag): two segments and
    /// no region, on a boot under the monitors only.
    pub pmp_firmware: Option<macos_tree::LoadedFirmware>,
}

impl IbootMemory {
    /// The layout in RAM of `ram` bytes, below its panic region.
    pub fn of(ram: u64) -> Option<Self> {
        use macos_tree::IbootRange;
        let gpu_pages = macos_tree::IBOOT_IO_RANGES
            .iter()
            .filter_map(|(_, kind)| match kind {
                IbootRange::Gpu(pages, wimg) => Some((*pages, *wimg)),
                _ => None,
            });
        let table_pages: u64 = TABLE_REGIONS.iter().map(|(.., pages)| pages).sum();
        let pages = SMKD_PAGES
            + table_pages
            + gpu_pages.clone().map(|(pages, _)| pages).sum::<u64>()
            + GPU_FIRMWARE_PAGES
            + ANS_FIRMWARE_PAGES.iter().sum::<u64>()
            + 2 * DCP_FIRMWARE_PAGES.iter().sum::<u64>();
        let base = panic_base(ram)?.checked_sub(pages * PAGE)?;
        if base < map::RAM {
            return None;
        }
        let mut at = base;
        let mut take = |pages: u64| {
            let start = at;
            at += pages * PAGE;
            start
        };
        let smkd = (take(SMKD_PAGES), SMKD_PAGES * PAGE);
        let regions = std::array::from_fn(|n| {
            let pages = TABLE_REGIONS[n].3;
            let start = take(pages);
            (start, start + pages * PAGE)
        });
        let gpu = gpu_pages
            .map(|(pages, wimg)| (take(pages), pages * PAGE, wimg))
            .collect();
        let gpu_firmware = (take(GPU_FIRMWARE_PAGES), GPU_FIRMWARE_PAGES * PAGE);
        let [code, data, region] = ANS_FIRMWARE_PAGES.map(|pages| (take(pages), pages * PAGE));
        let dcp_firmware = [(); 2].map(|()| {
            let [code, data] = DCP_FIRMWARE_PAGES.map(|pages| (take(pages), pages * PAGE));
            macos_tree::LoadedFirmware {
                code,
                data,
                region: (0, 0),
            }
        });
        Some(Self {
            base,
            smkd,
            regions,
            gpu,
            gpu_firmware,
            ans_firmware: macos_tree::LoadedFirmware { code, data, region },
            dcp_firmware,
            pmp_firmware: None,
        })
    }

    /// The layout of a boot under the monitors: the one of [`Self::of`]
    /// with the power manager's firmware below it, so that no address of a
    /// boot without monitors moves (card #3258, G1458).
    pub fn under_monitors(ram: u64) -> Option<Self> {
        let mut memory = Self::of(ram)?;
        let pages: u64 = PMP_FIRMWARE_PAGES.iter().sum();
        let code = memory.base.checked_sub(pages * PAGE)?;
        if code < map::RAM {
            return None;
        }
        let [code_size, data_size] = PMP_FIRMWARE_PAGES.map(|pages| pages * PAGE);
        memory.base = code;
        memory.pmp_firmware = Some(macos_tree::LoadedFirmware {
            code: (code, code_size),
            data: (code + code_size, data_size),
            region: (0, 0),
        });
        Some(memory)
    }

    /// The GPU's regions as the fills of V3w name them on `/arm-io/sgx`:
    /// the address and the size of each, in the order of
    /// [`macos_tree::GPU_REGIONS`], which is the order of the `GUAT`
    /// entries.
    pub fn gpu_regions(&self) -> Vec<(u64, u64)> {
        self.gpu
            .iter()
            .map(|(address, size, _)| (*address, *size))
            .collect()
    }

    /// The three UAT regions that the GPU's model reads (GF2), where a
    /// macOS kernel finds them: the handoff, the kernel's tables and the
    /// context table, by their places in [`macos_tree::GPU_REGIONS`].
    pub fn agx_regions(&self) -> agx::Regions {
        let at = |name: &str| {
            let index = macos_tree::GPU_REGIONS
                .iter()
                .position(|region| *region == name)
                .expect("a region of the table");
            self.gpu[index].0
        };
        agx::Regions {
            handoff: at("gfx-handoff"),
            pagetables: at("gfx-shared-region"),
            ttbs: at("gpu-region"),
        }
    }

    /// The regions as the fills of V3u name them on the DARTs' nodes.
    pub fn pt_regions(&self) -> Vec<macos_tree::PtRegion> {
        TABLE_REGIONS
            .iter()
            .zip(&self.regions)
            .map(
                |((_, node, stream, _), (start, end))| macos_tree::PtRegion {
                    node,
                    stream: *stream as u32,
                    start: *start,
                    end: *end,
                },
            )
            .collect()
    }

    /// The 28 entries that the fills of V3v add to `pmap-io-ranges`, in
    /// the order of [`macos_tree::IBOOT_IO_RANGES`], with our addresses.
    pub fn io_ranges(&self) -> Vec<macos_tree::IoRange> {
        use macos_tree::{IbootRange, IoRange, io_range};
        let (mut reset, mut pmu, mut gpu) = (0, 0, self.gpu.iter());
        macos_tree::IBOOT_IO_RANGES
            .iter()
            .map(|(signature, kind)| {
                let (address, length, wimg) = match kind {
                    IbootRange::ResetVector => {
                        reset += 1;
                        (cpu_impl(reset - 1), PAGE, io_range::DEVICE)
                    }
                    IbootRange::CpuPmu => {
                        pmu += 1;
                        (
                            cpu_impl(pmu - 1) - map::CPU_PMU_BELOW_IMPL,
                            PAGE,
                            io_range::DEVICE,
                        )
                    }
                    IbootRange::Smkd => (self.smkd.0, self.smkd.1, io_range::SMKD),
                    IbootRange::DisplayTables(n) => {
                        let (start, end) = self.regions[*n];
                        // The DCP's streams have the plain attribute, the
                        // display's streams the display's.
                        let wimg = match TABLE_REGIONS[*n].0 {
                            map::DCP_DART | map::DCPEXT_DART => io_range::CARVEOUT,
                            _ => io_range::CARVEOUT_DISPLAY,
                        };
                        (start, end - start, wimg)
                    }
                    IbootRange::Gpu(..) => *gpu.next().expect("a region for each GUAT entry"),
                };
                IoRange {
                    address,
                    length,
                    wimg,
                    signature: **signature,
                }
            })
            .collect()
    }

    /// The TTBR 0 that the boot stage leaves in each stream of the DART
    /// at `dart`: the first table of the stream's region.
    pub fn boot_streams(&self, dart: u64) -> Vec<(usize, u32)> {
        TABLE_REGIONS
            .iter()
            .zip(&self.regions)
            .filter(|((base, ..), _)| *base == dart)
            .map(|((_, _, stream, _), (start, _))| (*stream, dart::ttbr(*start)))
            .collect()
    }

    /// The memory as the boot stage writes it at every power-on: zeros
    /// from the base to the panic region, and in the first table of each
    /// region the entry of bus address 0, which points at the region's
    /// second table. In the second table of the stream of each DCP the
    /// pages of its firmware ([`IbootMemory::dcp_mappings`]).
    pub fn loads(&self, ram: u64) -> Vec<(u64, Vec<u8>)> {
        let end = panic_base(ram).expect("the layout has a panic region");
        let mut bytes = vec![0u8; (end - self.base) as usize];
        for (start, _) in &self.regions {
            let table = (start - self.base) as usize;
            bytes[table..table + 8].copy_from_slice(&dart::pte(start + PAGE).to_le_bytes());
        }
        for (entry, page) in self.dcp_mappings() {
            let at = (entry - self.base) as usize;
            bytes[at..at + 8].copy_from_slice(&dart::pte(page).to_le_bytes());
        }
        vec![(self.base, bytes)]
    }

    /// The entries of the second table of the stream 0 of `dart-dcp` and
    /// of `dart-dcpext` that map the firmware of their DCP (card #2804,
    /// YC7 of MC16): each page of the code segment and then of the data
    /// segment from bus address 0 on, where `segment-ranges` of V3ac puts
    /// them in the coprocessor's space. Each is the address of the entry
    /// and the page that it maps. iBoot maps a firmware that it loaded in
    /// the coprocessor's DART (T2: m1n1 gives the DCP's segments to Linux
    /// at their bus addresses), and the 13.5 kernel allocates bus
    /// addresses around what the tables map: with empty tables it hands
    /// RTBuddy bus address 0, which RTBuddy refuses (a trace; mark TR).
    pub fn dcp_mappings(&self) -> Vec<(u64, u64)> {
        let mut entries = Vec::new();
        for (dart, firmware) in [map::DCP_DART, map::DCPEXT_DART]
            .into_iter()
            .zip(self.dcp_firmware)
        {
            let Some(n) = TABLE_REGIONS
                .iter()
                .position(|(base, _, stream, _)| *base == dart && *stream == 0)
            else {
                continue;
            };
            let second = self.regions[n].0 + PAGE;
            let pages = [firmware.code, firmware.data]
                .into_iter()
                .flat_map(|(address, size)| (0..size / PAGE).map(move |k| address + k * PAGE));
            for (index, page) in pages.enumerate() {
                entries.push((second + 8 * index as u64, page));
            }
        }
        entries
    }
}

/// The root port of the xHCI core of type C port 0 that the hub of the USB
/// keyboard and the tablet of the description is in (card Z17, N19; F2 of
/// its report): the USB 2 root port after the first, which the port's
/// network adapter takes. The keyboard and the mouse of a real machine
/// share one port through a hub, and so do these: the keyboard on the
/// hub's port [`KEYBOARD_HUB_PORT`], the tablet on [`TABLET_HUB_PORT`].
pub const INPUT_HUB_ROOT_PORT: u8 = TABLET_PORT + 1;
pub const KEYBOARD_HUB_PORT: u8 = 1;
pub const TABLET_HUB_PORT: u8 = 2;
/// The hub's port of a USB network adapter that shares the one USB 2 root
/// port of a type C port under a macOS kernel with the input devices
/// (MC7d, Y19). Such an adapter stays in: `device_del` does not find it.
pub const ADAPTER_HUB_PORT: u8 = 3;
/// The hub's port of the USB sound device (card #3429).
pub const AUDIO_HUB_PORT: u8 = 4;

/// The largest Mach-O file that the boot stage reads: m1n1 and its
/// payloads.
const MAX_MACHO: u64 = 512 << 20;

/// The strings of V6 that the open software selects by (Q5): the model,
/// which m1n1 tests for "Mac"; the target type, from which it makes the
/// compatible `apple,j274` of the Linux tree that it picks; and the
/// firmware version, which it parses (`src/firmware.c` knows this one as
/// macOS 13.5) and from which it writes the protocol version of the
/// display coprocessor into the Linux tree (U5 of the design: the version
/// is 13.5, card Z23).
pub const MODEL: &str = "Macmini9,1";
pub const TARGET_TYPE: &str = "J274";
pub const FIRMWARE_VERSION: &str = "iBoot-8422.141.2";
/// The chip number in `/chosen`: m1n1 selects its per-chip paths by it.
pub const CHIP_ID: u32 = 0x8103;
/// The manufacturer in the root of the ADT, which m1n1 copies into the
/// SMBIOS node of the Linux tree and selects nothing by (`src/kboot.c`):
/// vmlab-hv's own value (V3 source 4, V6 keeps the Apple strings to three).
pub const MANUFACTURER: &str = "vmlab-hv";

/// The identity of a machine in the lab as a number: FNV-1a of its name.
/// The serial number and the unique chip number of the ADT are made from
/// it (V5).
fn identity(desc: &MachineDescription) -> u64 {
    desc.name
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// The board number in `/chosen`. vmlab-hv's own value (V3, source 4): no
/// open text that this card read fixes it, and m1n1 only prints it on the
/// way to its proxy.
pub const BOARD_ID: u32 = 0x22;

/// The CPU implementation registers of CPU `id`.
pub fn cpu_impl(id: usize) -> u64 {
    map::CPU_IMPL[cpu::cluster(id)] + cpu::core(id) as u64 * map::CPU_IMPL_STRIDE
}

/// The reset address in the first word of a CPU's implementation
/// registers (m1n1's `RVBAR_ADDR`), and its lock bit.
const RVBAR_ADDRESS: u64 = 0xffff_ffff_f000;
const RVBAR_LOCK: u64 = 1;

/// The peripherals of the M1 that are not a part of `virt`.
pub struct Peripherals {
    uart: Arc<Mutex<S5lUart>>,
    /// The host end of the serial port, the console.
    console: Option<HostSocket>,
    /// The second serial port and its host end, the agent's (card Z15).
    agent: Option<(Arc<Mutex<S5lUart>>, HostSocket)>,
    /// The DockChannel UART (card #1774).
    dockchannel: Arc<Mutex<DockChannelUart>>,
    dockchannel_socket: Option<HostSocket>,
    /// The lock block of the memory controller (card #2684).
    amcc: Arc<Mutex<AmccLock>>,
    /// The SEP's block (card #2723).
    sep: Arc<Mutex<Sep>>,
    /// The 16K pages outside RAM and the devices that were accessed: each
    /// is logged once.
    absent: Mutex<BTreeSet<u64>>,
    /// The pages of devices whose first read or write was logged
    /// ([`TOUCH`]).
    touched: Mutex<BTreeSet<(u64, bool)>>,
    aic: Arc<Mutex<Aic>>,
    wdt: Arc<Mutex<Watchdog>>,
    /// What the vCPUs did in the last seconds (macos-m1 card #3655).
    stall: Arc<crate::vcpu::stall::Stall>,
    pmgr: Arc<Mutex<PowerManager>>,
    /// The CPU implementation registers of each CPU.
    cpu_impl: Vec<Arc<Mutex<RegisterFile>>>,
    /// The register files that only a reset touches, and the virtio-mmio
    /// transports.
    files: Vec<Arc<Mutex<dyn ResetSnapshot>>>,
    pcie_files: Vec<Arc<Mutex<dyn ResetSnapshot>>>,
    /// The display's DARTs and its coprocessor (card Z24).
    display_files: Vec<Arc<Mutex<dyn ResetSnapshot>>>,
    /// The SMC, whose `MBSE` resets the machine or powers it off.
    smc: Arc<Mutex<Asc>>,
    /// The DCP, whose swaps complete at the vertical blanks of the
    /// machine's clock (card Z26).
    dcp: Arc<Mutex<Asc>>,
    /// The GPU's ASC (card GZ4): its firmware looks at the driver's
    /// `resume` at each poll.
    gpu: Option<Arc<Mutex<Asc>>>,
    clock: Arc<MachineClock>,
    /// The xHCI core of each DWC3 (card Z14), which the poll drives.
    xhci: Vec<Arc<Mutex<XhciController>>>,
    /// Each type C port, with its port controller and its adapter, which
    /// the control socket unplugs and plugs (card #1555).
    typec: Vec<TypecPort>,
    pub(crate) cores: Arc<Cores>,
    /// The timer that powers the chip down, and what wakes it (card #3095).
    sleep: Arc<Mutex<SystemSleep>>,
    /// The PMIC, whose alarm wakes a sleeping machine (card #3105).
    pmic: Arc<Mutex<Pmic>>,
    /// The reset address that the boot stage gives every CPU, locked (B5,
    /// card #2755).
    boot_rvbar: u64,
    /// The end of RAM: from `map::ARM_IO` to it the M1 decodes devices,
    /// and outside that range nothing (card Z22, N29).
    ram_end: u64,
    /// The ranges that the user's tree names, by node (phase macos-m1,
    /// HM2): empty on the m1n1 path, whose tree is ours.
    node_names: Vec<(u64, u64, String)>,
}

/// A type C port as the control socket sees it (card #1555): the USB
/// network adapter of the description (Z14's N20) in the first USB 2 root
/// port of the port's xHCI core, and the port controller that says whether
/// a device is in the port.
pub(crate) struct TypecPort {
    hpm: Arc<Mutex<Cd321x>>,
    xhci: Arc<Mutex<XhciController>>,
    /// The root port of the adapter that the description put into this
    /// port, when it has a root port of its own.
    adapter: Option<u8>,
    /// The adapter while it is out of the port.
    parked: Mutex<Option<Box<dyn UsbDevice>>>,
}

/// The id by which the control socket names the adapter of type C port
/// `port` (card #1555): `typec0` and `typec1`.
pub const fn typec_id(port: usize) -> &'static str {
    ["typec0", "typec1"][port]
}

/// The driver of `device_add` that plugs a type C port's adapter back.
pub const TYPEC_DRIVER: &str = "typec-adapter";

/// What the machine does after a poll of the peripherals.
#[derive(Debug, Default)]
pub(crate) struct Events {
    /// Each CPU that the CPU start block started, with its reset address.
    pub(crate) starts: Vec<(usize, u64)>,
    /// The watchdog bit, or the SMC's restart: the machine resets.
    pub(crate) reset: bool,
    /// The SMC's power-off: the machine ends.
    pub(crate) power_off: bool,
    /// The guest armed the sleep of the chip (card #3095).
    pub(crate) sleep: bool,
}

impl Peripherals {
    /// Unplug the USB network adapter of the type C port that `id` names,
    /// or plug it back (card #1555): the xHCI core sees the device leave or
    /// arrive at its root port, and the port controller sees the plug and
    /// raises its interrupt, so that the guest's type C driver follows. A
    /// reset of the machine keeps the adapter where it is.
    pub(crate) fn typec_plug(&self, id: &str, plugged: bool) -> Result<(), (ErrorCode, String)> {
        let Some((index, port, root)) = self
            .typec
            .iter()
            .enumerate()
            .filter(|(index, _)| typec_id(*index) == id)
            .find_map(|(index, port)| Some((index, port, port.adapter?)))
        else {
            return Err((
                ErrorCode::DeviceNotFound,
                format!(
                    "no USB network adapter with id {id:?}: the adapters of this machine are typec0 and typec1, one for each lan7800 or lan9514 NIC"
                ),
            ));
        };
        let mut parked = port.parked.lock();
        if parked.is_some() != plugged {
            return Err((
                ErrorCode::InvalidState,
                format!(
                    "the adapter {id:?} is {} already",
                    if plugged {
                        "in its port"
                    } else {
                        "out of its port"
                    }
                ),
            ));
        }
        {
            let mut xhci = port.xhci.lock();
            if plugged {
                let device = parked.take().expect("a parked adapter");
                if let Err(e) = xhci.attach(root, device) {
                    return Err((ErrorCode::Internal, format!("type C port {index}: {e}")));
                }
            } else {
                let device = xhci
                    .detach(root)
                    .map_err(|e| (ErrorCode::Internal, format!("type C port {index}: {e}")))?;
                *parked = Some(device);
            }
        }
        port.hpm.lock().set_attached(plugged);
        log::info!(
            "apple: the USB network adapter {} type C port {index}",
            if plugged {
                "is plugged into"
            } else {
                "is unplugged from"
            }
        );
        Ok(())
    }

    pub(crate) fn reset(&self) -> Result<(), String> {
        let device = |e: vmlab_hv_devices::DeviceError| e.to_string();
        // The machine's counter starts at 0 again, as the system counter of
        // an M1 does at a reset of the SoC (MC7d, Q46), before each device
        // that counts on it takes its reset: the watchdog's three sets
        // count from this 0, and the CPUs take the count when the machine
        // powers them on after the devices.
        self.clock.set_now_ns(0);
        self.uart.lock().reset().map_err(device)?;
        if let Some((uart, _)) = &self.agent {
            uart.lock().reset().map_err(device)?;
        }
        self.dockchannel.lock().reset().map_err(device)?;
        self.amcc.lock().reset().map_err(device)?;
        self.sep.lock().reset().map_err(device)?;
        self.sleep.lock().reset().map_err(device)?;
        self.wdt.lock().reset().map_err(device)?;
        self.pmgr.lock().reset().map_err(device)?;
        for file in self
            .files
            .iter()
            .chain(&self.pcie_files)
            .chain(&self.display_files)
        {
            file.lock().reset().map_err(device)?;
        }
        for block in &self.cpu_impl {
            let mut block = block.lock();
            block.reset().map_err(device)?;
            block.write_u64(0, self.boot_rvbar);
        }
        self.cores.reset();
        self.aic.lock().reset().map_err(device)
    }

    /// Whether the guest armed the sleep of the chip and each core of `on`
    /// is down for it. With no core on, the chip sleeps already or wakes.
    pub(crate) fn sleeps(&self, on: &[bool]) -> bool {
        let down = |(id, on): (usize, &bool)| !on || self.cores.is_down(id);
        self.sleep.lock().armed() && on.contains(&true) && on.iter().enumerate().all(down)
    }

    /// The machine pauses, or runs again: a pause waits for the GPU's job
    /// (card #3182).
    pub(crate) fn hold_gpu(&self, held: bool) {
        if let Some(gpu) = &self.gpu {
            gpu.lock().hold(held);
        }
    }

    /// Write what the vCPUs did in the last seconds to the log.
    pub(crate) fn report_stall(&self) {
        self.stall.report(log::Level::Info);
    }

    /// The counters of the watchdog stand still while the machine sleeps
    /// (card #3118).
    pub(crate) fn watchdog_stopped(&self, stopped: bool) {
        self.wdt.lock().set_stopped(stopped);
    }

    /// Whether a device behind a type C port wakes the sleeping machine
    /// (card #3095), and the guest left that source on.
    pub(crate) fn usb_wakes(&self) -> bool {
        self.xhci
            .iter()
            .take(self.typec.len())
            .enumerate()
            .any(|(port, xhci)| {
                xhci.lock().wakes_machine() && self.sleep.lock().wake(s2r::SOURCE_USB + port)
            })
    }

    /// Whether the alarm of the PMIC's clock wakes the sleeping machine (card
    /// #3105), and the guest left that source on.
    pub(crate) fn alarm_wakes(&self) -> bool {
        self.pmic.lock().alarm_fires() && self.sleep.lock().wake(s2r::SOURCE_ALARM)
    }

    /// Press and release Shift on the USB keyboard, for a wake that a person
    /// asked the host for (card #3105). The 13.5 guest turns its display on
    /// after a wake only when an input report follows.
    fn press_key(&self) {
        for xhci in self.xhci.iter().take(self.typec.len()) {
            let mut xhci = xhci.lock();
            if xhci.has_keyboard() {
                for down in [true, false] {
                    if let Err(e) = xhci.inject_key("shift", down) {
                        log::warn!("apple: the key of the wake: {e}");
                    }
                }
            }
        }
    }

    /// The machine wakes. When no device woke it, the host did (card #3095):
    /// with a key, or through the SMC, as the power button does, when there
    /// is no keyboard or the guest left its wake off, and that works
    /// whatever the guest masked. It gives the reset address of the first
    /// CPU, which starts there.
    pub(crate) fn wake(&self) -> u64 {
        let host = self.sleep.lock().armed();
        if host {
            self.press_key();
            self.usb_wakes();
        }
        let mut sleep = self.sleep.lock();
        if sleep.armed() && !sleep.wake(s2r::SOURCE_SMC) {
            log::warn!("apple: the guest masked the wake of the SMC");
            sleep.disarm();
        }
        self.cpu_impl[0].lock().read_u64(0) & RVBAR_ADDRESS
    }

    pub(crate) fn xhci(&self) -> &[Arc<Mutex<XhciController>>] {
        &self.xhci
    }

    /// Feed the serial ports from their sockets and send what waits in
    /// their transmit FIFOs, deliver the deferred fast IPIs, check the
    /// watchdog, and take the CPUs that the CPU start block started.
    pub(crate) fn poll(&self) -> Events {
        self.uart.lock().transmit();
        if let Some(console) = &self.console {
            let mut uart = self.uart.lock();
            let mut bytes = [0u8; uart::FIFO_SIZE];
            let room = uart.can_receive();
            let count = console.read(&mut bytes[..room]);
            uart.receive(&bytes[..count]);
        }
        if let Some((uart, socket)) = &self.agent {
            let mut uart = uart.lock();
            uart.transmit();
            let mut bytes = [0u8; uart::FIFO_SIZE];
            let room = uart.can_receive();
            let count = socket.read(&mut bytes[..room]);
            uart.receive(&bytes[..count]);
        }
        if let Some(socket) = &self.dockchannel_socket {
            let mut uart = self.dockchannel.lock();
            let mut bytes = [0; dockchannel::RX_DEPTH];
            let count = socket.read(&mut bytes[..uart.can_receive()]);
            uart.receive(&bytes[..count]);
        }
        self.cores.poll();
        // The transfers that the USB devices NAKed, the network
        // function's receive among them (card Z14).
        for xhci in &self.xhci {
            xhci.lock().poll();
        }
        let mut events = Events {
            reset: self.wdt.lock().poll(),
            ..Events::default()
        };
        if events.reset {
            log::info!("apple: the watchdog bit: the machine resets");
            // A guest that panicked waits for the watchdog.
            self.stall.report(log::Level::Warn);
        }
        match self.smc.lock().smc_function().and_then(Smc::take_action) {
            Some(smc::Action::Reset) => {
                log::info!("apple: the SMC restarts the machine: it resets");
                events.reset = true;
            }
            Some(smc::Action::PowerOff) => {
                log::info!("apple: the SMC powers the machine off");
                events.power_off = true;
            }
            None => {}
        }
        // The DCP's vertical blank (card Z26).
        self.dcp.lock().tick(self.clock.now_ns());
        // A call inside the GPU's ASC can run jobs for seconds: the poll
        // skips it then, and that call polls the firmware (GD35).
        if let Some(gpu) = &self.gpu {
            Asc::poll_unless_busy(gpu);
        }
        events.sleep = self.sleep.lock().armed();
        // Once the sleep is armed the alarm is the sleep's (card #3118).
        if !events.sleep {
            self.pmic.lock().alarm_passes();
        }
        let starts = self.pmgr.lock().take_starts();
        for id in (0..self.cpu_impl.len()).filter(|id| starts & (1 << id) != 0) {
            let entry = self.cpu_impl[id].lock().read_u64(0) & RVBAR_ADDRESS;
            log::info!("apple: the CPU start block starts CPU {id} at {entry:#x}");
            events.starts.push((id, entry));
        }
        events
    }

    /// A debug aid of a trace run (card #2738, MC6p): with the log target
    /// [`TOUCH`] at the level debug, the first read and the first write of
    /// each page that a device of the machine decodes is logged, with the
    /// node of the user's tree that names the address. It says which
    /// devices a guest uses, and when, with no value.
    pub(crate) fn touched(&self, address: u64, write: bool) {
        if !log::log_enabled!(target: TOUCH, log::Level::Debug) {
            return;
        }
        if self.touched.lock().insert((address & !(PAGE - 1), write)) {
            log::debug!(
                target: TOUCH,
                "apple: the guest first {} a device at {address:#x}, in the tree's node {}",
                if write { "writes" } else { "reads" },
                macos_tree::node_of(&self.node_names, address).unwrap_or("of no name")
            );
        }
    }

    /// An access that no device decodes: it reads 0 and a write is lost,
    /// and the first one to each page is logged. Inside the device range of
    /// `/arm-io` that is a device of the M1 that the machine does not model
    /// (tier T3). Outside it and RAM the M1 has nothing, and the core that
    /// made the access takes the fault in its L2 error registers and an
    /// SError (card Z22, N29, `cpu::Cores::unmapped`).
    pub(crate) fn absent(&self, address: u64, write: bool) -> bool {
        let unmapped = !(map::ARM_IO..self.ram_end).contains(&address);
        if self.absent.lock().insert(address & !(PAGE - 1)) {
            log::info!(
                "apple: the guest {} {address:#x}, which {}",
                if write { "writes" } else { "reads" },
                if unmapped {
                    "the M1 does not map: an SError when L2C_ERR_STS enables it"
                } else {
                    "no device of this machine decodes"
                }
            );
            // HM2: the node of the user's tree that names the address.
            if let Some(node) = macos_tree::node_of(&self.node_names, address) {
                log::info!("apple: {address:#x} is in the tree's node {node} (HM2)");
            }
        }
        if unmapped && let Some(id) = crate::vcpu::emulated::current() {
            self.cores.unmapped(usize::from(id), address, write);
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
    if !(1..=cpu::MAX_CPUS as u32).contains(&desc.vcpus) {
        return Err(invalid(format!(
            "an apple machine has 1 to {} vCPUs: the two clusters of four cores of the M1",
            cpu::MAX_CPUS
        )));
    }
    if !RAM_MIB.contains(&desc.memory_mib) {
        return Err(invalid(format!(
            "memory_mib {} is no size of a Mac mini M1: 8192 or 16384",
            desc.memory_mib
        )));
    }
    let unsupported = [
        (!desc.shares.is_empty(), "shares"),
        (desc.balloon.is_some(), "balloon"),
        (desc.usb.is_some(), "usb"),
        (desc.ahci_pci.is_some(), "ahci_pci"),
        (!desc.vfio.is_empty(), "vfio"),
        (desc.virtual_display.is_some(), "virtual_display"),
        (desc.window_display.is_some(), "window_display"),
        (desc.tpm.is_some(), "tpm"),
        (desc.floppy.is_some(), "floppy"),
        (desc.applesmc.is_some(), "applesmc"),
        (!desc.hyperv.is_empty(), "hyperv"),
        (desc.gic.is_some(), "gic"),
        (!desc.fw_cfg.is_empty(), "fw_cfg"),
        (!desc.serial_log_port.is_com1(), "serial_log_port"),
    ];
    if let Some((_, name)) = unsupported.iter().find(|(set, _)| *set) {
        return Err(invalid(format!(
            "`{name}` is not a part of the Apple M1 machine yet"
        )));
    }
    dcp_interface(desc)?;
    // The callbacks the DCP leads with (phase macos-m1, card YC2 of MC16).
    Lead::parse(&desc.dcp_callbacks).map_err(|e| invalid(format!("dcp_callbacks: {e}")))?;
    validate_display(desc)?;
    validate_audio(desc)?;
    // The endpoints of the DCP beside its four (phase macos-m1, card YC4):
    // each at most once.
    let mut listed = std::collections::BTreeSet::new();
    if let Some(twice) = desc
        .apple_dcp_endpoints
        .iter()
        .find(|endpoint| !listed.insert(**endpoint))
    {
        return Err(invalid(format!(
            "apple_dcp_endpoints names the endpoint `{}` twice",
            twice.name()
        )));
    }
    if cpu::Model::named(desc.cpu_model.as_deref()).is_none() {
        return Err(invalid(
            "cpu_model of an apple machine is vmlab-v8.0, the default, or apple-m1",
        ));
    }
    validate_virtio(desc)?;
    validate_typec_host(desc)?;
    let com = |port: &vmlab_hv_proto::machine::SerialPort| port.transport.com_port();
    match desc.ports.as_slice() {
        [] => {}
        [port] if com(port).is_some() => {}
        [first, second]
            if com(first) == Some(ComPort::Com1) && com(second) == Some(ComPort::Com2) => {}
        _ => {
            return Err(invalid(
                "an apple machine has two ports, com1, its first serial port, and com2, the \
                 second, each at most once and in that order",
            ));
        }
    }
    let (files, cmdline) = match &desc.boot {
        Boot::Kernel {
            kernel,
            initrd,
            cmdline,
            dtb,
        } => {
            if initrd.is_some() || dtb.is_some() {
                return Err(invalid(
                    "an apple machine takes no initrd and no dtb: the payloads are appended to \
                     the m1n1 Mach-O, and the boot stage makes the ADT (B3, V4)",
                ));
            }
            (vec![("kernel", kernel)], cmdline.clone())
        }
        // The macOS boot set (phase macos-m1, L2): the machine of MD1 is
        // the `apple-m1` CPU, which starts at EL2 with E2H (LE2) and has
        // SPRR and GXF (LE3).
        Boot::AppleKernelCollection {
            kernelcache,
            trust_cache,
            sep_firmware,
            device_tree,
            root_ramdisk,
            monitors,
            cmdline,
            ..
        } => {
            if cpu::Model::named(desc.cpu_model.as_deref()) != Some(cpu::Model::AppleM1) {
                return Err(invalid(
                    "a kernel collection boots on cpu_model apple-m1: the kernel enters at EL2 \
                     with SPRR and GXF on (macos-m1 LE2, LE3)",
                ));
            }
            let mut files = vec![
                ("kernelcache", kernelcache),
                ("trust_cache", trust_cache),
                ("sep_firmware", sep_firmware),
            ];
            if let Some(tree) = device_tree {
                files.push(("device_tree", tree));
            }
            if let Some(monitors) = monitors {
                files.push(("monitors sptm", &monitors.sptm));
                files.push(("monitors txm", &monitors.txm));
            }
            // A RAM disk root (B6a) adds its argument to the command line.
            let cmdline = match root_ramdisk {
                Some(root) => {
                    files.push(("root_ramdisk image", &root.image));
                    files.push(("root_ramdisk trust_cache", &root.trust_cache));
                    kernel_collection::ramdisk_cmdline(cmdline).map_err(invalid)?
                }
                None => cmdline.clone(),
            };
            (files, cmdline)
        }
        _ => {
            return Err(invalid(
                "an apple machine boots an m1n1 Mach-O, as `kernel` of a kernel boot (B3), or \
                 a macOS kernel collection (`apple_kernel_collection`)",
            ));
        }
    };
    if cmdline.len() >= boot_args::CMDLINE_LEN {
        return Err(invalid(format!(
            "the command line of an apple machine is at most {} bytes",
            boot_args::CMDLINE_LEN - 1
        )));
    }
    for (name, path) in files {
        if !path.is_file() {
            return Err(invalid(format!("{name} {} does not exist", path.display())));
        }
    }
    Ok(())
}

/// The display and its input (card Z17): the display is the boot
/// framebuffer (N23); the USB keyboard and the tablet are in type C port
/// 0 (N19), and their input arrives over the display socket, so they need
/// the display.
fn validate_display(desc: &MachineDescription) -> Result<(), VmmError> {
    const UNUSED: PciAddress = PciAddress {
        bus: 0,
        device: 0,
        function: 0,
    };
    if let Some(display) = &desc.display
        && (display.device != DisplayDevice::AppleBootFb
            || display.rom.is_some()
            || display.vram_bytes != vmlab_hv_proto::machine::default_gpu_vram_bytes()
            || display.pci != UNUSED)
    {
        return Err(invalid(
            "the display of an apple machine is `apple-boot-fb` at pci 00:00.0, the boot \
             framebuffer, with no ROM and no vram_bytes",
        ));
    }
    // The GPU of the machine is the M1's own (card GZ2): `gpu = "agx"` with
    // the render node of the host GPU it will render on (GS1-GPU.md, GF18).
    // Card GZ2 opens no host device: the render node is GZ5's. Card GZ11b:
    // `render_device = "software"` in place of the render node is the
    // software Vulkan of the gate's container.
    if let Some(display) = &desc.display {
        let host = display.render_node.is_some() as u8 + display.render_device.is_some() as u8;
        match (display.gpu, host) {
            (None, 0) | (Some(GpuMode::Agx), 1) => {}
            (Some(GpuMode::Agx), _) | (None, _) => {
                return Err(invalid(
                    "the GPU of an apple machine is `gpu = \"agx\"` with a render_node or a \
                     render_device, the GPU and one of the two together",
                ));
            }
            (Some(_), _) => {
                return Err(invalid(
                    "the GPU of an apple machine is agx, its own: virgl and venus are \
                     virtio-gpu's",
                ));
            }
        }
    }
    if desc.tablet.is_some_and(|tablet| tablet != UNUSED) {
        return Err(invalid(
            "the tablet of an apple machine is a USB device in type C port 0: its pci is 00:00.0",
        ));
    }
    if (desc.tablet.is_some() || desc.usb_keyboard) && desc.display.is_none() {
        return Err(invalid(
            "the USB keyboard and the tablet of an apple machine need its display: their input \
             arrives over the display socket",
        ));
    }
    Ok(())
}

/// The sound card (card #3429): the USB sound device behind the hub of the
/// input devices, under macOS alone. Its tests are with the driver of macOS,
/// and it has an output and no input.
fn validate_audio(desc: &MachineDescription) -> Result<(), VmmError> {
    let Some(audio) = &desc.audio else {
        return Ok(());
    };
    if !matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        return Err(invalid(
            "`audio` is a part of the Apple M1 machine only when it boots a macOS kernel \
             collection",
        ));
    }
    if audio.device != AudioDevice::Usb || audio.pci.is_some() {
        return Err(invalid(
            "the sound card of an apple machine is `usb`, behind the hub in type C port 0, with \
             no pci",
        ));
    }
    if audio.microphone {
        return Err(invalid(
            "the USB sound device of an apple machine has no microphone: it plays only",
        ));
    }
    Ok(())
}

/// Whether `nic` is a USB network adapter (card Z14, N20): the function of
/// the LAN7800 or of the LAN9514, which phase raspi built.
fn is_usb_nic(nic: &Nic) -> bool {
    matches!(nic.model, NicModel::Lan7800 | NicModel::Lan9514)
}

/// The NICs of the description on virtio-mmio (card Z7).
fn virtio_nics(desc: &MachineDescription) -> impl Iterator<Item = &Nic> {
    desc.nics
        .iter()
        .filter(|nic| !is_usb_nic(nic) && nic.model != NicModel::Bcm57762)
}

/// The Broadcom function behind port 2 of the PCIe host (card Z21, N24),
/// when the description has one.
fn ethernet_nic(desc: &MachineDescription) -> Option<&Nic> {
    desc.nics.iter().find(|nic| nic.model == NicModel::Bcm57762)
}

/// Whether the port controller of type C port `port` says at power-on that
/// a device is in the port.
///
/// On the m1n1 path it does for both ports, with or without a device
/// behind the port's xHCI core: the seam of card Z13 (Linux reports a
/// partner in each port), mark D there.
///
/// Under a macOS kernel collection it says what the port holds (phase
/// macos-m1, MC7d): the USB network adapter of the description or, on
/// port 0, the hub of the USB keyboard, the tablet and the sound device.
/// The type C driver of macOS takes a connection that the controller
/// reports as a USB device to wait for, and gives the wait up 10 seconds
/// later when none arrives at a root port. A real controller reports no
/// plug for an empty port.
fn typec_occupied(desc: &MachineDescription, port: usize) -> bool {
    if !matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        return true;
    }
    usb_nics(desc).nth(port).is_some()
        || (port == 0 && (desc.usb_keyboard || desc.tablet.is_some() || desc.audio.is_some()))
}

/// The type C port with a USB host on its cable (phase macos-m1 MC6p, card
/// #2813), which holds nothing else: no USB network adapter and no hub of
/// the input devices. Only on the m1n1 path: under a macOS kernel
/// collection the port is a host port.
fn validate_typec_host(desc: &MachineDescription) -> Result<(), VmmError> {
    let Some(port) = desc.apple_typec_host.map(usize::from) else {
        if desc.apple_usb2_phy_gate {
            return Err(invalid(
                "apple_usb2_phy_gate gates the port of apple_typec_host, and there is none",
            ));
        }
        if desc.apple_usb2_repeater_gate {
            return Err(invalid(
                "apple_usb2_repeater_gate gates the port of apple_typec_host, and there is none",
            ));
        }
        return Ok(());
    };
    if port >= map::DWC3.len() {
        return Err(invalid(format!(
            "apple_typec_host is 0 or 1, a type C port of the machine, not {port}"
        )));
    }
    if matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        return Err(invalid(
            "apple_typec_host is for a machine that boots m1n1: under a macOS kernel collection \
             a type C port is a host port",
        ));
    }
    if usb_nics(desc).nth(port).is_some()
        || (port == 0 && (desc.usb_keyboard || desc.tablet.is_some()))
    {
        return Err(invalid(format!(
            "type C port {port} has a USB host on its cable (apple_typec_host) and holds no \
             device: no USB network adapter, and on port 0 no USB keyboard and no tablet"
        )));
    }
    Ok(())
}

/// The USB network adapter in each type C port (card Z14): the first USB
/// NIC of the description in port 0, the second in port 1.
fn usb_nics(desc: &MachineDescription) -> impl Iterator<Item = &Nic> {
    desc.nics.iter().filter(|nic| is_usb_nic(nic))
}

/// The disks and the NICs of card Z7: each on a virtio-mmio transport, the
/// disks first, at most 16 together (K9). A NIC of a USB model is an
/// adapter in a type C port (card Z14): at most one in each, on the stream
/// attachment.
fn validate_virtio(desc: &MachineDescription) -> Result<(), VmmError> {
    if virtio_disks(desc).count() + virtio_nics(desc).count() > map::VIRTIO_COUNT {
        return Err(invalid(format!(
            "an apple machine has at most {} disks and NICs together: m1n1 copies 16 \
             virtio-mmio nodes into the Linux tree",
            map::VIRTIO_COUNT
        )));
    }
    let nvme: Vec<_> = desc
        .disks
        .iter()
        .filter(|disk| disk.bus == DiskBus::AppleNvme)
        .collect();
    if nvme.len() > 1 {
        return Err(invalid(
            "an apple machine has one apple_nvme disk: the namespace of its ANS2",
        ));
    }
    for disk in nvme {
        if disk.cdrom
            || disk.pci.is_some()
            || disk.channel.is_some()
            || disk.unit.is_some()
            || disk.port.is_some()
            || disk.path.is_none()
            || !(1..=20).contains(&disk.id.len())
            || !disk.id.bytes().all(|b| (0x20..0x7f).contains(&b))
        {
            return Err(invalid(format!(
                "disk `{}`: the apple_nvme disk is an image with no pci, channel, unit, port \
                 or cdrom, and its id, the serial number, is 1 to 20 printable ASCII bytes",
                disk.id
            )));
        }
    }
    for disk in virtio_disks(desc) {
        if !disk.bus.is_virtio()
            || disk.cdrom
            || disk.pci.is_some()
            || disk.channel.is_some()
            || disk.unit.is_some()
            || disk.port.is_some()
        {
            return Err(invalid(format!(
                "disk `{}`: a disk of an apple machine is a virtio-blk disk on virtio-mmio, \
                 with no pci, channel, unit, port or cdrom, or the apple_nvme disk of its \
                 ANS2 (K5)",
                disk.id
            )));
        }
        if disk.path.is_none() {
            return Err(invalid(format!(
                "disk `{}`: a disk of an apple machine needs an image path",
                disk.id
            )));
        }
    }
    if usb_nics(desc).count() > map::DWC3.len() {
        return Err(invalid(format!(
            "an apple machine has {} type C ports: at most {} USB NICs (lan7800 or lan9514)",
            map::DWC3.len(),
            map::DWC3.len()
        )));
    }
    for nic in usb_nics(desc) {
        let stream = matches!(nic.attachment, NicAttachment::Stream { .. });
        if nic.rom.is_some() || nic.pci.is_some() || !stream {
            return Err(invalid(format!(
                "nic {}: a USB NIC of an apple machine is an adapter in a type C port, on a \
                 switch socket (`stream`), with no rom and no pci",
                nic.mac
            )));
        }
        parse_mac(&nic.mac)?;
    }
    for nic in virtio_nics(desc) {
        let stream = matches!(
            nic.attachment,
            NicAttachment::Stream { .. } | NicAttachment::StreamVnet { .. }
        );
        if !nic.model.is_virtio() || nic.rom.is_some() || nic.pci.is_some() || !stream {
            return Err(invalid(format!(
                "nic {}: a NIC of an apple machine is a virtio-net NIC on virtio-mmio, on a \
                 switch socket (`stream` or `stream_vnet`), with no rom and no pci, or a USB \
                 adapter (`lan7800` or `lan9514`), or the Broadcom function of its PCIe \
                 host (`bcm57762`)",
                nic.mac
            )));
        }
        parse_mac(&nic.mac)?;
    }
    let ethernet: Vec<_> = desc
        .nics
        .iter()
        .filter(|nic| nic.model == NicModel::Bcm57762)
        .collect();
    if ethernet.len() > 1 {
        return Err(invalid(
            "an apple machine has one bcm57762 NIC: the Broadcom function behind port 2 of \
             its PCIe host",
        ));
    }
    for nic in ethernet {
        if nic.rom.is_some()
            || nic.pci.is_some()
            || !matches!(nic.attachment, NicAttachment::Stream { .. })
        {
            return Err(invalid(format!(
                "nic {}: the bcm57762 NIC of an apple machine is the function behind port 2 \
                 of its PCIe host, on a switch socket (`stream`), with no rom and no pci",
                nic.mac
            )));
        }
        parse_mac(&nic.mac)?;
    }
    Ok(())
}

/// The disks on virtio-mmio (card Z7): every disk but the ANS2's.
fn virtio_disks(desc: &MachineDescription) -> impl Iterator<Item = &vmlab_hv_proto::machine::Disk> {
    desc.disks
        .iter()
        .filter(|disk| disk.bus != DiskBus::AppleNvme)
}

/// `aa:bb:cc:dd:ee:ff` to bytes.
fn parse_mac(mac: &str) -> Result<[u8; 6], VmmError> {
    let bytes = mac
        .split(':')
        .map(|part| u8::from_str_radix(part, 16))
        .collect::<Result<Vec<_>, _>>()
        .ok()
        .and_then(|bytes| <[u8; 6]>::try_from(bytes).ok());
    bytes.ok_or_else(|| invalid(format!("nic {mac:?}: not a MAC address")))
}

/// A virtio device with the id that the log names it by.
type NamedDevice = (String, Box<dyn VirtioDevice>);

/// The virtio devices of the description in the order of their slots: the
/// disks, then the NICs.
fn virtio_devices(
    desc: &MachineDescription,
    disks: &mut Vec<DiskNode>,
) -> Result<Vec<NamedDevice>, VmmError> {
    let unavailable =
        |device: &'static str| move |reason: String| VmmError::DeviceUnavailable { device, reason };
    let mut devices: Vec<NamedDevice> = Vec::new();
    for disk in virtio_disks(desc) {
        let image = crate::factory::open_image(disk).map_err(|e| VmmError::DeviceUnavailable {
            device: e.device,
            reason: e.reason,
        })?;
        // In the disk registry of the snapshots (card Z5): every writable
        // disk takes the internal snapshot, and the one marked `vmstate`
        // carries RAM and the state of the machine.
        disks.push(DiskNode {
            id: disk.id.clone(),
            writable: !disk.read_only,
            vmstate: disk.vmstate,
            image: image.clone(),
        });
        let block = Block::new(disk.id.clone(), Box::new(crate::factory::SharedDisk(image)))
            .with_serial(&disk.id);
        let worker = QueueWorker::new(Box::new(block))
            .map_err(|e| unavailable("virtio-blk worker")(format!("disk `{}`: {e}", disk.id)))?;
        devices.push((disk.id.clone(), Box::new(worker)));
    }
    for nic in virtio_nics(desc) {
        let id = format!("nic-{}", nic.mac);
        let (NicAttachment::Stream { socket } | NicAttachment::StreamVnet { socket, .. }) =
            &nic.attachment
        else {
            return Err(invalid("a NIC of an apple machine is on a switch socket"));
        };
        let config = NetConfig {
            id: id.clone(),
            mac: parse_mac(&nic.mac)?,
            mtu: nic.mtu.unwrap_or(1500),
            switch: socket.clone(),
        };
        let net = match nic.attachment {
            NicAttachment::StreamVnet { .. } => {
                Net::with_offload(config, nic.attachment.queue_pairs())
            }
            _ => Net::new(config),
        }
        .map_err(|e| unavailable("virtio-net")(format!("nic {}: cannot connect: {e}", nic.mac)))?;
        devices.push((id, Box::new(net)));
    }
    Ok(devices)
}

/// `reg` of a node of `/arm-io`: its address in the child addresses of the
/// one range, and its size, in cells of two words.
fn arm_io_reg(address: u64, size: u64) -> Vec<u32> {
    let mut reg = Vec::new();
    reg.extend(cells64(address - map::ARM_IO));
    reg.extend(cells64(size));
    reg
}

/// The first I2C controller with the port controllers of the two type C
/// ports, as m1n1 finds them (card Z13, `src/tps6598x.c`): an `/arm-io`
/// child compatible with `i2c,s5l8940x` whose first child is compatible with
/// `usbc,manager`, and under it `hpm0` and `hpm1`, compatible with
/// `usbc,cd3217`, with their address in `hpm-iic-addr`. The name of the
/// manager node is vmlab-hv's own (V3 source 4); m1n1 reads its `hpm` index
/// from the last name.
fn i2c_node() -> Node {
    let manager = map::HPM.iter().enumerate().fold(
        Node::new("hpmBusManager").string("compatible", "usbc,manager"),
        |manager, (index, address)| {
            manager.with(
                Node::new(&format!("hpm{index}"))
                    .string("compatible", "usbc,cd3217")
                    .u32("hpm-iic-addr", u32::from(*address)),
            )
        },
    );
    Node::new("i2c0")
        .string("compatible", "i2c,s5l8940x")
        .cells("reg", &arm_io_reg(map::I2C, i2c::SIZE))
        .u32("clock-gates", PMGR_I2C0)
        .with(manager)
}

/// The node `<kind><port>` of the USB complex of a type C port for m1n1
/// (`src/usb.c`): its blocks in `reg`, and the power state of the port in
/// `clock-gates`. m1n1 takes the PHY's USB2 block from `atc-phy`'s first
/// `reg` and the pipe handler from `usb-drd`'s fourth; `dart-usb` has no
/// `mapper-usb` child, so m1n1 starts no USB gadget on it. The port with
/// a USB host on its cable is the exception ([`usb_gadget_dart_node`]).
fn usb_node(port: usize, kind: &str, blocks: &[(u64, u64)]) -> Node {
    let reg: Vec<u32> = blocks
        .iter()
        .flat_map(|(base, size)| arm_io_reg(*base, *size))
        .collect();
    let node = Node::new(&format!("{kind}{port}"))
        .cells("reg", &reg)
        .u32("clock-gates", PMGR_ATC_USB[port]);
    // m1n1 reads the compatible of each `atc-phy` to pick its fuses and
    // tunables, and v2.0.1, the stage 2 of a distribution, stops with a
    // panic on a node without one (card Z16, `src/kboot_atc.c`). It copies
    // each tunable into the Linux tree; without one it says that USB3 will
    // not work and leaves the tree's PHY without the properties that
    // mainline's `phy-apple-atc` refuses to probe without (card #1529).
    if kind == "atc-phy" {
        atcphy::ADT_TUNABLES.iter().fold(
            node.string("compatible", "atc-phy,t8103"),
            |node, (name, _)| node.bytes(name, &atcphy::adt_tunable_value()),
        )
    } else {
        node
    }
}

/// `dart-usb<port>` of the type C port with a USB host on its cable (phase
/// macos-m1 MC6p, card #2813), so that m1n1 starts its USB gadget there
/// (`usb_dart_init` of `src/usb.c`): the two DARTs of the port in `reg`,
/// of which m1n1 takes the second, the compatible that its DART code
/// knows, and the child `mapper-usb<port>` whose `reg` is the stream. The
/// names are those of m1n1's format strings; the stream is
/// [`DWC3_MACOS_STREAM`].
fn usb_gadget_dart_node(port: usize) -> Node {
    usb_node(
        port,
        "dart-usb",
        &[
            (map::DWC3_DART[port], map::DART_SIZE),
            (map::DWC3_DART_1[port], map::DART_SIZE),
        ],
    )
    .string("compatible", "dart,t8020")
    .with(Node::new(&format!("mapper-usb{port}")).u32("reg", DWC3_MACOS_STREAM as u32))
}

/// A local tunable of m1n1's form (`struct tunable_local` of
/// `src/tunables.c`): the offset, the size, the mask to clear and the value
/// to set. The PCIe host's are vmlab-hv's own (V3 source 4): one entry each
/// that clears and sets nothing at `offset`, a word the model stores, so
/// that m1n1 runs its whole bring-up of the host and changes nothing by it.
fn apcie_tunable(offset: u32) -> Vec<u8> {
    let mut entry = Vec::with_capacity(24);
    entry.extend_from_slice(&offset.to_le_bytes());
    entry.extend_from_slice(&4u32.to_le_bytes());
    entry.extend_from_slice(&0u64.to_le_bytes());
    entry.extend_from_slice(&0u64.to_le_bytes());
    entry
}

/// The PCIe host for m1n1 (card Z21, W2 `src/pcie.c`): `apcie`, compatible
/// with `apcie,t8103`, with `#ports`, the six shared blocks of its `reg`
/// (the ECAM, the core, the PHY, the PHY IP, the AXI block and the fuses)
/// and four for each port (its block, its LTSSM block, its PHY and, unread
/// on the T8103, the PHY IP again), its power state in `clock-gates`, the
/// two PHY IP tunables it refuses to go on without, and a `pci-bridge<n>`
/// child for each port with that port's four tunables and its speed.
fn apcie_node() -> Node {
    let mut blocks = vec![
        (map::APCIE_CONFIG, pcie::ECAM_SIZE),
        (map::APCIE_RC, pcie::RC_SIZE),
        (map::APCIE_PHY, 0x4000),
        (map::APCIE_PHY_IP, 0x4_0000),
        (map::APCIE_AXI, map::APCIE_AXI_SIZE),
        (atcphy::EFUSE, atcphy::EFUSE_SIZE),
    ];
    for port in 0..pcie::PORTS {
        blocks.extend([
            (map::APCIE_PORT[port], pcie::PORT_SIZE),
            (map::APCIE_LTSSM[port], 0x4000),
            (map::APCIE_PORT_PHY[port], 0x4000),
            (map::APCIE_PHY_IP, 0x4_0000),
        ]);
    }
    let reg: Vec<u32> = blocks
        .iter()
        .flat_map(|(base, size)| arm_io_reg(*base, *size))
        .collect();
    let node = Node::new("apcie")
        .string("compatible", "apcie,t8103")
        .u32("#ports", pcie::PORTS as u32)
        .cells("reg", &reg)
        .u32("clock-gates", PMGR_APCIE_GP)
        .bytes("apcie-phy-ip-pll-tunables", &apcie_tunable(0))
        .bytes("apcie-phy-ip-auspma-tunables", &apcie_tunable(4));
    (0..pcie::PORTS).fold(node, |node, port| {
        node.with(
            Node::new(&format!("pci-bridge{port}"))
                .bytes("apcie-config-tunables", &apcie_tunable(0x0))
                .bytes(
                    "pcie-rc-tunables",
                    &apcie_tunable(pcie::reg::DBI_RO_WR as u32),
                )
                .bytes("pcie-rc-gen3-shadow-tunables", &apcie_tunable(0x710))
                .bytes("pcie-rc-gen4-shadow-tunables", &apcie_tunable(0x80c))
                .u32("maximum-link-speed", 2),
        )
    })
}

/// The device tree of cards Z1 and Z2 (V4), as a table of nodes. Each value
/// names where it comes from (V3): W4 for an address of the Linux tree,
/// m1n1 for a name or a form that it reads, vmlab-hv for a value of our
/// own.
pub fn tree(desc: &MachineDescription) -> Node {
    let ram = desc.memory_mib << 20;
    let mut cpus = Node::new("cpus");
    for id in 0..desc.vcpus {
        // m1n1 finds the boot CPU by its `state` and takes its `cpu-id`;
        // it starts the others with the core and cluster of `reg` and the
        // address of `cpu-impl-reg` (`src/smp.c`).
        let mut impl_reg = Vec::new();
        impl_reg.extend(cells64(cpu_impl(id as usize)));
        impl_reg.extend(cells64(map::CPU_IMPL_SIZE));
        cpus = cpus.with(
            Node::new(&format!("cpu{id}"))
                .u32("cpu-id", id)
                .u32("reg", cpu::adt_reg(id as usize))
                .cells("cpu-impl-reg", &impl_reg)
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
    // m1n1 needs a unique chip number to make the USB4 router's UUID, and
    // stops the preparation of the Linux tree without one (`src/kboot.c`,
    // `rust/src/usb4.rs`).
    let mut sepfw = Vec::new();
    sepfw.extend(cells64(map::SEPFW));
    sepfw.extend(cells64(map::SEPFW_SIZE));
    // `memory-map` names the SEP firmware's range (card Z16): m1n1's
    // chainloader stops without it (`src/chainload.c`), and so does its
    // preparation of a Linux tree that names a SEP (`dt_set_sep`).
    // The display memory of card Z24 (I10): m1n1 reads each carveout as
    // two 64-bit words, its address and its size, from
    // `/chosen/carveout-memory-map`, and the framebuffer from `/vram`.
    let display = DisplayMemory::of(ram);
    let carveouts = display.iter().flat_map(|memory| &memory.carveouts).fold(
        Node::new("carveout-memory-map"),
        |node, (id, address, size)| {
            node.bytes(
                &format!("region-id-{id}"),
                &[address.to_le_bytes(), size.to_le_bytes()].concat(),
            )
        },
    );
    let chosen = Node::new("chosen")
        .u32("board-id", BOARD_ID)
        .u32("chip-id", CHIP_ID)
        .u64("unique-chip-id", identity(desc))
        .string("firmware-version", FIRMWARE_VERSION)
        .string("system-firmware-version", FIRMWARE_VERSION)
        .u64("dram-base", map::RAM)
        .u64("dram-size", ram)
        .with(Node::new("memory-map").cells("SEPFW", &sepfw))
        .with(carveouts);
    // The Broadcom function's address (card Z21), which m1n1 gives the
    // Linux tree's `ethernet0` as `local-mac-address` (`src/kboot.c`).
    let chosen = match ethernet_nic(desc).and_then(|nic| parse_mac(&nic.mac).ok()) {
        Some(mac) => chosen.bytes("mac-address-ethernet0", &mac),
        None => chosen,
    };
    let arm_io = Node::new("arm-io")
        .u32("#address-cells", 2)
        .u32("#size-cells", 2)
        .cells("ranges", &ranges)
        .with(
            Node::new("uart0")
                .string("device_type", "uart")
                .cells("reg", &arm_io_reg(map::UART0, uart::SIZE)),
        )
        // The DockChannel UART (card #1774, DK4), with no `compatible` as
        // in Apple's tree: m1n1 finds it by its path and takes the first
        // `reg` as a second console (`src/dockchannel_uart.c`); the second
        // is the interrupt block, as the published kernel code reads it.
        .with(
            Node::new("dockchannel-uart").cells(
                "reg",
                &[
                    arm_io_reg(map::DOCKCHANNEL, dockchannel::FIFO_SIZE),
                    arm_io_reg(map::DOCKCHANNEL_IRQ, dockchannel::IRQ_SIZE),
                ]
                .concat(),
            ),
        )
        // m1n1 picks the version of the AIC by the compatible
        // (`src/aic.c`), and takes the first `reg` of the power manager
        // and of the watchdog (`src/smp.c`, `src/wdt.c`).
        .with(
            Node::new("aic")
                .string("compatible", "aic,1")
                .cells("reg", &arm_io_reg(map::AIC, aic::SIZE)),
        )
        // The power manager tables of card Z13: one triple of `ps-regs`
        // (the first `reg`, offset 0) and the devices of `PMGR_DEVICES`,
        // with which m1n1 powers the I2C controller and the type C ports
        // up by their `clock-gates` (`src/pmgr.c`).
        .with(
            Node::new("pmgr")
                .cells("reg", &arm_io_reg(map::PMGR, pmgr::PMGR_SIZE))
                .cells("ps-regs", &[0, 0, 0])
                .bytes("devices", &pmgr_devices(has_agx(desc))),
        )
        .with(Node::new("wdt").cells("reg", &arm_io_reg(map::WDT, wdt::SIZE)))
        .with(i2c_node())
        .with(apcie_node())
        // The display's two DARTs (card Z24, I9): m1n1 locks `dart-disp0`
        // by its compatible and its first `reg` (`dart_lock_adt`), and its
        // display code names `dart-dcp` beside it.
        // m1n1's DCP code reads the DCP's stream from the `reg` of the
        // first child of `dart-dcp` (`dcp_init`, card Z29).
        .with(
            Node::new("dart-dcp")
                .string("compatible", "dart,t8020")
                .cells("reg", &arm_io_reg(map::DCP_DART, dart::SIZE))
                .with(Node::new("mapper-dcp").u32("reg", 0)),
        )
        .with(
            Node::new("dart-disp0")
                .string("compatible", "dart,t8020")
                .cells("reg", &arm_io_reg(map::DISP0_DART, dart::SIZE)),
        )
        // The DCP and the display of a J274 (card Z29, I12): m1n1 starts
        // the DCP's ASC from the first `reg` of `dcp` and reads RTKit's
        // `asc-dram-mask` from its first child, which names no firmware
        // segments (`src/dcp.c`, `src/rtkit.c`); `disp0` with `external`
        // makes m1n1 set the mode of the display through the DCP
        // (`display_init`). The names are a J274's; the values vmlab-hv's
        // own (V3 source 4).
        .with(
            Node::new("dcp")
                .string("compatible", "dcp,t8103")
                .cells("reg", &arm_io_reg(map::DCP, asc::SIZE))
                .with(Node::new("iop-dcp-nub").u64("asc-dram-mask", 0)),
        )
        .with(
            Node::new("disp0")
                .string("compatible", "disp0,t8103")
                .u32("external", 1),
        );
    let arm_io = (0..map::USB2PHY.len()).fold(arm_io, |arm_io, port| {
        arm_io
            .with(usb_node(
                port,
                "atc-phy",
                &[(map::USB2PHY[port], map::PHY_BLOCK)],
            ))
            .with(if desc.apple_typec_host.map(usize::from) == Some(port) {
                usb_gadget_dart_node(port)
            } else {
                usb_node(port, "dart-usb", &[(map::DWC3_DART[port], map::DART_SIZE)])
            })
            .with(usb_node(
                port,
                "usb-drd",
                &[
                    (map::DWC3[port], map::DWC3_SIZE),
                    (map::DWC3[port] + map::DWC3_APPLE, map::DWC3_APPLE_SIZE),
                    (map::DWC3_DART[port], map::DART_SIZE),
                    (map::PIPEHANDLER[port], map::PHY_BLOCK),
                ],
            ))
    });
    // The virtio-mmio transports of card Z7, each with the AIC interrupt
    // that m1n1 reads as one word (`dt_transfer_virtios`).
    let slots = virtio_disks(desc).count() + virtio_nics(desc).count();
    let arm_io = (0..slots).fold(arm_io, |arm_io, slot| {
        let (base, irq) = virtio_slot(slot);
        arm_io.with(
            Node::new(&format!("virtio{slot}"))
                .string("compatible", "virtio,mmio")
                .cells("reg", &arm_io_reg(base, mmio::SIZE))
                .u32("interrupts", irq as u32),
        )
    });
    // The ANS2 and its SART for m1n1's own NVMe driver (card Z16), which
    // the chainloader of a distribution's stage 1 reads the disk with
    // (`src/nvme.c`, `src/sart.c`, `src/asc.c`): `ans` with the ASC at
    // its first `reg` (the mailbox at +0x8000) and the NVMe block at its
    // fourth, which a T8103 also uses for the NVMMU, and a first child
    // with `asc-dram-mask` 0 (`src/rtkit.c`: the coprocessor sees
    // physical addresses); `sart-ans` with `sart-version` 2 (K4). The
    // second and third `reg` are the mailbox and the SART, vmlab-hv's own
    // order (V3 source 4): m1n1 reads neither.
    let arm_io = if desc.disks.iter().any(|disk| disk.bus == DiskBus::AppleNvme) {
        let reg: Vec<u32> = [
            (map::ANS_ASC, asc::SIZE),
            (map::ANS_ASC + 0x8000, 0x4000),
            (map::SART, sart::SIZE),
            (map::ANS_NVME, ans::NVME_SIZE),
        ]
        .iter()
        .flat_map(|(base, size)| arm_io_reg(*base, *size))
        .collect();
        arm_io
            .with(
                Node::new("ans")
                    .cells("reg", &reg)
                    .with(Node::new("iop-ans-nub").u64("asc-dram-mask", 0)),
            )
            .with(
                Node::new("sart-ans")
                    .cells("reg", &arm_io_reg(map::SART, sart::SIZE))
                    .u32("sart-version", 2),
            )
    } else {
        arm_io
    };
    // The GPU of card GZ2, with its regions below the display memory.
    let arm_io = match agx_regions(desc, ram).filter(|_| has_agx(desc)) {
        Some(regions) => arm_io.with(sgx_node(regions)),
        None => arm_io,
    };
    // The last node of the tree is a leaf of the root. m1n1's loop over
    // the children of a node (`ADT_FOREACH_CHILD`) reads the header after
    // its last child, and its reader refuses one past the end of the tree
    // with a panic: so the last node is in no node whose children m1n1
    // walks (`/cpus`, `/arm-io`, `/chosen`), and has no children (finding
    // of card Z1, U1). `/chosen` has a child since card Z16, so an empty
    // leaf of vmlab-hv's own name (V3 source 4) ends the tree.
    Node::new("device-tree")
        .u32("#address-cells", 2)
        .u32("#size-cells", 2)
        .string("model", MODEL)
        .string("target-type", TARGET_TYPE)
        // m1n1 copies both into the Linux tree, and stops without them.
        .string("manufacturer", MANUFACTURER)
        .string(
            "serial-number",
            &format!("VM{:010X}", identity(desc) & 0xff_ffff_ffff),
        )
        .with(cpus)
        .with(arm_io)
        .with(chosen)
        .with(vram_node(display.as_ref()))
        .with(Node::new("vmlab"))
}

/// `/vram`, the boot framebuffer for m1n1's display code (card Z24, I10):
/// its `reg` in the cells of the root, which has no `ranges` above it.
fn vram_node(display: Option<&DisplayMemory>) -> Node {
    let node = Node::new("vram");
    match display {
        Some(memory) => {
            let (base, size) = memory.vram;
            let mut reg = Vec::new();
            reg.extend(cells64(base));
            reg.extend(cells64(size));
            node.cells("reg", &reg)
        }
        None => node,
    }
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
/// With `gpu` the GPU's UAT regions are below the framebuffer, and
/// outside `mem_size` too (card GZ2).
pub fn boot_stage(
    file: &[u8],
    adt: &Node,
    ram: u64,
    cmdline: &str,
    gpu: bool,
) -> Result<BootStage, String> {
    let image = macho::parse(file)?;
    let base = image.base();
    let span = image.end() - base;
    let framebuffer = framebuffer_base(ram).ok_or("RAM has no room for the framebuffer")?;
    let display = DisplayMemory::of(ram).ok_or("RAM has no room for the display memory")?;
    // What the boot stage keeps for the display (card Z24) is outside the
    // memory it hands on, as iBoot keeps its carveouts, and so are the
    // GPU's regions below it (card GZ2).
    let ram_end = if gpu {
        gpu_regions(ram)
            .ok_or("RAM has no room for the GPU's regions")?
            .handoff
    } else {
        display.tables
    };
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
        mem_size: ram_end - map::RAM,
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
    loads.extend(display.loads());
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

/// Read a file of the boot of `desc`, at most `limit` bytes.
fn read_boot_file(name: &str, path: &std::path::Path, limit: u64) -> Result<Vec<u8>, VmmError> {
    // The m1n1 of a template can be in a shared store.
    let unread = |e| invalid(format!("{name} {}: {e}", path.display()));
    let mut file = vmlab_disk::shared::open(path).map_err(unread)?;
    if file.metadata().map_err(unread)?.len() > limit {
        return Err(invalid(format!(
            "{name} {} is larger than {limit} bytes",
            path.display()
        )));
    }
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes).map_err(unread)?;
    Ok(bytes)
}

/// Boot images, named ranges (HM2) and optional DockChannel AIC input (DI3).
/// The images, the address names of the tree, the dock channel's
/// interrupt, the boot remaps of the display's DARTs ([`dart_remaps`]),
/// the PMP's device information from the tree's perf domains (card #2871,
/// [`pmp_device_information`]) and the types of the ANS2's namespaces
/// ([`namespace_types`]), and the read-only region that the memory
/// controller holds for a kernel under the page table monitor
/// ([`kernel_collection::monitors::read_only`]), and the slices of the
/// idle DARTs' address filters ([`filter_slices`]), and the entries of
/// the ANS2's queues ([`queue_entries`]).
type Staged = (
    Images,
    Vec<(u64, u64, String)>,
    Option<usize>,
    Vec<(u64, usize)>,
    Vec<u8>,
    Vec<(u32, u32)>,
    Option<(u64, u64)>,
    Vec<(&'static str, u8)>,
    Option<u32>,
);

/// The types of the ANS2's namespaces, each the number of a namespace and
/// its type (card #3104, G660): the first two of the three numbers that the
/// property `namespaces` of the user's `/arm-io/ans` has for each. Empty for
/// a tree without it, as ours for m1n1.
fn namespace_types(adt: &Node) -> Vec<(u32, u32)> {
    adt.at("/arm-io/ans")
        .and_then(|node| node.property("namespaces"))
        .map(|bytes| {
            let words = bytes.as_chunks::<4>().0.iter();
            let words: Vec<u32> = words.map(|word| u32::from_le_bytes(*word)).collect();
            let entries = words.as_chunks::<3>().0.iter();
            entries.map(|&[number, kind, _]| (number, kind)).collect()
        })
        .unwrap_or_default()
}

/// The entries of an I/O queue of the ANS2 (card #3260, G1510): the
/// property `nvme-queue-entries` of the user's `/arm-io/ans`, which a tree
/// of macOS 27 has and one of 13.5 has not. `None` without it, and for a
/// number that no queue can have.
fn queue_entries(adt: &Node) -> Option<u32> {
    let bytes = adt.at("/arm-io/ans")?.property("nvme-queue-entries")?;
    let entries = u32::from_le_bytes(*bytes.first_chunk()?);
    (2..=0x1_0000).contains(&entries).then_some(entries)
}

/// The device information that the PMP's firmware writes at
/// `Configure` (card #2871): from the property `perf-domains` of the
/// tree's `/arm-io/pmgr`, the guest's own names; empty without one. With
/// the description's `apple_pmp_clpc_name` (card #2915), the user's, the
/// CLPC's device name is one more record of the second list. The name is
/// a secret of the user's: no log line or error holds it, only whether it
/// is set.
fn pmp_device_information(adt: &Node, desc: &MachineDescription) -> Result<Vec<u8>, VmmError> {
    let clpc = match &desc.apple_pmp_clpc_name {
        None => {
            log::info!(
                "PMP: CLPC device name unset in the host config; the second CPU cluster stays idle \
                 (see the manual)"
            );
            None
        }
        Some(name) => {
            let bytes = name.bytes().ok_or_else(|| {
                invalid(format!(
                    "apple_pmp_clpc_name is set and is not {} printable ASCII characters",
                    vmlab_hv_proto::machine::ApplePmpName::LEN
                ))
            })?;
            log::info!("PMP: CLPC device name set; the PMP's device information carries it");
            Some(bytes)
        }
    };
    Ok(adt
        .at("/arm-io/pmgr")
        .and_then(|node| node.property(pmp::PERF_DOMAINS))
        .map(|domains| pmp::device_information(domains, clpc))
        .unwrap_or_default())
}

fn images(desc: &MachineDescription) -> Result<Staged, VmmError> {
    match &desc.boot {
        Boot::Kernel {
            kernel, cmdline, ..
        } => {
            let file = read_boot_file("kernel", kernel, MAX_MACHO)?;
            let stage = boot_stage(
                &file,
                &tree(desc),
                desc.memory_mib << 20,
                cmdline,
                has_agx(desc),
            )
            .map_err(|e| invalid(format!("kernel {}: {e}", kernel.display())))?;
            log::info!(
                "apple: the boot stage loads {} at {:#x}, the ADT at {:#x}, the boot arguments at {:#x}",
                kernel.display(),
                map::IMAGE,
                map::ADT,
                stage.boot_args
            );
            Ok((
                Images {
                    loads: stage.loads,
                    entry: stage.entry,
                    x0: stage.boot_args,
                    secondary: None,
                    entry_state: None,
                },
                Vec::new(),
                None,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
                map::IDLE_DART_FILTER_SLICES.to_vec(),
                None,
            ))
        }
        Boot::AppleKernelCollection {
            kernelcache,
            trust_cache,
            sep_firmware,
            device_tree,
            root_ramdisk,
            monitors,
            cmdline,
            ..
        } => kernel_collection_images(
            desc,
            BootSet {
                kernelcache,
                trust_cache,
                sep_firmware,
                device_tree: device_tree.as_deref(),
                root_ramdisk: root_ramdisk
                    .as_ref()
                    .map(|root| (root.image.as_path(), root.trust_cache.as_path())),
                monitors: monitors
                    .as_ref()
                    .map(|monitors| (monitors.sptm.as_path(), monitors.txm.as_path())),
            },
            cmdline,
            kernel_collection::random_slide(),
            random_bytes,
        ),
        _ => Err(invalid(
            "an apple machine boots an m1n1 Mach-O or a kernel collection",
        )),
    }
}

/// The macOS release whose GPU firmware interface the guest speaks (card
/// #3261): what the boot names. A boot with the monitors that names none is
/// of no known release, for 13.5 has no monitors. `None` leaves the
/// interface of 13.5.
fn gpu_release(boot: &Boot) -> Option<&str> {
    match boot {
        Boot::AppleKernelCollection {
            release: Some(release),
            ..
        } => Some(release),
        Boot::AppleKernelCollection {
            monitors: Some(_), ..
        } => Some("with monitors and no `release` in its boot"),
        _ => None,
    }
}

/// Whether the SEP's credential manager says that a request it does not know
/// failed, and does not stay silent (card #3712): on a boot with the monitors,
/// which only macOS 27 has. 13.5 sends such requests too and keeps what it had.
fn unknown_credentials_fail(boot: &Boot) -> bool {
    matches!(
        boot,
        Boot::AppleKernelCollection {
            monitors: Some(_),
            ..
        }
    )
}

/// The files of a macOS boot set (phase macos-m1, L2, V1).
#[derive(Clone, Copy)]
struct BootSet<'a> {
    kernelcache: &'a std::path::Path,
    trust_cache: &'a std::path::Path,
    sep_firmware: &'a std::path::Path,
    /// The user's tree file; without it the boot stage hands the kernel the
    /// tree of the m1n1 path.
    device_tree: Option<&'a std::path::Path>,
    /// The RAM disk of a RAM disk root and its trust cache (B6a); without
    /// it the boot stage loads no RAM disk.
    root_ramdisk: Option<(&'a std::path::Path, &'a std::path::Path)>,
    /// The page table monitor and the trusted execution monitor (card
    /// #3258), for a kernel that runs under them.
    monitors: Option<(&'a std::path::Path, &'a std::path::Path)>,
}

/// The interface that the display coprocessors speak and its checksum (card
/// #3267), by the release that the boot set names and never by a guess: `None`
/// where the machine then has no display. A release that the model has no table
/// of is refused by name.
fn dcp_interface(
    desc: &MachineDescription,
) -> Result<Option<(&'static iomfb::Table, u32)>, VmmError> {
    let Boot::AppleKernelCollection {
        release, monitors, ..
    } = &desc.boot
    else {
        return Ok(Some((&iomfb::V13_5, 0)));
    };
    let value = match &desc.apple_dcp_interface {
        None => None,
        // The value is never in an error.
        Some(value) => Some(value.number().ok_or_else(|| {
            invalid(format!(
                "apple_dcp_interface is set and is not a hexadecimal number of at most {} digits",
                vmlab_hv_proto::machine::AppleDcpInterface::DIGITS
            ))
        })?),
    };
    let table = match release.as_deref() {
        None if monitors.is_some() => return Ok(None),
        // The releases of 13 have one interface.
        None | Some("13.7.8") => &iomfb::V13_5,
        Some(release) => iomfb::table_of(release).map_err(invalid)?,
    };
    // The interface with a checksum is the one of the kernels with monitors.
    if table.checksum != monitors.is_some() {
        return Err(invalid(format!(
            "the boot set is said to be of macOS {}, and its monitors say another release",
            release.as_deref().unwrap_or(table.version)
        )));
    }
    Ok(match (table.checksum, value) {
        (false, _) => Some((table, 0)),
        (true, value) => value.map(|value| (table, value)),
    })
}

/// Fill `bytes` from the host's random source. Without one the bytes stay
/// zeros, with a warning.
fn random_bytes(bytes: &mut [u8]) {
    let mut done = 0;
    while done < bytes.len() {
        // SAFETY: the rest of `bytes`, a writable buffer of that length.
        let read =
            unsafe { libc::getrandom(bytes[done..].as_mut_ptr().cast(), bytes.len() - done, 0) };
        if read <= 0 {
            log::warn!("apple: getrandom failed: the random seed of the tree is zeros");
            bytes.fill(0);
            return;
        }
        done += read as usize;
    }
}

/// Where the bytes of the DockChannel UART go (card #1774): a log beside
/// the serial log, `serial.log` giving `serial.dockchannel.log`.
pub fn dockchannel_log(serial_log: &std::path::Path) -> std::path::PathBuf {
    let stem = serial_log
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "serial".into());
    serial_log.with_file_name(format!("{stem}.dockchannel.log"))
}

/// The machine's map that V4 checks the user's tree against (phase
/// macos-m1, card MC4): every node of a device at a fixed address that this
/// machine models, by the name m1n1 reads, with the addresses and
/// interrupts of `asahi:W4` (the Linux tree of the T8103), the same that our
/// own tree gives m1n1. A `reg` entry is checked at each index that m1n1
/// reads it at (T2: `src/nvme.c`, `sart.c`, `usb.c`, `pcie.c`, `smc.c`,
/// `dart.c`); an interrupt at its index where the node has one, and else as
/// one that the node's `interrupts` holds, where no open text fixes their
/// order (the mailboxes of the SMC, the ANS2 and the GPU, and the NVMe
/// block's). What is not checked, and why:
///
/// - the other entries of our own tree, vmlab-hv's own order (V3 source 4),
///   which a real tree need not share; among them `apcie`'s PHY, PHY IP,
///   AXI and fuse blocks, whose addresses only m1n1 gives, and its port
///   entries, whose stride m1n1 computes from the length of the tree's
///   `reg` and `#ports`;
/// - the SMC's SRAM, the second `reg` of our own tree's `smc`: the real
///   tree's node has three entries and none is the SRAM (MC2, D2);
/// - the interrupts of the USB, PCIe and DART nodes: their order in the ADT
///   is in no open text, and the Linux tree gives each controller one;
/// - the clock and pin blocks: m1n1 reads no node of them, and W4 gives
///   addresses inside blocks whose ADT base no open text fixes;
/// - the CPU implementation registers: vmlab-hv's own addresses (MC7, H4);
/// - the virtio-mmio transports and the test devices: vmlab-hv's own, in no
///   real tree.
pub fn model_map(desc: &MachineDescription) -> Vec<macos_tree::Expect> {
    use macos_tree::Expect;
    let node = |path: String, regs: &[(usize, u64)], interrupts: &[(usize, usize)]| Expect {
        path,
        regs: regs.to_vec(),
        interrupts: interrupts
            .iter()
            .map(|(index, irq)| (*index, *irq as u32))
            .collect(),
        among: Vec::new(),
    };
    let among = |first: usize, count: usize| (first..first + count).map(|irq| irq as u32);
    let mut expects = vec![
        node(
            "/arm-io/uart0".into(),
            &[(0, map::UART0)],
            &[(0, map::UART0_IRQ)],
        ),
        node("/arm-io/aic".into(), &[(0, map::AIC)], &[]),
        // The FIFO and the interrupt block, in the order of the published
        // kernel code (DQ3, card #1774).
        node(
            "/arm-io/dockchannel-uart".into(),
            &[(0, map::DOCKCHANNEL), (1, map::DOCKCHANNEL_IRQ)],
            &[],
        ),
        // The SEP's block at the node's first `reg` (card #2723). The
        // device drives no interrupt, so none is checked.
        node("/arm-io/sep".into(), &[(0, map::SEP)], &[]),
        node("/arm-io/pmgr".into(), &[(0, map::PMGR)], &[]),
        node("/arm-io/wdt".into(), &[(0, map::WDT)], &[(0, map::WDT_IRQ)]),
        // The three SPMI controllers (card #2738, MC6p): the registers at
        // the first `reg`, the AIC line at the second of `interrupts` (T1).
        // The second queue at the second `reg` (card #2778, MC6z).
        node(
            "/arm-io/nub-spmi".into(),
            &[(0, map::SPMI), (1, map::SPMI_QUEUE2[0])],
            &[(1, map::SPMI_IRQ)],
        ),
        node(
            "/arm-io/nub-spmi1".into(),
            &[(0, map::NUB_SPMI1), (1, map::SPMI_QUEUE2[1])],
            &[(1, map::NUB_SPMI1_IRQ)],
        ),
        node(
            "/arm-io/aop-spmi1".into(),
            &[(0, map::AOP_SPMI1), (1, map::SPMI_QUEUE2[2])],
            &[(1, map::AOP_SPMI1_IRQ)],
        ),
        node("/arm-io/dart-dcp".into(), &[(0, map::DCP_DART)], &[]),
        node("/arm-io/dart-disp0".into(), &[(0, map::DISP0_DART)], &[]),
        // The DARTs of the second display coprocessor (card YC3).
        node("/arm-io/dart-dcpext".into(), &[(0, map::DCPEXT_DART)], &[]),
        node(
            "/arm-io/dart-dispext0".into(),
            &[(0, map::DISPEXT0_DART)],
            &[],
        ),
        // The PCIe host's ECAM and core block (`pcie.c`: `config_idx` 0 and
        // `rc_idx` 1 of the T8103).
        node(
            "/arm-io/apcie".into(),
            &[(0, map::APCIE_CONFIG), (1, map::APCIE_RC)],
            &[],
        ),
    ];
    // The SMC's ASC at the first `reg`, and its mailbox's four interrupts.
    // The SRAM window is a region of our map and not checked: the real
    // tree's `smc` has three `reg` entries, none of them the SRAM (MC2, D2),
    // where our own tree gives m1n1 the SRAM at the second.
    let mut smc = node("/arm-io/smc".into(), &[(0, map::SMC)], &[]);
    smc.among.extend(among(map::SMC_IRQ, 4));
    expects.push(smc);
    expects.extend((0..map::I2C_COUNT).map(|index| {
        node(
            format!("/arm-io/i2c{index}"),
            &[(0, map::I2C + index as u64 * map::I2C_STRIDE)],
            &[(0, map::I2C_IRQ + index)],
        )
    }));
    // The SPI controller of the NOR flash (card #2784).
    expects.push(node(
        "/arm-io/spi1".into(),
        &[(0, map::SPI1)],
        &[(0, map::SPI1_IRQ)],
    ));
    // Each type C port: the PHY's first `reg`, the DART's first, and the
    // DWC3's first and fourth (`usb.c`).
    for port in 0..map::USB2PHY.len() {
        expects.push(node(
            format!("/arm-io/atc-phy{port}"),
            &[(0, map::USB2PHY[port])],
            &[],
        ));
        expects.push(node(
            format!("/arm-io/dart-usb{port}"),
            &[(0, map::DWC3_DART[port])],
            &[],
        ));
        expects.push(node(
            format!("/arm-io/usb-drd{port}"),
            &[(0, map::DWC3[port]), (3, map::PIPEHANDLER[port])],
            &[],
        ));
    }
    if matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        // The PMP's ASC and its mailbox's four interrupts (card #2802).
        let mut pmp = node("/arm-io/pmp".into(), &[(0, map::PMP)], &[]);
        pmp.among.extend(among(map::PMP_MBOX_IRQ, 4));
        expects.push(pmp);
    }
    if desc.disks.iter().any(|disk| disk.bus == DiskBus::AppleNvme) {
        // m1n1 reads the ASC at the first `reg` of `ans` and the NVMe
        // block at its fourth (`src/nvme.c`), and the SART at the first of
        // `sart-ans` (`src/sart.c`).
        let mut ans = node(
            "/arm-io/ans".into(),
            &[(0, map::ANS_ASC), (3, map::ANS_NVME)],
            &[],
        );
        ans.among.extend(among(map::ANS_MBOX_IRQ, 4));
        ans.among.push(map::ANS_IRQ as u32);
        expects.push(ans);
        expects.push(node("/arm-io/sart-ans".into(), &[(0, map::SART)], &[]));
    }
    if has_gpu_coprocessor(desc) {
        // The GPU of card GZ2: its `sgx`, and its coprocessor's ASC with the
        // four interrupts of its mailbox.
        expects.push(node("/arm-io/sgx".into(), &[(0, map::SGX)], &[]));
        let mut asc = node("/arm-io/gfx-asc".into(), &[(0, map::GPU_ASC)], &[]);
        asc.among.extend(among(map::GPU_MBOX_IRQ, 4));
        expects.push(asc);
    }
    expects
}

/// The boot of a macOS kernel collection (phase macos-m1, L2): the files
/// of the boot set read and unwrapped, laid out with the slide `slide`.
/// The user's tree, when the set names one, is checked against the
/// machine (V4) and filled (V3), with `seed` as the random source.
fn kernel_collection_images(
    desc: &MachineDescription,
    files: BootSet<'_>,
    cmdline: &str,
    slide: u64,
    seed: fn(&mut [u8]),
) -> Result<Staged, VmmError> {
    let BootSet {
        kernelcache,
        trust_cache,
        sep_firmware,
        device_tree,
        root_ramdisk,
        monitors,
    } = files;
    let read = |name: &str,
                path: &std::path::Path,
                limit: u64,
                parse: fn(&[u8]) -> Result<Vec<u8>, String>| {
        let file = read_boot_file(name, path, limit)?;
        parse(&file).map_err(|e| invalid(format!("{name} {}: {e}", path.display())))
    };
    let file = read_boot_file("kernelcache", kernelcache, MAX_MACHO)?;
    let kc = boot_set::kernel_collection(&file)
        .map_err(|e| invalid(format!("kernelcache {}: {e}", kernelcache.display())))?;
    // The kernel file says whether it runs under the monitors (card #3258).
    let monitored = kernel_collection::monitors::wants_monitors(&kc.image);
    if monitored != monitors.is_some() {
        return Err(invalid(format!(
            "kernelcache {}: {}",
            kernelcache.display(),
            if monitored {
                "this kernel runs under the page table monitor and the trusted execution \
                 monitor, and the boot names no `monitors`"
            } else {
                "this kernel runs under no monitor, and the boot names `monitors`"
            }
        )));
    }
    let monitors = match monitors {
        None => None,
        Some((sptm, txm)) => {
            let image = |name: &str, path: &std::path::Path| {
                let file = read_boot_file(name, path, MAX_MACHO)?;
                boot_set::monitor(&file)
                    .map_err(|e| invalid(format!("{name} {}: {e}", path.display())))
            };
            Some((image("monitors sptm", sptm)?, image("monitors txm", txm)?))
        }
    };
    // The trust cache region holds the trust cache of the root (B1): with
    // a RAM disk root the one of the RAM disk, and the one of the system
    // volume is not loaded.
    let (ramdisk, trust) = match root_ramdisk {
        Some((image, its_trust_cache)) => (
            // The file's container adds a few bytes to the image.
            read(
                "root_ramdisk image",
                image,
                boot_set::MAX_RAMDISK as u64 + 4096,
                boot_set::ramdisk,
            )?,
            read(
                "root_ramdisk trust_cache",
                its_trust_cache,
                boot_set::MAX_TRUST_CACHE as u64,
                boot_set::trust_cache,
            )?,
        ),
        None => (
            Vec::new(),
            read(
                "trust_cache",
                trust_cache,
                boot_set::MAX_TRUST_CACHE as u64,
                boot_set::trust_cache,
            )?,
        ),
    };
    let sep = read(
        "sep_firmware",
        sep_firmware,
        boot_set::MAX_SEP_FIRMWARE as u64,
        boot_set::sep_firmware,
    )?;
    let (adt, node_names) = match device_tree {
        Some(path) => {
            let filled = user_tree(desc, path, monitored, seed)?;
            let names = macos_tree::address_names(&filled);
            (filled, names)
        }
        None => (tree(desc), Vec::new()),
    };
    // DI3, DU2: use the tree's first interrupt. Without it the guest polls.
    let dock_irq = adt
        .at("/arm-io/dockchannel-uart")
        .and_then(|node| node.property("interrupts"))
        .map(|bytes| {
            bytes
                .first_chunk()
                .map(|cell| u32::from_le_bytes(*cell) as usize)
                .filter(|irq| *irq < aic::IRQS)
                .ok_or_else(|| invalid("device_tree: invalid dockchannel-uart interrupt"))
        })
        .transpose()?;
    let remaps = dart_remaps(&adt);
    let slices = filter_slices(&adt);
    let device_info = pmp_device_information(&adt, desc)?;
    let namespaces = namespace_types(&adt);
    let queue_entries = queue_entries(&adt);
    let stage = match &monitors {
        None => kernel_collection::stage(
            &kc.image,
            &trust,
            &sep,
            &ramdisk,
            &adt,
            desc.memory_mib << 20,
            cmdline,
            slide,
        ),
        Some((sptm, txm)) => {
            let mut keys = [[0; kernel_collection::monitors::KEY]; 2];
            keys.iter_mut().for_each(|key| seed(key));
            kernel_collection::monitors::stage(
                &kc.image,
                sptm,
                txm,
                &trust,
                &sep,
                &ramdisk,
                &adt,
                desc.memory_mib << 20,
                cmdline,
                &keys,
            )
        }
    }
    .map_err(|e| invalid(format!("kernelcache {}: {e}", kernelcache.display())))?;
    log::info!(
        "apple: the boot stage enters the kernel collection {} ({}, {} files, {} bytes{}) at \
         {:#x}, the boot arguments at {:#x}, virt_base {:#x}",
        kernelcache.display(),
        kc.kind.as_deref().unwrap_or("a plain Mach-O"),
        kc.image.entries.len(),
        kc.size,
        if kc.unpacked {
            ", unpacked from LZFSE"
        } else {
            ""
        },
        stage.entry,
        stage.boot_args,
        stage.args.virt_base
    );
    for (name, address, size) in &stage.memory_map {
        log::info!("apple: memory-map {name} at {address:#x}, {size:#x} bytes");
    }
    crate::guest_trace::set_regions(if monitors.is_some() {
        kernel_collection::monitors::trace_regions(&stage)
    } else {
        kernel_collection::trace_regions(&kc.image, &stage)
    });
    let read_only = monitors
        .is_some()
        .then(|| kernel_collection::monitors::read_only(&stage));
    Ok((
        Images {
            loads: stage.loads,
            entry: stage.entry,
            x0: stage.boot_args,
            secondary: None,
            entry_state: Some(kernel_collection::entry_state),
        },
        node_names,
        dock_irq,
        remaps,
        device_info,
        namespaces,
        read_only,
        slices,
        queue_entries,
    ))
}

/// A disk image as the APFS reader's source.
struct ImageSource(crate::factory::SharedImage);

impl vmlab_hv_firmware::apple::apfs::Source for ImageSource {
    fn size(&self) -> u64 {
        self.0.lock().size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), String> {
        self.0
            .lock()
            .read_at(offset, buf)
            .map_err(|e| format!("reading {} bytes at {offset}: {e}", buf.len()))
    }
}

/// The system volume on the machine's `apple_nvme` disk, for `boot-uuid`
/// and `apfs-preboot-uuid` of `/chosen` (card #2782, stops S6 and S7):
/// read from the disk
/// at this start through a read-only open that ends before the ANS2 opens
/// the disk. A disk with no container or no single system volume, as a new
/// empty one, gives none, and the line says why with no value of the disk
/// (V6).
fn boot_volume(
    desc: &MachineDescription,
) -> Option<vmlab_hv_firmware::apple::apfs::write::disk::BootVolume> {
    use vmlab_hv_firmware::apple::apfs::write::disk::BootVolumeError;

    let disk = desc
        .disks
        .iter()
        .find(|disk| disk.bus == DiskBus::AppleNvme)?;
    let mut reader = disk.clone();
    reader.read_only = true;
    let found = crate::factory::open_image(&reader)
        .map_err(|e| BootVolumeError::NoRoot(e.reason))
        .and_then(|image| {
            vmlab_hv_firmware::apple::apfs::write::disk::boot_volume(&ImageSource(image))
        });
    match found {
        Ok(volume) => {
            log::info!(
                "apple: the disk `{}` has a system volume, and `/chosen` names it as the root",
                disk.id
            );
            Some(volume)
        }
        Err(e @ BootVolumeError::UnreadableVolume) => {
            log::warn!("apple: `/chosen` names no root volume: {e}");
            None
        }
        Err(BootVolumeError::NoRoot(e)) => {
            log::info!(
                "apple: `/chosen` names no root volume: the disk `{}` has no system volume of APFS ({e})",
                disk.id
            );
            None
        }
    }
}

/// The user's tree at `path`, read (V1), filled (V3) and then checked
/// against the machine (V4): the check sees what the fills wrote, as a
/// `chip-id` of zeros that iBoot fills (MC2, D1). What the fills did is logged by names and counts: no
/// value of the user's tree is in a line (V6).
fn user_tree(
    desc: &MachineDescription,
    path: &std::path::Path,
    monitored: bool,
    seed: fn(&mut [u8]),
) -> Result<Node, VmmError> {
    let failed = |e: String| invalid(format!("device_tree {}: {e}", path.display()));
    let file = read_boot_file("device_tree", path, boot_set::MAX_DEVICE_TREE as u64)?;
    let foreign = boot_set::device_tree(&file).map_err(failed)?;
    let ram = desc.memory_mib << 20;
    let framebuffer = framebuffer_base(ram)
        .ok_or_else(|| failed("RAM has no room for the framebuffer".into()))?;
    let panic =
        panic_base(ram).ok_or_else(|| failed("RAM has no room for the panic region".into()))?;
    let iboot = if monitored {
        IbootMemory::under_monitors(ram)
    } else {
        IbootMemory::of(ram)
    }
    .ok_or_else(|| failed("RAM has no room for the boot stage's regions".into()))?;
    let (pt_regions, io_ranges) = (iboot.pt_regions(), iboot.io_ranges());
    let gpu_regions = iboot.gpu_regions();
    let boot = boot_volume(desc);
    // What authenticates the root (card MC12d, stop S9): the line says
    // whether the disk gave it, and why not, with no value of it (V6).
    let root_auth = boot.as_ref().and_then(|volume| match &volume.auth {
        Ok(auth) => {
            log::info!(
                "apple: `/chosen` hands the kernel the root hash of the system volume ({} bytes) and the name of its snapshot",
                auth.blob.len()
            );
            Some(macos_tree::RootAuth {
                snapshot: &auth.snapshot,
                blob: &auth.blob,
            })
        }
        Err(e) => {
            log::info!("apple: `/chosen` hands the kernel no root hash: {e}");
            None
        }
    });
    // The board's cryptex ticket (card #3100): with it the machine says
    // Reduced Security. The line has no value of the ticket (V6).
    let cryptex_ticket = match boot.as_ref().and_then(|volume| volume.ticket.as_ref()) {
        Some(Ok(hash)) => {
            log::info!(
                "apple: the disk has the board's cryptex ticket, and `/chosen/asmb` says Reduced Security with its hash"
            );
            Some(*hash)
        }
        Some(Err(e)) => {
            log::warn!("apple: the board's cryptex ticket on the disk is not used: {e}");
            None
        }
        None => None,
    };
    let dcp = dcp_interface(desc)?;
    match dcp {
        Some((table, _)) if monitored => log::info!(
            "apple: the two display coprocessors speak the interface of macOS {}",
            table.version
        ),
        Some(_) => {}
        None => log::warn!(
            "apple: the tree says no loaded firmware for the two display coprocessors, so the machine has no display (G1462): the boot names no release, or the host configuration has no `dcp_interface` for it"
        ),
    }
    let inputs = macos_tree::Inputs {
        ram_base: map::RAM,
        ram_size: ram,
        chip_id: CHIP_ID,
        unique_chip_id: identity(desc),
        ethernet0: ethernet_nic(desc).and_then(|nic| parse_mac(&nic.mac).ok()),
        framebuffer: (framebuffer, FB_SIZE),
        panic_region: (panic, PANIC_SIZE),
        pt_regions: &pt_regions,
        io_ranges: &io_ranges,
        gpu_regions: &gpu_regions,
        gpu_firmware: iboot.gpu_firmware,
        // The coprocessor is the ANS2's, which the machine has with its
        // `apple_nvme` disk.
        ans_firmware: desc
            .disks
            .iter()
            .any(|disk| disk.bus == DiskBus::AppleNvme)
            .then_some(iboot.ans_firmware),
        // Both display coprocessors are on every machine of the path. The
        // driver of 27.3.1 panics on a firmware whose interface is another
        // (card #3258, G1462): without the interface of the boot set no
        // firmware is loaded in them.
        dcp_firmware: dcp.is_some().then_some(iboot.dcp_firmware),
        pmp_firmware: iboot.pmp_firmware,
        boot_uuid: boot.as_ref().map(|volume| volume.chosen_uuid()),
        root_auth,
        cryptex_ticket,
        gpu: has_agx(desc),
        monitored,
        vcpus: desc.vcpus,
        seed,
    };
    let filled = macos_tree::fill(&foreign, &inputs).map_err(failed)?;
    let machine = macos_tree::Identity {
        target_type: TARGET_TYPE,
        chip_id: CHIP_ID,
    };
    let missing = macos_tree::check(&filled.tree, &model_map(desc), &machine).map_err(failed)?;
    macos_tree::check_cpus(&filled.tree, desc.vcpus).map_err(failed)?;
    // A node that the removal table took out is named below with its
    // reason, not as a node the file lacks.
    for node in missing
        .iter()
        .filter(|node| !filled.removed.iter().any(|(path, _)| path == *node))
    {
        log::info!("apple: the device tree has no {node}, a device of this machine (V4)");
    }
    log::info!(
        "apple: the device tree {}: {} template properties, {} written by V3, {} pending, {} \
         zeroed",
        path.display(),
        foreign.templates.len(),
        filled.written.len(),
        filled.pending.len(),
        filled.zeroed.len()
    );
    for (removed, reason) in &filled.removed {
        log::info!("apple: {}", macos_tree::removal_line(removed, reason));
    }
    for (node, name, reason) in &filled.recounted {
        log::info!("apple: {}", macos_tree::recount_line(node, name, reason));
    }
    for (node, name, card) in &filled.pending {
        log::info!("apple: the device tree's {node} {name} stays as the file has it: {card}");
    }
    for (node, name) in &filled.zeroed {
        log::debug!(
            "apple: the device tree's {node} {name} is a template that no row fills: zeros"
        );
    }
    Ok(filled.tree)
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

/// How a display coprocessor or the display reaches memory through stream
/// 0 of its DART (card #2804): a window, which serves the TLB of the last
/// invalidation, or a walk of the tables at each access.
#[derive(Clone)]
enum DisplayDma {
    Window(vmlab_hv_devices::GuestMemory),
    Walk(Arc<Mutex<Dart>>),
}

impl DisplayDma {
    fn walk(dart: Arc<Mutex<Dart>>) -> Self {
        Self::Walk(dart)
    }

    /// A write of the device behind the stream.
    fn write(&self) -> vmlab_hv_devices::apple::rtkit::Dma {
        match self.clone() {
            Self::Window(window) => Arc::new(move |iova, bytes: &[u8]| {
                use vm_memory::{Bytes, GuestAddress};
                window.write_slice(bytes, GuestAddress(iova)).is_ok()
            }),
            Self::Walk(dart) => {
                Arc::new(move |iova, bytes: &[u8]| dart.lock().dma_write(0, iova, bytes))
            }
        }
    }

    /// A read of the device behind the stream.
    fn read(&self) -> vmlab_hv_devices::apple::iomfb::DmaRead {
        match self.clone() {
            Self::Window(window) => Arc::new(move |iova, bytes: &mut [u8]| {
                use vm_memory::{Bytes, GuestAddress};
                window.read_slice(bytes, GuestAddress(iova)).is_ok()
            }),
            Self::Walk(dart) => {
                Arc::new(move |iova, bytes: &mut [u8]| dart.lock().dma_read(0, iova, bytes))
            }
        }
    }

    /// A read of the display, which goes on while the driver has taken the
    /// stream's tables away ([`Dart::display_read`]).
    fn display_read(&self) -> vmlab_hv_devices::apple::iomfb::DmaRead {
        match self.clone() {
            Self::Window(_) => self.read(),
            Self::Walk(dart) => {
                Arc::new(move |iova, bytes: &mut [u8]| dart.lock().display_read(0, iova, bytes))
            }
        }
    }

    /// The display's own read of a surface that a swap names, for its
    /// faults alone ([`Dart::display_fetch`]). A window reports no read.
    fn display_fetch(&self) -> Option<vmlab_hv_devices::apple::iomfb::DmaRead> {
        match self.clone() {
            Self::Window(_) => None,
            Self::Walk(dart) => Some(Arc::new(move |iova, bytes: &mut [u8]| {
                dart.lock().display_fetch(0, iova, bytes.len() as u64)
            })),
        }
    }
}

/// An EPIC endpoint of the DCP that the machine leaves out of the DCP's map
/// under a macOS kernel collection although the description lists it
/// (phase macos-m1, card #2878, MS6b). The rows are the endpoints whose
/// client in that kernel waits without end at its start for a service
/// that this machine does not have, so that its nub holds the IOKit
/// registry busy and the kernel panics with a busy timeout. The boot log
/// names each with its reason, as it names a row of
/// [`macos_tree::REMOVALS`]. Under m1n1 the list is taken as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DcpEndpointRemoval {
    pub endpoint: vmlab_hv_proto::machine::AppleDcpEndpoint,
    /// Why the endpoint is outside the goal line.
    pub reason: &'static str,
}

/// The endpoints of [`DcpEndpointRemoval`].
///
/// `hdcp` (MS6b, runs h1 to h10 of card #2878): its client, the HDCP
/// session proxy of the DisplayPort, never ends its start. It waits in the
/// kernel before it sends anything, also with the DPTX port's proxy
/// registered and with `hdcp-parent` taken off both DCP nodes. With the
/// SEP model's endpoint `0x0e` named `hdcp` the SEP's HDCP manager starts
/// and asks the SEP with messages that no open text describes, and the
/// proxy still waits. HDCP, the content protection of a display link, is
/// no part of a stage up to the goal line.
pub const DCP_ENDPOINT_REMOVALS: &[DcpEndpointRemoval] = &[DcpEndpointRemoval {
    endpoint: vmlab_hv_proto::machine::AppleDcpEndpoint::Hdcp,
    reason: "the HDCP session proxy of the macOS kernel waits at its start without end for \
             the HDCP service of the SEP, which the SEP model does not have and no open text \
             describes, and holds the registry busy (MS6b): the content protection of a \
             display link is no part of a stage up to the goal line",
}];

/// The endpoints of `listed` that the DCP maps, in their order, and the
/// rows of [`DCP_ENDPOINT_REMOVALS`] that took one out. `macos` is a boot
/// of a macOS kernel collection: without it every listed endpoint stays.
pub fn dcp_endpoints(
    listed: &[vmlab_hv_proto::machine::AppleDcpEndpoint],
    macos: bool,
) -> (
    Vec<vmlab_hv_proto::machine::AppleDcpEndpoint>,
    Vec<&'static DcpEndpointRemoval>,
) {
    let removal = |endpoint| {
        DCP_ENDPOINT_REMOVALS
            .iter()
            .find(|row| macos && row.endpoint == endpoint)
    };
    let kept = listed
        .iter()
        .copied()
        .filter(|endpoint| removal(*endpoint).is_none())
        .collect();
    let removed = listed
        .iter()
        .filter_map(|endpoint| removal(*endpoint))
        .collect();
    (kept, removed)
}

/// The display's two DARTs on their shared interrupt, each translating its
/// streams of [`DISPLAY_STREAMS`] through the boot stage's tables from
/// power-on, and the DCP behind its ASC mailbox, its DMA through stream 0
/// of `dcp_dart` (card Z24, I4, I9). The DCP comes back with a reader of
/// stream 0 of `disp0_dart`, through which the display reads the surfaces
/// of its swaps (card Z26).
///
/// The two DARTs of the external display are beside them on their own
/// shared interrupt (card #2757, MC6v). With `iboot`, the boot of a macOS
/// kernel collection, all four translate the streams of [`TABLE_REGIONS`]
/// through the tables of [`IbootMemory`] from power-on. Without it the
/// external pair translates nothing: the m1n1 path's tree does not name
/// it.
#[allow(clippy::too_many_arguments)]
fn display_parts(
    ram: &GuestRam,
    aic: &Arc<Mutex<Aic>>,
    ram_size: u64,
    iboot: Option<&IbootMemory>,
    remaps: &[(u64, usize)],
    interface: (&'static iomfb::Table, u32),
    lead: &Lead,
    unserved: &[vmlab_hv_proto::machine::AppleDcpEndpoint],
    monitored: bool,
    place: &mut impl FnMut(u64, u64, Arc<Mutex<dyn BusDevice>>) -> Result<(), VmmError>,
    files: &mut Vec<Arc<Mutex<dyn ResetSnapshot>>>,
) -> Result<(Arc<Mutex<Asc>>, vmlab_hv_devices::apple::iomfb::DmaRead), VmmError> {
    let memory = DisplayMemory::of(ram_size)
        .ok_or_else(|| invalid("RAM has no room for the display memory"))?;
    let shared = |irq: usize| {
        Arc::new(SharedLine {
            line: Aic::irq_line(aic, irq),
            high: Mutex::new(0),
        })
    };
    let lines = [shared(map::DISP_DART_IRQ), shared(map::DISPEXT_DART_IRQ)];
    const DARTS: [u64; 4] = [
        map::DCP_DART,
        map::DISP0_DART,
        map::DCPEXT_DART,
        map::DISPEXT0_DART,
    ];
    let mut darts = DARTS
        .into_iter()
        .enumerate()
        .map(|(n, base)| {
            let mut dart = Dart::new(format!("apple/dart@{base:x}"), ram.device_mem.clone(), true);
            dart.set_irq(Arc::new(SharedInput {
                shared: lines[n / 2].clone(),
                bit: 1 << (n % 2),
            }));
            let streams: Vec<(usize, u32)> = match iboot {
                Some(iboot) => iboot.boot_streams(base),
                None => DISPLAY_STREAMS
                    .iter()
                    .enumerate()
                    .filter(|(_, (dart, _))| *dart == base)
                    .map(|(stream, (_, sid))| (*sid, dart::ttbr(memory.l1(stream))))
                    .collect(),
            };
            dart.set_boot_streams(&streams);
            // What iBoot leaves in the REMAP registers (card #2804).
            let remapped: Vec<(usize, usize)> = remaps
                .iter()
                .filter(|(dart, _)| *dart == base)
                .map(|(_, stream)| (*stream, 0))
                .collect();
            if !remapped.is_empty() {
                dart.set_boot_remaps(&remapped);
            }
            // The DART of each display subsystem says the lock of CONFIG
            // (card #2812, stop D10).
            if DISPLAY_DARTS_WITH_LOCK.contains(&base) {
                dart.set_lock();
            }
            dart
        })
        .collect::<Vec<_>>();
    let darts: Vec<Arc<Mutex<Dart>>> = darts
        .drain(..)
        .map(|dart| Arc::new(Mutex::new(dart)))
        .collect();
    // Under a macOS kernel collection both DCPs and the display read and
    // write through the tables as they are at each access: the 13.5
    // kernel maps RTKit's buffers and invalidates nothing, so a window
    // misses them (card #2804, a trace: the system log's entry did not
    // translate). On the m1n1 path each is a window.
    let [dcp, surfaces, second] = [0, 1, 2].map(|n| -> Result<DisplayDma, VmmError> {
        if iboot.is_some() {
            return Ok(DisplayDma::walk(darts[n].clone()));
        }
        let window = darts[n]
            .lock()
            .window(0)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "dart",
                reason: format!("the display's DART at {:#x}: {e}", DARTS[n]),
            })?;
        Ok(DisplayDma::Window(window))
    });
    let (dcp, surfaces, second) = (dcp?, surfaces?, second?);
    let (surfaces, fetch) = (surfaces.display_read(), surfaces.display_fetch());
    for (base, dart) in DARTS.into_iter().zip(darts) {
        place(base, dart::SIZE, dart.clone())?;
        files.push(dart);
    }
    let (dma, read) = (dcp.write(), dcp.read());
    // The endpoints that the description lists beside the four are in the
    // DCP's map and refuse every command (phase macos-m1, card YC4), but
    // those of [`DCP_ENDPOINT_REMOVALS`] under a macOS kernel collection.
    let (unserved, removed) = dcp_endpoints(unserved, iboot.is_some());
    for row in removed {
        log::info!(
            "apple: the DCP leaves the listed endpoint `{}` out of its map (MS6b): {}",
            row.endpoint.name(),
            row.reason
        );
    }
    let unserved = &unserved[..];
    let mut dcp = Asc::dcp_with(format!("apple/dcp@{:x}", map::DCP), dma, read, unserved)
        .speaking(interface.0, interface.1)
        .leading_with(lead.clone())
        .under_monitors(monitored)
        .keeping_with(surfaces.clone());
    if let Some(fetch) = fetch {
        dcp = dcp.fetching_with(fetch);
    }
    // Under a macOS kernel collection iBoot leaves both DCPs running
    // (card #2804, V3ac).
    if iboot.is_some() {
        dcp = dcp.running_at_handover();
    }
    if !unserved.is_empty() {
        let names: Vec<&str> = unserved.iter().map(|endpoint| endpoint.name()).collect();
        log::info!(
            "apple: the DCP announces {} EPIC endpoints it has no service for: {}",
            names.len(),
            names.join(", ")
        );
    }
    dcp.mailbox().set_irqs(std::array::from_fn(|n| {
        Aic::irq_line(aic, map::DCP_IRQ + n)
    }));
    let dcp = Arc::new(Mutex::new(dcp));
    place(map::DCP, asc::SIZE, dcp.clone())?;
    files.push(dcp.clone());
    log::info!(
        "apple: the DCP at {:#x}, its DARTs at {:#x} and {:#x}, the display memory from {:#x}",
        map::DCP,
        map::DCP_DART,
        map::DISP0_DART,
        memory.tables
    );
    // The second display coprocessor (card YC3): the same model with no
    // display connected, after the first among the files.
    second_dcp(
        aic,
        second,
        interface,
        lead,
        iboot.is_some(),
        monitored,
        place,
        files,
    )?;
    Ok((dcp, surfaces))
}

/// The second display coprocessor (phase macos-m1, card YC3 of MC16, YD7):
/// `dcpext` behind its ASC mailbox, a second instance of the DCP's model
/// with no display connected, its DMA through `bus`, stream 0 of
/// `dart-dcpext`. Its two DARTs are placed with the first pair
/// (`display_parts`, card #2757). Our own ADT of the m1n1 path does not
/// name the coprocessor, so m1n1 and Linux find it only through a tree
/// that does.
#[allow(clippy::too_many_arguments)]
fn second_dcp(
    aic: &Arc<Mutex<Aic>>,
    bus: DisplayDma,
    interface: (&'static iomfb::Table, u32),
    lead: &Lead,
    handover: bool,
    monitored: bool,
    place: &mut impl FnMut(u64, u64, Arc<Mutex<dyn BusDevice>>) -> Result<(), VmmError>,
    files: &mut Vec<Arc<Mutex<dyn ResetSnapshot>>>,
) -> Result<(), VmmError> {
    let (dma, read) = (bus.write(), bus.read());
    let mut dcpext = Asc::dcp_without_display(format!("apple/dcpext@{:x}", map::DCPEXT), dma, read)
        .speaking(interface.0, interface.1)
        .leading_with(lead.clone())
        .under_monitors(monitored);
    if handover {
        dcpext = dcpext.running_at_handover();
    }
    dcpext.mailbox().set_irqs(std::array::from_fn(|n| {
        Aic::irq_line(aic, map::DCPEXT_IRQ + n)
    }));
    let dcpext = Arc::new(Mutex::new(dcpext));
    place(map::DCPEXT, asc::SIZE, dcpext.clone())?;
    files.push(dcpext);
    log::info!(
        "apple: the second DCP at {:#x}, its DARTs at {:#x} and {:#x}, no display connected",
        map::DCPEXT,
        map::DCPEXT_DART,
        map::DISPEXT0_DART
    );
    Ok(())
}

/// The DWC3 host of a type C port (card Z14): the front end, its xHCI
/// core, and its two DARTs.
struct UsbPort {
    dwc3: Arc<Mutex<Dwc3>>,
    xhci: Arc<Mutex<XhciController>>,
    darts: [Arc<Mutex<Dart>>; 2],
    /// The root port of the USB network adapter, when the port has one in
    /// a root port of its own.
    adapter_root_port: Option<u8>,
}

/// The root ports of a type C port's xHCI core that hold the devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootPorts {
    /// The USB network adapter's.
    pub adapter: u8,
    /// The one of the hub of the keyboard and the tablet.
    pub hub: u8,
}

impl RootPorts {
    /// On the m1n1 path the core has qemu-xhci's eight root ports, and
    /// the adapter and the hub each take a USB 2 one (cards Z14, Z17).
    /// Under a macOS kernel the core has the two root ports of the tree
    /// (MC7d, Y19), and one USB 2 root port holds what the port has.
    pub const fn of(macos: bool) -> Self {
        if macos {
            Self {
                adapter: TYPE_C_USB2_PORT,
                hub: TYPE_C_USB2_PORT,
            }
        } else {
            Self {
                adapter: TABLET_PORT,
                hub: INPUT_HUB_ROOT_PORT,
            }
        }
    }
}

/// The MAC address of the Broadcom function that a kernel collection gets
/// when the description has no bcm57762 NIC (card #2778, MC6z): made up,
/// locally administered.
pub const UNPLUGGED_ETHERNET_MAC: &str = "52:54:00:57:76:02";

/// The identity of the xHCI behind port 1 of the PCIe host (card #2778,
/// MC6z): the model's own xHCI with its own IDs (qemu-xhci's, mark D), as
/// a PCI Express endpoint behind a link. The controller of a real J274 is
/// another one; a guest drives this one by its class code.
pub const PCIE_XHCI: PciIdentity = PciIdentity {
    id: 0x000d_1b36,
    revision: 1,
    subsystem: 0x1100_1af4,
    endpoint: true,
};

/// The size of the BAR of the xHCI behind port 1 of the PCIe host under a
/// macOS kernel collection (phase macos-m1, MC7f, stop G4): 64 KiB in
/// place of qemu-xhci's 16 KiB. The tree of the J274 names the part of a
/// real machine, an FL1100, in `compatible` of `pcie-xhci` and in the
/// property name `usb-fl1100-gpe-index`, and the driver of macOS 13.5
/// goes by that name, not by the PCI IDs: before
/// it starts the controller it reads and writes three words of the BAR
/// from 0x8094 to 0x80ec ([`PCIE_XHCI_VENDOR_END`]), which are no xHCI
/// registers. Behind a BAR of 16 KiB they are two 16 KiB pages past the
/// kernel's mapping of the BAR, in whatever the kernel mapped there: a
/// write into another device, or, where that mapping is read-only (the
/// third `reg` of `/arm-io/pmp` in the runs of #2806), a data abort of the
/// kernel. The model has no register there: the bytes read 0 and take no
/// write, and the driver goes on to start the controller (mark TR, run
/// `f1`). The size is ours (mark D): the smallest power of two that holds
/// the offsets and is a whole number of the kernel's pages.
pub const PCIE_XHCI_BAR: u64 = 0x1_0000;
/// The end of the last word that the driver of macOS 13.5 touched past
/// the xHCI registers (run `f1` of MC7f, our model's log of the offsets).
pub const PCIE_XHCI_VENDOR_END: u64 = 0x80ec + 4;

/// The PCIe host of card Z21 on the bus: its ECAM, core and port blocks,
/// its two windows, the AXI block m1n1 names, a DART in front of each port
/// (stream [`pcie::FUNCTION_SID`] of port 2's is the Broadcom function's
/// DMA), and the function itself when `ethernet` names one.
///
/// Card #2778 (phase macos-m1, MC6z): an xHCI with no device is behind
/// port 1, where a J274 has the controller of its USB-A sockets. The ADT
/// names it (`pcie-xhci`), and the kernel of macOS panics when the link of
/// that port does not come up ("link training timeout"). Its DMA is
/// stream [`pcie::FUNCTION_SID`] of the port's DART. It is returned: the
/// machine polls it, and a snapshot from before this card has no section
/// of it.
///
/// With `macos` (a macOS kernel collection boots) and no NIC in the
/// description, the Broadcom function is behind port 2 all the same, with
/// no cable (the same card): the ADT of a J274 names it (`lan-1gb`), and
/// the kernel of macOS panics when the link of that port does not come up,
/// as for port 1. A Linux guest finds its port empty as before. With
/// `macos` the xHCI has the BAR of [`PCIE_XHCI_BAR`] (MC7f); the m1n1 path
/// keeps qemu-xhci's.
fn apcie_host(
    ram: &GuestRam,
    aic: &Arc<Mutex<Aic>>,
    ethernet: Option<&Nic>,
    macos: bool,
    place: &mut impl FnMut(u64, u64, Arc<Mutex<dyn BusDevice>>) -> Result<(), VmmError>,
    files: &mut Vec<Arc<Mutex<dyn ResetSnapshot>>>,
) -> Result<Arc<Mutex<XhciController>>, VmmError> {
    let unavailable = |e: vmlab_hv_devices::DeviceError| VmmError::DeviceUnavailable {
        device: "dart",
        reason: format!("the PCIe host: {e}"),
    };
    let darts: Vec<Arc<Mutex<Dart>>> = (0..pcie::PORTS)
        .map(|port| {
            let mut dart = Dart::new(
                format!("apple/dart-apcie{port}"),
                ram.device_mem.clone(),
                true,
            );
            dart.set_irq(Aic::irq_line(aic, map::APCIE_DART_IRQ[port]));
            // The tree asks for access region protection on the DART of
            // each port, and the 13.5 kernel checks PARAMS1 for it (card
            // #2757).
            dart.set_access_region_protection();
            Arc::new(Mutex::new(dart))
        })
        .collect();
    let irqs: Vec<Arc<pcie::PortIrq>> = (0..pcie::PORTS)
        .map(|port| {
            pcie::PortIrq::new(
                port,
                Aic::irq_line(aic, map::APCIE_PORT_IRQ[port]),
                aic.clone(),
            )
        })
        .collect();
    let roots: Vec<Arc<Mutex<PciRoot>>> = (0..pcie::PORTS)
        .map(|_| Arc::new(Mutex::new(PciRoot::virt(0))))
        .collect();
    let mut function = None;
    // The function's MAC address and, with a NIC of the description, the
    // switch socket of its cable.
    let ethernet = match ethernet {
        Some(nic) => {
            let NicAttachment::Stream { socket } = &nic.attachment else {
                return Err(invalid(
                    "the bcm57762 NIC of an apple machine is on a switch socket",
                ));
            };
            Some((nic.mac.clone(), Some(socket.clone())))
        }
        None if macos => Some((UNPLUGGED_ETHERNET_MAC.to_string(), None)),
        None => None,
    };
    if let Some((mac, socket)) = ethernet {
        let port = map::APCIE_ETHERNET_PORT;
        let memory = darts[port]
            .lock()
            .window(pcie::FUNCTION_SID as usize)
            .map_err(unavailable)?;
        let mut tg3 = Tg3::new(
            format!("apple/bcm57762-{mac}"),
            parse_mac(&mac)?,
            memory,
            irqs[port].intx(0),
            irqs[port].clone(),
        )
        .map_err(|e| VmmError::DeviceUnavailable {
            device: "nic",
            reason: format!("nic {mac}: the Broadcom function: {e}"),
        })?;
        if macos {
            // As for the xHCI below: the kernel enables no stream and
            // invalidates nothing after it maps (card #3277, stop G1700).
            darts[port]
                .lock()
                .set_streams_enabled_at_power_on(1 << pcie::FUNCTION_SID);
            tg3.set_bus(Arc::new(DartBus {
                dart: darts[port].clone(),
                stream: pcie::FUNCTION_SID as usize,
            }));
        }
        let tg3 = Arc::new(Mutex::new(tg3));
        match socket {
            Some(socket) => {
                Tg3::start(&tg3, socket);
                log::info!(
                    "apple: the Broadcom function of nic {mac} behind port {port} of the PCIe \
                     host"
                );
            }
            None => log::info!(
                "apple: the Broadcom function behind port {port} of the PCIe host, with no \
                 cable: the description has no bcm57762 NIC"
            ),
        }
        roots[port]
            .lock()
            .add_device_at(0, 0, tg3.clone())
            .map_err(VmmError::Other)?;
        function = Some(tg3);
    }
    let xhci = {
        let port = map::APCIE_XHCI_PORT;
        let memory = darts[port]
            .lock()
            .window(pcie::FUNCTION_SID as usize)
            .map_err(unavailable)?;
        let mut xhci = XhciController::new(
            "apple/pcie-xhci",
            memory,
            irqs[port].clone(),
            Some(irqs[port].intx(0)),
        );
        xhci.present_as(PCIE_XHCI);
        if macos {
            xhci.set_bar_size(PCIE_XHCI_BAR).map_err(unavailable)?;
            // The 13.5 kernel gives the function's stream its tables
            // and sets translate in its TCR, and never writes
            // STREAMS_ENABLE (run `j5`: no write of the register), as on
            // the DART of a type C port's controller (MC6y, Y2). It maps
            // a buffer and invalidates nothing, so the window above
            // never learns of the page: the tables are walked at each
            // access (MC7f, Y24).
            darts[port]
                .lock()
                .set_streams_enabled_at_power_on(1 << pcie::FUNCTION_SID);
            xhci.set_bus(Arc::new(DartBus {
                dart: darts[port].clone(),
                stream: pcie::FUNCTION_SID as usize,
            }));
        }
        // No device: the tablet and the keyboard of the machine are on the
        // type C ports.
        xhci.detach(TABLET_PORT).map_err(unavailable)?;
        let xhci = Arc::new(Mutex::new(xhci));
        roots[port]
            .lock()
            .add_device_at(0, 0, xhci.clone())
            .map_err(VmmError::Other)?;
        log::info!("apple: an xHCI with no device behind port {port} of the PCIe host");
        xhci
    };
    let host = Arc::new(Mutex::new(pcie::ApplePcie::new(roots.clone(), irqs)));
    let region = |block| -> Arc<Mutex<dyn BusDevice>> {
        Arc::new(Mutex::new(pcie::Region {
            host: host.clone(),
            block,
        }))
    };
    place(
        map::APCIE_CONFIG,
        pcie::ECAM_SIZE,
        region(pcie::Block::Ecam),
    )?;
    place(map::APCIE_RC, pcie::RC_SIZE, region(pcie::Block::Rc))?;
    for port in 0..pcie::PORTS {
        place(
            map::APCIE_PORT[port],
            pcie::PORT_SIZE,
            region(pcie::Block::Port(port)),
        )?;
        // The port's LTSSM block (card #2778, MC6z): its debug tracer is
        // done and empty.
        place(
            map::APCIE_LTSSM[port],
            pcie::LTSSM_SIZE,
            Arc::new(Mutex::new(pcie::Ltssm)),
        )?;
    }
    place(
        map::APCIE_MMIO64,
        map::APCIE_MMIO64_SIZE,
        Arc::new(Mutex::new(pcie::Window::new(
            roots.clone(),
            map::APCIE_MMIO64,
        ))),
    )?;
    place(
        map::APCIE_MMIO32,
        map::APCIE_MMIO32_SIZE,
        Arc::new(Mutex::new(pcie::Window::new(roots, map::APCIE_MMIO32_PCI))),
    )?;
    let axi = Arc::new(Mutex::new(RegisterFile::named(
        map::APCIE_AXI_SIZE,
        format!("apple/regs@{:x}", map::APCIE_AXI),
    )));
    place(map::APCIE_AXI, map::APCIE_AXI_SIZE, axi.clone())?;
    files.push(axi);
    for (port, dart) in darts.into_iter().enumerate() {
        place(map::APCIE_DART[port], dart::SIZE, dart.clone())?;
        files.push(dart);
    }
    files.push(host);
    if let Some(tg3) = function {
        files.push(tg3);
    }
    Ok(xhci)
}

/// The MSI sink of a DWC3's xHCI, which no guest can turn on: the front
/// end has no configuration space for the guest to reach.
struct NoMsi;

impl vmlab_hv_devices::MsiSink for NoMsi {
    fn signal(&self, _: vmlab_hv_devices::MsiMessage) {}
}

/// One AIC interrupt that two devices share, high while either drives it:
/// the two DARTs of a DWC3 (`t8103.dtsi` gives both the same).
struct SharedLine {
    line: Arc<dyn IrqLine>,
    high: Mutex<u8>,
}

/// One device's input of a [`SharedLine`].
struct SharedInput {
    shared: Arc<SharedLine>,
    bit: u8,
}

impl IrqLine for SharedInput {
    fn set_level(&self, high: bool) {
        let mut sources = self.shared.high.lock();
        if high {
            *sources |= self.bit;
        } else {
            *sources &= !self.bit;
        }
        self.shared.line.set_level(*sources != 0);
    }
}

/// The DWC3 host of type C port `port` (card Z14, N18): the xHCI core with
/// no device in it but `adapter`, its DMA through stream [`DWC3_STREAM`] of
/// the first DART, its interrupt the controller's AIC IRQ; and the two
/// DARTs, with bypass, on their shared IRQ. `adapter` is a USB network
/// function on the switch (N20), in the first USB 2 root port, where the
/// xHCI core had its tablet: the port that a high-speed device plugged
/// into the type C port is on. `input` is the USB keyboard and the tablet
/// of the description, behind a hub in the next USB 2 root port (card
/// Z17, N19, and its F2).
fn usb_port(
    ram: &GuestRam,
    aic: &Arc<Mutex<Aic>>,
    port: usize,
    adapter: Option<&Nic>,
    input: UsbInput,
    macos: bool,
    host_link: Option<Arc<AtomicBool>>,
) -> Result<UsbPort, VmmError> {
    let unavailable = |device: &'static str| {
        move |e: vmlab_hv_devices::DeviceError| VmmError::DeviceUnavailable {
            device,
            reason: format!("type C port {port}: {e}"),
        }
    };
    let shared = Arc::new(SharedLine {
        line: Aic::irq_line(aic, map::DWC3_DART_IRQ[port]),
        high: Mutex::new(0),
    });
    let mut darts = [0, 1].map(|n| {
        let mut dart = Dart::new(
            format!("apple/dart-usb{port}-{n}"),
            ram.device_mem.clone(),
            true,
        );
        dart.set_irq(Arc::new(SharedInput {
            shared: shared.clone(),
            bit: 1 << n,
        }));
        // The tree's `dart-options` of `dart-usb<n>` asks for access
        // region protection, and the 13.5 kernel of macOS compares
        // PARAMS1 with it (card #2775, as card #2757 for the PCIe ports).
        dart.set_access_region_protection();
        dart
    });
    let window = darts[0].window(DWC3_STREAM).map_err(unavailable("dart"))?;
    if macos {
        // The 13.5 kernel never writes STREAMS_ENABLE (MC6y, Y2): the
        // stream of the tree's mapper is enabled from power-on, and the
        // TCR that the kernel writes decides.
        for dart in &mut darts {
            dart.set_streams_enabled_at_power_on(1 << DWC3_MACOS_STREAM);
        }
    }
    let darts = darts.map(|dart| Arc::new(Mutex::new(dart)));
    let mut xhci = XhciController::new(
        format!("apple/xhci{port}"),
        window,
        Arc::new(NoMsi),
        Some(Aic::irq_line(aic, map::DWC3_IRQ[port])),
    );
    xhci.detach(TABLET_PORT).map_err(unavailable("xhci"))?;
    if macos {
        // The tree's two port nodes under `usb-drd<n>` are root port 1,
        // the USB 2 port, and root port 2, the USB 3 port, and the 13.5
        // kernel looks at these two alone (MC7d, Y19).
        xhci.as_type_c_host().map_err(unavailable("xhci"))?;
        // The tree's node has four interrupts, one for each interrupter,
        // and the kernel sends the events of transfers to a secondary
        // one (MC7d, Y20).
        xhci.set_interrupter_lines(
            (1..map::DWC3_INTERRUPTERS)
                .map(|n| Aic::irq_line(aic, map::DWC3_IRQ[port] + n))
                .collect(),
        );
        xhci.set_bus(Arc::new(DartBus {
            dart: darts[1].clone(),
            stream: DWC3_MACOS_STREAM,
        }));
        // The 13.5 kernel resets a root port again when the reset change
        // comes before a root port's reset time has passed (MC7e, Y22).
        xhci.set_port_reset_time(ROOT_PORT_RESET);
    }
    let roots = RootPorts::of(macos);
    // Under a macOS kernel the controller has one USB 2 root port: an
    // adapter beside the input devices is behind their hub.
    let has_hub = input.keyboard || input.tablet || input.audio.is_some();
    let behind_hub = roots.adapter == roots.hub && has_hub;
    let mut hub_adapter: Option<Box<dyn UsbDevice>> = None;
    let mut adapter_root_port = None;
    if let Some(nic) = adapter {
        let NicAttachment::Stream { socket } = &nic.attachment else {
            return Err(invalid(
                "a USB NIC of an apple machine is on a switch socket",
            ));
        };
        let connection =
            Connection::new(Some(socket.clone())).map_err(|e| VmmError::DeviceUnavailable {
                device: "nic",
                reason: format!("nic {}: the USB network function: {e}", nic.mac),
            })?;
        let mac = parse_mac(&nic.mac)?;
        let function: Box<dyn UsbDevice> = match nic.model {
            NicModel::Lan9514 => Box::new(Smsc95xx::new(mac, connection)),
            _ => Box::new(Lan78xx::new(mac, connection)),
        };
        if behind_hub {
            // Stays with the hub, which goes into the one USB 2 root port.
            hub_adapter = Some(function);
        } else {
            xhci.attach(roots.adapter, function)
                .map_err(unavailable("xhci"))?;
            adapter_root_port = Some(roots.adapter);
        }
        log::info!(
            "apple: the USB network function of nic {} in type C port {port}",
            nic.mac
        );
    }
    if has_hub {
        // A generic USB 2.0 hub, the one that phase raspi plugs into the
        // boards without a hub of their own (Q4 of that phase).
        let mut hub = Hub::new(crate::raspi::USB2514_HUB);
        if input.keyboard {
            hub.attach(
                KEYBOARD_HUB_PORT,
                Box::new(
                    // macOS sets an idle rate, and each report costs the
                    // emulated guest milliseconds (card #2923).
                    Keyboard::new(input_serial(port, "68284", KEYBOARD_HUB_PORT)).quiet_at_rest(),
                ),
            )
            .map_err(unavailable("xhci"))?;
            log::info!("apple: the USB keyboard behind the hub in type C port {port}");
        }
        if input.tablet {
            hub.attach(
                TABLET_HUB_PORT,
                Box::new(Tablet::new(input_serial(port, "28754", TABLET_HUB_PORT))),
            )
            .map_err(unavailable("xhci"))?;
            log::info!("apple: the USB tablet behind the hub in type C port {port}");
        }
        if let Some(function) = hub_adapter.take() {
            hub.attach(ADAPTER_HUB_PORT, function)
                .map_err(unavailable("xhci"))?;
        }
        if let Some(host) = input.audio {
            log::info!(
                "apple: the USB sound device behind the hub in type C port {port}, to the {} \
                 backend",
                host.name()
            );
            let serial = input_serial(port, "audio", AUDIO_HUB_PORT);
            hub.attach(AUDIO_HUB_PORT, Box::new(UsbAudio::new(serial, host)))
                .map_err(unavailable("xhci"))?;
        }
        xhci.attach(roots.hub, Box::new(hub))
            .map_err(unavailable("xhci"))?;
    }
    let xhci = Arc::new(Mutex::new(xhci));
    let dwc3 = Dwc3::named(xhci.clone(), "apple");
    // A USB host on the cable (MC6p, card #2813): the device half, whose
    // DMA goes through the stream that m1n1 takes for its gadget, the
    // `reg` of `mapper-usb<n>` on the second DART of the port.
    let dwc3 = match host_link {
        Some(link) => {
            log::info!("apple: a USB host is on the cable of type C port {port}");
            dwc3.with_device_side(
                Arc::new(DartBus {
                    dart: darts[1].clone(),
                    stream: DWC3_MACOS_STREAM,
                }),
                link,
                format!("apple/usb{port}"),
            )
        }
        None => dwc3,
    };
    let dwc3 = Arc::new(Mutex::new(dwc3));
    Ok(UsbPort {
        dwc3,
        xhci,
        darts,
        adapter_root_port,
    })
}

/// The devices behind the hub of a type C port: the USB input devices (card
/// Z17, N19), and the sound device with the host backend that it plays into
/// (card #3429).
#[derive(Clone, Default)]
struct UsbInput {
    keyboard: bool,
    tablet: bool,
    audio: Option<Arc<dyn HostAudio>>,
}

/// The serial number of a USB device behind the hub, in the form of the input
/// devices of the other machines (`builder::hid_serial`): their prefix, the
/// type C port, the hub's root port and the device's port on the hub.
fn input_serial(port: usize, prefix: &str, hub_port: u8) -> String {
    format!("{prefix}-apple-typec{port}-{INPUT_HUB_ROOT_PORT}.{hub_port}")
}

/// The check of the GPU's late writes (card #3179), when `VMLAB_HV_LOG`
/// lets its lines through as the machine is made. The recorder keeps every
/// record, so only the filter of stderr can say that nobody asked for it.
fn late_writes(count: agx::Clock) -> late::Watch {
    crate::diagnostics::report::stderr_enabled(log::Level::Debug, LATE_LOG)
        .then(|| LateWrites::in_log(count))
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
    // A shared memfd, which the window of the test DART maps again (card
    // Z9), with the huge pages that anonymous RAM had.
    let ram = GuestRam::for_machine(layout, desc)?;
    use vm_memory::{GuestMemoryBackend as _, GuestMemoryRegion as _};
    for region in ram.mem.iter() {
        // SAFETY: the whole mapping of a RAM region, which `ram` owns.
        unsafe {
            libc::madvise(
                region.as_ptr().cast(),
                region.len() as usize,
                libc::MADV_HUGEPAGE,
            )
        };
    }
    let (
        images,
        node_names,
        dock_irq,
        remaps,
        pmp_device_info,
        namespace_types,
        read_only,
        filter_slices,
        queue_entries,
    ) = images(desc)?;
    // A kernel under the monitors, which is one of macOS 27, takes another
    // form of the coprocessors' conversations (card #3258, G1457, G1459).
    let monitored = read_only.is_some();
    let clock = Arc::new(MachineClock::new(COUNTER_FREQUENCY));
    let counter: Arc<dyn Fn() -> u64 + Send + Sync> = {
        let clock = clock.clone();
        Arc::new(move || clock.count())
    };

    let mut mmio_bus = MmioBus::new();
    let mut place = |base: u64, size: u64, device: Arc<Mutex<dyn BusDevice>>| {
        mmio_bus
            .register(base, size, device)
            .map_err(VmmError::Other)
    };

    // The AIC, before the CPUs whose IRQ lines it drives (H4).
    let irq_lines: Vec<Arc<LateLine>> = (0..cpus).map(|_| Arc::new(LateLine::default())).collect();
    let aic = Arc::new(Mutex::new(Aic::new(
        irq_lines
            .iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect(),
    )));
    place(
        map::AIC,
        aic::SIZE,
        Arc::new(Mutex::new(AicRegisters(aic.clone()))),
    )?;

    // The console log gets every byte. COM1 can queue a burst for a slow
    // reader (including the 4096-byte m1n1 proxy response), then disconnects
    // a client that exceeds its backlog without holding the UART busy.
    const COM1_BACKLOG: usize = 64 * 1024;
    let log =
        crate::serial_log::CappedLog::open(&desc.serial_log, crate::serial_log::SERIAL_LOG_CAP)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "uart",
                reason: format!("cannot open serial log {}: {e}", desc.serial_log.display()),
            })?
            .trace_lines("apple_uart0_lines");
    // A file on a busy disk holds no vCPU (card #2923).
    let log = Background::new("serial-log", log).map_err(|e| VmmError::DeviceUnavailable {
        device: "uart",
        reason: format!("cannot start the writer of the serial log: {e}"),
    })?;
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(log)];
    let mut console = None;
    let mut dockchannel_socket = None;
    let port_of = |com: ComPort| {
        desc.ports
            .iter()
            .find(|p| p.transport.com_port() == Some(com))
    };
    if let Some(port) = port_of(ComPort::Com1) {
        let socket = HostSocket::bind_buffered(&port.socket, COM1_BACKLOG).map_err(|e| {
            VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
        })?;
        // Opt in by node name. Never mix proxy bytes with console input.
        if port.name == "dockchannel-uart" {
            dockchannel_socket = Some(socket);
        } else {
            outputs.push(Box::new(socket.output()));
            console = Some(socket);
        }
    }
    let mut serial = S5lUart::new(SerialOut::new(Box::new(Tee(outputs))));
    serial.set_irq(Aic::irq_line(&aic, map::UART0_IRQ));
    let uart = Arc::new(Mutex::new(serial));
    place(map::UART0, uart::SIZE, uart.clone())?;
    // The second serial port, com2, is the agent's (card Z15, N27): only a
    // socket, no log. Without com2 its address is absent, as before.
    let agent = match port_of(ComPort::Com2) {
        Some(port) => {
            let socket = HostSocket::bind(&port.socket).map_err(|e| {
                VmmError::Other(format!("serial socket {}: {e}", port.socket.display()))
            })?;
            let mut second =
                S5lUart::named(SerialOut::new(Box::new(socket.output())), "apple/uart2");
            second.set_irq(Aic::irq_line(&aic, map::UART2_IRQ));
            let second = Arc::new(Mutex::new(second));
            place(map::UART2, uart::SIZE, second.clone())?;
            Some((second, socket))
        }
        None => None,
    };

    // The DockChannel UART (card #1774, DK4): the kernel of macOS takes
    // it as its console, and m1n1 writes its console there too. Its bytes
    // go to a log of their own, not to com1, where m1n1 runs its proxy.
    let dockchannel_path = dockchannel_log(&desc.serial_log);
    let dockchannel_out =
        crate::serial_log::CappedLog::open(&dockchannel_path, crate::serial_log::SERIAL_LOG_CAP)
            .map_err(|e| VmmError::DeviceUnavailable {
                device: "dockchannel-uart",
                reason: format!("cannot open its log {}: {e}", dockchannel_path.display()),
            })?;
    let dockchannel_out = Background::new("dockchannel-log", dockchannel_out).map_err(|e| {
        VmmError::DeviceUnavailable {
            device: "dockchannel-uart",
            reason: format!("cannot start the writer of its log: {e}"),
        }
    })?;
    let mut outputs: Vec<Box<dyn std::io::Write + Send>> = vec![Box::new(dockchannel_out)];
    if let Some(socket) = &dockchannel_socket {
        outputs.push(Box::new(socket.output()));
    }
    let mut dock = DockChannelUart::new(SerialOut::new(Box::new(Tee(outputs))));
    if let Some(irq) = dock_irq {
        dock.set_irq(Aic::irq_line(&aic, irq));
    }
    let dockchannel = Arc::new(Mutex::new(dock));
    place(
        map::DOCKCHANNEL,
        dockchannel::FIFO_SIZE,
        dockchannel.clone(),
    )?;
    place(
        map::DOCKCHANNEL_IRQ,
        dockchannel::IRQ_SIZE,
        Arc::new(Mutex::new(dockchannel::Interrupts(dockchannel.clone()))),
    )?;

    // The lock block of the memory controller that `/chosen/lock-regs`
    // describes (card #2684, V3p), at the aperture of the reading of a real
    // M1. A kernel under the page table monitor finds the read-only region
    // of the boot stage in it (card #3258, G1453).
    let layout = read_only.map_or(amcc::M1, |(start, end)| {
        amcc::M1.with_region(map::RAM, start, end)
    });
    let amcc = Arc::new(Mutex::new(AmccLock::new(layout)));
    let amcc_size = amcc.lock().size();
    place(amcc::M1.aperture_phys_addr, amcc_size, amcc.clone())?;

    // The SEP's block (card #2723, Q14 = O1; card #2814, EO2): the mailbox
    // with its four interrupts, and the model of the boot conversation
    // and the discovery behind it.
    let mut sep = Sep::new("apple/sep");
    sep.set_irqs(std::array::from_fn(|n| {
        Aic::irq_line(&aic, map::SEP_IRQ + n)
    }));
    if unknown_credentials_fail(&desc.boot) {
        sep.fail_unknown_credentials();
    }
    // The user's key bags (card #3678).
    if let Some(path) = &desc.apple_sep_state {
        let mut key_bags = KeyBags::open(path.clone())
            .map_err(|error| invalid(format!("apple_sep_state {}: {error}", path.display())))?;
        if let Some(path) = &desc.apple_sep_session {
            // The error names the line and the rule, and no word of the file.
            let session = SepSession::read(path).map_err(|error| {
                invalid(format!("apple_sep_session {}: {error}", path.display()))
            })?;
            key_bags.give_session_data(session);
        }
        sep.set_key_bags(key_bags);
    }
    let sep = Arc::new(Mutex::new(sep));
    place(map::SEP, sep::SIZE, sep.clone())?;

    // The power manager with the CPU start block (H6), and its second block.
    let pmgr = Arc::new(Mutex::new(PowerManager::pmgr()));
    sep.lock().set_power_hook({
        let pmgr = pmgr.clone();
        move |on| pmgr.lock().set_actual(pmgr::PS_SEP, on)
    });
    place(map::PMGR, pmgr::PMGR_SIZE, pmgr.clone())?;
    let mut files: Vec<Arc<Mutex<dyn ResetSnapshot>>> = Vec::new();
    let mini = Arc::new(Mutex::new(PowerManager::mini()));
    place(map::PMGR_MINI, pmgr::MINI_STATES, mini.clone())?;
    files.push(mini);
    // The timer of the system sleep and the wake words (card #3095).
    let sleep = Arc::new(Mutex::new(SystemSleep::default()));
    for (base, block) in [
        (map::PMGR_MINI + s2r::TIMER, s2r::Block::Timer),
        (map::AOP_WAKE, s2r::Block::Wake),
    ] {
        let sleep = sleep.clone();
        let region = Arc::new(Mutex::new(s2r::Region { sleep, block }));
        place(base, s2r::SIZE, region)?;
    }

    // The watchdog (H7), on the machine's counter.
    let mut watchdog = Watchdog::new(counter.clone());
    watchdog.set_irq(Aic::irq_line(&aic, map::WDT_IRQ));
    let wdt = Arc::new(Mutex::new(watchdog));
    place(map::WDT, wdt::SIZE, wdt.clone())?;

    // The register files of H9 and H10.
    for base in map::CPUFREQ {
        let cpufreq = Arc::new(Mutex::new(Cpufreq::named(format!(
            "apple/cpufreq@{base:x}"
        ))));
        place(base, regfile::CPUFREQ_SIZE, cpufreq.clone())?;
        files.push(cpufreq);
    }
    // The first pin controller with the interrupts of its pins (card
    // #1555), before the port controllers that drive its pin 106: a restore
    // has its registers when they drive the pin again.
    let (ap, ap_size) = map::PINCTRL[0];
    let pinctrl_ap = Arc::new(Mutex::new(Pinctrl::new(
        ap_size,
        (0..pinctrl::GROUPS)
            .map(|group| Aic::irq_line(&aic, map::PINCTRL_AP_IRQ + group))
            .collect(),
        format!("apple/pinctrl@{ap:x}"),
    )));
    for pin in map::I2C_PINS.iter().flatten() {
        pinctrl_ap.lock().pull_up(*pin);
    }
    place(ap, ap_size, pinctrl_ap.clone())?;
    files.push(pinctrl_ap.clone());
    for (base, size) in map::PINCTRL[1..]
        .iter()
        .copied()
        .chain([(map::NCO, map::NCO_SIZE)])
    {
        let file = Arc::new(Mutex::new(RegisterFile::named(
            size,
            format!("apple/regs@{base:x}"),
        )));
        place(base, size, file.clone())?;
        files.push(file);
    }

    // The I2C controllers, and the port controllers of the two type C
    // ports on the first (card Z13, N16), whose interrupts pull pin 106 of
    // `pinctrl_ap` low (card #1555).
    let mut hpms = Vec::with_capacity(map::HPM.len());
    for index in 0..map::I2C_COUNT {
        let base = map::I2C + index as u64 * map::I2C_STRIDE;
        let mut controller = I2cController::new(format!("apple/i2c{index}"));
        controller.set_irq(Aic::irq_line(&aic, map::I2C_IRQ + index));
        if index == 0 {
            for (hpm, address) in map::HPM.iter().enumerate() {
                let id = format!("apple/hpm{hpm}");
                let mut device = if desc.apple_typec_host.map(usize::from) == Some(hpm) {
                    // A USB host on the cable (MC6p, card #2813).
                    Cd321x::facing_host(id)
                } else if typec_occupied(desc, hpm) {
                    Cd321x::new(id)
                } else {
                    Cd321x::empty(id)
                };
                device.set_irq(Pinctrl::open_drain(&pinctrl_ap, map::HPM_PIN, hpm as u32));
                let port = Arc::new(Mutex::new(device));
                controller.attach(*address, port.clone());
                files.push(port.clone());
                hpms.push(port);
            }
        }
        let controller = Arc::new(Mutex::new(controller));
        place(base, i2c::SIZE, controller.clone())?;
        files.push(controller);
    }
    // The SPI controller with the NOR flash on its bus (card #2784,
    // MC7b). The flash is ours: erased, but for the NVRAM store at the
    // offset that the tree's node `anvram` names (V3g), the same empty
    // store as `/chosen` `nvram-proxy-data`.
    let mut flash = Nor::new("apple/spinor", nvram::FLASH_SIZE, nvram::FLASH_ID);
    flash.load(nvram::FLASH_OFFSET, &nvram::flash_image());
    let flash = Arc::new(Mutex::new(flash));
    let mut spi = SpiController::new("apple/spi1");
    spi.set_irq(Aic::irq_line(&aic, map::SPI1_IRQ));
    spi.attach(flash.clone());
    spi.chip_select_by_pin();
    let spi = Arc::new(Mutex::new(spi));
    place(map::SPI1, spi::SIZE, spi.clone())?;
    {
        let spi = spi.clone();
        pinctrl_ap.lock().output(
            map::SPI1_CS_PIN,
            Arc::new(move |high| spi.lock().chip_select(high)),
        );
    }
    files.push(spi);
    files.push(flash);
    // The type C PHY of each port (card Z13, N17, and card #1529): the
    // USB2 block, which m1n1 writes as it brings the PHY up, and the
    // `lpdptx` and `axi2af` blocks as register files; the pipe handler
    // with its lock handshake and the `core` block with the status that
    // mainline's `phy-apple-atc` waits on (`apple::atcphy`). Then the
    // eFuse words that m1n1 reads for the PHYs' fuses.
    let mut usb2phy_powered = Vec::with_capacity(map::USB2PHY.len());
    for base in map::USB2PHY {
        let block = Arc::new(Mutex::new(Usb2Phy::named(format!("apple/regs@{base:x}"))));
        usb2phy_powered.push(block.lock().powered());
        place(base, map::PHY_BLOCK, block.clone())?;
        files.push(block);
    }
    let plain = map::ATC_LPDPTX
        .iter()
        .map(|base| (*base, atcphy::LPDPTX_SIZE))
        .chain(
            map::ATC_AXI2AF
                .iter()
                .map(|base| (*base, atcphy::AXI2AF_SIZE)),
        )
        .chain(
            map::DWC3
                .iter()
                .map(|base| (base + map::DWC3_APPLE, map::DWC3_APPLE_SIZE)),
        )
        .chain([(atcphy::EFUSE, atcphy::EFUSE_SIZE)]);
    for (base, size) in plain {
        let block = Arc::new(Mutex::new(RegisterFile::named(
            size,
            format!("apple/regs@{base:x}"),
        )));
        place(base, size, block.clone())?;
        files.push(block);
    }
    // Under a macOS kernel collection the boot stage stands in iBoot's
    // place, and hands each pipe handler over on the dummy PHY (MC7d, Y17).
    let macos = matches!(desc.boot, Boot::AppleKernelCollection { .. });
    for base in map::PIPEHANDLER {
        let id = format!("apple/regs@{base:x}");
        let block = Arc::new(Mutex::new(if macos {
            Pipehandler::on_dummy_phy(id)
        } else {
            Pipehandler::named(id)
        }));
        place(base, atcphy::PIPEHANDLER_SIZE, block.clone())?;
        files.push(block);
    }
    for base in map::ATC_CORE {
        let block = Arc::new(Mutex::new(AtcCore::named(format!("apple/regs@{base:x}"))));
        place(base, atcphy::CORE_SIZE, block.clone())?;
        files.push(block);
    }

    // The DWC3 host of each type C port with its two DARTs (card Z14,
    // N18), and a USB network adapter in it when the description has one
    // (N20). Each DART comes before the xHCI among the files, so that a
    // restore has the tables when the controller reads its rings again.
    let sound = desc.audio.as_ref().map(crate::audio::host);
    let mut adapters = usb_nics(desc);
    let mut usb = Vec::with_capacity(map::DWC3.len());
    let mut typec = Vec::with_capacity(map::DWC3.len());
    // One port controller for each type C port (`map::HPM`, `map::DWC3`).
    for (port, hpm) in hpms.iter().enumerate() {
        let input = if port == 0 {
            UsbInput {
                keyboard: desc.usb_keyboard,
                tablet: desc.tablet.is_some(),
                audio: sound.clone().map(|host| host as Arc<dyn HostAudio>),
            }
        } else {
            UsbInput::default()
        };
        let adapter = adapters.next();
        let host_link = (desc.apple_typec_host.map(usize::from) == Some(port))
            .then(|| hpm.lock().device_link());
        let parts = usb_port(&ram, &aic, port, adapter, input, macos, host_link)?;
        // MC6q (card #2840): the wires of the port with the host also need
        // its USB 2.0 PHY powered on for the device role.
        if desc.apple_usb2_phy_gate && desc.apple_typec_host.map(usize::from) == Some(port) {
            log::info!("apple: the USB 2.0 wires of type C port {port} are gated on its PHY");
            parts.dwc3.lock().gate_on_phy(usb2phy_powered[port].clone());
        }
        // MC6s (card #2857): and on the eUSB2 repeater, which the port
        // controller puts in step with the PHY by a new connection made
        // while the PHY is off.
        if desc.apple_usb2_repeater_gate && desc.apple_typec_host.map(usize::from) == Some(port) {
            log::info!("apple: the USB 2.0 wires of type C port {port} pass its eUSB2 repeater");
            let mut controller = hpm.lock();
            controller.watch_phy(usb2phy_powered[port].clone());
            parts.dwc3.lock().gate_on_repeater(controller.repeater());
        }
        place(map::DWC3_DART[port], dart::SIZE, parts.darts[0].clone())?;
        place(map::DWC3_DART_1[port], dart::SIZE, parts.darts[1].clone())?;
        place(map::DWC3[port], map::DWC3_SIZE, parts.dwc3.clone())?;
        files.push(parts.darts[0].clone());
        files.push(parts.darts[1].clone());
        files.push(parts.xhci.clone());
        files.push(parts.dwc3.clone());
        typec.push(TypecPort {
            hpm: hpm.clone(),
            xhci: parts.xhci.clone(),
            adapter: parts.adapter_root_port,
            parked: Mutex::new(None),
        });
        usb.push(parts);
    }

    // The PCIe host (card Z21, N24) with a DART in front of each port and
    // the Broadcom function behind port 2 when the description has one.
    // The DARTs come before the host and the function among the files, so
    // that a restore has the tables before the function reads its rings.
    let ethernet = ethernet_nic(desc);
    let mut pcie_files = Vec::new();
    // Under a macOS kernel collection the Broadcom function is there with
    // or without a NIC of the description (card #2778, MC6z), and the
    // xHCI has the larger BAR (MC7f).
    let macos = matches!(desc.boot, Boot::AppleKernelCollection { .. });
    let pcie_xhci = apcie_host(&ram, &aic, ethernet, macos, &mut place, &mut pcie_files)?;

    // The display's two DARTs and its coprocessor (card Z24, I9): the
    // DARTs translate the streams of the boot stage's tables from power-on,
    // and the DCP's DMA is stream 0 of `dcp_dart`. The DARTs come before
    // the DCP among the files, so that a restore has the tables when the
    // coprocessor writes again.
    let mut display_files = Vec::new();
    // Under a macOS kernel collection the four DARTs hold what iBoot
    // leaves for that kernel (card #2757, MC6v).
    let iboot = match desc.boot {
        Boot::AppleKernelCollection { .. } => Some(
            IbootMemory::of(ram_size)
                .ok_or_else(|| invalid("RAM has no room for the boot stage's regions"))?,
        ),
        _ => None,
    };
    let (dcp, surfaces) = display_parts(
        &ram,
        &aic,
        ram_size,
        iboot.as_ref(),
        &remaps,
        dcp_interface(desc)?.unwrap_or((&iomfb::V13_5, 0)),
        &Lead::parse(&desc.dcp_callbacks).map_err(|e| invalid(format!("dcp_callbacks: {e}")))?,
        &desc.apple_dcp_endpoints,
        monitored,
        &mut place,
        &mut display_files,
    )?;

    // The DARTs with no master behind them (card #2757, MC6v): the 13.5
    // kernel starts a driver for every DART of the tree and panics when
    // one does not answer with the tree's page size. Each is a DART at
    // reset, which translates nothing.
    let mut aes_dart = None;
    let mut pmp_dart = None;
    for (name, blocks, irq) in map::IDLE_DARTS {
        let line = Arc::new(SharedLine {
            line: Aic::irq_line(&aic, irq),
            high: Mutex::new(0),
        });
        for (n, base) in blocks.iter().enumerate() {
            let mut dart = Dart::new(
                format!("apple/{name}@{base:x}"),
                ram.device_mem.clone(),
                true,
            );
            dart.set_irq(Arc::new(SharedInput {
                shared: line.clone(),
                bit: 1 << n,
            }));
            // The AES accelerator's DMA is a stream of `dart-sio` (card
            // MC6y). The kernel sets the stream's tables and TCR and never
            // STREAMS_ENABLE (stop Y2): the stream is enabled there from
            // power-on.
            if name == map::AES_DART {
                dart.set_streams_enabled_at_power_on(1 << map::AES_STREAM);
            }
            // The PMP's RTKit writes its system log through stream 0 of
            // `dart-pmp` (card #2876, MS5d), enabled from power-on the same
            // way.
            if name == map::PMP_DART {
                dart.set_streams_enabled_at_power_on(1 << map::PMP_STREAM);
            }
            if name == map::SEP_DART {
                dart.set_streams_enabled_at_power_on(1 << map::SEP_STREAM);
            }
            if map::IDLE_DART_PROTECTED.contains(&name) {
                dart.set_access_region_protection();
            }
            // The address filter of the node, at its first block (card
            // #2768): the 13.5 kernel checks the tree's filter data
            // against the count of slices in PARAMS2.
            // Each DART of such a node says the lock of CONFIG (card
            // #2775): the kernel compares it with the lock of the filter,
            // and wants the DARTs of one node to agree.
            if let Some((_, slices)) = filter_slices.iter().find(|(node, _)| *node == name) {
                dart.set_lock();
                if n == 0 {
                    dart.set_filter_slices(*slices);
                }
            }
            let dart = Arc::new(Mutex::new(dart));
            if name == map::AES_DART {
                aes_dart = Some(dart.clone());
            }
            if name == map::PMP_DART {
                pmp_dart = Some(dart.clone());
            }
            // The buffers of the SEP's key store (card #3044), through the
            // tables as they are at each access.
            if name == map::SEP_DART {
                let (from, to) = (dart.clone(), dart.clone());
                sep.lock().set_memory(
                    Arc::new(move |iova, bytes: &mut [u8]| {
                        from.lock().dma_read(map::SEP_STREAM, iova, bytes)
                    }),
                    Arc::new(move |iova, bytes: &[u8]| {
                        to.lock().dma_write(map::SEP_STREAM, iova, bytes)
                    }),
                );
            }
            place(*base, dart::SIZE, dart.clone())?;
            display_files.push(dart);
        }
    }

    // The AES accelerator (card MC6y, stop Y1), after its DART among the
    // files: the 13.5 kernel encrypts a block with it right after it
    // mounts its root, and waits for its interrupt.
    // It reads and writes through the tables as they are at each access:
    // the kernel maps its buffers and invalidates nothing (stop Y2).
    let aes_dart = aes_dart.expect("dart-sio is one of the idle DARTs");
    let (aes_read, aes_write) = (aes_dart.clone(), aes_dart);
    let mut aes = Aes::new(
        format!("apple/aes@{:x}", map::AES),
        Arc::new(move |iova, bytes: &mut [u8]| {
            aes_read.lock().dma_read(map::AES_STREAM, iova, bytes)
        }),
        Arc::new(move |iova, bytes: &[u8]| {
            aes_write.lock().dma_write(map::AES_STREAM, iova, bytes)
        }),
    );
    aes.set_irq(Aic::irq_line(&aic, map::AES_IRQ));
    let aes = Arc::new(Mutex::new(aes));
    place(map::AES, aes::SIZE, aes.clone())?;
    display_files.push(aes);

    // The SMMU block beside the DARTs of the video encoder (card #2775):
    // the 13.5 kernel reads its first word for a lock state.
    for (_, base) in map::IDLE_SMMU {
        place(base, dart::SIZE, Arc::new(Mutex::new(dart::IdleSmmu)))?;
    }

    // The root port of each type C port's PCIe host, with nothing behind
    // it (card #2768, MC6w): the 13.5 kernel starts a driver for each and
    // panics when the root port has no PCI Express capability.
    for (name, ecam, port) in map::IDLE_PCIEC {
        let host = Arc::new(Mutex::new(pciec::IdleRootPort::new(name)));
        for (base, size, block) in [
            (ecam, pciec::ECAM_SIZE, pciec::Block::Ecam),
            (port, pciec::PORT_SIZE, pciec::Block::Port),
        ] {
            place(
                base,
                size,
                Arc::new(Mutex::new(pciec::Region {
                    host: host.clone(),
                    block,
                })),
            )?;
        }
        display_files.push(host);
    }

    // The CPU implementation registers of each CPU (H8). The reset address
    // of every CPU is the page of the entry, locked (B5, card #2755).
    let boot_rvbar = (images.entry & RVBAR_ADDRESS) | RVBAR_LOCK;
    let mut cpu_impls = Vec::with_capacity(cpus);
    for id in 0..cpus {
        let mut block = RegisterFile::named(map::CPU_IMPL_SIZE, format!("apple/cpu-impl{id}"));
        block.write_u64(0, boot_rvbar);
        let block = Arc::new(Mutex::new(block));
        place(cpu_impl(id), map::CPU_IMPL_SIZE, block.clone())?;
        cpu_impls.push(block);
    }

    // The disks and the NICs on virtio-mmio (K9, card Z7). A reset of the
    // machine resets each transport, and its device with it.
    let mut disks = Vec::new();
    for (slot, (id, device)) in virtio_devices(desc, &mut disks)?.into_iter().enumerate() {
        let (base, irq) = virtio_slot(slot);
        log::info!("apple: virtio{slot} ({id}) at {base:#x}, AIC IRQ {irq}");
        let transport = Arc::new(Mutex::new(VirtioMmio::new(
            format!("virtio{slot} ({id})"),
            device,
            ram.device_mem.clone(),
            Aic::irq_line(&aic, irq),
        )));
        place(base, mmio::SIZE, transport.clone())?;
        files.push(transport);
    }

    // The test DART and the test device behind it (card Z9). The DART
    // comes first among the files, so that a restore has its registers
    // when the transport starts its device again.
    let mut test_dart = Dart::new("apple/dart-test", ram.device_mem.clone(), true);
    test_dart.set_irq(Aic::irq_line(&aic, map::TEST_DART_IRQ));
    let window = test_dart
        .window(TEST_STREAM)
        .map_err(|e| VmmError::DeviceUnavailable {
            device: "dart",
            reason: e.to_string(),
        })?;
    let test_dart = Arc::new(Mutex::new(test_dart));
    place(map::TEST_DART, dart::SIZE, test_dart.clone())?;
    files.push(test_dart);
    let test_disk = TestDisk(Arc::new(Mutex::new(vec![0; TEST_DISK_SIZE])));
    let block = Block::new("dart-test", Box::new(test_disk.clone())).with_serial("dart-test");
    let transport = Arc::new(Mutex::new(
        VirtioMmio::new(
            "virtio-dart-test",
            Box::new(block),
            window,
            Aic::irq_line(&aic, map::TEST_VIRTIO_IRQ),
        )
        .with_access_platform(),
    ));
    place(map::TEST_VIRTIO, mmio::SIZE, transport.clone())?;
    files.push(transport);

    // The test coprocessor of card Z8 behind its ASC mailbox (K2, K3). It
    // sees guest physical addresses: no DART stands in front of it.
    let dma: vmlab_hv_devices::apple::rtkit::Dma = {
        let mem = ram.device_mem.clone();
        Arc::new(move |address, bytes: &[u8]| {
            use vm_memory::{Bytes, GuestAddress};
            mem.write_slice(bytes, GuestAddress(address)).is_ok()
        })
    };
    let mut test_asc = Asc::test_coprocessor(format!("apple/asc@{:x}", map::TEST_ASC), dma);
    test_asc.mailbox().set_irqs(std::array::from_fn(|n| {
        Aic::irq_line(&aic, map::TEST_ASC_IRQ + n)
    }));
    let test_asc = Arc::new(Mutex::new(test_asc));
    place(map::TEST_ASC, asc::SIZE, test_asc.clone())?;
    files.push(test_asc);

    // The GPU of card GZ2 (GS1-GPU.md, GP-a steps 1 to 3): `sgx` and the
    // ASC with the firmware behind it, which reads the driver's structures
    // through the UAT in its regions below the framebuffer.
    // Card GZ4: `sgx`'s fault information is the firmware's register, the
    // poll lets the firmware see the driver's `resume`, and `ps_gfx` going
    // off takes the GPU's state.
    let mut gpu_asc = None;
    let mut gpu_watch = None;
    if has_gpu_coprocessor(desc) {
        // Under a macOS kernel collection the regions are the boot
        // stage's own for that kernel (GPU YC2, card #2765).
        let regions = agx_regions(desc, ram_size)
            .ok_or_else(|| invalid("RAM has no room for the GPU's regions"))?;
        let id = format!("apple/agx@{:x}", map::GPU_ASC);
        // The host renderer of GZ5 on the render node of the host pick
        // (GF18); its device opens once the guest's driver initialized
        // the firmware, on a thread of its own (card #2980).
        // Card GZ11b: or on the software Vulkan that `render_device` names.
        // Card #2829 (G7): a macOS machine without `gpu = "agx"` has the
        // coprocessor with the renderer that draws nothing.
        let mut firmware = Firmware::new(id.clone(), ram.device_mem.clone(), regions)
            .with_late_writes(late_writes(counter.clone()));
        if let Some(release) = gpu_release(&desc.boot) {
            firmware = firmware.with_release(release);
        }
        if has_agx(desc) {
            let display = desc.display.as_ref();
            let node = match (
                display.and_then(|display| display.render_node.clone()),
                display.and_then(|display| display.render_device),
            ) {
                (Some(node), _) => RenderNode::Render(node),
                (None, Some(RenderDevice::Software)) => RenderNode::Software,
                (None, None) => return Err(invalid("the agx GPU has no render_node")),
            };
            // Card #3019: the renderer opens its device when the guest's
            // driver starts, and without one every job draws nothing. Under
            // macOS that is a desktop that never comes, so a host that
            // cannot render is refused before the guest runs, and so is one
            // that does not import the guest's RAM (card #3272), by the
            // import itself: the renderer keeps the device it opens here.
            // The software device is the tests', which open it only for a
            // job.
            let mut renderer = VulkanRenderer::new(ram.device_mem.clone(), node.clone())
                .with_list(std::env::var_os(agx::shader_list::LIST_ENV).map(Into::into));
            if matches!(desc.boot, Boot::AppleKernelCollection { .. })
                && matches!(node, RenderNode::Render(_))
            {
                renderer
                    .open()
                    .map_err(|why| VmmError::Other(agx::vulkan::no_host_gpu(&why.to_string())))?;
                renderer.require_imported_ram().map_err(|why| {
                    VmmError::Other(format!(
                        "macOS shows no login window without its RAM in the host GPU: {why}"
                    ))
                })?;
            }
            // GZ10d: the texture cache arms its pages through the bus's
            // watch, which exists once the bus does.
            gpu_watch = Some(renderer.watch_slot());
            firmware = firmware
                .with_renderer(Box::new(renderer))
                .with_hold(std::env::var_os(agx::hold::HOLD_ENV).map(Into::into));
        }
        // Card #3573: a swap waits for its fence while the GPU ends jobs.
        dcp.lock().set_job_count(firmware.job_count());
        place(
            map::SGX,
            agx::SGX_SIZE,
            Arc::new(Mutex::new(Sgx::with_fault(firmware.fault_register()))),
        )?;
        let mut gpu = Asc::agx(id, firmware, Firmware::dma(ram.device_mem.clone(), regions))
            .under_monitors(monitored);
        gpu.mailbox().set_irqs(std::array::from_fn(|n| {
            Aic::irq_line(&aic, map::GPU_MBOX_IRQ + n)
        }));
        let gpu = Arc::new(Mutex::new(gpu));
        place(map::GPU_ASC, asc::SIZE, gpu.clone())?;
        // Card #3182: a job runs beside the vCPUs. The machine is built
        // paused, and `Virt::clock_running` lets the jobs start.
        Asc::render_on_a_thread(&gpu)
            .map_err(|e| VmmError::Other(format!("the thread of the GPU's renderer: {e}")))?;
        gpu.lock().hold(true);
        pmgr.lock().set_power_hook(u64::from(PMGR_GFX_DEVICE.1), {
            let gpu = gpu.clone();
            move |on| gpu.lock().power(on)
        });
        gpu_asc = Some(gpu.clone());
        files.push(gpu);
        log::info!(
            "apple: the GPU's ASC at {:#x}, its sgx at {:#x}, its UAT regions at {:#x}",
            map::GPU_ASC,
            map::SGX,
            regions.handoff
        );
    }

    // The PMIC on the SPMI bus (card Z12, N14), and the SMC behind its
    // mailbox (N15), which reads the PMIC's RTC counter and shutdown flag.
    // Its buffers and its shared buffer are in its SRAM.
    let pmic = Arc::new(Mutex::new(Pmic::new("apple/pmic", pmic::host_clock())));
    files.push(pmic.clone());
    let mut spmi = SpmiController::new(format!("apple/spmi@{:x}", map::SPMI), pmic.clone());
    spmi.set_irq(Aic::irq_line(&aic, map::SPMI_IRQ));
    let spmi = Arc::new(Mutex::new(spmi));
    place(map::SPMI, spmi::SIZE, spmi.clone())?;
    files.push(spmi);
    // The two other SPMI controllers (card #2738, MC6p): no open text
    // describes a register of a slave of theirs, so none answers.
    for (at, irq) in [
        (map::NUB_SPMI1, map::NUB_SPMI1_IRQ),
        (map::AOP_SPMI1, map::AOP_SPMI1_IRQ),
    ] {
        let mut spmi = SpmiController::without_slaves(format!("apple/spmi@{at:x}"));
        spmi.set_irq(Aic::irq_line(&aic, irq));
        let spmi = Arc::new(Mutex::new(spmi));
        place(at, spmi::SIZE, spmi.clone())?;
        files.push(spmi);
    }
    // The second queue of each of the three (card #2778, MC6z): it holds
    // nothing, and says so.
    for at in map::SPMI_QUEUE2 {
        place(
            at,
            spmi::QUEUE2_SIZE,
            Arc::new(Mutex::new(spmi::SecondQueue)),
        )?;
    }
    let sram = Sram::default();
    let window = Arc::new(Mutex::new(SramWindow::new(
        format!("apple/smc-sram@{:x}", map::SMC_SRAM),
        sram.clone(),
    )));
    place(map::SMC_SRAM, smc::SRAM_SIZE, window.clone())?;
    files.push(window);
    let smc_dma: vmlab_hv_devices::apple::rtkit::Dma = {
        let sram = sram.clone();
        Arc::new(move |address, bytes: &[u8]| {
            address
                .checked_sub(map::SMC_SRAM)
                .is_some_and(|offset| sram.write(offset, bytes))
        })
    };
    let mut smc = Asc::smc(
        format!("apple/smc@{:x}", map::SMC),
        Smc::new(sram, map::SMC_SRAM, pmic.clone()),
        smc_dma,
    )
    .under_monitors(monitored);
    smc.mailbox().set_irqs(std::array::from_fn(|n| {
        Aic::irq_line(&aic, map::SMC_IRQ + n)
    }));
    let smc = Arc::new(Mutex::new(smc));
    place(map::SMC, asc::SIZE, smc.clone())?;
    files.push(smc.clone());
    // The power manager's coprocessor under a macOS kernel collection
    // (card #2802, GPU YC3, stop G1): the 13.5 kernel's power manager
    // driver waits for it before it serves the GPU's driver. RTKit's
    // buffers sit behind stream 0 of `dart-pmp`, through whose tables as
    // they are at each access it writes them (card #2876, MS5d): its
    // system log reaches the kernel.
    if matches!(desc.boot, Boot::AppleKernelCollection { .. }) {
        let pmp_dart = pmp_dart.expect("dart-pmp is one of the idle DARTs");
        let mut pmp = Asc::pmp(
            format!("apple/pmp@{:x}", map::PMP),
            Arc::new(move |iova, bytes: &[u8]| {
                pmp_dart.lock().dma_write(map::PMP_STREAM, iova, bytes)
            }),
            map::PMP_SRAM + pmp::INFO_PAGE,
            pmp_device_info,
        )
        .under_monitors(monitored);
        pmp.mailbox().set_irqs(std::array::from_fn(|n| {
            Aic::irq_line(&aic, map::PMP_MBOX_IRQ + n)
        }));
        let pmp = Arc::new(Mutex::new(pmp));
        place(map::PMP, asc::SIZE, pmp.clone())?;
        files.push(pmp);
        // Its SRAM, with the page that `Configure_Ack` names (card #2871):
        // the power manager builds its energy nodes from it.
        place(
            map::PMP_SRAM,
            pmp::SRAM_SIZE,
            Arc::new(Mutex::new(pmp::Sram::new(format!(
                "apple/pmp-sram@{:x}",
                map::PMP_SRAM
            )))),
        )?;
    }
    // The ANS2 with its SART (card Z11, K4 and K5), when a disk is its
    // namespace. The SART comes first among the files: the coprocessor's
    // DMA asks it.
    if let Some(disk) = desc
        .disks
        .iter()
        .find(|disk| disk.bus == DiskBus::AppleNvme)
    {
        let image = crate::factory::open_image(disk).map_err(|e| VmmError::DeviceUnavailable {
            device: e.device,
            reason: e.reason,
        })?;
        disks.push(DiskNode {
            id: disk.id.clone(),
            writable: !disk.read_only,
            vmstate: disk.vmstate,
            image: image.clone(),
        });
        let sart = Arc::new(Mutex::new(
            Sart::new("apple/sart").under_monitors(monitored),
        ));
        place(map::SART, sart::SIZE, sart.clone())?;
        files.push(sart.clone());
        let mut ans = Ans::new(
            "apple/ans",
            ram.device_mem.clone(),
            Aic::irq_line(&aic, map::ANS_IRQ),
            Box::new(crate::factory::SharedDisk(image)),
            &disk.id,
            sart.clone(),
        )
        .map_err(|e| VmmError::Other(format!("disk `{}`: {e}", disk.id)))?
        .with_recorder(Some(ans::recorder::Recorder::from_env()))
        .with_namespace_types(namespace_types)
        .with_queue_entries(queue_entries)
        .under_monitors(monitored);
        ans.asc().mailbox().set_irqs(std::array::from_fn(|n| {
            Aic::irq_line(&aic, map::ANS_MBOX_IRQ + n)
        }));
        let ans = Arc::new(Mutex::new(ans));
        pmgr.lock().set_ans2_reset({
            let ans = ans.clone();
            move || {
                ans.lock().reset()?;
                sart.lock().reset()
            }
        });
        place(
            map::ANS_ASC,
            asc::SIZE,
            Arc::new(Mutex::new(AnsAsc(ans.clone()))),
        )?;
        let nvme = AnsNvme::new(ans)
            .map_err(|e| VmmError::Other(format!("disk `{}` ANS2 worker: {e}", disk.id)))?;
        let nvme = Arc::new(Mutex::new(nvme));
        place(map::ANS_NVME, ans::NVME_SIZE, nvme.clone())?;
        log::info!(
            "apple: the ANS2 ({}) at {:#x}, its coprocessor at {:#x}, AIC IRQ {}",
            disk.id,
            map::ANS_NVME,
            map::ANS_ASC,
            map::ANS_IRQ
        );
        files.push(nvme);
    }

    // The two DRAM configuration registers of each DCS block of the memory
    // controller (card #2736, MC6n): 16 words, with the default values of
    // m1n1 (TR). The rest of the DCS blocks has no device. They are placed
    // after the devices that a guest uses often: the bus searches in the
    // order of placement.
    for (address, register) in amcc::M1_DCS.registers() {
        place(address, amcc::DramCfg::SIZE, Arc::new(Mutex::new(register)))?;
    }

    let pci_root = Arc::new(Mutex::new(PciRoot::virt(0)));
    let bars = pci_root.lock().save_bar_states();
    let shared = VmShared::emulated(IoBus::new(), mmio_bus, pci_root, ((0, 0), (0, 0)));
    shared.set_reset_description(desc.clone());
    // The display is the scan-out of the boot framebuffer (card Z17, N23),
    // and the display's input reaches the keyboard and the tablet in type
    // C port 0 (N19). The machine's events thread polls that xHCI already;
    // the shared poll of an input controller is one more.
    if desc.display.is_some() {
        let base = framebuffer_base(ram_size)
            .ok_or_else(|| invalid("RAM has no room for the framebuffer"))?;
        let framebuffer = BootFramebuffer::new(
            ram.device_mem.clone(),
            bootfb::Geometry {
                base,
                width: FB_WIDTH as u32,
                height: FB_HEIGHT as u32,
                stride: FB_STRIDE as u32,
            },
        )
        .with_dcp(
            dcp.lock().scanout().expect("the DCP has a scanout"),
            surfaces.clone(),
        );
        *shared.vga.lock() = Some(crate::display::Video::Apple(Arc::new(Mutex::new(
            framebuffer,
        ))));
        if desc.usb_keyboard || desc.tablet.is_some() {
            *shared.xhci.lock() = Some(usb[0].xhci.clone());
        }
    }

    *shared.sound.lock() = desc
        .audio
        .as_ref()
        .zip(sound)
        .map(|(section, host)| crate::audio::ways(section, &host));

    // What the CPUs read and write all the time is on huge pages, which the
    // host does not move under them (card #3695).
    vmlab_hv_tcg_aarch64::small::start();
    let _here = vmlab_hv_tcg_aarch64::small::use_here();
    let host: Arc<dyn VcpuHost> = shared.clone();
    let bus = GuestBus::with_roms(ram.mem.clone(), host, cpus, &[]).map_err(VmmError::Other)?;
    if let Some(slot) = gpu_watch {
        let _ = slot.set(bus.page_watch());
    }
    let shootdown = Arc::new(vmlab_hv_tcg_aarch64::shootdown::Shootdown::new(cpus));
    let mut vcpus = Vec::with_capacity(cpus);
    let mut fiqs = Vec::with_capacity(cpus);
    let stall = {
        let clock = clock.clone();
        crate::vcpu::stall::Stall::start(cpus, move || {
            (u128::from(clock.now_ns()) * u128::from(COUNTER_FREQUENCY) / 1_000_000_000) as u64
        })
    };
    for (id, irq) in irq_lines.iter().enumerate() {
        let mut vcpu = EmulatedVcpu::new(
            id as u8,
            bus.clone(),
            State::reset(0),
            Clock::host(0, COUNTER_FREQUENCY),
        );
        if cpus > 1 {
            vcpu.set_shootdown(shootdown.clone());
        }
        vcpu.set_track(stall.track(id));
        let counter = clock.clone();
        vcpu.set_counter(Arc::new(move || counter.anchor()), COUNTER_FREQUENCY);
        let lines = vcpu.lines();
        let _ = irq.0.set(lines.irq);
        // The timers bypass the AIC: their outputs are sources of the FIQ
        // line of the core (H5).
        let fiq = Arc::new(CoreFiq::new(lines.fiq));
        vcpu.set_timer_lines(TimerLines {
            physical: Arc::new(FiqSource {
                fiq: fiq.clone(),
                source: cpu::FIQ_TIMER_PHYSICAL,
            }),
            virtual_: Arc::new(FiqSource {
                fiq: fiq.clone(),
                source: cpu::FIQ_TIMER_VIRTUAL,
            }),
        });
        // The timers of EL2 too (E7, card Z5): a kernel at EL2 takes its
        // timer from them. On the CPU of the bring-up, which has no EL2,
        // they cannot be enabled.
        vcpu.set_hyp_timer_lines(
            Arc::new(FiqSource {
                fiq: fiq.clone(),
                source: cpu::FIQ_TIMER_HYP_PHYSICAL,
            }),
            Arc::new(FiqSource {
                fiq: fiq.clone(),
                source: cpu::FIQ_TIMER_HYP_VIRTUAL,
            }),
        );
        fiqs.push(fiq);
        vcpus.push(Arc::new(Mutex::new(vcpu)));
    }
    // The Apple registers of each core and the fast IPI; the Apple
    // instructions of `apple-m1`.
    let model = cpu::Model::named(desc.cpu_model.as_deref()).unwrap_or(cpu::Model::Bringup);
    let cores = Arc::new(Cores::with_model(model, fiqs, counter));
    // The stop mode of the loud log (phase macos-m1, P2): the first access
    // it stops at ends the machine, with its line as the error.
    if let Boot::AppleKernelCollection {
        stop_at_unknown: true,
        ..
    } = desc.boot
    {
        let machine = Arc::downgrade(&shared);
        cores.set_stop(Arc::new(move |line| {
            if let Some(shared) = machine.upgrade() {
                shared.request_exit(crate::vm::ExitReason::Error(line));
            }
        }));
    }
    for (id, vcpu) in vcpus.iter().enumerate() {
        let mut vcpu = vcpu.lock();
        let hook = cores.clone();
        let hooks = &mut vcpu.cpu().hooks;
        hooks.register = Some(Arc::new(move |state, encoding, write| {
            hook.hook(id, state, encoding, write)
        }));
        if model == cpu::Model::AppleM1 {
            hooks.instruction = Some(cpu::instruction);
            hooks.thunk_reads = &cpu::THUNK_READS;
            hooks.thunk_writes = &cpu::THUNK_WRITES;
            if let Err(error) = vcpu.cpu().set_code_bytes(M1_CODE_BYTES) {
                log::warn!(
                    "vcpu {id}: the JIT does not start, and the CPU runs the interpreter: {error}"
                );
            }
            // The core PMU counts the instructions of the vCPU (card Z6).
            cores.set_leave(id, vcpu.slice_end());
            vcpu.set_instruction_watch(Arc::new(cpu::PmuWatch {
                cores: cores.clone(),
                id,
            }));
        }
    }
    if model == cpu::Model::AppleM1 {
        match sharing_from_environment() {
            Sharing::Off => EmulatedVcpu::own_code(&vcpus),
            Sharing::Apple | Sharing::All => EmulatedVcpu::share_code(&vcpus, &bus),
        }
        .log();
    }

    // What a snapshot keeps besides the CPUs, the clock and RAM (card Z5):
    // every device of the machine, and the Apple registers and the fast IPI
    // of the cores. A restore puts the clock back first (`virt/
    // snapshot.rs`), so the watchdog and the deferred fast IPIs count on.
    crate::snapshot::remove_stale_checkpoints(&disks).map_err(|error| {
        VmmError::Other(format!("cleaning stale rollback checkpoints: {error}"))
    })?;
    let mut nodes = vec![
        DeviceNode::Resettable(aic.clone()),
        DeviceNode::Resettable(uart.clone()),
    ];
    if let Some((second, _)) = &agent {
        nodes.push(DeviceNode::Resettable(second.clone()));
    }
    nodes.extend([
        DeviceNode::Resettable(pmgr.clone()),
        DeviceNode::Resettable(wdt.clone()),
        DeviceNode::Plain(Arc::new(Mutex::new(cpu::CoresSnapshot(cores.clone())))),
    ]);
    nodes.extend(
        cpu_impls
            .iter()
            .map(|block| DeviceNode::Resettable(block.clone())),
    );
    nodes.push(DeviceNode::PersistentStorage(Arc::new(Mutex::new(
        test_disk,
    ))));
    nodes.extend(
        files
            .iter()
            .map(|file| DeviceNode::Resettable(file.clone())),
    );
    // Snapshots from before card #1774 have no section of the DockChannel
    // UART: it resets.
    nodes.push(DeviceNode::NewResettable(dockchannel.clone()));
    // Snapshots from before card #2684 have no section of the memory
    // controller's lock block: it resets.
    nodes.push(DeviceNode::NewResettable(amcc.clone()));
    // Snapshots from before card #2723 have no section of the SEP's block:
    // it resets.
    nodes.push(DeviceNode::NewResettable(sep.clone()));
    // Snapshots from before card #3095 have no section of the sleep: it
    // resets.
    nodes.push(DeviceNode::NewResettable(sleep.clone()));
    // Snapshots from before card Z24 have no sections of the display's
    // DARTs and coprocessor: those reset, to the boot stage's streams.
    nodes.extend(display_files.iter().cloned().map(DeviceNode::NewResettable));
    // J274 snapshots predating the host have no PCIe sections. A machine
    // with the Broadcom function could only have been saved with PCIe.
    nodes.extend(pcie_files.iter().cloned().map(if ethernet.is_none() {
        DeviceNode::NewResettable
    } else {
        DeviceNode::Resettable
    }));
    // Snapshots from before card #2778 have no section of the xHCI behind
    // port 1: it resets. It is among the PCIe files from here on, for a
    // reset of the machine.
    nodes.push(DeviceNode::NewResettable(pcie_xhci.clone()));
    pcie_files.push(pcie_xhci.clone());
    shared.set_snapshot_registry(Arc::new(SnapshotRegistry {
        digest: crate::builder::machine_digest(desc),
        disks,
        nodes,
    }));

    let dcp_clock = clock.clone();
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
        models: (0..cpus).map(|id| model.cpu(id)).collect(),
        raspi: None,
        apple: Some(Peripherals {
            uart,
            console,
            agent,
            dockchannel,
            dockchannel_socket,
            amcc,
            sep,
            absent: Mutex::new(BTreeSet::new()),
            touched: Mutex::new(BTreeSet::new()),
            aic,
            wdt,
            stall,
            pmgr,
            cpu_impl: cpu_impls.clone(),
            files,
            pcie_files,
            display_files,
            smc,
            dcp,
            gpu: gpu_asc,
            clock: dcp_clock,
            xhci: usb
                .into_iter()
                .map(|port| port.xhci)
                .chain([pcie_xhci])
                .collect(),
            typec,
            cores: cores.clone(),
            sleep,
            pmic,
            boot_rvbar,
            ram_end: map::RAM + (desc.memory_mib << 20),
            node_names,
        }),
    });
    // What the cores do besides their registers (card Z22): an access
    // where the M1 maps nothing raises an SError on the core that made
    // it (N29), and under `apple-m1` a `WFI` that powers the core down
    // without the state retention starts it again at its reset address
    // when it wakes (N28).
    for (id, vcpu) in vcpus.iter().enumerate() {
        let mut vcpu = vcpu.lock();
        let lines = vcpu.core_lines();
        cores.set_serror(
            id,
            Arc::new(move || {
                lines
                    .serror
                    .store(true, std::sync::atomic::Ordering::SeqCst);
                lines.kick();
            }),
        );
        let weak = Arc::downgrade(&virt);
        let hook_cores = cores.clone();
        let rvbar = cpu_impls[id].clone();
        vcpu.set_wait_hook(Arc::new(move |_state| {
            if !hook_cores.loses_state_in_wfi(id) {
                return None;
            }
            let virt = weak.upgrade()?;
            let entry = rvbar.lock().read_u64(0) & RVBAR_ADDRESS;
            log::info!("apple: core {id} loses its state in WFI, and wakes at {entry:#x}");
            hook_cores.start_core(id);
            hook_cores.set_down(id);
            Some(virt.start_state(id, entry, 0))
        }));
    }
    virt.power_on(&ram)?;
    shared
        .virt
        .set(virt)
        .map_err(|_| VmmError::Other("the machine has a virt half already".into()))?;
    Ok(crate::virt::Assembled { shared, vcpus, ram })
}

#[cfg(test)]
mod tests;
