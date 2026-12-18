//! The PCIe host of the Apple M1 (phase asahi, card Z21, feature N24 and
//! part K8 of `hv/docs/plans/phase-asahi/DESIGN.md`): `apple,t8103-pcie`
//! in the Linux tree, `apcie,t8103` in the ADT. Three root ports, each a
//! bus of its own behind it, one ECAM for every bus, a core block with a
//! PHY per port, a register block per port with its link, its interrupts
//! and its message interrupts, and two windows of CPU addresses onto PCI
//! memory.
//!
//! Sources read, for facts, nothing copied: W4, Linux v6.18
//! `drivers/pci/controller/pcie-apple.c` (the core and port registers of
//! the t8103, the order of the bring-up, what it polls, the MSI doorbell
//! and the RID to SID table), the node `pcie@690000000` and its ports in
//! `t8103.dtsi`, and `t8103-j274.dts`; W2, m1n1 v1.9.9 `src/pcie.c` (the
//! ADT's `reg` order and the properties it needs, the PHY's clock request
//! and acknowledge, the port's PERST# and status, the link's busy bit, the
//! DesignWare registers of the root port's configuration space it writes)
//! and `src/tunables.c`; the PCI Express base specification for the type 1
//! header and the capabilities. No Apple file, no QEMU source (QEMU has no
//! such host).
//!
//! What the model does:
//!
//! - The core block (`rc`, 1 MiB): the reference clock is always there
//!   (`CORE_RC_PHYIF_STAT`), the RC's ready bit follows its run bit, and a
//!   PHY's lane configuration word (offset 0 of each 16 KiB PHY block from
//!   0x80000, m1n1's common PHY and Linux's `CORE_PHY_DEFAULT_BASE`)
//!   acknowledges each clock request at once. Every other word is stored,
//!   which takes m1n1's tunables and fuse values.
//! - A port block (16 KiB): `PORT_STATUS` is ready while the application
//!   clock runs and PERST# is released; `PORT_LINKSTS` is never busy and
//!   says up while the link is. A write of `PORT_LTSSMCTL`'s start brings
//!   the link up when a function is behind the port, and latches
//!   `LINK_UP` in `PORT_INTSTAT`; a port with nothing behind it keeps its
//!   link down, as an empty slot does. Asserting PERST# again takes the
//!   link down (`LINK_DOWN`). `PORT_INTSTAT`'s INTx bits are the levels of
//!   the function's INTx lines, the others latch and clear by writing
//!   them; `PORT_INTMSK` with its set and clear words masks them; the
//!   port's AIC interrupt is high while one is pending and unmasked. The
//!   RID to SID table has 16 entries (mark D: from memory); an entry that
//!   maps the function to another SID than the tree's is logged, as the
//!   function's DMA goes through the stream the machine wired.
//! - A message interrupt is a write of the function to the address of
//!   `PORT_MSIADDR` while `PORT_MSICFG` enables them: it pulses the AIC
//!   interrupt 704 + `PORT_MSIBASE` + (the data modulo the vector count of
//!   `PORT_MSICFG`), the 32 edge interrupts of the tree's `msi-ranges`.
//!   The write never reaches the DART: the port takes it first.
//! - The ECAM (16 MiB): bus 0 holds the three root ports at devices 0 to
//!   2, whose type 1 configuration space the model keeps (106b:100c, mark
//!   D: from memory), with a power management capability and a PCI
//!   Express root port capability at 0x70, and the DesignWare words m1n1
//!   writes from 0x700 (the link capabilities are writable only while
//!   `DBI_RO_WR` allows). A bus that a root port's secondary bus number
//!   names, with its link up, holds the function at device 0. Every other
//!   address reads all ones.
//! - The windows: CPU 0x6_a000_0000 (512 MiB) is PCI memory at the same
//!   address, prefetchable and 64-bit; CPU 0x6_c000_0000 (1 GiB) is PCI
//!   0xc000_0000. An access goes to the BAR that decodes it.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::Mutex;
use vmlab_hv_devices::apple::aic::Aic;
use vmlab_hv_devices::{
    BusDevice, DeviceError, IrqLine, MsiMessage, MsiSink, Resettable, Snapshot,
};

use crate::pci::PciRoot;

/// The root ports.
pub const PORTS: usize = 3;

/// The BAR states of one root's functions: each slot with its BARs'
/// addresses and whether each decodes.
type RootBars = Vec<(u8, Vec<(u64, bool)>)>;
/// The size of the ECAM: buses 0 to 15 (the tree's `bus-range` is 0 to 3).
pub const ECAM_SIZE: u64 = 0x100_0000;
/// The size of the core block.
pub const RC_SIZE: u64 = 0x10_0000;
/// The size of a port's register block.
pub const PORT_SIZE: u64 = 0x4000;
/// The first AIC interrupt of the message interrupts, and their count.
pub const MSI_IRQ: usize = 704;
pub const MSI_VECTORS: u32 = 32;
/// The SID of a function behind each port: the tree's `iommu-map`.
pub const FUNCTION_SID: u32 = 1;

pub mod reg {
    // The core block.
    pub const CORE_RC_PHYIF_CTL: usize = 0x24;
    pub const CORE_RC_PHYIF_STAT: usize = 0x28;
    pub const CORE_RC_PHYIF_STAT_REFCLK: u32 = 1 << 4;
    pub const CORE_RC_CTL: usize = 0x50;
    pub const CORE_RC_STAT: usize = 0x58;
    /// The PHY blocks: m1n1's common PHY at 0x80000, each port's at
    /// 0x84000 + 0x4000 * port.
    pub const PHY_BASE: usize = 0x8_0000;
    pub const PHY_END: usize = 0x9_0000;
    pub const PHY_STRIDE: usize = 0x4000;
    pub const PHY_LANE_CFG_REFCLK0REQ: u32 = 1 << 0;
    pub const PHY_LANE_CFG_REFCLK1REQ: u32 = 1 << 1;
    pub const PHY_LANE_CFG_REFCLK0ACK: u32 = 1 << 2;
    pub const PHY_LANE_CFG_REFCLK1ACK: u32 = 1 << 3;

    // A port block.
    pub const PORT_LTSSMCTL: usize = 0x80;
    pub const PORT_LTSSMCTL_START: u32 = 1 << 0;
    pub const PORT_INTSTAT: usize = 0x100;
    pub const PORT_INTMSK: usize = 0x104;
    pub const PORT_INTMSKSET: usize = 0x108;
    pub const PORT_INTMSKCLR: usize = 0x10c;
    pub const PORT_INT_INTX_MASK: u32 = 0xf;
    pub const PORT_INT_LINK_UP: u32 = 1 << 12;
    pub const PORT_INT_LINK_DOWN: u32 = 1 << 14;
    pub const PORT_MSICFG: usize = 0x124;
    pub const PORT_MSICFG_EN: u32 = 1 << 0;
    pub const PORT_MSIBASE: usize = 0x128;
    pub const PORT_MSIADDR: usize = 0x168;
    pub const PORT_LINKSTS: usize = 0x208;
    pub const PORT_LINKSTS_UP: u32 = 1 << 0;
    pub const PORT_LINKSTS_BUSY: u32 = 1 << 2;
    pub const PORT_LINKCMDSTS: usize = 0x210;
    pub const PORT_APPCLK: usize = 0x800;
    pub const PORT_APPCLK_EN: u32 = 1 << 0;
    pub const PORT_STATUS: usize = 0x804;
    pub const PORT_STATUS_READY: u32 = 1 << 0;
    pub const PORT_PERST: usize = 0x814;
    pub const PORT_PERST_OFF: u32 = 1 << 0;
    pub const PORT_RID2SID: usize = 0x828;
    pub const PORT_RID2SID_VALID: u32 = 1 << 31;
    pub const RID2SID_ENTRIES: usize = 16;
    /// The entries Linux probes (`max_rid2sid` of the t8103): those past
    /// the model's read as zero and ignore a write.
    pub const RID2SID_PROBED: usize = 64;

    // A root port's configuration space.
    pub const PM_CAP: usize = 0x40;
    pub const PCIE_CAP: usize = 0x70;
    pub const DBI_RO_WR: usize = 0x8bc;
    pub const DBI_RO_WR_EN: u32 = 1 << 0;
}

/// The root ports' identity.
pub const ROOT_PORT_ID: u32 = 0x100c_106b;

/// The interrupt state of a port, apart from the host's lock: a function
/// raises its INTx lines and sends its messages from under its own lock,
/// and the host reaches the function from under the host's.
struct PortIrqState {
    intstat: u32,
    intmsk: u32,
    intx: u32,
    msicfg: u32,
    msibase: u32,
    msiaddr: u32,
    level: Option<bool>,
}

impl PortIrqState {
    const RESET: Self = Self {
        intstat: 0,
        intmsk: u32::MAX,
        intx: 0,
        msicfg: 0,
        msibase: 0,
        msiaddr: 0,
        level: None,
    };
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedIrq {
    intstat: u32,
    intmsk: u32,
    msicfg: u32,
    msibase: u32,
    msiaddr: u32,
}

/// A port's interrupts: its AIC line, and the AIC for the messages.
pub struct PortIrq {
    port: usize,
    state: Mutex<PortIrqState>,
    line: Arc<dyn IrqLine>,
    aic: Arc<Mutex<Aic>>,
}

impl PortIrq {
    pub fn new(port: usize, line: Arc<dyn IrqLine>, aic: Arc<Mutex<Aic>>) -> Arc<Self> {
        Arc::new(Self {
            port,
            state: Mutex::new(PortIrqState::RESET),
            line,
            aic,
        })
    }

    fn change<R>(&self, change: impl FnOnce(&mut PortIrqState) -> R) -> R {
        let mut state = self.state.lock();
        let result = change(&mut state);
        let level = (state.intstat | state.intx) & !state.intmsk != 0;
        if state.level != Some(level) {
            state.level = Some(level);
            self.line.set_level(level);
        }
        result
    }

    /// The INTx line `pin` (0 for INTA) of the function behind the port.
    pub fn intx(self: &Arc<Self>, pin: u32) -> Arc<dyn IrqLine> {
        Arc::new(Intx {
            irq: self.clone(),
            bit: 1 << (pin & 3),
        })
    }
}

/// The message interrupts of the function behind a port.
impl MsiSink for PortIrq {
    fn signal(&self, msg: MsiMessage) {
        let (cfg, base, address) = {
            let state = self.state.lock();
            (state.msicfg, state.msibase, state.msiaddr)
        };
        if cfg & reg::PORT_MSICFG_EN == 0 || msg.address != u64::from(address) {
            log::warn!(
                "apple/pcie: port {}: a message to {:#x} with messages {} at {address:#x}: dropped",
                self.port,
                msg.address,
                if cfg & reg::PORT_MSICFG_EN != 0 {
                    "on"
                } else {
                    "off"
                },
            );
            return;
        }
        let count = 1u32 << ((cfg >> 4) & 0x1f).min(5);
        let vector = (base & 0xffff) + (msg.data & (count - 1));
        if vector < MSI_VECTORS {
            self.aic.lock().pulse_irq(MSI_IRQ + vector as usize);
        }
    }
}

struct Intx {
    irq: Arc<PortIrq>,
    bit: u32,
}

impl IrqLine for Intx {
    fn set_level(&self, high: bool) {
        self.irq.change(|state| {
            if high {
                state.intx |= self.bit;
            } else {
                state.intx &= !self.bit;
            }
        });
    }
}

/// A root port: its register block, its configuration space and its link.
struct Port {
    regs: BTreeMap<usize, u32>,
    config: Vec<u32>,
    link: bool,
    rid2sid: [u32; reg::RID2SID_ENTRIES],
    /// The function behind the port, if any, and the SID its DMA uses.
    present: bool,
    sid_logged: bool,
}

impl Port {
    fn new(index: usize, present: bool) -> Self {
        let mut port = Self {
            regs: BTreeMap::new(),
            config: vec![0; 1024],
            link: false,
            rid2sid: [0; reg::RID2SID_ENTRIES],
            present,
            sid_logged: false,
        };
        port.reset_config(index);
        port
    }

    fn reset_config(&mut self, index: usize) {
        self.config.fill(0);
        let pcie = reg::PCIE_CAP;
        // Link capabilities: 5 GT/s, x1, data link layer active reporting,
        // the port number.
        self.config[(pcie + 0x0c) / 4] = 0x0010_0012 | (index as u32) << 24;
        // Link capabilities 2: 2.5 and 5 GT/s; link control 2: 5 GT/s.
        self.config[(pcie + 0x2c) / 4] = 0x6;
        self.config[(pcie + 0x30) / 4] = 0x2;
    }

    fn reg(&self, offset: usize) -> u32 {
        self.regs.get(&offset).copied().unwrap_or(0)
    }

    fn set(&mut self, offset: usize, value: u32) {
        if value == 0 {
            self.regs.remove(&offset);
        } else {
            self.regs.insert(offset, value);
        }
    }

    fn secondary(&self) -> u8 {
        (self.config[0x18 / 4] >> 8) as u8
    }

    /// A dword of the configuration space.
    fn config_read(&self, offset: usize) -> u32 {
        let pcie = reg::PCIE_CAP;
        let stored = self.config.get(offset / 4).copied().unwrap_or(0);
        match offset {
            0x00 => ROOT_PORT_ID,
            // Status: a capability list.
            0x04 => (stored & 0xffff) | 0x0010_0000,
            // A PCI-to-PCI bridge, revision 1.
            0x08 => 0x0604_0001,
            0x0c => 0x0001_0000 | (stored & 0xffff),
            // A 64-bit prefetchable window.
            0x24 => stored | 0x0001_0001,
            0x34 => reg::PM_CAP as u32,
            o if o == reg::PM_CAP => 0x0003_0001 | (pcie as u32) << 8,
            // PCI Express version 2, a root port.
            o if o == pcie => 0x0042_0010,
            // A payload of 256 bytes, role-based error reporting.
            o if o == pcie + 0x04 => 0x0000_8001,
            o if o == pcie + 0x10 => {
                let status = if self.link {
                    // The speed the link trained at: the lower of the
                    // target and the function's 5 GT/s; x1; active.
                    let target = (self.config[(pcie + 0x30) / 4] & 0xf).clamp(1, 2);
                    0x2010 | target
                } else {
                    0
                };
                (stored & 0xffff) | status << 16
            }
            _ => stored,
        }
    }

    /// The bits of a configuration dword that a write changes.
    fn config_writable(&self, offset: usize) -> u32 {
        let pcie = reg::PCIE_CAP;
        let dbi = self.config[reg::DBI_RO_WR / 4] & reg::DBI_RO_WR_EN != 0;
        match offset {
            0x04 => 0x0000_0547,
            0x0c => 0x0000_ffff,
            0x18 => 0xffff_ffff,
            0x20 | 0x24 => 0xfff0_fff0,
            0x28 | 0x2c => 0xffff_ffff,
            0x3c => 0xffff_00ff,
            o if o == reg::PM_CAP + 4 => 0x0000_8103,
            o if o == pcie + 0x08
                || o == pcie + 0x10
                || o == pcie + 0x1c
                || o == pcie + 0x28
                || o == pcie + 0x30 =>
            {
                0x0000_ffff
            }
            o if (o == pcie + 0x0c || o == pcie + 0x2c) && dbi => u32::MAX,
            o if (0x700..0x1000).contains(&o) => u32::MAX,
            _ => 0,
        }
    }

    fn config_write(&mut self, offset: usize, value: u32, mask: u32) {
        let keep = self.config_writable(offset) & mask;
        if let Some(word) = self.config.get_mut(offset / 4) {
            *word = (*word & !keep) | (value & keep);
        }
    }
}

/// What the ECAM decodes an address to.
enum Target {
    RootPort(usize),
    Function(Arc<Mutex<PciRoot>>, u8),
    None,
}

/// The host. Its blocks reach the bus through [`Region`].
pub struct ApplePcie {
    rc: BTreeMap<usize, u32>,
    ports: Vec<Port>,
    roots: Vec<Arc<Mutex<PciRoot>>>,
    irqs: Vec<Arc<PortIrq>>,
    /// Each root's BARs at assembly, which a reset puts back.
    initial_bars: Vec<RootBars>,
}

impl ApplePcie {
    /// The host with the PCI root behind each port and each port's
    /// interrupts. A port whose root has a function at 00.0 brings its
    /// link up.
    pub fn new(roots: Vec<Arc<Mutex<PciRoot>>>, irqs: Vec<Arc<PortIrq>>) -> Self {
        assert_eq!(roots.len(), PORTS);
        assert_eq!(irqs.len(), PORTS);
        let ports = roots
            .iter()
            .enumerate()
            .map(|(index, root)| Port::new(index, root.lock().addresses().contains(&(0, 0))))
            .collect();
        let initial_bars = roots.iter().map(|r| r.lock().save_bar_states()).collect();
        Self {
            rc: BTreeMap::new(),
            ports,
            roots,
            irqs,
            initial_bars,
        }
    }

    /// The PCI roots behind the ports, for the windows.
    pub fn roots(&self) -> Vec<Arc<Mutex<PciRoot>>> {
        self.roots.clone()
    }

    /// Whether the link of `port` is up.
    pub fn link_up(&self, port: usize) -> bool {
        self.ports[port].link
    }

    // The core block.

    fn rc_read(&self, offset: usize) -> u32 {
        let stored = self.rc.get(&offset).copied().unwrap_or(0);
        match offset {
            reg::CORE_RC_PHYIF_STAT => stored | reg::CORE_RC_PHYIF_STAT_REFCLK,
            reg::CORE_RC_STAT => self.rc.get(&reg::CORE_RC_CTL).copied().unwrap_or(0) & 1,
            o if (reg::PHY_BASE..reg::PHY_END).contains(&o) && o % reg::PHY_STRIDE == 0 => {
                let requests =
                    stored & (reg::PHY_LANE_CFG_REFCLK0REQ | reg::PHY_LANE_CFG_REFCLK1REQ);
                (stored & !(reg::PHY_LANE_CFG_REFCLK0ACK | reg::PHY_LANE_CFG_REFCLK1ACK))
                    | requests << 2
            }
            _ => stored,
        }
    }

    fn rc_write(&mut self, offset: usize, value: u32) {
        if value == 0 {
            self.rc.remove(&offset);
        } else {
            self.rc.insert(offset, value);
        }
    }

    // A port block.

    fn port_read(&self, port: usize, offset: usize) -> u32 {
        let p = &self.ports[port];
        let irq = &self.irqs[port];
        match offset {
            reg::PORT_INTSTAT => {
                let state = irq.state.lock();
                state.intstat | state.intx
            }
            reg::PORT_INTMSK | reg::PORT_INTMSKSET | reg::PORT_INTMSKCLR => irq.state.lock().intmsk,
            reg::PORT_MSICFG => irq.state.lock().msicfg,
            reg::PORT_MSIBASE => irq.state.lock().msibase,
            reg::PORT_MSIADDR => irq.state.lock().msiaddr,
            reg::PORT_LINKSTS => {
                (p.reg(offset) & !(reg::PORT_LINKSTS_UP | reg::PORT_LINKSTS_BUSY))
                    | if p.link { reg::PORT_LINKSTS_UP } else { 0 }
            }
            reg::PORT_STATUS => {
                if p.reg(reg::PORT_APPCLK) & reg::PORT_APPCLK_EN != 0
                    && p.reg(reg::PORT_PERST) & reg::PORT_PERST_OFF != 0
                {
                    reg::PORT_STATUS_READY
                } else {
                    0
                }
            }
            o if (reg::PORT_RID2SID..reg::PORT_RID2SID + 4 * reg::RID2SID_ENTRIES).contains(&o) => {
                p.rid2sid[(o - reg::PORT_RID2SID) / 4]
            }
            o if (reg::PORT_RID2SID..reg::PORT_RID2SID + 4 * reg::RID2SID_PROBED).contains(&o) => 0,
            _ => p.reg(offset),
        }
    }

    fn port_write(&mut self, port: usize, offset: usize, value: u32) {
        let irq = self.irqs[port].clone();
        match offset {
            reg::PORT_INTSTAT => irq.change(|s| s.intstat &= !(value & !reg::PORT_INT_INTX_MASK)),
            reg::PORT_INTMSK => irq.change(|s| s.intmsk = value),
            reg::PORT_INTMSKSET => irq.change(|s| s.intmsk |= value),
            reg::PORT_INTMSKCLR => irq.change(|s| s.intmsk &= !value),
            reg::PORT_MSICFG => irq.change(|s| s.msicfg = value),
            reg::PORT_MSIBASE => irq.change(|s| s.msibase = value),
            reg::PORT_MSIADDR => irq.change(|s| s.msiaddr = value),
            reg::PORT_LINKCMDSTS => {
                let p = &mut self.ports[port];
                p.set(offset, p.reg(offset) & !value);
            }
            reg::PORT_LTSSMCTL => {
                let p = &mut self.ports[port];
                p.set(offset, value);
                if value & reg::PORT_LTSSMCTL_START != 0 && p.present && !p.link {
                    let ready = p.reg(reg::PORT_APPCLK) & reg::PORT_APPCLK_EN != 0
                        && p.reg(reg::PORT_PERST) & reg::PORT_PERST_OFF != 0;
                    if ready {
                        p.link = true;
                        log::info!("apple/pcie: the link of port {port} is up");
                        irq.change(|s| s.intstat |= reg::PORT_INT_LINK_UP);
                    }
                }
            }
            reg::PORT_PERST => {
                let p = &mut self.ports[port];
                p.set(offset, value);
                if value & reg::PORT_PERST_OFF == 0 && p.link {
                    p.link = false;
                    log::info!("apple/pcie: PERST# takes the link of port {port} down");
                    irq.change(|s| s.intstat |= reg::PORT_INT_LINK_DOWN);
                }
            }
            reg::PORT_STATUS => {}
            o if (reg::PORT_RID2SID..reg::PORT_RID2SID + 4 * reg::RID2SID_ENTRIES).contains(&o) => {
                let p = &mut self.ports[port];
                p.rid2sid[(o - reg::PORT_RID2SID) / 4] = value;
                let sid = (value >> 16) & 0xf;
                if value & reg::PORT_RID2SID_VALID != 0 && sid != FUNCTION_SID && !p.sid_logged {
                    p.sid_logged = true;
                    log::warn!(
                        "apple/pcie: port {port} maps RID {:#06x} to SID {sid}; the function's \
                         DMA uses SID {FUNCTION_SID}, the tree's",
                        value & 0xffff
                    );
                }
            }
            o if (reg::PORT_RID2SID..reg::PORT_RID2SID + 4 * reg::RID2SID_PROBED).contains(&o) => {}
            _ => self.ports[port].set(offset, value),
        }
    }

    // The ECAM.

    fn decode(&self, offset: u64) -> (Target, usize) {
        let bus = (offset >> 20) as u8;
        let device = ((offset >> 15) & 0x1f) as u8;
        let function = ((offset >> 12) & 7) as u8;
        let reg = (offset & 0xfff) as usize;
        let target = if bus == 0 {
            if (device as usize) < PORTS && function == 0 {
                Target::RootPort(device as usize)
            } else {
                Target::None
            }
        } else {
            match self
                .ports
                .iter()
                .position(|p| p.link && p.secondary() == bus)
            {
                Some(port) if device == 0 => Target::Function(self.roots[port].clone(), function),
                _ => Target::None,
            }
        };
        (target, reg)
    }
}

/// The PCIe host's blocks on the bus.
#[derive(Clone, Copy)]
pub enum Block {
    Ecam,
    Rc,
    Port(usize),
}

/// The size of a port's LTSSM block: its `reg` entry in the ADT of the M1.
pub const LTSSM_SIZE: u64 = 0x1000;
/// The status of the LTSSM debug tracer of a port, in its LTSSM block.
pub const LTSSM_TRACER_STATUS: u64 = 0x30;
/// The bit of the status that says the tracer is done.
pub const LTSSM_TRACER_DONE: u32 = 1 << 12;

/// The LTSSM block of a port (card #2778, phase macos-m1, MC6z): the
/// second of the port's `reg` entries in the ADT, which m1n1 names
/// `port_ltssm_base` and writes on the T602x only (W2, `src/pcie.c`).
///
/// No public text describes a register of it on the M1. What is known
/// (mark D, inferred from runs of the kernel of macOS 13.5): when a port's
/// link does not come up in the kernel's time, its driver takes the
/// "LTSSM debug tracer" of the port, and first reads +0x30 of this block
/// until the word says that the tracer is done. A sweep of the 32 single
/// bits found the bit: with bit 12 alone the kernel says that the tracer
/// is empty and goes on; with each other bit alone, and with 0, its
/// thread never leaves the loop.
///
/// The model: the tracer is done and holds no entry. Every other register
/// reads 0, and a write is dropped. It has no state.
#[derive(Default)]
pub struct Ltssm;

impl Ltssm {
    pub fn read_register(&self, offset: u64) -> u32 {
        match offset {
            LTSSM_TRACER_STATUS => LTSSM_TRACER_DONE,
            _ => 0,
        }
    }
}

impl BusDevice for Ltssm {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let value = self.read_register(offset & !3).to_le_bytes();
        let from = (offset & 3) as usize;
        for (index, byte) in data.iter_mut().enumerate() {
            *byte = value.get(from + index).copied().unwrap_or(0);
        }
    }

    fn write(&mut self, _offset: u64, _data: &[u8]) {}
}

/// One block of the host, as a bus device.
pub struct Region {
    pub host: Arc<Mutex<ApplePcie>>,
    pub block: Block,
}

fn dword_mask(within: usize, len: usize) -> u32 {
    (0..len).fold(0, |m, i| m | 0xff << ((within + i) * 8))
}

impl BusDevice for Region {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let within = (offset & 3) as usize;
        let aligned = (offset & !3) as usize;
        if within + data.len() > 4 {
            data.fill(0xff);
            return;
        }
        let value = match self.block {
            Block::Rc => self.host.lock().rc_read(aligned),
            Block::Port(port) => self.host.lock().port_read(port, aligned),
            Block::Ecam => {
                let (target, reg) = self.host.lock().decode(offset & !3);
                match target {
                    Target::RootPort(port) => self.host.lock().ports[port].config_read(reg),
                    Target::Function(root, function) => {
                        PciRoot::read_config(&root, 0, 0, function, reg / 4)
                    }
                    Target::None => u32::MAX,
                }
            }
        };
        data.copy_from_slice(&value.to_le_bytes()[within..within + data.len()]);
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let within = (offset & 3) as usize;
        let aligned = (offset & !3) as usize;
        if within + data.len() > 4 {
            return;
        }
        let mut bytes = [0u8; 4];
        bytes[within..within + data.len()].copy_from_slice(data);
        let value = u32::from_le_bytes(bytes);
        let mask = dword_mask(within, data.len());
        match self.block {
            Block::Rc => {
                let mut host = self.host.lock();
                let old = host.rc.get(&aligned).copied().unwrap_or(0);
                host.rc_write(aligned, (old & !mask) | (value & mask));
            }
            Block::Port(port) => {
                let mut host = self.host.lock();
                let old = match aligned {
                    // Write-one-to-clear and set/clear words take the bytes
                    // as they are.
                    reg::PORT_INTSTAT
                    | reg::PORT_INTMSKSET
                    | reg::PORT_INTMSKCLR
                    | reg::PORT_LINKCMDSTS => 0,
                    _ => host.port_read(port, aligned),
                };
                host.port_write(port, aligned, (old & !mask) | (value & mask));
            }
            Block::Ecam => {
                let (target, reg) = self.host.lock().decode(offset & !3);
                match target {
                    Target::RootPort(port) => {
                        self.host.lock().ports[port].config_write(reg, value, mask)
                    }
                    Target::Function(root, function) => {
                        PciRoot::write_config(&root, 0, 0, function, reg + within, data)
                    }
                    Target::None => {}
                }
            }
        }
    }
}

/// A window of CPU addresses onto PCI memory: an access goes to the BAR
/// that decodes the PCI address, behind whichever port.
pub struct Window {
    roots: Vec<Arc<Mutex<PciRoot>>>,
    /// The PCI address of offset 0 of the window.
    pci_base: u64,
}

impl Window {
    pub fn new(roots: Vec<Arc<Mutex<PciRoot>>>, pci_base: u64) -> Self {
        Self { roots, pci_base }
    }
}

impl BusDevice for Window {
    fn read(&mut self, offset: u64, data: &mut [u8]) {
        let pci = self.pci_base + offset;
        if !self
            .roots
            .iter()
            .any(|root| PciRoot::read_mmio(root, pci, data))
        {
            // A master abort.
            data.fill(0xff);
        }
    }

    fn write(&mut self, offset: u64, data: &[u8]) {
        let pci = self.pci_base + offset;
        for root in &self.roots {
            if PciRoot::write_mmio(root, pci, data) {
                return;
            }
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedPort {
    regs: Vec<(usize, u32)>,
    config: Vec<(usize, u32)>,
    link: bool,
    rid2sid: Vec<u32>,
    irq: SavedIrq,
    bars: RootBars,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Saved {
    rc: Vec<(usize, u32)>,
    ports: Vec<SavedPort>,
}

const MAGIC: &[u8] = b"APCIE001";

/// The host in a snapshot: its blocks, its ports' configuration spaces,
/// links and interrupts, and the BARs of the roots behind them. The
/// functions are sections of their own, after the DARTs and the host.
impl Snapshot for ApplePcie {
    fn state_id(&self) -> String {
        "apple/pcie".into()
    }

    fn save_state(&self) -> Result<Vec<u8>, DeviceError> {
        let saved = Saved {
            rc: self.rc.iter().map(|(k, v)| (*k, *v)).collect(),
            ports: self
                .ports
                .iter()
                .zip(&self.irqs)
                .zip(&self.roots)
                .map(|((port, irq), root)| {
                    let state = irq.state.lock();
                    SavedPort {
                        regs: port.regs.iter().map(|(k, v)| (*k, *v)).collect(),
                        config: port
                            .config
                            .iter()
                            .enumerate()
                            .filter(|(_, v)| **v != 0)
                            .map(|(i, v)| (i, *v))
                            .collect(),
                        link: port.link,
                        rid2sid: port.rid2sid.to_vec(),
                        irq: SavedIrq {
                            intstat: state.intstat,
                            intmsk: state.intmsk,
                            msicfg: state.msicfg,
                            msibase: state.msibase,
                            msiaddr: state.msiaddr,
                        },
                        bars: root.lock().save_bar_states(),
                    }
                })
                .collect(),
        };
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, &saved).map_err(|e| DeviceError::State(e.to_string()))?;
        Ok(bytes)
    }

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), DeviceError> {
        let invalid = |why: &str| DeviceError::State(format!("apple/pcie: {why}"));
        if bytes.len() > 4 << 20 {
            return Err(invalid("the state is too large"));
        }
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("another device or version"))?;
        let saved: Saved = serde_json::from_slice(body).map_err(|e| invalid(&e.to_string()))?;
        if saved.ports.len() != PORTS
            || saved.rc.iter().any(|(k, _)| *k as u64 >= RC_SIZE)
            || saved.ports.iter().any(|p| {
                p.rid2sid.len() != reg::RID2SID_ENTRIES
                    || p.regs.iter().any(|(k, _)| *k as u64 >= PORT_SIZE)
                    || p.config.iter().any(|(i, _)| *i >= 1024)
            })
        {
            return Err(invalid("the state has another shape"));
        }
        for (root, port) in self.roots.iter().zip(&saved.ports) {
            root.lock()
                .restore_bar_states(&port.bars)
                .map_err(|e| invalid(&e))?;
        }
        self.rc = saved.rc.into_iter().collect();
        for (index, port) in saved.ports.into_iter().enumerate() {
            let p = &mut self.ports[index];
            p.regs = port.regs.into_iter().collect();
            p.config.fill(0);
            for (i, v) in port.config {
                p.config[i] = v;
            }
            p.link = port.link && p.present;
            p.rid2sid.copy_from_slice(&port.rid2sid);
            let irq = port.irq;
            self.irqs[index].change(|s| {
                s.intstat = irq.intstat;
                s.intmsk = irq.intmsk;
                s.msicfg = irq.msicfg;
                s.msibase = irq.msibase;
                s.msiaddr = irq.msiaddr;
            });
        }
        Ok(())
    }
}

impl Resettable for ApplePcie {
    fn reset(&mut self) -> Result<(), DeviceError> {
        self.rc.clear();
        for (index, port) in self.ports.iter_mut().enumerate() {
            port.regs.clear();
            port.reset_config(index);
            port.link = false;
            port.rid2sid = [0; reg::RID2SID_ENTRIES];
            port.sid_logged = false;
        }
        for irq in &self.irqs {
            irq.change(|s| {
                let intx = s.intx;
                let level = s.level;
                *s = PortIrqState::RESET;
                s.intx = intx;
                s.level = level;
            });
        }
        for (root, bars) in self.roots.iter().zip(&self.initial_bars) {
            root.lock()
                .restore_bar_states(bars)
                .map_err(DeviceError::Other)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
