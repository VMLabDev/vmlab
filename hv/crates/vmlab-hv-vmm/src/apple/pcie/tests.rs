//! P3 tests of the Apple PCIe host against what m1n1's `src/pcie.c` and
//! Linux's `pcie-apple.c` write and wait for, with the BCM57762 behind
//! port 2.

use std::sync::atomic::{AtomicBool, Ordering};

use vm_memory::GuestAddress;
use vmlab_hv_devices::GuestMemory;
use vmlab_hv_devices::apple::aic::{EVENT, EVENT_IRQ, MASK_CLR, TARGET_CPU};
use vmlab_hv_devices::nic::tg3::{self, Tg3};

use super::*;

#[derive(Default)]
struct Line(AtomicBool);

impl IrqLine for Line {
    fn set_level(&self, high: bool) {
        self.0.store(high, Ordering::SeqCst);
    }
}

const DOORBELL: u32 = 0xffff_f000;
const BAR: u64 = 0xc010_0000;

struct Host {
    ecam: Region,
    rc: Region,
    ports: Vec<Region>,
    window: Window,
    aic: Arc<Mutex<Aic>>,
    cpu: Arc<Line>,
    host: Arc<Mutex<ApplePcie>>,
}

fn host() -> Host {
    let cpu = Arc::new(Line::default());
    let aic = Arc::new(Mutex::new(Aic::new(vec![cpu.clone() as Arc<dyn IrqLine>])));
    let roots: Vec<_> = (0..PORTS)
        .map(|_| Arc::new(Mutex::new(PciRoot::virt(0))))
        .collect();
    let irqs: Vec<_> = [695, 698, 701]
        .iter()
        .enumerate()
        .map(|(port, irq)| PortIrq::new(port, Aic::irq_line(&aic, *irq), aic.clone()))
        .collect();
    let memory = GuestMemory::from_ranges(&[(GuestAddress(0), 1 << 20)]).unwrap();
    let nic = Tg3::new(
        "tg3",
        [2, 0, 0, 0, 0, 1],
        memory,
        irqs[2].intx(0),
        irqs[2].clone(),
    )
    .unwrap();
    roots[2]
        .lock()
        .add_device_at(0, 0, Arc::new(Mutex::new(nic)))
        .unwrap();
    let host = Arc::new(Mutex::new(ApplePcie::new(roots.clone(), irqs)));
    {
        let mut aic = aic.lock();
        for irq in [695, 701, MSI_IRQ, MSI_IRQ + 5] {
            aic.write_register(0, TARGET_CPU + irq as u64 * 4, 1);
            aic.write_register(0, MASK_CLR + (irq as u64 / 32) * 4, 1 << (irq % 32));
        }
    }
    let region = |block| Region {
        host: host.clone(),
        block,
    };
    Host {
        ecam: region(Block::Ecam),
        rc: region(Block::Rc),
        ports: (0..PORTS).map(|p| region(Block::Port(p))).collect(),
        window: Window::new(roots, 0xc000_0000),
        aic,
        cpu,
        host,
    }
}

fn read(device: &mut dyn BusDevice, offset: u64) -> u32 {
    let mut data = [0u8; 4];
    device.read(offset, &mut data);
    u32::from_le_bytes(data)
}

fn write(device: &mut dyn BusDevice, offset: u64, value: u32) {
    device.write(offset, &value.to_le_bytes());
}

fn ecam(bus: u64, device: u64, function: u64, reg: u64) -> u64 {
    bus << 20 | device << 15 | function << 12 | reg
}

/// `apple_pcie_setup_port` up to the start of the link.
fn bring_up(h: &mut Host, port: usize) {
    let p = &mut h.ports[port];
    write(p, reg::PORT_APPCLK as u64, reg::PORT_APPCLK_EN);
    let phy = (reg::PHY_BASE + reg::PHY_STRIDE * (port + 1)) as u64;
    write(&mut h.rc, phy, reg::PHY_LANE_CFG_REFCLK0REQ);
    assert_ne!(read(&mut h.rc, phy) & reg::PHY_LANE_CFG_REFCLK0ACK, 0);
    write(
        &mut h.rc,
        phy,
        reg::PHY_LANE_CFG_REFCLK0REQ | reg::PHY_LANE_CFG_REFCLK1REQ,
    );
    assert_ne!(read(&mut h.rc, phy) & reg::PHY_LANE_CFG_REFCLK1ACK, 0);
    let p = &mut h.ports[port];
    assert_eq!(read(p, reg::PORT_STATUS as u64), 0, "PERST# is asserted");
    write(p, reg::PORT_PERST as u64, reg::PORT_PERST_OFF);
    assert_eq!(read(p, reg::PORT_STATUS as u64), reg::PORT_STATUS_READY);
    write(p, reg::PORT_INTMSK as u64, u32::MAX);
    write(p, reg::PORT_INTSTAT as u64, u32::MAX);
    write(p, reg::PORT_MSIADDR as u64, DOORBELL);
    write(p, reg::PORT_MSIBASE as u64, 0);
    write(p, reg::PORT_MSICFG as u64, 5 << 4 | reg::PORT_MSICFG_EN);
    // The RAZ/WI probe of the RID to SID table.
    let mut entries = 0;
    for i in 0..64u64 {
        let at = reg::PORT_RID2SID as u64 + 4 * i;
        write(p, at, 0xbad1d);
        if read(p, at) != 0xbad1d {
            break;
        }
        write(p, at, 0);
        entries += 1;
    }
    assert_eq!(entries, reg::RID2SID_ENTRIES);
    write(
        p,
        reg::PORT_INTMSKCLR as u64,
        reg::PORT_INT_LINK_UP | reg::PORT_INT_LINK_DOWN,
    );
    write(p, reg::PORT_LTSSMCTL as u64, reg::PORT_LTSSMCTL_START);
}

#[test]
fn the_core_block_gives_the_clock_and_acknowledges_each_request_of_m1n1() {
    let mut h = host();
    assert_ne!(
        read(&mut h.rc, reg::CORE_RC_PHYIF_STAT as u64) & reg::CORE_RC_PHYIF_STAT_REFCLK,
        0
    );
    // m1n1's common PHY at 0x80000: CLK0REQ, CLK1REQ, then the reset bit
    // cleared; the PHY interface's run bit.
    let phy = reg::PHY_BASE as u64;
    write(&mut h.rc, phy, 0x80 | 1);
    assert_eq!(read(&mut h.rc, phy), 0x80 | 1 | 4);
    write(&mut h.rc, phy, 0x80 | 3);
    assert_eq!(read(&mut h.rc, phy), 0x80 | 3 | 0xc);
    write(&mut h.rc, phy, 3);
    write(&mut h.rc, reg::CORE_RC_PHYIF_CTL as u64, 1);
    assert_eq!(read(&mut h.rc, reg::CORE_RC_PHYIF_CTL as u64), 1);
    // A tunable's word in the PHY IP block is stored.
    write(&mut h.rc, 0xc_6238, 0x15);
    assert_eq!(read(&mut h.rc, 0xc_6238), 0x15);
    write(&mut h.rc, reg::CORE_RC_CTL as u64, 1);
    assert_eq!(read(&mut h.rc, reg::CORE_RC_STAT as u64), 1);
}

#[test]
fn the_link_of_the_port_with_the_function_comes_up_and_interrupts() {
    let mut h = host();
    // m1n1's wait: never busy.
    for port in 0..PORTS {
        let p = &mut h.ports[port];
        assert_eq!(
            read(p, reg::PORT_LINKSTS as u64) & reg::PORT_LINKSTS_BUSY,
            0
        );
    }
    bring_up(&mut h, 0);
    assert!(
        !h.host.lock().link_up(0),
        "an empty port keeps its link down"
    );
    assert_eq!(read(&mut h.ports[0], reg::PORT_INTSTAT as u64), 0);
    assert!(!h.cpu.0.load(Ordering::SeqCst));
    bring_up(&mut h, 2);
    assert!(h.host.lock().link_up(2));
    let p = &mut h.ports[2];
    assert_ne!(read(p, reg::PORT_LINKSTS as u64) & reg::PORT_LINKSTS_UP, 0);
    assert_eq!(read(p, reg::PORT_INTSTAT as u64), reg::PORT_INT_LINK_UP);
    // The port's interrupt, AIC 701, is pending.
    assert!(h.cpu.0.load(Ordering::SeqCst));
    assert_eq!(h.aic.lock().read_register(0, EVENT), EVENT_IRQ | 701);
    write(p, reg::PORT_INTSTAT as u64, reg::PORT_INT_LINK_UP);
    assert_eq!(read(p, reg::PORT_INTSTAT as u64), 0);
    // A masked latch does not raise the line.
    write(p, reg::PORT_INTMSKSET as u64, reg::PORT_INT_LINK_DOWN);
    write(p, reg::PORT_PERST as u64, 0);
    assert!(!h.host.lock().link_up(2));
    assert_eq!(read(p, reg::PORT_INTSTAT as u64), reg::PORT_INT_LINK_DOWN);
}

#[test]
fn the_ecam_holds_three_root_ports_and_the_function_behind_port_2() {
    let mut h = host();
    for device in 0..3 {
        assert_eq!(read(&mut h.ecam, ecam(0, device, 0, 0)), ROOT_PORT_ID);
        assert_eq!(read(&mut h.ecam, ecam(0, device, 0, 8)) >> 8, 0x06_0400);
        assert_eq!(
            (read(&mut h.ecam, ecam(0, device, 0, 0x0c)) >> 16) & 0x7f,
            1
        );
    }
    assert_eq!(read(&mut h.ecam, ecam(0, 3, 0, 0)), u32::MAX);
    assert_eq!(read(&mut h.ecam, ecam(0, 0, 1, 0)), u32::MAX);
    // The capability list of a root port: PM, then a PCIe root port.
    assert_eq!(read(&mut h.ecam, ecam(0, 2, 0, 0x34)) & 0xff, 0x40);
    assert_eq!(read(&mut h.ecam, ecam(0, 2, 0, 0x40)) & 0xffff, 0x7001);
    assert_eq!(read(&mut h.ecam, ecam(0, 2, 0, 0x70)), 0x0042_0010);
    // Linux numbers the buses: 1, 2, 3.
    for (device, bus) in [(0u64, 1u32), (1, 2), (2, 3)] {
        write(&mut h.ecam, ecam(0, device, 0, 0x18), bus << 16 | bus << 8);
    }
    assert_eq!(read(&mut h.ecam, ecam(3, 0, 0, 0)), u32::MAX, "no link yet");
    bring_up(&mut h, 2);
    assert_eq!(read(&mut h.ecam, ecam(3, 0, 0, 0)), tg3::VENDOR_DEVICE);
    assert_eq!(read(&mut h.ecam, ecam(3, 1, 0, 0)), u32::MAX);
    assert_eq!(read(&mut h.ecam, ecam(1, 0, 0, 0)), u32::MAX);
    // The link status: 5 GT/s, x1, data link layer active.
    let status = read(&mut h.ecam, ecam(0, 2, 0, 0x80)) >> 16;
    assert_eq!(status & 0xf, 2);
    assert_eq!((status >> 4) & 0x3f, 1);
    assert_ne!(status & 1 << 13, 0);
    // A byte read of the function's configuration space.
    let mut byte = [0u8; 1];
    h.ecam.read(ecam(3, 0, 0, 1), &mut byte);
    assert_eq!(byte[0], 0x14);
}

#[test]
fn the_link_capabilities_are_writable_only_while_dbi_allows() {
    let mut h = host();
    let lnkcap = ecam(0, 1, 0, 0x7c);
    let before = read(&mut h.ecam, lnkcap);
    write(&mut h.ecam, lnkcap, before & !0xf | 1);
    assert_eq!(read(&mut h.ecam, lnkcap), before, "read-only");
    write(
        &mut h.ecam,
        ecam(0, 1, 0, reg::DBI_RO_WR as u64),
        reg::DBI_RO_WR_EN,
    );
    write(&mut h.ecam, lnkcap, before & !0xf | 1);
    assert_eq!(read(&mut h.ecam, lnkcap) & 0xf, 1);
    write(&mut h.ecam, ecam(0, 1, 0, 0x710), 0x0001_0120);
    assert_eq!(read(&mut h.ecam, ecam(0, 1, 0, 0x710)), 0x0001_0120);
    write(&mut h.ecam, ecam(0, 1, 0, reg::DBI_RO_WR as u64), 0);
    write(&mut h.ecam, lnkcap, before);
    assert_eq!(read(&mut h.ecam, lnkcap) & 0xf, 1, "locked again");
}

#[test]
fn the_functions_bar_and_its_message_interrupt_reach_the_cpu() {
    let mut h = host();
    write(&mut h.ecam, ecam(0, 2, 0, 0x18), 3 << 16 | 3 << 8);
    bring_up(&mut h, 2);
    let function = |reg| ecam(3, 0, 0, reg);
    write(&mut h.ecam, function(0x10), BAR as u32);
    write(&mut h.ecam, function(0x14), 0);
    write(&mut h.ecam, function(0x04), 0x6);
    // The window at CPU 0x6_c000_0000 is PCI 0xc000_0000.
    let offset = BAR - 0xc000_0000;
    assert_eq!(read(&mut h.window, offset), tg3::VENDOR_DEVICE);
    assert_eq!(
        read(&mut h.window, offset + 0x10_0000),
        u32::MAX,
        "no BAR there"
    );
    // The function's MSI to the doorbell, with the data Linux gives it.
    write(&mut h.ecam, function(0x5c), DOORBELL);
    write(&mut h.ecam, function(0x60), 0);
    write(&mut h.ecam, function(0x64), 5);
    let control = read(&mut h.ecam, function(0x58));
    write(&mut h.ecam, function(0x58), 0x0001_0000 | control);
    write(
        &mut h.window,
        offset + tg3::MSGINT_MODE as u64,
        tg3::MSGINT_MODE_ENABLE,
    );
    write(
        &mut h.window,
        offset + tg3::HOSTCC_STATUS_BLK_HOST_ADDR as u64 + 4,
        0x1000,
    );
    write(&mut h.window, offset + tg3::MISC_HOST_CTRL as u64, 0x200);
    let aic_pending = |h: &Host| h.aic.lock().read_register(0, EVENT);
    while aic_pending(&h) != 0 {}
    write(
        &mut h.window,
        offset + tg3::HOSTCC_MODE as u64,
        tg3::HOSTCC_MODE_ENABLE | tg3::HOSTCC_MODE_NOW,
    );
    assert_eq!(aic_pending(&h), EVENT_IRQ | (MSI_IRQ as u32 + 5));
    // With messages off at the port, the write is dropped.
    {
        let irq = MSI_IRQ as u64 + 5;
        h.aic
            .lock()
            .write_register(0, MASK_CLR + (irq / 32) * 4, 1 << (irq % 32));
    }
    write(&mut h.ports[2], reg::PORT_MSICFG as u64, 0);
    write(&mut h.window, offset + tg3::INT_MBOX_0 as u64, 0);
    write(
        &mut h.window,
        offset + tg3::HOSTCC_MODE as u64,
        tg3::HOSTCC_MODE_ENABLE | tg3::HOSTCC_MODE_NOW,
    );
    assert_eq!(aic_pending(&h), 0);
}

/// Card #2778 (MC6z): the debug tracer of a port's LTSSM block is done and
/// holds no entry: the status at +0x30 has bit 12 and no other bit, so a
/// guest that waits for the tracer before it reads it stops at once. Every
/// other register reads 0 and a write changes nothing.
#[test]
fn the_ltssm_tracer_of_a_port_is_done_and_empty() {
    let mut block = Ltssm;
    assert_eq!(LTSSM_TRACER_STATUS, 0x30);
    assert_eq!(read(&mut block, LTSSM_TRACER_STATUS), 1 << 12);
    let mut turns = 0;
    while read(&mut block, LTSSM_TRACER_STATUS) & LTSSM_TRACER_DONE == 0 && turns < 8 {
        turns += 1;
    }
    assert_eq!(turns, 0);
    // m1n1's four writes of the T602x, with made-up values, and one of the
    // status: nothing changes.
    for (offset, value) in [(0x10, 0x55), (0x14, 0x66), (0x1c, 0x77), (0x20, 0x88)] {
        write(&mut block, offset, value);
        assert_eq!(read(&mut block, offset), 0, "{offset:#x}");
    }
    write(&mut block, LTSSM_TRACER_STATUS, 0);
    assert_eq!(read(&mut block, LTSSM_TRACER_STATUS), LTSSM_TRACER_DONE);
    assert_eq!(read(&mut block, LTSSM_SIZE - 4), 0);
    // One byte of the status.
    let mut byte = [0u8; 1];
    block.read(LTSSM_TRACER_STATUS + 1, &mut byte);
    assert_eq!(byte[0], (LTSSM_TRACER_DONE >> 8) as u8);
}
