//! Unit tests of the BCM2711 PCIe host (raspi RC5), driven in the order
//! that RS5's drivers drive it: the bridge out of reset, PERST# released,
//! the link up, the root port's bus numbers, the function behind it
//! through the index and the data window, the outbound window, and the
//! MSI controller.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use vm_memory::GuestAddress;
use vmlab_hv_devices::usb::{PciIdentity, XhciController};
use vmlab_hv_devices::{BusDevice, GuestMemory, IrqLine, MsiMessage, MsiSink, PciDevice};

use super::*;

#[derive(Default)]
struct Level(AtomicBool);

impl IrqLine for Level {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

impl Level {
    fn high(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

const VL805: PciIdentity = PciIdentity {
    id: 0x3483_1106,
    revision: 1,
    subsystem: 0x3483_1106,
    endpoint: true,
};

struct Host {
    pcie: BrcmPcie,
    window: Window,
    msi: Arc<Msi>,
    line: Arc<Level>,
    xhci: Arc<Mutex<XhciController>>,
}

/// The CPU address of the window in the tree of the Pi 4B, and the PCI
/// address it maps to.
const CPU: u64 = 0x6_0000_0000;
const PCI: u64 = 0xc000_0000;

fn host() -> Host {
    let line = Arc::new(Level::default());
    let msi = Arc::new(Msi::new(line.clone()));
    let mem = GuestMemory::from_ranges(&[(GuestAddress(0), 0x10_0000)]).unwrap();
    let mut xhci = XhciController::new("vl805", mem, msi.clone(), None);
    xhci.present_as(VL805);
    let xhci = Arc::new(Mutex::new(xhci));
    let root = Arc::new(Mutex::new(PciRoot::virt(0)));
    root.lock().add_device_at(0, 0, xhci.clone()).unwrap();
    let outbound = Arc::new(Mutex::new(Outbounds::default()));
    Host {
        pcie: BrcmPcie::bcm2711(root.clone(), msi.clone(), outbound.clone()),
        window: Window::new(root, outbound, CPU),
        msi,
        line,
        xhci,
    }
}

impl Host {
    fn read(&mut self, offset: usize) -> u32 {
        let mut data = [0u8; 4];
        self.pcie.read(offset as u64, &mut data);
        u32::from_le_bytes(data)
    }

    fn read16(&mut self, offset: usize) -> u16 {
        let mut data = [0u8; 2];
        self.pcie.read(offset as u64, &mut data);
        u16::from_le_bytes(data)
    }

    fn write(&mut self, offset: usize, value: u32) {
        self.pcie.write(offset as u64, &value.to_le_bytes());
    }

    /// The bridge out of reset and PERST# released, as the driver does.
    fn link(&mut self) {
        let init = self.read(reg::SW_INIT);
        self.write(reg::SW_INIT, init & !0x2);
        let init = self.read(reg::SW_INIT);
        self.write(reg::SW_INIT, init & !0x1);
    }

    /// Config dword `register` of bus 1, device `slot`.
    fn config(&mut self, bus: u32, slot: u32, register: usize) -> u32 {
        self.write(reg::EXT_CFG_INDEX, (bus << 20) | (slot << 15));
        self.read(reg::EXT_CFG_DATA + register * 4)
    }

    fn config_write(&mut self, register: usize, value: u32) {
        self.write(reg::EXT_CFG_INDEX, 1 << 20);
        self.write(reg::EXT_CFG_DATA + register * 4, value);
    }

    /// The outbound window as the driver writes it: PCI address, then the
    /// CPU base and limit in MiB.
    fn outbound(&mut self, cpu: u64, pci: u64, size: u64) {
        self.write(reg::WIN0_LO, pci as u32);
        self.write(reg::WIN0_HI, (pci >> 32) as u32);
        let base_mb = cpu >> 20;
        let limit_mb = (cpu + size - 1) >> 20;
        self.write(
            reg::WIN0_BASE_LIMIT,
            (((base_mb & 0xfff) as u32) << 4) | (((limit_mb & 0xfff) as u32) << 20),
        );
        self.write(reg::WIN0_BASE_HI, (base_mb >> 12) as u32);
        self.write(reg::WIN0_LIMIT_HI, (limit_mb >> 12) as u32);
    }
}

#[test]
fn the_root_port_is_a_broadcom_bridge_with_its_capabilities() {
    let mut host = host();
    assert_eq!(host.read(0), ROOT_PORT_ID);
    assert_eq!(host.read(0x0c) >> 16 & 0x7f, 1, "a type 1 header");
    assert_eq!(host.read(reg::HW_REV), HW_REVISION);
    // The driver writes the class code of a PCI bridge through ID_VAL3.
    host.write(reg::ID_VAL3, 0x06_0400);
    assert_eq!(host.read(0x08) >> 8, 0x06_0400);
    // No BAR, no I/O and no prefetchable window: a write is not kept.
    for offset in [0x10, 0x14, 0x1c, 0x24] {
        host.write(offset, 0xffff_ffff);
        assert_eq!(host.read(offset), 0, "{offset:#x}");
    }
    // The capability list: power management, then PCI Express, a root
    // port.
    assert_ne!(host.read(0x04) & 0x0010_0000, 0);
    let pm = host.read(0x34) as usize & 0xfc;
    assert_eq!(host.read(pm) & 0xff, 1);
    let pcie = (host.read(pm) >> 8) as usize & 0xfc;
    assert_eq!(pcie, reg::PCIE_CAP);
    assert_eq!(host.read(pcie) & 0xff, 0x10);
    assert_eq!(host.read(pcie) >> 16 >> 4 & 0xf, 4, "a root port");
    // Bus 1 behind bus 0 after a reset; the bus numbers and the memory
    // window are kept.
    assert_eq!(host.read(0x18) & 0xff_ffff, 0x01_0100);
    host.write(0x18, 0x0002_0200);
    assert_eq!(host.read(0x18) & 0xff_ffff, 0x02_0200);
    host.write(0x18, 0x0001_0100);
    host.write(0x20, 0x6000_6000);
    assert_eq!(host.read(0x20), 0x6000_6000);
}

#[test]
fn the_link_comes_up_when_the_bridge_and_perst_are_released() {
    let mut host = host();
    let lnksta = reg::PCIE_CAP + 0x12;
    // In reset: a root complex, the link down.
    assert_eq!(host.read(reg::STATUS), 0x80);
    assert_eq!(host.read16(lnksta), 0);
    host.link();
    assert_eq!(host.read(reg::STATUS) & 0xb0, 0xb0);
    // 5.0 GT/s, x1, the data link layer active.
    let status = host.read16(lnksta);
    assert_eq!(status & 0xf, 2);
    assert_eq!(status >> 4 & 0x3f, 1);
    assert_ne!(status & 0x2000, 0);
    // PERST# again: the link goes down.
    host.write(reg::SW_INIT, 1);
    assert_eq!(host.read(reg::STATUS) & 0x30, 0);
}

#[test]
fn the_vl805_answers_behind_the_root_port_through_the_data_window() {
    let mut host = host();
    host.write(0x18, 0x0001_0100);
    // The link is down: no answer.
    assert_eq!(host.config(1, 0, 0), u32::MAX);
    host.link();
    assert_eq!(host.config(1, 0, 0), 0x3483_1106);
    assert_eq!(host.config(1, 0, 2) >> 8, 0x0c_0330);
    // Only device 0 of the secondary bus is there.
    assert_eq!(host.config(1, 1, 0), u32::MAX);
    assert_eq!(host.config(2, 0, 0), u32::MAX);
    // A narrow read of the window.
    host.write(reg::EXT_CFG_INDEX, 1 << 20);
    assert_eq!(host.read16(reg::EXT_CFG_DATA + 2), 0x3483);
}

#[test]
fn the_outbound_window_reaches_the_bar_of_the_xhci() {
    let mut host = host();
    host.write(0x18, 0x0001_0100);
    host.link();
    // Size BAR 0: a 64-bit memory BAR.
    host.config_write(4, u32::MAX);
    let size = !(host.config(1, 0, 4) & !0xf) + 1;
    assert_eq!(host.config(1, 0, 4) & 0x6, 0x4);
    host.config_write(4, PCI as u32);
    host.config_write(5, 0);
    host.config_write(1, 0x0006);
    // Nothing is mapped before the window is set.
    let mut data = [0u8; 4];
    host.window.read(0, &mut data);
    assert_eq!(u32::from_le_bytes(data), u32::MAX);
    host.outbound(CPU, PCI, 1 << 30);
    assert_eq!(
        host.pcie.outbound_window(0),
        Outbound {
            cpu_base: CPU,
            cpu_limit: CPU + (1 << 30) - 1,
            pci_base: PCI,
        }
    );
    // CAPLENGTH and HCIVERSION, read through the window and directly.
    host.window.read(0, &mut data);
    let mut direct = [0u8; 4];
    host.xhci.lock().bar_read(0, 0, &mut direct);
    assert_eq!(data, direct);
    assert_ne!(u32::from_le_bytes(data), u32::MAX);
    // Past the BAR, inside the window: a master abort.
    host.window.read(u64::from(size) + 0x1000, &mut data);
    assert_eq!(u32::from_le_bytes(data), u32::MAX);
}

#[test]
fn an_msi_raises_the_line_until_it_is_cleared() {
    let mut host = host();
    let target = 0xf_ffff_fffc_u64;
    host.write(reg::MSI_BAR_LO, target as u32 | 1);
    host.write(reg::MSI_BAR_HI, (target >> 32) as u32);
    host.write(reg::MSI_DATA_CONFIG, 0xffe0_6540);
    // Masked after a reset: raised, but the line stays low.
    host.msi.signal(MsiMessage {
        address: target,
        data: 0x6543,
    });
    assert_eq!(host.read(reg::MSI_STATUS), 1 << 3);
    assert!(!host.line.high());
    host.write(reg::MSI_MASK_CLEAR, 1 << 3);
    assert_eq!(host.read(reg::MSI_MASK_STATUS), !(1 << 3));
    assert!(host.line.high());
    host.write(reg::MSI_CLEAR, 1 << 3);
    assert!(!host.line.high());
    assert_eq!(host.msi.status(), 0);
    // A write to another address, or with other data, is no MSI.
    for (address, data) in [(target - 4, 0x6543), (target, 0x7543)] {
        host.msi.signal(MsiMessage { address, data });
        assert_eq!(host.msi.status(), 0);
    }
    // The end of an interrupt leaves a vector still raised raised.
    host.msi.signal(MsiMessage {
        address: target,
        data: 0x6543,
    });
    host.write(reg::MSI_EOI, 1);
    assert!(host.line.high());
    // A reset of the machine masks and clears everything.
    host.pcie.reset();
    assert!(!host.line.high());
    assert_eq!(host.read(reg::MSI_MASK_STATUS), u32::MAX);
}

#[test]
fn the_serdes_enters_ssc_through_mdio() {
    let mut host = host();
    let packet = |register: u32, read: bool| (u32::from(read) << 20) | register;
    // Select the SSC block.
    host.write(reg::MDIO_ADDR, packet(0x1f, false));
    let _ = host.read(reg::MDIO_ADDR);
    host.write(reg::MDIO_WR_DATA, 0x8000_0000 | 0x1100);
    assert_eq!(host.read(reg::MDIO_WR_DATA) & 0x8000_0000, 0, "write done");
    // Read SSC_CNTL, set its override bits, write it back.
    host.write(reg::MDIO_ADDR, packet(2, true));
    let control = host.read(reg::MDIO_RD_DATA);
    assert_ne!(control & 0x8000_0000, 0, "read done");
    host.write(reg::MDIO_ADDR, packet(2, false));
    host.write(reg::MDIO_WR_DATA, 0x8000_0000 | (control & 0xffff) | 0xc000);
    host.write(reg::MDIO_ADDR, packet(2, true));
    assert_eq!(host.read(reg::MDIO_RD_DATA) & 0xffff, 0xc000);
    // SSC_STATUS: SSC on and the PLL locked.
    host.write(reg::MDIO_ADDR, packet(1, true));
    assert_eq!(host.read(reg::MDIO_RD_DATA) & 0x0c00, 0x0c00);
}

#[test]
fn a_snapshot_keeps_the_link_the_window_the_msi_and_the_serdes() {
    use vmlab_hv_devices::Snapshot;
    let mut from = host();
    from.link();
    from.outbound(CPU, PCI, 1 << 30);
    let target = 0xf_ffff_fffc_u64;
    from.write(reg::MSI_BAR_LO, target as u32 | 1);
    from.write(reg::MSI_BAR_HI, (target >> 32) as u32);
    from.write(reg::MSI_DATA_CONFIG, 0xffe0_6540);
    from.write(reg::MSI_MASK_CLEAR, 1 << 3);
    from.msi.signal(MsiMessage {
        address: target,
        data: 0x6543,
    });
    from.write(reg::MDIO_ADDR, 0x1f);
    from.write(reg::MDIO_WR_DATA, 0x8000_0000 | 0x1100);
    let bytes = from.pcie.save_state().unwrap();

    let mut other = host();
    assert!(!other.line.high());
    other.pcie.restore_state(&bytes).unwrap();
    assert_eq!(other.pcie.save_state().unwrap(), bytes);
    assert!(other.pcie.link_up());
    assert_eq!(other.pcie.outbound_windows(), from.pcie.outbound_windows());
    assert_eq!(other.window_translate(CPU), Some(PCI));
    assert!(other.line.high(), "the raised vector is unmasked");
    assert_eq!(other.msi.status(), 1 << 3);
    // Another device's section, or a shorter register block, is refused.
    assert!(other.pcie.restore_state(b"RPIDMA01{}").is_err());
    let mut short: serde_json::Value = serde_json::from_slice(&bytes[8..]).unwrap();
    short["regs"].as_array_mut().unwrap().pop();
    let mut bad = b"RPIPCI01".to_vec();
    bad.extend(serde_json::to_vec(&short).unwrap());
    assert!(other.pcie.restore_state(&bad).is_err());
}

impl Host {
    /// The PCI address that the outbound window gives a CPU address.
    fn window_translate(&self, cpu: u64) -> Option<u64> {
        Outbound::translate_any(&self.pcie.outbound.lock(), cpu)
    }
}

// ---- The BCM2712's host, the MIP and RP1 (RC15) -----------------------------

/// A line that counts its rising edges.
#[derive(Default)]
struct Edges(std::sync::atomic::AtomicU32, AtomicBool);

impl IrqLine for Edges {
    fn set_level(&self, high: bool) {
        if high && !self.1.swap(true, Ordering::SeqCst) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        if !high {
            self.1.store(false, Ordering::SeqCst);
        }
    }
}

impl Edges {
    fn count(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }
}

/// The CPU addresses of the Pi 5's tree: RP1's window onto PCI 0, and the
/// MIP0 block, which the third inbound window maps PCI 0xff_ffff_f000 onto.
const RP1_CPU: u64 = 0x1f_0000_0000;
const MIP0: u64 = 0x10_0013_0000;
const MIP_PCI: u64 = 0xff_ffff_f000;

struct Pi5Host {
    pcie: BrcmPcie,
    window: Window,
    mip: Arc<Mutex<super::super::mip::Mip>>,
    spis: Vec<Arc<Edges>>,
    rp1: Arc<Mutex<vmlab_hv_devices::rp1::Rp1>>,
}

fn pi5_host() -> Pi5Host {
    use super::super::mip::{Mip, MsiRouter};
    let spis: Vec<Arc<Edges>> = (0..64).map(|_| Arc::new(Edges::default())).collect();
    let mip = Arc::new(Mutex::new(Mip::new(
        0,
        spis.iter()
            .map(|line| line.clone() as Arc<dyn IrqLine>)
            .collect(),
    )));
    let inbound = Arc::new(Mutex::new(Vec::new()));
    let router = Arc::new(MsiRouter::new(inbound.clone(), vec![(MIP0, mip.clone())]));
    let rp1 = Arc::new(Mutex::new(vmlab_hv_devices::rp1::Rp1::new(router)));
    let root = Arc::new(Mutex::new(PciRoot::raspi5()));
    root.lock().add_device_at(0, 0, rp1.clone()).unwrap();
    let outbound = Arc::new(Mutex::new(Outbounds::default()));
    Pi5Host {
        pcie: BrcmPcie::bcm2712(root.clone(), outbound.clone(), inbound),
        window: Window::new(root, outbound, RP1_CPU),
        mip,
        spis,
        rp1,
    }
}

impl Pi5Host {
    fn read(&mut self, offset: usize) -> u32 {
        let mut data = [0u8; 4];
        self.pcie.read(offset as u64, &mut data);
        u32::from_le_bytes(data)
    }

    fn write(&mut self, offset: usize, value: u32) {
        self.pcie.write(offset as u64, &value.to_le_bytes());
    }

    fn config(&mut self, register: usize) -> u32 {
        self.write(reg::EXT_CFG_INDEX, 1 << 20);
        self.read(reg::EXT_CFG_DATA + register * 4)
    }

    fn config_write(&mut self, register: usize, value: u32) {
        self.write(reg::EXT_CFG_INDEX, 1 << 20);
        self.write(reg::EXT_CFG_DATA + register * 4, value);
    }

    fn window_read(&mut self, offset: u64) -> u32 {
        let mut data = [0u8; 4];
        self.window.read(offset, &mut data);
        u32::from_le_bytes(data)
    }

    fn window_write(&mut self, offset: u64, value: u32) {
        self.window.write(offset, &value.to_le_bytes());
    }

    /// Outbound window `win` as the driver writes it.
    fn outbound(&mut self, win: usize, cpu: u64, pci: u64, size: u64) {
        self.write(reg::win_lo(win), pci as u32);
        self.write(reg::win_hi(win), (pci >> 32) as u32);
        let base_mb = cpu >> 20;
        let limit_mb = (cpu + size - 1) >> 20;
        self.write(
            reg::win_base_limit(win),
            (((base_mb & 0xfff) as u32) << 4) | (((limit_mb & 0xfff) as u32) << 20),
        );
        self.write(reg::win_base_hi(win), (base_mb >> 12) as u32);
        self.write(reg::win_limit_hi(win), (limit_mb >> 12) as u32);
    }

    /// Inbound window `bar` as the driver of the 7712 family writes it:
    /// the PCI address with the size code, then the CPU address with the
    /// access enable.
    fn inbound(&mut self, bar: usize, pci: u64, cpu: u64, code: u32) {
        self.write(reg::rc_bar(bar), pci as u32 | code);
        self.write(reg::rc_bar(bar) + 4, (pci >> 32) as u32);
        self.write(reg::ubus_remap(bar), (cpu as u32 & !0xfff) | 1);
        self.write(reg::ubus_remap(bar) + 4, (cpu >> 32) as u32);
    }

    /// What the driver does up to the link: the windows of the tree, then
    /// PERST# released.
    fn bring_up(&mut self) {
        // The two `ranges` of the tree.
        self.outbound(0, RP1_CPU, 0, 0xffff_fffc);
        self.outbound(1, 0x1c_0000_0000, 0x4_0000_0000, 3 << 32);
        // The three `dma-ranges`: RP1's own window (4 MiB, code 7), RAM at
        // PCI 64 GiB (64 GiB, code 21), the MIP (4 KiB, code 0x1c).
        self.inbound(1, 0, RP1_CPU, 7);
        self.inbound(2, 0x10_0000_0000, 0, 21);
        self.inbound(3, MIP_PCI, MIP0, 0x1c);
        let control = self.read(reg::PCIE_CTRL);
        self.write(reg::PCIE_CTRL, control | reg::PCIE_CTRL_PERSTB);
    }
}

#[test]
fn the_bcm2712_root_port_comes_up_with_perstb_on_a_x4_link() {
    let mut host = pi5_host();
    assert_eq!(host.read(0), 0x2712_14e4);
    assert_eq!(host.read(0x08) & 0xff, 0x21);
    // A root complex, the link down while PERST# is asserted; the bridge
    // reset of 0x9210 is not this form's.
    assert_eq!(host.read(reg::STATUS), 0x80);
    host.write(reg::SW_INIT, 0);
    assert_eq!(host.read(reg::STATUS), 0x80);
    assert_eq!(host.config(0), u32::MAX);
    host.write(reg::PCIE_CTRL, reg::PCIE_CTRL_PERSTB);
    assert_eq!(host.read(reg::STATUS), 0xb0);
    // The link status of the PCIe capability: 5.0 GT/s, x4.
    let status = host.read(reg::PCIE_CAP + 0x10) >> 16;
    assert_eq!(status & 0x3ff, 0x42);
    // The BCM2711's MSI registers are plain registers here.
    host.write(reg::MSI_MASK_CLEAR, 0x5);
    assert_eq!(host.read(reg::MSI_MASK_CLEAR), 0x5);
    host.write(reg::PCIE_CTRL, 0);
    assert_eq!(host.read(reg::STATUS), 0x80);
}

#[test]
fn rp1_answers_behind_the_bcm2712_and_its_bar_1_at_pci_0() {
    let mut host = pi5_host();
    host.bring_up();
    assert_eq!(host.config(0), 0x0001_1de4);
    assert_eq!(host.config(2) >> 8, 0x02_0000);
    // BAR 1 sized at 4 MiB and placed at PCI 0, BAR 0 above it, memory
    // decoding on: the layout of a real Pi 5's log.
    host.config_write(5, u32::MAX);
    assert_eq!(!(host.config(5) & !0xf) + 1, 0x40_0000);
    host.config_write(5, 0);
    host.config_write(4, 0x41_0000);
    host.config_write(6, 0x40_0000);
    host.config_write(1, 0x0006);
    assert_eq!(host.window_read(0), vmlab_hv_devices::rp1::CHIP_ID);
    // BAR 0 through the window: the first table entry's vector control.
    assert_eq!(host.window_read(0x41_0000 + 12), 1);
    // The second window's 64-bit range has nothing behind it.
    assert_eq!(
        Outbound::translate_any(&host.pcie.outbound_windows(), 0x1c_0000_0000),
        Some(0x4_0000_0000)
    );
    // The inbound windows as the registers say.
    assert_eq!(
        host.pcie.inbound_windows(),
        [
            Inbound {
                pci: 0,
                size: 0x40_0000,
                cpu: RP1_CPU
            },
            Inbound {
                pci: 0x10_0000_0000,
                size: 0x10_0000_0000,
                cpu: 0
            },
            Inbound {
                pci: MIP_PCI,
                size: 0x1000,
                cpu: MIP0
            },
        ]
    );
    // A reset of the machine takes the link and the windows down.
    host.pcie.reset();
    assert!(!host.pcie.link_up());
    assert!(host.pcie.inbound_windows().is_empty());
}

#[test]
fn an_interrupt_of_rp1_raises_its_spi_through_msi_x_and_the_mip() {
    use vmlab_hv_devices::rp1::{MSIX_CFG_ENABLE, map};
    let mut host = pi5_host();
    host.bring_up();
    host.config_write(5, 0);
    host.config_write(4, 0x41_0000);
    host.config_write(1, 0x0006);
    // The MIP driver's probe: every vector unmasked and an edge for the
    // host, masked for the VPU.
    {
        let mut mip = host.mip.lock();
        mip.write_register(0x40, 0);
        mip.write_register(0x50, 0);
        mip.write_register(0x60, u32::MAX);
        mip.write_register(0x70, u32::MAX);
        mip.write_register(0x20, u32::MAX);
        mip.write_register(0x30, u32::MAX);
    }
    // MSI-X on, vector 6 (the network's) at the MIP's address with data
    // 6, its MSIX_CFG enabled.
    let control = host.config(0x50 / 4);
    host.config_write(0x50 / 4, control | 0x8000_0000);
    let entry = 0x41_0000 + 16 * 6;
    host.window_write(entry, MIP_PCI as u32);
    host.window_write(entry + 4, (MIP_PCI >> 32) as u32);
    host.window_write(entry + 8, 6);
    host.window_write(entry + 12, 0);
    host.window_write(map::PCIE_APBS + 0x800 + 8 + 4 * 6, MSIX_CFG_ENABLE);
    let line = host.rp1.lock().interrupts().line(6);
    line.set_level(true);
    assert_eq!(host.spis[6].count(), 1);
    assert_eq!(host.spis.iter().map(|spi| spi.count()).sum::<u32>(), 1);
    line.set_level(false);
    line.set_level(true);
    assert_eq!(host.spis[6].count(), 2);
    // Masked at the MIP, the vector stays raised and signals at the
    // unmask.
    host.mip.lock().write_register(0x40, 1 << 6);
    line.set_level(false);
    line.set_level(true);
    assert_eq!(host.spis[6].count(), 2);
    assert_eq!(host.mip.lock().raised(), 1 << 6);
    host.mip.lock().write_register(0x40, 0);
    assert_eq!(host.spis[6].count(), 3);
    assert_eq!(host.mip.lock().raised(), 0);
    // Without the inbound window to the MIP the message is lost.
    host.inbound(3, 0, 0, 0);
    line.set_level(false);
    line.set_level(true);
    assert_eq!(host.spis[6].count(), 3);
}
